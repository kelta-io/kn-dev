//! kn-dev spec p4/02 C19 to C21 and C25: the service-token grant through the internal router. The
//! refusals before the mint run on a lazy pool, so a case that reached the database would answer
//! `503`; the mint's cases run on a migrated database (`crate::it::stack`).
//!
//! kn-core v0.51.0's `platform_user` has no `SERVICE` user type yet, so a principal's row is an
//! `INTERNAL` user; the stub core answers it as the `SERVICE` principal the grant reads.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use axum::http::{Request, StatusCode};
use jiff::Timestamp;
use kn_jose::call::{CallClaims, CallSubject, OutgoingCall};
use kn_jose::grant::GRANT_TYP;
use kn_jose::jws::SigningKey;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt as _;

use super::*;
use crate::it::{CLIENT, SLUG, Stack, stack_with};
use crate::keys::Typ;
use crate::settings::{CORE_KEYS_MIN_REFRESH, SERVICE_TOKEN_TTL};
use crate::sweeps::{self, Cutoff};
use crate::testing::{Harness, INTERNAL_TOKEN, ISSUER_BASE, ManualClock, harness, harness_with, lazy_db};

/// A change to a grant request's claims, one refusal case.
type ClaimsChange = Box<dyn Fn(&mut GrantClaims)>;
/// A change to core's principal, one refusal case.
type PrincipalChange = Box<dyn Fn(&mut Principal)>;
/// A grant row: `client_id`, `session_sid`, `code_hash`, `scope`, live, `expires_at` and
/// `refresh_expires_at` (µs).
type GrantRow = (
    String,
    Option<Uuid>,
    Option<Vec<u8>>,
    Vec<String>,
    bool,
    i64,
    Option<i64>,
);

/// One answer of the internal router.
#[derive(Debug)]
struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

impl Answer {
    fn access_token(&self) -> &str {
        self.body["access_token"].as_str().unwrap()
    }
}

