//! Kn-dev spec p4/05 C6–C16 on the core process as `serve` wires it, with the recording module of
//! spec p4/03's cases: a record change reaches the install's subscription through the fan-out, the
//! delivery stream and the install's own consumer; what an answer means; the dead letter; and the
//! supervisor's durables.

use std::collections::BTreeSet;

use kn_nats::work::WorkMessage;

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
        self.installed_version(&ledger("1.0.0"), manifest).await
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
    assert_eq!(
        sent["event"]["record"]["id"]
            .as_str()
            .and_then(|id| crate::testing::parse_any(id).ok()),
        Some(record)
    );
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

// Kn-dev spec p4/05 §9's internal cases: the supervisor and its durables (C10), the dead letter's
// write (C16) and the fan-out's acks (C6), each on the process as `serve` wires it, with a second
// replica where the rule is about two.

const DELIVERY_STREAM: &str = "KN_MODULE_DELIVERIES";

/// A dead letter's write that outlasts [`SHORT_ACK`]'s ack wait.
const SLOW_DEAD_LETTERS: &str = "CREATE OR REPLACE FUNCTION p405_dead_letter_insert() RETURNS trigger \
     LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(3); RETURN NEW; END $$";

/// A dead letter's write that fails.
const REFUSED_DEAD_LETTERS: &str = "CREATE OR REPLACE FUNCTION p405_dead_letter_insert() RETURNS trigger \
     LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'p405 refuses dead letters'; END $$";

/// An ack wait shorter than a slow dead letter's write (spec ranges are bypassed: the fixture
/// writes these rows directly), and one retry, so the second attempt is the last.
const SHORT_ACK: &[(&str, &str)] = &[
    ("modules.events.backoff-seconds", "[1]"),
    ("events.consumer.kn-module-deliveries.ack-wait-ms", "2000"),
    ("events.consumer.kn-module-deliveries.handler-timeout-ms", "1500"),
];

/// Waits (20 s at most) until `check` holds of what `read` gives; that value.
async fn until<V, F>(mut read: impl FnMut() -> F, check: impl Fn(&V) -> bool) -> V
where
    V: std::fmt::Debug,
    F: std::future::Future<Output = V>,
{
    let mut last = read().await;
    for _ in 0..200 {
        if check(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        last = read().await;
    }
    panic!("never held: {last:#?}");
}

/// Sets a platform setting through the settings API, as an operator does.
async fn set_platform(h: &Harness, key: &str, value: &str) {
    let body = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "platform", "key": key, "value": serde_json::from_str::<Value>(value).unwrap()
    }}});
    let path = format!("/{}/api/admin/setting-values", h.a.slug);
    let (status, answer) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert!(status.is_success(), "{key}: {status} {answer}");
}

impl Fixture {
    /// A second core process, a replica, on the fixture's database and NATS, calling the module as
    /// the first does (the identity stand-in, the resolver); ready.
    async fn replica(&self) -> Running {
        let timeouts = core_settings::SettingsTimeouts::new(DbOptions::default());
        let served = self.h.tdb.db().with_timeouts(Arc::new(timeouts.clone()));
        let tenants = TenantRegistry::new(served.clone());
        let settings = crate::settings::over(&served, &tenants);
        timeouts.bind(settings.clone());
        let mut outbound = crate::testing::outbound(core_modules::native::NativeAddresses::none());
        let identity = url::Url::parse(&format!("http://127.0.0.1:{}", self._identity.port)).unwrap();
        outbound.principal_tokens = Some(crate::config::PrincipalTokens {
            identity_internal_url: identity,
            issuer_base: super::super::module_calls::ISSUER_BASE.to_owned(),
        });
        // A connection of its own: a replica's shutdown drains its NATS client.
        let nats = kn_nats::Nats::connect(
            &self.h._server.config(),
            "authz-replica-core",
            kn_nats::NatsOptions::default(),
        )
        .unwrap();
        nats.wait_connected(Duration::from_secs(10)).await.unwrap();
        let lookup = core_modules::call::SharedLookup(Arc::new(Resolves(local_address())));
        let running = Running::start_with_lookup(served, nats, settings, tenants, outbound, Some(lookup)).await;
        running.wait_ready().await;
        running
    }

