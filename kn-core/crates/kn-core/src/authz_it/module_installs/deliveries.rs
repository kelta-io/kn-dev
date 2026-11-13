//! Kn-dev spec p4/05 C6–C16 on the core process as `serve` wires it, with the recording module of
//! spec p4/03's cases: a record change reaches the install's subscription through the fan-out, the
//! delivery stream and the install's own consumer; what an answer means; the dead letter; and the
//! supervisor's durables.

use super::module_calls::Seen;
use super::*;

const MODULE: &str = "acc-ledger";
const COLLECTION: &str = "ledger_invoices";

/// A version with the collection it subscribes to and reads.
fn ledger<'a>(version: &'a str) -> Version<'a> {
    Version {
        id: MODULE,
        version,
        files: vec![
            records("collections", json!([collection_row(COLLECTION, "Invoices")])),
            records("permissions", json!([permission_row("ACC_LEDGER__READ")])),
        ],
        permissions: json!({
            "system": ["ACC_LEDGER__READ"],
            "objects": [{ "collection": COLLECTION, "actions": ["read"] }],
        }),
    }
}

fn orders(timeout_ms: u64) -> Value {
    json!({ "subscriptions": [
        {"key": "orders", "eventTypes": ["record.created"], "collections": [COLLECTION], "timeoutMs": timeout_ms}
    ]})
}

/// Backoff of one second, so a retry comes back within a test.
const FAST: &[(&str, &str)] = &[("modules.events.backoff-seconds", "[1, 1]")];

impl Fixture {
    /// The deliveries the module received, oldest first.
    pub(super) fn deliveries(&self) -> Vec<Seen> {
        self.module
            .requests()
            .into_iter()
            .filter(|seen| seen.target().starts_with("/events/"))
            .collect()
    }

