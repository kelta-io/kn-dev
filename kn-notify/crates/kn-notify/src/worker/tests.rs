#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use kn_nats::{Nats, NatsOptions, testing::NatsServer};
use kn_outbox::{Relay, RelaySettings};
use kn_settings::{Layers, PlatformValue, Scope, Settings, testing::StaticLayers};
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpListener,
};

async fn relay_server() -> (u16, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = socket.into_split();
        writer
            .write_all(b"220 localhost test SMTP\r\n")
            .await
            .unwrap();
        let mut reader = BufReader::new(&mut reader);
        let mut body = String::new();
        let mut data = false;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            if data {
                if line == ".\r\n" {
                    data = false;
                    writer
                        .write_all(b"250 Accepted untrusted SECRET response ada@example.com\r\n")
                        .await
                        .unwrap();
                } else {
                    body.push_str(&line);
                }
                continue;
            }
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("EHLO ") {
                writer
                    .write_all(b"250-localhost\r\n250 8BITMIME\r\n")
                    .await
                    .unwrap();
            } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                writer.write_all(b"250 OK\r\n").await.unwrap();
            } else if upper == "DATA\r\n" {
                data = true;
                writer.write_all(b"354 End with dot\r\n").await.unwrap();
            } else if upper == "QUIT\r\n" {
                writer.write_all(b"221 Bye\r\n").await.unwrap();
                break;
            } else {
                panic!("Unexpected test SMTP verb");
            }
        }
        body
    });
    (port, task)
}
/// No credential is configured in these tests, so the worker never calls core.
fn no_core() -> crate::core_client::Client {
    crate::core_client::Client::new(
        url::Url::parse("http://127.0.0.1:9/").unwrap(),
        kn_config::Secret::new("internal-test-token".to_owned()),
    )
    .unwrap()
}
async fn settings(port: u16) -> NotifySettings {
    settings_with(port, &[]).await
}
/// [`settings`] plus `extra` platform values.
async fn settings_with(port: u16, extra: &[(&str, serde_json::Value)]) -> NotifySettings {
    let mut definitions = crate::settings::definitions();
    definitions.push(crate::api::tests::public_base_url_definition());
    let layers = Layers {
        definitions,
        values: [
            ("notify.smtp.host", json!("127.0.0.1")),
            ("notify.smtp.port", json!(port)),
            ("notify.smtp.tls", json!("none")),
            ("notify.from.address", json!("sender@example.com")),
        ]
        .into_iter()
        .chain(extra.iter().cloned())
        .map(|(key, value)| PlatformValue {
            scope: Scope::Platform,
            tier_id: None,
            key: key.to_owned(),
            value,
        })
        .collect(),
        ..Layers::default()
    };
    let settings = NotifySettings::new(Settings::new(
        Arc::new(StaticLayers::new(layers)),
        crate::settings::fallback_registry(),
    ));
    settings.settings().load().await.unwrap();
    settings
}

