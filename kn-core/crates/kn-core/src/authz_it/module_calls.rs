//! Signed module calls (kn-dev spec p4/02 C8, C11, C12), against a recording HTTPS module on the
//! test-only `localhost` certificate and a stand-in of kn-identity's grant route.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use core_modules::call::{Body, CallClient, CallError, CallKind, Install, ModuleRequest, NeverLocal};
use core_modules::keys;
use core_modules::ring::Purpose;
use core_modules::signing::Rings;
use core_modules::token::{Metrics, TokenClient};
use futures::future::BoxFuture;
use http::Method;
use kn_config::Secret;
use kn_db::Db;
use kn_db::testing::TestDatabase;
use kn_egress::{Egress, EgressError, Limits, Lookup, Roots};
use kn_settings::testing::StaticLayers;
use kn_settings::{PlatformValue, Scope, Settings};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tracing_subscriber::layer::SubscriberExt as _;
use uuid::Uuid;

use super::vault::Lines;
use crate::testing::{self, TEST_CA};

/// The internal token the identity stand-in expects.
pub(super) const INTERNAL_TOKEN: &str = "module-calls-test-internal-token-0123456789";

/// The platform's public origin in these tests.
pub(super) const PUBLIC_BASE: &str = "https://platform.example.test";

/// The issuer base the grant's `aud` is built from.
pub(super) const ISSUER_BASE: &str = "https://auth.example.test";

/// One request a stand-in received: its head (request line and headers) and body.
#[derive(Clone, Debug)]
pub(super) struct Seen {
    pub(super) head: String,
    pub(super) body: Vec<u8>,
}

