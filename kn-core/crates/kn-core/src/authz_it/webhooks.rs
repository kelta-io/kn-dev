//! Inbound webhooks (kn-dev spec p3/14) through the real core router, PostgreSQL and NATS: the
//! receiver's order of checks and answers (C7–C11), the run it starts (C9, C10, C12), what it
//! logs (C13), the `webhook-secret` credential's checks (C3, C4) and the trigger's access
//! attribute (C1).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use core_flows::webhooks::signature;
use std::collections::BTreeMap;

use futures::future::join_all;

use super::apply_prereqs::pat;
use super::vault::Lines;
use super::*;

const CREDENTIALS: &str = "credentials";
const NOT_PERMITTED: &str = "runAsNotPermitted";
const SECRET_POINTER: &str = "/data/attributes/trigger/config/secret";

/// A signing secret: its `whsec_` form and its key.
fn secret(seed: u8) -> (String, Vec<u8>) {
    let key: Vec<u8> = (0..32).map(|i| seed.wrapping_add(i)).collect();
    (format!("whsec_{}", STANDARD.encode(&key)), key)
}

fn passing() -> Value {
    json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}})
}

fn webhook_trigger(credential: &str) -> Value {
    json!({"type": "webhook", "config": {"secret": credential}})
}

fn flow_body(name: &str, attributes: Value) -> Value {
    let mut base = json!({
        "name": name,
        "displayName": "Webhook flow",
        "definition": passing(),
    });
    for (key, value) in attributes.as_object().unwrap() {
        base[key] = value.clone();
    }
    json!({"data": {"type": "flows", "attributes": base}})
}

fn credential_body(name: &str, flow: &str, key: Option<&str>) -> Value {
    let mut attributes = json!({
        "name": name,
        "credentialType": "webhook-secret",
        "properties": {"flow": flow},
    });
    if let Some(key) = key {
        attributes["secret"] = json!({"key": key});
    }
    json!({"data": {"type": CREDENTIALS, "attributes": attributes}})
}

