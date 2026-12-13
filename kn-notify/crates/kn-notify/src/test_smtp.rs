//! Test-only SMTP relay and vault stand-in for the delivery and credential-test suites (kn-dev
//! spec p3/05 §6). The relay speaks EHLO, STARTTLS (or implicit TLS) with the test-only CA's
//! `localhost` certificate, AUTH PLAIN/LOGIN, MAIL/RCPT/DATA, NOOP and QUIT, and records what
//! each session saw.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use kn_config::Secret;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader},
    net::TcpListener,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self, ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
    },
};

/// The test-only CA that signed the relay's `localhost` certificate.
pub(crate) const CA: &[u8] = include_bytes!("../tests/fixtures/ca.test-only.pem");
const CERT: &[u8] = include_bytes!("../tests/fixtures/localhost.test-only.pem");
const KEY: &[u8] = include_bytes!("../tests/fixtures/localhost-key.test-only.pem");
/// The internal token the vault stand-in accepts.
pub(crate) const TOKEN: &str = "internal-test-token";

/// How the relay secures the session.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Plaintext; `starttls` decides whether STARTTLS is offered.
    Plain { starttls: bool },
    /// TLS from the first byte.
    Implicit,
}

/// Which logins the relay accepts.
#[derive(Clone)]
pub(crate) enum Accept {
    /// Any username and password.
    Any,
    /// This password only; others answer 535.
    Password(&'static str),
}

/// What one session saw.
#[derive(Clone, Default, Debug)]
pub(crate) struct Session {
    /// The session was encrypted when AUTH arrived (or at its end without AUTH).
    pub(crate) encrypted: bool,
    /// An AUTH command arrived.
    pub(crate) auth_attempted: bool,
    /// The mechanism of that AUTH.
    pub(crate) mechanism: Option<String>,
    /// The decoded username and password.
    pub(crate) login: Option<(String, String)>,
    /// A message was accepted.
    pub(crate) delivered: bool,
    /// The envelope sender of `MAIL FROM` (kn-dev spec p9/10 R34), as sent.
    pub(crate) mail_from: Option<String>,
    /// The message's `From:` header line.
    pub(crate) from_header: Option<String>,
    /// The session ended with QUIT.
    pub(crate) quit: bool,
}

/// A running relay.
pub(crate) struct Relay {
    /// The relay's port on 127.0.0.1 (the certificate is for `localhost`).
    pub(crate) port: u16,
    sessions: Arc<Mutex<Vec<Session>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Relay {
    /// Starts a relay. `mechanisms` is the EHLO `AUTH` list, always advertised (also before
    /// STARTTLS, so a client that would authenticate over plaintext is caught).
    pub(crate) async fn start(mode: Mode, mechanisms: &'static str, accept: Accept) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let sessions = Arc::new(Mutex::new(Vec::new()));
        let recorded = sessions.clone();
        let acceptor = acceptor();
        let task = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let (acceptor, accept, recorded) =
                    (acceptor.clone(), accept.clone(), recorded.clone());
                tokio::spawn(async move {
                    let mut session = Session::default();
                    let options = Options {
                        mode,
                        mechanisms,
                        accept,
                    };
                    serve(socket, &acceptor, &options, &mut session).await;
                    recorded.lock().unwrap().push(session);
                });
            }
        });
        Self {
            port,
            sessions,
            task,
        }
    }

    /// The sessions once `count` have ended (waits at most 5 s).
    pub(crate) async fn sessions(&self, count: usize) -> Vec<Session> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self.sessions.lock().unwrap().len() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("relay sessions");
        self.sessions.lock().unwrap().clone()
    }

    /// Sessions ended so far, after a short settle.
    pub(crate) async fn settled(&self) -> Vec<Session> {
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.sessions.lock().unwrap().clone()
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Options {
    mode: Mode,
    mechanisms: &'static str,
    accept: Accept,
}

fn acceptor() -> TlsAcceptor {
    let certs = CertificateDer::pem_slice_iter(CERT)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(KEY).unwrap();
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

async fn serve(
    socket: tokio::net::TcpStream,
    acceptor: &TlsAcceptor,
    options: &Options,
    session: &mut Session,
) {
    match options.mode {
        Mode::Implicit => {
            let Ok(tls) = acceptor.accept(socket).await else {
                return;
            };
            let mut reader = BufReader::new(tls);
            if reply(&mut reader, "220 localhost test relay").await {
                talk(&mut reader, true, options, session).await;
            }
        }
        Mode::Plain { .. } => {
            let mut reader = BufReader::new(socket);
            if !reply(&mut reader, "220 localhost test relay").await {
                return;
            }
            if talk(&mut reader, false, options, session).await == Next::StartTls {
                let Ok(tls) = acceptor.accept(reader.into_inner()).await else {
                    return;
                };
                let mut reader = BufReader::new(tls);
                talk(&mut reader, true, options, session).await;
            }
        }
    }
}

#[derive(PartialEq, Eq)]
enum Next {
    Done,
    StartTls,
}

async fn reply<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut BufReader<S>, line: &str) -> bool {
    stream
        .get_mut()
        .write_all(format!("{line}\r\n").as_bytes())
        .await
        .is_ok()
}

async fn line<S: AsyncRead + Unpin>(stream: &mut BufReader<S>) -> Option<String> {
    let mut line = String::new();
    match stream.read_line(&mut line).await {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
    }
}

fn decode(value: &str) -> String {
    String::from_utf8(STANDARD.decode(value.trim()).unwrap_or_default()).unwrap_or_default()
}

async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    encrypted: bool,
    options: &Options,
    session: &mut Session,
) -> Next {
    session.encrypted = encrypted;
    while let Some(command) = line(stream).await {
        let upper = command.to_ascii_uppercase();
        let ok = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            let mut lines = vec!["250-localhost".to_owned()];
            if !encrypted && options.mode == (Mode::Plain { starttls: true }) {
                lines.push("250-STARTTLS".to_owned());
            }
            lines.push(format!("250-AUTH {}", options.mechanisms));
            lines.push("250 8BITMIME".to_owned());
            reply(stream, &lines.join("\r\n")).await
        } else if upper == "STARTTLS" {
            if !encrypted && options.mode == (Mode::Plain { starttls: true }) {
                if reply(stream, "220 Ready to start TLS").await {
                    return Next::StartTls;
                }
                false
            } else {
                reply(stream, "502 Not offered").await
            }
        } else if let Some(rest) = upper.strip_prefix("AUTH ") {
            session.auth_attempted = true;
            session.encrypted = encrypted;
            let original = &command["AUTH ".len()..];
            let mechanism = rest
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned();
            session.mechanism = Some(mechanism.clone());
            let login = match mechanism.as_str() {
                "PLAIN" => {
                    let initial = match original.split_whitespace().nth(1) {
                        Some(value) => value.to_owned(),
                        None => {
                            if !reply(stream, "334 ").await {
                                return Next::Done;
                            }
                            line(stream).await.unwrap_or_default()
                        }
                    };
                    let decoded = decode(&initial);
                    let mut parts = decoded.split('\0').skip(1);
                    Some((
                        parts.next().unwrap_or_default().to_owned(),
                        parts.next().unwrap_or_default().to_owned(),
                    ))
                }
                "LOGIN" => {
                    if !reply(stream, "334 VXNlcm5hbWU6").await {
                        return Next::Done;
                    }
                    let user = decode(&line(stream).await.unwrap_or_default());
                    if !reply(stream, "334 UGFzc3dvcmQ6").await {
                        return Next::Done;
                    }
                    let pass = decode(&line(stream).await.unwrap_or_default());
                    Some((user, pass))
                }
                _ => None,
            };
            let accepted = match (&login, &options.accept) {
                (Some(_), Accept::Any) => true,
                (Some((_, pass)), Accept::Password(expected)) => pass == expected,
                (None, _) => false,
            };
            session.login = login;
            if accepted {
                reply(stream, "235 2.7.0 Authentication successful").await
            } else {
                reply(stream, "535 5.7.8 Authentication failed SECRET-REPLY").await
            }
        } else if upper.starts_with("MAIL FROM:") {
            session.mail_from = Some(command["MAIL FROM:".len()..].trim().to_owned());
            reply(stream, "250 OK").await
        } else if upper.starts_with("RCPT TO:") || upper == "NOOP" || upper == "RSET" {
            reply(stream, "250 OK").await
        } else if upper == "DATA" {
            if !reply(stream, "354 End with dot").await {
                return Next::Done;
            }
            while let Some(body) = line(stream).await {
                if body == "." {
                    break;
                }
                if body.starts_with("From: ") && session.from_header.is_none() {
                    session.from_header = Some(body);
                }
            }
            session.delivered = true;
            reply(stream, "250 Accepted SECRET-REPLY").await
        } else if upper == "QUIT" {
            session.quit = true;
            let _ = reply(stream, "221 Bye").await;
            return Next::Done;
        } else {
            reply(stream, "502 Unknown command").await
        };
        if !ok {
            break;
        }
    }
    Next::Done
}