    /// Emits the install's `ConfigChanged`, as an install write does, through the outbox.
    async fn changed(&self, install: Uuid) {
        let scope = self.h.scope(&self.h.b).await;
        let mut tx = self
            .h
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let event = core_events::ConfigChanged {
            collection: core_events::authz::TENANT_MODULES.to_owned(),
            record_id: install,
            change: core_events::ConfigChange::Updated,
            version: None,
            changed_fields: vec!["status".to_owned()],
            parents: std::collections::BTreeMap::new(),
        };
        let context = kn_nats::EventContext {
            correlation_id: None,
            user_id: None,
            org_node: None,
        };
        let pending = core_events::emit_config_changed(&self.h.emitter, &mut tx, &context, event)
            .await
            .unwrap();
        self.h.emitter.outbox().commit(tx, vec![pending]).await.unwrap();
    }

    /// The install's durable on the delivery stream.
    async fn durable(&self, install: Uuid) -> async_nats::jetstream::consumer::Info {
        let stream = self.h.nats.jetstream().get_stream(DELIVERY_STREAM).await.unwrap();
        stream
            .consumer_info(&crate::module_deliveries::consumer(install))
            .await
            .unwrap()
    }

    /// The durables of the delivery stream, sorted.
    async fn durables(&self) -> Vec<String> {
        kn_nats::work::durables(&self.h.nats, DELIVERY_STREAM, "")
            .await
            .unwrap()
    }

    /// Publishes a message on the install's delivery subject; its stream sequence.
    async fn put(&self, install: Uuid) -> u64 {
        let subject = crate::module_fanout::delivery_subject(self.h.b.uuid(), install, "orders");
        let ack = self
            .h
            .nats
            .jetstream()
            .publish(subject, bytes::Bytes::from_static(b"{}"))
            .await
            .unwrap();
        ack.await.unwrap().sequence
    }

    /// The fan-out's durable on `KELTA_RECORDS`.
    async fn fanout(&self) -> async_nats::jetstream::consumer::Info {
        let stream = self.h.nats.jetstream().get_stream("KELTA_RECORDS").await.unwrap();
        stream
            .consumer_info(crate::module_fanout::RECORDS_CONSUMER)
            .await
            .unwrap()
    }

