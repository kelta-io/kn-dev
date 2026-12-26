//! A module install's service principal in `kn serve` (spec p4/02 C22, C24): core's
//! principal-token client mints through kn-identity's `POST /internal/oauth2/token` on the loopback
//! listener, the token reaches the public API through the edge as the `SERVICE` user, and a
//! suspend ends it: the revocation marker within 2 s, then the `statusChangedAt` rule, which a
//! resume never lifts.
//!
//! One `kn serve` runs in this process, so the test knows its loopback address and builds the
//! token client from the outbound values [`kn::ServeConfig::core_outbound`] hands core. The
//! principal's lifecycle runs as slice p4/03 will run it: `core_modules::principals` on core's
//! write pipeline, in the tenant's `TenantTx`, committed with its receipts.
//!
//! Module routes (spec p4/06 C9, C10, C14, C19): a `kn serve` child process, a module installed by
//! the tenant admin through the public API, and the admin's calls to the module's `http`, `sse`
//! and `ws` routes under `/{slug}/modules/{moduleId}/…`, through the edge to a recording HTTPS
//! module. Module calls never go to a loopback address (spec p4/02 C11), so the module listens on
//! this machine's own address, with a certificate for that address from a CA made per run, which
//! `KN_TLS_EXTRA_CA_FILE` hands core. The module's TLS offers `h2` before `http/1.1` by ALPN, as a
//! module behind an ordinary HTTPS server does: the socket's handshake must still agree on
//! HTTP/1.1 (spec p4/06 C19).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use common::{Client, Serve, database_url, free_port, migrate};
use core_modules::principals::{Grants, Install, Principal, Principals};
use core_modules::token::{Metrics, TokenClient, TokenFor};
use core_settings::TenantScopes as _;
use core_tenancy::TenantRegistry;
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::testing::NatsServer;
use kn_service::{Exit, Process, SignalSender, Signals, Timings};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use uuid::Uuid;

const MODULE: &str = "sample-sync";
/// Spec p4/02 C24: the revocation marker of a suspended principal's token, within 2 s.
const MARKER_WITHIN: Duration = Duration::from_secs(2);

/// `kn serve` in this process on `port`, after `kn migrate` and `kn bootstrap` (tenant `acme`).
struct Stack {
    tdb: TestDatabase,
    nats: NatsServer,
    url: String,
    port: u16,
    config: kn::ServeConfig,
    loopback: SocketAddr,
    signals: SignalSender,
    running: tokio::task::JoinHandle<Exit>,
}

