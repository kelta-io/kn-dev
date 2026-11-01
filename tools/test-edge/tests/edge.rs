//! The test edge over real sockets: stub core and identity upstreams on loopback, the edge in
//! front, and every assertion the upstreams receive checked by kn-sdk-rust's real
//! `kn_service::assertion::Verifier`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize, PublicKeyComponents};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use http_body_util::{BodyExt as _, Full};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use kn_service::assertion::{Amr, Assertion, AssertionKeys, Verifier};
use p256::ecdsa::SigningKey;
use serde_json::{Value, json};
use test_edge::app::{Edge, serve};
use test_edge::config::{Config, InternalToken, Issuer, UpstreamBase};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

const TOKEN: &str = "test-internal-token-0123456789abcdef";
const ISSUER: &str = "http://localhost:8090/auth";
const ACME: Uuid = Uuid::from_u128(0x0190_f0c4_0000_7000_8000_0000_0000_0001);
const OTHER: Uuid = Uuid::from_u128(0x0190_f0c4_0000_7000_8000_0000_0000_0002);
const SLEEPY: Uuid = Uuid::from_u128(0x0190_f0c4_0000_7000_8000_0000_0000_0003);
const FRESH: Uuid = Uuid::from_u128(0x0190_f0c4_0000_7000_8000_0000_0000_0004);
const USER: Uuid = Uuid::from_u128(0x0190_f0c4_0000_7000_8000_0000_0000_0042);

// ---------------------------------------------------------------------------------------------
// Stub upstreams.

#[derive(Clone, Debug)]
struct Seen {
    method: Method,
    target: String,
    headers: HeaderMap,
}

#[derive(Default)]
struct StubState {
    seen: Mutex<Vec<Seen>>,
    tenants: Mutex<Value>,
    tenants_status: Mutex<Option<StatusCode>>,
    tenant_calls: AtomicUsize,
    jwks: Mutex<Value>,
    jwks_calls: AtomicUsize,
}

struct Stub {
    address: SocketAddr,
    state: Arc<StubState>,
}

impl Stub {
    fn seen(&self) -> Vec<Seen> {
        self.state.seen.lock().unwrap().clone()
    }

    fn set_tenants(&self, tenants: Value) {
        *self.state.tenants.lock().unwrap() = tenants;
    }

    fn set_jwks(&self, jwks: Value) {
        *self.state.jwks.lock().unwrap() = jwks;
    }
}

fn internal_caller(headers: &HeaderMap) -> bool {
    headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {TOKEN}"))
}

async fn tenants(State(state): State<Arc<StubState>>, headers: HeaderMap) -> Response {
    state.tenant_calls.fetch_add(1, Ordering::SeqCst);
    if !internal_caller(&headers) {
        return status_only(StatusCode::UNAUTHORIZED);
    }
    if let Some(status) = *state.tenants_status.lock().unwrap() {
        return status_only(status);
    }
    json_response(&state.tenants.lock().unwrap())
}

async fn jwks(State(state): State<Arc<StubState>>, headers: HeaderMap) -> Response {
    state.jwks_calls.fetch_add(1, Ordering::SeqCst);
    if !internal_caller(&headers) {
        return status_only(StatusCode::UNAUTHORIZED);
    }
    json_response(&state.jwks.lock().unwrap())
}

