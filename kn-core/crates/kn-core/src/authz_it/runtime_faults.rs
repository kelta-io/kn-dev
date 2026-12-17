//! Real two-Core follower-loss and durable revocation regression (P2/14).

use super::*;
use kn_nats::{EventContext, Nats, NatsOptions};

async fn users(h: &Harness, running: &Running) -> (StatusCode, Value) {
    let path = api_path(&h.b, "users");
    let assertion = running.assertion(h.b.uuid(), Some(h.b.admin), "GET", &path);
    read(
        h.http
            .get(running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .send()
            .await
            .unwrap(),
    )
    .await
}

#[sqlx::test(migrations = false)]
async fn two_core_replicas_close_on_observed_loss_and_recover_to_committed_revoke(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::private(pool, connect).await;
    let second_nats = Nats::connect(&h._server.config(), "authz-second-core", NatsOptions::default()).unwrap();
    second_nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let second = Running::start(h.db.clone(), second_nats.clone()).await;
    second.wait_ready().await;
    for running in [&h.running, &second] {
        let (status, body) = users(&h, running).await;
        assert_eq!(status, StatusCode::OK, "warm grant on both replicas: {body}");
    }

    let server = h._server.clone();
    tokio::task::spawn_blocking(move || server.private().stop())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while h.nats.is_connected() || second_nats.is_connected() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Observe fail-closed HTTP before the write: the outage itself must close admission,
    // rather than merely allowing requests until an eventual revocation event arrives.
    for running in [&h.running, &second] {
        let (status, body) = users(&h, running).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "observed loss: {body}");
    }

    let scope = h.scope(&h.b).await;
    let profile = h.profile(&h.b, "System Administrator").await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("DELETE FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 AND permission_name <> 'API_ACCESS'")
        .bind(h.b.uuid()).bind(profile).execute(tx.conn()).await.unwrap();
    let receipt = core_events::authz::changed(
        &h.emitter,
        &mut tx,
        &EventContext {
            correlation_id: None,
            user_id: Some(h.b.admin),
            org_node: None,
        },
        "profile-system-permissions",
    )
    .await
    .unwrap()
    .unwrap();
    h.emitter.outbox().commit(tx, vec![receipt]).await.unwrap();
    for running in [&h.running, &second] {
        assert_eq!(users(&h, running).await.0, StatusCode::SERVICE_UNAVAILABLE);
    }

    let server = h._server.clone();
    tokio::task::spawn_blocking(move || server.private().start_again())
        .await
        .unwrap();
    h.nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    second_nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    for running in [&h.running, &second] {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let (status, body) = users(&h, running).await;
                if status == StatusCode::FORBIDDEN {
                    break;
                }
                assert_eq!(
                    status,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "recovery may stay closed but must never briefly readmit the revoked user: {body}"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// Kn-dev spec p4/11 (found by its tests): a definition write's field check, made after the
/// access stage, found no usable bundle when a revision had just advanced (a module install does
/// that) and answered it as a refusal: an allowed admin got `403 FORBIDDEN` for a moment. A
/// bundle that is not usable is no refusal: the answer is `None`, which the record entry serves
/// as `503 DATABASE_BUSY` and retries within its wait.
#[sqlx::test(migrations = false)]
async fn a_bundle_being_rebuilt_is_no_refusal_of_a_definition_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let nats = Nats::connect(&h._server.config(), "definition-refused", NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let authorization = Arc::new(core_authz::runtime::TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        nats,
    ));
    let admin = core_identity_data::me::Principal {
        tenant_id: h.b.id,
        user_id: h.b.admin,
        email: None,
        user_type: "INTERNAL".into(),
        status: "ACTIVE".into(),
        status_changed_at: jiff::Timestamp::UNIX_EPOCH,
        retired_at: None,
        email_verified_at: None,
        profile_id: Some(h.profile(&h.b, "System Administrator").await),
        profile_name: None,
        display_name: "Admin".into(),
        system_permissions: Default::default(),
        platform_admin: false,
        delegation: None,
        read_only_system: std::collections::BTreeSet::new(),
        read_intent: false,
        staff: None,
        credential: None,
        assignment: None,
    };
    // Never loaded: no usable bundle.
    assert_eq!(authorization.definition_refused(&admin, "things", None, None), None);
    authorization.load_all().await.unwrap();
    assert_eq!(
        authorization.definition_refused(&admin, "things", None, None),
        Some(false),
        "a usable bundle answers: the administrator's profile is the governance tier"
    );
    // The revision advances, as a module install's does: the bundle is no longer usable until it
    // is rebuilt, and nothing may be refused meanwhile.
    authorization.invalidate(
        h.b.id,
        core_authz::snapshot::Generation::new(core_authz::snapshot::MAX_GENERATION as i64).unwrap(),
    );
    assert_eq!(authorization.definition_refused(&admin, "things", None, None), None);
}