async fn send(state: &AppState, token: Option<&str>, content_type: Option<&str>, body: impl Into<Body>) -> Answer {
    let mut request = Request::post(TOKEN_PATH);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let response = crate::internal::router(state.clone())
        .oneshot(request.body(body.into()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    Answer {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

fn form_of(pairs: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// The grant request `assertion`, as core sends it.
async fn request(state: &AppState, assertion: &str) -> Answer {
    send(
        state,
        Some(INTERNAL_TOKEN),
        Some(FORM),
        form_of(&[("grant_type", JWT_BEARER), ("assertion", assertion)]),
    )
    .await
}

/// An RFC 6749 §5.2 refusal: the code alone, `no-store`.
#[track_caller]
fn assert_refused(answer: &Answer, code: &str, case: &str) {
    let status = if code == "invalid_client" {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::BAD_REQUEST
    };
    assert_eq!(answer.status, status, "{case}: {:?}", answer.body);
    assert_eq!(answer.body, json!({ "error": code }), "{case}");
    assert_eq!(answer.headers[header::CACHE_CONTROL], "no-store", "{case}");
}

#[track_caller]
fn assert_unavailable(answer: &Answer, case: &str) {
    assert_eq!(
        answer.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{case}: {:?}",
        answer.body
    );
    assert_eq!(answer.body, json!({ "error": "temporarily_unavailable" }), "{case}");
    assert_eq!(answer.headers[header::RETRY_AFTER], "1", "{case}");
}

/// Core's side: its `principal-grant` key, and the principal it asks a token for.
struct Grantor {
    key: SigningKey,
    tenant: Uuid,
    principal: Uuid,
    audience: String,
    clock: Arc<ManualClock>,
}

impl Grantor {
    fn new(h: &Harness, tenant: Uuid, slug: &str, principal: Uuid) -> Self {
        let (key, _) = SigningKey::generate().unwrap();
        h.core.serve_grant_keys(&[&key]);
        h.core.put_service(tenant, principal);
        Self {
            key,
            tenant,
            principal,
            audience: format!("{ISSUER_BASE}/{slug}"),
            clock: h.clock.clone(),
        }
    }

    /// Fresh claims on kn-identity's clock, with a new `jti`.
    fn claims(&self) -> GrantClaims {
        GrantClaims::new(
            &self.principal.to_string(),
            &self.tenant.to_string(),
            &self.audience,
            self.now(),
            Uuid::new_v4().to_string(),
        )
    }

    fn now(&self) -> i64 {
        crate::util::Clock::now(self.clock.as_ref()).as_second()
    }

    fn assertion(&self) -> String {
        self.claims().sign(&self.key).unwrap()
    }
}

/// A harness on a lazy pool with the tenant `t1` and one service principal.
async fn lazy() -> (Harness, Grantor) {
    lazy_with(Vec::new()).await
}

async fn lazy_with(values: Vec<(&str, Value)>) -> (Harness, Grantor) {
    let h = if values.is_empty() {
        harness(lazy_db()).await
    } else {
        harness_with(lazy_db(), values, false).await
    };
    let tenant = h.tenant("t1").await;
    let g = Grantor::new(&h, tenant, "t1", Uuid::now_v7());
    (h, g)
}

/// A migrated database with one service principal of the stack's tenant.
async fn db(pool: PgPoolOptions, connect: PgConnectOptions, values: Vec<(&str, Value)>) -> (Stack, Grantor) {
    let s = stack_with(pool, connect, values, false).await;
    let user = s
        .user(&format!("principal-{}@example.test", Uuid::now_v7().simple()))
        .await;
    let g = Grantor::new(&s.h, s.tenant, SLUG, user.user_id);
    (s, g)
}

/// A compact JWS of `header` and `claims` signed by `key` as given: the header checks' cases.
fn raw(key: &SigningKey, header: &Value, claims: &Value) -> String {
    let input = format!(
        "{}.{}",
        kn_jose::b64url(serde_json::to_vec(header).unwrap()),
        kn_jose::b64url(serde_json::to_vec(claims).unwrap())
    );
    let signature = key.sign_bytes(input.as_bytes()).unwrap();
    format!("{input}.{}", kn_jose::b64url(signature))
}

fn token_claims(h: &Harness, answer: &Answer) -> Value {
    h.state.keys.verify(Typ::AccessToken, answer.access_token()).unwrap()
}

fn jti_of(claims: &Value) -> Uuid {
    Uuid::parse_str(claims["jti"].as_str().unwrap()).unwrap()
}

fn marker(jti: Uuid) -> String {
    format!("$KV.KN_REVOCATIONS.j.{jti}")
}

/// `(id, revoked, revoke_reason)` of the principal's grants, oldest first.
async fn grants(s: &Stack, user: Uuid) -> Vec<(Uuid, bool, Option<String>)> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_as(
        "SELECT id, revoked_at IS NOT NULL, revoke_reason FROM identity.grant \
         WHERE user_id = $1 ORDER BY created_at, id",
    )
    .bind(user)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// `(generation, access_jti, assertion_jti, created_at µs)` of a grant's tokens.
async fn tokens(s: &Stack, grant: Uuid) -> Vec<(i32, Uuid, Option<Uuid>, i64)> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_as(
        "SELECT generation, access_jti, assertion_jti, (extract(epoch FROM created_at) * 1000000)::bigint \
         FROM identity.grant_token WHERE grant_id = $1 ORDER BY generation",
    )
    .bind(grant)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

async fn token_count(s: &Stack) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM identity.grant_token")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Waits until a transaction of this test database holds an advisory lock.
async fn wait_for_lock_holder(s: &Stack) {
    let mut admin = s.tdb.admin().await;
    let deadline = Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let held: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND granted \
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        if held > 0 {
            return;
        }
        assert!(Instant::now() < deadline, "no advisory lock was taken");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// C19, C20 (1): only a caller with `KN_INTERNAL_TOKEN`; the token is checked before anything is
/// read, and the public listener has no such route.
#[tokio::test]
async fn needs_the_internal_token() {
    let (h, g) = lazy().await;
    let body = form_of(&[("grant_type", JWT_BEARER), ("assertion", &g.assertion())]);
    let short = &INTERNAL_TOKEN[1..];
    for token in [None, Some("wrong-token-0123456789abcdefghijkl"), Some(short)] {
        let answer = send(&h.state, token, Some(FORM), body.clone()).await;
        assert_refused(&answer, "invalid_client", &format!("{token:?}"));
        assert_eq!(answer.headers[header::WWW_AUTHENTICATE], "Bearer");
    }
    // Basic credentials are not the internal token.
    let request = Request::post(TOKEN_PATH)
        .header(header::AUTHORIZATION, format!("Basic {INTERNAL_TOKEN}"))
        .header(header::CONTENT_TYPE, FORM)
        .body(Body::from(body))
        .unwrap();
    let response = crate::internal::router(h.state.clone()).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(h.core.grant_key_fetches(), 0, "no key was read for an unknown caller");
    assert!(
        crate::routes::route_table().iter().all(|e| e.path != TOKEN_PATH),
        "the public listener has no grant route"
    );
}

/// C19, C20 (2): exactly `grant_type` and `assertion`, once each, as a form; anything else is
/// `invalid_request` before any key is read.
#[tokio::test]
async fn refuses_scope_and_unknown_parameters() {
    let (h, g) = lazy().await;
    let assertion = g.assertion();
    let a = assertion.as_str();
    let forms: [(&str, Vec<(&str, &str)>); 11] = [
        (
            "scope",
            vec![("grant_type", JWT_BEARER), ("assertion", a), ("scope", "openid")],
        ),
        (
            "empty scope",
            vec![("grant_type", JWT_BEARER), ("assertion", a), ("scope", "")],
        ),
        (
            "client_id",
            vec![
                ("grant_type", JWT_BEARER),
                ("assertion", a),
                ("client_id", "kn-module-host"),
            ],
        ),
        (
            "audience",
            vec![("grant_type", JWT_BEARER), ("assertion", a), ("audience", "x")],
        ),
        (
            "two assertions",
            vec![("grant_type", JWT_BEARER), ("assertion", a), ("assertion", a)],
        ),
        (
            "two grant types",
            vec![("grant_type", JWT_BEARER), ("grant_type", JWT_BEARER), ("assertion", a)],
        ),
        ("no grant type", vec![("assertion", a)]),
        ("no assertion", vec![("grant_type", JWT_BEARER)]),
        ("empty assertion", vec![("grant_type", JWT_BEARER), ("assertion", "")]),
        (
            "another grant type",
            vec![("grant_type", "client_credentials"), ("assertion", a)],
        ),
        (
            "the code grant",
            vec![("grant_type", "authorization_code"), ("assertion", a)],
        ),
    ];
    for (case, pairs) in forms {
        let answer = send(&h.state, Some(INTERNAL_TOKEN), Some(FORM), form_of(&pairs)).await;
        assert_refused(&answer, "invalid_request", case);
    }
    let body = form_of(&[("grant_type", JWT_BEARER), ("assertion", a)]);
    for (case, content_type) in [
        ("json", Some("application/json")),
        ("no content type", None),
        ("multipart", Some("multipart/form-data")),
    ] {
        let answer = send(&h.state, Some(INTERNAL_TOKEN), content_type, body.clone()).await;
        assert_refused(&answer, "invalid_request", case);
    }
    let answer = send(&h.state, Some(INTERNAL_TOKEN), Some(FORM), vec![0xff_u8, 0xfe, 0x3d]).await;
    assert_refused(&answer, "invalid_request", "not UTF-8");
    let large = format!("grant_type={JWT_BEARER}&assertion={}", "a".repeat(MAX_FORM_BYTES));
    let answer = send(&h.state, Some(INTERNAL_TOKEN), Some(FORM), large).await;
    assert_refused(&answer, "invalid_request", "over the cap");
    assert_eq!(h.core.grant_key_fetches(), 0, "no key was read for a bad form");
    // A charset parameter is still the form; this one passes (2) and reaches the mint.
    let answer = send(
        &h.state,
        Some(INTERNAL_TOKEN),
        Some("application/x-www-form-urlencoded; charset=UTF-8"),
        body,
    )
    .await;
    assert_unavailable(&answer, "the lazy pool: the form passed");
}

/// C20 (3) to (7): `typ`, `alg` and `crit` before any key lookup; an unknown `kid`; the signature;
/// `iss`; `aud`; the time window; claims that are not the contract's. Each is `invalid_grant`.
#[tokio::test]
async fn refuses_wrong_typ_alg_crit_iss_aud_lifetime_and_skew() {
    let (h, g) = lazy().await;
    let kid = g.key.kid().to_owned();
    let claims = serde_json::to_value(g.claims()).unwrap();
    let headers = [
        ("typ JWT", json!({ "alg": "ES256", "kid": kid, "typ": "JWT" })),
        ("typ at+jwt", json!({ "alg": "ES256", "kid": kid, "typ": "at+jwt" })),
        ("no typ", json!({ "alg": "ES256", "kid": kid })),
        ("alg RS256", json!({ "alg": "RS256", "kid": kid, "typ": GRANT_TYP })),
        ("alg HS256", json!({ "alg": "HS256", "kid": kid, "typ": GRANT_TYP })),
        ("alg none", json!({ "alg": "none", "kid": kid, "typ": GRANT_TYP })),
        (
            "crit",
            json!({ "alg": "ES256", "kid": kid, "typ": GRANT_TYP, "crit": ["exp"], "exp": 1 }),
        ),
        ("no kid", json!({ "alg": "ES256", "typ": GRANT_TYP })),
    ];
    for (case, header) in &headers {
        assert_refused(
            &request(&h.state, &raw(&g.key, header, &claims)).await,
            "invalid_grant",
            case,
        );
    }
    assert_eq!(
        h.core.grant_key_fetches(),
        0,
        "the header is refused before any key lookup"
    );

    let (stranger, _) = SigningKey::generate().unwrap();
    assert_refused(
        &request(&h.state, &g.claims().sign(&stranger).unwrap()).await,
        "invalid_grant",
        "a kid core does not list",
    );
    // A valid signature over other claims.
    let signed = g.assertion();
    let mut parts: Vec<String> = signed.split('.').map(str::to_owned).collect();
    let mut other = g.claims();
    other.sub = Uuid::now_v7().to_string();
    parts[1] = kn_jose::b64url(serde_json::to_vec(&other).unwrap());
    assert_refused(&request(&h.state, &parts.join(".")).await, "invalid_grant", "signature");
    assert_refused(&request(&h.state, "a.b.c").await, "invalid_grant", "not a JWS");

    let now = g.now();
    let variants: Vec<(&str, ClaimsChange)> = vec![
        ("iss", Box::new(|c| c.iss = "kn-edge".to_owned())),
        (
            "aud of another base",
            Box::new(|c| c.aud = "https://auth.example.org/t1".to_owned()),
        ),
        (
            "aud of an unknown slug",
            Box::new(|c| c.aud = format!("{ISSUER_BASE}/t9")),
        ),
        ("aud with a slash", Box::new(|c| c.aud = format!("{ISSUER_BASE}/t1/"))),
        ("aud of the base alone", Box::new(|c| c.aud = ISSUER_BASE.to_owned())),
        ("aud of the API", Box::new(|c| c.aud = format!("{ISSUER_BASE}/t1/api"))),
        ("aud in capitals", Box::new(|c| c.aud = format!("{ISSUER_BASE}/T1"))),
        ("lifetime 61", Box::new(move |c| c.exp = now + 61)),
        (
            "iat 6 s ahead",
            Box::new(move |c| {
                c.iat = now + 6;
                c.exp = now + 36;
            }),
        ),
        (
            "expired",
            Box::new(move |c| {
                c.iat = now - 40;
                c.exp = now - 10;
            }),
        ),
        (
            "exp now",
            Box::new(move |c| {
                c.iat = now - 30;
                c.exp = now;
            }),
        ),
        (
            "exp before iat",
            Box::new(move |c| {
                c.iat = now;
                c.exp = now - 1;
            }),
        ),
        ("sub not a uuid", Box::new(|c| c.sub = "principal".to_owned())),
        ("jti not a uuid", Box::new(|c| c.jti = "one".to_owned())),
    ];
    for (case, change) in variants {
        let mut claims = g.claims();
        change(&mut claims);
        assert_refused(
            &request(&h.state, &claims.sign(&g.key).unwrap()).await,
            "invalid_grant",
            case,
        );
    }
    // Claims that are not the contract's: an extra member, a missing one.
    let header = json!({ "alg": "ES256", "kid": kid, "typ": GRANT_TYP });
    let mut extra = serde_json::to_value(g.claims()).unwrap();
    extra["scope"] = json!("records:read");
    assert_refused(
        &request(&h.state, &raw(&g.key, &header, &extra)).await,
        "invalid_grant",
        "extra claim",
    );
    let mut missing = serde_json::to_value(g.claims()).unwrap();
    missing.as_object_mut().unwrap().remove("jti");
    assert_refused(
        &request(&h.state, &raw(&g.key, &header, &missing)).await,
        "invalid_grant",
        "no jti",
    );
    // The control: the same key and claims pass every check before the mint.
    assert_unavailable(
        &request(&h.state, &g.assertion()).await,
        "the lazy pool: the grant passed",
    );
}

/// C1, C20 (3), (4): a `module-call` assertion is never a grant request, whoever signed it, and a
/// `module-call` key is not one of core's `principal-grant` keys.
#[tokio::test]
async fn refuses_a_module_call_assertion() {
    let (h, g) = lazy().await;
    let (call_key, _) = SigningKey::generate().unwrap();
    let call = OutgoingCall {
        method: "POST",
        base_url: "https://module.example.test",
        path: "/hooks/records",
        query: None,
        body: b"{}",
        content_type: Some("application/json"),
        idempotency_key: None,
        access_token: None,
        principal_token: None,
    };
    let tenant = g.tenant.to_string();
    let install = Uuid::now_v7().to_string();
    let subject = || CallSubject {
        issuer: "https://app.example.test/api/modules",
        install_id: &install,
        tenant_id: &tenant,
        tenant_slug: "t1",
        caller: None,
        route: None,
    };
    let call_claims = CallClaims::bind(subject(), &call, g.now(), 30, Uuid::new_v4().to_string());
    assert_refused(
        &request(&h.state, &call_claims.sign(&call_key).unwrap()).await,
        "invalid_grant",
        "a module-call key and typ",
    );
    assert_refused(
        &request(&h.state, &call_claims.sign(&g.key).unwrap()).await,
        "invalid_grant",
        "the module-call typ under a grant key",
    );
    assert_refused(
        &request(&h.state, &g.key.sign(GRANT_TYP, &call_claims).unwrap()).await,
        "invalid_grant",
        "a call's claims under the grant typ",
    );
    assert_refused(
        &request(&h.state, &g.claims().sign(&call_key).unwrap()).await,
        "invalid_grant",
        "a grant request under a module-call key",
    );
}

/// C20 (10): the unique `assertion_jti` refuses a replay, the same request or a new one with an
/// old `jti`.
#[sqlx::test(migrations = false)]
async fn refuses_a_replayed_jti(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let claims = g.claims();
    let assertion = claims.sign(&g.key).unwrap();
    let first = request(&s.h.state, &assertion).await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    assert_refused(
        &request(&s.h.state, &assertion).await,
        "invalid_grant",
        "the same request",
    );
    let mut again = g.claims();
    again.jti.clone_from(&claims.jti);
    again.iat -= 1;
    again.exp -= 1;
    assert_refused(
        &request(&s.h.state, &again.sign(&g.key).unwrap()).await,
        "invalid_grant",
        "a new request with the same jti",
    );
    assert_eq!(token_count(&s).await, 1);
    let fresh = request(&s.h.state, &g.assertion()).await;
    assert_eq!(fresh.status, StatusCode::OK, "{:?}", fresh.body);
    assert_eq!(token_count(&s).await, 2);
}

/// C20 (9): core's principal must be a `SERVICE` user, `ACTIVE` and not retired; an unknown one is
/// refused too. None of them reaches the mint.
#[tokio::test]
async fn refuses_an_inactive_retired_or_non_service_principal() {
    let (h, g) = lazy().await;
    let cases: [(&str, PrincipalChange); 5] = [
        ("inactive", Box::new(|p| p.status = "INACTIVE".to_owned())),
        ("locked", Box::new(|p| p.status = "LOCKED".to_owned())),
        ("retired", Box::new(|p| p.retired_at = Some(Timestamp::now()))),
        ("internal", Box::new(|p| p.user_type = "INTERNAL".to_owned())),
        ("portal", Box::new(|p| p.user_type = "PORTAL".to_owned())),
    ];
    for (case, change) in cases {
        h.core.put_service(g.tenant, g.principal);
        h.core.change_principal(g.tenant, g.principal, change);
        assert_refused(&request(&h.state, &g.assertion()).await, "invalid_grant", case);
    }
    h.core.remove_principal(g.tenant, g.principal);
    assert_refused(&request(&h.state, &g.assertion()).await, "invalid_grant", "unknown");
    // A service principal of another tenant is not this tenant's.
    let other = h.tenant("t2").await;
    h.core.put_service(other, g.principal);
    assert_refused(
        &request(&h.state, &g.assertion()).await,
        "invalid_grant",
        "another tenant's",
    );
    h.core.put_service(g.tenant, g.principal);
    assert_unavailable(
        &request(&h.state, &g.assertion()).await,
        "the lazy pool: an active service",
    );
}

/// C20 (8): the tenant of `aud` must be `ACTIVE`, and `tenant_id` must name it.
#[tokio::test]
async fn refuses_a_tenant_id_that_is_not_the_tenant_of_aud() {
    let (h, g) = lazy().await;
    let other = h.tenant("t2").await;
    h.core.put_service(other, g.principal);
    let mut claims = g.claims();
    claims.tenant_id = other.to_string();
    assert_refused(
        &request(&h.state, &claims.sign(&g.key).unwrap()).await,
        "invalid_grant",
        "tenant_id of another tenant",
    );
    let mut claims = g.claims();
    claims.tenant_id = "t1".to_owned();
    assert_refused(
        &request(&h.state, &claims.sign(&g.key).unwrap()).await,
        "invalid_grant",
        "tenant_id not an id",
    );
    // The other tenant's own request passes (8).
    let mut claims = g.claims();
    claims.tenant_id = other.to_string();
    claims.aud = format!("{ISSUER_BASE}/t2");
    assert_unavailable(
        &request(&h.state, &claims.sign(&g.key).unwrap()).await,
        "the lazy pool: t2's grant passed",
    );
    // A tenant that is not ACTIVE.
    h.core.set_status(g.tenant, "SUSPENDED");
    h.state
        .tenants
        .apply(&kn_nats::testing::reloaded_delivery())
        .await
        .unwrap();
    assert_refused(
        &request(&h.state, &g.assertion()).await,
        "invalid_grant",
        "a suspended tenant",
    );
}

/// C20 (10), C24, both orders. A mint that waits for a revoke reads the principal `INACTIVE` and
/// mints nothing; a revoke that waits for a mint finds its token and writes its marker.
#[sqlx::test(migrations = false)]
async fn a_mint_racing_a_suspend_never_outlives_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let tenant = s.tenant_id();
    let first = request(&s.h.state, &g.assertion()).await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let first_jti = jti_of(&token_claims(&s.h, &first));

    // Order A: the suspend's revoke holds the user lock; the mint passed (9) and waits.
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(tenant), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, g.principal).await.unwrap();
    let mint = {
        let (state, assertion) = (s.h.state.clone(), g.assertion());
        tokio::spawn(async move { request(&state, &assertion).await })
    };
    s.wait_for_lock_waiters(1).await;
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "INACTIVE".to_owned());
    let mut revocations = Revocations::new();
    revocations
        .revoke(&s.h.state.outbox, &mut tx, &lock, Selector::User, Reason::UserInactive)
        .await
        .unwrap();
    revocations.commit(&s.h.state.outbox, tx).await.unwrap();
    let answer = mint.await.unwrap();
    assert_refused(&answer, "invalid_grant", "a mint that waited for a revoke");
    assert_eq!(token_count(&s).await, 1, "it minted nothing");
    assert_eq!(s.live_grants(g.principal).await, 0);
    assert!(s.marker_subjects().await.contains(&marker(first_jti)));

    // Order B: the mint holds the user lock (each principal read takes 500 ms); the revoke waits.
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "ACTIVE".to_owned());
    s.h.core.track_principal_reads(500);
    let mint = {
        let (state, assertion) = (s.h.state.clone(), g.assertion());
        tokio::spawn(async move { request(&state, &assertion).await })
    };
    wait_for_lock_holder(&s).await;
    let revoke = {
        let state = s.h.state.clone();
        let principal = g.principal;
        tokio::spawn(async move {
            sweeps::end_user(&state, tenant, principal, Cutoff::All, Reason::UserInactive, false).await
        })
    };
    s.wait_for_lock_waiters(1).await;
    let answer = mint.await.unwrap();
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "INACTIVE".to_owned());
    let ended = revoke.await.unwrap().unwrap();
    s.h.core.track_principal_reads(0);
    assert_eq!(
        answer.status,
        StatusCode::OK,
        "a mint that held the lock: {:?}",
        answer.body
    );
    assert_eq!(ended.grants, 1, "the revoke found the mint's grant");
    let jti = jti_of(&token_claims(&s.h, &answer));
    assert!(
        s.marker_subjects().await.contains(&marker(jti)),
        "the revoke that waited wrote the new token's marker"
    );
    assert_eq!(s.live_grants(g.principal).await, 0);
}

/// C14, C24 (M6): core's `kn.inval.principal.<id>` for a suspended service principal (a row with
/// no email) runs the user rule, which revokes the `kn-module-host` grant (`user-inactive`) and
/// writes a marker for every live token; the next mint is refused.
#[sqlx::test(migrations = false)]
async fn user_inactive_consumer_revokes_a_service_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let mut jtis = Vec::new();
    for _ in 0..2 {
        let answer = request(&s.h.state, &g.assertion()).await;
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        jtis.push(jti_of(&token_claims(&s.h, &answer)));
    }
    assert_eq!(s.live_grants(g.principal).await, 1, "one grant per principal");
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "INACTIVE".to_owned());
    let event = serde_json::json!({
        "eventId": Uuid::now_v7(),
        "eventType": "kn.cache.invalidated",
        "tenantId": s.tenant,
        "correlationId": null,
        "userId": null,
        "timestamp": Timestamp::now().to_string(),
        "payload": { "cache": "principal", "key": g.principal.to_string() },
    });
    let handled = sweeps::on_principal_event(
        &s.h.state,
        &format!("kn.inval.principal.{}", g.principal),
        Some(&s.tenant.to_string()),
        None,
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(handled, sweeps::Handled::Done);
    assert_eq!(s.live_grants(g.principal).await, 0);
    assert_eq!(s.revoke_reasons(g.principal).await, ["user-inactive"]);
    let markers = s.marker_subjects().await;
    for jti in jtis {
        assert!(markers.contains(&marker(jti)), "a marker for {jti}");
    }
    let answer = request(&s.h.state, &g.assertion()).await;
    assert_refused(&answer, "invalid_grant", "a suspended principal");
}