async fn record(State(state): State<Arc<StubState>>, request: Request) -> Response {
    let target = request.uri().path_and_query().unwrap().as_str().to_owned();
    state.seen.lock().unwrap().push(Seen {
        method: request.method().clone(),
        target: target.clone(),
        headers: request.headers().clone(),
    });
    if target.ends_with("/slow") {
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let mut response = Response::new(Body::from("upstream"));
    if target.ends_with("/redirect") {
        *response.status_mut() = StatusCode::FOUND;
        let headers = response.headers_mut();
        headers.insert(
            header::LOCATION,
            HeaderValue::from_static("https://app.example.test/cb?code=x&state=y"),
        );
        headers.append(
            header::SET_COOKIE,
            HeaderValue::from_static("first=1; Path=/; HttpOnly"),
        );
        headers.append(header::SET_COOKIE, HeaderValue::from_static("second=2; Path=/auth"));
    }
    response
}

fn status_only(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

fn json_response(value: &Value) -> Response {
    let mut response = Response::new(Body::from(value.to_string()));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

fn tenant_list() -> Value {
    json!({ "tenants": [
        { "id": ACME, "slug": "acme", "status": "ACTIVE", "edition": "FREE", "statusChangedAt": "2026-11-01T00:00:00Z" },
        { "id": OTHER, "slug": "other-co", "status": "ACTIVE", "edition": "FREE", "statusChangedAt": "2026-11-01T00:00:00Z" },
        { "id": SLEEPY, "slug": "sleepy", "status": "SUSPENDED", "edition": "FREE", "statusChangedAt": "2026-11-01T00:00:00Z" },
    ]})
}

async fn stub() -> Stub {
    let state = Arc::new(StubState::default());
    *state.tenants.lock().unwrap() = tenant_list();
    *state.jwks.lock().unwrap() = jwks_of(&[rsa(0)]);
    let router = Router::new()
        .route("/internal/tenants", get(tenants))
        .route("/internal/jwks", get(jwks))
        .fallback(record)
        .with_state(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Stub { address, state }
}

// ---------------------------------------------------------------------------------------------
// kn-identity's RSA keys and tokens.

struct Rsa {
    pair: KeyPair,
    kid: String,
}

/// Three 2048-bit test keys, generated once per test binary.
fn rsa(index: usize) -> &'static Rsa {
    static KEYS: OnceLock<Vec<Rsa>> = OnceLock::new();
    &KEYS.get_or_init(|| {
        (0..3)
            .map(|i| Rsa {
                pair: KeyPair::generate(KeySize::Rsa2048).unwrap(),
                kid: format!("test-rsa-{i}"),
            })
            .collect()
    })[index]
}

fn jwks_of(keys: &[&Rsa]) -> Value {
    let keys: Vec<Value> = keys
        .iter()
        .map(|key| {
            let public = PublicKeyComponents::<Vec<u8>>::from(key.pair.public_key());
            json!({
                "kty": "RSA", "kid": key.kid, "use": "sig", "alg": "RS256",
                "n": URL_SAFE_NO_PAD.encode(&public.n), "e": URL_SAFE_NO_PAD.encode(&public.e),
            })
        })
        .collect();
    json!({ "keys": keys })
}

fn now() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap()
}

fn jws(header: &Value, claims: &Value, key: &Rsa) -> String {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let mut signature = vec![0_u8; key.pair.public_modulus_len()];
    key.pair
        .sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            input.as_bytes(),
            &mut signature,
        )
        .unwrap();
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
}

fn access_header(key: &Rsa) -> Value {
    json!({ "kid": key.kid, "alg": "RS256", "typ": "at+jwt" })
}

/// An access token of acme as kn-identity issues it (spec p1/09a → Tokens).
fn access_claims() -> Value {
    let now = now();
    json!({
        "iss": format!("{ISSUER}/acme"),
        "sub": USER.to_string(),
        "aud": [format!("{ISSUER}/acme/api")],
        "client_id": "kelta-platform",
        "iat": now,
        "nbf": now,
        "exp": now + 3600,
        "jti": Uuid::now_v7().to_string(),
        "scope": ["openid", "profile", "email"],
        "email": "someone@example.test",
        "preferred_username": "someone@example.test",
        "tenant_id": ACME.to_string(),
        "profile_id": Uuid::now_v7().to_string(),
        "profile_name": "Standard",
        "user_type": "INTERNAL",
        "auth_method": "internal",
    })
}

fn access_token() -> String {
    jws(&access_header(rsa(0)), &access_claims(), rsa(0))
}

fn with(mut value: Value, key: &str, field: Value) -> Value {
    value.as_object_mut().unwrap().insert(key.to_owned(), field);
    value
}

fn without(mut value: Value, key: &str) -> Value {
    value.as_object_mut().unwrap().remove(key);
    value
}

// ---------------------------------------------------------------------------------------------
// The edge and its clients.

struct Stack {
    edge: SocketAddr,
    core: Stub,
    identity: Stub,
    public_key_pem: String,
}

async fn start(timeout: Duration, split: bool) -> Stack {
    let core = stub().await;
    let identity = if split {
        stub().await
    } else {
        Stub {
            address: core.address,
            state: Arc::clone(&core.state),
        }
    };
    let config = Config {
        issuer: Issuer::parse(ISSUER).unwrap(),
        core: UpstreamBase::parse(&format!("http://{}", core.address)).unwrap(),
        identity: UpstreamBase::parse(&format!("http://{}", identity.address)).unwrap(),
        internal_token: InternalToken::parse(TOKEN).unwrap(),
        signing_key: SigningKey::from_slice(&[5_u8; 32]).unwrap(),
        listen: "127.0.0.1:0".parse().unwrap(),
        upstream_timeout: timeout,
    };
    let edge = Arc::new(Edge::new(config));
    let public_key_pem = edge.signer().public_key_pem();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { serve(listener, edge, std::future::pending()).await.unwrap() });
    Stack {
        edge: address,
        core,
        identity,
        public_key_pem,
    }
}