impl Stack {
    async fn start(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = TestDatabase::provision(pool, connect).await;
        let url = database_url(&tdb);
        let nats = NatsServer::start();
        let migrated = migrate(&url, &nats);
        assert!(migrated.status.success(), "{}", migrated.status);
        let port = free_port();
        common::bootstrap_with_claim_link(&url, port);
        let config = kn::config_from(common::serve_vars(&url, &nats, port)).unwrap();
        let loopback_listener = TcpListener::bind(kn::serve::LOOPBACK).await.unwrap();
        let loopback = loopback_listener.local_addr().unwrap();
        let listeners = kn::Listeners {
            loopback,
            public: kn_edge::bind(SocketAddr::from(([127, 0, 0, 1], port))).unwrap(),
            health: None,
            tls: None,
        };
        let mut process = Process::new(kn::BUILD).timings(Timings {
            drain_delay: Duration::from_millis(200),
            shutdown_deadline: Duration::from_secs(10),
            ..Timings::default()
        });
        for service in kn::services(&config, listeners).unwrap() {
            process = process.service(service);
        }
        let readiness = process.readiness();
        let (signals, rx) = Signals::channel();
        let running = tokio::spawn(process.run(vec![loopback_listener], rx));
        let started = Instant::now();
        while !readiness.is_ready() {
            assert!(started.elapsed() < Duration::from_secs(90), "kn serve is not ready");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Self {
            tdb,
            nats,
            url,
            port,
            config,
            loopback,
            signals,
            running,
        }
    }

    async fn stop(self) {
        self.signals.send();
        assert_eq!(self.running.await.unwrap(), Exit::Clean);
    }

    fn db(&self) -> Db {
        self.tdb.db()
    }

    async fn tenant(&self) -> (TenantId, TenantScope) {
        let mut admin = self.tdb.admin().await;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM tenant WHERE slug = $1")
            .bind(common::SLUG)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        let id = TenantId::from_uuid(id).unwrap();
        let scope = TenantRegistry::new(self.db())
            .scope(id)
            .await
            .unwrap()
            .expect("the bootstrapped tenant");
        (id, scope)
    }

    /// Core's write pipeline over this database, as `kn serve` wires it for a module host write.
    async fn principals(&self) -> (Principals, core_outbox::Emitter) {
        let db = self.db();
        let tenants = TenantRegistry::new(db.clone());
        let settings = kn_core::settings::over(&db, &tenants);
        settings.load().await.unwrap();
        let registry = Arc::new(kn_core::wiring::registry().unwrap());
        let audit = kn_core::audit::outbox();
        audit.load(&db).await.unwrap();
        let emitter = core_outbox::Emitter::new(kn_outbox::Outbox::connect(&db).await.unwrap(), || None)
            .with_audit(kn_core::audit::queue(audit));
        let grants = core_authz::Grants::new(db, tenants, emitter.clone());
        let hooks = kn_core::wiring::hooks(&registry, &settings, &grants).unwrap();
        let pipeline = core_metadata::Pipeline::new(registry, Arc::new(hooks), emitter.clone());
        (Principals::new(pipeline), emitter)
    }

    /// Core's principal-token client on the outbound values `kn serve` hands core, signing with the
    /// rings `serve` filled at startup.
    async fn tokens(&self) -> TokenClient {
        let outbound = self.config.core_outbound(self.loopback).unwrap();
        let wired = outbound
            .principal_tokens
            .expect("kn serve hands core the token endpoint");
        assert_eq!(
            wired.identity_internal_url.as_str(),
            format!("http://{}/", self.loopback),
            "identity's internal routes are on the loopback listener"
        );
        assert_eq!(wired.issuer_base, common::issuer_base(self.port));
        let db = self.db();
        let field_keys =
            kn_core::config::field_keys_from(self.config.bootstrap().encryption_key.expose(), None).unwrap();
        // The signing keys are sealed under the platform's vault envelope: this ring needs the
        // service's own `local` key directory over the same database to open them (spec p10/18).
        kn_core::protection::keys::attach(
            &field_keys,
            db.clone(),
            None,
            kn_core::protection::keys::ProviderConfig::from(|_| None).unwrap(),
        )
        .unwrap();
        let rings = core_modules::signing::Rings::new(db.clone(), Arc::new(field_keys));
        rings.load().await.unwrap();
        let settings = kn_core::settings::over(&db, &TenantRegistry::new(db.clone()));
        settings.load().await.unwrap();
        TokenClient::new(
            &wired.identity_internal_url,
            kn_config::Secret::new(common::INTERNAL_TOKEN.to_owned()),
            &wired.issuer_base,
            rings,
            settings,
            Metrics::global(),
        )
        .unwrap()
    }
}

/// The install of the test's principal.
fn install(id: Uuid) -> Install<'static> {
    Install {
        id,
        module_id: MODULE,
        correlation_id: None,
    }
}

/// An access token's claims, unverified (the edge verified it).
fn claims(token: &str) -> Value {
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap()
}

/// A principal for a fresh install of `acme`, holding only `API_ACCESS`, committed.
async fn create(stack: &Stack, principals: &Principals, emitter: &core_outbox::Emitter) -> (Uuid, Principal) {
    let (_, scope) = stack.tenant().await;
    let id = Uuid::now_v7();
    let db = stack.db();
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    let done = principals
        .create(&mut tx, &install(id), "Sample Sync", &Grants::default())
        .await
        .unwrap();
    emitter.outbox().commit(tx, done.pending).await.unwrap();
    (id, done.value)
}

/// A lifecycle step of slice p4/03: disable or enable the install.
#[derive(Clone, Copy, Debug)]
enum Step {
    Suspend,
    Resume,
}

/// `step` on the principal of install `id`, in its own `TenantTx`, committed with its receipts.
async fn lifecycle(
    stack: &Stack,
    life: &(Principals, core_outbox::Emitter),
    id: Uuid,
    principal: &Principal,
    step: Step,
) {
    let (principals, emitter) = life;
    let (_, scope) = stack.tenant().await;
    let db = stack.db();
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    let pending = match step {
        Step::Suspend => principals.suspend(&mut tx, &install(id), principal).await,
        Step::Resume => principals.resume(&mut tx, &install(id), principal).await,
    }
    .unwrap();
    emitter.outbox().commit(tx, pending).await.unwrap();
}

async fn mint(stack: &Stack, tokens: &TokenClient, install: Uuid, principal: &Principal) -> String {
    let (tenant, _) = stack.tenant().await;
    let token = tokens
        .token(&TokenFor {
            install,
            principal: principal.user_id,
            tenant_id: tenant.as_uuid(),
            tenant_slug: common::SLUG,
        })
        .await
        .expect("kn-identity mints the principal's token");
    token.expose().clone()
}

fn me() -> String {
    format!("/{}/api/me", common::SLUG)
}