/// C20 (10): `iat` and the rows' `created_at` are the database clock after the lock, never the
/// service's clock, and not before the principal's `statusChangedAt` (the edge's rule).
#[sqlx::test(migrations = false)]
async fn iat_is_the_databases_clock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    // A resume just now: `statusChangedAt` is now.
    s.h.core.change_principal(s.tenant, g.principal, |_| {});
    let real = Timestamp::now();
    s.h.clock.set(real + std::time::Duration::from_secs(20));
    let answer = request(&s.h.state, &g.assertion()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let claims = token_claims(&s.h, &answer);
    let iat = claims["iat"].as_i64().unwrap();
    let grant = grants(&s, g.principal).await[0].0;
    let rows = tokens(&s, grant).await;
    assert_eq!(iat, rows[0].3.div_euclid(1_000_000), "iat is the row's created_at");
    let mut admin = s.tdb.admin().await;
    let grant_created: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM created_at) * 1000000)::bigint FROM identity.grant WHERE id = $1",
    )
    .bind(grant)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        grant_created, rows[0].3,
        "the first mint made the grant at the same instant"
    );
    let service_now = crate::util::Clock::now(s.h.clock.as_ref());
    assert_ne!(iat, service_now.as_second(), "not the service's clock");
    assert!((iat - real.as_second()).abs() <= 5, "{iat} {real}");
    let principal = s.h.core.principal_of(s.tenant, g.principal);
    assert!(
        iat >= principal.status_changed_at.as_second(),
        "never before statusChangedAt"
    );
    assert_eq!(claims["nbf"], claims["iat"]);
}