#[sqlx::test(migrations = false)]
async fn committed_outbox_reaches_smtp_and_parts_clear_before_ack(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = store::tests::setup(pool, connect).await;
    let server = NatsServer::start();
    let nats = Nats::connect(&server.config(), "kn-notify-test", NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(30)).await.unwrap();
    let js = nats.jetstream().clone();
    queue::provision(&js, 1_048_576).await.unwrap();
    let (port, smtp) = relay_server().await;
    let settings = settings(port).await;
    let id = store::tests::add(&stack, &stack.a, "api", None).await;
    let relay = Relay::new(
        &stack.db,
        stack.outbox.clone(),
        Arc::new(nats.clone()),
        RelaySettings {
            tasks: 1,
            poll: Duration::from_millis(10),
            ..RelaySettings::default()
        },
    );
    let relay_stop = CancellationToken::new();
    let cancel = relay_stop.clone();
    let relay_task = tokio::spawn(async move { relay.run(cancel).await });
    let worker = Worker::new(
        stack.db.clone(),
        js.clone(),
        settings,
        no_core(),
        crate::tls::Roots::webpki(),
        crate::api::tests::test_keys(),
    );
    let worker_stop = CancellationToken::new();
    let cancel = worker_stop.clone();
    let worker_task = tokio::spawn(async move { worker.run(cancel).await });
    let mut admin = stack.tdb.admin().await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let row: (String, Option<Vec<u8>>, Option<Vec<u8>>) = sqlx::query_as(
                "SELECT status,body_html,body_text FROM notify.email_message WHERE id=$1",
            )
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
            let mut stream = js.get_stream(queue::NAME).await.unwrap();
            if row.0 == "SENT" && stream.info().await.unwrap().state.messages == 0 {
                assert!(row.1.is_none() && row.2.is_none());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker_stop.cancel();
    worker_task.await.unwrap().unwrap();
    relay_stop.cancel();
    relay_task.await.unwrap().unwrap();
    let body = smtp.await.unwrap();
    assert!(body.contains("SECRET-TOKEN"));
    assert!(body.contains("Auto-Submitted: auto-generated"));
    let (error, relay_id): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT last_error,relay_message_id FROM notify.email_message WHERE id=$1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(error.is_none());
    assert_eq!(relay_id, Some(format!("<{id}@example.com>")));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(count, 0);
    nats.drain(Duration::from_secs(5)).await.unwrap();
    stack.db.close().await;
}

#[sqlx::test(migrations = false)]
async fn abandoned_live_lease_defers_work_then_recovers_after_expiry(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = store::tests::setup(pool, connect).await;
    let server = NatsServer::start();
    let nats = Nats::connect(
        &server.config(),
        "kn-notify-crash-test",
        NatsOptions::default(),
    )
    .unwrap();
    nats.wait_connected(Duration::from_secs(30)).await.unwrap();
    let js = nats.jetstream().clone();
    queue::provision(&js, 1_048_576).await.unwrap();
    let (port, smtp) = relay_server().await;
    let settings = settings(port).await;
    let id = store::tests::add(&stack, &stack.a, "api", None).await;
    // Persist the original owner's claim, then abandon it without an outcome, as a crashed
    // process would. A subsequent broker delivery must not ACK this still-live lease.
    let scope = store::scope(stack.a.id());
    let mut tx = stack
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let first = store::claim(&mut tx, id, Duration::from_secs(10), 5)
        .await
        .unwrap();
    assert!(matches!(first, store::Claim::Send(_)));
    tx.commit().await.unwrap();
    drop(first);
    let relay = Relay::new(
        &stack.db,
        stack.outbox.clone(),
        Arc::new(nats.clone()),
        RelaySettings {
            tasks: 1,
            poll: Duration::from_millis(10),
            ..RelaySettings::default()
        },
    );
    let relay_stop = CancellationToken::new();
    let stop = relay_stop.clone();
    let relay_task = tokio::spawn(async move { relay.run(stop).await });
    let consumer = queue::consumer(&js, settings.platform().lease())
        .await
        .unwrap();
    let mut batch = consumer
        .fetch()
        .max_messages(1)
        .expires(Duration::from_secs(5))
        .messages()
        .await
        .unwrap();
    let message = batch.next().await.unwrap().unwrap();
    let worker = Worker::new(
        stack.db.clone(),
        js.clone(),
        settings,
        no_core(),
        crate::tls::Roots::webpki(),
        crate::api::tests::test_keys(),
    );
    worker.deliver(message).await.unwrap();
    let mut stream = js.get_stream(queue::NAME).await.unwrap();
    assert_eq!(stream.info().await.unwrap().state.messages, 1);
    assert!(
        !smtp.is_finished(),
        "live owner must prevent a second SMTP attempt"
    );
    let mut admin = stack.tdb.admin().await;
    let row: (String, i32, bool) = sqlx::query_as(
        "SELECT status,attempts,body_html IS NOT NULL FROM notify.email_message WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(row, ("SENDING".into(), 1, true));
    let worker_stop = CancellationToken::new();
    let stop = worker_stop.clone();
    let worker_task = tokio::spawn(async move { worker.run(stop).await });
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let row: (String, i32, bool) = sqlx::query_as("SELECT status,attempts,body_html IS NULL AND body_text IS NULL FROM notify.email_message WHERE id=$1")
                .bind(id).fetch_one(&mut admin).await.unwrap();
            if row.0 == "SENT" && stream.info().await.unwrap().state.messages == 0 {
                assert_eq!(row, ("SENT".into(), 2, true));
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    worker_stop.cancel();
    worker_task.await.unwrap().unwrap();
    relay_stop.cancel();
    relay_task.await.unwrap().unwrap();
    assert!(smtp.await.unwrap().contains("SECRET-TOKEN"));
    nats.drain(Duration::from_secs(5)).await.unwrap();
    stack.db.close().await;
}

/// A NATS outage must not stop the process that also serves core's API: the worker waits for the
/// broker and keeps running (kn-dev spec p1/05 C1: no outage loses or stops the platform).
#[sqlx::test(migrations = false)]
async fn broker_outage_does_not_stop_the_worker(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = store::tests::setup(pool, connect).await;
    let server = NatsServer::start();
    let nats = Nats::connect(
        &server.config(),
        "kn-notify-outage-test",
        NatsOptions::default(),
    )
    .unwrap();
    nats.wait_connected(Duration::from_secs(30)).await.unwrap();
    let js = nats.jetstream().clone();
    queue::provision(&js, 1_048_576).await.unwrap();
    let (port, _smtp) = relay_server().await;
    let settings = settings(port).await;
    let worker = Worker::new(
        stack.db.clone(),
        js,
        settings,
        no_core(),
        crate::tls::Roots::webpki(),
        crate::api::tests::test_keys(),
    );
    let stop = CancellationToken::new();
    let token = stop.clone();
    let task = tokio::spawn(async move { worker.run(token).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.stop();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(
        !task.is_finished(),
        "the worker stopped during a broker outage"
    );
    server.start_again();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !task.is_finished(),
        "the worker stopped after the broker returned"
    );
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    stack.db.close().await;
}

/// A stand-in for core's `GET /internal/settings/effective/{tenantId}` (kn-dev spec p9/08 R21):
/// it answers `notify.from.name` at the named node as `name` and `notify.relay.from-address` as
/// `address` (kn-dev spec p9/10 R34), or `503` while `down`, and keeps each read's query.
struct Effective {
    name: std::sync::Mutex<serde_json::Value>,
    address: std::sync::Mutex<serde_json::Value>,
    down: std::sync::atomic::AtomicBool,
    reads: std::sync::Mutex<Vec<String>>,
}
async fn effective(
    axum::extract::State(core): axum::extract::State<Arc<Effective>>,
    axum::extract::Path(tenant): axum::extract::Path<uuid::Uuid>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse as _};
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Bearer internal-test-token")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let query = query.unwrap_or_default();
    core.reads.lock().unwrap().push(query.clone());
    if core.down.load(std::sync::atomic::Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let node = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("orgNode="))
        .unwrap_or_default()
        .to_owned();
    let key = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("key="))
        .unwrap_or_default()
        .to_owned();
    let value = if key == "notify.relay.from-address" {
        core.address.lock().unwrap().clone()
    } else {
        core.name.lock().unwrap().clone()
    };
    axum::Json(json!({
        "tenantId": tenant,
        "orgNodeId": node,
        "settings": {key: {
            "value": value,
            "source": {"scope": "org-node", "scopeId": node}
        }}
    }))
    .into_response()
}
/// Core's stand-in and the client the worker reads it with.
async fn effective_core(name: serde_json::Value) -> (Arc<Effective>, crate::core_client::Client) {
    let core = Arc::new(Effective {
        name: std::sync::Mutex::new(name),
        address: std::sync::Mutex::new(json!(null)),
        down: std::sync::atomic::AtomicBool::new(false),
        reads: std::sync::Mutex::new(Vec::new()),
    });
    let router = axum::Router::new()
        .route(
            "/internal/settings/effective/{tenant}",
            axum::routing::get(effective),
        )
        .with_state(core.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = crate::core_client::Client::new(
        base,
        kn_config::Secret::new("internal-test-token".to_owned()),
    )
    .unwrap();
    (core, client)
}
/// A database, a broker and the outbox relay: each queued message reaches the stream.
struct Bench {
    stack: store::tests::Stack,
    _server: NatsServer,
    nats: Nats,
    js: jetstream::Context,
    relay_stop: CancellationToken,
    relay_task: tokio::task::JoinHandle<Result<(), kn_outbox::OutboxError>>,
}
impl Bench {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let stack = store::tests::setup(pool, connect).await;
        let server = NatsServer::start();
        let nats = Nats::connect(
            &server.config(),
            "kn-notify-node-test",
            NatsOptions::default(),
        )
        .unwrap();
        nats.wait_connected(Duration::from_secs(30)).await.unwrap();
        let js = nats.jetstream().clone();
        queue::provision(&js, 1_048_576).await.unwrap();
        let relay = Relay::new(
            &stack.db,
            stack.outbox.clone(),
            Arc::new(nats.clone()),
            RelaySettings {
                tasks: 1,
                poll: Duration::from_millis(10),
                ..RelaySettings::default()
            },
        );
        let relay_stop = CancellationToken::new();
        let stop = relay_stop.clone();
        let relay_task = tokio::spawn(async move { relay.run(stop).await });
        Self {
            stack,
            _server: server,
            nats,
            js,
            relay_stop,
            relay_task,
        }
    }
    /// Queues one message of tenant a at `org_node` with `headers`, then runs one delivery
    /// attempt of it against a fresh test relay, with `notify.from.name` "Platform sender" in
    /// kn-notify's own view. The relay's task ends with the DATA it received.
    async fn attempt(
        &self,
        core: crate::core_client::Client,
        org_node: Option<uuid::Uuid>,
        headers: Option<&crate::admission::Headers>,
    ) -> (uuid::Uuid, tokio::task::JoinHandle<String>) {
        let (port, smtp) = relay_server().await;
        let settings = settings_with(port, &[("notify.from.name", json!("Platform sender"))]).await;
        let id = self
            .attempt_on(
                core,
                org_node,
                headers,
                settings,
                crate::tls::Roots::webpki(),
            )
            .await;
        (id, smtp)
    }
    /// Queues one message of tenant a at `org_node` with `headers` and runs one delivery attempt
    /// of it with `settings` and `roots`.
    async fn attempt_on(
        &self,
        core: crate::core_client::Client,
        org_node: Option<uuid::Uuid>,
        headers: Option<&crate::admission::Headers>,
        settings: NotifySettings,
        roots: crate::tls::Roots,
    ) -> uuid::Uuid {
        let id = store::tests::add_with(
            &self.stack,
            &self.stack.a,
            "kn-identity",
            None,
            org_node,
            headers,
        )
        .await;
        self.next(core, settings, roots).await;
        id
    }
    /// One delivery attempt of the next queued message.
    async fn next(
        &self,
        core: crate::core_client::Client,
        settings: NotifySettings,
        roots: crate::tls::Roots,
    ) {
        let consumer = queue::consumer(&self.js, settings.platform().lease())
            .await
            .unwrap();
        let mut batch = consumer
            .fetch()
            .max_messages(1)
            .expires(Duration::from_secs(10))
            .messages()
            .await
            .unwrap();
        let message = batch.next().await.unwrap().unwrap();
        let worker = Worker::new(
            self.stack.db.clone(),
            self.js.clone(),
            settings,
            core,
            roots,
            crate::api::tests::test_keys(),
        );
        worker.deliver(message).await.unwrap();
    }
    /// The message's status, attempts and last error.
    async fn row(&self, id: uuid::Uuid) -> (String, i32, Option<String>) {
        let mut admin = self.stack.tdb.admin().await;
        sqlx::query_as("SELECT status,attempts,last_error FROM notify.email_message WHERE id=$1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
    async fn stop(self) {
        self.relay_stop.cancel();
        self.relay_task.await.unwrap().unwrap();
        self.nats.drain(Duration::from_secs(5)).await.unwrap();
        self.stack.db.close().await;
    }
}
/// The `From:` header line of the DATA the relay received.
fn from_line(data: &str) -> String {
    data.lines()
        .find(|line| line.starts_with("From: "))
        .unwrap()
        .to_owned()
}

/// Kn-dev spec p9/08 R20, C12: an attempt of a message at a node reads `notify.from.name` there
/// from core's effective route (that node, that one key) and sends under it, not under the
/// root's name; the From address is unchanged. A `null` there is "as today": the root's name.
#[sqlx::test(migrations = false)]
async fn from_name_at_the_messages_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bench = Bench::new(pool, connect).await;
    let (core, client) = effective_core(json!("North Support")).await;
    let node = uuid::Uuid::now_v7();
    let (id, smtp) = bench.attempt(client.clone(), Some(node), None).await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let from = from_line(&smtp.await.unwrap());
    assert!(
        from.contains("North Support") && from.contains("<sender@example.com>"),
        "{from}"
    );
    assert!(!from.contains("Platform sender"), "{from}");
    let reads = core.reads.lock().unwrap().clone();
    assert_eq!(
        reads,
        [format!("orgNode={node}&key=notify.from.name")],
        "one read per attempt, of the one key at the node"
    );
    *core.name.lock().unwrap() = json!(null);
    let (id, smtp) = bench.attempt(client, Some(node), None).await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let from = from_line(&smtp.await.unwrap());
    assert!(from.contains("Platform sender"), "{from}");
    bench.stop().await;
}

/// Kn-dev spec p9/08 R20: a failed read of the From name at the node fails that attempt as a
/// transient failure, retried like a relay timeout (`QUEUED` with backoff, the parts kept); the
/// relay is never contacted, so the mail never goes out under another node's name.
#[sqlx::test(migrations = false)]
async fn a_failed_read_retries_the_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bench = Bench::new(pool, connect).await;
    let (core, client) = effective_core(json!("North Support")).await;
    core.down.store(true, std::sync::atomic::Ordering::SeqCst);
    let (id, smtp) = bench
        .attempt(client, Some(uuid::Uuid::now_v7()), None)
        .await;
    let (status, attempts, error) = bench.row(id).await;
    assert_eq!((status.as_str(), attempts), ("QUEUED", 1));
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.starts_with("TENANT_UNAVAILABLE: ")),
        "{error:?}"
    );
    let mut admin = bench.stack.tdb.admin().await;
    let (kept, later): (bool, bool) = sqlx::query_as(
        "SELECT body_html IS NOT NULL, next_attempt_at > clock_timestamp() FROM notify.email_message WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(kept && later);
    assert_eq!(core.reads.lock().unwrap().len(), 1);
    assert!(!smtp.is_finished(), "the relay is never contacted");
    smtp.abort();
    bench.stop().await;
}

/// Kn-dev spec p9/08 R20: a root message (no node) reads `notify.from.name` from kn-notify's own
/// settings view, as before: core's effective route is never called.
#[sqlx::test(migrations = false)]
async fn a_root_message_reads_its_own_view(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bench = Bench::new(pool, connect).await;
    let (core, client) = effective_core(json!("North Support")).await;
    let (id, smtp) = bench.attempt(client, None, None).await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let from = from_line(&smtp.await.unwrap());
    assert!(from.contains("Platform sender"), "{from}");
    assert!(core.reads.lock().unwrap().is_empty());
    bench.stop().await;
}

/// Kn-dev spec p9/08 R20: a per-message `fromName` (port v2) still wins at a node; no read of
/// the node's name is made for it.
#[sqlx::test(migrations = false)]
async fn from_name_header_still_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bench = Bench::new(pool, connect).await;
    let (core, client) = effective_core(json!("North Support")).await;
    let headers = crate::admission::Headers {
        from_name: Some("Example Support".to_owned()),
        ..crate::admission::Headers::default()
    };
    let (id, smtp) = bench
        .attempt(client, Some(uuid::Uuid::now_v7()), Some(&headers))
        .await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let from = from_line(&smtp.await.unwrap());
    assert!(from.contains("Example Support"), "{from}");
    assert!(core.reads.lock().unwrap().is_empty());
    bench.stop().await;
}