fn problems(body: &Value) -> Vec<(String, String)> {
    body["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .map(|error| {
                    (
                        error["source"]["pointer"].as_str().unwrap_or_default().to_owned(),
                        error["code"].as_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// One delivery's parts; [`Delivery::signed`] signs it with `key`.
#[derive(Clone)]
struct Delivery {
    id: String,
    timestamp: String,
    signature: String,
    body: Vec<u8>,
    content_type: &'static str,
    extra: Vec<(&'static str, String)>,
}

impl Delivery {
    fn signed(key: &[u8], id: &str, body: &[u8]) -> Self {
        Self::signed_at(key, id, now(), body)
    }

    fn signed_at(key: &[u8], id: &str, at: i64, body: &[u8]) -> Self {
        let timestamp = at.to_string();
        Self {
            id: id.to_owned(),
            signature: signature::sign(key, id, &timestamp, body),
            timestamp,
            body: body.to_vec(),
            content_type: "application/json",
            extra: Vec::new(),
        }
    }
}

impl Harness {
    /// `delivery` to `/{slug}/hooks/{flow}`, signed by the edge for `tenant` without a user.
    async fn deliver(&self, tenant: &T, flow: &str, delivery: &Delivery) -> reqwest::Response {
        let path = format!("/{}/hooks/{flow}", tenant.slug);
        let assertion = self.running.assertion(tenant.uuid(), None, "POST", &path);
        let mut request = self
            .http
            .post(self.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("content-type", delivery.content_type)
            .header(signature::ID, &delivery.id)
            .header(signature::TIMESTAMP, &delivery.timestamp)
            .header(signature::SIGNATURE, &delivery.signature);
        for (name, value) in &delivery.extra {
            request = request.header(*name, value);
        }
        request.body(delivery.body.clone()).send().await.unwrap()
    }

    /// A `webhook-secret` credential bound to `flow`, set to `key` as `user`: its id.
    async fn webhook_secret(&self, tenant: &T, user: Uuid, name: &str, flow: &str, key: &str) -> String {
        let path = api_path(tenant, CREDENTIALS);
        let body = credential_body(name, flow, Some(key));
        let (status, body) = self.call(Method::POST, &path, tenant, Some(user), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// An active webhook flow `name` verified by `credential`, running as `run_as`: its id.
    async fn webhook_flow(&self, tenant: &T, name: &str, credential: &str, run_as: &str, extra: Value) -> String {
        let mut attributes = json!({"trigger": webhook_trigger(credential), "runAs": run_as, "active": true});
        for (key, value) in extra.as_object().unwrap() {
            attributes[key] = value.clone();
        }
        let path = api_path(tenant, "flows");
        let body = flow_body(name, attributes);
        let (status, body) = self
            .call(Method::POST, &path, tenant, Some(tenant.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// Waits until the receiver knows `flow`: a signed delivery whose body is no object answers
    /// `400` once the registry has the flow, `401` before. It writes the credential's use.
    async fn until_known(&self, tenant: &T, flow: &str, key: &[u8]) {
        for attempt in 0..100 {
            let probe = Delivery::signed(key, &format!("probe-{attempt}"), b"[]");
            if self.deliver(tenant, flow, &probe).await.status() == StatusCode::BAD_REQUEST {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the receiver never learned {flow}");
    }

    async fn runs_of(&self, tenant: &T, flow: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM flow_run WHERE tenant_id = $1 AND flow_name = $2")
            .bind(tenant.uuid())
            .bind(flow)
            .fetch_one(&mut self.tdb.admin().await)
            .await
            .unwrap()
    }

    /// What the credential `name` recorded of its use: `lastUsedAt` set, read windows.
    async fn uses_of(&self, tenant: &T, name: &str) -> (bool, i64) {
        let mut admin = self.tdb.admin().await;
        let used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM credential_state s JOIN credential c ON c.id = s.credential_id \
             WHERE c.tenant_id = $1 AND c.name = $2 AND s.last_used_at IS NOT NULL)",
        )
        .bind(tenant.uuid())
        .bind(name)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        let windows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM credential_read_window WHERE tenant_id = $1 AND credential_name = $2",
        )
        .bind(tenant.uuid())
        .bind(name)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        (used, windows)
    }
}

const ADMIN: &str = "admin@tenant-a.example.com";

/// An answer's headers (but `date` and `x-request-id`) and body.
type Answer = (Vec<(String, String)>, Vec<u8>);

/// The answer's status, its headers but `date` and `x-request-id`, and its body.
async fn answer(response: reqwest::Response) -> (StatusCode, Vec<(String, String)>, Vec<u8>) {
    let status = response.status();
    assert!(
        response.headers().contains_key("x-request-id"),
        "every answer has X-Request-Id"
    );
    let mut headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "date" | "x-request-id"))
        .map(|(name, value)| (name.as_str().to_owned(), value.to_str().unwrap_or_default().to_owned()))
        .collect();
    headers.sort();
    let body = response.bytes().await.unwrap().to_vec();
    (status, headers, body)
}

/// C9, C10, C12, C5: a verified delivery answers `202` with no body and starts one `QUEUED` run
/// on the flow, as its run-as user, at chain depth 0, with the delivery's trigger and input; the
/// credential records its use; a redelivery of the id starts nothing.
#[sqlx::test(migrations = false)]
async fn a_verified_delivery_starts_one_run_as_the_run_as_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(1);
    let credential = h
        .webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;

    let body = br#"{"order": 7, "lines": [1, 2]}"#;
    let (status, headers, answered) =
        answer(h.deliver(&h.a, "orders", &Delivery::signed(&key, "msg_1", body)).await).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(answered.is_empty(), "202 has no body");
    assert!(!headers.iter().any(|(name, _)| name == "content-type"), "{headers:?}");
    let (trigger, input, source, depth, actor, delivery): (Value, Value, String, i32, Uuid, String) = sqlx::query_as(
        "SELECT trigger, input, actor_source, depth, actor_id, trigger_delivery FROM flow_run \
         WHERE tenant_id = $1 AND flow_name = 'orders'",
    )
    .bind(h.a.uuid())
    .fetch_one(&mut h.tdb.admin().await)
    .await
    .unwrap();
    assert_eq!(trigger["type"], json!("webhook"), "{trigger}");
    assert_eq!(trigger["webhookId"], json!("msg_1"), "{trigger}");
    assert!(
        trigger["sentAt"].is_string() && trigger["receivedAt"].is_string(),
        "{trigger}"
    );
    assert_eq!(input, json!({"order": 7, "lines": [1, 2]}));
    assert_eq!((source.as_str(), depth, actor), ("RUN_AS", 0, h.a.admin));
    assert_eq!(delivery, "msg_1");
    let (used, windows) = h.uses_of(&h.a, "orders-secret").await;
    assert!(used && windows == 1, "a verified read is recorded: {used} {windows}");
    let audits = audit_reads(&h, &h.a, &credential).await;
    assert!(!audits.is_empty(), "the window's first entry is audited");
    assert_eq!(audits[0]["capability"], json!("flows.webhook"), "{audits:?}");

    // C10: a sender's retry keeps its id and starts nothing.
    let again = h.deliver(&h.a, "orders", &Delivery::signed(&key, "msg_1", body)).await;
    assert_eq!(again.status(), StatusCode::ACCEPTED);
    assert_eq!(h.runs_of(&h.a, "orders").await, 1);
}

async fn audit_reads(h: &Harness, tenant: &T, credential: &str) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    for _ in 0..150 {
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND target_id = $2 \
             AND event_type = 'vault-credential.read' ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
        .bind(credential)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if !rows.is_empty() {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Vec::new()
}

/// C10: deliveries of one id at once start one run, and each answers `202`.
#[sqlx::test(migrations = false)]
async fn concurrent_deliveries_of_one_id_start_one_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(2);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;
    let delivery = Delivery::signed(&key, "msg_same", br#"{"n": 1}"#);
    let answers = join_all((0..8).map(|_| h.deliver(&h.a, "orders", &delivery))).await;
    for response in answers {
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }
    assert_eq!(h.runs_of(&h.a, "orders").await, 1);
}

/// C8, C11, C5: every failure of the headers, the flow or the signature answers the same `401`
/// (problem document, `WWW-Authenticate: StandardWebhooks`), and none of them writes a run, the
/// credential's `lastUsedAt`, a read window or an audit entry.
#[sqlx::test(migrations = false)]
async fn nothing_is_written_before_authentication(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(3);
    let (probe_whsec, probe_key) = secret(4);
    let credential = h
        .webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.webhook_secret(&h.a, h.a.admin, "probe-secret", "probe", &probe_whsec)
        .await;
    h.webhook_flow(&h.a, "probe", "probe-secret", ADMIN, json!({})).await;
    // The registry re-reads the tenant's flows on each change: once it has `probe`, it has
    // `orders`.
    h.until_known(&h.a, "probe", &probe_key).await;

    let body = br#"{"order": 1}"#;
    let (_, wrong) = secret(9);
    let good = Delivery::signed(&key, "msg_1", body);
    let mut cases = vec![
        ("another key", Delivery::signed(&wrong, "msg_1", body)),
        // Twice the 300 s tolerance either way: the cases are signed here and delivered in turn,
        // so an edge value would drift into the window on a loaded runner. The edges themselves
        // are `core_flows::webhooks::signature`'s fixed-clock test.
        ("stale", Delivery::signed_at(&key, "msg_1", now() - 600, body)),
        ("ahead", Delivery::signed_at(&key, "msg_1", now() + 600, body)),
        (
            "other body",
            Delivery {
                body: br#"{"order": 2}"#.to_vec(),
                ..good.clone()
            },
        ),
        (
            "other id",
            Delivery {
                id: "msg_2".into(),
                ..good.clone()
            },
        ),
        (
            "no v1",
            Delivery {
                signature: good.signature.replacen("v1,", "v2,", 1),
                ..good.clone()
            },
        ),
        (
            "short tag",
            Delivery {
                signature: "v1,AAAA".into(),
                ..good.clone()
            },
        ),
        (
            "bad id",
            Delivery {
                id: "msg 1".into(),
                ..good.clone()
            },
        ),
        (
            "signed timestamp",
            Delivery {
                timestamp: format!("+{}", good.timestamp),
                ..good.clone()
            },
        ),
    ];
    let mut repeated = good.clone();
    repeated.extra.push((signature::ID, "msg_1".into()));
    cases.push(("repeated id", repeated));
    let mut answers = Vec::new();
    for (case, delivery) in &cases {
        let response = h.deliver(&h.a, "orders", delivery).await;
        let (status, headers, body) = answer(response).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{case}");
        answers.push((case.to_string(), headers, body));
    }
    // An unknown name and another tenant's flow answer alike.
    for (case, tenant, flow) in [("unknown", &h.a, "nobody"), ("other tenant", &h.b, "orders")] {
        let (status, headers, body) = answer(h.deliver(tenant, flow, &good).await).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{case}");
        answers.push((case.to_owned(), headers, body));
    }
    let (_, headers, body) = &answers[0];
    assert!(
        headers.contains(&("www-authenticate".into(), "StandardWebhooks".into())),
        "{headers:?}"
    );
    assert!(headers.contains(&("content-type".into(), "application/problem+json".into())));
    let document: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(
        document,
        json!({"type": "about:blank", "title": "Unauthorized", "status": 401})
    );
    for (case, other_headers, other_body) in &answers {
        assert_eq!((other_headers, other_body), (headers, body), "{case}");
    }
    assert_eq!(h.runs_of(&h.a, "orders").await, 0);
    assert_eq!(h.uses_of(&h.a, "orders-secret").await, (false, 0));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND target_id = $2 \
         AND event_type = 'vault-credential.read'",
    )
    .bind(h.a.uuid())
    .bind(&credential)
    .fetch_one(&mut h.tdb.admin().await)
    .await
    .unwrap();
    assert_eq!(audited, 0);
}

/// C5: a delivery signed with another key opens the secret and writes nothing: no `lastUsedAt`,
/// no read window, no audit entry, no run. (The `ok` and `refused` counts are a global meter's;
/// `vault::capability`'s tests own the counter.)
#[sqlx::test(migrations = false)]
async fn a_refused_verification_leaves_last_used_and_the_audit_unchanged(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(5);
    let credential = h
        .webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;
    // The probe verified: reset its record of use to see the refusal's.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE credential_state SET last_used_at = NULL WHERE tenant_id = $1")
        .bind(h.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let audits_before = audit_reads(&h, &h.a, &credential).await.len();
    let windows_before = h.uses_of(&h.a, "orders-secret").await.1;
    let (_, wrong) = secret(6);
    for n in 0..3 {
        let refused = h
            .deliver(
                &h.a,
                "orders",
                &Delivery::signed(&wrong, &format!("msg_{n}"), br#"{"a": 1}"#),
            )
            .await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(h.uses_of(&h.a, "orders-secret").await, (false, windows_before));
    assert_eq!(audit_reads(&h, &h.a, &credential).await.len(), audits_before);
    assert_eq!(h.runs_of(&h.a, "orders").await, 0);
}

/// C8 (c): the receiver looks a flow up in memory; a name it does not know answers `401` while
/// every table a lookup would read is locked, and a known one waits on them.
#[sqlx::test(migrations = false)]
async fn an_unknown_name_reads_no_database(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(7);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;
    let mut lock = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut lock).await.unwrap();
    sqlx::query(
        "LOCK TABLE flow, flow_run, credential, credential_secret, credential_state, credential_read_window \
         IN ACCESS EXCLUSIVE MODE",
    )
    .execute(&mut lock)
    .await
    .unwrap();
    let delivery = Delivery::signed(&key, "msg_1", br#"{"a": 1}"#);
    let unknown = tokio::time::timeout(Duration::from_secs(5), h.deliver(&h.a, "nobody", &delivery))
        .await
        .expect("an unknown name answers without the database");
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
    let known = tokio::time::timeout(Duration::from_secs(1), h.deliver(&h.a, "orders", &delivery)).await;
    assert!(known.is_err(), "a known name reads its credential");
    sqlx::query("ROLLBACK").execute(&mut lock).await.unwrap();
}

/// C8 (c), rule 3: the registry changes only on `ConfigChanged`: a flow activated behind the
/// pipeline's back stays unknown until a write of `flows` broadcasts.
#[sqlx::test(migrations = false)]
async fn the_registry_changes_only_on_config_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(8);
    let (probe_whsec, probe_key) = secret(10);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    let orders = h
        .webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({"active": false}))
        .await;
    h.webhook_secret(&h.a, h.a.admin, "probe-secret", "probe", &probe_whsec)
        .await;
    h.webhook_flow(&h.a, "probe", "probe-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "probe", &probe_key).await;
    sqlx::query("UPDATE flow SET active = true WHERE tenant_id = $1 AND name = 'orders'")
        .bind(h.a.uuid())
        .execute(&mut h.tdb.admin().await)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let delivery = Delivery::signed(&key, "msg_1", br#"{"a": 1}"#);
    assert_eq!(
        h.deliver(&h.a, "orders", &delivery).await.status(),
        StatusCode::UNAUTHORIZED,
        "no ConfigChanged, no registry change"
    );
    let edit = json!({"data": {"type": "flows", "id": orders, "attributes": {"description": "Takes orders"}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.a, &format!("flows/{orders}")),
            &h.a,
            Some(h.a.admin),
            Some(edit),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.until_known(&h.a, "orders", &key).await;
    assert_eq!(
        h.deliver(&h.a, "orders", &delivery).await.status(),
        StatusCode::ACCEPTED
    );
}

/// C8 (b): over `flows.webhook.max-concurrent-verifications` in flight the answer is `503` with
/// `Retry-After: 1`, before the flow is looked up (an unknown name answers it too).
#[sqlx::test(migrations = false)]
async fn verifications_over_the_cap_answer_503_before_any_lookup(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("flows.webhook.max-concurrent-verifications", "1")]).await;
    let (whsec, key) = secret(11);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;
    let mut lock = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut lock).await.unwrap();
    sqlx::query("LOCK TABLE credential IN ACCESS EXCLUSIVE MODE")
        .execute(&mut lock)
        .await
        .unwrap();
    let held = Delivery::signed(&key, "msg_held", br#"{"a": 1}"#);
    let waiting = h.deliver(&h.a, "orders", &held);
    let busy = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let delivery = Delivery::signed(&key, "msg_busy", br#"{"a": 1}"#);
        let answer = answer(h.deliver(&h.a, "nobody", &delivery).await).await;
        sqlx::query("ROLLBACK").execute(&mut lock).await.unwrap();
        answer
    };
    let (held, (status, headers, body)) = tokio::join!(waiting, busy);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(headers.contains(&("retry-after".into(), "1".into())), "{headers:?}");
    let document: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        document,
        json!({"type": "about:blank", "title": "Service Unavailable", "status": 503})
    );
    assert_eq!(held.status(), StatusCode::ACCEPTED);
    let delivery = Delivery::signed(&key, "msg_after", br#"{"a": 1}"#);
    assert_eq!(
        h.deliver(&h.a, "nobody", &delivery).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

/// Kn-dev spec p10/16 R21: a slow upload to the connector receiver holds the tenant's slot, so the
/// next delivery is `503` with `Retry-After: 1` before its name is looked up; the slot is free again
/// once the upload ends, and another tenant never waits for it.
#[sqlx::test(migrations = false)]
async fn a_slow_connector_delivery_holds_its_tenants_slot(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tokio::io::AsyncWriteExt;

    let h = Harness::with_settings(
        pool,
        connect,
        &[("connectors.inbound.max-concurrent-verifications", "1")],
    )
    .await;
    let send = async |tenant: &T| {
        let path = format!("/{}/connector-events/nobody", tenant.slug);
        let assertion = h.running.assertion(tenant.uuid(), None, "POST", &path);
        h.http
            .post(h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap()
    };
    assert_eq!(send(&h.a).await.status(), StatusCode::UNAUTHORIZED);

    let path = format!("/{}/connector-events/nobody", h.a.slug);
    let url = reqwest::Url::parse(&h.running.url(&path)).unwrap();
    let host = format!("{}:{}", url.host_str().unwrap(), url.port().unwrap());
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: {host}\r\n{}: {}\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{{",
        kn_service::assertion::HEADER,
        h.running.assertion(h.a.uuid(), None, "POST", &path),
    );
    let mut slow = tokio::net::TcpStream::connect(&host).await.unwrap();
    slow.write_all(head.as_bytes()).await.unwrap();

    let until = async |status: StatusCode| {
        for _ in 0..100 {
            let answer = send(&h.a).await;
            if answer.status() == status {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never answered {status}");
    };
    let busy = until(StatusCode::SERVICE_UNAVAILABLE).await;
    assert_eq!(busy.headers()["retry-after"], "1");
    assert_eq!(send(&h.b).await.status(), StatusCode::UNAUTHORIZED, "another tenant");
    drop(slow);
    until(StatusCode::UNAUTHORIZED).await;
}

/// C9, D5: an inactive run-as user answers `503` with `Retry-After` half the tolerance and
/// starts nothing.
#[sqlx::test(migrations = false)]
async fn an_inactive_run_as_answers_503_and_starts_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.user(&h.a, "runner@tenant-a.example.com", "Standard User").await;
    let (whsec, key) = secret(12);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(
        &h.a,
        "orders",
        "orders-secret",
        "runner@tenant-a.example.com",
        json!({}),
    )
    .await;
    h.until_known(&h.a, "orders", &key).await;
    sqlx::query("UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND email = $2")
        .bind(h.a.uuid())
        .bind("runner@tenant-a.example.com")
        .execute(&mut h.tdb.admin().await)
        .await
        .unwrap();
    let delivery = Delivery::signed(&key, "msg_1", br#"{"a": 1}"#);
    let (status, headers, _) = answer(h.deliver(&h.a, "orders", &delivery).await).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(headers.contains(&("retry-after".into(), "150".into())), "{headers:?}");
    assert_eq!(h.runs_of(&h.a, "orders").await, 0);
}

/// C9: a flow with `flows.webhook.max-queued-runs` runs `QUEUED` answers `503` and writes no run.
#[sqlx::test(migrations = false)]
async fn a_full_queue_answers_503_and_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("flows.webhook.max-queued-runs", "1")]).await;
    let (whsec, key) = secret(13);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;
    let first = Delivery::signed(&key, "msg_1", br#"{"a": 1}"#);
    assert_eq!(h.deliver(&h.a, "orders", &first).await.status(), StatusCode::ACCEPTED);
    // The workers may have run it already: hold it queued.
    sqlx::query("UPDATE flow_run SET status = 'QUEUED' WHERE tenant_id = $1 AND flow_name = 'orders'")
        .bind(h.a.uuid())
        .execute(&mut h.tdb.admin().await)
        .await
        .unwrap();
    let second = Delivery::signed(&key, "msg_2", br#"{"a": 2}"#);
    let (status, headers, _) = answer(h.deliver(&h.a, "orders", &second).await).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(headers.contains(&("retry-after".into(), "150".into())), "{headers:?}");
    assert_eq!(h.runs_of(&h.a, "orders").await, 1);
}

/// C7, C11: a body over the cap is `413` whether the body-limit layer or the receiver's own cap
/// (the run state's room) refuses it, and a media type other than JSON or an encoding is `415`;
/// each status answers one problem document. A body outside the flow's `inputSchema` is `400` at
/// its pointer, and a body that is no object `400` at `""` with code `type`.
#[sqlx::test(migrations = false)]
async fn answers_are_identical_per_status(pool: PgPoolOptions, connect: PgConnectOptions) {
    // The state room: 65536 less 4096, under the 131072 the body-limit layer enforces.
    let h = Harness::with_settings(pool, connect, &[("flows.run.max-state-bytes", "65536")]).await;
    let (whsec, key) = secret(14);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    let schema = json!({"type": "object", "required": ["amount"],
        "properties": {"amount": {"type": "integer"}}});
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({"inputSchema": schema}))
        .await;
    h.until_known(&h.a, "orders", &key).await;
    let padded = |size: usize| format!(r#"{{"amount": 1, "pad": "{}"}}"#, "x".repeat(size)).into_bytes();
    let mut statuses: BTreeMap<u16, Vec<(String, Answer)>> = BTreeMap::new();
    let mut send = async |case: &str, delivery: Delivery| {
        let (status, headers, body) = answer(h.deliver(&h.a, "orders", &delivery).await).await;
        statuses
            .entry(status.as_u16())
            .or_default()
            .push((case.to_owned(), (headers, body)));
    };
    send("over the state room", Delivery::signed(&key, "m1", &padded(70_000))).await;
    send("over the layer's cap", Delivery::signed(&key, "m2", &padded(140_000))).await;
    send(
        "text",
        Delivery {
            content_type: "text/plain",
            ..Delivery::signed(&key, "m3", br#"{"amount": 1}"#)
        },
    )
    .await;
    let mut gzip = Delivery::signed(&key, "m4", br#"{"amount": 1}"#);
    gzip.extra.push(("content-encoding", "gzip".into()));
    send("gzip", gzip).await;
    send(
        "problem+json",
        Delivery {
            content_type: "application/problem+json",
            ..Delivery::signed(&key, "m5", br#"{"amount": 1}"#)
        },
    )
    .await;
    for (status, cases) in &statuses {
        let (_, first) = &cases[0];
        for (case, other) in cases {
            assert_eq!(other, first, "{status}: {case}");
        }
    }
    assert_eq!(statuses.get(&413).map(Vec::len), Some(2), "{statuses:?}");
    assert_eq!(statuses.get(&415).map(Vec::len), Some(2), "{statuses:?}");
    assert_eq!(statuses.get(&202).map(Vec::len), Some(1), "application/*+json is JSON");
    let too_large: Value = serde_json::from_slice(&statuses[&413][0].1.1).unwrap();
    assert_eq!(
        too_large,
        json!({"type": "about:blank", "title": "Content Too Large", "status": 413})
    );

    let outside = Delivery::signed(&key, "m6", br#"{"amount": "seven"}"#);
    let (status, body) = read(h.deliver(&h.a, "orders", &outside).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        json!({"type": "about:blank", "title": "Bad Request", "status": 400,
            "errors": [{"pointer": "/amount", "code": "type"}]})
    );
    let duplicate = Delivery::signed(&key, "m7", br#"{"amount": 1, "amount": 2}"#);
    let (status, body) = read(h.deliver(&h.a, "orders", &duplicate).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"], json!([{"pointer": "", "code": "type"}]));
    assert_eq!(h.runs_of(&h.a, "orders").await, 1);
}

/// C13: the receiver's logs and spans hold no body, signature or key; an active flow whose
/// secret cannot verify logs one `warn` a minute, and its deliveries still answer `401`.
#[sqlx::test(migrations = false)]
async fn no_span_or_log_holds_the_body_signature_or_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(15);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &key).await;
    let delivery = Delivery::signed(&key, "msg_1", br#"{"canary": "bodyCanary5Kq"}"#);
    assert_eq!(
        h.deliver(&h.a, "orders", &delivery).await.status(),
        StatusCode::ACCEPTED
    );
    let (_, wrong) = secret(16);
    let refused = Delivery::signed(&wrong, "msg_2", br#"{"canary": "bodyCanary5Kq"}"#);
    assert_eq!(
        h.deliver(&h.a, "orders", &refused).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let tag = delivery.signature.trim_start_matches("v1,").to_owned();
    let refused_tag = refused.signature.trim_start_matches("v1,").to_owned();
    let key_text = whsec.trim_start_matches("whsec_").to_owned();
    {
        let lines = lines.0.lock().unwrap();
        assert!(!lines.is_empty());
        for canary in ["bodyCanary5Kq", tag.as_str(), refused_tag.as_str(), key_text.as_str()] {
            assert!(lines.iter().all(|line| !line.contains(canary)), "{canary}");
        }
    }
    // The body is the run's input: only the run's own rows and its step job hold it.
    let holding = super::vault::tables_holding(&h, "bodyCanary5Kq").await;
    let allowed = ["public.flow_run", "public.flow_run_step", "public.job_queue"];
    assert!(
        holding.iter().all(|table| allowed.contains(&table.as_str())),
        "{holding:?}"
    );
    secret_unavailable_warns_once_a_minute(&h, &lines, &key).await;
}

/// C13: `secret_unavailable` warns once a minute per flow.
async fn secret_unavailable_warns_once_a_minute(h: &Harness, lines: &Lines, key: &[u8]) {
    sqlx::query("UPDATE credential SET active = false WHERE tenant_id = $1 AND name = 'orders-secret'")
        .bind(h.a.uuid())
        .execute(&mut h.tdb.admin().await)
        .await
        .unwrap();
    lines.0.lock().unwrap().clear();
    for n in 0..3 {
        let delivery = Delivery::signed(key, &format!("late_{n}"), br#"{"a": 1}"#);
        assert_eq!(
            h.deliver(&h.a, "orders", &delivery).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let warned = lines
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.contains("cannot verify deliveries"))
        .count();
    assert_eq!(warned, 1);
}

// --- C3, C4: the secret and the flow it binds ---

/// C3: a webhook flow names a `webhook-secret` (`400 reference`), and an active one needs it
/// active, set and bound to the flow (`400 webhookSecretUnavailable`).
#[sqlx::test(migrations = false)]
async fn a_webhook_flow_needs_an_active_secret_bound_to_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, _) = secret(17);
    let path = api_path(&h.a, "flows");
    let create = |name: &str, credential: &str, active: bool| {
        flow_body(
            name,
            json!({"trigger": webhook_trigger(credential), "runAs": ADMIN, "active": active}),
        )
    };
    let reference = vec![(SECRET_POINTER.to_owned(), "reference".to_owned())];
    let unavailable = vec![(SECRET_POINTER.to_owned(), "webhookSecretUnavailable".to_owned())];
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(create("orders", "missing", false)),
        )
        .await;
    assert_eq!(
        (status, problems(&body)),
        (StatusCode::BAD_REQUEST, reference.clone()),
        "{body}"
    );
    h.webhook_secret(&h.a, h.a.admin, "other-secret", "invoices", &whsec)
        .await;
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(create("orders", "other-secret", true)),
        )
        .await;
    assert_eq!(
        (status, problems(&body)),
        (StatusCode::BAD_REQUEST, unavailable.clone()),
        "bound elsewhere: {body}"
    );
    let unset = credential_body("unset-secret", "orders", None);
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.a, CREDENTIALS),
            &h.a,
            Some(h.a.admin),
            Some(unset),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(create("orders", "unset-secret", true)),
        )
        .await;
    assert_eq!(
        (status, problems(&body)),
        (StatusCode::BAD_REQUEST, unavailable),
        "no secret: {body}"
    );
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(create("orders", "unset-secret", false)),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "an inactive flow may wait for its secret: {body}"
    );
}

/// C3: while an active webhook flow names a credential, clearing its secret, changing its
/// `flow` or deactivating it is `409 IN_USE`; replacing the secret is allowed; deleting it is
/// `409 IN_USE` while any webhook flow names it.
#[sqlx::test(migrations = false)]
async fn a_credential_under_an_active_webhook_flow_keeps_its_secret_and_flow(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let (whsec, _) = secret(18);
    let (replacement, _) = secret(19);
    let id = h
        .webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    let flow = h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    let path = api_path(&h.a, &format!("{CREDENTIALS}/{id}"));
    let patch = |attributes: Value| {
        let body = json!({"data": {"type": CREDENTIALS, "id": id, "attributes": attributes}});
        h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body))
    };
    for (case, attributes) in [
        ("clear", json!({"secret": null})),
        ("rebind", json!({"properties": {"flow": "invoices"}})),
        ("deactivate", json!({"active": false})),
    ] {
        let (status, body) = patch(attributes).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "IN_USE"),
            "{case}: {body}"
        );
        assert_eq!(
            body["errors"][0]["meta"]["dependants"][0]["key"],
            json!("orders"),
            "{body}"
        );
    }
    let (status, body) = patch(json!({"secret": {"key": replacement}})).await;
    assert_eq!(status, StatusCode::OK, "replacing the secret: {body}");
    let (status, body) = h.delete(&h.a, h.a.admin, CREDENTIALS, &id).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let deactivate = json!({"data": {"type": "flows", "id": flow, "attributes": {"active": false}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.a, &format!("flows/{flow}")),
            &h.a,
            Some(h.a.admin),
            Some(deactivate),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = patch(json!({"secret": null})).await;
    assert_eq!(status, StatusCode::OK, "an inactive flow holds nothing: {body}");
    let (status, body) = h.delete(&h.a, h.a.admin, CREDENTIALS, &id).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "IN_USE"),
        "a webhook flow names it: {body}"
    );
    let (status, body) = h.delete(&h.a, h.a.admin, "flows", &flow).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.delete(&h.a, h.a.admin, CREDENTIALS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// C2: a signing secret decodes to 24 to 64 bytes (`400 format` at `secret/key`).
#[sqlx::test(migrations = false)]
async fn a_signing_secret_decodes_to_24_to_64_bytes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = api_path(&h.a, CREDENTIALS);
    // 33 characters of the base64 alphabet, which the pattern takes, decode to no byte string.
    let short = format!("whsec_{}", "A".repeat(33));
    let body = credential_body("short-secret", "orders", Some(&short));
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/secret/key".to_owned(), "format".to_owned())],
        "{body}"
    );
    assert!(!body.to_string().contains(&short), "{body}");
}

/// A profile that manages credentials and reads users (the run-as check compares profiles), with
/// fewer grants than the tenant's System Administrator: its user's id.
async fn keeper(h: &Harness) -> Uuid {
    let user = h
        .on_profile(
            &h.a,
            "Secret Keeper",
            &["API_ACCESS", "VIEW_CREDENTIALS", "MANAGE_CREDENTIALS"],
        )
        .await;
    let profile = h.profile(&h.a, "Secret Keeper").await;
    for collection in ["users", "flows"] {
        let id = h.collection_id(&h.a, collection).await;
        let read = json!({"profileId": profile, "collectionId": id, "canRead": true});
        let (status, body) = h.post(&h.a, h.a.admin, "profile-object-permissions", read).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    user
}

const KEEPER: &str = "secret-keeper@tenant.example.com";

/// C4: setting a webhook secret is acting as the bound flow's run-as user, so the writer's
/// grants must cover theirs (`400 runAsNotPermitted` at `/data/attributes/secret`).
#[sqlx::test(migrations = false)]
async fn setting_a_webhook_secret_needs_to_cover_the_flows_run_as(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let keeper = keeper(&h).await;
    let (whsec, _) = secret(20);
    let flows = api_path(&h.a, "flows");
    for (name, run_as) in [("admins", ADMIN), ("keepers", KEEPER)] {
        let body = flow_body(
            name,
            json!({"trigger": {"type": "manual", "config": {}}, "runAs": run_as}),
        );
        let (status, body) = h.call(Method::POST, &flows, &h.a, Some(h.a.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let path = api_path(&h.a, CREDENTIALS);
    let refused = vec![("/data/attributes/secret".to_owned(), NOT_PERMITTED.to_owned())];
    let body = credential_body("admins-secret", "admins", Some(&whsec));
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(keeper), Some(body)).await;
    assert_eq!(
        (status, problems(&body)),
        (StatusCode::BAD_REQUEST, refused.clone()),
        "{body}"
    );
    let body = credential_body("keepers-secret", "keepers", Some(&whsec));
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(keeper), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "acting as oneself: {body}");
    let body = credential_body("unbound-secret", "nobody", Some(&whsec));
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(keeper), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "no flow of that name: {body}");
    // Setting it later is checked the same way.
    let body = credential_body("later-secret", "admins", None);
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(keeper), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "no secret, no acting: {body}");
    let id = resource_id(&body);
    let set = json!({"data": {"type": CREDENTIALS, "id": id, "attributes": {"secret": {"key": whsec}}}});
    let (status, body) = h
        .call(Method::PATCH, &format!("{path}/{id}"), &h.a, Some(keeper), Some(set))
        .await;
    assert_eq!((status, problems(&body)), (StatusCode::BAD_REQUEST, refused), "{body}");
}

/// C4: changing a secret's `flow` needs the writer to cover the new flow's run-as user
/// (`400 runAsNotPermitted` at `/data/attributes/properties/flow`).
#[sqlx::test(migrations = false)]
async fn changing_its_flow_needs_to_cover_the_new_flows_run_as(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let keeper = keeper(&h).await;
    let (whsec, _) = secret(21);
    let flows = api_path(&h.a, "flows");
    let body = flow_body(
        "admins",
        json!({"trigger": {"type": "manual", "config": {}}, "runAs": ADMIN}),
    );
    let (status, body) = h.call(Method::POST, &flows, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = h.webhook_secret(&h.a, keeper, "keepers-secret", "nobody", &whsec).await;
    let path = api_path(&h.a, &format!("{CREDENTIALS}/{id}"));
    let rebind = json!({"data": {"type": CREDENTIALS, "id": id, "attributes": {"properties": {"flow": "admins"}}}});
    let (status, body) = h
        .call(Method::PATCH, &path, &h.a, Some(keeper), Some(rebind.clone()))
        .await;
    assert_eq!(
        (status, problems(&body)),
        (
            StatusCode::BAD_REQUEST,
            vec![("/data/attributes/properties/flow".to_owned(), NOT_PERMITTED.to_owned())]
        ),
        "{body}"
    );
    let (status, body) = h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(rebind)).await;
    assert_eq!(status, StatusCode::OK, "the admin covers itself: {body}");
}

/// C4: activating a webhook flow, changing its `runAs` or naming another secret needs the
/// secret's setter (`secretUpdatedBy`) to cover the run-as user (`400 runAsNotPermitted` at the
/// trigger's `secret`).
#[sqlx::test(migrations = false)]
async fn activating_a_webhook_flow_needs_the_secret_setter_to_cover_run_as(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let keeper = keeper(&h).await;
    let (whsec, _) = secret(22);
    // The flow runs as the keeper while the keeper sets its secret.
    let attributes = json!({"trigger": webhook_trigger("orders-secret"), "runAs": KEEPER, "active": false});
    let flows = api_path(&h.a, "flows");
    let id = h.webhook_secret(&h.a, keeper, "orders-secret", "orders", &whsec).await;
    let (status, body) = h
        .call(
            Method::POST,
            &flows,
            &h.a,
            Some(h.a.admin),
            Some(flow_body("orders", attributes)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = resource_id(&body);
    let item = format!("{flows}/{flow}");
    let refused = vec![(SECRET_POINTER.to_owned(), NOT_PERMITTED.to_owned())];
    let activate_as_admin =
        json!({"data": {"type": "flows", "id": flow, "attributes": {"runAs": ADMIN, "active": true}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &item,
            &h.a,
            Some(h.a.admin),
            Some(activate_as_admin.clone()),
        )
        .await;
    assert_eq!(
        (status, problems(&body)),
        (StatusCode::BAD_REQUEST, refused.clone()),
        "{body}"
    );
    let activate = json!({"data": {"type": "flows", "id": flow, "attributes": {"active": true}}});
    let (status, body) = h
        .call(Method::PATCH, &item, &h.a, Some(h.a.admin), Some(activate))
        .await;
    assert_eq!(status, StatusCode::OK, "the setter is the run-as user: {body}");
    let change = json!({"data": {"type": "flows", "id": flow, "attributes": {"runAs": ADMIN}}});
    let (status, body) = h.call(Method::PATCH, &item, &h.a, Some(h.a.admin), Some(change)).await;
    assert_eq!((status, problems(&body)), (StatusCode::BAD_REQUEST, refused), "{body}");
    // The admin sets the secret again: it now covers the admin.
    let (replacement, _) = secret(23);
    let set = json!({"data": {"type": CREDENTIALS, "id": id, "attributes": {"secret": {"key": replacement}}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.a, &format!("{CREDENTIALS}/{id}")),
            &h.a,
            Some(h.a.admin),
            Some(set),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(Method::PATCH, &item, &h.a, Some(h.a.admin), Some(activate_as_admin))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C1: a flow's `trigger` is an access attribute when the old or the new value is a webhook,
/// so a PAT changes it to or from `webhook` only with the tenant's consent.
#[sqlx::test(migrations = false)]
async fn a_pat_changing_a_trigger_to_or_from_webhook_needs_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, _) = secret(24);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    let path = api_path(&h.a, "flows");
    let refused = (StatusCode::FORBIDDEN, "DESTRUCTIVE_NEEDS_SESSION");
    let manual = json!({"type": "manual", "config": {}});
    let webhook = json!({"trigger": webhook_trigger("orders-secret"), "runAs": ADMIN});
    // `runAs` is an access attribute too: the session sets it first.
    let plain = flow_body("orders", json!({"trigger": manual, "runAs": ADMIN}));
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(plain)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let item = format!("{path}/{id}");
    let to_webhook = json!({"data": {"type": "flows", "id": id, "attributes": {"trigger": webhook["trigger"]}}});
    let (status, body) = pat(&h, Method::PATCH, &item, &h.a, h.a.admin, Some(to_webhook.clone())).await;
    assert_eq!((status, code(&body)), refused, "to webhook: {body}");
    let created = flow_body("invoices", json!({"trigger": webhook_trigger("orders-secret")}));
    let (status, body) = pat(&h, Method::POST, &path, &h.a, h.a.admin, Some(created)).await;
    assert_eq!((status, code(&body)), refused, "a new webhook flow: {body}");
    let (status, body) = h
        .call(Method::PATCH, &item, &h.a, Some(h.a.admin), Some(to_webhook))
        .await;
    assert_eq!(status, StatusCode::OK, "a session sets it: {body}");
    let describe = json!({"data": {"type": "flows", "id": id, "attributes": {"description": "Orders"}}});
    let (status, body) = pat(&h, Method::PATCH, &item, &h.a, h.a.admin, Some(describe)).await;
    assert_eq!(status, StatusCode::OK, "no access change: {body}");
    let to_manual = json!({"data": {"type": "flows", "id": id, "attributes": {"trigger": manual}}});
    let (status, body) = pat(&h, Method::PATCH, &item, &h.a, h.a.admin, Some(to_manual)).await;
    assert_eq!((status, code(&body)), refused, "from webhook: {body}");
}

/// C14: `webhookUrl` is computed from `platform.public-base-url`, the slug and the name, and is
/// `null` for any other trigger and while the base URL is blank.
#[sqlx::test(migrations = false)]
async fn a_webhook_flow_answers_its_url(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://app.example.com\"")],
    )
    .await;
    let (whsec, _) = secret(25);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    let id = h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    let (status, body) = h.get(&api_path(&h.a, &format!("flows/{id}")), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        attributes(&body)["webhookUrl"],
        json!("https://app.example.com/tenant-a/hooks/orders")
    );
    let body = flow_body("plain", json!({"trigger": {"type": "manual", "config": {}}}));
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.a, "flows"),
            &h.a,
            Some(h.a.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["webhookUrl"], Value::Null);
}

/// C10: a retry of a webhook run is a new run without the delivery's id (`triggerDelivery`
/// stays the first run's), so the sender's id never blocks or doubles a retry.
#[sqlx::test(migrations = false)]
async fn a_retry_does_not_copy_trigger_delivery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(26);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    let failing =
        json!({"definition": {"startAt": "Boom", "states": {"Boom": {"type": "fail", "error": "Test.Boom"}}}});
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, failing).await;
    h.until_known(&h.a, "orders", &key).await;
    let delivery = Delivery::signed(&key, "msg_retried", br#"{"a": 1}"#);
    assert_eq!(
        h.deliver(&h.a, "orders", &delivery).await.status(),
        StatusCode::ACCEPTED
    );
    let mut admin = h.tdb.admin().await;
    let mut run = None;
    for _ in 0..100 {
        run = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM flow_run WHERE tenant_id = $1 AND trigger_delivery = 'msg_retried' AND status = 'FAILED'",
        )
        .bind(h.a.uuid())
        .fetch_optional(&mut admin)
        .await
        .unwrap();
        if run.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let run = run.expect("the webhook run failed");
    let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.a, "flow-runs"),
            &h.a,
            Some(h.a.admin),
            Some(retry),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["triggerDelivery"], Value::Null, "{body}");
    let held: Vec<Option<String>> =
        sqlx::query_scalar("SELECT trigger_delivery FROM flow_run WHERE tenant_id = $1 ORDER BY queued_at")
            .bind(h.a.uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(held, [Some("msg_retried".to_owned()), None]);
}

/// Review fix (C8, C4): the receiver verifies with the credential its registry names, and the
/// run starts only while the flow's row still names it. A flow rebound to another secret behind
/// the registry's back (here, by SQL, which publishes no `ConfigChanged`) answers the old
/// signer `401` and starts nothing.
#[sqlx::test(migrations = false)]
async fn a_registry_behind_a_rebound_secret_starts_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (old_whsec, old_key) = secret(31);
    let (new_whsec, new_key) = secret(32);
    h.webhook_secret(&h.a, h.a.admin, "orders-old", "orders", &old_whsec)
        .await;
    h.webhook_secret(&h.a, h.a.admin, "orders-new", "orders", &new_whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-old", ADMIN, json!({})).await;
    h.until_known(&h.a, "orders", &old_key).await;
    sqlx::query(
        "UPDATE flow SET trigger = jsonb_set(trigger, '{config,secret}', '\"orders-new\"') \
         WHERE tenant_id = $1 AND name = 'orders'",
    )
    .bind(h.a.uuid())
    .execute(&mut h.tdb.admin().await)
    .await
    .unwrap();

    let stale = Delivery::signed(&old_key, "msg_stale", br#"{"n": 1}"#);
    let (status, headers, body) = answer(h.deliver(&h.a, "orders", &stale).await).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        headers.contains(&("www-authenticate".to_owned(), "StandardWebhooks".to_owned())),
        "{headers:?}"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({"type": "about:blank", "title": "Unauthorized", "status": 401})
    );
    // The registry still names the old credential, so the new signer is not verified either.
    let fresh = Delivery::signed(&new_key, "msg_fresh", br#"{"n": 2}"#);
    assert_eq!(
        h.deliver(&h.a, "orders", &fresh).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(h.runs_of(&h.a, "orders").await, 0);
}

/// Review fix (C5): verified deliveries that find no read window open meet on the window's key.
/// Each answers `202` and starts its run; the credential keeps one window, counting the repeats.
#[sqlx::test(migrations = false)]
async fn concurrent_first_reads_share_one_read_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (whsec, key) = secret(33);
    let (probe_whsec, probe_key) = secret(34);
    h.webhook_secret(&h.a, h.a.admin, "orders-secret", "orders", &whsec)
        .await;
    h.webhook_secret(&h.a, h.a.admin, "probe-secret", "probe", &probe_whsec)
        .await;
    h.webhook_flow(&h.a, "orders", "orders-secret", ADMIN, json!({})).await;
    h.webhook_flow(&h.a, "probe", "probe-secret", ADMIN, json!({})).await;
    // The registry re-reads the tenant on each change: once it knows `probe`, created last, it
    // knows `orders`, whose credential has read nothing yet.
    h.until_known(&h.a, "probe", &probe_key).await;
    assert_eq!(h.uses_of(&h.a, "orders-secret").await, (false, 0));

    let deliveries: Vec<Delivery> = (0..8)
        .map(|n| Delivery::signed(&key, &format!("msg_{n}"), br#"{"n": 1}"#))
        .collect();
    let answers = join_all(deliveries.iter().map(|d| h.deliver(&h.a, "orders", d))).await;
    for response in answers {
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }
    assert_eq!(h.runs_of(&h.a, "orders").await, 8);
    let repeats: Vec<i64> = sqlx::query_scalar(
        "SELECT repeats FROM credential_read_window WHERE tenant_id = $1 AND credential_name = 'orders-secret'",
    )
    .bind(h.a.uuid())
    .fetch_all(&mut h.tdb.admin().await)
    .await
    .unwrap();
    assert_eq!(repeats, [7], "one window, seven repeats");
}

/// Review fix (C11): a flow segment that does not decode is the receiver's `401`, the same
/// answer as an unknown flow's, never the path extractor's plain-text `400`.
#[sqlx::test(migrations = false)]
async fn a_path_that_does_not_decode_is_the_same_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, key) = secret(35);
    let delivery = Delivery::signed(&key, "msg_1", br#"{"n": 1}"#);
    let (status, headers, body) = answer(h.deliver(&h.a, "%FF", &delivery).await).await;
    let unknown = answer(h.deliver(&h.a, "no-such-flow", &delivery).await).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!((status, headers, body), unknown);
}