impl Seen {
    /// The header `name`'s value (names compared lower case).
    pub(super) fn header(&self, name: &str) -> Option<String> {
        self.head.split("\r\n").skip(1).find_map(|line| {
            let (n, v) = line.split_once(':')?;
            n.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    }

    /// Every header name, lower case.
    pub(super) fn names(&self) -> Vec<String> {
        self.head
            .split("\r\n")
            .skip(1)
            .filter_map(|line| line.split_once(':').map(|(n, _)| n.trim().to_ascii_lowercase()))
            .collect()
    }

    /// The request target of the request line.
    pub(super) fn target(&self) -> String {
        self.head.split(' ').nth(1).unwrap_or_default().to_owned()
    }
}

/// What a stand-in answers.
#[derive(Clone, Debug)]
pub(super) struct Answer {
    pub(super) status: u16,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: String,
    pub(super) delay: Duration,
}

impl Answer {
    pub(super) fn ok(body: &str) -> Self {
        Self {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.to_owned(),
            delay: Duration::ZERO,
        }
    }

    fn render(&self) -> String {
        let mut out = format!(
            "HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n",
            self.status,
            self.body.len()
        );
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.push_str(&self.body);
        out
    }
}

/// A stand-in server: every request is recorded, every answer is `answer`'s current value.
#[derive(Clone)]
pub(super) struct StandIn {
    pub(super) port: u16,
    pub(super) seen: Arc<Mutex<Vec<Seen>>>,
    pub(super) answer: Arc<Mutex<Answer>>,
    /// Takes over the connection of each request it claims (kn-dev spec p4/06's route calls: a
    /// stream, a socket, a raw answer), after the request is recorded.
    pub(super) script: Arc<Mutex<Option<Script>>>,
    /// Picks the answer of each request it claims, after the request is recorded; `None` (or no
    /// responder) leaves it to [`StandIn::answer`]. Kn-dev spec p5/01: the identity stand-in
    /// answers a delegation grant with a delegated token.
    pub(super) respond: Arc<Mutex<Option<Respond>>>,
}

/// A request's answer, picked by the request: `None` leaves it to [`StandIn::answer`].
pub(super) type Respond = Arc<dyn Fn(&Seen) -> Option<Answer> + Send + Sync>;

/// The module's TLS connection, as a script gets it.
pub(super) type ModuleStream = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;

/// A scripted answer: `None` leaves the request to [`StandIn::answer`].
pub(super) type Script = Arc<dyn Fn(&Seen) -> Option<Scripted> + Send + Sync>;

/// What a script does with a claimed connection.
pub(super) type Scripted = Box<dyn FnOnce(ModuleStream) -> BoxFuture<'static, ()> + Send>;

impl StandIn {
    pub(super) fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub(super) fn answer(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }
}

async fn read_request<S: AsyncReadExt + Unpin>(stream: &mut S) -> Option<Seen> {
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
    let length: usize = head
        .split("\r\n")
        .find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .unwrap_or(0);
    let mut body = read[end..].to_vec();
    while body.len() < length {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    Some(Seen { head, body })
}

/// A recording HTTPS module on `127.0.0.1` with the test-only `localhost` certificate.
pub(super) async fn https_module(answer: Answer) -> StandIn {
    https_module_on(IpAddr::V4(Ipv4Addr::LOCALHOST), answer).await
}

/// A recording HTTPS module on `ip` with the test-only `localhost` certificate.
pub(super) async fn https_module_on(ip: IpAddr, answer: Answer) -> StandIn {
    let acceptor = testing::localhost_acceptor();
    let listener = TcpListener::bind((ip, 0)).await.unwrap();
    let stand_in = StandIn {
        port: listener.local_addr().unwrap().port(),
        seen: Arc::default(),
        answer: Arc::new(Mutex::new(answer)),
        script: Arc::default(),
        respond: Arc::default(),
    };
    let serving = stand_in.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, serving) = (acceptor.clone(), serving.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Some(seen) = read_request(&mut tls).await else {
                    return;
                };
                let scripted = serving.script.lock().unwrap().as_ref().and_then(|script| script(&seen));
                serving.seen.lock().unwrap().push(seen);
                if let Some(scripted) = scripted {
                    scripted(tls).await;
                    return;
                }
                let answer = serving.answer.lock().unwrap().clone();
                tokio::time::sleep(answer.delay).await;
                let _ = tls.write_all(answer.render().as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    stand_in
}

/// A plain-HTTP stand-in of kn-identity's internal listener on `127.0.0.1`.
pub(super) async fn identity(answer: Answer) -> StandIn {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stand_in = StandIn {
        port: listener.local_addr().unwrap().port(),
        seen: Arc::default(),
        answer: Arc::new(Mutex::new(answer)),
        script: Arc::default(),
        respond: Arc::default(),
    };
    let serving = stand_in.clone();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let serving = serving.clone();
            tokio::spawn(async move {
                let Some(seen) = read_request(&mut tcp).await else {
                    return;
                };
                let picked = serving
                    .respond
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|respond| respond(&seen));
                serving.seen.lock().unwrap().push(seen);
                let answer = picked.unwrap_or_else(|| serving.answer.lock().unwrap().clone());
                tokio::time::sleep(answer.delay).await;
                let _ = tcp.write_all(answer.render().as_bytes()).await;
                let _ = tcp.shutdown().await;
            });
        }
    });
    stand_in
}

/// A token answer of kn-identity's grant route.
pub(super) fn token_answer(token: &str, expires_in: u64) -> Answer {
    Answer::ok(&json!({"access_token": token, "token_type": "Bearer", "expires_in": expires_in}).to_string())
}

/// Every name resolves to `127.0.0.1`.
#[derive(Clone, Copy)]
pub(super) struct Loopback;

impl Lookup for Loopback {
    fn lookup(&self, _host: String, _port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        Box::pin(async { Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]) })
    }
}

/// Every name resolves to `ip`.
#[derive(Clone, Copy)]
struct Resolves(IpAddr);

impl Lookup for Resolves {
    fn lookup(&self, _host: String, _port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        let ip = self.0;
        Box::pin(async move { Ok(vec![ip]) })
    }
}

pub(super) struct Fixture {
    pub(super) _tdb: TestDatabase,
    pub(super) db: Db,
    pub(super) rings: Rings,
    pub(super) source: Arc<StaticLayers>,
    pub(super) settings: Settings,
    pub(super) identity: StandIn,
    pub(super) tokens: TokenClient,
}

