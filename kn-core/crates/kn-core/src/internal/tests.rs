#![allow(clippy::unwrap_used)]

use super::*;

/// C9 (3): the body is a plain object of C8's members; a `module` or `tenantId` member is refused,
/// so the body can never name the caller or the tenant.
#[test]
fn the_body_never_names_the_caller() {
    let ok = plain(
        br#"{"port": "kn-notify.send", "op": "send", "input": {}, "idempotencyKey": "k"}"#,
        1024,
    )
    .unwrap();
    assert_eq!((ok.port.as_str(), ok.op.as_str()), ("kn-notify.send", "send"));
    for body in [
        r#"{"port": "kn-notify.send", "op": "send", "input": {}, "module": "kn-identity"}"#,
        r#"{"port": "kn-notify.send", "op": "send", "input": {}, "tenantId": "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701"}"#,
        r#"{"data": {"type": "port-calls"}}"#,
        "[]",
        "not json",
    ] {
        let Err(error) = plain(body.as_bytes(), 1024) else {
            panic!("{body} is accepted")
        };
        assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{body}");
    }
}

/// C9 (4): what a seeded manifest requires, by port and version.
#[test]
fn requires_reads_the_manifest() {
    let manifest = json!({"requires": [
        {"port": "kn-notify.send", "version": 1, "optional": true},
        {"port": "broken"},
    ]});
    assert_eq!(requires(&manifest), [("kn-notify.send".to_owned(), 1)]);
    assert!(requires(&json!({})).is_empty());
}

/// A JWKS read whose caller goes away (a system call whose client timed out) is cancelled with
/// the request: it must not count as a read, or every `kid` answers unknown (`401`) for
/// [`REFETCH_INTERVAL`] with no key set. The next lookup reads again.
#[tokio::test]
async fn a_cancelled_read_leaves_the_next_lookup_due() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let held = tokio::spawn(async move {
        // Accept and never answer: the read waits until its caller drops it.
        let mut open = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            open.push(socket);
        }
    });
    let url = Url::parse(&format!("http://{address}/")).unwrap();
    let keys = IdentityKeys::new(&url, Secret::new("token".to_owned())).unwrap();

    let cancelled = tokio::time::timeout(std::time::Duration::from_millis(100), keys.get("kid-1")).await;
    assert!(
        cancelled.is_err(),
        "the read is still waiting when its caller goes away"
    );
    {
        let state = keys.state.lock().await;
        assert!(state.read_at.is_none(), "a cancelled read is no read");
        assert!(state.set.is_none());
    }
    let again = tokio::time::timeout(std::time::Duration::from_millis(100), keys.get("kid-1")).await;
    assert!(
        again.is_err(),
        "the next lookup reads again instead of answering unknown"
    );
    held.abort();
}

// --- Kn-dev spec p5/13 C24: the module-record routes, on the core process as `serve` wires it ---

mod module_records {
    use std::time::Duration;

    use reqwest::Method;
    use serde_json::{Value, json};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use uuid::Uuid;

    use crate::authz_it::{Harness, T, code};
    use crate::testing::INTERNAL_TOKEN as TOKEN;

    /// The fixture collection: core's package marks it `nativeWrite` for kn-notify.
    const SUPPRESSIONS: &str = "email-suppressions";

    fn path(tenant: Uuid, collection: &str, route: &str) -> String {
        format!("/internal/tenants/{tenant}/module-records/{collection}/{route}")
    }

    async fn lookup(h: &Harness, tenant: &T, field: &str, value: &str) -> (reqwest::StatusCode, Value) {
        h.internal(
            Method::POST,
            &path(tenant.uuid(), SUPPRESSIONS, "lookups"),
            Some(TOKEN),
            Some(json!({"field": field, "value": value})),
        )
        .await
    }

    async fn upsert(h: &Harness, tenant: &T, body: Value) -> (reqwest::StatusCode, Value) {
        h.internal(
            Method::POST,
            &path(tenant.uuid(), SUPPRESSIONS, "upserts"),
            Some(TOKEN),
            Some(body),
        )
        .await
    }

    fn unsubscribe(address: &str) -> Value {
        json!({
            "match": {"field": "address", "value": address},
            "create": {"address": address.to_ascii_lowercase(), "reason": "UNSUBSCRIBE",
                       "message": "019a7a10-0000-7000-8000-000000000601"},
            "widen": null,
        })
    }

    fn bounce(address: &str) -> Value {
        json!({
            "match": {"field": "address", "value": address},
            "create": {"address": address.to_ascii_lowercase(), "reason": "BOUNCE",
                       "feedbackId": "fb-1", "detail": "Permanent/General"},
            "widen": {
                "when": {"field": "reason", "in": ["UNSUBSCRIBE", "COMPLAINT", "MANUAL"]},
                "set": {"reason": "BOUNCE", "feedbackId": "fb-1", "detail": "Permanent/General"},
            },
        })
    }