/// Kn-notify's settings with tenant a's own relay (kn-dev spec p5/12) on `localhost:port`,
/// STARTTLS, no credential, From address `mail@tenant.example`; the platform relay sends from
/// `sender@example.com` (kn-dev spec p9/10 R34).
async fn tenant_relay_settings(tenant: kn_db::TenantId, port: u16) -> NotifySettings {
    use kn_settings::{TenantLayer, TenantValue};
    let mut definitions = crate::settings::definitions();
    definitions.extend(crate::test_smtp::egress_definitions());
    let platform = [
        ("notify.relay.allowed-ports", json!([port])),
        ("notify.smtp.host", json!("localhost")),
        ("notify.smtp.port", json!(9)),
        ("notify.smtp.tls", json!("none")),
        ("notify.from.address", json!("sender@example.com")),
    ];
    let source = Arc::new(StaticLayers::new(Layers {
        definitions,
        values: platform
            .into_iter()
            .map(|(key, value)| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: key.to_owned(),
                value,
            })
            .collect(),
        ..Layers::default()
    }));
    let tenant_values = [
        ("notify.relay.host", json!("localhost")),
        ("notify.relay.port", json!(port)),
        ("notify.relay.tls", json!("starttls")),
        ("notify.relay.from-address", json!("mail@tenant.example")),
    ];
    source.set_tenant(
        tenant,
        TenantLayer {
            tenant_id: tenant.as_uuid(),
            edition: None,
            values: tenant_values
                .into_iter()
                .map(|(key, value)| TenantValue {
                    scope: Scope::Tenant,
                    profile_id: None,
                    org_node_id: None,
                    key: key.to_owned(),
                    value,
                })
                .collect(),
        },
    );
    let settings = NotifySettings::new(Settings::new(source, crate::settings::fallback_registry()));
    settings.settings().load().await.unwrap();
    settings
}

