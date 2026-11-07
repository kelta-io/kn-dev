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
    let mut tx = h.db.begin_tenant(&scope).await.unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("DELETE FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2 AND permission_name <> 'API_ACCESS'")
        .bind(h.b.uuid()).bind(profile).execute(tx.conn()).await.unwrap();
    let receipt = core_events::authz::changed(
        &h.emitter,
        &mut tx,
        &EventContext {
            correlation_id: None,
            user_id: Some(h.b.admin),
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