    /// The last invoice's record event on `KELTA_RECORDS`, as the fan-out receives it.
    async fn record_event(&self) -> WorkMessage {
        let subject = format!("kelta.record.changed.{}.{COLLECTION}", self.h.b.uuid());
        let stream = self.h.nats.jetstream().get_stream("KELTA_RECORDS").await.unwrap();
        for _ in 0..100 {
            if let Ok(raw) = stream.get_last_raw_message_by_subject(&subject).await {
                return WorkMessage {
                    subject: raw.subject.to_string(),
                    headers: raw
                        .headers
                        .iter()
                        .flat_map(|(name, values)| {
                            values.iter().map(move |v| (name.to_string(), v.as_str().to_owned()))
                        })
                        .collect(),
                    payload: raw.payload,
                    message_id: None,
                    stream_seq: raw.sequence,
                    deliveries: 1,
                };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no record event on {subject}");
    }

    /// The install's dead letters: `(stream sequence, deliveries, last error)`.
    async fn letters(&self, install: Uuid) -> Vec<(i64, i32, String)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as(
            "SELECT stream_seq, deliveries, last_error FROM event_dead_letter WHERE tenant_module_id = $1 \
             ORDER BY created_at",
        )
        .bind(install)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// A trigger on `event_dead_letter` that runs `function` (`p405_dead_letter_insert`) before
    /// every insert.
    async fn on_dead_letter_insert(&self, function: &'static str) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(function).execute(&mut admin).await.unwrap();
        sqlx::query(
            "CREATE OR REPLACE TRIGGER p405_dead_letter_insert BEFORE INSERT ON event_dead_letter \
             FOR EACH ROW EXECUTE FUNCTION p405_dead_letter_insert()",
        )
        .execute(&mut admin)
        .await
        .unwrap();
    }

    async fn drop_dead_letter_trigger(&self) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query("DROP TRIGGER p405_dead_letter_insert ON event_dead_letter")
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

/// C10, rule 3: the supervisor changes its set of loops only in its `ConfigChanged` handler. An
/// install failed behind its back (SQL, no event) keeps its loop, so a delivery on its subject is
/// still taken; once the install's `ConfigChanged` arrives the loop stops and the durable stays, so
/// the next delivery waits on the stream.
#[sqlx::test(migrations = false)]
async fn the_supervisor_changes_only_on_config_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let mut admin = f.h.tdb.admin().await;
    sqlx::query("UPDATE tenant_module SET last_error = '{\"code\": \"X\", \"detail\": \"x\"}'::jsonb WHERE id = $1")
        .bind(install)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(f.row(install).await.unwrap().status, "failed");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let first = f.put(install).await;
    until(
        || f.durable(install),
        |info| info.delivered.stream_sequence >= first && info.num_ack_pending == 0 && info.num_pending == 0,
    )
    .await;

    f.changed(install).await;
    // The stopped loop's last pull expires; no loop pulls again.
    until(|| f.durable(install), |info| info.num_waiting == 0).await;
    let second = f.put(install).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let info = f.durable(install).await;
    assert_eq!(info.num_pending, 1, "nothing takes it: {info:#?}");
    assert!(info.delivered.stream_sequence < second, "{info:#?}");
}

/// C10, R6: every replica runs its loop on the one durable `kn-module-<installId>`: the broker
/// hands each delivery to one of them, and one replica's shutdown keeps the durable for the rest.
#[sqlx::test(migrations = false)]
async fn two_replicas_share_one_durable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let second = f.replica().await;
    let name = crate::module_deliveries::consumer(install);
    assert_eq!(
        f.durables().await,
        std::slice::from_ref(&name),
        "one durable for both replicas"
    );
    until(|| f.durable(install), |info| info.num_waiting >= 2).await;

    for _ in 0..4 {
        f.invoice().await;
    }
    f.delivered(4).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let seen = f.deliveries();
    let keys: BTreeSet<Option<String>> = seen.iter().map(|s| s.header("idempotency-key")).collect();
    assert_eq!((seen.len(), keys.len()), (4, 4), "each delivery once");

    assert_eq!(second.stop().await, kn_service::Exit::Clean);
    assert_eq!(f.durables().await, [name], "a replica's shutdown keeps the durable");
    f.invoice().await;
    f.delivered(5).await;
}

/// C10: the startup task deletes every `kn-module-*` durable whose install no longer exists and
/// keeps the rest: a disabled install's durable, and another consumer's.
#[sqlx::test(migrations = false)]
async fn startup_deletes_orphan_durables(pool: PgPoolOptions, connect: PgConnectOptions) {
    use async_nats::jetstream::consumer::{AckPolicy, pull};

    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    let tenant = f.h.b.uuid();
    let gone = Uuid::now_v7();
    let stream = f.h.nats.jetstream().get_stream(DELIVERY_STREAM).await.unwrap();
    for (name, filter) in [
        (
            crate::module_deliveries::consumer(gone),
            crate::module_deliveries::filter(tenant, gone),
        ),
        (
            "kn-module-not-an-install".to_owned(),
            "kn.module.delivery.none.x.>".to_owned(),
        ),
        ("p405-other".to_owned(), "kn.module.delivery.none.y.>".to_owned()),
    ] {
        stream
            .create_consumer(pull::Config {
                durable_name: Some(name),
                filter_subject: filter,
                ack_policy: AckPolicy::Explicit,
                ..Default::default()
            })
            .await
            .unwrap();
    }
    assert_eq!(f.durables().await.len(), 4);

    let second = f.replica().await;
    assert_eq!(
        f.durables().await,
        [crate::module_deliveries::consumer(install), "p405-other".to_owned()]
    );
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C10, C25: a platform settings change updates each durable in place: its in-flight cap and ack
/// wait change, and it is neither made again nor moved.
#[sqlx::test(migrations = false)]
async fn a_settings_change_updates_durables_in_place(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    f.invoice().await;
    f.delivered(1).await;
    let before = until(
        || f.durable(install),
        |info| info.delivered.stream_sequence > 0 && info.num_ack_pending == 0,
    )
    .await;
    assert_eq!(before.config.max_ack_pending, 8);
    assert_eq!(before.config.ack_wait, Duration::from_secs(45));

    set_platform(&f.h, "modules.events.max-in-flight", "3").await;
    set_platform(&f.h, "events.consumer.kn-module-deliveries.ack-wait-ms", "50000").await;
    let after = until(
        || f.durable(install),
        |info| info.config.max_ack_pending == 3 && info.config.ack_wait == Duration::from_secs(50),
    )
    .await;
    assert_eq!(after.created, before.created, "updated, not made again");
    assert_eq!(
        after.delivered.stream_sequence, before.delivered.stream_sequence,
        "its position kept"
    );
    f.invoice().await;
    f.delivered(2).await;
}

/// C16: the last attempt's dead letter is still being written when the ack wait ends, so the
/// broker redelivers it to the other replica, which writes it again: one row, and nothing left.
#[sqlx::test(migrations = false)]
async fn a_redelivered_last_attempt_writes_one_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, SHORT_ACK).await;
    let install = f.installed(&orders(1000)).await;
    let second = f.replica().await;
    until(|| f.durable(install), |info| info.num_waiting >= 2).await;
    f.invoice().await;
    f.delivered(1).await;

