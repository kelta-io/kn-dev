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

/// Serves `listener` with `serve` on a thread and runtime of its own: a test blocks its runtime
/// while it waits for `kn serve` to stop, and kn-notify may be mid-delivery to this server then (an
/// identity notice, spec p4/07 C25), so a server on the test's runtime would stall that shutdown.
fn on_own_thread<F, Fut>(listener: std::net::TcpListener, serve: F) -> std::thread::JoinHandle<()>
where
    F: FnOnce(TcpListener) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()>,
{
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move { serve(TcpListener::from_std(listener).unwrap()).await });
    })
}

/// An SMTP sink: each connection on its own task, each accepted message kept. kn-identity's own
/// notices reach it too (spec p4/07 C25), so a case reads the message that carries its subject.
struct SmtpSink {
    port: u16,
    messages: Arc<AtomicUsize>,
    connections: Arc<AtomicUsize>,
    progress: Arc<AtomicUsize>,
    bodies: Arc<std::sync::Mutex<Vec<String>>>,
    task: std::thread::JoinHandle<()>,
}
impl SmtpSink {
    async fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let messages = Arc::new(AtomicUsize::new(0));
        let connections = Arc::new(AtomicUsize::new(0));
        let progress = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (counted, connected, progressed, kept) =
            (messages.clone(), connections.clone(), progress.clone(), bodies.clone());
        let task = on_own_thread(listener, move |listener| async move {
            let mut sessions = tokio::task::JoinSet::new();
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                connected.fetch_add(1, Ordering::SeqCst);
                let (counted, progressed, kept) = (counted.clone(), progressed.clone(), kept.clone());
                sessions.spawn(async move {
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
                                kept.lock().unwrap().push(std::mem::take(&mut body));
                                write.write_all(b"250 Accepted\r\n").await.unwrap();
                                data = false;
                            } else {
                                body.push_str(&line);
                            }
                            continue;
                        }
                        let upper = line.to_ascii_uppercase();
                        let reply: &[u8] = if upper.starts_with("EHLO ") {
                            progressed.fetch_or(1, Ordering::SeqCst);
                            b"250-localhost\r\n250 8BITMIME\r\n"
                        } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                            progressed.fetch_or(2, Ordering::SeqCst);
                            b"250 OK\r\n"
                        } else if upper == "DATA\r\n" {
                            progressed.fetch_or(4, Ordering::SeqCst);
                            data = true;
                            b"354 End with dot\r\n"
                        } else if upper == "RSET\r\n" || upper == "NOOP\r\n" {
                            b"250 OK\r\n"
                        } else if upper == "QUIT\r\n" {
                            write.write_all(b"221 Bye\r\n").await.unwrap();
                            break;
                        } else {
                            panic!("unexpected SMTP command");
                        };
                        write.write_all(reply).await.unwrap();
                    }
                });
            }
        });
        Self {
            port,
            messages,
            connections,
            progress,
            bodies,
            task,
        }
    }

    /// The accepted messages that contain `part`.
    fn messages_with(&self, part: &str) -> Vec<String> {
        let bodies = self.bodies.lock().unwrap();
        bodies.iter().filter(|body| body.contains(part)).cloned().collect()
    }

    /// The first accepted message that contains `part`, within `timeout`.
    async fn body_with(&self, part: &str, timeout: Duration) -> Option<String> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(body) = self.messages_with(part).into_iter().next() {
                return Some(body);
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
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

/// The body of one `kn-notify.send` port call through core's broker (spec p4/07 C9, Annex C).
fn send_call(template: &str, key: &str) -> String {
    send_call_with(template, key, json!({}))
}

/// [`send_call`] with the template's `variables`.
fn send_call_with(template: &str, key: &str, variables: Value) -> String {
    json!({"port":"kn-notify.send","op":"send","idempotencyKey":key,"timeoutMs":5000,
        "input":{"to":"recipient@example.com","templateKey":template,"variables":variables}})
    .to_string()
}

/// The tenant theme's light logo, an image origin that allows it, and its primary color (spec
/// p5/02 C17).
const BRAND_ORIGIN: &str = "https://cdn.example.com";
const BRAND_LOGO: &str = "https://cdn.example.com/brand-logo.svg";
const BRAND_PRIMARY: &str = "#1a4d8f";

/// A theme's complete token map with `primary` (every contrast pair passes, spec p2/23), as the
/// acceptance suites' `LIGHT`.
fn theme_tokens(primary: &str) -> Value {
    json!({"bg":"#ffffff","surface":"#ffffff","muted":"#f1f1f1","accent":"#ececec","fg":"#111111",
        "muted-fg":"#444444","border":"#777777","input-border":"#777777","primary":primary,
        "primary-hover":"#163f75","primary-fg":"#ffffff","danger":"#a11212","danger-fg":"#ffffff",
        "success":"#1b6e2c","warning":"#7a4b00","ring":primary})
}

/// A quoted-printable MIME body as text: soft line breaks joined and `=3D` decoded, so a URL
/// split over lines reads whole, and the template's escaped `/` (`&#x2f;`) read as a mail client
/// reads the attribute.
fn unfolded(mail: &str) -> String {
    mail.replace("=\r\n", "").replace("=3D", "=").replace("&#x2f;", "/")
}

/// A `Kn-System-Call` from kn-identity for `tenant` over `body`, signed with the stack's identity
/// key (`JWK_SET`), as kn-identity's delivery client signs one (spec p4/07 C9).
fn system_call(port: u16, tenant: &str, body: &str) -> String {
    let keys = kn_identity::keys::SigningKeys::from_jwk_set(&kn_identity::keys::testing::jwk_set()).unwrap();
    let key = kn_jose::system_call::SystemCallKey::from_pkcs1_der(keys.private_der(), keys.kid()).unwrap();
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    kn_jose::system_call::sign(
        &key,
        &common::issuer_base(port),
        "kn-identity",
        tenant,
        body.as_bytes(),
        now,
    )
    .unwrap()
}

/// Core's `POST /internal/port-calls` on the loopback listener, with the internal token and
/// `assertion` as the `Kn-System-Call`.
async fn port_call(http: &reqwest::Client, loopback: &str, assertion: Option<&str>, body: &str) -> (u16, String) {
    let mut request = http
        .post(format!("http://{loopback}/internal/port-calls"))
        .bearer_auth(common::INTERNAL_TOKEN)
        .header("content-type", "application/json");
    if let Some(assertion) = assertion {
        request = request.header(kn_jose::system_call::HEADER, assertion);
    }
    let response = request.body(body.to_owned()).send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.text().await.unwrap())
}