/// Kn-dev spec p9/10 R34, C13: through the tenant's own relay, an attempt of a message at a node
/// reads `notify.relay.from-address` there from core's effective route and sends from it, as the
/// envelope sender and the `From:` header. A `null` there is no address: `RELAY_NOT_CONFIGURED`,
/// as at the root, and the relay is never contacted for it. A failed read retries the attempt.
#[sqlx::test(migrations = false)]
async fn from_address_at_the_messages_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::test_smtp::{Accept, CA, Mode, Relay as TestRelay};
    let bench = Bench::new(pool, connect).await;
    let (core, client) = effective_core(json!(null)).await;
    *core.address.lock().unwrap() = json!("support@north.example");
    let relay = TestRelay::start(Mode::Plain { starttls: true }, "PLAIN", Accept::Any).await;
    let tenant = bench.stack.a.id();
    let roots = || crate::tls::Roots::with_extra_pem(CA).unwrap();
    let node = uuid::Uuid::now_v7();
    let id = bench
        .attempt_on(
            client.clone(),
            Some(node),
            None,
            tenant_relay_settings(tenant, relay.port).await,
            roots(),
        )
        .await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let session = relay.sessions(1).await.remove(0);
    assert!(session.delivered);
    assert!(
        session
            .mail_from
            .as_deref()
            .is_some_and(|from| from.starts_with("<support@north.example>")),
        "{:?}",
        session.mail_from
    );
    assert!(
        session
            .from_header
            .as_deref()
            .is_some_and(|from| from.contains("support@north.example")),
        "{:?}",
        session.from_header
    );
    assert!(
        core.reads
            .lock()
            .unwrap()
            .contains(&format!("orgNode={node}&key=notify.relay.from-address")),
        "one read of the address at the node"
    );
    // A root message sends from the tenant's own address, with no read.
    core.reads.lock().unwrap().clear();
    let id = bench
        .attempt_on(
            client.clone(),
            None,
            None,
            tenant_relay_settings(tenant, relay.port).await,
            roots(),
        )
        .await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let session = relay.sessions(2).await.remove(1);
    assert!(
        session
            .mail_from
            .as_deref()
            .is_some_and(|from| from.starts_with("<mail@tenant.example>")),
        "{:?}",
        session.mail_from
    );
    assert!(core.reads.lock().unwrap().is_empty());
    // A null address at the node: no From address, a permanent RELAY_NOT_CONFIGURED.
    *core.address.lock().unwrap() = json!(null);
    let id = bench
        .attempt_on(
            client.clone(),
            Some(node),
            None,
            tenant_relay_settings(tenant, relay.port).await,
            roots(),
        )
        .await;
    let (status, _, error) = bench.row(id).await;
    assert_eq!(status, "FAILED");
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.starts_with("RELAY_NOT_CONFIGURED")),
        "{error:?}"
    );
    // A failed read retries the attempt and never contacts the relay.
    core.down.store(true, std::sync::atomic::Ordering::SeqCst);
    let id = bench
        .attempt_on(
            client,
            Some(node),
            None,
            tenant_relay_settings(tenant, relay.port).await,
            roots(),
        )
        .await;
    let (status, attempts, error) = bench.row(id).await;
    assert_eq!((status.as_str(), attempts), ("QUEUED", 1));
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.starts_with("TENANT_UNAVAILABLE: ")),
        "{error:?}"
    );
    assert_eq!(
        relay.sessions(2).await.len(),
        2,
        "no session for a failed read"
    );
    bench.stop().await;
}

