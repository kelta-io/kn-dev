//! Real child-process internal Notify delivery to an SMTP protocol sink, not Mailpit.
//! Milestone platform acceptance independently requires actual Mailpit delivery.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]
mod common;

use common::{Client, Serve, database_url, free_port, migrate, status, wait_for};
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;

struct SmtpSink {
    port: u16,
    messages: Arc<AtomicUsize>,
    body: tokio::sync::oneshot::Receiver<String>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for SmtpSink {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl SmtpSink {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let messages = Arc::new(AtomicUsize::new(0));
        let counted = messages.clone();
        let (sender, body) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut sender = Some(sender);
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let (read, mut write) = socket.into_split();
                let mut read = BufReader::new(read);
                write.write_all(b"220 localhost integration SMTP\r\n").await.unwrap();
                let mut data = false;
                let mut body = String::new();
                loop {
                    let mut line = String::new();
                    if read.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    if data {
                        if line == ".\r\n" {
                            counted.fetch_add(1, Ordering::SeqCst);
                            write.write_all(b"250 Accepted\r\n").await.unwrap();
                            if let Some(sender) = sender.take() {
                                let _ = sender.send(body.clone());
                            }
                            data = false;
                            body.clear();
                        } else {
                            body.push_str(&line);
                        }
                        continue;
                    }
                    let upper = line.to_ascii_uppercase();
                    let reply: &[u8] = if upper.starts_with("EHLO ") {
                        b"250-localhost\r\n250 8BITMIME\r\n"
                    } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                        b"250 OK\r\n"
                    } else if upper == "DATA\r\n" {
                        data = true;
                        b"354 End with dot\r\n"
                    } else if upper == "QUIT\r\n" {
                        write.write_all(b"221 Bye\r\n").await.unwrap();
                        break;
                    } else {
                        panic!("unexpected SMTP command");
                    };
                    write.write_all(reply).await.unwrap();
                }
            }
        });
        Self {
            port,
            messages,
            body,
            task,
        }
    }
}