async fn stack() -> Stack {
    start(Duration::from_secs(5), true).await
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

async fn send(stack: &Stack, method: Method, target: &str, headers: &[(&str, &str)]) -> Answer {
    let client: Client<HttpConnector, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let mut request = http::Request::new(Full::new(Bytes::new()));
    *request.method_mut() = method;
    *request.uri_mut() = format!("http://{}{target}", stack.edge).parse().unwrap();
    for (name, value) in headers {
        request.headers_mut().append(
            http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    let response = client.request(request).await.unwrap();
    let (head, body) = response.into_parts();
    Answer {
        status: head.status,
        headers: head.headers,
        body: body.collect().await.unwrap().to_bytes(),
    }
}

/// The status of a request sent byte for byte: no client normalizes the target.
async fn raw_status(stack: &Stack, method: &str, target: &str) -> u16 {
    let mut stream = TcpStream::connect(stack.edge).await.unwrap();
    let request = format!("{method} {target} HTTP/1.1\r\nHost: localhost:8090\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn verifier(stack: &Stack, audience: &str) -> Verifier {
    Verifier::new(
        AssertionKeys::from_pems([stack.public_key_pem.as_str()]).unwrap(),
        audience,
    )
}

/// The assertion of a request an upstream received, verified as that upstream would.
fn verify(stack: &Stack, seen: &Seen, audience: &str) -> Assertion {
    assert_eq!(seen.headers.get_all("kn-assertion").iter().count(), 1);
    verifier(stack, audience)
        .verify(&seen.headers, &seen.method, &seen.target.parse().unwrap())
        .unwrap()
}

fn error_code(answer: &Answer) -> String {
    let body: Value = serde_json::from_slice(&answer.body).unwrap();
    body["errors"][0]["code"].as_str().unwrap().to_owned()
}

// ---------------------------------------------------------------------------------------------
// Routing.

#[tokio::test]
async fn health_answers_200() {
    let stack = stack().await;
    let answer = send(&stack, Method::GET, "/healthz", &[]).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(stack.core.seen().is_empty());
}

#[tokio::test]
async fn identity_routes_lose_the_issuer_path_and_get_a_tid_only_assertion() {
    let stack = stack().await;
    for (method, target, forwarded) in [
        (
            Method::GET,
            "/auth/acme/.well-known/openid-configuration",
            "/acme/.well-known/openid-configuration",
        ),
        (
            Method::GET,
            "/auth/acme/oauth2/authorize?client_id=c&state=a%2Fb&scope=openid%20profile",
            "/acme/oauth2/authorize?client_id=c&state=a%2Fb&scope=openid%20profile",
        ),
        (Method::POST, "/auth/acme/oauth2/token", "/acme/oauth2/token"),
        (Method::GET, "/auth/acme/userinfo", "/acme/userinfo"),
    ] {
        let answer = send(
            &stack,
            method.clone(),
            target,
            &[
                ("authorization", "Basic Y2xpZW50OnNlY3JldA=="),
                ("cookie", "KN-SESSION=abc"),
            ],
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{target}");
        let seen = stack.identity.seen().pop().unwrap();
        assert_eq!((seen.method.clone(), seen.target.as_str()), (method, forwarded));
        let assertion = verify(&stack, &seen, "kn-identity");
        assert_eq!((assertion.tenant, assertion.subject, assertion.amr), (ACME, None, None));
        // Bound to its audience: core would refuse it.
        assert!(
            verifier(&stack, "kn-core")
                .verify(&seen.headers, &seen.method, &seen.target.parse().unwrap())
                .is_err()
        );
        // Public identity routes get the client's credentials unread (token endpoint, userinfo).
        assert_eq!(seen.headers["authorization"], "Basic Y2xpZW50OnNlY3JldA==");
        assert_eq!(seen.headers["cookie"], "KN-SESSION=abc");
    }
    assert!(stack.core.seen().is_empty());
}

#[tokio::test]
async fn rfc8414_metadata_url_goes_to_the_appended_form() {
    let stack = stack().await;
    let answer = send(
        &stack,
        Method::GET,
        "/.well-known/oauth-authorization-server/auth/acme",
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let seen = stack.identity.seen().pop().unwrap();
    assert_eq!(seen.target, "/acme/.well-known/oauth-authorization-server");
    assert_eq!(verify(&stack, &seen, "kn-identity").tenant, ACME);

    let answer = send(
        &stack,
        Method::POST,
        "/.well-known/oauth-authorization-server/auth/acme",
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(stack.identity.seen().len(), 1);
}

#[tokio::test]
async fn core_routes_keep_their_path_and_get_aud_kn_core() {
    let stack = stack().await;
    let target = "/acme/api/accounts?page%5Bsize%5D=10&filter[name]=a";
    let answer = send(&stack, Method::GET, target, &[("cookie", "KN-SESSION=abc")]).await;
    assert_eq!(answer.status, StatusCode::OK);
    let seen = stack.core.seen().pop().unwrap();
    assert_eq!(seen.target, target);
    let assertion = verify(&stack, &seen, "kn-core");
    assert_eq!((assertion.tenant, assertion.subject, assertion.amr), (ACME, None, None));
    // The identity cookies never reach core.
    assert!(seen.headers.get("cookie").is_none());
    assert!(stack.identity.seen().is_empty());
}

#[tokio::test]
async fn the_all_in_one_default_sends_both_to_one_upstream() {
    let stack = start(Duration::from_secs(5), false).await;
    send(&stack, Method::GET, "/auth/acme/oauth2/jwks", &[]).await;
    send(&stack, Method::GET, "/acme/api/me/identity", &[]).await;
    let seen = stack.core.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(verify(&stack, &seen[0], "kn-identity").tenant, ACME);
    assert_eq!(verify(&stack, &seen[1], "kn-core").tenant, ACME);
}

#[tokio::test]
async fn internal_and_its_disguises_are_404_and_never_forwarded() {
    let stack = stack().await;
    for target in [
        "/internal/tenants",
        "/internal/jwks",
        "/internal",
        "/INTERNAL/tenants",
        "/%69nternal/tenants",
        "/internal%2Ftenants",
        "/./internal/tenants",
        "/%2e/internal/tenants",
        "/acme/../internal/tenants",
        "/auth/../internal/tenants",
        "/auth/internal/jwks",
        "/auth/acme/internal/jwks",
        "/auth/acme/../../internal/jwks",
        "/auth/acme/%2e%2e/%2e%2e/internal/jwks",
        "/acme/internal/tenants",
        "/acme/api/../../internal/tenants",
        "/acme/api/%2E%2E/%2E%2E/internal/tenants",
        "//internal/tenants",
        "/acme/api\\..\\..\\internal",
        "/acme;/api/me/identity",
        "/actuator/health",
        "/auth/acme/actuator/info",
        "http://localhost:8090/internal/tenants",
    ] {
        assert_eq!(raw_status(&stack, "GET", target).await, 404, "{target}");
    }
    let forwarded = stack.core.seen().len() + stack.identity.seen().len();
    assert_eq!(forwarded, 0, "{:?}", stack.core.seen());
    assert_eq!(stack.identity.state.jwks_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unknown_or_not_routable_slugs_are_404_before_any_upstream_call() {
    let stack = stack().await;
    for target in [
        "/nobody/api/me/identity",
        "/sleepy/api/me/identity",
        "/auth/nobody/.well-known/openid-configuration",
        "/auth/sleepy/oauth2/authorize",
        "/.well-known/oauth-authorization-server/auth/nobody",
    ] {
        let answer = send(&stack, Method::GET, target, &[("authorization", "Bearer x.y.z")]).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{target}");
        assert_eq!(error_code(&answer), "TENANT_NOT_FOUND", "{target}");
    }
    assert!(stack.core.seen().is_empty());
    assert!(stack.identity.seen().is_empty());
    assert_eq!(stack.identity.state.jwks_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn every_other_path_is_404() {
    let stack = stack().await;
    for target in [
        "/",
        "/acme",
        "/acme/other",
        "/auth",
        "/auth/",
        "/robots.txt",
        "/.well-known/openid-configuration",
        "/api/me",
    ] {
        let answer = send(&stack, Method::GET, target, &[]).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{target}");
        assert_eq!(error_code(&answer), "NOT_FOUND", "{target}");
    }
    assert_eq!(raw_status(&stack, "TRACE", "/acme/api/me/identity").await, 405);
    assert!(stack.core.seen().is_empty());
    assert!(stack.identity.seen().is_empty());
}

#[tokio::test]
async fn a_tenant_created_a_moment_ago_resolves() {
    let stack = stack().await;
    let answer = send(&stack, Method::GET, "/fresh/api/me/identity", &[]).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let mut list = tenant_list();
    list["tenants"].as_array_mut().unwrap().push(json!({
        "id": FRESH, "slug": "fresh", "status": "ACTIVE", "edition": "FREE", "statusChangedAt": "2026-11-01T00:00:00Z"
    }));
    stack.core.set_tenants(list);
    let answer = send(&stack, Method::GET, "/fresh/api/me/identity", &[]).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(verify(&stack, &stack.core.seen()[0], "kn-core").tenant, FRESH);
}

#[tokio::test]
async fn an_unreadable_tenant_list_is_503() {
    let stack = stack().await;
    *stack.core.state.tenants_status.lock().unwrap() = Some(StatusCode::INTERNAL_SERVER_ERROR);
    let answer = send(&stack, Method::GET, "/acme/api/me/identity", &[]).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(stack.core.seen().is_empty());
}

// ---------------------------------------------------------------------------------------------
// Headers.

#[tokio::test]
async fn client_identity_and_hop_by_hop_headers_are_stripped() {
    let stack = stack().await;
    let user = USER.to_string();
    let other = OTHER.to_string();
    let forged = [
        ("kn-assertion", "forged"),
        ("kn-anything", "1"),
        ("x-user-id", user.as_str()),
        ("x-user-profile-id", "1"),
        ("x-tenant-id", other.as_str()),
        ("x-tenant-slug", "other-co"),
        ("x-forwarded-user", "admin"),
        ("x-forwarded-groups", "admins"),
        ("x-forwarded-roles", "admin"),
        ("x-kelta-user", "admin"),
        ("x-geo-country", "NL"),
        ("x-connected-app-id", "1"),
        ("x-cerbos-scope", "x"),
        ("x_user_id", "admin"),
        ("x-forwarded-for", "203.0.113.9"),
        ("x-forwarded-host", "evil.example"),
        ("x-forwarded-proto", "https"),
        ("x-real-ip", "203.0.113.9"),
        ("forwarded", "for=203.0.113.9"),
        ("x-request-id", "client-chosen"),
        ("x-original-url", "/internal/tenants"),
        ("x-rewrite-url", "/internal/tenants"),
        ("x-http-method-override", "DELETE"),
        ("true-client-ip", "203.0.113.9"),
        ("cf-connecting-ip", "203.0.113.9"),
        ("connection", "x-nominated"),
        ("x-nominated", "1"),
        ("accept", "application/vnd.api+json"),
    ];
    for target in ["/acme/api/me/identity", "/auth/acme/userinfo"] {
        let answer = send(&stack, Method::GET, target, &forged).await;
        assert_eq!(answer.status, StatusCode::OK, "{target}");
    }
    let mut seen = stack.core.seen();
    seen.extend(stack.identity.seen());
    assert_eq!(seen.len(), 2);
    for request in &seen {
        for (name, _) in &forged[..forged.len() - 1] {
            match *name {
                "kn-assertion" => assert_ne!(request.headers[*name], "forged"),
                "x-forwarded-for" => assert_eq!(request.headers[*name], "127.0.0.1"),
                "x-forwarded-host" => assert_eq!(request.headers[*name], stack.edge.to_string()),
                "x-forwarded-proto" => assert_eq!(request.headers[*name], "http"),
                "x-request-id" => assert_ne!(request.headers[*name], "client-chosen"),
                _ => assert!(
                    request.headers.get(*name).is_none(),
                    "{name} reached {}",
                    request.target
                ),
            }
        }
        assert_eq!(request.headers["accept"], "application/vnd.api+json");
        assert_eq!(request.headers["host"], stack.edge.to_string());
    }
}

#[tokio::test]
async fn redirects_are_not_followed_and_cookies_pass_back() {
    let stack = stack().await;
    let answer = send(&stack, Method::GET, "/auth/acme/redirect", &[]).await;
    assert_eq!(answer.status, StatusCode::FOUND);
    assert_eq!(
        answer.headers[header::LOCATION],
        "https://app.example.test/cb?code=x&state=y"
    );
    let cookies: Vec<&str> = answer
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    assert_eq!(cookies, vec!["first=1; Path=/; HttpOnly", "second=2; Path=/auth"]);
    assert_eq!(stack.identity.seen().len(), 1);
}

#[tokio::test]
async fn an_upstream_that_does_not_answer_in_time_is_504() {
    let stack = start(Duration::from_millis(500), true).await;
    let answer = send(&stack, Method::GET, "/acme/api/slow", &[]).await;
    assert_eq!(answer.status, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(error_code(&answer), "UPSTREAM_TIMEOUT");
}

// ---------------------------------------------------------------------------------------------
// Bearer verification.

#[tokio::test]
async fn a_valid_access_token_adds_sub_and_amr_for_core() {
    let stack = stack().await;
    let bearer = format!("Bearer {}", access_token());
    let answer = send(
        &stack,
        Method::POST,
        "/acme/api/accounts?x=1",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let seen = stack.core.seen().pop().unwrap();
    let assertion = verify(&stack, &seen, "kn-core");
    assert_eq!(
        (assertion.tenant, assertion.subject, assertion.amr),
        (ACME, Some(USER), Some(Amr::Oidc))
    );
    // Core authenticates by the assertion only.
    assert!(seen.headers.get("authorization").is_none());
    // `bearer` in any case (RFC 9110 §11.1).
    let lower = format!("bearer {}", access_token());
    let answer = send(
        &stack,
        Method::GET,
        "/acme/api/me/identity",
        &[("authorization", &lower)],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn claim_link_mint_needs_a_verified_caller() {
    let stack = stack().await;
    let answer = send(&stack, Method::POST, "/auth/acme/claim-links", &[]).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers[header::WWW_AUTHENTICATE], "Bearer");
    let answer = send(
        &stack,
        Method::POST,
        "/auth/acme/claim-links",
        &[("authorization", "Basic YTpi")],
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    let answer = send(
        &stack,
        Method::POST,
        "/auth/acme/claim-links",
        &[("authorization", "Bearer not.a.token")],
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        answer.headers[header::WWW_AUTHENTICATE],
        "Bearer error=\"invalid_token\""
    );
    assert!(stack.identity.seen().is_empty());

    let bearer = format!("Bearer {}", access_token());
    let answer = send(
        &stack,
        Method::POST,
        "/auth/acme/claim-links",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let seen = stack.identity.seen().pop().unwrap();
    assert_eq!(seen.target, "/acme/claim-links");
    let assertion = verify(&stack, &seen, "kn-identity");
    assert_eq!(
        (assertion.tenant, assertion.subject, assertion.amr),
        (ACME, Some(USER), Some(Amr::Oidc))
    );
}

#[tokio::test]
async fn a_core_request_with_another_scheme_is_401() {
    let stack = stack().await;
    let answer = send(
        &stack,
        Method::GET,
        "/acme/api/me/identity",
        &[("authorization", "Basic YTpi")],
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers[header::WWW_AUTHENTICATE], "Bearer");
    assert!(stack.core.seen().is_empty());
}

#[tokio::test]
async fn bad_tokens_are_401_invalid_token_and_never_forwarded() {
    let stack = stack().await;
    let key = rsa(0);
    let now = now();
    let id_token_header = json!({ "kid": key.kid, "alg": "RS256" });
    let mut hs256 = jws(
        &json!({ "kid": key.kid, "alg": "HS256", "typ": "at+jwt" }),
        &access_claims(),
        key,
    );
    hs256.truncate(hs256.rfind('.').unwrap());
    hs256.push_str(".c2lnbmF0dXJl");
    let alg_none = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(json!({ "kid": key.kid, "alg": "none", "typ": "at+jwt" }).to_string()),
        URL_SAFE_NO_PAD.encode(access_claims().to_string())
    );
    let tampered = {
        let good = access_token();
        let parts: Vec<&str> = good.split('.').collect();
        let claims = with(access_claims(), "sub", json!(Uuid::now_v7().to_string()));
        format!(
            "{}.{}.{}",
            parts[0],
            URL_SAFE_NO_PAD.encode(claims.to_string()),
            parts[2]
        )
    };
    let cases: Vec<(&str, String)> = vec![
        ("an ID token (no typ)", jws(&id_token_header, &access_claims(), key)),
        (
            "typ JWT",
            jws(
                &json!({ "kid": key.kid, "alg": "RS256", "typ": "JWT" }),
                &access_claims(),
                key,
            ),
        ),
        ("alg none", alg_none),
        ("HS256", hs256),
        (
            "unknown kid",
            jws(
                &json!({ "kid": "nobody", "alg": "RS256", "typ": "at+jwt" }),
                &access_claims(),
                key,
            ),
        ),
        (
            "signed by a key not in the set",
            jws(&access_header(rsa(2)), &access_claims(), rsa(2)),
        ),
        (
            "kid of one key, signature of another",
            jws(&access_header(key), &access_claims(), rsa(1)),
        ),
        ("tampered claims", tampered),
        (
            "crit",
            jws(
                &json!({ "kid": key.kid, "alg": "RS256", "typ": "at+jwt", "crit": ["exp"] }),
                &access_claims(),
                key,
            ),
        ),
        (
            "wrong iss",
            jws(
                &access_header(key),
                &with(access_claims(), "iss", json!(format!("{ISSUER}/other-co"))),
                key,
            ),
        ),
        (
            "other tenant's tenant_id",
            jws(
                &access_header(key),
                &with(access_claims(), "tenant_id", json!(OTHER.to_string())),
                key,
            ),
        ),
        (
            "wrong aud",
            jws(
                &access_header(key),
                &with(access_claims(), "aud", json!([format!("{ISSUER}/acme/userinfo")])),
                key,
            ),
        ),
        (
            "other tenant's aud",
            jws(
                &access_header(key),
                &with(access_claims(), "aud", json!(format!("{ISSUER}/other-co/api"))),
                key,
            ),
        ),
        (
            "no aud",
            jws(&access_header(key), &without(access_claims(), "aud"), key),
        ),
        (
            "expired",
            jws(
                &access_header(key),
                &with(
                    with(access_claims(), "iat", json!(now - 7200)),
                    "exp",
                    json!(now - 3600),
                ),
                key,
            ),
        ),
        (
            "lifetime over 86400 s",
            jws(
                &access_header(key),
                &with(
                    with(access_claims(), "iat", json!(now - 10)),
                    "exp",
                    json!(now - 10 + 86_401),
                ),
                key,
            ),
        ),
        (
            "no iat",
            jws(&access_header(key), &without(access_claims(), "iat"), key),
        ),
        (
            "issued in the future",
            jws(
                &access_header(key),
                &with(access_claims(), "iat", json!(now + 600)),
                key,
            ),
        ),
        (
            "not yet valid",
            jws(
                &access_header(key),
                &with(access_claims(), "nbf", json!(now + 600)),
                key,
            ),
        ),
        (
            "sub not a UUID",
            jws(
                &access_header(key),
                &with(access_claims(), "sub", json!("someone")),
                key,
            ),
        ),
        (
            "refresh token",
            jws(
                &access_header(key),
                &with(access_claims(), "token_type", json!("refresh")),
                key,
            ),
        ),
        (
            "no auth_method",
            jws(&access_header(key), &without(access_claims(), "auth_method"), key),
        ),
        ("not a JWS", "abc".to_owned()),
    ];
    for (case, token) in &cases {
        for target in ["/acme/api/me/identity", "/auth/acme/claim-links"] {
            let method = if target.ends_with("claim-links") {
                Method::POST
            } else {
                Method::GET
            };
            let answer = send(&stack, method, target, &[("authorization", &format!("Bearer {token}"))]).await;
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{case} on {target}");
            assert_eq!(
                answer.headers[header::WWW_AUTHENTICATE],
                "Bearer error=\"invalid_token\"",
                "{case} on {target}"
            );
        }
    }
    assert!(stack.core.seen().is_empty());
    assert!(stack.identity.seen().is_empty());

    // The same token passes on its own tenant only: other-co's URL refuses acme's token.
    let bearer = format!("Bearer {}", access_token());
    let answer = send(
        &stack,
        Method::GET,
        "/other-co/api/me/identity",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_unknown_kid_refetches_the_key_set_once() {
    let stack = stack().await;
    let calls = || stack.identity.state.jwks_calls.load(Ordering::SeqCst);
    let first = format!("Bearer {}", access_token());
    assert_eq!(
        send(
            &stack,
            Method::GET,
            "/acme/api/me/identity",
            &[("authorization", &first)]
        )
        .await
        .status,
        StatusCode::OK
    );
    assert_eq!(
        send(
            &stack,
            Method::GET,
            "/acme/api/me/identity",
            &[("authorization", &first)]
        )
        .await
        .status,
        StatusCode::OK
    );
    assert_eq!(calls(), 1);

    // Rotation: kn-identity publishes a second key; the edge learns it at the first token
    // signed with it.
    stack.identity.set_jwks(jwks_of(&[rsa(0), rsa(1)]));
    let rotated = format!("Bearer {}", jws(&access_header(rsa(1)), &access_claims(), rsa(1)));
    assert_eq!(
        send(
            &stack,
            Method::GET,
            "/acme/api/me/identity",
            &[("authorization", &rotated)]
        )
        .await
        .status,
        StatusCode::OK
    );
    assert_eq!(calls(), 2);

    // A kid the set still lacks: one refetch, then 401.
    let stranger = format!("Bearer {}", jws(&access_header(rsa(2)), &access_claims(), rsa(2)));
    assert_eq!(
        send(
            &stack,
            Method::GET,
            "/acme/api/me/identity",
            &[("authorization", &stranger)]
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(calls(), 3);
}