    f.on_dead_letter_insert(SLOW_DEAD_LETTERS).await;
    f.module.answer(Answer {
        status: 503,
        ..Answer::ok("{}")
    });
    f.invoice().await;
    // Attempt 1 is retried; attempt 2 is the last and dead-letters; its redelivery is attempt 3.
    let seen = f.delivered(4).await;
    let slow: Vec<Value> = seen[1..].iter().map(body_of).collect();
    assert!(
        slow.iter().all(|body| body["deliveryId"] == slow[0]["deliveryId"]),
        "{slow:?}"
    );
    let attempts: Vec<&Value> = slow.iter().map(|body| &body["attempt"]).collect();
    assert_eq!(attempts[..3], [&json!(1), &json!(2), &json!(3)], "{attempts:?}");
    until(
        || f.durable(install),
        |info| info.num_ack_pending == 0 && info.num_pending == 0,
    )
    .await;
    // Both writes have ended: the second waited on the first's row.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let letters = f.letters(install).await;
    assert_eq!(letters.len(), 1, "{letters:?}");
    assert_eq!(letters[0].2, "MODULE_STATUS_503");
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C16: a dead letter whose write fails is not acked: the delivery is naked and comes back, and
/// once the write succeeds there is one row.
#[sqlx::test(migrations = false)]
async fn a_failed_dead_letter_write_naks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let install = f.installed(&orders(5000)).await;
    f.on_dead_letter_insert(REFUSED_DEAD_LETTERS).await;
    f.module.answer(Answer {
        status: 400,
        ..Answer::ok("{}")
    });
    f.invoice().await;
    let seen = f.delivered(2).await;
    assert_eq!(seen[0].header("idempotency-key"), seen[1].header("idempotency-key"));
    assert_eq!(
        (
            body_of(&seen[0])["attempt"].clone(),
            body_of(&seen[1])["attempt"].clone()
        ),
        (json!(1), json!(2))
    );
    assert!(f.letters(install).await.is_empty());

    f.drop_dead_letter_trigger().await;
    let letters = until(|| f.letters(install), |letters| !letters.is_empty()).await;
    assert_eq!(letters.len(), 1, "{letters:?}");
    assert!(letters[0].1 >= 2, "{letters:?}");
    assert_eq!(letters[0].2, "MODULE_STATUS_400");
    until(
        || f.durable(install),
        |info| info.num_ack_pending == 0 && info.num_pending == 0,
    )
    .await;
}

/// C6: a delivery the stream does not acknowledge leaves its source event unacked: the fan-out
/// naks it and takes it again, and once the stream takes deliveries again it is delivered once.
#[sqlx::test(migrations = false)]
async fn a_failed_publish_is_never_acked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    f.installed(&orders(5000)).await;
    let js = f.h.nats.jetstream();
    let mut stream = js.get_stream(DELIVERY_STREAM).await.unwrap();
    let config = stream.info().await.unwrap().config.clone();
    let mut refusing = config.clone();
    refusing.max_message_size = 16;
    js.update_stream(&refusing).await.unwrap();

    f.invoice().await;
    let seq = f.record_event().await.stream_seq;
    let info = until(
        || f.fanout(),
        |info| info.delivered.stream_sequence >= seq && info.num_redelivered >= 1,
    )
    .await;
    assert!(info.ack_floor.stream_sequence < seq, "not acked: {info:#?}");
    assert!(f.deliveries().is_empty());

    js.update_stream(&config).await.unwrap();
    f.delivered(1).await;
    until(|| f.fanout(), |info| info.ack_floor.stream_sequence >= seq).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(f.deliveries().len(), 1);
}