/// C20 (4): an unknown `kid` starts one refresh, single-flight; within the minimum interval another
/// unknown `kid` starts none.
#[sqlx::test(migrations = false)]
async fn unknown_kid_refreshes_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, vec![(CORE_KEYS_MIN_REFRESH, json!(3600))]).await;
    let first = request(&s.h.state, &g.assertion()).await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    assert_eq!(s.h.core.grant_key_fetches(), 1, "the first lookup loaded the keys");
    // Core rotated before its ConfigChanged arrived: the new key signs at once.
    let (next, _) = SigningKey::generate().unwrap();
    s.h.core.serve_grant_keys(&[&g.key, &next]);
    let answers = futures::future::join_all((0..6).map(|_| {
        let assertion = g.claims().sign(&next).unwrap();
        let state = s.h.state.clone();
        async move { request(&state, &assertion).await }
    }))
    .await;
    for answer in &answers {
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    }
    assert_eq!(s.h.core.grant_key_fetches(), 2, "one refresh for the crowd");
    // A kid core never listed: within the minimum interval, no refresh at all.
    let (stranger, _) = SigningKey::generate().unwrap();
    let answers = futures::future::join_all((0..6).map(|_| {
        let assertion = g.claims().sign(&stranger).unwrap();
        let state = s.h.state.clone();
        async move { request(&state, &assertion).await }
    }))
    .await;
    for answer in &answers {
        assert_refused(answer, "invalid_grant", "an unknown kid");
    }
    assert_eq!(s.h.core.grant_key_fetches(), 2, "at most once per minimum interval");
}