/// `GET /acme/api/me` with `token` until `want` answers, at most `within`.
async fn until(client: &Client, token: &str, want: u16, within: Duration) -> u16 {
    let started = Instant::now();
    loop {
        let status = client.get_as(token, &me()).await.status;
        if status == want || started.elapsed() > within {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn marker(stack: &Stack, jti: &str, within: Duration) -> Option<Value> {
    let nats = kn_nats::Nats::connect(&stack.nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let bucket = nats
        .jetstream()
        .get_key_value(kn_nats::buckets::KN_REVOCATIONS.name)
        .await
        .unwrap();
    let key = format!("j.{jti}");
    let started = Instant::now();
    loop {
        if let Some(value) = bucket.get(&key).await.unwrap() {
            return Some(serde_json::from_slice(&value).unwrap());
        }
        if started.elapsed() > within {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// C22: `kn serve` hands core kn-identity's internal routes on the loopback listener and the issuer
/// base, so a principal-grant assertion signed by core's ring mints a token there; the token is an
/// access token of the `SERVICE` user that the edge forwards to core. `KN_IDENTITY_INTERNAL_URL`
/// is refused: identity is in this process.
#[sqlx::test(migrations = false)]
async fn core_mints_a_principal_token_through_the_loopback_listener(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::start(pool, connect).await;
    let mut vars = common::serve_vars(&stack.url, &stack.nats, stack.port);
    vars.push(("KN_IDENTITY_INTERNAL_URL", format!("http://{}", stack.loopback)));
    let refused = kn::config_from(vars).unwrap_err();
    assert!(
        refused
            .iter()
            .flat_map(|errors| errors.0.iter())
            .any(|e| e.variable == "KN_IDENTITY_INTERNAL_URL"),
        "{refused:?}"
    );

    let (principals, emitter) = stack.principals().await;
    let (install, principal) = create(&stack, &principals, &emitter).await;
    let tokens = stack.tokens().await;
    let token = mint(&stack, &tokens, install, &principal).await;
    let claims = claims(&token);
    assert_eq!(claims["sub"], principal.user_id.to_string());
    assert_eq!(claims["auth_method"], "service");
    assert_eq!(claims["client_id"], "kn-module-host");
    assert!(claims.get("email").is_none(), "{claims}");

    let client = Client::new(stack.port);
    let answer = client.get_as(&token, &me()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let response: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(
        common::decode_wire_id("usr", &response["data"]["id"]),
        principal.user_id
    );
    stack.stop().await;
}

/// C24: a suspend ends the principal's tokens: kn-identity writes the token's marker within 2 s of
/// core's commit, and the edge refuses the token.
#[sqlx::test(migrations = false)]
async fn a_suspended_principals_token_is_refused_at_the_edge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::start(pool, connect).await;
    let life = stack.principals().await;
    let (install_id, principal) = create(&stack, &life.0, &life.1).await;
    let tokens = stack.tokens().await;
    let token = mint(&stack, &tokens, install_id, &principal).await;
    let client = Client::new(stack.port);
    assert_eq!(client.get_as(&token, &me()).await.status, 200);

    lifecycle(&stack, &life, install_id, &principal, Step::Suspend).await;
    let jti = claims(&token)["jti"].as_str().unwrap().to_owned();
    let found = marker(&stack, &jti, MARKER_WITHIN).await;
    assert!(
        found.is_some(),
        "no marker for the token within {MARKER_WITHIN:?} of the suspend"
    );
    assert!(found.unwrap()["revokedAtMs"].as_i64().is_some());
    assert_eq!(
        until(&client, &token, 401, MARKER_WITHIN).await,
        401,
        "the edge still serves the token"
    );
    stack.stop().await;
}

/// C24: a resume revives no token. With the marker gone (a replica that never saw it), the old
/// token is refused by the `statusChangedAt` rule: it was issued before the principal's last
/// status change. The next mint is a new token, which works.
#[sqlx::test(migrations = false)]
async fn resume_revives_no_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::start(pool, connect).await;
    let life = stack.principals().await;
    let (install_id, principal) = create(&stack, &life.0, &life.1).await;
    let tokens = stack.tokens().await;
    let old = mint(&stack, &tokens, install_id, &principal).await;
    let client = Client::new(stack.port);
    assert_eq!(client.get_as(&old, &me()).await.status, 200);
    // The edge compares `iat` with `statusChangedAt` in whole seconds (spec p1/09b X17): the
    // status changes in a later second than the old token's.
    tokio::time::sleep(Duration::from_millis(1_100)).await;

    lifecycle(&stack, &life, install_id, &principal, Step::Suspend).await;
    let jti = claims(&old)["jti"].as_str().unwrap().to_owned();
    assert!(marker(&stack, &jti, MARKER_WITHIN).await.is_some());
    assert_eq!(until(&client, &old, 401, MARKER_WITHIN).await, 401);
    lifecycle(&stack, &life, install_id, &principal, Step::Resume).await;
    let fresh = mint(&stack, &tokens, install_id, &principal).await;
    assert_ne!(fresh, old);
    assert_eq!(until(&client, &fresh, 200, Duration::from_secs(5)).await, 200);
    assert_eq!(
        client.get_as(&old, &me()).await.status,
        401,
        "the marker keeps the old token refused"
    );

    // A second replica that never saw the marker: the `statusChangedAt` rule alone refuses it.
    let nats = kn_nats::Nats::connect(&stack.nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let bucket = nats
        .jetstream()
        .get_key_value(kn_nats::buckets::KN_REVOCATIONS.name)
        .await
        .unwrap();
    bucket.purge(format!("j.{jti}")).await.unwrap();
    let second_port = free_port();
    let second = Serve::start_with_issuer(&stack.url, &stack.nats, second_port, stack.port, "warn");
    common::wait_for("the second replica", Duration::from_secs(90), || {
        common::status(second_port, "/actuator/health/readiness") == Some(200)
    });
    let replica = Client::new(second_port);
    assert_eq!(replica.get_as(&fresh, &me()).await.status, 200);
    assert_eq!(
        replica.get_as(&old, &me()).await.status,
        401,
        "a token issued before the resume stays refused without its marker"
    );
    second.stop();
    stack.stop().await;
}

// --- Module routes through the edge (spec p4/06) ---

/// The routes module's id.
const ROUTES_MODULE: &str = "acc-routes";
/// Every wait of the route test: a bound on each step, never a fixed sleep.
const WAIT: Duration = Duration::from_secs(20);

/// One request the recording module received: its head (request line and headers), its body, and
/// the protocol its connection's TLS handshake negotiated by ALPN (`None`: none was offered).
#[derive(Clone, Debug)]
struct Seen {
    head: String,
    body: Vec<u8>,
    alpn: Option<Vec<u8>>,
}

impl Seen {
    fn target(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or_default()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.head.split("\r\n").skip(1).find_map(|line| {
            let (n, v) = line.split_once(':')?;
            n.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    }
}

/// This machine's address on its default route: not loopback or link-local, so core's module
/// calls admit it. Connecting a UDP socket sends nothing.
fn local_address() -> std::net::IpAddr {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").unwrap();
    let ip = socket.local_addr().unwrap().ip();
    assert!(!core_modules::call::is_local(ip), "no non-loopback address: {ip}");
    ip
}

/// A CA made for this run and a server certificate it issued for `ip`: the CA's PEM (for
/// `KN_TLS_EXTRA_CA_FILE`) and the module's TLS acceptor, which offers `h2` and `http/1.1`.
fn module_tls(ip: std::net::IpAddr) -> (String, tokio_rustls::TlsAcceptor) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair, KeyUsagePurpose};
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.distinguished_name
        .push(DnType::CommonName, "kn modules test-only CA");
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec![ip.to_string()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    let mut config = tokio_rustls::rustls::ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(leaf.der().to_vec())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
    )
    .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    (ca.pem(), tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

/// The head and the `Content-Length` body of one request.
async fn read_request<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> Option<Seen> {
    use tokio::io::AsyncReadExt as _;
    let mut read = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let end = loop {
        if let Some(at) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => read.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&read[..end]).into_owned();
    let mut seen = Seen {
        head,
        body: read[end..].to_vec(),
        alpn: None,
    };
    let length: usize = seen.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while seen.body.len() < length {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.body.extend_from_slice(&buf[..n]),
        }
    }
    Some(seen)
}

fn http_answer(status: u16, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// The recording module on `ip`: its version files, its lifecycle notices (`200 {}`), and its
/// routes: `/routes/events` an event stream, `/routes/live` a WebSocket echo, any other
/// `/routes/…` a JSON echo of the request target and body.
struct RoutesModule {
    port: u16,
    seen: Arc<std::sync::Mutex<Vec<Seen>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RoutesModule {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RoutesModule {
    async fn start(ip: std::net::IpAddr, acceptor: tokio_rustls::TlsAcceptor, routes: Value) -> Self {
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let files = Arc::new(version_files(&format!("https://{}", SocketAddr::new(ip, port)), routes));
        let seen: Arc<std::sync::Mutex<Vec<Seen>>> = Arc::default();
        let recorded = seen.clone();
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (acceptor, files, recorded) = (acceptor.clone(), files.clone(), recorded.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let alpn = tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
                    let Some(mut request) = read_request(&mut tls).await else {
                        return;
                    };
                    request.alpn = alpn;
                    recorded.lock().unwrap().push(request.clone());
                    answer(tls, &files, request).await;
                });
            }
        });
        Self { port, seen, task }
    }

    /// The manifest's URL, as the admin hands it to `POST /api/module-versions`.
    fn manifest_url(&self, ip: std::net::IpAddr) -> String {
        format!(
            "https://{}/m/{ROUTES_MODULE}/1.0.0/kn-module.json",
            SocketAddr::new(ip, self.port)
        )
    }

    /// The route calls received, oldest first.
    fn route_calls(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| seen.target().starts_with("/routes/"))
            .cloned()
            .collect()
    }
}

/// The version's `kn-module.json` and `kn-package.json` by path: protocol 2, the module at
/// `base_url`, no grants, and the package's `module-routes.json` holding `routes`.
fn version_files(base_url: &str, routes: Value) -> std::collections::HashMap<String, Vec<u8>> {
    use sha2::Digest as _;
    let files = json!([
        { "path": "package.json",
          "content": json!({ "formatVersion": 1, "id": ROUTES_MODULE, "settingNamespaces": [] }).to_string() },
        { "path": "module-routes.json",
          "content": json!({ "formatVersion": 1, "routes": routes }).to_string() },
    ]);
    let package = serde_json::to_vec(&json!({ "formatVersion": 1, "files": files })).unwrap();
    let sha256: String = sha2::Sha256::digest(&package)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let manifest = json!({
        "protocolVersion": 2,
        "id": ROUTES_MODULE,
        "version": "1.0.0",
        "name": "Routes test module",
        "tier": "tenant",
        "baseUrl": base_url,
        "permissions": { "system": [], "objects": [], "fields": [] },
        "package": { "path": "kn-package.json", "sha256": sha256 },
    });
    let prefix = format!("/m/{ROUTES_MODULE}/1.0.0");
    std::collections::HashMap::from([
        (
            format!("{prefix}/kn-module.json"),
            serde_json::to_vec(&manifest).unwrap(),
        ),
        (format!("{prefix}/kn-package.json"), package),
    ])
}

/// The module's answer to `request` on its connection.
async fn answer(
    mut tls: tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    files: &std::collections::HashMap<String, Vec<u8>>,
    request: Seen,
) {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio::io::AsyncWriteExt as _;
    use tokio_tungstenite::tungstenite::{Message, handshake::derive_accept_key, protocol::Role};
    let target = request.target().to_owned();
    let path = target.split('?').next().unwrap_or_default();
    let raw = if let Some(file) = files.get(path) {
        http_answer(200, "application/json", file)
    } else if path == "/lifecycle" {
        http_answer(200, "application/json", b"{}")
    } else if path == "/routes/events" {
        // An event stream: one event, then open until the caller goes.
        let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        if tls.write_all(head).await.is_ok() && tls.write_all(b"data: hello\n\n").await.is_ok() {
            let _ = tls.flush().await;
            let mut rest = [0u8; 64];
            let _ = tokio::io::AsyncReadExt::read(&mut tls, &mut rest).await;
        }
        return;
    } else if path == "/routes/live" {
        // RFC 6455's server handshake, picking the first offered subprotocol, then an echo.
        let accept = derive_accept_key(request.header("sec-websocket-key").unwrap_or_default().as_bytes());
        let mut head = format!(
            "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {accept}\r\n"
        );
        if let Some(first) = request
            .header("sec-websocket-protocol")
            .and_then(|offered| offered.split(',').next().map(|p| p.trim().to_owned()))
        {
            head.push_str(&format!("sec-websocket-protocol: {first}\r\n"));
        }
        head.push_str("\r\n");
        if tls.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        let mut socket = tokio_tungstenite::WebSocketStream::from_raw_socket(tls, Role::Server, None).await;
        while let Some(Ok(message)) = socket.next().await {
            let Message::Text(text) = message else { continue };
            if socket
                .send(Message::text(format!("echo:{}", text.as_str())))
                .await
                .is_err()
            {
                break;
            }
        }
        return;
    } else if path.starts_with("/routes/") {
        let echo = json!({ "target": target, "body": String::from_utf8_lossy(&request.body) });
        http_answer(200, "application/json", echo.to_string().as_bytes())
    } else {
        http_answer(404, "application/json", b"{}")
    };
    let _ = tls.write_all(&raw).await;
    let _ = tls.shutdown().await;
}

/// The tenant admin's JSON:API calls through the edge.
struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Api {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .header("accept", "application/vnd.api+json");
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// `GET /api/me` until it answers `200`: metadata admission answers `503` until it is loaded.
    async fn ready(&self) {
        let started = Instant::now();
        loop {
            let (status, body) = self.call("GET", "/api/me", None).await;
            if status == 200 {
                return;
            }
            assert_eq!(status, 503, "{body}");
            assert!(started.elapsed() < WAIT, "metadata admission did not recover");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn created(&self, path: &str, body: Value) -> Value {
        let (status, body) = self.call("POST", path, Some(body)).await;
        assert_eq!(status, 201, "POST {path}: {body}");
        body
    }

    async fn platform_setting(&self, key: &str, value: Value) {
        self.created(
            "/api/admin/setting-values",
            json!({"data":{"type":"setting-values","attributes":{"scope":"platform","key":key,"value":value}}}),
        )
        .await;
    }

    /// Plans the install of stored version `version`, consents to the plan's digest, and waits
    /// until the install is `active` with every lifecycle notice delivered; the install's id.
    async fn install(&self, version: &str) -> String {
        let relationships = json!({ "moduleVersion": { "data": { "type": "module-versions", "id": version } } });
        let (status, plan) = self
            .call(
                "POST",
                "/api/tenant-module-plans",
                Some(
                    json!({"data":{"type":"tenant-module-plans","attributes":{"operation":"install"},
                    "relationships":relationships}}),
                ),
            )
            .await;
        assert_eq!(status, 200, "{plan}");
        assert_eq!(plan["data"]["attributes"]["blockers"], json!([]), "{plan}");
        let digest = plan["data"]["id"].as_str().unwrap();
        let applied = self
            .created(
                "/api/tenant-module-applies",
                json!({"data":{"type":"tenant-module-applies",
                    "attributes":{"operation":"install","planDigest":digest,"allowDestructive":false},
                    "relationships":relationships}}),
            )
            .await;
        let install = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let started = Instant::now();
        loop {
            let (status, read) = self.call("GET", &format!("/api/tenant-modules/{install}"), None).await;
            assert_eq!(status, 200, "{read}");
            let attributes = &read["data"]["attributes"];
            if attributes["status"] == "active" && attributes["deliveredSequence"] == attributes["noticeSequence"] {
                return install;
            }
            assert!(started.elapsed() < WAIT, "the install never settled: {read}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// C9, C10, C14, C19 in `kn serve`: the tenant admin installs a module whose package declares an
/// `http`, an `sse` and a `ws` route, all `required` with `API_ACCESS`; the admin's calls under
/// `/acme/modules/{moduleId}/…` pass the edge's derived route, reach core's route proxy and the
/// module at `{baseUrl}/routes{rest}` with the raw query and body, signed with the route and the
/// caller and without the user's token, and the module's answers reach the client: the JSON body,
/// the stream's first event, and the socket's echo, tunnelled through the edge's listener to a
/// module whose TLS offers `h2` and `http/1.1` (the handshake negotiates `http/1.1`).
#[sqlx::test(migrations = false)]
async fn a_module_route_through_the_edge_reaches_a_recording_module(pool: PgPoolOptions, connect: PgConnectOptions) {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _, http::HeaderValue};

    let ip = local_address();
    let (ca, acceptor) = module_tls(ip);
    let required = |key: &str, path: &str, methods: &[&str], kind: &str| {
        json!({ "key": key, "path": path, "methods": methods, "auth": "required",
                "permission": "API_ACCESS", "kind": kind })
    };
    let module = RoutesModule::start(
        ip,
        acceptor,
        json!([
            required("orders", "/orders/**", &["GET", "POST"], "http"),
            required("events", "/events", &["GET"], "sse"),
            required("live", "/live", &["GET"], "ws"),
        ]),
    )
    .await;
    let ca_file = std::env::temp_dir().join(format!("kn-modules-ca-{}.pem", Uuid::now_v7()));
    std::fs::write(&ca_file, ca).unwrap();

    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let claim = common::bootstrap_with_claim_link(&url, port);
    let extra = [("KN_TLS_EXTRA_CA_FILE", ca_file.display().to_string())];
    let serve = Serve::start_with_env(&url, &nats, port, port, "warn", &extra);
    common::wait_for("readiness", Duration::from_secs(90), || {
        common::status(port, "/actuator/health/readiness") == Some(200)
    });
    let client = Client::new(port);
    client.claim(&claim).await;
    let (access, user) = client.sign_in().await;
    let api = Api {
        http: reqwest::Client::builder().timeout(WAIT).build().unwrap(),
        base: format!("{}/{}", common::origin(port), common::SLUG),
        token: access.clone(),
    };
    api.ready().await;
    // The module's address is private: the operator lists it (spec p4/02 C11). The module
    // assertion's issuer is the platform's public origin.
    api.platform_setting(
        "net.egress.allowed-hosts",
        json!([SocketAddr::new(ip, module.port).to_string()]),
    )
    .await;
    api.platform_setting("platform.public-base-url", json!(common::origin(port)))
        .await;
    let stored = api
        .created(
            "/api/module-versions",
            json!({"data":{"type":"module-versions","attributes":{"url":module.manifest_url(ip)}}}),
        )
        .await;
    api.install(stored["data"]["id"].as_str().unwrap()).await;
    let prefix = format!("/{}/modules/{ROUTES_MODULE}", common::SLUG);

    // http: the query byte for byte, the body as sent, the module's JSON back to the client.
    let (status, got) = api
        .call("GET", &format!("/modules/{ROUTES_MODULE}/orders/42?q=a%20b&x=1"), None)
        .await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(got["target"], "/routes/orders/42?q=a%20b&x=1", "{got}");
    let posted = api
        .http
        .post(format!("{}{prefix}/orders", common::origin(port)))
        .bearer_auth(&access)
        .header("content-type", "application/json")
        .body(r#"{"qty":3}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(posted.status(), 200);
    let got: Value = serde_json::from_str(&posted.text().await.unwrap()).unwrap();
    assert_eq!(got, json!({ "target": "/routes/orders", "body": r#"{"qty":3}"# }));
    let calls = module.route_calls();
    let [get, post] = calls.as_slice() else {
        panic!("two route calls: {calls:?}")
    };
    assert!(get.head.starts_with("GET "), "{}", get.head);
    assert!(post.head.starts_with("POST "), "{}", post.head);
    assert_eq!(post.body, br#"{"qty":3}"#);
    let assertion = get.header("authorization").unwrap();
    let signed = claims(assertion.strip_prefix("Bearer ").unwrap());
    assert_eq!(signed["route"]["key"], "orders", "{signed}");
    assert_eq!(signed["caller"]["sub"], user["sub"], "{signed}");
    assert!(get.header("kn-access-token").is_some(), "the principal token");
    assert!(
        !get.head.contains(&access) && !post.head.contains(&access),
        "the user's token never reaches the module"
    );

    // sse: the first event reaches the client while the stream stays open.
    let streams = reqwest::Client::builder().build().unwrap();
    let mut events = tokio::time::timeout(
        WAIT,
        streams
            .get(format!("{}{prefix}/events", common::origin(port)))
            .bearer_auth(&access)
            .header("accept", "text/event-stream")
            .send(),
    )
    .await
    .expect("the stream's head within the wait")
    .unwrap();
    assert_eq!(events.status(), 200);
    assert_eq!(events.headers()["content-type"], "text/event-stream");
    let mut first = Vec::new();
    while !first.ends_with(b"\n\n") {
        let chunk = tokio::time::timeout(WAIT, events.chunk())
            .await
            .expect("the first event within the wait")
            .unwrap()
            .expect("the stream stays open");
        first.extend_from_slice(&chunk);
    }
    assert_eq!(first, b"data: hello\n\n");
    drop(events);

    // ws: the module's chosen subprotocol, then a message relayed both ways.
    let mut request = format!("ws://127.0.0.1:{port}{prefix}/live")
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {access}")).unwrap(),
    );
    headers.insert("sec-websocket-protocol", HeaderValue::from_static("echo.v1"));
    let (mut socket, response) = tokio::time::timeout(WAIT, tokio_tungstenite::connect_async(request))
        .await
        .expect("the handshake within the wait")
        .unwrap();
    assert_eq!(response.status(), 101);
    assert_eq!(response.headers()["sec-websocket-protocol"], "echo.v1");
    socket.send(Message::text("one")).await.unwrap();
    let echoed = loop {
        match tokio::time::timeout(WAIT, socket.next())
            .await
            .expect("the echo within the wait")
        {
            Some(Ok(Message::Text(text))) => break text.as_str().to_owned(),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            other => panic!("not a text message: {other:?}"),
        }
    };
    assert_eq!(echoed, "echo:one");
    let _ = socket.close(None).await;
    let shake = module
        .route_calls()
        .into_iter()
        .find(|seen| seen.target() == "/routes/live")
        .expect("the module's handshake");
    assert!(
        shake.header("kn-access-token").is_none(),
        "no principal token on a socket"
    );
    // The module offered `h2` first; the handshake's connection agreed on HTTP/1.1, the only
    // protocol it offered, and every other call offered none, so none of them spoke `h2`.
    assert_eq!(shake.alpn.as_deref(), Some(&b"http/1.1"[..]), "the socket's ALPN");
    let others: Vec<_> = module
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|seen| seen.target() != "/routes/live")
        .map(|seen| seen.alpn.clone())
        .collect();
    assert!(!others.is_empty() && others.iter().all(Option::is_none), "{others:?}");

    serve.stop();
    std::fs::remove_file(&ca_file).unwrap();
}

/// Kn-dev spec p5/17 C20, C32: kn-observability's routes reach it through the loopback listener,
/// its native address in `kn`, for the bootstrapped tenant with no install. With no backend URL
/// set, every read is `424 TELEMETRY_UNAVAILABLE` naming the backend, never an empty list (C17);
/// an anonymous caller is `401` at the edge.
#[sqlx::test(migrations = false)]
async fn observability_routes_answer_through_the_loopback_listener(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let claim = common::bootstrap_with_claim_link(&url, port);
    let serve = Serve::start_with_env(&url, &nats, port, port, "warn", &[]);
    common::wait_for("readiness", Duration::from_secs(90), || {
        common::status(port, "/actuator/health/readiness") == Some(200)
    });
    let client = Client::new(port);
    client.claim(&claim).await;
    let (access, _) = client.sign_in().await;
    let api = Api {
        http: reqwest::Client::builder().timeout(WAIT).build().unwrap(),
        base: format!("{}/{}", common::origin(port), common::SLUG),
        token: access,
    };
    api.ready().await;
    // The module-call issuer is the platform's public origin; kn-observability builds its
    // module on the first call after it is set, without a restart.
    api.platform_setting("platform.public-base-url", json!(common::origin(port)))
        .await;

    for (path, backend) in [
        ("/modules/kn-observability/requests", "traces"),
        ("/modules/kn-observability/logs", "logs"),
    ] {
        // The setting reaches the module through its ConfigChanged follower. Core may report
        // readiness as 503 directly, or wrap the module's 503 in its 502 MODULE_ERROR envelope.
        let mut answer = api.call("GET", path, None).await;
        for _ in 0..60 {
            let module_not_ready = answer.0 == 502
                && answer.1["errors"][0]["code"] == "MODULE_ERROR"
                && answer.1["errors"][0]["meta"]["status"] == 503;
            if answer.0 != 503 && !module_not_ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            answer = api.call("GET", path, None).await;
        }
        let (status, got) = answer;
        assert_eq!(status, 424, "{path}: {got}");
        assert_eq!(got["errors"][0]["code"], "TELEMETRY_UNAVAILABLE", "{path}: {got}");
        assert_eq!(got["errors"][0]["meta"]["backend"], backend, "{path}: {got}");
    }
    let anonymous = api
        .http
        .get(format!("{}/modules/kn-observability/requests", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
    drop(serve);
}

/// Kn-dev spec p5/14 C1, C2, C21: kn-mcp's distribution version is listed to the tenant, its
/// install is planned and applied as any version's, and an MCP `initialize` through the edge
/// reaches kn-mcp's route `mcp` at its native address on the loopback listener: one SSE event
/// holding the JSON-RPC result.
#[sqlx::test(migrations = false)]
async fn mcp_initialize_through_the_edge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    assert!(migrate(&url, &nats).status.success());
    let port = free_port();
    let claim = common::bootstrap_with_claim_link(&url, port);
    let serve = Serve::start_with_env(&url, &nats, port, port, "warn", &[]);
    common::wait_for("readiness", Duration::from_secs(90), || {
        common::status(port, "/actuator/health/readiness") == Some(200)
    });
    let client = Client::new(port);
    client.claim(&claim).await;
    let (access, _) = client.sign_in().await;
    let api = Api {
        http: reqwest::Client::builder().timeout(WAIT).build().unwrap(),
        base: format!("{}/{}", common::origin(port), common::SLUG),
        token: access,
    };
    api.ready().await;
    api.platform_setting("platform.public-base-url", json!(common::origin(port)))
        .await;

    let (status, versions) = api
        .call("GET", "/api/module-versions?filter%5BmoduleId%5D=kn-mcp", None)
        .await;
    assert_eq!(status, 200, "{versions}");
    let version = versions["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["attributes"]["moduleId"] == "kn-mcp")
        .unwrap_or_else(|| panic!("kn-mcp is not listed: {versions}"))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    api.install(&version).await;

    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"kn-test","version":"1"}}});
    let send = || {
        api.http
            .post(format!("{}/modules/kn-mcp", api.base))
            .bearer_auth(&api.token)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-11-25")
            .body(initialize.to_string())
            .send()
    };
    // The issuer reaches the module through its ConfigChanged follower: `503` until then.
    let mut answer = send().await.unwrap();
    let started = Instant::now();
    while answer.status() == 503 && started.elapsed() < WAIT {
        tokio::time::sleep(Duration::from_millis(250)).await;
        answer = send().await.unwrap();
    }
    assert_eq!(answer.status(), 200);
    assert!(
        answer
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream")),
        "{:?}",
        answer.headers()
    );
    let text = answer.text().await.unwrap();
    let data = text
        .lines()
        .find_map(|line| line.strip_prefix("data:"))
        .unwrap_or_else(|| panic!("no SSE data: {text}"));
    let message: Value = serde_json::from_str(data.trim()).unwrap();
    assert_eq!(message["id"], 1, "{message}");
    assert_eq!(message["result"]["protocolVersion"], "2025-11-25", "{message}");
    assert_eq!(message["result"]["serverInfo"]["name"], "kn-mcp", "{message}");

    let anonymous = api
        .http
        .post(format!("{}/modules/kn-mcp", api.base))
        .header("content-type", "application/json")
        .body(initialize.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
    drop(serve);
}