/// C6: an event no subscription row names is acked at once, counted `no_subscription`, and makes
/// no delivery.
#[sqlx::test(migrations = false)]
async fn an_event_no_row_names_is_acked_and_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::module_fanout::{ModuleFanout, Outcome, RECORDS_CONSUMER, Source};

    let f = Fixture::new(pool, connect, FAST).await;
    let updates = json!({ "subscriptions": [
        {"key": "orders", "eventTypes": ["record.updated"], "collections": [COLLECTION], "timeoutMs": 5000}
    ]});
    f.installed(&updates).await;
    f.invoice().await;
    let event = f.record_event().await;
    until(|| f.fanout(), |info| info.ack_floor.stream_sequence >= event.stream_seq).await;
    let tenants = TenantRegistry::new(f.h.db.clone());
    tenants.load().await.unwrap();
    let settings = crate::settings::over(&f.h.db, &tenants);
    settings.load().await.unwrap();
    let fanout = ModuleFanout::new(f.h.db.clone(), tenants, settings, f.h.nats.clone(), Source::Records);
    let outcome = fanout.fan_out(&event).await.unwrap();
    assert_eq!((outcome, outcome.label()), (Outcome::NoSubscription, "no_subscription"));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(f.deliveries().is_empty());
    let mut admin = f.h.tdb.admin().await;
    let fanout_letters: i64 = sqlx::query_scalar("SELECT count(*) FROM event_dead_letter WHERE consumer = $1")
        .bind(RECORDS_CONSUMER)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(fanout_letters, 0);
}

// Kn-dev spec p4/05 C12: the record a delivery carries is the one the install's principal reads at
// the attempt (`record_tools::principal_projection`, `ToolProjection::admits`).

/// A tenant collection whose rows only their creator reads (spec p2/25). The tenant's admin
/// creates it, not the projection's package: a module is the custodian of the owner-scoped
/// collections its own package creates and reads them whole (kn-dev spec p6/02 C7b).
const OWNED: &str = "ledger_owned";

/// A version whose `COLLECTION` has `amount`, `secret` and `note`; the principal reads it, and
/// none of its fields in `hidden`.
fn projected<'a>(version: &'a str, hidden: &[&str]) -> Version<'a> {
    let field = |name: &str, kind: &str| json!({ "collectionId": COLLECTION, "name": name, "fieldType": kind, "displayName": name });
    let fields: Vec<Value> = hidden
        .iter()
        .map(|name| json!({ "collection": COLLECTION, "field": name, "visibility": "HIDDEN" }))
        .collect();
    Version {
        id: MODULE,
        version,
        files: vec![
            records("collections", json!([collection_row(COLLECTION, "Invoices")])),
            records(
                "fields",
                json!([
                    field("amount", "INTEGER"),
                    field("secret", "STRING"),
                    field("note", "TEXT")
                ]),
            ),
        ],
        permissions: json!({
            "system": [],
            "objects": [
                { "collection": COLLECTION, "actions": ["read"] },
            ],
            "fields": fields,
        }),
    }
}

/// One subscription `orders` to `types` of `collections`.
fn watching(types: &[&str], collections: &[&str]) -> Value {
    json!({ "subscriptions": [
        {"key": "orders", "eventTypes": types, "collections": collections, "timeoutMs": 5000}
    ]})
}

impl Fixture {
    /// Installs `version` with `manifest` and waits for its consumer. The apply allows
    /// destructive steps: an owner-scoped collection is one (it hides rows from readers).
    async fn installed_version(&self, version: &Version<'_>, manifest: &Value) -> Uuid {
        let stored = self.stored_with(version, manifest).await;
        let applied = self.applied(&install_of(&stored), true).await;
        let install = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        self.settled(install).await;
        self.consuming(install).await;
        install
    }

    /// Creates a record of `collection` with `attributes` as the tenant's admin (retried while
    /// authorization converges after the install); its id.
    async fn admin_created(&self, collection: &str, attributes: Value) -> Uuid {
        let (status, body) = self.create(collection, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body).parse().unwrap()
    }
}

/// The delivered `event`s, oldest first.
fn events_of(seen: &[Seen]) -> Vec<Value> {
    seen.iter().map(|seen| body_of(seen)["event"].clone()).collect()
}

