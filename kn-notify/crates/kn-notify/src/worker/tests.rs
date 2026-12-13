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
    let layers = Layers {
        definitions: crate::settings::definitions(),
        values: [
            ("notify.smtp.host", json!("127.0.0.1")),
            ("notify.smtp.port", json!(port)),
            ("notify.smtp.tls", json!("none")),
            ("notify.from.address", json!("sender@example.com")),
        ]
        .into_iter()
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