/// Kn-dev spec p9/10 R34, C13: with the platform relay a message at a node sends from
/// `notify.from.address`: the node's `notify.relay.from-address` is never read.
#[sqlx::test(migrations = false)]
async fn the_platform_relay_keeps_its_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bench = Bench::new(pool, connect).await;
    let (core, client) = effective_core(json!(null)).await;
    *core.address.lock().unwrap() = json!("support@north.example");
    let node = uuid::Uuid::now_v7();
    let (id, smtp) = bench.attempt(client, Some(node), None).await;
    assert_eq!(bench.row(id).await.0, "SENT");
    let from = from_line(&smtp.await.unwrap());
    assert!(from.contains("<sender@example.com>"), "{from}");
    assert!(!from.contains("north.example"), "{from}");
    assert_eq!(
        core.reads.lock().unwrap().clone(),
        [format!("orgNode={node}&key=notify.from.name")],
        "only the name is read at the node"
    );
    bench.stop().await;
}

/// Core's `GET /internal/report-files/{tenantId}/{id}/content`, which answers what it is told to.
struct Files {
    answer: std::sync::Mutex<(u16, &'static str, Vec<u8>)>,
    reads: std::sync::Mutex<Vec<String>>,
}
async fn files_core() -> (Arc<Files>, crate::core_client::Client) {
    use axum::{extract::State, http::StatusCode, response::IntoResponse as _};
    let core = Arc::new(Files {
        answer: std::sync::Mutex::new((503, "", Vec::new())),
        reads: std::sync::Mutex::new(Vec::new()),
    });
    let content = async |State(core): State<Arc<Files>>, request: axum::extract::Request| {
        let token = request.headers().get("authorization");
        assert_eq!(token.unwrap(), "Bearer internal-test-token");
        core.reads.lock().unwrap().push(request.uri().to_string());
        let (status, media_type, bytes) = core.answer.lock().unwrap().clone();
        (
            StatusCode::from_u16(status).unwrap(),
            [("content-type", media_type)],
            bytes,
        )
            .into_response()
    };
    let router = axum::Router::new()
        .route(
            "/internal/report-files/{tenant}/{id}/content",
            axum::routing::get(content),
        )
        .route(
            "/internal/report-deliveries/{tenant}/{id}/files/{part}",
            axum::routing::get(content),
        )
        .route(
            "/internal/tenants/{id}",
            axum::routing::get(async |axum::extract::Path(id): axum::extract::Path<uuid::Uuid>| {
                axum::Json(json!({"id": id, "slug": "alpha", "name": "Example Company", "status": "ACTIVE"}))
            }),
        )
        .with_state(core.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let token = kn_config::Secret::new("internal-test-token".to_owned());
    let client = crate::core_client::Client::new(base, token).unwrap();
    (core, client)
}

/// Kn-dev spec p11/05 R21 to R24: a file is read for its mail's own person right before an attempt.
/// While core does not answer, the mail waits; once it says there is no such file, or what came is
/// too large or not what it says, the mail fails and nothing was sent. No byte of it is kept.
#[sqlx::test(migrations = false)]
async fn files_are_read_for_each_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
    const PDF: &str = "application/pdf";
    let bench = Bench::new(pool, connect).await;
    let (core, client) = files_core().await;
    let (file, person) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let tenant = bench.stack.a.id().as_uuid();
    // No relay listens where nothing may be sent.
    let run = async |port: u16| {
        let id = store::tests::add(&bench.stack, &bench.stack.a, "kn-core", None).await;
        let mut admin = bench.stack.tdb.admin().await;
        sqlx::query("UPDATE notify.email_message SET user_id=$2, attachments=$3 WHERE id=$1")
            .bind(id)
            .bind(person)
            .bind(json!([{"kind": "report-file", "id": file, "name": "Won deals.pdf"}]))
            .execute(&mut admin)
            .await
            .unwrap();
        let limit = [("notify.email.max-attachment-bytes", json!(64))];
        let settings = settings_with(port, &limit).await;
        bench
            .next(client.clone(), settings, crate::tls::Roots::webpki())
            .await;
        let kept: bool = sqlx::query_scalar(
            "SELECT attachments IS NOT NULL FROM notify.email_message WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        let (status, _, error) = bench.row(id).await;
        (status, error.unwrap_or_default(), kept)
    };
    let answers = |status: u16, media_type: &'static str, bytes: &[u8]| {
        *core.answer.lock().unwrap() = (status, media_type, bytes.to_vec());
    };
    for (status, media_type, bytes, left, code) in [
        (404, "", &b""[..], "FAILED", "ATTACHMENT_UNAVAILABLE"),
        (409, "", b"", "FAILED", "ATTACHMENT_UNAVAILABLE"),
        (200, PDF, b"<html>", "FAILED", "ATTACHMENT_UNAVAILABLE"),
        (
            200,
            "text/html",
            b"<html>",
            "FAILED",
            "ATTACHMENT_UNAVAILABLE",
        ),
        (200, PDF, &[b'%'; 65], "FAILED", "TOO_LARGE"),
    ] {
        answers(status, media_type, bytes);
        let (found, error, kept) = run(9).await;
        assert_eq!(
            (found.as_str(), kept),
            (left, false),
            "{status} {media_type}"
        );
        assert!(error.starts_with(code), "{status}: {error}");
        assert!(!error.contains("Won deals"), "{error}");
    }
    let (port, smtp) = relay_server().await;
    answers(200, PDF, b"%PDF-1.7 SECRET FIGURES");
    let (found, error, kept) = run(port).await;
    assert_eq!((found.as_str(), error.as_str(), kept), ("SENT", "", false));
    let data = smtp.await.unwrap();
    assert!(data.contains("JVBERi0xLjcgU0VDUkVUIEZJR1VSRVM="), "{data}");
    assert!(data.contains("Won deals.pdf"), "{data}");
    for refused in [503, 401] {
        answers(refused, "", b"");
        let (found, error, kept) = run(9).await;
        assert_eq!((found.as_str(), kept), ("QUEUED", true), "{refused}");
        assert!(error.starts_with("ATTACHMENT_UNAVAILABLE"), "{error}");
    }
    let reads = core.reads.lock().unwrap().clone();
    assert_eq!(reads.len(), 8);
    let path = format!("/internal/report-files/{tenant}/{file}/content?recipient={person}");
    assert!(reads.iter().all(|read| *read == path), "{reads:?}");
    bench.stop().await;
}

/// Kn-dev spec p11/06 R17, R19, R20: a delivery's mail shows its chart in the text, and its link, in
/// the header and where the template put it, is minted for the attempt and stops one schedule.
/// A file for an address is asked for without a recipient.
#[sqlx::test(migrations = false)]
async fn a_delivery_shows_its_chart_and_its_stop(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bench = Bench::new(pool, connect).await;
    let (core, client) = files_core().await;
    let (delivery, schedule) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let tenant = bench.stack.a.id().as_uuid();
    for person in [Some(uuid::Uuid::now_v7()), None] {
        *core.answer.lock().unwrap() = (200, "image/png", b"\x89PNG\r\n\x1a\nCHART".to_vec());
        core.reads.lock().unwrap().clear();
        let id = store::tests::add(&bench.stack, &bench.stack.a, "kn-core", None).await;
        let marker = stop_marker(schedule);
        let mut admin = bench.stack.tdb.admin().await;
        sqlx::query("UPDATE notify.email_message SET user_id=$2, attachments=$3, stop_schedule_id=$4, bulk=$5, body_html=$6, body_text=$7 WHERE id=$1")
            .bind(id)
            .bind(person)
            .bind(json!([{"kind": "report-delivery", "id": delivery, "part": "chart", "name": "Chart"}]))
            .bind(schedule)
            .bind(person.is_none())
            .bind(format!("<img src=\"cid:chart\"><a href=\"{marker}\">Stop</a>").into_bytes())
            .bind(format!("Stop: {marker}").into_bytes())
            .execute(&mut admin)
            .await
            .unwrap();
        let (port, smtp) = relay_server().await;
        let base = [("platform.public-base-url", json!("https://kn.test/"))];
        let settings = settings_with(port, &base).await;
        bench
            .next(client.clone(), settings, crate::tls::Roots::webpki())
            .await;
        let (status, _, error) = bench.row(id).await;
        assert_eq!((status.as_str(), error), ("SENT", None));
        let recipient = person.map_or(String::new(), |id| format!("?recipient={id}"));
        let read =
            format!("/internal/report-deliveries/{tenant}/{delivery}/files/chart{recipient}");
        assert_eq!(*core.reads.lock().unwrap(), [read]);

        let data = smtp.await.unwrap();
        assert!(data.contains("multipart/related"), "{data}");
        assert!(data.contains("Content-ID: <chart>"), "{data}");
        assert!(
            data.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"),
            "{data}"
        );
        let words = data
            .replace("=\r\n", "")
            .replace("=\n", "")
            .replace("=3D", "=");
        assert!(!words.contains(&marker), "{words}");
        let before = "https://kn.test/alpha/notify/unsubscribe?t=";
        let tokens: Vec<&str> = words
            .split(before)
            .skip(1)
            .map(|rest| {
                let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
                &rest[..end.unwrap_or(rest.len())]
            })
            .collect();
        assert!(tokens.len() >= 2, "{words}");
        let Some(token::Opened::Stop(stop)) =
            token::open(&crate::api::tests::test_keys(), tokens[1])
        else {
            panic!("not a stop: {tokens:?}");
        };
        assert_eq!(
            (stop.tenant, stop.schedule, stop.user),
            (tenant, schedule, person)
        );
    }
    bench.stop().await;
}