/// C20 (4): while the last refresh failed, an unknown `kid` answers `503`; a known key still
/// verifies; once core answers again (after the minimum interval) the `kid` is refused as unknown.
#[tokio::test]
async fn failed_refresh_is_temporarily_unavailable() {
    let (h, g) = lazy_with(vec![(CORE_KEYS_MIN_REFRESH, json!(1))]).await;
    h.core.fail_grant_keys(true);
    assert_unavailable(&request(&h.state, &g.assertion()).await, "nothing loaded");
    assert_unavailable(&request(&h.state, &g.assertion()).await, "within the minimum interval");
    assert_eq!(h.core.grant_key_fetches(), 1);
    h.core.fail_grant_keys(false);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (stranger, _) = SigningKey::generate().unwrap();
    assert_refused(
        &request(&h.state, &g.claims().sign(&stranger).unwrap()).await,
        "invalid_grant",
        "core answers again: an unknown kid",
    );
    h.core.fail_grant_keys(true);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (other, _) = SigningKey::generate().unwrap();
    assert_unavailable(
        &request(&h.state, &g.claims().sign(&other).unwrap()).await,
        "the refresh for an unknown kid failed",
    );
    let intervals = crate::core_keys::intervals(&h.state.settings.platform());
    assert!(
        matches!(
            h.state.core_keys.key(g.key.kid(), intervals).await,
            kn_jose::KeyLookup::Found(_)
        ),
        "a known key is kept"
    );
}