    /// The tenant's `module-record.written` audit entries, once the writer stored `expected`:
    /// (actor type, details).
    async fn audited(h: &Harness, tenant: &T, expected: usize) -> Vec<(String, Value)> {
        let mut admin = h.tdb.admin().await;
        let mut rows = Vec::new();
        for _ in 0..150 {
            rows = sqlx::query_as(
                "SELECT actor_type, details FROM audit_event \
                 WHERE tenant_id = $1 AND event_type = 'module-record.written' ORDER BY occurred_at, id",
            )
            .bind(tenant.uuid())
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

    /// The newest record event of the tenant's suppressions once the relay published every queued
    /// one: its `eventType` and `eventId`.
    async fn last_record_event(h: &Harness, tenant: &T) -> Option<(String, String)> {
        let subject = format!("kelta.record.changed.{}.{SUPPRESSIONS}", tenant.uuid());
        let mut admin = h.tdb.admin().await;
        for _ in 0..150 {
            let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1 AND kind = $2")
                .bind(tenant.uuid())
                .bind(&subject)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if queued == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let stream = h
            .nats
            .jetstream()
            .get_stream(kn_nats::streams::KELTA_RECORDS.name)
            .await
            .unwrap();
        let message = stream.get_last_raw_message_by_subject(&subject).await.ok()?;
        let envelope: Value = serde_json::from_slice(&message.payload).unwrap();
        Some((
            envelope["eventType"].as_str().unwrap().to_owned(),
            envelope["eventId"].as_str().unwrap().to_owned(),
        ))
    }

    /// C24: without the token, or with another one, both routes answer `401` with no body, before
    /// anything else is checked.
    #[sqlx::test(migrations = false)]
    async fn module_records_need_the_token(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        for route in ["lookups", "upserts"] {
            for collection in [SUPPRESSIONS, "message-templates"] {
                for token in [None, Some("wrong")] {
                    let (status, body) = h
                        .internal(
                            Method::POST,
                            &path(h.a.uuid(), collection, route),
                            token,
                            Some(unsubscribe("ada@example.com")),
                        )
                        .await;
                    assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED, "{route} {collection}");
                    assert!(body.is_null(), "{body}");
                }
            }
        }
        let (status, body) = lookup(&h, &h.a, "address", "ada@example.com").await;
        assert_eq!(status, reqwest::StatusCode::OK, "{body}");
        assert_eq!(body, json!({"records": []}));
    }

    /// C24: a collection without `nativeWrite` (a system collection, or one that does not exist)
    /// is `403` on both routes, and nothing is written.
    #[sqlx::test(migrations = false)]
    async fn module_records_refuse_a_collection_without_native_write(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        for collection in ["message-templates", "users", "no-such-collection"] {
            for (route, body) in [
                ("lookups", json!({"field": "key", "value": "x"})),
                (
                    "upserts",
                    json!({"match": {"field": "key", "value": "x"}, "create": {"key": "x"}}),
                ),
            ] {
                let (status, answer) = h
                    .internal(
                        Method::POST,
                        &path(h.a.uuid(), collection, route),
                        Some(TOKEN),
                        Some(body),
                    )
                    .await;
                assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{collection} {route}: {answer}");
                assert_eq!(code(&answer), "NATIVE_WRITE_NOT_DECLARED");
            }
        }
    }

    /// C24: a `match`, `create`, `set` or `when` member outside `nativeWrite.fields` is `422` at
    /// its pointer; a body of other members `400`; a tenant that is not `ACTIVE` `404`.
    #[sqlx::test(migrations = false)]
    async fn module_records_refuse_fields_outside_native_write(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (status, body) = lookup(&h, &h.a, "createdBy", "x").await;
        assert_eq!(status, reqwest::StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(code(&body), "FIELD_NOT_NATIVE");
        assert_eq!(body["errors"][0]["source"]["pointer"], "/field");
        let mut cases = Vec::new();
        let mut create = unsubscribe("ada@example.com");
        create["create"]["createdBy"] = json!(Uuid::now_v7());
        cases.push((create, "/create/createdBy"));
        let mut matching = unsubscribe("ada@example.com");
        matching["match"]["field"] = json!("id");
        cases.push((matching, "/match/field"));
        let mut set = bounce("ada@example.com");
        set["widen"]["set"]["updatedAt"] = json!("2026-11-17T00:00:00Z");
        cases.push((set, "/widen/set/updatedAt"));
        let mut when = bounce("ada@example.com");
        when["widen"]["when"]["field"] = json!("tenantId");
        cases.push((when, "/widen/when/field"));
        for (body, pointer) in cases {
            let (status, answer) = upsert(&h, &h.a, body).await;
            assert_eq!(status, reqwest::StatusCode::UNPROCESSABLE_ENTITY, "{pointer}: {answer}");
            assert_eq!(code(&answer), "FIELD_NOT_NATIVE");
            assert_eq!(answer["errors"][0]["source"]["pointer"], pointer);
        }
        for body in [
            json!({"field": "address"}),
            json!({"field": "address", "value": "x", "tenantId": "y"}),
            json!([]),
        ] {
            let (status, answer) = h
                .internal(
                    Method::POST,
                    &path(h.a.uuid(), SUPPRESSIONS, "lookups"),
                    Some(TOKEN),
                    Some(body),
                )
                .await;
            assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{answer}");
            assert_eq!(code(&answer), "INVALID_PAYLOAD");
        }
        for tenant in [Uuid::now_v7().to_string(), "not-a-uuid".to_owned()] {
            let (status, answer) = h
                .internal(
                    Method::POST,
                    &format!("/internal/tenants/{tenant}/module-records/{SUPPRESSIONS}/upserts"),
                    Some(TOKEN),
                    Some(unsubscribe("ada@example.com")),
                )
                .await;
            assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "{answer}");
            assert_eq!(code(&answer), "TENANT_NOT_FOUND");
        }
        assert!(audited(&h, &h.a, 0).await.is_empty(), "nothing was written");
    }

    /// C5, C24: none → `created`; the same address again, in any case, → `unchanged`; a bounce
    /// over a narrower reason → `widened` (its `feedbackId` and `detail` set); a bounce again →
    /// `unchanged`. A lookup compares with ASCII case folded; another tenant sees nothing. The
    /// pipeline still validates: an upper-case address is the pattern's refusal.
    #[sqlx::test(migrations = false)]
    async fn module_records_upsert_created_unchanged_widened(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (status, created) = upsert(&h, &h.a, unsubscribe("ada@example.com")).await;
        assert_eq!(status, reqwest::StatusCode::OK, "{created}");
        assert_eq!(created["outcome"], "created");
        let id = created["id"].clone();
        let (_, again) = upsert(&h, &h.a, unsubscribe("Ada@EXAMPLE.com")).await;
        assert_eq!(again, json!({"id": id, "outcome": "unchanged"}));
        let (_, widened) = upsert(&h, &h.a, bounce("ADA@example.com")).await;
        assert_eq!(widened, json!({"id": id, "outcome": "widened"}));
        let (_, settled) = upsert(&h, &h.a, bounce("ada@example.com")).await;
        assert_eq!(settled, json!({"id": id, "outcome": "unchanged"}));

        let (status, found) = lookup(&h, &h.a, "address", "Ada@Example.COM").await;
        assert_eq!(status, reqwest::StatusCode::OK, "{found}");
        assert_eq!(
            found,
            json!({"records": [{
                "id": id, "address": "ada@example.com", "reason": "BOUNCE",
                "message": "019a7a10-0000-7000-8000-000000000601",
                "feedbackId": "fb-1", "detail": "Permanent/General",
            }]})
        );
        let (_, other) = lookup(&h, &h.b, "address", "ada@example.com").await;
        assert_eq!(other, json!({"records": []}), "tenant b holds no entry");

        let mut upper = unsubscribe("bob@example.com");
        upper["create"]["address"] = json!("Bob@example.com");
        let (status, refused) = upsert(&h, &h.a, upper).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(code(&refused), "pattern");
    }

    /// C24: the write is the platform writer's, never a user's (`createdBy` stays empty), and the
    /// audit entry's provenance is the collection's declared module.
    #[sqlx::test(migrations = false)]
    async fn module_records_provenance_is_the_declared_module(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (_, created) = upsert(&h, &h.a, unsubscribe("ada@example.com")).await;
        let id = created["id"].as_str().unwrap();
        let rows = audited(&h, &h.a, 1).await;
        assert_eq!(rows.len(), 1);
        let (actor, details) = &rows[0];
        assert_eq!(actor, "system");
        assert_eq!(
            details,
            &json!({"provenance": "module:kn-notify", "collection": SUPPRESSIONS, "recordId": id, "outcome": "created"})
        );
        let mut admin = h.tdb.admin().await;
        let created_by: Option<Uuid> = sqlx::query_scalar("SELECT created_by FROM email_suppression WHERE id = $1")
            .bind(crate::testing::parse_any(id).unwrap())
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(created_by, None);
    }

    /// C24: a create and a widening each commit one record event through core's outbox and one
    /// audit entry with the record; `unchanged` writes and emits nothing.
    #[sqlx::test(migrations = false)]
    async fn module_records_write_audit_and_events(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        assert_eq!(last_record_event(&h, &h.a).await, None);
        upsert(&h, &h.a, unsubscribe("ada@example.com")).await;
        let (created, _) = last_record_event(&h, &h.a).await.unwrap();
        assert_eq!(created, "record.created");
        upsert(&h, &h.a, bounce("ada@example.com")).await;
        let (updated, event) = last_record_event(&h, &h.a).await.unwrap();
        assert_eq!(updated, "record.updated");
        let (_, unchanged) = upsert(&h, &h.a, bounce("ada@example.com")).await;
        assert_eq!(unchanged["outcome"], "unchanged");
        assert_eq!(last_record_event(&h, &h.a).await.unwrap().1, event, "no event");
        let rows = audited(&h, &h.a, 2).await;
        let outcomes: Vec<&Value> = rows.iter().map(|(_, details)| &details["outcome"]).collect();
        assert_eq!(outcomes, [&json!("created"), &json!("widened")]);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(audited(&h, &h.a, 3).await.len(), 2, "unchanged is not audited");
    }
}