pub(super) fn value(key: &str, value: Value) -> PlatformValue {
    PlatformValue {
        scope: Scope::Platform,
        tier_id: None,
        key: key.into(),
        value,
    }
}

impl Fixture {
    /// A migrated database with both rings filled and loaded, settings with `values`, and an
    /// identity stand-in answering a 900 s token.
    pub(super) async fn new(pool: PgPoolOptions, connect: PgConnectOptions, values: Vec<PlatformValue>) -> Self {
        let tdb = testing::migrated(pool, connect).await;
        let db = tdb.db();
        let field_keys = testing::test_field_keys_on(&db);
        testing::warm_platform(&field_keys).await;
        let mut tx = db.begin_platform("test: module rings").await.unwrap();
        for purpose in Purpose::ALL {
            keys::fill(&mut tx, &field_keys, purpose).await.unwrap();
        }
        tx.commit().await.unwrap();
        let rings = Rings::new(db.clone(), field_keys);
        rings.load().await.unwrap();
        let mut layers = core_settings::definitions::fallback_registry().to_layers(&[]);
        layers
            .values
            .push(value(core_modules::call::PUBLIC_BASE_URL, json!(PUBLIC_BASE)));
        layers.values.extend(values);
        let source = Arc::new(StaticLayers::new(layers));
        let settings = Settings::new(source.clone(), core_settings::definitions::fallback_registry());
        settings.load().await.unwrap();
        let identity = identity(token_answer("principal-token-canary-1", 900)).await;
        let tokens = TokenClient::new(
            &url::Url::parse(&format!("http://127.0.0.1:{}", identity.port)).unwrap(),
            Secret::new(INTERNAL_TOKEN.to_owned()),
            ISSUER_BASE,
            rings.clone(),
            settings.clone(),
            Metrics::global(),
        )
        .unwrap();
        tokens.follow();
        Self {
            _tdb: tdb,
            db,
            rings,
            source,
            settings,
            identity,
            tokens,
        }
    }

    /// A call client whose names all resolve to `127.0.0.1`, as the recording module needs.
    pub(super) fn calls(&self) -> CallClient {
        self.calls_with(
            Egress::new(&Roots::with_extra_pem(TEST_CA).unwrap())
                .unwrap()
                .with_lookup(Loopback),
        )
    }

    pub(super) fn calls_with(&self, egress: Egress) -> CallClient {
        CallClient::new(
            Arc::new(egress),
            self.rings.clone(),
            self.tokens.clone(),
            self.settings.clone(),
        )
    }

    /// Sets the platform value of `key`, delivered as the config handler receives it (rule 3).
    pub(super) async fn set(&self, key: &str, set: Value) {
        self.source.update_platform(|layers| {
            layers.values.retain(|v| v.key != key);
            layers.values.push(value(key, set));
        });
        self.settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
    }

    /// Allows `localhost:<port>` (the recording module) through the egress policy.
    pub(super) async fn allow(&self, port: u16) {
        self.set("net.egress.allowed-hosts", json!([format!("localhost:{port}")]))
            .await;
    }
}

pub(super) fn limits() -> Limits {
    Limits {
        connect: Duration::from_secs(5),
        total: Duration::from_secs(10),
        max_body: 64 * 1024,
    }
}

pub(super) fn install(base_url: &str) -> Install<'_> {
    Install {
        id: Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0001),
        principal: Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0002),
        tenant_id: Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0003),
        tenant_slug: "t1",
        base_url,
    }
}