async fn metadata_ready(http: &reqwest::Client, base: &str, access: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let response = http
            .get(format!("{base}/api/me"))
            .bearer_auth(access)
            .send()
            .await
            .unwrap();
        if response.status() == 200 {
            return;
        }
        assert_eq!(
            response.status(),
            503,
            "metadata admission must distinguish unavailability from denial"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "metadata admission did not recover"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
async fn create_metadata(http: &reqwest::Client, base: &str, access: &str, path: &str, body: Value) -> Value {
    metadata_ready(http, base, access).await;
    let response = http
        .post(format!("{base}{path}"))
        .bearer_auth(access)
        .header("accept", "application/vnd.api+json")
        .header("content-type", "application/vnd.api+json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, 201, "{body}");
    serde_json::from_str(&body).unwrap()
}

#[sqlx::test(migrations = false)]
async fn notify_send_reaches_smtp_sink_through_the_loopback_listener(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let mut sink = SmtpSink::start().await;
    let mut serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    // Preserve the normal first-login contract: no retry or readiness barrier hides a denial.
    let me = client.get_as(&access, &format!("/{}/api/me", common::SLUG)).await;
    assert_eq!(
        me.status,
        200,
        "{}; audit: {:?}",
        me.body,
        serve.authorization_diagnostics()
    );
    let principal: Value = serde_json::from_str(&me.body).unwrap();
    let tenant = principal["data"]["relationships"]["tenant"]["data"]["id"]
        .as_str()
        .unwrap();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let base = format!("{}/{}", common::origin(port), common::SLUG);
    for (key, value) in [
        ("notify.smtp.host", json!("127.0.0.1")),
        ("notify.smtp.port", json!(sink.port)),
        ("notify.smtp.tls", json!("none")),
        ("notify.from.address", json!("sender@example.com")),
    ] {
        create_metadata(
            &http,
            &base,
            &access,
            "/api/admin/setting-values",
            json!({"data":{"type":"setting-values","attributes":{"scope":"platform","key":key,"value":value}}}),
        )
        .await;
    }
    create_metadata(&http, &base, &access, "/api/message-templates", json!({"data":{"type":"message-templates","attributes":{
        "key":"integration.loopback","locale":"en","name":"Loopback integration","subject":"Loopback SMTP integration",
        "html":"<p>Loopback body</p>","text":"Loopback text","variables":{"type":"object","properties":{}}
    }}})).await;
    // A fresh production startup loads the accepted settings; no fake settings source or SQL writes.
    serve.stop();
    let mut serve = Serve::start(&url, &nats, port, "info");
    wait_for("Notify startup", Duration::from_secs(90), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    let address = |lines: &[String]| {
        lines.iter().find_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            value
                .get("fields")
                .unwrap_or(&value)
                .get("loopback_address")?
                .as_str()
                .map(str::to_owned)
        })
    };
    serve.wait_for_log("bound loopback address", Duration::from_secs(10), |lines| {
        address(lines).is_some()
    });
    let loopback = address(&serve.seen).unwrap();
    assert!(loopback.starts_with("127.0.0.1:"), "internal listener is loopback only");
    let endpoint = format!("http://{loopback}/internal/notify/send");
    let wrong = http
        .post(&endpoint)
        .bearer_auth("wrong")
        .body("not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
    assert!(wrong.text().await.unwrap().is_empty(), "token check precedes parsing");
    assert_eq!(
        http.post(format!("{}/internal/notify/send", common::origin(port)))
            .body("not-json")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let payload = json!({"tenantId":tenant,"source":"kn-identity","idempotencyKey":"integration-loopback-once",
        "to":"recipient@example.com","templateKey":"integration.loopback","variables":{}});
    let accepted = http
        .post(&endpoint)
        .bearer_auth(common::INTERNAL_TOKEN)
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 201);
    let accepted: Value = serde_json::from_str(&accepted.text().await.unwrap()).unwrap();
    assert_eq!(accepted["replayed"], false);
    let id = accepted["id"].as_str().unwrap();
    let body = tokio::time::timeout(Duration::from_secs(30), &mut sink.body)
        .await
        .unwrap()
        .unwrap();
    for part in [
        "Loopback SMTP integration",
        "Loopback body",
        "Loopback text",
        "recipient@example.com",
    ] {
        assert!(body.contains(part), "missing rendered MIME part {part}");
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let response = client
            .get_as(&access, &format!("/{}/api/notify/email-messages/{id}", common::SLUG))
            .await;
        assert_eq!(response.status, 200, "{}", response.body);
        let log: Value = serde_json::from_str(&response.body).unwrap();
        if log["data"]["attributes"]["status"] == "SENT" {
            break;
        }
        assert_ne!(log["data"]["attributes"]["status"], "FAILED", "{log}");
        assert!(
            tokio::time::Instant::now() < deadline,
            "message did not finish delivery"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let replay = http
        .post(&endpoint)
        .bearer_auth(common::INTERNAL_TOKEN)
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 200);
    let replay: Value = serde_json::from_str(&replay.text().await.unwrap()).unwrap();
    assert_eq!(replay["id"], accepted["id"]);
    assert_eq!(replay["replayed"], true);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message WHERE tenant_id=$1::uuid AND source='kn-identity' AND idempotency_key='integration-loopback-once'")
        .bind(uuid::Uuid::parse_str(tenant).unwrap()).fetch_one(&mut tdb.admin().await).await.unwrap();
    assert_eq!(count, 1, "replay keeps one production acceptance row");
    let (attempts, cleared): (i32, bool) = sqlx::query_as("SELECT attempts, status='SENT' AND body_html IS NULL AND body_text IS NULL FROM notify.email_message WHERE id=$1")
        .bind(uuid::Uuid::parse_str(id).unwrap()).fetch_one(&mut tdb.admin().await).await.unwrap();
    assert_eq!(
        attempts, 1,
        "the successful SMTP fixture required one production worker claim"
    );
    assert!(cleared, "successful terminal delivery clears the stored MIME parts");
    assert_eq!(
        sink.messages.load(Ordering::SeqCst),
        1,
        "the successful delivery fixture reached the actual SMTP sink once"
    );
    serve.stop();
}