/// C20 (9), (10): a core lookup failure is `503`, not a refusal; so is the database.
#[tokio::test]
async fn core_lookup_failure_is_503() {
    let (h, g) = lazy().await;
    h.core.fail_principal(g.principal);
    assert_unavailable(&request(&h.state, &g.assertion()).await, "the principal read");
    let (h, g) = lazy().await;
    h.core.set_failing(true);
    assert_unavailable(&request(&h.state, &g.assertion()).await, "core down");
    h.core.set_failing(false);
    assert_unavailable(&request(&h.state, &g.assertion()).await, "the database (a lazy pool)");
}

/// C21: the principal token is the ordinary `at+jwt` with the service's claims and no others.
#[sqlx::test(migrations = false)]
async fn claims(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, vec![(SERVICE_TOKEN_TTL, json!(300))]).await;
    let answer = request(&s.h.state, &g.assertion()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(answer.headers[header::CONTENT_TYPE], "application/json");
    let members: BTreeSet<&str> = answer.body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(members, BTreeSet::from(["access_token", "expires_in", "token_type"]));
    assert_eq!(answer.body["token_type"], "Bearer");
    assert_eq!(answer.body["expires_in"], 300);
    let header: Value =
        serde_json::from_slice(&crate::util::b64url_decode(answer.access_token().split('.').next().unwrap()).unwrap())
            .unwrap();
    assert_eq!(header["typ"], "at+jwt");
    assert_eq!(header["alg"], "RS256");
    let claims = token_claims(&s.h, &answer);
    let principal = s.h.core.principal_of(s.tenant, g.principal);
    let issuer = format!("{ISSUER_BASE}/{SLUG}");
    assert_eq!(claims["iss"], issuer);
    assert_eq!(claims["sub"], g.principal.to_string());
    assert_eq!(claims["aud"], json!([format!("{issuer}/api")]));
    assert_eq!(claims["client_id"], "kn-module-host");
    assert_eq!(claims["scope"], json!([]));
    assert_eq!(claims["tenant_id"], s.tenant.to_string());
    assert_eq!(claims["profile_id"], principal.profile_id.unwrap().to_string());
    assert_eq!(claims["profile_name"], principal.profile_name.unwrap());
    assert_eq!(claims["user_type"], "SERVICE");
    assert_eq!(claims["auth_method"], "service");
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 300);
    assert_eq!(claims["nbf"], claims["iat"]);
    jti_of(&claims);
    let names: BTreeSet<&str> = claims.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        names,
        BTreeSet::from([
            "aud",
            "auth_method",
            "client_id",
            "exp",
            "iat",
            "iss",
            "jti",
            "nbf",
            "org_assignment",
            "org_node",
            "profile_id",
            "profile_name",
            "scope",
            "sub",
            "tenant_id",
            "user_type",
        ]),
        "no email, no preferred_username"
    );
}