    /// Waits until the module received `count` deliveries.
    pub(super) async fn delivered(&self, count: usize) -> Vec<Seen> {
        for _ in 0..200 {
            let seen = self.deliveries();
            if seen.len() >= count {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{} of {count} deliveries", self.deliveries().len());
    }

    /// Installs the ledger with `manifest` and waits for its consumer.
    async fn installed(&self, manifest: &Value) -> Uuid {
        let version = self.stored_with(&ledger("1.0.0"), manifest).await;
        let (install, _) = self.install(&version).await;
        self.settled(install).await;
        self.consuming(install).await;
        install
    }

    /// Waits until the install's durable exists.
    async fn consuming(&self, install: Uuid) {
        let name = crate::module_deliveries::consumer(install);
        for _ in 0..100 {
            let stream = self
                .h
                .nats
                .jetstream()
                .get_stream("KN_MODULE_DELIVERIES")
                .await
                .unwrap();
            if stream.consumer_info(&name).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no durable {name}");
    }

    /// Creates one invoice as the tenant's admin; its id.
    async fn invoice(&self) -> Uuid {
        let body = json!({ "data": { "type": COLLECTION, "attributes": {} } });
        let (status, body) = self
            .h
            .call(
                Method::POST,
                &api_path(&self.h.b, COLLECTION),
                &self.h.b,
                Some(self.h.b.admin),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().parse().unwrap()
    }

    /// The install's dead letters: `(subscription, event type, last error, consumer)`.
    async fn dead_letters(&self, install: Uuid) -> Vec<(String, String, String, String)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as(
            "SELECT subscription, event_type, last_error, consumer FROM event_dead_letter \
             WHERE tenant_module_id = $1 ORDER BY created_at",
        )
        .bind(install)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }
}

fn body_of(seen: &Seen) -> Value {
    serde_json::from_slice(&seen.body).unwrap()
}

/// C6, C11: a record change is delivered once to `POST /events/{key}`, with the delivery id as
/// `Idempotency-Key` and `deliveryId`, attempt 1, the record as the principal reads it, and no
/// caller.
#[sqlx::test(migrations = false)]
async fn a_record_change_is_delivered_once_with_its_idempotency_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let record = f.invoice().await;
    let seen = f.delivered(1).await;
    let sent = body_of(&seen[0]);
    assert_eq!(seen[0].target(), "/events/orders");
    assert_eq!(
        seen[0].header("idempotency-key").as_deref(),
        sent["deliveryId"].as_str()
    );
    assert!(seen[0].header("kn-caller").is_none(), "no caller");
    assert_eq!(sent["subscription"], "orders");
    assert_eq!(sent["attempt"], 1);
    assert_eq!(sent["timeoutMs"], 5000);
    assert_eq!(sent["event"]["type"], "record.created");
    assert_eq!(sent["event"]["change"], "created");
    assert_eq!(sent["event"]["record"]["type"], COLLECTION);
    assert_eq!(sent["event"]["record"]["id"], record.to_string());
    assert!(sent.get("tenantId").is_none() && sent["event"].get("tenantId").is_none());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(f.deliveries().len(), 1, "delivered once");
    assert!(f.dead_letters(install).await.is_empty());
}

/// C13: a `503` is retried with the same idempotency key and the next attempt number.
#[sqlx::test(migrations = false)]
async fn a_503_is_retried_with_the_same_idempotency_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    f.module.answer(Answer {
        status: 503,
        ..Answer::ok("{}")
    });
    f.invoice().await;
    f.delivered(1).await;
    f.module.answer(Answer::ok("{}"));
    let seen = f.delivered(2).await;
    let (first, second) = (body_of(&seen[0]), body_of(&seen[1]));
    assert_eq!(first["deliveryId"], second["deliveryId"]);
    assert_eq!(seen[0].header("idempotency-key"), seen[1].header("idempotency-key"));
    assert_eq!(
        (first["attempt"].clone(), second["attempt"].clone()),
        (json!(1), json!(2))
    );
    assert!(f.dead_letters(install).await.is_empty());
}

/// C13, C16, C17: a `400` is dead-lettered at once with a code, never the module's text, and the
/// install's `deadLetters` counts it.
#[sqlx::test(migrations = false)]
async fn a_refused_delivery_is_dead_lettered_at_once_with_a_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    f.module.answer(Answer {
        status: 400,
        ..Answer::ok(r#"{"error": "module-secret-text"}"#)
    });
    f.invoice().await;
    f.delivered(1).await;
    let mut letters = Vec::new();
    for _ in 0..100 {
        letters = f.dead_letters(install).await;
        if !letters.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        letters,
        [(
            "orders".to_owned(),
            "record.created".to_owned(),
            "MODULE_STATUS_400".to_owned(),
            crate::module_deliveries::consumer(install)
        )]
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(f.deliveries().len(), 1, "not retried");
    let path = format!(
        "{}?filter[tenantModule]={install}",
        api_path(&f.h.b, "tenant-module-dead-letters")
    );
    let (status, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["data"][0]["attributes"]["lastError"], "MODULE_STATUS_400");
    assert!(!body.to_string().contains("module-secret-text"));
    let path = format!("{}/{install}", api_path(&f.h.b, INSTALLS));
    let (_, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(body["data"]["attributes"]["deadLetters"], 1, "{body}");
}

/// C8: a disabled install gets nothing, and an event from before the enable is not delivered.
#[sqlx::test(migrations = false)]
async fn a_disabled_install_gets_nothing_and_an_enable_drops_older_events(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    f.invoice().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(f.deliveries().is_empty(), "nothing from while it was disabled");
    f.invoice().await;
    f.delivered(1).await;
}

/// C10, C19: an uninstall deletes the install's durable; the subject has nothing left.
#[sqlx::test(migrations = false)]
async fn uninstall_deletes_the_durable_and_purges(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let name = crate::module_deliveries::consumer(install);
    f.applied(&uninstall_of(install, false), true).await;
    let stream = f.h.nats.jetstream().get_stream("KN_MODULE_DELIVERIES").await.unwrap();
    for _ in 0..100 {
        if stream.consumer_info(&name).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{name} is still there");
}

impl Fixture {
    /// Waits for the install's first dead letter; its id, read through the API.
    async fn dead_letter_id(&self, install: Uuid) -> String {
        let path = format!(
            "{}?filter[tenantModule]={install}",
            api_path(&self.h.b, "tenant-module-dead-letters")
        );
        for _ in 0..100 {
            let (status, body) = self.h.get(&path, &self.h.b, self.h.b.admin).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            if let Some(id) = body["data"][0]["id"].as_str() {
                return id.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no dead letter");
    }

    async fn replay(&self, user: Uuid, amr: &str, letter: &str) -> super::publish::Answered {
        let path = api_path(&self.h.b, "tenant-module-dead-letter-replays");
        let body = json!({"data": {"type": "tenant-module-dead-letter-replays",
            "relationships": {"deadLetter": {"data": {"type": "tenant-module-dead-letters", "id": letter}}}}});
        self.as_user(user, amr, Method::POST, &path, Some(&body)).await
    }
}

/// C18: a dead letter's replay needs `MANAGE_MODULES` (the install's principal is refused), an
/// unknown id is `404`, and a replay reaches the install again at attempt 1 with the same
/// `Idempotency-Key`, the `deliveryId` of the answer, and deletes the row. A replay for a
/// disabled install is `409` and keeps the row; a discard deletes it (`204`).
#[sqlx::test(migrations = false)]
async fn a_dead_letter_is_replayed_with_its_delivery_id_or_discarded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let principal = f.settled(install).await.principal;
    f.module.answer(Answer {
        status: 400,
        ..Answer::ok("{}")
    });
    f.invoice().await;
    let first = f.delivered(1).await;
    let letter = f.dead_letter_id(install).await;

    let service = f.replay(principal, super::super::apply_prereqs::SERVICE, &letter).await;
    assert_eq!(
        service.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        service.body
    );
    let unknown = f.replay(f.h.b.admin, "oidc", &Uuid::now_v7().to_string()).await;
    assert_eq!(
        unknown.refused(),
        (StatusCode::NOT_FOUND, "NOT_FOUND"),
        "{}",
        unknown.body
    );

    f.module.answer(Answer::ok("{}"));
    let replayed = f.replay(f.h.b.admin, "oidc", &letter).await;
    assert_eq!(replayed.status, StatusCode::CREATED, "{}", replayed.body);
    let key = first[0].header("idempotency-key");
    assert_eq!(
        replayed.body["data"]["attributes"]["deliveryId"].as_str(),
        key.as_deref()
    );
    let seen = f.delivered(2).await;
    assert_eq!(seen[1].header("idempotency-key"), key);
    assert_eq!(body_of(&seen[1])["attempt"], 1);
    assert!(f.dead_letters(install).await.is_empty(), "the row is gone");
    let again = f.replay(f.h.b.admin, "oidc", &letter).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND, "{}", again.body);

    f.module.answer(Answer {
        status: 400,
        ..Answer::ok("{}")
    });
    f.invoice().await;
    f.delivered(3).await;
    let letter = f.dead_letter_id(install).await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    let disabled = f.replay(f.h.b.admin, "oidc", &letter).await;
    assert_eq!(
        disabled.refused(),
        (StatusCode::CONFLICT, "MODULE_NOT_ACTIVE"),
        "{}",
        disabled.body
    );
    assert_eq!(f.dead_letters(install).await.len(), 1, "kept");
    let path = format!("{}/{letter}", api_path(&f.h.b, "tenant-module-dead-letters"));
    let discarded = f.as_user(f.h.b.admin, "oidc", Method::DELETE, &path, None).await;
    assert_eq!(discarded.status, StatusCode::NO_CONTENT, "{}", discarded.body);
    assert!(f.dead_letters(install).await.is_empty());
}

/// C17–C19: `kn events dead list` shows a module delivery's dead letter, and its `replay` goes
/// through the same function as the route: the install receives it again at attempt 1 with the
/// same `Idempotency-Key`, and the row is gone.
#[sqlx::test(migrations = false)]
async fn events_dead_covers_module_deliveries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    f.module.answer(Answer {
        status: 400,
        ..Answer::ok("{}")
    });
    f.invoke_dead_letter().await;
    let letter: Uuid = f.dead_letter_id(install).await.parse().unwrap();
    let nats = f.h._server.config();
    let mut out = Vec::new();
    let listed = crate::audit_writer::dead::run(
        &f.h.db,
        &nats,
        "kn-core",
        crate::cli::DeadCommand::List { limit: 50 },
        &mut out,
    )
    .await
    .unwrap();
    assert!(listed);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains(&letter.to_string()), "{text}");
    assert!(text.contains("MODULE_STATUS_400"), "{text}");

    f.module.answer(Answer::ok("{}"));
    let mut out = Vec::new();
    let replayed = crate::audit_writer::dead::run(
        &f.h.db,
        &nats,
        "kn-core",
        crate::cli::DeadCommand::Replay { id: letter },
        &mut out,
    )
    .await
    .unwrap();
    assert!(replayed, "{}", String::from_utf8_lossy(&out));
    let seen = f.delivered(2).await;
    assert_eq!(seen[0].header("idempotency-key"), seen[1].header("idempotency-key"));
    assert_eq!(body_of(&seen[1])["attempt"], 1);
    assert!(f.dead_letters(install).await.is_empty());
}

impl Fixture {
    /// One invoice whose delivery the module refuses; waits until it was sent.
    async fn invoke_dead_letter(&self) {
        let before = self.deliveries().len();
        self.invoice().await;
        self.delivered(before + 1).await;
    }
}
