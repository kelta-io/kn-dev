//! Actual subscription/dispatcher/SQL snapshot races on independent authorization replicas.

use super::*;
use core_authz::access::Action;
use core_authz::runtime::TenantAuthorization;
use core_query::CollectionSnapshotSource as _;
use kn_nats::config::{ConfigChange, ConfigChanged, ConfigDelivery, ConfigDispatcher};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio_util::sync::CancellationToken;

fn dispatcher(h: &Harness, authorization: &Arc<TenantAuthorization>) -> ConfigDispatcher {
    dispatchers(h, authorization).0
}

fn dispatchers(h: &Harness, authorization: &Arc<TenantAuthorization>) -> (ConfigDispatcher, ConfigDispatcher) {
    let tenants = TenantRegistry::new(h.db.clone());
    let settings = crate::settings::over(&h.db, &tenants);
    let collections =
        core_storage::UserCollections::new(h.db.clone(), Arc::new(crate::collections::Scopes(tenants.clone())));
    let auth = core_authz::caller::Authenticator::new(
        kn_service::assertion::Verifier::new(h.running.signer.keys(), crate::AUDIENCE),
        tenants.clone(),
        h.db.clone(),
    )
    .with_authorization(authorization.clone());
    let engine = core_query::Engine::new(h.pipeline.clone(), collections.clone())
        .with_metadata_source(authorization.clone())
        .with_cascade_authority(std::sync::Arc::new(core_authz::records::BundleCascadeAuthority(
            authorization.clone(),
        )));
    let realtime = crate::realtime::service(
        core_authz::RecordGate::new(auth, h.db.clone()).with_authorization(authorization.clone(), settings.clone()),
        engine,
        h.db.clone(),
        settings.clone(),
        tenants.clone(),
    );
    (
        crate::settings::follow_authorization(
            crate::settings::authorization_dispatcher(&settings, &tenants, &collections, authorization, &realtime),
            authorization,
        ),
        crate::settings::priority_authorization_dispatcher(authorization, &realtime),
    )
}

async fn signal(h: &Harness, record: Uuid) -> ConfigDelivery {
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let pending = core_events::emit_config_changed(
        &h.emitter,
        &mut tx,
        &kn_nats::EventContext::default(),
        ConfigChanged {
            collection: "profile-system-permissions".into(),
            record_id: record,
            change: ConfigChange::Updated,
            version: None,
            changed_fields: Vec::new(),
            parents: Default::default(),
        },
    )
    .await
    .unwrap();
    let receipts = h.emitter.outbox().commit(tx, vec![pending]).await.unwrap();
    core_events::local_echo(&receipts[0]).unwrap()
}

async fn completed(received: &mut UnboundedReceiver<Option<Uuid>>, expected: Uuid) {
    let observed = tokio::time::timeout(Duration::from_secs(10), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        observed,
        Some(expected),
        "normal row work must not cause an implicit full reload"
    );
}