/// The loopback listener's address from `kn serve`'s log line.
fn loopback_address(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let value: Value = serde_json::from_str(line).ok()?;
        value
            .get("fields")
            .unwrap_or(&value)
            .get("loopback_address")?
            .as_str()
            .map(str::to_owned)
    })
}

/// Spec p4/07 C9, C24, C25: kn-identity's mail goes through core's port broker to kn-notify's
/// native port `kn-notify.send`, all on the loopback listener. The claim's password-changed
/// notice is kn-identity's own send; a system call signed with identity's key, as kn-identity's
/// delivery client signs one, reaches the SMTP sink once, and a repeated idempotency key answers
/// the first message. The route needs the internal token and a fresh signed call; the edge never
/// forwards it.
#[sqlx::test(migrations = false)]
async fn identity_mail_goes_through_core_to_notify(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let sink = SmtpSink::start().await;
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
        // The module issuer (spec p4/02 C8): blank, core signs no native call (spec p4/07 C15).
        ("platform.public-base-url", json!(common::origin(port))),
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
    // Spec p5/02 C17: the tenant's active theme, its logo on an allowed image origin.
    create_metadata(
        &http,
        &base,
        &access,
        "/api/admin/setting-values",
        json!({"data":{"type":"setting-values","attributes":{"scope":"platform","key":"edge.image-origins","value":[BRAND_ORIGIN]}}}),
    )
    .await;
    create_metadata(
        &http,
        &base,
        &access,
        "/api/ui-themes",
        json!({"data":{"type":"ui-themes","attributes":{
            "name":"brand","displayName":"Brand","defaultMode":"light","logo":{"light":BRAND_LOGO},
            "tokens":{"light":theme_tokens(BRAND_PRIMARY),"dark":theme_tokens(BRAND_PRIMARY)}
        }}}),
    )
    .await;
    create_metadata(
        &http,
        &base,
        &access,
        "/api/admin/setting-values",
        json!({"data":{"type":"setting-values","attributes":{"scope":"tenant","key":"ui.theme.active","value":"brand"}}}),
    )
    .await;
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
    serve.wait_for_log("bound loopback address", Duration::from_secs(10), |lines| {
        loopback_address(lines).is_some()
    });
    let loopback = loopback_address(&serve.seen).unwrap();
    assert!(loopback.starts_with("127.0.0.1:"), "internal listener is loopback only");

    // kn-identity's own mail: the claim's password-changed notice, sent through the broker.
    let tenant_id = uuid::Uuid::parse_str(tenant).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM notify.email_message WHERE tenant_id=$1 AND source='kn-identity' \
             AND template_key='user.password_changed'",
        )
        .bind(tenant_id)
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();
        if count == 1 {
            break;
        }
        assert_eq!(count, 0, "one notice per password change");
        assert!(
            tokio::time::Instant::now() < deadline,
            "kn-identity's password-changed notice never reached kn-notify"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // The route: the token opens it, a signed system call names the caller; nothing else does.
    let body = send_call("integration.loopback", "integration-loopback-once");
    let wrong = http
        .post(format!("http://{loopback}/internal/port-calls"))
        .bearer_auth("wrong")
        .body("not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
    assert!(wrong.text().await.unwrap().is_empty(), "token check precedes parsing");
    let (unsigned, answer) = port_call(&http, &loopback, None, &body).await;
    assert_eq!(unsigned, 401, "the token alone names no caller");
    assert!(answer.is_empty(), "{answer}");
    let other = system_call(port, tenant, &send_call("integration.loopback", "another-key"));
    let (digest, _) = port_call(&http, &loopback, Some(&other), &body).await;
    assert_eq!(digest, 401, "the call is bound to its body");
    assert_eq!(
        http.post(format!("{}/internal/port-calls", common::origin(port)))
            .bearer_auth(common::INTERNAL_TOKEN)
            .body(body.clone())
            .send()
            .await
            .unwrap()
            .status(),
        404,
        "the edge never forwards /internal/**"
    );
    assert_eq!(
        http.post(format!(
            "{}/modules/kn-notify/ports/kn-notify.send/send",
            common::origin(port)
        ))
        .body("{}")
        .send()
        .await
        .unwrap()
        .status(),
        404,
        "kn-notify's module routes are core's native address, never the edge's"
    );
    let assertion = system_call(port, tenant, &body);
    let (status_code, answer) = port_call(&http, &loopback, Some(&assertion), &body).await;
    assert_eq!(status_code, 200, "{answer}");
    let accepted: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(accepted["port"], "kn-notify.send", "{accepted}");
    assert_eq!(accepted["op"], "send", "{accepted}");
    assert_eq!(accepted["provider"], "kn-notify", "{accepted}");
    assert_eq!(accepted["outcome"], "output", "{accepted}");
    assert_eq!(accepted["output"]["replayed"], false, "{accepted}");
    let (replayed_jti, _) = port_call(&http, &loopback, Some(&assertion), &body).await;
    assert_eq!(replayed_jti, 401, "a system call is single use");
    let id = accepted["output"]["id"].as_str().unwrap();
    let delivered = sink
        .body_with("Loopback SMTP integration", Duration::from_secs(30))
        .await;
    if delivered.is_none() {
        // Read-only bounded diagnostics: never print addresses, content, headers, IDs,
        // relay replies or a database error. Preserve the original delivery deadline.
        let state: Option<(String, i32, String, bool, bool, i64, i64)> = tokio::time::timeout(Duration::from_secs(3), async {
            sqlx::query_as(
            "SELECT status,attempts,COALESCE(split_part(last_error,':',1),'NONE'),next_attempt_at<=clock_timestamp(),COALESCE(lease_until>clock_timestamp(),false),(SELECT count(*) FROM notify.outbox WHERE tenant_id=$2),(SELECT count(*) FROM notify.outbox_dead WHERE tenant_id=$2) FROM notify.email_message WHERE id=$1"
        ).bind(uuid::Uuid::parse_str(id).unwrap()).bind(uuid::Uuid::parse_str(tenant).unwrap())
                .fetch_optional(&mut tdb.admin().await).await
        }).await.ok().and_then(Result::ok).flatten();
        let bounded = state.map(|(status, attempts, error, due, leased, outbox, dead)| {
            let error = match error.as_str() {
                "NONE" | "RESERVED_RECIPIENT" | "RELAY_NOT_CONFIGURED" | "CREDENTIAL_UNAVAILABLE" |
                "RELAY_REJECTED" | "RELAY_TEMPORARY" | "CONNECTION_FAILED" | "TIMEOUT" |
                "TLS_FAILED" | "RELAY_PROTOCOL" | "TOO_LARGE" | "ATTEMPTS_EXHAUSTED" => error.as_str(),
                _ => "UNKNOWN",
            };
            json!({"status":status,"attempts":attempts,"error":error,"due":due,"leased":leased,"outbox":outbox,"dead":dead})
        });
        let stored: Option<(bool, bool, bool, bool)> = tokio::time::timeout(Duration::from_secs(3), async {
            sqlx::query_as("SELECT COALESCE(bool_or(key='notify.smtp.host' AND value='\"127.0.0.1\"'::jsonb),false),COALESCE(bool_or(key='notify.smtp.port' AND value=to_jsonb($1::int)),false),COALESCE(bool_or(key='notify.smtp.tls' AND value='\"none\"'::jsonb),false),COALESCE(bool_or(key='notify.from.address' AND value='\"sender@example.com\"'::jsonb),false) FROM setting_platform_value WHERE scope='platform'")
                .bind(i32::from(sink.port)).fetch_one(&mut tdb.admin().await).await
        }).await.ok().and_then(Result::ok);
        let layers = tokio::time::timeout(Duration::from_secs(3), async {
            http.get(format!("http://{loopback}/internal/settings/layers?prefix=notify."))
                .bearer_auth(common::INTERNAL_TOKEN)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await
        })
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let effective = layers.as_ref().map(|layers| {
            let value = |key: &str| {
                layers["values"].as_array().and_then(|values| values.iter().find(|v| v["scope"] == "platform" && v["key"] == key)).and_then(|v| v.get("value")).cloned()
                    .or_else(|| layers["definitions"].as_array().and_then(|definitions| definitions.iter().find(|v| v["key"] == key)).and_then(|v| v.get("default")).cloned())
            };
            json!({
                "host_expected":value("notify.smtp.host").is_some_and(|v|v==json!("127.0.0.1")),
                "port_expected":value("notify.smtp.port").is_some_and(|v|v.as_u64()==Some(u64::from(sink.port))),
                "tls_none":value("notify.smtp.tls").is_some_and(|v|v==json!("none")),
                "sender_expected":value("notify.from.address").is_some_and(|v|v==json!("sender@example.com")),
                "timeout_positive":value("notify.smtp.timeout-ms").is_some_and(|v|v.as_u64().is_some_and(|n|n>0)),
                "message_limit_positive":value("notify.message.max-bytes").is_some_and(|v|v.as_u64().is_some_and(|n|n>0))
            })
        });
        panic!(
            "SMTP delivery deadline/receiver failed; state={bounded:?}; stored_expected={stored:?}; effective_flags={effective:?}; connections={}; progress_bits={}; messages={}; sink_finished={}",
            sink.connections.load(Ordering::SeqCst),
            sink.progress.load(Ordering::SeqCst),
            sink.messages.load(Ordering::SeqCst),
            sink.task.is_finished()
        );
    }
    let mail = delivered.unwrap();
    for part in [
        "Loopback SMTP integration",
        "Loopback body",
        "Loopback text",
        "recipient@example.com",
    ] {
        assert!(mail.contains(part), "missing rendered MIME part {part}");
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
    let (replay, answer) = port_call(&http, &loopback, Some(&system_call(port, tenant, &body)), &body).await;
    assert_eq!(replay, 200, "{answer}");
    let replay: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(replay["output"]["id"], accepted["output"]["id"], "{replay}");
    assert_eq!(replay["output"]["replayed"], true, "{replay}");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message WHERE tenant_id=$1::uuid AND source='kn-identity' AND template_key='integration.loopback'")
        .bind(tenant_id).fetch_one(&mut tdb.admin().await).await.unwrap();
    assert_eq!(count, 1, "replay keeps one production acceptance row");
    let (attempts, cleared): (i32, bool) = sqlx::query_as("SELECT attempts, status='SENT' AND body_html IS NULL AND body_text IS NULL FROM notify.email_message WHERE id=$1")
        .bind(uuid::Uuid::parse_str(id).unwrap()).fetch_one(&mut tdb.admin().await).await.unwrap();
    assert_eq!(
        attempts, 1,
        "the successful SMTP fixture required one production worker claim"
    );
    assert!(cleared, "successful terminal delivery clears the stored MIME parts");
    assert_eq!(
        sink.messages_with("Loopback SMTP integration").len(),
        1,
        "the successful delivery fixture reached the actual SMTP sink once"
    );

    // Spec p5/02 C17: identity mail carries the tenant's brand. The packaged invite, sent as
    // kn-identity's delivery client sends it, shows the active theme's logo and colors its button.
    let invite = send_call_with(
        "user.invite",
        "integration-branded-invite",
        json!({"firstName":"Ada","actionUrl":"https://example.com/claim","expiresAt":"2030-01-01T00:00:00Z"}),
    );
    let (sent, answer) = port_call(&http, &loopback, Some(&system_call(port, tenant, &invite)), &invite).await;
    assert_eq!(sent, 200, "{answer}");
    let mail = sink
        .body_with("You are invited to", Duration::from_secs(30))
        .await
        .map(|mail| unfolded(&mail))
        .expect("the invite reached the SMTP sink");
    assert!(
        mail.contains(&format!("<img src=\"{BRAND_LOGO}\"")),
        "the invite shows the theme's logo"
    );
    assert!(
        mail.contains(&format!("background-color:{BRAND_PRIMARY}")),
        "the invite's button has the theme's primary color"
    );
    serve.stop();
}

/// What one session of [`TlsRelay`] saw.
#[derive(Clone, Debug, Default)]
struct RelaySession {
    /// STARTTLS had completed when AUTH arrived.
    encrypted_at_auth: bool,
    /// The decoded AUTH username and password.
    login: Option<(String, String)>,
    /// A message was accepted.
    delivered: bool,
}

/// A relay that requires STARTTLS before AUTH (the test-only `localhost` certificate) and
/// accepts one password: spec p3/05 C14's relay on a test stack.
struct TlsRelay {
    port: u16,
    sessions: Arc<std::sync::Mutex<Vec<RelaySession>>>,
    _serving: std::thread::JoinHandle<()>,
}
impl TlsRelay {
    async fn start(password: &'static str) -> Self {
        use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _};
        let certs = CertificateDer::pem_slice_iter(include_bytes!("fixtures/localhost.test-only.pem"))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let key = PrivateKeyDer::from_pem_slice(include_bytes!("fixtures/localhost-key.test-only.pem")).unwrap();
        let config = tokio_rustls::rustls::ServerConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let sessions = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = sessions.clone();
        let task = on_own_thread(listener, move |listener| async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let (acceptor, recorded) = (acceptor.clone(), recorded.clone());
                tokio::spawn(async move {
                    let mut session = RelaySession::default();
                    let mut plain = BufReader::new(socket);
                    if relay_reply(&mut plain, "220 localhost vault relay").await
                        && relay_talk(&mut plain, false, password, &mut session).await
                        && let Ok(tls) = acceptor.accept(plain.into_inner()).await
                    {
                        relay_talk(&mut BufReader::new(tls), true, password, &mut session).await;
                    }
                    recorded.lock().unwrap().push(session);
                });
            }
        });
        Self {
            port,
            sessions,
            _serving: task,
        }
    }

    fn sessions(&self) -> Vec<RelaySession> {
        self.sessions.lock().unwrap().clone()
    }
}

