//! Kn-dev spec p10/16 R40 through the real write path and the audit relay: a connector's enable,
//! disable and mode change, the webhook secret's set, and the coalesced refused-inbound window.

use super::*;
use crate::connectors::{ATTEMPT_KIND, refused};

const CONNECTORS: &str = "connectors";
const CREDENTIALS: &str = "credentials";

fn connector(name: &str) -> Value {
    json!({"data": {"type": CONNECTORS, "attributes": {
        "name": name, "displayName": name, "kind": "module", "module": "conformance-stub", "port": "conformance-stub.connector",
        "operations": [{"key": "echo", "idempotent": true,
                        "double": {"examples": [], "default": {"status": 200, "body": {}}}}],
    }}})
}

async fn change(h: &Harness, id: &str, attributes: Value) {
    let body = json!({"data": {"type": CONNECTORS, "id": id, "attributes": attributes}});
    let (status, answer) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("{CONNECTORS}/{id}")),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

/// The audit rows of `event_type` of tenant b, waiting for `expected` of them.
async fn audited(h: &Harness, event_type: &str, expected: usize) -> Vec<(String, Option<String>, Value)> {
    let mut rows = Vec::new();
    for _ in 0..150 {
        let mut admin = h.tdb.admin().await;
        rows = sqlx::query_as(
            "SELECT event_type, target_id, details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 \
             ORDER BY occurred_at, id",
        )
        .bind(h.b.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if rows.len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

/// R40: enabled, mode-changed and disabled are audit events naming the connector; a create that is
/// disabled writes none.
#[sqlx::test(migrations = false)]
async fn enable_disable_and_mode_changes_are_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, CONNECTORS),
            &h.b,
            Some(h.b.admin),
            Some(connector("audited")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    change(&h, &id, json!({"enabled": true})).await;
    change(&h, &id, json!({"mode": "double"})).await;
    change(&h, &id, json!({"enabled": false})).await;
    for (event, expected) in [
        ("connector.enabled", 1),
        ("connector.mode-changed", 1),
        ("connector.disabled", 1),
    ] {
        let rows = audited(&h, event, expected).await;
        assert_eq!(rows.len(), expected, "{event}: {rows:?}");
        assert_eq!(rows[0].1.as_deref(), Some(id.as_str()), "{rows:?}");
        assert_eq!(rows[0].2["connector"], json!("audited"), "{rows:?}");
    }
    let mode = audited(&h, "connector.mode-changed", 1).await;
    assert_eq!(mode[0].2["to"], json!("double"), "{mode:?}");
}

/// R40: setting a `connector-webhook-secret` credential's secret writes `connector-webhook-secret.set`
/// naming the connector and never the key.
#[sqlx::test(migrations = false)]
async fn the_webhook_secret_set_is_audited_without_the_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let canary = "k-audit-canary-0123456789";
    let body = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": "hook-secret", "credentialType": "connector-webhook-secret",
        "properties": {"connector": "audited", "scheme": "shared-secret-header"},
        "secret": {"key": canary},
    }}});
    let (status, answer) = h
        .call(
            Method::POST,
            &api_path(&h.b, CREDENTIALS),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let rows = audited(&h, "connector-webhook-secret.set", 1).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].2["connector"], json!("audited"), "{rows:?}");
    assert!(!format!("{rows:?}").contains(canary));
}

/// R40: refused deliveries of one connector write the first event, count the rest in the window's
/// row, schedule one `refused-close` job, and the close writes one closed event with the count.
#[sqlx::test(migrations = false)]
async fn refused_deliveries_are_coalesced_per_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.b).await;
    let queue = kn_jobs::JobQueue::core();
    for _ in 0..5 {
        refused::record_in(&h.db, &h.emitter, &queue, &scope, "screening", 300)
            .await
            .unwrap();
    }
    refused::record_in(&h.db, &h.emitter, &queue, &scope, "other", 300)
        .await
        .unwrap();
    let mut admin = h.tdb.admin().await;
    let repeats: i32 = sqlx::query_scalar(
        "SELECT repeats FROM connector_inbound_audit WHERE tenant_id = $1 AND connector = 'screening'",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(repeats, 5, "the window counts every refusal, the first included");
    let closers: i64 = sqlx::query_scalar("SELECT count(*) FROM job_queue WHERE kind = $1 AND payload ->> 'task' = $2")
        .bind(ATTEMPT_KIND)
        .bind(refused::CLOSE_TASK)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(closers, 2, "one close job per connector window, not per refusal");
    let first = audited(&h, "connector-inbound.refused", 2).await;
    assert_eq!(first.len(), 2, "one first event per connector: {first:?}");

    refused::close_in(&h.db, &h.emitter, &scope, "screening").await.unwrap();
    let all = audited(&h, "connector-inbound.refused", 3).await;
    assert_eq!(all.len(), 3, "{all:?}");
    let closed = all
        .iter()
        .find(|(_, target, details)| target.as_deref() == Some("screening") && details["repeats"].is_number())
        .expect("a closed event");
    assert_eq!(closed.2["repeats"], json!(5), "{closed:?}");
    // The window's row is gone; closing again writes nothing.
    refused::close_in(&h.db, &h.emitter, &scope, "screening").await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM connector_inbound_audit WHERE connector = 'screening'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
    // A new refusal opens a new window with a new first event.
    refused::record_in(&h.db, &h.emitter, &queue, &scope, "screening", 300)
        .await
        .unwrap();
    assert_eq!(audited(&h, "connector-inbound.refused", 4).await.len(), 4);
}

/// R29, R42: a flow run whose run-as lacks `CALL_CONNECTORS` fails `Connector.Forbidden`, definite,
/// before any request row; one that holds it passes; a run with no user is forbidden.
#[sqlx::test(migrations = false)]
async fn a_run_as_without_call_connectors_is_forbidden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h
        .post(&h.b, h.b.admin, "profiles", json!({"name": "Connector Caller"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in ["API_ACCESS", "CALL_CONNECTORS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.b, h.b.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let caller = h.user(&h.b, "caller@tenant-b.example.com", "Connector Caller").await;
    let (records, _) = super::run_identity::state(&h).await;
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let root = kn_jobs::NodeContext::narrowed(&mut tx, h.b.uuid(), None, jiff::Timestamp::now())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let parameters = json!({});
    let check = |actor: Option<Uuid>| {
        let (records, scope, db) = (records.clone(), &scope, h.db.clone());
        let parameters = &parameters;
        async move {
            let call = core_flow_runs::ToolCall {
                tenant: scope,
                run_id: Uuid::now_v7(),
                step_id: Uuid::now_v7(),
                call_id: Uuid::now_v7(),
                flow_id: None,
                record: None,
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                root_run_id: Uuid::now_v7(),
                actor,
                parameters,
                written: Some(parameters),
                context: Some(root),
                actor_via: None,
            };
            crate::connectors::flow_tool::run_as_may_call(&records, &db, &call).await
        }
    };
    check(Some(caller)).await.expect("a run-as with CALL_CONNECTORS passes");
    // The permission is granted on purpose: not even the administrator profile holds it.
    for actor in [Some(h.b.admin), Some(member), None] {
        let error = check(actor).await.expect_err("forbidden");
        assert_eq!(error.name, "Connector.Forbidden", "{error:?}");
        assert!(error.definite, "{error:?}");
    }
    let rows: i64 = h
        .count("SELECT count(*) FROM connector_request WHERE tenant_id = $1", &h.b)
        .await;
    assert_eq!(rows, 0, "no request row before the check passes");
}