/// C21: one live `kn-module-host` grant per principal, one `grant_token` per mint; a revoke ends
/// it, and the next mint (a resume) makes a new one. A live grant older than the principal's last
/// status change is revoked, never reused.
#[sqlx::test(migrations = false)]
async fn records_a_grant_and_grant_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let (c1, c2) = (g.claims(), g.claims());
    let a1 = request(&s.h.state, &c1.sign(&g.key).unwrap()).await;
    let a2 = request(&s.h.state, &c2.sign(&g.key).unwrap()).await;
    assert_eq!((a1.status, a2.status), (StatusCode::OK, StatusCode::OK));
    let (j1, j2) = (jti_of(&token_claims(&s.h, &a1)), jti_of(&token_claims(&s.h, &a2)));
    let all = grants(&s, g.principal).await;
    assert_eq!(all.len(), 1, "one grant per principal");
    let grant = all[0].0;
    let mut admin = s.tdb.admin().await;
    let row: GrantRow = sqlx::query_as(
        "SELECT client_id, session_sid, code_hash, scope, revoked_at IS NULL, \
         (extract(epoch FROM expires_at) * 1000000)::bigint, \
         (extract(epoch FROM refresh_expires_at) * 1000000)::bigint FROM identity.grant WHERE id = $1",
    )
    .bind(grant)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(row.0, "kn-module-host");
    assert_eq!((row.1, row.2, row.3.len(), row.4, row.6), (None, None, 0, true, None));
    let rows = tokens(&s, grant).await;
    let expected: Vec<(i32, Uuid, Option<Uuid>)> = vec![
        (0, j1, Some(Uuid::parse_str(&c1.jti).unwrap())),
        (1, j2, Some(Uuid::parse_str(&c2.jti).unwrap())),
    ];
    assert_eq!(rows.iter().map(|r| (r.0, r.1, r.2)).collect::<Vec<_>>(), expected);
    let last_exp: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM access_expires_at) * 1000000)::bigint FROM identity.grant_token WHERE access_jti = $1",
    )
    .bind(j2)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(row.5, last_exp, "the grant lasts as long as its last token");

    // A suspend: `user-inactive` revokes the grant and writes both tokens' markers.
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "INACTIVE".to_owned());
    sweeps::end_user(
        &s.h.state,
        s.tenant_id(),
        g.principal,
        Cutoff::All,
        Reason::UserInactive,
        false,
    )
    .await
    .unwrap();
    let markers = s.marker_subjects().await;
    assert!(markers.contains(&marker(j1)) && markers.contains(&marker(j2)));
    // A resume: the next mint makes a new grant, generation 0.
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "ACTIVE".to_owned());
    let a3 = request(&s.h.state, &g.assertion()).await;
    assert_eq!(a3.status, StatusCode::OK, "{:?}", a3.body);
    let all = grants(&s, g.principal).await;
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].1, all[0].2.as_deref()), (true, Some("user-inactive")));
    assert!(!all[1].1);
    assert_eq!(tokens(&s, all[1].0).await[0].0, 0);

    // A status change the revoke has not reached: the live grant is older than it, so the mint
    // revokes it (with its token's marker) and makes another.
    let j3 = jti_of(&token_claims(&s.h, &a3));
    s.h.core.change_principal(s.tenant, g.principal, |_| {});
    let a4 = request(&s.h.state, &g.assertion()).await;
    assert_eq!(a4.status, StatusCode::OK, "{:?}", a4.body);
    let all = grants(&s, g.principal).await;
    assert_eq!(all.len(), 3);
    assert_eq!(all.iter().filter(|g| !g.1).count(), 1, "one live grant");
    assert_eq!((all[1].1, all[1].2.as_deref()), (true, Some("user-inactive")));
    assert!(s.marker_subjects().await.contains(&marker(j3)));
}

/// C21: no ID token and no refresh token, in the answer or the rows.
#[sqlx::test(migrations = false)]
async fn no_id_or_refresh_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let answer = request(&s.h.state, &g.assertion()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    for member in ["id_token", "refresh_token", "scope"] {
        assert!(answer.body.get(member).is_none(), "{member}");
    }
    assert!(answer.headers.get(header::SET_COOKIE).is_none());
    let mut admin = s.tdb.admin().await;
    let refresh: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.grant_token WHERE refresh_hash IS NOT NULL OR refresh_expires_at IS NOT NULL",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(refresh, 0);
    let grant_refresh: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.grant WHERE refresh_expires_at IS NOT NULL")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(grant_refresh, 0);
}