async fn relay_reply<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    line: &str,
) -> bool {
    stream
        .get_mut()
        .write_all(format!("{line}\r\n").as_bytes())
        .await
        .is_ok()
}

async fn relay_line<S: tokio::io::AsyncRead + Unpin>(stream: &mut BufReader<S>) -> Option<String> {
    let mut line = String::new();
    match stream.read_line(&mut line).await {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
    }
}

fn relay_decode(value: &str) -> String {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .unwrap_or_default();
    String::from_utf8(bytes).unwrap_or_default()
}

/// One SMTP conversation. Before STARTTLS it offers STARTTLS and refuses AUTH, so a client that
/// would authenticate over plaintext is caught. `true` when the client asked for STARTTLS.
async fn relay_talk<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    encrypted: bool,
    password: &str,
    session: &mut RelaySession,
) -> bool {
    while let Some(command) = relay_line(stream).await {
        let upper = command.to_ascii_uppercase();
        let ok = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            let offer = if encrypted {
                "250-AUTH PLAIN LOGIN"
            } else {
                "250-STARTTLS"
            };
            relay_reply(stream, &format!("250-localhost\r\n{offer}\r\n250 8BITMIME")).await
        } else if upper == "STARTTLS" && !encrypted {
            return relay_reply(stream, "220 Ready to start TLS").await;
        } else if upper.starts_with("AUTH ") && !encrypted {
            relay_reply(stream, "530 Must issue a STARTTLS command first").await
        } else if let Some(rest) = command.strip_prefix("AUTH PLAIN") {
            let initial = match rest.trim() {
                "" => {
                    if !relay_reply(stream, "334 ").await {
                        break;
                    }
                    relay_line(stream).await.unwrap_or_default()
                }
                value => value.to_owned(),
            };
            let decoded = relay_decode(&initial);
            let mut parts = decoded.split('\0').skip(1);
            let login = (
                parts.next().unwrap_or_default().to_owned(),
                parts.next().unwrap_or_default().to_owned(),
            );
            relay_auth(stream, login, password, session).await
        } else if upper.starts_with("AUTH LOGIN") {
            if !relay_reply(stream, "334 VXNlcm5hbWU6").await {
                break;
            }
            let user = relay_decode(&relay_line(stream).await.unwrap_or_default());
            if !relay_reply(stream, "334 UGFzc3dvcmQ6").await {
                break;
            }
            let pass = relay_decode(&relay_line(stream).await.unwrap_or_default());
            relay_auth(stream, (user, pass), password, session).await
        } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") || upper == "NOOP" || upper == "RSET"
        {
            relay_reply(stream, "250 OK").await
        } else if upper == "DATA" {
            if !relay_reply(stream, "354 End with dot").await {
                break;
            }
            while let Some(body) = relay_line(stream).await {
                if body == "." {
                    break;
                }
            }
            session.delivered = true;
            relay_reply(stream, "250 Accepted").await
        } else if upper == "QUIT" {
            let _ = relay_reply(stream, "221 Bye").await;
            break;
        } else {
            relay_reply(stream, "502 Unknown command").await
        };
        if !ok {
            break;
        }
    }
    false
}