pub(super) fn action<'a>(kind: CallKind) -> ModuleRequest<'a> {
    ModuleRequest {
        kind,
        method: Method::POST,
        path: "/actions/send",
        query: Some("b=2&a=1"),
        body: Some(Body {
            content_type: "application/json",
            bytes: Bytes::from_static(br#"{"to":"x"}"#),
        }),
        idempotency_key: Some("019a7a10-0000-7000-8000-0000000005a1"),
        caller: None,
        traceparent: Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"),
    }
}

/// The claims of a call's assertion, after checking its signature against the `module-call`
/// ring's published keys.
pub(super) fn verified_claims(rings: &Rings, purpose: Purpose, bearer: &str) -> Value {
    let jws = bearer.strip_prefix("Bearer ").unwrap_or(bearer);
    let decoded = kn_jose::jws::decode(jws, 16_384).unwrap();
    let kid = decoded.header["kid"].as_str().unwrap();
    let ring = rings.ring(purpose).unwrap();
    let key = ring.keys().get(kid).unwrap();
    assert!(decoded.verifies_with(key), "the signature verifies");
    Value::Object(decoded.claims)
}

/// C11: a call carries its assertion, the principal token, its content type, idempotency key and
/// trace context, and nothing that identifies the platform or a user otherwise.
#[sqlx::test(migrations = false)]
async fn a_call_carries_only_its_assertion_token_and_trace(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}/example/api", module.port);
    let response = f
        .calls()
        .send(&install(&base), action(CallKind::Action), limits())
        .await
        .unwrap();
    assert_eq!(response.status.as_u16(), 200);
    let [seen] = module.requests().try_into().unwrap();
    let allowed = [
        "host",
        "authorization",
        "kn-access-token",
        "content-type",
        "content-length",
        "idempotency-key",
        "traceparent",
        "accept",
    ];
    for name in seen.names() {
        assert!(allowed.contains(&name.as_str()), "unexpected header {name}");
    }
    assert!(
        !seen.head.contains(INTERNAL_TOKEN),
        "the internal token left the platform"
    );
    assert_eq!(
        seen.header("kn-access-token").as_deref(),
        Some("principal-token-canary-1")
    );
    assert_eq!(seen.target(), "/example/api/actions/send?b=2&a=1");
    let claims = verified_claims(&f.rings, Purpose::ModuleCall, &seen.header("authorization").unwrap());
    assert_eq!(claims["iss"], format!("{PUBLIC_BASE}/api/modules"));
    assert_eq!(claims["aud"], base);
    assert_eq!(claims["htm"], "POST");
    assert_eq!(claims["htu"], format!("{base}/actions/send?b=2&a=1"));
    assert_eq!(claims["body_sha256"], kn_jose::sha256_b64url(&seen.body));
    assert_eq!(claims["hct"], "application/json");
    assert_eq!(claims["idk"], "019a7a10-0000-7000-8000-0000000005a1");
    assert_eq!(claims["ath"], kn_jose::sha256_b64url("principal-token-canary-1"));
    assert_eq!(claims["tenant_slug"], "t1");
    assert_eq!(claims["kpv"], 2);
    let lifetime = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
    assert_eq!(lifetime, 30);
}

/// C11: a module's redirect is answered back to the caller, never followed.
#[sqlx::test(migrations = false)]
async fn no_redirect_is_followed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let elsewhere = https_module(Answer::ok("{}")).await;
    let mut redirect = Answer::ok("");
    redirect.status = 302;
    redirect.headers = vec![("location".into(), format!("https://localhost:{}/x", elsewhere.port))];
    let module = https_module(redirect).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}", module.port);
    let response = f
        .calls()
        .send(&install(&base), action(CallKind::Action), limits())
        .await
        .unwrap();
    assert_eq!(response.status.as_u16(), 302);
    assert!(elsewhere.requests().is_empty());
}

/// C11: neither the assertion nor the token reaches a log line or a span.
#[sqlx::test(migrations = false)]
async fn headers_are_redacted_in_logs_and_spans(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}", module.port);
    let lines = Lines::default();
    let subscriber = tracing_subscriber::registry().with(lines.clone());
    let calls = f.calls();
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        calls
            .send(&install(&base), action(CallKind::Action), limits())
            .await
            .unwrap();
    }
    let [seen] = module.requests().try_into().unwrap();
    let assertion = seen.header("authorization").unwrap();
    let assertion = assertion.strip_prefix("Bearer ").unwrap();
    for line in lines.0.lock().unwrap().iter() {
        assert!(!line.contains("principal-token-canary-1"), "{line}");
        assert!(!line.contains(assertion), "{line}");
        assert!(!line.contains(INTERNAL_TOKEN), "{line}");
    }
}