/// C12: a field the principal's grants hide is absent from `record`, from `previous` and from
/// `changedFields`; the fields it reads are there.
#[sqlx::test(migrations = false)]
async fn a_hidden_field_is_absent_from_record_previous_and_changed_fields(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, FAST).await;
    let manifest = watching(&["record.created", "record.updated"], &[COLLECTION]);
    f.installed_version(&projected("1.0.0", &["secret"]), &manifest).await;
    let id = f
        .admin_created(COLLECTION, json!({"amount": 1, "secret": "first"}))
        .await;
    f.delivered(1).await;
    let (status, body) =
        f.h.patch(
            &f.h.b,
            f.h.b.admin,
            COLLECTION,
            &id.to_string(),
            json!({"amount": 2, "secret": "second"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = events_of(&f.delivered(2).await);
    let (created, updated) = (&events[0], &events[1]);
    assert_eq!(created["change"], "created", "{created}");
    assert_eq!(created["record"]["attributes"]["amount"], 1, "{created}");
    assert_eq!(updated["change"], "updated", "{updated}");
    assert_eq!(updated["record"]["attributes"]["amount"], 2, "{updated}");
    assert_eq!(updated["previous"]["attributes"]["amount"], 1, "{updated}");
    let changed = updated["changedFields"].as_array().unwrap();
    assert!(changed.contains(&json!("amount")), "{updated}");
    assert!(!changed.contains(&json!("secret")), "{updated}");
    for event in &events {
        assert!(event["record"]["attributes"].get("secret").is_none(), "{event}");
        assert!(
            !event.to_string().contains("first") && !event.to_string().contains("second"),
            "{event}"
        );
    }
    assert!(updated["previous"]["attributes"].get("secret").is_none(), "{updated}");
}

/// C12: a record outside the principal's read scope (an owner-scoped collection, a row another user
/// created) is acked and dropped, with no dead letter; a readable one after it is delivered.
#[sqlx::test(migrations = false)]
async fn an_unreadable_record_is_dropped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    f.admin_created(
        "collections",
        json!({ "name": OWNED, "displayName": "Owned", "ownerField": "createdBy",
            "ownerScope": "ALL", "ownerScopeReads": true }),
    )
    .await;
    let manifest = watching(&["record.created"], &[OWNED, COLLECTION]);
    let mut version = projected("1.0.0", &[]);
    version.permissions["objects"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "collection": OWNED, "actions": ["read"] }));
    let install = f.installed_version(&version, &manifest).await;
    f.admin_created(OWNED, json!({})).await;
    let readable = f.admin_created(COLLECTION, json!({"amount": 1})).await;
    let info = until(
        || f.durable(install),
        |info| info.ack_floor.consumer_sequence >= 2 && info.num_ack_pending == 0 && info.num_pending == 0,
    )
    .await;
    assert_eq!(info.num_redelivered, 0, "acked, not retried: {info:#?}");
    let events = events_of(&f.deliveries());
    assert_eq!(events.len(), 1, "{events:#?}");
    assert_eq!(events[0]["record"]["type"], COLLECTION);
    assert_eq!(
        events[0]["record"]["id"]
            .as_str()
            .and_then(|id| crate::testing::parse_any(id).ok()),
        Some(readable)
    );
    assert!(f.dead_letters(install).await.is_empty());
}

/// C12: a slim event (spec p1/05 R10) is delivered with `payloadOmitted`, a `record` of its type
/// and id only, and no `previous`: the module reads the record with its token.
#[sqlx::test(migrations = false)]
async fn a_slim_event_carries_type_and_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [FAST, &[("events.max-payload-bytes", "2000")]].concat();
    let f = Fixture::new(pool, connect, &settings).await;
    let manifest = watching(&["record.created"], &[COLLECTION]);
    f.installed_version(&projected("1.0.0", &[]), &manifest).await;
    let id = f
        .admin_created(COLLECTION, json!({"amount": 1, "note": "n".repeat(3000)}))
        .await;
    let event = events_of(&f.delivered(1).await).remove(0);
    assert_eq!(event["payloadOmitted"], true, "{event}");
    let prefix = crate::testing::test_prefix(COLLECTION);
    let prefixes = core_model::Prefixes::of([(COLLECTION, prefix.as_str())]);
    assert_eq!(
        event["record"],
        json!({"type": COLLECTION, "id": prefixes.wire(COLLECTION, &id.to_string())}),
        "{event}"
    );
    assert_eq!(event["previous"], Value::Null, "{event}");
    assert_eq!(event["change"], "created", "{event}");
}

