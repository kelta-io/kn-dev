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
    let engine =
        core_query::Engine::new(h.pipeline.clone(), collections.clone()).with_metadata_source(authorization.clone());
    let realtime = crate::realtime::service(
        core_authz::RecordGate::new(auth, h.db.clone()).with_authorization(authorization.clone()),
        engine,
        h.db.clone(),
        settings.clone(),
        tenants.clone(),
    );
    crate::settings::follow_authorization(
        crate::settings::authorization_dispatcher(&settings, &tenants, &collections, authorization, &realtime),
        authorization,
    )
}

async fn signal(h: &Harness, record: Uuid) -> ConfigDelivery {
    let scope = h.scope(&h.b).await;
    let mut tx = h.db.begin_tenant(&scope).await.unwrap();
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

async fn wait_for_profile_reads(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let blocked: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query = 'SELECT id FROM profile WHERE tenant_id = $1 ORDER BY id'")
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
    let h = Harness::new(pool, connect).await;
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
    let mut reader = h.db.begin_tenant(&scope).await.unwrap();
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
    sqlx::query("LOCK TABLE profile IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let event = signal(&h, grant).await;
    wait_for_profile_reads(&h).await;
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
    let mut held = h.db.begin_platform("test: pause obsolete RR snapshots").await.unwrap();
    sqlx::query("LOCK TABLE profile IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let old = signal(&h, grant).await;
    wait_for_profile_reads(&h).await;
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
    let mut writer = h.db.begin_tenant(&scope).await.unwrap();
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
            replica.permissions(&cached, Default::default()).unwrap()["objectPermissions"]["users"],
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
    tokio::task::spawn_blocking(move || server.restart()).await.unwrap();
    h.nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while readiness.iter().any(|ready| ready.load(Ordering::SeqCst) == 0) {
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