async fn relay_auth<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    login: (String, String),
    password: &str,
    session: &mut RelaySession,
) -> bool {
    session.encrypted_at_auth = true;
    let accepted = login.1 == password;
    session.login = Some(login);
    if accepted {
        relay_reply(stream, "235 2.7.0 Authentication successful").await
    } else {
        relay_reply(stream, "535 5.7.8 Authentication failed").await
    }
}

/// Spec p3/05 C14, C17 in `kn serve`: the platform admin keeps an `smtp-login` platform
/// credential; core's `smtp-login` test reaches kn-notify's credential-test route, and kn-notify
/// reads the credential through core's `notify.smtp` capability, both on the loopback listener
/// alone. The relay requires STARTTLS, verified against `KN_TLS_EXTRA_CA_FILE`'s test-only CA.
/// The secret is never answered by a read path or logged.
#[sqlx::test(migrations = false)]
async fn notify_reads_its_smtp_credential_through_the_loopback_listener(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    const PASSWORD: &str = "relay-password-c14-canary";
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let relay = TlsRelay::start(PASSWORD).await;
    let ca = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ca.test-only.pem");
    let extra = [("KN_TLS_EXTRA_CA_FILE", ca.to_owned())];
    let serve = Serve::start_with_env(&url, &nats, port, port, "warn", &extra);
    wait_for("readiness", Duration::from_secs(90), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let base = format!("{}/{}", common::origin(port), common::SLUG);
    let created = create_metadata(
        &http,
        &base,
        &access,
        "/api/admin/platform-credentials",
        json!({"data":{"type":"platform-credentials","attributes":{
            "name":"relay","credentialType":"smtp-login",
            "properties":{"host":"localhost","username":"kelta"},
            "secret":{"password":PASSWORD}
        }}}),
    )
    .await;
    let id = created["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["data"]["attributes"]["secretSet"], true, "{created}");
    for (key, value) in [
        ("notify.smtp.host", json!("localhost")),
        ("notify.smtp.port", json!(relay.port)),
        ("notify.smtp.tls", json!("starttls")),
        ("notify.smtp.credential", json!("relay")),
        ("notify.from.address", json!("sender@example.com")),
        // The module issuer (spec p4/02 C8): blank, core signs no native call (spec p4/07 C15).
        ("platform.public-base-url", json!(common::origin(port))),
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
    create_metadata(
        &http,
        &base,
        &access,
        "/api/message-templates",
        json!({"data":{"type":"message-templates","attributes":{
            "key":"integration.vault","locale":"en","name":"Vault integration","subject":"Vault SMTP integration",
            "html":"<p>Vault body</p>","text":"Vault text","variables":{"type":"object","properties":{}}
        }}}),
    )
    .await;
    // A fresh startup loads the accepted settings, as in the delivery test above.
    serve.stop();
    let mut serve = Serve::start_with_env(&url, &nats, port, port, "info", &extra);
    wait_for("Notify startup", Duration::from_secs(90), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    serve.wait_for_log("bound loopback address", Duration::from_secs(10), |lines| {
        loopback_address(lines).is_some()
    });
    let loopback = loopback_address(&serve.seen).unwrap();
    assert!(loopback.starts_with("127.0.0.1:"), "internal listener is loopback only");

    // Core's capability route: on the loopback listener behind the internal token, never on the edge.
    let read = format!("http://{loopback}/internal/vault/capabilities/notify.smtp/reads");
    let refused = http.post(&read).body("{}").send().await.unwrap();
    assert_eq!(refused.status(), 401);
    let outside = http
        .post(format!(
            "{}/internal/vault/capabilities/notify.smtp/reads",
            common::origin(port)
        ))
        .bearer_auth(common::INTERNAL_TOKEN)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(outside.status(), 404, "the edge never forwards /internal/**");
    let answer = http
        .post(&read)
        .bearer_auth(common::INTERNAL_TOKEN)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["cache-control"], "no-store");
    let answer: Value = serde_json::from_str(&answer.text().await.unwrap()).unwrap();
    assert_eq!(answer["credentialType"], "smtp-login");
    assert_eq!(answer["properties"]["host"], "localhost");
    assert_eq!(answer["secret"]["password"], PASSWORD);

    // Core's smtp-login test runs in kn-notify, a signed native call to its address on the
    // loopback listener (spec p3/05 C17, p4/07 C23).
    let tested = create_metadata(
        &http,
        &base,
        &access,
        "/api/admin/platform-credential-tests",
        json!({"data":{"type":"platform-credential-tests","relationships":{"credential":{"data":{"type":"platform-credentials","id":id}}}}}),
    )
    .await;
    assert_eq!(tested["data"]["attributes"]["status"], "PASSED", "{tested}");
    assert_eq!(tested["data"]["attributes"]["code"], "OK", "{tested}");

    // A delivery reads the credential through the capability and authenticates after STARTTLS.
    let me = client.get_as(&access, &format!("/{}/api/me", common::SLUG)).await;
    assert_eq!(me.status, 200, "{}", me.body);
    let principal: Value = serde_json::from_str(&me.body).unwrap();
    let tenant = principal["data"]["relationships"]["tenant"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let body = send_call("integration.vault", "integration-vault-once");
    let (accepted, answer) = port_call(&http, &loopback, Some(&system_call(port, &tenant, &body)), &body).await;
    assert_eq!(accepted, 200, "{answer}");
    let accepted: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(accepted["outcome"], "output", "{accepted}");
    let message = accepted["output"]["id"].as_str().unwrap().to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let response = client
            .get_as(
                &access,
                &format!("/{}/api/notify/email-messages/{message}", common::SLUG),
            )
            .await;
        assert_eq!(response.status, 200, "{}", response.body);
        let log: Value = serde_json::from_str(&response.body).unwrap();
        if log["data"]["attributes"]["status"] == "SENT" {
            break;
        }
        assert_ne!(log["data"]["attributes"]["status"], "FAILED", "{log}");
        assert!(
            tokio::time::Instant::now() < deadline,
            "message did not finish delivery: {log}; relay saw {:?}",
            relay.sessions().len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let sessions = relay.sessions();
    // The test's message, and kn-identity's password-changed notice once its retry lands (spec
    // p4/07 C25): each delivery authenticates with the vault credential after STARTTLS.
    let delivered: Vec<&RelaySession> = sessions.iter().filter(|s| s.delivered).collect();
    assert!(!delivered.is_empty(), "a delivery session");
    for session in &delivered {
        assert!(session.encrypted_at_auth, "AUTH only after STARTTLS");
        assert_eq!(
            session.login,
            Some(("kelta".to_owned(), PASSWORD.to_owned())),
            "the vault credential authenticated the delivery"
        );
    }
    assert!(
        sessions.iter().all(|s| s.login.is_none() || s.encrypted_at_auth),
        "no session authenticated over plaintext"
    );

    // No read path answers the secret; the capability read set lastUsedAt.
    let fetched = client
        .get_as(
            &access,
            &format!("/{}/api/admin/platform-credentials/{id}", common::SLUG),
        )
        .await;
    assert_eq!(fetched.status, 200, "{}", fetched.body);
    assert!(!fetched.body.contains(PASSWORD));
    let fetched: Value = serde_json::from_str(&fetched.body).unwrap();
    assert!(fetched["data"]["attributes"].get("secret").is_none());
    assert!(fetched["data"]["attributes"]["lastUsedAt"].is_string(), "{fetched}");
    serve.authorization_diagnostics();
    assert!(
        !serve.seen.iter().any(|line| line.contains(PASSWORD)),
        "the secret is never logged"
    );
    serve.stop();
}

/// Spec p3/04 C15, p4/07 C21: core runs kn-notify's `kn-notify.email-log.retention` as a signed
/// native call to kn-notify's address on the loopback listener (`KN_NATIVE_MODULE_URLS`, which
/// `kn serve` sets), with nothing to configure. Run now on the seeded row
/// ends `SUCCEEDED` with the sweep's output: dry-run (the default) matches the ended message older
/// than the window and deletes nothing.
#[sqlx::test(migrations = false)]
async fn core_runs_notify_jobs_through_the_loopback_listener(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    // The module issuer (spec p4/02 C8): blank, core signs no native job call (spec p4/07 C15).
    // Seeded before serve starts, so core and kn-notify both hold it once ready (see
    // `common::seed_platform_setting`): a run refused by a kn-notify still without it is retried
    // only after the type's 60 s backoff.
    common::seed_platform_setting(&tdb, "platform.public-base-url", &json!(common::origin(port))).await;
    let serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    let me = client.get_as(&access, &format!("/{}/api/me", common::SLUG)).await;
    assert_eq!(me.status, 200, "{}", me.body);
    let principal: Value = serde_json::from_str(&me.body).unwrap();
    let tenant = uuid::Uuid::parse_str(
        principal["data"]["relationships"]["tenant"]["data"]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    // One sent message older than the 90-day window, one inside it.
    let mut inserted = Vec::new();
    for days in [100, 10] {
        let id = uuid::Uuid::now_v7();
        inserted.push(id);
        sqlx::query(
            "INSERT INTO notify.email_message (id, tenant_id, recipient, template_key, locale, template_version, \
             subject, status, source, created_at, sent_at) \
             VALUES ($1, $2, 'ada@example.com', 'user.invite', 'en', 1, 'Welcome', 'SENT', 'api', \
             now() - make_interval(days => $3), now() - make_interval(days => $3))",
        )
        .bind(id)
        .bind(tenant)
        .bind(days)
        .execute(&mut tdb.admin().await)
        .await
        .unwrap();
    }

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let base = format!("{}/{}", common::origin(port), common::SLUG);
    let jobs = client
        .get_as(
            &access,
            &format!(
                "/{}/api/scheduled-jobs?filter%5Bname%5D=email-log-retention",
                common::SLUG
            ),
        )
        .await;
    assert_eq!(jobs.status, 200, "{}", jobs.body);
    let jobs: Value = serde_json::from_str(&jobs.body).unwrap();
    let job = &jobs["data"][0];
    assert_eq!(job["attributes"]["jobType"], "kn-notify.email-log.retention", "{jobs}");
    let queued = create_metadata(
        &http,
        &base,
        &access,
        "/api/job-runs",
        json!({"data":{"type":"job-runs","attributes":{},"relationships":{
            "scheduledJob":{"data":{"type":"scheduled-jobs","id":job["id"]}}}}}),
    )
    .await;
    let run = queued["data"]["id"].as_str().unwrap().to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let attributes = loop {
        let read = client
            .get_as(&access, &format!("/{}/api/job-runs/{run}", common::SLUG))
            .await;
        assert_eq!(read.status, 200, "{}", read.body);
        let read: Value = serde_json::from_str(&read.body).unwrap();
        let attributes = read["data"]["attributes"].clone();
        if ["SUCCEEDED", "FAILED", "SKIPPED", "CANCELLED"].contains(&attributes["status"].as_str().unwrap_or("")) {
            break attributes;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run did not finish: {attributes}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(attributes["status"], "SUCCEEDED", "{attributes}");
    let output = &attributes["output"];
    assert_eq!(output["dryRun"], true, "{output}");
    assert_eq!(output["matched"], 1, "{output}");
    assert_eq!(output["deleted"], 0, "{output}");
    assert_eq!(output["remaining"], false, "{output}");
    assert!(output["cutoff"].is_string(), "{output}");

    // Both inserted rows stay (the stack may log mail of its own meanwhile).
    let (kept,): (i64,) = sqlx::query_as("SELECT count(*) FROM notify.email_message WHERE id = ANY($1)")
        .bind(&inserted)
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(kept, 2, "a dry run deletes nothing");
    serve.stop();
}

/// Spec p3/10 C12, p4/07 C20: a flow's `kn-notify.email` step is a signed native call of
/// kn-notify's action `email` on the loopback listener; the mail reaches the SMTP sink and the
/// log names the run.
#[sqlx::test(migrations = false)]
async fn a_flow_email_step_reaches_the_smtp_sink_through_the_loopback_listener(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let sink = SmtpSink::start().await;
    let serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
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
        // The module issuer (spec p4/02 C8): blank, core signs no native call (spec p4/07 C15).
        ("platform.public-base-url", json!(common::origin(port))),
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
    // A fresh startup loads the accepted settings, as in the send test above.
    serve.stop();
    let serve = Serve::start(&url, &nats, port, "info");
    wait_for("Notify startup", Duration::from_secs(90), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    // A new client: the stopped process closed every pooled connection.
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    create_metadata(&http, &base, &access, "/api/message-templates", json!({"data":{"type":"message-templates","attributes":{
        "key":"integration.flow_step","locale":"en","name":"Flow step integration","subject":"Flow step for {{ name }}",
        "html":"<p>Hello {{ name }}</p>","text":"Hello {{ name }}",
        "variables":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}
    }}})).await;
    let flow = create_metadata(
        &http,
        &base,
        &access,
        "/api/flows",
        json!({"data":{"type":"flows","attributes":{
            "name":"integration-mail","displayName":"Integration mail","active":true,
            "trigger":{"type":"manual","config":{}},
            "definition":{"startAt":"Mail","states":{"Mail":{"type":"task","tool":"kn-notify.email","end":true,
                "parameters":{"to":"recipient@example.com","templateKey":"integration.flow_step",
                    "variables":{"name.$":"$.input.name"}}}}}
        }}}),
    )
    .await;
    let launched = create_metadata(
        &http,
        &base,
        &access,
        "/api/flow-runs",
        json!({"data":{"type":"flow-runs",
        "attributes":{"input":{"name":"Ada"}},
        "relationships":{"flow":{"data":{"type":"flows","id":flow["data"]["id"]}}}}}),
    )
    .await;
    let run = launched["data"]["id"].as_str().unwrap().to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let attributes = loop {
        let read = client
            .get_as(&access, &format!("/{}/api/flow-runs/{run}", common::SLUG))
            .await;
        assert_eq!(read.status, 200, "{}", read.body);
        let read: Value = serde_json::from_str(&read.body).unwrap();
        let attributes = read["data"]["attributes"].clone();
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&attributes["status"].as_str().unwrap_or("")) {
            break attributes;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run did not finish: {attributes}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(attributes["status"], "SUCCEEDED", "{attributes}");
    let message = attributes["output"]["id"].as_str().unwrap().to_owned();
    let body = sink
        .body_with("Flow step for Ada", Duration::from_secs(30))
        .await
        .expect("the mail reaches the sink");
    for part in ["Flow step for Ada", "Hello Ada", "recipient@example.com"] {
        assert!(body.contains(part), "missing rendered MIME part {part}");
    }
    let log = client
        .get_as(
            &access,
            &format!("/{}/api/notify/email-messages/{message}", common::SLUG),
        )
        .await;
    assert_eq!(log.status, 200, "{}", log.body);
    let log: Value = serde_json::from_str(&log.body).unwrap();
    assert_eq!(log["data"]["attributes"]["source"], "flow", "{log}");
    assert_eq!(
        log["data"]["relationships"]["flowRun"]["data"]["id"],
        json!(kn_wire_id::decode_as(kn_wire_id::Prefix::parse("frn").unwrap(), &run).unwrap()),
        "{log}"
    );
    serve.stop();
}