/// C11: only calls that may use the API carry (and mint) the principal token.
#[sqlx::test(migrations = false)]
async fn the_token_goes_only_on_calls_that_may_use_the_api(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}", module.port);
    let calls = f.calls();
    for kind in [CallKind::Health, CallKind::Disabled, CallKind::Uninstalled] {
        calls.send(&install(&base), action(kind), limits()).await.unwrap();
    }
    assert!(
        f.identity.requests().is_empty(),
        "no token was minted for a call that cannot use it"
    );
    for seen in module.requests() {
        assert_eq!(seen.header("kn-access-token"), None);
        let claims = verified_claims(&f.rings, Purpose::ModuleCall, &seen.header("authorization").unwrap());
        assert!(claims.get("ath").is_none());
    }
    for kind in CallKind::ALL.into_iter().filter(|k| k.uses_api()) {
        calls.send(&install(&base), action(kind), limits()).await.unwrap();
    }
    let with: Vec<Seen> = module.requests().into_iter().skip(3).collect();
    assert_eq!(with.len(), 8);
    assert!(with.iter().all(|s| s.header("kn-access-token").is_some()));
}

/// C11: every call goes through the egress policy: an unlisted port is refused.
#[sqlx::test(migrations = false)]
async fn every_call_goes_through_egress(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    let base = format!("https://localhost:{}", module.port);
    let error = f
        .calls()
        .send(&install(&base), action(CallKind::Health), limits())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "DESTINATION_BLOCKED");
    assert!(module.requests().is_empty());
}

/// C11: a registered module's host that resolves to loopback or link-local is never reached, even
/// when `net.egress.allowed-hosts` lists it; an unlisted private address is blocked by the policy.
#[sqlx::test(migrations = false)]
async fn a_registered_module_resolving_to_a_denied_address_is_blocked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}", module.port);
    let roots = Roots::with_extra_pem(TEST_CA).unwrap();
    for ip in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        "::1".parse().unwrap(),
        "fe80::1".parse().unwrap(),
    ] {
        let calls = f.calls_with(Egress::new(&roots).unwrap().with_lookup(NeverLocal(Resolves(ip))));
        let error = calls
            .send(&install(&base), action(CallKind::Health), limits())
            .await
            .unwrap_err();
        assert_eq!(error, CallError::Egress(EgressError::Unreachable), "{ip}");
    }
    assert!(
        module.requests().is_empty(),
        "a listed host resolving to loopback was reached"
    );
    let unlisted = "https://modules.example.test";
    let calls = f.calls_with(
        Egress::new(&roots)
            .unwrap()
            .with_lookup(NeverLocal(Resolves(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))))),
    );
    let error = calls
        .send(&install(unlisted), action(CallKind::Health), limits())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "DESTINATION_BLOCKED");
}

/// C12: a retry is a new call with a new assertion and a new `jti`.
#[sqlx::test(migrations = false)]
async fn a_retry_signs_a_new_assertion(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}", module.port);
    let calls = f.calls();
    for _ in 0..2 {
        calls
            .send(&install(&base), action(CallKind::Action), limits())
            .await
            .unwrap();
    }
    let [first, second] = module.requests().try_into().unwrap();
    let (a, b) = (
        first.header("authorization").unwrap(),
        second.header("authorization").unwrap(),
    );
    assert_ne!(a, b);
    let jti = |s: &str| verified_claims(&f.rings, Purpose::ModuleCall, s)["jti"].clone();
    assert_ne!(jti(&a), jti(&b));
    // The retried operation is recognized by its key.
    assert_eq!(first.header("idempotency-key"), second.header("idempotency-key"));
}

/// C8: while `platform.public-base-url` is blank, every module call fails before it is sent.
#[sqlx::test(migrations = false)]
async fn a_blank_public_base_url_fails_with_module_signing_unavailable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    f.set(core_modules::call::PUBLIC_BASE_URL, json!("")).await;
    let base = format!("https://localhost:{}", module.port);
    let error = f
        .calls()
        .send(&install(&base), action(CallKind::Action), limits())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "MODULE_SIGNING_UNAVAILABLE");
    assert!(module.requests().is_empty());
    assert!(f.identity.requests().is_empty());
    drop(f.db);
}