/// C21: the cleanup deletes the `kn-module-host` tokens expired more than the retention ago and the
/// revoked grants left without one; nothing of another client, and nothing still needed.
#[sqlx::test(migrations = false)]
async fn cleanup_deletes_expired_service_token_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let user = s.user("ada@example.test").await;
    s.seed_grant(&user, CLIENT, None).await;
    let a1 = request(&s.h.state, &g.assertion()).await;
    let a2 = request(&s.h.state, &g.assertion()).await;
    let (j1, j2) = (jti_of(&token_claims(&s.h, &a1)), jti_of(&token_claims(&s.h, &a2)));
    let old_grant = grants(&s, g.principal).await[0].0;
    // A suspend and a resume: the old grant is revoked, a new one holds the next token.
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "INACTIVE".to_owned());
    sweeps::end_user(
        &s.h.state,
        s.tenant_id(),
        g.principal,
        Cutoff::All,
        Reason::UserInactive,
        false,
    )
    .await
    .unwrap();
    s.h.core
        .change_principal(s.tenant, g.principal, |p| p.status = "ACTIVE".to_owned());
    let a3 = request(&s.h.state, &g.assertion()).await;
    let j3 = jti_of(&token_claims(&s.h, &a3));
    let new_grant = grants(&s, g.principal).await[1].0;
    let mut admin = s.tdb.admin().await;
    let age = |jti: Uuid, hours: i32| {
        sqlx::query("UPDATE identity.grant_token SET access_expires_at = now() - make_interval(hours => $2) WHERE access_jti = $1")
            .bind(jti)
            .bind(hours)
    };
    // Past the 24 h retention: both of the old grant's tokens, and the user's own token.
    age(j1, 25).execute(&mut admin).await.unwrap();
    age(j2, 25).execute(&mut admin).await.unwrap();
    sqlx::query(
        "UPDATE identity.grant_token t SET access_expires_at = now() - interval '25 hours' \
         FROM identity.grant g WHERE g.id = t.grant_id AND g.user_id = $1",
    )
    .bind(user.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    // Within it: the live grant's token expired an hour ago.
    age(j3, 1).execute(&mut admin).await.unwrap();

    let deleted = cleanup(&s.h.state).await;
    assert_eq!(
        deleted,
        ServiceTokenCleanup {
            tokens: 2,
            grants: 1,
            ..Default::default()
        }
    );
    let ids: Vec<Uuid> = grants(&s, g.principal).await.into_iter().map(|g| g.0).collect();
    assert_eq!(ids, [new_grant], "the revoked grant left without a token is gone");
    assert!(!ids.contains(&old_grant));
    assert_eq!(
        tokens(&s, new_grant).await.len(),
        1,
        "a token within the retention stays"
    );
    let theirs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.grant_token t JOIN identity.grant g ON g.id = t.grant_id WHERE g.user_id = $1",
    )
    .bind(user.user_id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(theirs, 1, "another client's rows are not the cleanup's");
    assert_eq!(
        cleanup(&s.h.state).await,
        ServiceTokenCleanup::default(),
        "a second pass deletes nothing"
    );
}

/// C25: `service-token.issued` once per principal and window, its closed event with the repeats and
/// the last token; actor `system`, the principal as user and target.
#[sqlx::test(migrations = false)]
async fn issues_are_audited_once_per_window_with_repeats(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::audit::coalesce::{SERVICE_TOKEN_ISSUED, close_due};
    use crate::audit::it::named;

    let (s, g) = db(pool, connect, Vec::new()).await;
    let mut jtis = Vec::new();
    for _ in 0..3 {
        let answer = request(&s.h.state, &g.assertion()).await;
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        jtis.push(jti_of(&token_claims(&s.h, &answer)));
    }
    // A second principal has a window of its own.
    let other = s.user("other-principal@example.test").await;
    s.h.core.put_service(s.tenant, other.user_id);
    let mut claims = g.claims();
    claims.sub = other.user_id.to_string();
    let answer = request(&s.h.state, &claims.sign(&g.key).unwrap()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);

    let events = named(&s, SERVICE_TOKEN_ISSUED).await;
    assert_eq!(events.len(), 2, "one first event per principal");
    let first = events
        .iter()
        .find(|e| e["payload"]["user"] == g.principal.to_string())
        .unwrap()
        .clone();
    let details = &first["payload"]["details"];
    assert_eq!(details["jti"], jtis[0].to_string());
    assert!(details["expiresAt"].is_string());
    assert_eq!(details["coalescing"]["phase"], "first");
    assert!(details.get("repeats").is_none());
    assert_eq!(first["payload"]["actor"]["type"], "system");
    assert_eq!(first["payload"]["target"]["type"], "user");
    assert_eq!(first["payload"]["target"]["id"], g.principal.to_string());
    assert_eq!(first["tenantId"], s.tenant.to_string());

    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.audit_window SET ends_at = now() - interval '1 second'")
        .execute(&mut admin)
        .await
        .unwrap();
    close_due(&s.h.state).await;
    let events = named(&s, SERVICE_TOKEN_ISSUED).await;
    assert_eq!(events.len(), 4, "each window closed");
    let closed = events
        .iter()
        .find(|e| {
            e["payload"]["user"] == g.principal.to_string()
                && e["payload"]["details"]["coalescing"]["phase"] == "closed"
        })
        .unwrap();
    let details = &closed["payload"]["details"];
    assert_eq!(details["repeats"], 2);
    assert_eq!(details["jti"], jtis[2].to_string(), "the window's last token");
    assert_eq!(details["coalescing"]["firstEventId"], first["eventId"]);
    assert_eq!(closed["payload"]["actor"]["type"], "system");
    let windows: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.audit_window")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(windows, 0);
}

/// Kn-dev spec p9/02 R18: a service token is bound to the principal's root assignment (node the
/// tenant); without a live root assignment the mint is refused.
#[sqlx::test(migrations = false)]
async fn carry_the_root_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let answer = request(&s.h.state, &g.assertion()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let claims = token_claims(&s.h, &answer);
    let root = crate::testing::root_assignment(s.tenant, g.principal);
    assert_eq!(claims["org_assignment"], root.to_string());
    assert_eq!(claims["org_node"], s.tenant.to_string());
    let bound: Option<Uuid> = sqlx::query_scalar("SELECT org_assignment_id FROM identity.grant WHERE user_id = $1")
        .bind(g.principal)
        .fetch_one(&mut s.tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(bound, Some(root));
    s.h.core.suspend_assignment(root, Timestamp::now());
    let refused = request(&s.h.state, &g.assertion()).await;
    assert_ne!(refused.status, StatusCode::OK, "{:?}", refused.body);
}

mod acting;