async fn wait_for_reads(h: &Harness, head: bool) {
    let mut admin = h.tdb.admin().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let query = if head { "SELECT a.revision, t.status FROM authz_revision a JOIN tenant t ON t.id = a.tenant_id WHERE a.tenant_id = $1" } else { core_authz::loader::PROFILES };
            let blocked: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query = $1").bind(query)
                .fetch_one(&mut admin).await.unwrap();
            // The production process plus both independent subscription/controller replicas.
            if blocked >= 3 { break; }
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn actual_replica_dispatchers_ignore_pending_duplicates_and_discard_revoked_snapshot_builds(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::private(pool, connect).await;
    let replicas: Vec<_> = (0..2)
        .map(|_| {
            Arc::new(TenantAuthorization::new(
                h.db.clone(),
                (*h.registry).clone(),
                h.nats.clone(),
            ))
        })
        .collect();
    for replica in &replicas {
        replica.load_all().await.unwrap();
    }
    let profile = h.profile(&h.b, "System Administrator").await;
    let scope = h.scope(&h.b).await;
    let mut reader =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let cached = core_authz::principal::read(&mut reader, h.b.admin, false)
        .await
        .unwrap()
        .unwrap();
    let grant: Uuid = sqlx::query_scalar("SELECT id FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 AND permission_name = 'MANAGE_USERS'")
        .bind(h.b.uuid()).bind(profile).fetch_one(reader.conn()).await.unwrap();
    reader.rollback().await.unwrap();
    let original = replicas[0].snapshot(h.b.id).unwrap().version;
    let users = h.registry.get(USERS).unwrap();
    assert_eq!(replicas[0].decision(&cached, original, users, Action::Read), Some(true));

    let stop = CancellationToken::new();
    let _stop_on_exit = stop.clone().drop_guard();
    let mut runners = Vec::new();
    let mut completions = Vec::new();
    let mut readiness = Vec::new();
    for (index, replica) in replicas.iter().enumerate() {
        let (sent, received) = unbounded_channel();
        let mut events = dispatcher(&h, replica);
        for name in ["profile-system-permissions", core_events::authz::AUTHZ_GENERATIONS] {
            let sent = sent.clone();
            events = events.on(name, move |delivery| {
                sent.send(delivery.event_id()).unwrap();
                async { Ok(()) }
            });
        }
        let ready = Arc::new(AtomicUsize::new(0));
        let callback = ready.clone();
        let invalidated = replica.clone();
        let subscription = events
            .subscribe(
                &h.nats,
                &format!("test-authz-replica-{index}"),
                kn_nats::BroadcastSettings::default(),
                &stop,
            )
            .await
            .unwrap()
            .with_invalidation(Arc::new(move || invalidated.follower_lost()))
            .with_resynchronized(Arc::new(move || {
                callback.fetch_add(1, Ordering::SeqCst);
            }));
        let cancel = stop.clone();
        runners.push(tokio::spawn(async move { subscription.run(cancel).await }));
        completions.push(received);
        readiness.push(ready);
    }

    // Pause actual SQL loaders after their revision read. The same committed event is
    // observed again as a local echo while NATS processing is pending on both replicas.
    let before: Vec<_> = replicas
        .iter()
        .map(|replica| replica.publication_count(h.b.id).unwrap())
        .collect();
    let mut held =
        h.db.begin_platform("test: pause duplicate snapshot builders")
            .await
            .unwrap();
    sqlx::query("LOCK TABLE authz_revision IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let event = signal(&h, grant).await;
    wait_for_reads(&h, true).await;
    for replica in &replicas {
        replica.observe(&event).unwrap();
    }
    held.rollback().await.unwrap();
    for received in &mut completions {
        completed(received, event.event_id().unwrap()).await;
    }
    for (index, replica) in replicas.iter().enumerate() {
        assert_eq!(
            replica.publication_count(h.b.id),
            Some(before[index] + 1),
            "one publication despite duplicate observation"
        );
        assert_eq!(replica.snapshot(h.b.id).unwrap().version, original);
        assert_eq!(replica.decision(&cached, original, users, Action::Read), Some(true));
        assert_eq!(
            readiness[index].load(Ordering::SeqCst),
            0,
            "row events do not signal successful full resync"
        );
    }

    let before: Vec<_> = replicas
        .iter()
        .map(|replica| replica.publication_count(h.b.id).unwrap())
        .collect();
    // Force a genuinely newer head so this race exercises the full loader rather
    // than the same-head fast path. The signal below deliberately controls notification.
    let mut advance =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sqlx::query("UPDATE authz_revision SET revision = revision + 1 WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(advance.conn())
        .await
        .unwrap();
    advance.commit().await.unwrap();
    let mut held = h.db.begin_platform("test: pause obsolete RR snapshots").await.unwrap();
    sqlx::query("LOCK TABLE profile IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let old = signal(&h, grant).await;
    wait_for_reads(&h, false).await;
    // Keep the real committed revision notification queued until stale completions have
    // been inspected. API/event allocation does not lock these relay partition rows.
    let mut relay =
        h.db.begin_platform("test: hold newer notification relay")
            .await
            .unwrap();
    sqlx::query("SELECT partition FROM outbox_partition ORDER BY partition FOR UPDATE")
        .execute(relay.conn())
        .await
        .unwrap();
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("DELETE FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 AND permission_name <> 'API_ACCESS'")
        .bind(h.b.uuid()).bind(profile).execute(writer.conn()).await.unwrap();
    let pending = core_events::authz::changed(
        &h.emitter,
        &mut writer,
        &kn_nats::EventContext::default(),
        "profile-system-permissions",
    )
    .await
    .unwrap()
    .unwrap();
    let receipts = h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
    let revoke = core_events::local_echo(&receipts[0]).unwrap();
    let generation = revoke.changed().unwrap().version.unwrap() as u64;
    assert!(generation > original.generation);
    for replica in &replicas {
        replica.observe(&revoke).unwrap();
    }
    held.rollback().await.unwrap();
    for received in &mut completions {
        completed(received, old.event_id().unwrap()).await;
    }
    for (index, replica) in replicas.iter().enumerate() {
        assert_eq!(
            replica.publication_count(h.b.id),
            Some(before[index]),
            "no transient stale install may occur"
        );
        assert!(
            replica.snapshot(h.b.id).is_none(),
            "both actual served metadata sources remain unavailable"
        );
        assert!(replica.with_input(h.b.id, |_| ()).is_none());
        assert_eq!(
            replica.decision(&cached, original, users, Action::Read),
            None,
            "retained stale grant cannot authorize"
        );
        assert_eq!(
            readiness[index].load(Ordering::SeqCst),
            0,
            "obsolete completion cannot signal readiness"
        );
    }

    relay.rollback().await.unwrap();
    for received in &mut completions {
        completed(received, revoke.event_id().unwrap()).await;
    }
    let mut fresh = Vec::new();
    for (index, replica) in replicas.iter().enumerate() {
        assert_eq!(
            replica.publication_count(h.b.id),
            Some(before[index] + 1),
            "only the new revoked snapshot installs"
        );
        let version = replica.snapshot(h.b.id).unwrap().version;
        assert_eq!(version.generation, generation);
        for action in [Action::Create, Action::Read, Action::Edit, Action::Delete] {
            assert_eq!(
                replica.decision(&cached, version, users, action),
                Some(false),
                "revoked action must be denied on each replica"
            );
        }
        assert_eq!(
            replica.permissions(&cached).unwrap()["objectPermissions"]["users"],
            json!({"canCreate": false, "canRead": false, "canEdit": false, "canDelete": false})
        );
        assert_eq!(
            readiness[index].load(Ordering::SeqCst),
            0,
            "successful row delivery is not full resync readiness"
        );
        fresh.push(version);
    }

    // A genuine transport recovery is allowed to signal readiness, and must retain the
    // same revoked generation/hash after rebuilding. This exercises the actual callback.
    let server = h._server.clone();
    tokio::task::spawn_blocking(move || server.private().restart())
        .await
        .unwrap();
    h.nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    // One restart may show the follower more than one loss: the `Disconnected` event, the
    // consumer's stream error and the counted reconnect each close it, and each `reloaded`
    // delivery after one reopens it. A readiness signal counts a completed resynchronization,
    // not the last one, so a later loss of the same restart may close a replica again after it
    // signalled. Wait for both: the signal, and the snapshot of a ready epoch.
    tokio::time::timeout(Duration::from_secs(10), async {
        while readiness.iter().any(|ready| ready.load(Ordering::SeqCst) == 0)
            || replicas.iter().any(|replica| replica.snapshot(h.b.id).is_none())
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for (index, replica) in replicas.iter().enumerate() {
        let version = replica.snapshot(h.b.id).unwrap().version;
        assert_eq!(
            (version.generation, version.input_hash),
            (fresh[index].generation, fresh[index].input_hash)
        );
        assert!(version.follower_epoch > fresh[index].follower_epoch);
        assert_eq!(replica.decision(&cached, version, users, Action::Read), Some(false));
    }
    stop.cancel();
    for runner in runners {
        runner.await.unwrap();
    }
}

/// New-tenant commits must reach a follower which has already completed startup. A fresh
/// controller is only a compiler oracle here; it never repairs the running service's state.
/// The proof is the follower's own work, not the runner's clock: it converges from the live
/// deliveries alone (the existing tenants are never rebuilt, so no full reload repaired it), and
/// the seed burst compiles each new tenant once per committed head, not once per row. A 5 s
/// wall-clock deadline here, the oracle's own compile inside it, measured CI load.
#[sqlx::test(migrations = false)]
async fn tenants_provisioned_after_readiness_reach_the_live_policy_feed(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let settings = crate::settings::over(&h.db, &TenantRegistry::new(h.db.clone()));
    settings.load().await.unwrap();
    let provisioner = Provisioner::new(
        h.pipeline.clone(),
        Loader::new(h.registry.clone(), h.emitter.clone()),
        settings,
        Arc::new(CoreSegments::new(None)),
    );
    let follower = h.running.authorization.clone();
    let existing = [h.a.id, h.b.id];
    let existing_builds = existing.map(|tenant| follower.full_build_count(tenant));
    let later = [
        provision(&h.db, &provisioner, &h.emitter, "later-one").await,
        provision(&h.db, &provisioner, &h.emitter, "later-two").await,
    ];
    // Only turns a lost delivery into a failure, far inside the 600 s backstop reload.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let oracle = TenantAuthorization::new(h.db.clone(), (*h.registry).clone(), h.nats.clone());
    oracle
        .load_all()
        .await
        .expect("new tenant seed must compile from authoritative SQL");
    for tenant in &later {
        assert!(
            oracle.snapshot(tenant.id).is_some(),
            "fresh controller must have a usable new tenant"
        );
    }
    loop {
        let mut statuses = Vec::new();
        for tenant in &later {
            let required = oracle.snapshot(tenant.id).unwrap().version.generation;
            let path = format!(
                "/internal/tenants/{}/edge-route-policies?minGeneration={required}",
                tenant.uuid()
            );
            let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
            statuses.push(status);
            if status == StatusCode::OK {
                assert_eq!(body["tenantId"], json!(tenant.uuid()));
                assert!(body["generation"].as_u64().unwrap() >= required);
            }
        }
        let (admin, _) = h.get(&format!("/{}/api/me", h.a.slug), &h.a, h.a.admin).await;
        if statuses.iter().all(|status| *status == StatusCode::OK) && admin == StatusCode::OK {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "new tenant SQL compiles but the production follower did not converge: feed={statuses:?}, existing_admin={admin}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        existing.map(|tenant| follower.full_build_count(tenant)),
        existing_builds,
        "a full reload, not the new tenants' own deliveries, converged the follower"
    );
    for tenant in &later {
        // One build per committed head, and at most one more that the feed's own minimum
        // generation superseded (`at_least` closes a tenant once per watermark).
        let builds = follower.full_build_count(tenant.id);
        assert!(
            (1..=2).contains(&builds),
            "{} compiled {builds} times: the seed burst must revalidate its committed head",
            tenant.slug
        );
    }
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

/// Kn-dev spec ops/tenant-provisioning C1, C2: a replica that sees only the events of a tenant's
/// creation serves the authorization a full reload gives.
#[sqlx::test(migrations = false)]
async fn a_new_tenant_is_served_from_its_two_events(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let settings = crate::settings::over(&h.db, &TenantRegistry::new(h.db.clone()));
    settings.load().await.unwrap();
    let provisioner = Provisioner::new(
        h.pipeline.clone(),
        Loader::new(h.registry.clone(), h.emitter.clone()),
        settings,
        Arc::new(CoreSegments::new(None)),
    );
    let mut tx = h.db.begin_platform(PROVISION_TX).await.unwrap();
    let done = provisioner
        .provision(
            &mut tx,
            &PLATFORM,
            None,
            NewTenant {
                slug: "quiet-seed".into(),
                name: "Quiet seed".into(),
                edition: None,
                admin_email: "admin@quiet-seed.example.com".into(),
                admin_first_name: None,
                admin_last_name: None,
            },
        )
        .await
        .unwrap();
    let tenant = TenantId::from_uuid(id_of(&done.tenant)).unwrap();
    let receipts = h.emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
    assert!(receipts.len() < 20, "{} events for a new tenant", receipts.len());
    for receipt in &receipts {
        if let Some(delivery) = core_events::local_echo(receipt)
            && delivery
                .changed()
                .is_some_and(|changed| TenantAuthorization::INPUT_NAMES.contains(&changed.collection.as_str()))
        {
            replica.observe(&delivery).unwrap();
            replica.apply(&delivery).await.unwrap();
        }
    }
    let followed = replica.snapshot(tenant).unwrap().version;
    replica.load_all().await.unwrap();
    let reloaded = replica.snapshot(tenant).unwrap().version;
    assert_eq!(
        (followed.generation, followed.input_hash),
        (reloaded.generation, reloaded.input_hash)
    );
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

/// Replay the real committed receipts of a package install through the ordinary authorization
/// lifecycle. The live process test above separately covers subscription and public feed.
#[sqlx::test(migrations = false)]
async fn committed_seed_event_storm_loads_and_compiles_once_per_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    // An install into a tenant that exists emits every row's event (kn-dev spec
    // ops/tenant-provisioning C3).
    let tenant = TenantId::generate();
    let mut tx = crate::testing::security_fixture_tx(&h.db, &[tenant]).await;
    sqlx::query(
        "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
         VALUES ($1, 'seed-storm', 't_seed_storm', 'Seed storm', 'PROFESSIONAL', 'ACTIVE', now())",
    )
    .bind(tenant.as_uuid())
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = h.db.begin_platform("package-install").await.unwrap();
    let pending = Loader::new(h.registry.clone(), h.emitter.clone())
        .install(&mut tx, tenant, &mut Vec::new())
        .await
        .unwrap();
    let receipts = h.emitter.outbox().commit_platform(tx, pending).await.unwrap();
    let superseded = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (weak, superseded) = (Arc::downgrade(&replica), Arc::clone(&superseded));
        replica.on_build(move |built| {
            // The other delivery path observes the same committed seed while the first build
            // is in flight. The original publication ticket is obsolete, with no newer head.
            if built == tenant && !superseded.swap(true, Ordering::SeqCst) {
                weak.upgrade()
                    .unwrap()
                    .invalidate(tenant, core_authz::snapshot::Generation::default());
            }
        });
    }
    let reuse_superseded = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (weak, reuse_superseded) = (Arc::downgrade(&replica), Arc::clone(&reuse_superseded));
        replica.on_delivery_revalidation(move |observed| {
            if observed == tenant {
                let replica = weak.upgrade().unwrap();
                // The first compiled value is already installed. A concurrent observation
                // supersedes the next same-head revalidation after its authoritative read.
                if replica.full_build_count(tenant) == 1 && !reuse_superseded.swap(true, Ordering::SeqCst) {
                    replica.invalidate(tenant, core_authz::snapshot::Generation::default());
                }
            }
        });
    }
    let mut relevant = 0;
    for receipt in &receipts {
        if let Some(delivery) = core_events::local_echo(receipt)
            && delivery
                .changed()
                .is_some_and(|changed| TenantAuthorization::INPUT_NAMES.contains(&changed.collection.as_str()))
        {
            replica.observe(&delivery).unwrap();
            replica.apply(&delivery).await.unwrap();
            relevant += 1;
        }
    }
    assert!(
        relevant > 100,
        "real seed must exercise a large committed input event burst"
    );
    assert!(
        superseded.load(Ordering::SeqCst),
        "the initial build ticket was superseded"
    );
    assert!(
        reuse_superseded.load(Ordering::SeqCst),
        "a subsequent installed-bundle revalidation ticket was superseded"
    );
    assert_eq!(
        replica.full_build_count(tenant),
        1,
        "initial publication and superseded same-head revalidation must use one complete compilation"
    );
    let before = replica.snapshot(tenant).unwrap().version;
    replica.load_all().await.unwrap();
    assert_eq!(
        replica.full_build_count(tenant),
        2,
        "full reload always loads and compiles"
    );
    let after = replica.snapshot(tenant).unwrap().version;
    assert_eq!(
        (before.generation, before.input_hash),
        (after.generation, after.input_hash)
    );
    // Spec p2/14 → The backstop refreshes in place: a ready follower keeps its epoch, so the
    // unchanged tenant keeps its stamp and evidence issued before the reload stays current.
    assert_eq!(after, before, "an in-place refresh of unchanged inputs keeps the stamp");
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

#[sqlx::test(migrations = false)]
async fn real_pipeline_input_write_advances_head_and_rolls_back_atomically(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.b).await;
    let profiles = h.registry.get("profiles").unwrap();
    let request = Request::testing(&PLATFORM, None, None);
    let revision = |db: Db, scope: TenantScope| async move {
        let mut tx = db
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
            .bind(scope.id().as_uuid())
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        head
    };
    let before = revision(h.db.clone(), scope.clone()).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let rollback = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            profiles,
            record(json!({"name": "Rolled back compiler input"})),
        )
        .await
        .unwrap();
    assert!(!rollback.pending.is_empty());
    tx.rollback().await.unwrap();
    assert_eq!(revision(h.db.clone(), scope.clone()).await, before);
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            profiles,
            record(json!({"name": "Committed compiler input"})),
        )
        .await
        .unwrap();
    let receipts = h.emitter.outbox().commit(tx, written.pending).await.unwrap();
    let after = revision(h.db.clone(), scope).await;
    assert_eq!(after, before + 1);
    let versions: Vec<_> = receipts
        .iter()
        .filter_map(core_events::local_echo)
        .filter_map(|delivery| {
            delivery
                .changed()
                .filter(|change| change.collection == core_events::authz::AUTHZ_GENERATIONS)
                .map(|change| change.version)
        })
        .collect();
    assert_eq!(
        versions,
        vec![Some(after)],
        "actual production writer commits matching revision notification"
    );
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

#[sqlx::test(migrations = false)]
async fn ordinary_same_head_delivery_cannot_reopen_suspended_or_unreadable_tenant(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let replica = TenantAuthorization::new(h.db.clone(), (*h.registry).clone(), h.nats.clone());
    replica.load_all().await.unwrap();
    assert!(replica.snapshot(h.b.id).is_some());
    let mut tx = h.db.begin_platform("test: authoritative status refusal").await.unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("UPDATE tenant SET status = 'SUSPENDED' WHERE id = $1")
        .bind(h.b.uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let suspended =
        kn_nats::testing::config_delivery(core_tenancy::TENANTS, Some(h.b.id), h.b.uuid(), ConfigChange::Updated);
    replica.observe(&suspended).unwrap();
    replica.apply(&suspended).await.unwrap();
    assert!(
        replica.snapshot(h.b.id).is_none(),
        "unchanged head does not override status"
    );
    let mut tx =
        h.db.begin_platform("test: unreadable authoritative head")
            .await
            .unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("UPDATE tenant SET status = 'ACTIVE' WHERE id = $1")
        .bind(h.b.uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("DELETE FROM authz_revision WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let unavailable =
        kn_nats::testing::config_delivery(core_tenancy::TENANTS, Some(h.b.id), h.b.uuid(), ConfigChange::Updated);
    replica.observe(&unavailable).unwrap();
    assert!(replica.apply(&unavailable).await.is_err());
    assert!(
        replica.snapshot(h.b.id).is_none(),
        "SQL failure never restores retained policies"
    );
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

/// A request that arrives while a config change has closed its tenant's bundle waits for the
/// rebuild instead of failing (spec p2/14 → the convergence window).
#[sqlx::test(migrations = false)]
async fn a_request_waits_for_the_rebuild_after_a_config_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::time::Duration;
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let scope = h.scope(&h.b).await;
    let tenant = scope.id();
    assert!(replica.settled(tenant, Duration::ZERO).await, "usable once loaded");

    replica.invalidate(tenant, core_authz::snapshot::Generation::default());
    assert!(
        !replica.settled(tenant, Duration::from_millis(60)).await,
        "closed: out of time answers false"
    );

    let rebuild = {
        let replica = Arc::clone(&replica);
        let scope = scope.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            replica.rebuild(&scope).await.unwrap()
        })
    };
    assert!(
        replica.settled(tenant, Duration::from_secs(10)).await,
        "the rebuild reopens it within the wait"
    );
    assert!(rebuild.await.unwrap());
}

/// A request whose own transaction reads a durable head above the installed bundle closes the
/// tenant to it and waits for the publication (spec p2/14 → Read-your-writes across replicas).
#[sqlx::test(migrations = false)]
async fn a_head_above_the_bundle_waits_for_the_publication(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::time::Duration;
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let scope = h.scope(&h.b).await;
    let tenant = scope.id();
    let (installed, _) = {
        let mut tx =
            h.db.begin_tenant_read(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        (revision, ())
    };
    // A head at the bundle costs no wait; so does one below it.
    assert!(replica.at_least(tenant, installed, Duration::ZERO).await);
    assert!(replica.at_least(tenant, 0, Duration::ZERO).await);

    // Another replica committed a change this one has not heard of: the head is above the bundle.
    {
        let mut tx = h.db.begin_platform("test: another replica's commit").await.unwrap();
        sqlx::query("UPDATE authz_revision SET revision = revision + 5 WHERE tenant_id = $1")
            .bind(tenant.as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let head = installed + 5;
    assert!(
        !replica.at_least(tenant, head, Duration::from_millis(60)).await,
        "no event, no rebuild: out of time answers false, never a stale bundle"
    );
    let rebuild = {
        let replica = Arc::clone(&replica);
        let scope = scope.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            replica.rebuild(&scope).await.unwrap()
        })
    };
    assert!(
        replica.at_least(tenant, head, Duration::from_secs(10)).await,
        "the rebuild at the new head reopens it"
    );
    assert!(rebuild.await.unwrap());
}

/// A request during the final ordinary event's build must not orphan its matching publication.
#[sqlx::test(migrations = false)]
async fn durable_head_observed_during_last_row_event_keeps_its_publication(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let tenant = h.b.id;
    let mut update = h.db.begin_platform("test: committed head").await.unwrap();
    let head: i64 =
        sqlx::query_scalar("UPDATE authz_revision SET revision = revision + 1 WHERE tenant_id = $1 RETURNING revision")
            .bind(tenant.as_uuid())
            .fetch_one(update.conn())
            .await
            .unwrap();
    update.commit().await.unwrap();
    let mut held =
        h.db.begin_platform("test: hold compiler after revision read")
            .await
            .unwrap();
    sqlx::query("LOCK TABLE profile IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let delivery = signal(&h, Uuid::now_v7()).await;
    let building = replica.clone();
    let task = tokio::spawn(async move {
        building.observe(&delivery).unwrap();
        building.apply(&delivery).await.unwrap();
    });
    let mut admin = h.tdb.admin().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let blocked: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query = $1")
                .bind(core_authz::loader::PROFILES).fetch_one(&mut admin).await.unwrap();
            // One production handler and the independent replica's direct delivery.
            if blocked >= 2 { break; }
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    assert!(!replica.at_least(tenant, head, Duration::ZERO).await);
    assert!(
        replica
            .edge_document(
                &h.scope(&h.b).await,
                core_authz::snapshot::Generation::new(head).unwrap(),
                Duration::ZERO
            )
            .await
            .unwrap()
            .is_none(),
        "a warm document cannot return the stale bundle"
    );
    held.rollback().await.unwrap();
    task.await.unwrap();
    assert_eq!(replica.snapshot(tenant).unwrap().version.generation, head as u64);
    assert!(replica.at_least(tenant, head, Duration::ZERO).await);
}

/// A real durable generation event can cross a primary subscription's queued ordinary handlers.
/// It still cannot reopen an observed-lost follower or let an old grant authorize.
#[sqlx::test(migrations = false)]
async fn priority_generation_converges_before_primary_backlog_drains(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::private(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let scope = h.scope(&h.b).await;
    let profile = h.profile(&h.b, "System Administrator").await;
    let mut reader =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let cached = core_authz::principal::read(&mut reader, h.b.admin, false)
        .await
        .unwrap()
        .unwrap();
    reader.rollback().await.unwrap();
    let users = h.registry.get(USERS).unwrap();
    let before = replica.snapshot(h.b.id).unwrap().version;
    assert_eq!(replica.decision(&cached, before, users, Action::Read), Some(true));

    let (primary, priority) = dispatchers(&h, &replica);
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = CancellationToken::new();
    let _release_on_exit = release.clone().drop_guard();
    let (blocked, unblocked) = (entered.clone(), release.clone());
    let primary = primary.on("profile-system-permissions", move |_| {
        let (blocked, unblocked) = (blocked.clone(), unblocked.clone());
        async move {
            blocked.notify_one();
            unblocked.cancelled().await;
            Ok(())
        }
    });
    let (sent, mut received) = unbounded_channel();
    let priority = priority.on(core_events::authz::AUTHZ_GENERATIONS, move |delivery| {
        sent.send(delivery.event_id()).unwrap();
        async { Ok(()) }
    });
    let stop = CancellationToken::new();
    let _stop_on_exit = stop.clone().drop_guard();
    let mut runners = Vec::new();
    for (name, dispatcher) in [
        ("test-authz-priority-primary", primary),
        ("test-authz-priority-generation", priority),
    ] {
        let subscription = dispatcher
            .subscribe(&h.nats, name, kn_nats::BroadcastSettings::default(), &stop)
            .await
            .unwrap();
        let cancel = stop.clone();
        runners.push(tokio::spawn(async move { subscription.run(cancel).await }));
    }
    signal(&h, Uuid::now_v7()).await;
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("DELETE FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 AND permission_name <> 'API_ACCESS'")
        .bind(h.b.uuid()).bind(profile).execute(writer.conn()).await.unwrap();
    let pending = core_events::authz::changed(
        &h.emitter,
        &mut writer,
        &kn_nats::EventContext::default(),
        "profile-system-permissions",
    )
    .await
    .unwrap()
    .unwrap();
    let receipts = h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
    let revoked = core_events::local_echo(&receipts[0]).unwrap();
    let generation = revoked.changed().unwrap().version.unwrap();
    assert!(replica.at_least(h.b.id, generation, Duration::from_secs(10)).await);
    completed(&mut received, revoked.event_id().unwrap()).await;
    let current = replica.snapshot(h.b.id).unwrap().version;
    assert_eq!(current.generation, generation as u64);
    assert_eq!(replica.decision(&cached, before, users, Action::Read), None);
    assert_eq!(replica.decision(&cached, current, users, Action::Read), Some(false));
    assert!(!release.is_cancelled(), "the primary is still blocked");
    let generation = core_authz::snapshot::Generation::new(generation).unwrap();
    assert!(
        replica
            .edge_document(&scope, generation, Duration::ZERO)
            .await
            .unwrap()
            .is_some()
    );
    let future = core_authz::snapshot::Generation::new(generation.value() as i64 + 1).unwrap();
    assert!(
        replica
            .edge_document(&scope, future, Duration::ZERO)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        replica.snapshot(h.b.id).unwrap().version,
        current,
        "a future generation cannot close a usable document"
    );

    replica.follower_lost();
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let pending = core_events::authz::advance(&h.emitter, &mut writer, &kn_nats::EventContext::default())
        .await
        .unwrap()
        .unwrap();
    let receipts = h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
    let after_loss = core_events::local_echo(&receipts[0]).unwrap();
    completed(&mut received, after_loss.event_id().unwrap()).await;
    assert!(replica.snapshot(h.b.id).is_none());
    assert!(!replica.follower_ready());
    stop.cancel();
    release.cancel();
    for runner in runners {
        runner.await.unwrap();
    }
}

/// Many requests waiting on one head must not cancel the rebuild that publishes it: closing the
/// tenant again for every waiter would starve the build for good.
#[sqlx::test(migrations = false)]
async fn waiters_on_one_head_do_not_starve_the_rebuild(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::time::Duration;
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let scope = h.scope(&h.b).await;
    let tenant = scope.id();
    let installed: i64 = {
        let mut tx =
            h.db.begin_tenant_read(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let revision = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        revision
    };
    {
        let mut tx = h.db.begin_platform("test: another replica's commit").await.unwrap();
        sqlx::query("UPDATE authz_revision SET revision = revision + 3 WHERE tenant_id = $1")
            .bind(tenant.as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let head = installed + 3;
    let waiters: Vec<_> = (0..24)
        .map(|_| {
            let replica = Arc::clone(&replica);
            tokio::spawn(async move { replica.at_least(tenant, head, Duration::from_secs(20)).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(replica.rebuild(&scope).await.unwrap(), "the rebuild publishes");
    for waiter in waiters {
        assert!(waiter.await.unwrap(), "every waiter sees the published bundle");
    }
}

/// A tenant whose build is superseded by a newer event while the follower resynchronizes must not
/// fail the resynchronization: failing it restarts the consumer and the whole reload, which under
/// a stream of events never completes (spec p2/14 → the convergence window).
#[sqlx::test(migrations = false)]
async fn a_resynchronization_survives_a_build_superseded_by_a_newer_event(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use std::time::Duration;
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    let scope = h.scope(&h.b).await;
    let tenant = scope.id();
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (replica, fired) = (Arc::clone(&replica), Arc::clone(&fired));
        replica.clone().on_build(move |built| {
            // The first build of `tenant` is overtaken by an event, as observe() would close it.
            if built == tenant && !fired.swap(true, Ordering::SeqCst) {
                replica.invalidate(tenant, core_authz::snapshot::Generation::default());
            }
        });
    }
    replica
        .load_all()
        .await
        .expect("a superseded tenant does not fail the resynchronization");
    assert!(fired.load(Ordering::SeqCst), "the build was superseded once");
    assert!(
        replica.settled(tenant, Duration::ZERO).await,
        "and rebuilt by the resynchronization"
    );
    let other = h.scope(&h.a).await.id();
    assert!(
        replica.settled(other, Duration::ZERO).await,
        "every other tenant is open too"
    );
}

/// An event observed while the resynchronization runs closes a tenant the loop has already
/// passed. The final sweep rebuilds it, so the resynchronization ends with every tenant open.
#[sqlx::test(migrations = false)]
async fn a_tenant_closed_after_its_rebuild_is_swept_before_the_resynchronization_ends(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use std::time::Duration;
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    let first = Arc::new(std::sync::Mutex::new(None::<TenantId>));
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (replica, first, fired) = (Arc::clone(&replica), Arc::clone(&first), Arc::clone(&fired));
        replica.clone().on_build(move |built| {
            let mut first = first.lock().unwrap();
            match *first {
                None => *first = Some(built),
                // The second tenant's build starts: an event for the first, already published.
                Some(earlier) if earlier != built && !fired.swap(true, Ordering::SeqCst) => {
                    replica.invalidate(earlier, core_authz::snapshot::Generation::default());
                }
                Some(_) => {}
            }
        });
    }
    replica.load_all().await.unwrap();
    assert!(
        fired.load(Ordering::SeqCst),
        "an event closed a published tenant mid-loop"
    );
    for scope in [h.scope(&h.a).await, h.scope(&h.b).await] {
        assert!(
            replica.settled(scope.id(), Duration::ZERO).await,
            "the final sweep reopened every tenant"
        );
    }
}

/// Spec p2/31 R35: the events of one transaction stay per row, and reload the tenant once. A later
/// commit reloads it again, and a tenant's burst leaves the other tenant alone.
#[sqlx::test(migrations = false)]
async fn a_burst_of_events_reloads_a_tenant_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenants = TenantRegistry::new(h.db.clone());
    let collections = core_storage::UserCollections::new(h.db.clone(), Arc::new(crate::collections::Scopes(tenants)));
    collections.load().await.unwrap();
    let burst = async |rows: usize| {
        let scope = h.scope(&h.b).await;
        let mut tx =
            h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let context = kn_nats::EventContext::default();
        core_events::authz::changed(&h.emitter, &mut tx, &context, "field-types")
            .await
            .unwrap();
        let mut pending = Vec::new();
        for _ in 0..rows {
            let changed = ConfigChanged {
                collection: "field-types".into(),
                record_id: Uuid::now_v7(),
                change: ConfigChange::Updated,
                version: None,
                changed_fields: Vec::new(),
                parents: Default::default(),
            };
            pending.push(
                core_events::emit_config_changed(&h.emitter, &mut tx, &context, changed)
                    .await
                    .unwrap(),
            );
        }
        h.emitter.outbox().commit(tx, pending).await.unwrap()
    };

    let receipts = burst(5).await;
    assert_eq!(receipts.len(), 5, "the event stays per row");
    for receipt in &receipts {
        collections
            .apply(&core_events::local_echo(receipt).unwrap())
            .await
            .unwrap();
    }
    assert_eq!(collections.tenant_reads(), 1);

    for receipt in &burst(2).await {
        collections
            .apply(&core_events::local_echo(receipt).unwrap())
            .await
            .unwrap();
    }
    assert_eq!(collections.tenant_reads(), 2, "a later commit is not the same burst");
}

/// Spec p2/14 → The backstop refreshes in place: the periodic `reloaded` on a ready follower
/// compiles every tenant again without closing it. Ordinary reads through the production process
/// keep answering `200` at once while backstops run, the bundle is usable during each build, and
/// an unchanged tenant keeps its stamp (staging, 2026-12-02: each 10-minute backstop closed every
/// bundle for about a second, so requests waited, filled the tenant's slots and the next ones met
/// `503`).
#[sqlx::test(migrations = false)]
async fn a_backstop_reload_under_steady_reads_answers_no_503_and_no_stall(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use std::sync::atomic::AtomicBool;
    let h = Harness::new(pool, connect).await;
    let follower = Arc::clone(&h.running.authorization);
    let tenant = h.b.id;
    assert!(follower.settled(tenant, Duration::from_secs(10)).await);
    let stamp = follower.snapshot(tenant).unwrap().version;
    let builds = follower.full_build_count(tenant);
    let closed_during_build = Arc::new(AtomicBool::new(false));
    {
        let (weak, closed) = (Arc::downgrade(&follower), Arc::clone(&closed_during_build));
        follower.on_build(move |built| {
            if built == tenant
                && let Some(follower) = weak.upgrade()
                && follower.with_input(tenant, |_| ()).is_none()
            {
                closed.store(true, Ordering::SeqCst);
            }
        });
    }
    let stop = CancellationToken::new();
    let reads = {
        let stop = stop.clone();
        let paths = [
            format!("/{}/api/collection-definitions/users", h.b.slug),
            format!("/{}/api/users", h.b.slug),
            format!("/{}/api/me/ui-menus", h.b.slug),
        ];
        let h = &h;
        async move {
            let mut answers = Vec::new();
            while !stop.is_cancelled() {
                for path in &paths {
                    let started = std::time::Instant::now();
                    let (status, _) = h.get(path, &h.b, h.b.admin).await;
                    answers.push((path.clone(), status, started.elapsed()));
                }
            }
            answers
        }
    };
    let backstops = async {
        for _ in 0..5 {
            let reloaded = kn_nats::testing::reloaded_delivery();
            follower.observe(&reloaded).unwrap();
            assert!(
                follower.with_input(tenant, |_| ()).is_some(),
                "observing the backstop closes nothing"
            );
            follower.apply(&reloaded).await.unwrap();
        }
        stop.cancel();
    };
    let (answers, ()) = tokio::join!(reads, backstops);
    assert!(
        follower.full_build_count(tenant) >= builds + 5,
        "each backstop compiled the tenant"
    );
    assert!(
        !closed_during_build.load(Ordering::SeqCst),
        "the bundle stayed usable while its replacement compiled"
    );
    assert_eq!(
        follower.snapshot(tenant).unwrap().version,
        stamp,
        "unchanged inputs keep the stamp"
    );
    assert!(!answers.is_empty());
    for (path, status, took) in &answers {
        assert_eq!(*status, StatusCode::OK, "{path}");
        // A closed bundle made each read wait out the rebuild; an open one costs a read.
        assert!(*took < Duration::from_secs(1), "{path} took {took:?}");
    }
    assert_eq!(h.running.stop().await, kn_service::Exit::Clean);
}

/// Spec p2/14 → The backstop refreshes in place: a config event observed while the refresh
/// compiles closes the tenant, and the refresh's older build never reopens it; the event's own
/// rebuild does.
#[sqlx::test(migrations = false)]
async fn a_change_during_a_backstop_refresh_is_not_published_over(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::sync::atomic::AtomicBool;
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let scope = h.scope(&h.b).await;
    let tenant = scope.id();
    assert!(replica.settled(tenant, Duration::ZERO).await);
    let armed = Arc::new(AtomicBool::new(true));
    {
        let (weak, armed) = (Arc::downgrade(&replica), Arc::clone(&armed));
        replica.on_build(move |built| {
            if built == tenant
                && armed.swap(false, Ordering::SeqCst)
                && let Some(replica) = weak.upgrade()
            {
                // What `observe` does for an event on a compiler input of this tenant.
                replica.invalidate(tenant, core_authz::snapshot::Generation::default());
            }
        });
    }
    assert!(
        !replica.refresh(&scope).await.unwrap(),
        "a superseded refresh publishes nothing"
    );
    assert!(
        !replica.settled(tenant, Duration::ZERO).await,
        "the event's close stands over the older build"
    );
    // The backstop as a whole does not fail: the event's own handler owns the tenant.
    replica.load_all().await.unwrap();
    assert!(replica.settled(tenant, Duration::ZERO).await);
    replica.invalidate(tenant, core_authz::snapshot::Generation::default());
    assert!(replica.rebuild(&scope).await.unwrap());
    assert!(replica.settled(tenant, Duration::ZERO).await);
}

/// Spec p2/14 → Follower loss/gap: after an observed loss the follower is not ready, so its
/// `reloaded` still closes every tenant and resynchronizes into a new follower epoch; only the
/// ready follower's backstop refreshes in place.
#[sqlx::test(migrations = false)]
async fn a_reloaded_after_an_observed_loss_still_closes_and_resynchronizes(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let replica = Arc::new(TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    replica.load_all().await.unwrap();
    let tenant = h.b.id;
    let before = replica.snapshot(tenant).unwrap().version;
    replica.follower_lost();
    let reloaded = kn_nats::testing::reloaded_delivery();
    replica.observe(&reloaded).unwrap();
    assert!(
        !replica.settled(tenant, Duration::ZERO).await,
        "a lost follower stays closed"
    );
    replica.apply(&reloaded).await.unwrap();
    assert!(replica.settled(tenant, Duration::ZERO).await);
    let after = replica.snapshot(tenant).unwrap().version;
    assert!(
        after.follower_epoch > before.follower_epoch,
        "recovery never reuses a pre-loss stamp"
    );
}