/// What the vault stand-in answers to the next capability read.
#[derive(Clone)]
pub(crate) enum Vault {
    /// `200` with an `smtp-login` credential.
    Login {
        host: &'static str,
        username: &'static str,
        password: &'static str,
    },
    /// `422` with this code.
    Refuse(&'static str),
    /// Never answers within any test's timeout.
    Hang,
    /// This status with an empty body.
    Status(u16),
}

/// core's internal listener with only `POST /internal/vault/capabilities/notify.smtp/reads`.
pub(crate) struct Core {
    /// The base URL for `core_client::Client`.
    pub(crate) client: crate::core_client::Client,
    state: Arc<CoreState>,
    task: tokio::task::JoinHandle<()>,
}
struct CoreState {
    next: Mutex<Vault>,
    reads: AtomicUsize,
    /// The `tenantId` of each `notify.relay` read (kn-dev spec p5/12 C7).
    relay_reads: Mutex<Vec<uuid::Uuid>>,
}
impl Core {
    /// Starts the stand-in.
    pub(crate) async fn start(answer: Vault) -> Self {
        let state = Arc::new(CoreState {
            next: Mutex::new(answer),
            reads: AtomicUsize::new(0),
            relay_reads: Mutex::new(Vec::new()),
        });
        let router = Router::new()
            .route("/internal/vault/capabilities/notify.smtp/reads", post(read))
            .route(
                "/internal/vault/capabilities/notify.relay/reads",
                post(relay_read),
            )
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            client: crate::core_client::Client::new(base, Secret::new(TOKEN.to_owned())).unwrap(),
            state,
            task,
        }
    }
    /// Changes the next answers (a rotated secret, a refusal).
    pub(crate) fn answer(&self, answer: Vault) {
        *self.state.next.lock().unwrap() = answer;
    }
    /// Capability reads so far.
    pub(crate) fn reads(&self) -> usize {
        self.state.reads.load(Ordering::SeqCst)
    }
    /// The tenants of the `notify.relay` reads so far.
    pub(crate) fn relay_reads(&self) -> Vec<uuid::Uuid> {
        self.state.relay_reads.lock().unwrap().clone()
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `notify.relay`: the body is exactly `{"tenantId"}`; the answer is the same stand-in's.
async fn relay_read(
    State(state): State<Arc<CoreState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some(&format!("Bearer {TOKEN}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(object.len(), 1, "the request names the tenant only");
    let tenant = uuid::Uuid::parse_str(object["tenantId"].as_str().unwrap()).unwrap();
    state.relay_reads.lock().unwrap().push(tenant);
    answer(&state).await
}

async fn read(State(state): State<Arc<CoreState>>, headers: HeaderMap, body: String) -> Response {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some(&format!("Bearer {TOKEN}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    assert_eq!(body, "{}", "the request names nothing");
    state.reads.fetch_add(1, Ordering::SeqCst);
    answer(&state).await
}

async fn answer(state: &CoreState) -> Response {
    let next = state.next.lock().unwrap().clone();
    match next {
        Vault::Login {
            host,
            username,
            password,
        } => (
            [("cache-control", "no-store")],
            axum::Json(serde_json::json!({
                "credential": "relay-login",
                "credentialType": "smtp-login",
                "properties": {"host": host, "username": username},
                "secret": {"password": password},
            })),
        )
            .into_response(),
        Vault::Refuse(code) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            [("content-type", "application/vnd.api+json")],
            serde_json::json!({"errors": [{"status": "422", "code": code, "title": "Refused", "detail": "The credential cannot be used"}]}).to_string(),
        )
            .into_response(),
        Vault::Hang => {
            tokio::time::sleep(Duration::from_secs(60)).await;
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Vault::Status(status) => StatusCode::from_u16(status).unwrap().into_response(),
    }
}

/// Core's `net.egress.*` definitions, which kn-notify reads for a tenant relay (kn-dev spec
/// p5/12 C5); their defaults deny nothing, so a test relay on loopback is reachable.
pub(crate) fn egress_definitions() -> Vec<kn_settings::Definition> {
    let definition = |key: &str, items: &str, default: serde_json::Value| {
        serde_json::from_value(serde_json::json!({
            "key": key,
            "label": key,
            "category": "net",
            "schema": {"type": "array", "items": {"type": items}},
            "default": default,
            "allowedScopes": ["platform"],
            "exposure": "platform",
            "owner": "core",
        }))
        .unwrap()
    };
    vec![
        definition(
            "net.egress.allowed-ports",
            "integer",
            serde_json::json!([443]),
        ),
        definition("net.egress.allowed-hosts", "string", serde_json::json!([])),
        definition("net.egress.denied-cidrs", "string", serde_json::json!([])),
    ]
}