/// C12, C16, C18: a dead letter keeps the event, not what was sent, so its replay is projected
/// under the grants of the replay: a field an upgrade hid since is absent.
#[sqlx::test(migrations = false)]
async fn a_replay_is_projected_under_the_grants_of_now(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, FAST).await;
    let manifest = watching(&["record.created"], &[COLLECTION]);
    let install = f.installed_version(&projected("1.0.0", &[]), &manifest).await;
    f.module.answer(Answer {
        status: 400,
        ..Answer::ok("{}")
    });
    f.admin_created(COLLECTION, json!({"amount": 1, "secret": "then"}))
        .await;
    let first = events_of(&f.delivered(1).await).remove(0);
    assert_eq!(first["record"]["attributes"]["secret"], "then", "{first}");
    let letter = f.dead_letter_id(install).await;

    // The module answers again before the upgrade: its `upgraded` notice must be taken.
    f.module.answer(Answer::ok("{}"));
    let narrower = f.stored_with(&projected("1.1.0", &["secret"]), &manifest).await;
    f.applied(&upgrade_of(install, &narrower), true).await;
    assert_eq!(f.settled(install).await.status, "active");
    let replayed = f.replay(f.h.b.admin, "oidc", &letter).await;
    assert_eq!(replayed.status, StatusCode::CREATED, "{}", replayed.body);
    let seen = f.delivered(2).await;
    assert_eq!(seen[0].header("idempotency-key"), seen[1].header("idempotency-key"));
    let again = events_of(&seen).remove(1);
    assert_eq!(again["id"], first["id"], "the same event");
    assert_eq!(again["record"]["attributes"]["amount"], 1, "{again}");
    assert!(again["record"]["attributes"].get("secret").is_none(), "{again}");
    assert!(!again.to_string().contains("then"), "{again}");
}

/// Kn-dev spec p9/06 R40: a delivery's event names the node it is about, the envelope's
/// `orgNodeId`: the node a module named when it published, and the tenant's root (its id) for an
/// event that names none.
#[sqlx::test(migrations = false)]
async fn event_names_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::super::apply_prereqs::SERVICE;
    use super::publish::{PAID, event, publisher};
    let f = Fixture::new(pool, connect, FAST).await;
    let version = f.stored_with(&publisher(), &json!({})).await;
    let (install, _) = f.install(&version).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");
    let subscriber = Version {
        id: "acc-billing",
        version: "1.0.0",
        files: Vec::new(),
        permissions: json!({}),
    };
    let paid = json!({"subscriptions": [{"key": "paid", "eventTypes": [PAID], "timeoutMs": 5000}]});
    let stored = f.stored_with(&subscriber, &paid).await;
    let (billing, _) = f.install(&stored).await;
    assert_eq!(f.settled(billing).await.status, "active");
    f.consuming(billing).await;

    let x = f.h.region_node(&f.h.b, "X").await;
    let mut at_x = event(None, PAID, json!({"invoiceId": "inv-x"}));
    at_x["data"]["relationships"] = json!({"orgNode": {"data": {"type": "org-nodes", "id": x}}});
    let named = f.publish(row.principal, SERVICE, &at_x).await;
    assert_eq!(named.status, StatusCode::CREATED, "{}", named.body);
    let seen = f.delivered(1).await;
    let sent = body_of(&seen[0]);
    assert_eq!(sent["event"]["payload"]["invoiceId"], "inv-x");
    assert_eq!(
        sent["event"]["orgNodeId"],
        json!(f.h.registry.prefixes().wire("org-nodes", &x.to_string())),
        "the named node"
    );

    let root = f
        .publish(
            row.principal,
            SERVICE,
            &event(None, PAID, json!({"invoiceId": "inv-root"})),
        )
        .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let seen = f.delivered(2).await;
    let sent = body_of(&seen[1]);
    assert_eq!(sent["event"]["payload"]["invoiceId"], "inv-root");
    assert_eq!(
        sent["event"]["orgNodeId"],
        json!(f.h.registry.prefixes().wire("org-nodes", &f.h.b.uuid().to_string())),
        "none names the root"
    );
}
