//! Actual lifecycle dispatcher/SQL snapshot races on independent authorization replicas.

use super::*;
use core_authz::runtime::TenantAuthorization;
use core_query::CollectionSnapshotSource as _;
use kn_nats::config::{ConfigChange, ConfigDelivery, ConfigDispatcher};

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

fn changed(h: &Harness) -> ConfigDelivery {
    kn_nats::testing::config_delivery(
        "profile-system-permissions",
        Some(h.b.id),
        Uuid::now_v7(),
        ConfigChange::Updated,
    )
}

async fn wait_for_both_profile_reads(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let blocked: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query = 'SELECT id FROM profile WHERE tenant_id = $1 ORDER BY id'")
                .fetch_one(&mut admin).await.unwrap();
            if blocked >= 2 { break; }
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
    let original = replicas[0].snapshot(h.b.id).unwrap().version;
    let scope = h.scope(&h.b).await;
    let mut reader = h.db.begin_tenant(&scope).await.unwrap();
    let cached_principal = core_authz::principal::read(&mut reader, h.b.admin, false)
        .await
        .unwrap()
        .unwrap();
    reader.rollback().await.unwrap();
    assert_eq!(
        replicas[0].permissions(&cached_principal, Default::default()).unwrap()["objectPermissions"]["users"]["canRead"],
        true
    );

    let dispatchers: Vec<_> = replicas.iter().map(|replica| dispatcher(&h, replica)).collect();

    // A relation lock pauses each real RR loader after its revision read, without any
    // production debug callback. Local echo and stream duplicate the same event while
    // these builds are pending: neither duplicate may cancel its own in-flight rebuild.
    let mut held =
        h.db.begin_platform("test: pause both authorization builders")
            .await
            .unwrap();
    sqlx::query("LOCK TABLE profile IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let event = changed(&h);
    let tasks: Vec<_> = dispatchers
        .iter()
        .cloned()
        .map(|dispatcher| {
            let event = event.clone();
            tokio::spawn(async move { dispatcher.deliver(event).await })
        })
        .collect();
    wait_for_both_profile_reads(&h).await;
    for replica in &replicas {
        replica.observe(&event).unwrap();
    }
    held.rollback().await.unwrap();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    for replica in &replicas {
        assert_eq!(
            replica.snapshot(h.b.id).unwrap().version.generation,
            original.generation
        );
        assert!(
            replica
                .with_input(h.b.id, |input| input.profiles[&profile]
                    .permissions
                    .contains("MANAGE_USERS"))
                .unwrap()
        );
    }

    let mut held = h.db.begin_platform("test: pause obsolete snapshots").await.unwrap();
    sqlx::query("LOCK TABLE profile IN ACCESS EXCLUSIVE MODE")
        .execute(held.conn())
        .await
        .unwrap();
    let old_event = changed(&h);
    let old_tasks: Vec<_> = dispatchers
        .iter()
        .cloned()
        .map(|dispatcher| {
            let event = old_event.clone();
            tokio::spawn(async move { dispatcher.deliver(event).await })
        })
        .collect();
    wait_for_both_profile_reads(&h).await;
    let scope = h.scope(&h.b).await;
    let mut writer = h.db.begin_tenant(&scope).await.unwrap();
    sqlx::query("DELETE FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 AND permission_name <> 'API_ACCESS'")
        .bind(h.b.uuid()).bind(profile).execute(writer.conn()).await.unwrap();
    let receipt = core_events::authz::changed(
        &h.emitter,
        &mut writer,
        &kn_nats::EventContext::default(),
        "profile-system-permissions",
    )
    .await
    .unwrap()
    .unwrap();
    h.emitter.outbox().commit(writer, vec![receipt]).await.unwrap();
    let revoke = changed(&h);
    for replica in &replicas {
        replica.observe(&revoke).unwrap();
    }
    held.rollback().await.unwrap();
    for task in old_tasks {
        assert!(
            task.await.unwrap().is_err(),
            "old RR snapshot must not publish after revoke observation"
        );
    }
    for replica in &replicas {
        assert!(
            replica.snapshot(h.b.id).is_none(),
            "no retained metadata/policy pair may reopen admission"
        );
        assert!(replica.with_input(h.b.id, |_| ()).is_none());
    }
    for (replica, dispatcher) in replicas.iter().zip(&dispatchers) {
        dispatcher.deliver(revoke.clone()).await.unwrap();
        assert!(replica.snapshot(h.b.id).unwrap().version.generation > original.generation);
        assert_eq!(
            replica.permissions(&cached_principal, Default::default()).unwrap()["objectPermissions"]["users"]["canRead"],
            false,
            "retained principal permission booleans cannot restore revoked grants"
        );
        assert!(
            !replica
                .with_input(h.b.id, |input| input.profiles[&profile]
                    .permissions
                    .contains("MANAGE_USERS"))
                .unwrap()
        );
    }
}
