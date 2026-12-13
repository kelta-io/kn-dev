//! kn-dev spec p5/01 C7 to C9, C16 and C18: the delegation grant through the internal router. The
//! refusals before the mint run on a lazy pool, so a case that reached the database would answer
//! `503`; the source, the mint and the revoke cascade run on a migrated database
//! (`crate::it::stack_with`).
//!
//! kn-core v0.51.0's `platform_user` has no `SERVICE` user type yet, so the acting principal's
//! row is an `INTERNAL` user; the stub core answers it as the `SERVICE` principal of an install.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use kn_jose::grant::{DELEGATION_TYP, DelegationRequest, GRANT_TYP, GrantClaims, JWT_BEARER};
use kn_jose::jws::SigningKey;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt as _;

use super::*;
use crate::it::{CLIENT, SLUG, Seeded, Stack, stack_with};
use crate::keys::Typ;
use crate::service_token::TOKEN_PATH;
use crate::settings::{CLIENTS, DELEGATED_TOKEN_RETENTION, DELEGATED_TOKEN_TTL};
use crate::sweeps::{self, Cutoff};
use crate::testing::{
    BODY_CLIENT, Harness, INTERNAL_TOKEN, ISSUER_BASE, ManualClock, OTHER_CLIENT, harness, lazy_db, test_clients,
};
use crate::web::AppState;

const FORM: &str = "application/x-www-form-urlencoded";

/// A change to a request's claims, one refusal case.
type ClaimsChange = Box<dyn Fn(&mut DelegationClaims)>;
/// A change to core's principal, one refusal case.
type PrincipalChange = Box<dyn Fn(&mut Principal)>;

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

/// The grant request `assertion`, as core sends it.
async fn request(state: &AppState, assertion: &str) -> Answer {
    let body = form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("grant_type", JWT_BEARER), ("assertion", assertion)])
        .finish();
    let request = Request::post(TOKEN_PATH)
        .header(header::AUTHORIZATION, format!("Bearer {INTERNAL_TOKEN}"))
        .header(header::CONTENT_TYPE, FORM)
        .body(Body::from(body))
        .unwrap();
    let response = crate::internal::router(state.clone()).oneshot(request).await.unwrap();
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

/// An RFC 6749 §5.2 `invalid_grant`: the code alone, `no-store`.
#[track_caller]
fn assert_refused(answer: &Answer, case: &str) {
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{case}: {:?}", answer.body);
    assert_eq!(answer.body, json!({ "error": "invalid_grant" }), "{case}");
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
}

#[track_caller]
fn assert_ok(answer: &Answer, case: &str) {
    assert_eq!(answer.status, StatusCode::OK, "{case}: {:?}", answer.body);
}

/// Core's side: its `principal-grant` key, the caller and the install's principal.
struct Delegator {
    key: SigningKey,
    der: kn_config::Secret<Vec<u8>>,
    tenant: Uuid,
    caller: Uuid,
    actor: Uuid,
    install: Uuid,
    /// The source's assignment the request names (kn-dev spec p9/02 R18): the caller's root one
    /// unless a test says.
    assignment: Uuid,
    audience: String,
    clock: Arc<ManualClock>,
}

impl Delegator {
    /// `actor` becomes core's `SERVICE` principal of a new install; `caller` must already be a
    /// person in core.
    fn new(h: &Harness, tenant: Uuid, slug: &str, caller: Uuid, actor: Uuid) -> Self {
        let (key, der) = SigningKey::generate().unwrap();
        h.core.serve_grant_keys(&[&key]);
        let install = h.core.put_service(tenant, actor).tenant_module_id.unwrap();
        Self {
            key,
            der,
            tenant,
            caller,
            actor,
            install,
            assignment: crate::testing::root_assignment(tenant, caller),
            audience: format!("{ISSUER_BASE}/{slug}"),
            clock: h.clock.clone(),
        }
    }

    /// The same key and caller, for `actor`, core's principal of another install.
    fn with_actor(&self, h: &Harness, actor: Uuid) -> Self {
        let install = h.core.put_service(self.tenant, actor).tenant_module_id.unwrap();
        Self {
            key: SigningKey::from_pkcs8(&self.der).unwrap(),
            der: kn_config::Secret::new(self.der.expose().clone()),
            tenant: self.tenant,
            caller: self.caller,
            actor,
            install,
            assignment: self.assignment,
            audience: self.audience.clone(),
            clock: self.clock.clone(),
        }
    }

    fn now(&self) -> i64 {
        crate::util::Clock::now(self.clock.as_ref()).as_second()
    }

    /// Fresh claims on kn-identity's clock, with a new `jti`.
    fn claims(&self, source: GrantSource, min_lifetime: i64) -> DelegationClaims {
        let (caller, actor, tenant, install, assignment) = (
            self.caller.to_string(),
            self.actor.to_string(),
            self.tenant.to_string(),
            self.install.to_string(),
            self.assignment.to_string(),
        );
        DelegationClaims::new(
            DelegationRequest {
                caller: &caller,
                principal: &actor,
                tenant_id: &tenant,
                tenant_module_id: &install,
                audience: &self.audience,
                source,
                min_lifetime,
                resource: None,
                org_assignment: &assignment,
            },
            self.now(),
            Uuid::new_v4().to_string(),
        )
    }

    fn assertion(&self, source: GrantSource) -> String {
        self.claims(source, 30).sign(&self.key).unwrap()
    }

    /// A PAT source with `seconds` left.
    fn pat(&self, seconds: i64) -> GrantSource {
        GrantSource::Pat {
            id: Uuid::now_v7().to_string(),
            exp: self.now() + seconds,
        }
    }
}

/// A harness on a lazy pool with the tenant `t1`, a caller and an install's principal.
async fn lazy() -> (Harness, Delegator) {
    let h = harness(lazy_db()).await;
    let tenant = h.tenant("t1").await;
    let caller = h.core.add_user(tenant, "ada@example.test").user_id;
    let d = Delegator::new(&h, tenant, "t1", caller, Uuid::now_v7());
    (h, d)
}

/// `identity.clients` of these tests: [`CLIENT`] first-party, [`BODY_CLIENT`] third-party, and
/// [`OTHER_CLIENT`] first-party without `apiAccess` (a narrowed client).
fn clients() -> Value {
    let mut clients = test_clients();
    for client in clients.as_array_mut().unwrap() {
        if client["clientId"] == OTHER_CLIENT {
            client["firstParty"] = json!(true);
            client["apiAccess"] = json!(false);
        }
    }
    clients
}

/// A migrated database with a caller (and one access token of [`CLIENT`], the source) and an
/// install's principal.
async fn db(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    mut values: Vec<(&str, Value)>,
) -> (Stack, Delegator, Seeded) {
    values.push((CLIENTS, clients()));
    let s = stack_with(pool, connect, values, false).await;
    let caller = s.user("ada@example.test").await;
    let actor = s
        .user(&format!("principal-{}@example.test", Uuid::now_v7().simple()))
        .await;
    let d = Delegator::new(&s.h, s.tenant, SLUG, caller.user_id, actor.user_id);
    let seeded = s.seed_grant(&caller, CLIENT, None).await;
    (s, d, seeded)
}

/// The access-token source of a seeded grant: its `jti` and `exp`.
fn source_of(s: &Stack, seeded: &Seeded) -> GrantSource {
    let claims = s.h.state.keys.verify(Typ::AccessToken, &seeded.access).unwrap();
    GrantSource::AccessToken {
        jti: seeded.jti.to_string(),
        exp: claims["exp"].as_i64().unwrap(),
    }
}

/// Moves a source token's `exp` to `exp` (Unix seconds); answers the source with it.
async fn expire_source_at(s: &Stack, seeded: &Seeded, exp: i64) -> GrantSource {
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.grant_token SET access_expires_at = to_timestamp($2) WHERE access_jti = $1")
        .bind(seeded.jti)
        .bind(exp as f64)
        .execute(&mut admin)
        .await
        .unwrap();
    GrantSource::AccessToken {
        jti: seeded.jti.to_string(),
        exp,
    }
}

/// A compact JWS of `header` and `claims` signed by `key` as given.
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

/// A delegated grant row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DelegatedGrant {
    id: Uuid,
    user: Uuid,
    actor: Uuid,
    source_type: String,
    source_ref: String,
    client_id: String,
    live: bool,
    reason: Option<String>,
}

/// A delegated grant row as selected: id, user, actor, source type and ref, client, live, reason.
type DelegatedGrantRow = (Uuid, Uuid, Uuid, String, String, String, bool, Option<String>);

/// Every delegated grant, oldest first.
async fn delegated_grants(s: &Stack) -> Vec<DelegatedGrant> {
    let mut admin = s.tdb.admin().await;
    let rows: Vec<DelegatedGrantRow> = sqlx::query_as(
        "SELECT id, user_id, actor_user_id, source_type, source_ref, client_id, revoked_at IS NULL, revoke_reason \
         FROM identity.grant WHERE actor_user_id IS NOT NULL ORDER BY created_at, id",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    rows.into_iter()
        .map(
            |(id, user, actor, source_type, source_ref, client_id, live, reason)| DelegatedGrant {
                id,
                user,
                actor,
                source_type,
                source_ref,
                client_id,
                live,
                reason,
            },
        )
        .collect()
}

/// How many delegated tokens are recorded.
async fn delegated_tokens(s: &Stack) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT count(*) FROM identity.grant_token t JOIN identity.grant g ON g.id = t.grant_id \
         WHERE g.actor_user_id IS NOT NULL",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// Whether a grant is live.
async fn live(s: &Stack, grant: Uuid) -> bool {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar("SELECT revoked_at IS NULL FROM identity.grant WHERE id = $1")
        .bind(grant)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Waits until transactions of this test database hold `held` advisory locks.
async fn wait_for_locks_held(s: &Stack, held: i64) {
    let mut admin = s.tdb.admin().await;
    let deadline = Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND granted \
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        if count >= held {
            return;
        }
        assert!(Instant::now() < deadline, "{held} advisory locks were never held");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// C7, C8 (3) to (7): `typ` and `alg` before any key lookup; `iss`; `aud`; the time window.
#[tokio::test]
async fn refuses_wrong_typ_alg_iss_aud_lifetime() {
    let (h, d) = lazy().await;
    let kid = d.key.kid().to_owned();
    let claims = serde_json::to_value(d.claims(d.pat(3600), 30)).unwrap();
    let headers = [
        ("typ JWT", json!({ "alg": "ES256", "kid": kid, "typ": "JWT" })),
        ("typ at+jwt", json!({ "alg": "ES256", "kid": kid, "typ": "at+jwt" })),
        ("no typ", json!({ "alg": "ES256", "kid": kid })),
        (
            "alg RS256",
            json!({ "alg": "RS256", "kid": kid, "typ": DELEGATION_TYP }),
        ),
        ("alg none", json!({ "alg": "none", "kid": kid, "typ": DELEGATION_TYP })),
    ];
    for (case, header) in &headers {
        assert_refused(&request(&h.state, &raw(&d.key, header, &claims)).await, case);
    }
    assert_eq!(
        h.core.grant_key_fetches(),
        0,
        "the header is refused before any key lookup"
    );
    // A delegation's claims under the principal grant's `typ`, and a principal grant's claims
    // under the delegation's: each `typ` reads only its own claims.
    let principal_typ = json!({ "alg": "ES256", "kid": kid, "typ": GRANT_TYP });
    assert_refused(
        &request(&h.state, &raw(&d.key, &principal_typ, &claims)).await,
        "delegation claims as a principal grant",
    );
    let principal = GrantClaims::new(
        &d.actor.to_string(),
        &d.tenant.to_string(),
        &d.audience,
        d.now(),
        Uuid::new_v4().to_string(),
    );
    let delegation_typ = json!({ "alg": "ES256", "kid": kid, "typ": DELEGATION_TYP });
    assert_refused(
        &request(
            &h.state,
            &raw(&d.key, &delegation_typ, &serde_json::to_value(principal).unwrap()),
        )
        .await,
        "principal claims as a delegation",
    );
    let (stranger, _) = SigningKey::generate().unwrap();
    assert_refused(
        &request(&h.state, &d.claims(d.pat(3600), 30).sign(&stranger).unwrap()).await,
        "a key core does not list",
    );
    let now = d.now();
    let cases: [(&str, ClaimsChange); 8] = [
        ("iss", Box::new(|c| c.iss = "kn-edge".to_owned())),
        (
            "aud of no tenant",
            Box::new(|c| c.aud = format!("{ISSUER_BASE}/nobody")),
        ),
        (
            "aud of another issuer",
            Box::new(|c| c.aud = "https://elsewhere.test/t1".to_owned()),
        ),
        ("aud the api", Box::new(|c| c.aud = format!("{ISSUER_BASE}/t1/api"))),
        (
            "expired",
            Box::new(move |c| {
                c.iat = now - 40;
                c.exp = now - 10;
            }),
        ),
        (
            "too long",
            Box::new(move |c| {
                c.iat = now;
                c.exp = now + 61;
            }),
        ),
        (
            "issued ahead",
            Box::new(move |c| {
                c.iat = now + 6;
                c.exp = now + 30;
            }),
        ),
        (
            "exp before iat",
            Box::new(move |c| {
                c.iat = now;
                c.exp = now - 1;
            }),
        ),
    ];
    for (case, change) in cases {
        let mut claims = d.claims(d.pat(3600), 30);
        change(&mut claims);
        assert_refused(&request(&h.state, &claims.sign(&d.key).unwrap()).await, case);
    }
    assert_unavailable(
        &request(&h.state, &d.assertion(d.pat(3600))).await,
        "the lazy pool: a good request reached the mint",
    );
}

/// C8 (8), (9): the tenant named by `tenant_id` is `aud`'s; `act.sub` is core's `ACTIVE` `SERVICE`
/// principal of that tenant and of `tenant_module_id`, not retired.
#[tokio::test]
async fn refuses_a_principal_of_another_install_or_tenant() {
    let (h, d) = lazy().await;
    let other = h.tenant("t2").await;
    let mut claims = d.claims(d.pat(3600), 30);
    claims.tenant_module_id = Uuid::now_v7().to_string();
    assert_refused(
        &request(&h.state, &claims.sign(&d.key).unwrap()).await,
        "another install",
    );
    let mut claims = d.claims(d.pat(3600), 30);
    claims.tenant_module_id = "an-install".to_owned();
    assert_refused(
        &request(&h.state, &claims.sign(&d.key).unwrap()).await,
        "an install not an id",
    );
    let mut claims = d.claims(d.pat(3600), 30);
    claims.tenant_id = other.to_string();
    assert_refused(
        &request(&h.state, &claims.sign(&d.key).unwrap()).await,
        "tenant_id of another tenant",
    );

    let cases: [(&str, PrincipalChange); 5] = [
        ("inactive", Box::new(|p| p.status = "INACTIVE".to_owned())),
        ("locked", Box::new(|p| p.status = "LOCKED".to_owned())),
        ("retired", Box::new(|p| p.retired_at = Some(jiff::Timestamp::now()))),
        ("internal", Box::new(|p| p.user_type = "INTERNAL".to_owned())),
        ("portal", Box::new(|p| p.user_type = "PORTAL".to_owned())),
    ];
    for (case, change) in cases {
        let install = d.install;
        h.core.put_service(d.tenant, d.actor);
        h.core.change_principal(d.tenant, d.actor, |p| {
            p.tenant_module_id = Some(install);
            change(p);
        });
        assert_refused(&request(&h.state, &d.assertion(d.pat(3600))).await, case);
    }
    h.core.remove_principal(d.tenant, d.actor);
    assert_refused(&request(&h.state, &d.assertion(d.pat(3600))).await, "unknown");
    // The same install id, but the principal is another tenant's.
    let install = d.install;
    h.core.put_service(other, d.actor);
    h.core
        .change_principal(other, d.actor, |p| p.tenant_module_id = Some(install));
    assert_refused(&request(&h.state, &d.assertion(d.pat(3600))).await, "another tenant's");
    h.core.put_service(d.tenant, d.actor);
    h.core
        .change_principal(d.tenant, d.actor, |p| p.tenant_module_id = Some(install));
    h.core.fail_principal(d.actor);
    assert_unavailable(
        &request(&h.state, &d.assertion(d.pat(3600))).await,
        "core's read failed",
    );
}

/// C8 (10): `sub` is an `ACTIVE` `INTERNAL` or `PORTAL` user of the tenant, never a `SERVICE` one.
#[tokio::test]
async fn refuses_an_inactive_or_service_subject() {
    let (h, d) = lazy().await;
    let cases: [(&str, PrincipalChange); 5] = [
        ("inactive", Box::new(|p| p.status = "INACTIVE".to_owned())),
        ("locked", Box::new(|p| p.status = "LOCKED".to_owned())),
        ("service", Box::new(|p| p.user_type = "SERVICE".to_owned())),
        ("another type", Box::new(|p| p.user_type = "PLATFORM".to_owned())),
        ("another tenant", Box::new(|p| p.tenant_id = Uuid::now_v7())),
    ];
    for (case, change) in cases {
        h.core.put_user(d.tenant, d.caller, "ada@example.test");
        h.core.change_principal(d.tenant, d.caller, change);
        assert_refused(&request(&h.state, &d.assertion(d.pat(3600))).await, case);
    }
    h.core.remove_principal(d.tenant, d.caller);
    assert_refused(&request(&h.state, &d.assertion(d.pat(3600))).await, "unknown");
    // Another service principal as the caller.
    let service = Uuid::now_v7();
    h.core.put_service(d.tenant, service);
    let mut claims = d.claims(d.pat(3600), 30);
    claims.sub = service.to_string();
    assert_refused(
        &request(&h.state, &claims.sign(&d.key).unwrap()).await,
        "a service principal",
    );
    let mut claims = d.claims(d.pat(3600), 30);
    claims.sub = "ada".to_owned();
    assert_refused(&request(&h.state, &claims.sign(&d.key).unwrap()).await, "sub not an id");
    // A portal user passes.
    h.core.put_user(d.tenant, d.caller, "ada@example.test");
    h.core
        .change_principal(d.tenant, d.caller, |p| p.user_type = "PORTAL".to_owned());
    assert_unavailable(
        &request(&h.state, &d.assertion(d.pat(3600))).await,
        "the lazy pool: a portal user passed",
    );
}

/// C8 (10): `act` has no nested `act` (a malformed request), and `act.sub` differs from `sub`.
#[tokio::test]
async fn refuses_nested_act_and_act_equal_to_sub() {
    let (h, d) = lazy().await;
    let header = json!({ "alg": "ES256", "kid": d.key.kid(), "typ": DELEGATION_TYP });
    let good = serde_json::to_value(d.claims(d.pat(3600), 30)).unwrap();
    let mut nested = good.clone();
    nested["act"]["act"] = json!({ "sub": Uuid::now_v7() });
    assert_refused(&request(&h.state, &raw(&d.key, &header, &nested)).await, "a nested act");
    let mut extra = good.clone();
    extra["scope"] = json!("openid");
    assert_refused(
        &request(&h.state, &raw(&d.key, &header, &extra)).await,
        "a claim not the contract's",
    );
    let mut no_act = good.clone();
    no_act.as_object_mut().unwrap().remove("act");
    assert_refused(&request(&h.state, &raw(&d.key, &header, &no_act)).await, "no act");
    let mut source = good.clone();
    source["source"] = json!({ "type": "session", "id": Uuid::now_v7(), "exp": d.now() + 3600 });
    assert_refused(
        &request(&h.state, &raw(&d.key, &header, &source)).await,
        "a source type not the contract's",
    );
    let mut claims = d.claims(d.pat(3600), 30);
    claims.act.sub = "a-module".to_owned();
    assert_refused(&request(&h.state, &claims.sign(&d.key).unwrap()).await, "act not an id");
    // `act.sub` equal to `sub`, whether core answers that id as the principal or as a person.
    let mut claims = d.claims(d.pat(3600), 30);
    claims.sub = d.actor.to_string();
    assert_refused(
        &request(&h.state, &claims.sign(&d.key).unwrap()).await,
        "act.sub = sub, a service",
    );
    let mut claims = d.claims(d.pat(3600), 30);
    claims.act.sub = d.caller.to_string();
    assert_refused(
        &request(&h.state, &claims.sign(&d.key).unwrap()).await,
        "act.sub = sub, a person",
    );
    assert_unavailable(
        &request(&h.state, &raw(&d.key, &header, &good)).await,
        "the lazy pool: the good request passed",
    );
}

/// C8 (11): an access-token source is a live `grant_token` of a grant of `sub`, with the `exp`
/// core sent; an unknown, revoked, expired or foreign one, or one whose `exp` differs, is refused.
#[sqlx::test(migrations = false)]
async fn refuses_a_revoked_or_foreign_access_token_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let good = source_of(&s, &seeded);
    let exp = good.exp();
    let at = |jti: String, exp: i64| GrantSource::AccessToken { jti, exp };
    assert_refused(
        &request(&s.h.state, &d.assertion(at(Uuid::now_v7().to_string(), exp))).await,
        "unknown jti",
    );
    assert_refused(
        &request(&s.h.state, &d.assertion(at("a-token".to_owned(), exp))).await,
        "jti not an id",
    );
    assert_refused(
        &request(&s.h.state, &d.assertion(at(seeded.jti.to_string(), exp + 1))).await,
        "another exp",
    );
    // Another user's live token.
    let bob = s.user("bob@example.test").await;
    let theirs = s.seed_grant(&bob, CLIENT, None).await;
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &theirs))).await,
        "another user's token",
    );
    // A rotated-out generation: expired.
    let expired = expire_source_at(&s, &seeded, d.now() - 5).await;
    assert_refused(&request(&s.h.state, &d.assertion(expired)).await, "an expired token");
    let restored = expire_source_at(&s, &seeded, exp).await;
    assert_ok(
        &request(&s.h.state, &d.assertion(restored.clone())).await,
        "the live source",
    );
    // Revoked: the grant revoked under the caller's lock.
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, d.caller).await.unwrap();
    let mut revocations = Revocations::new();
    revocations
        .revoke(
            &s.h.state.outbox,
            &mut tx,
            &lock,
            Selector::Grant(seeded.grant),
            Reason::ClientRevoke,
        )
        .await
        .unwrap();
    revocations.commit(&s.h.state.outbox, tx).await.unwrap();
    assert_refused(&request(&s.h.state, &d.assertion(restored)).await, "a revoked token");
    assert_eq!(delegated_tokens(&s).await, 1, "only the live source minted");
}

/// C8 (11): a `kn-module-host` token (a service or a delegated token) is never a source.
#[sqlx::test(migrations = false)]
async fn refuses_a_kn_module_host_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let first = request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await;
    assert_ok(&first, "the caller's own token");
    let delegated = token_claims(&s.h, &first);
    let chained = GrantSource::AccessToken {
        jti: delegated["jti"].as_str().unwrap().to_owned(),
        exp: delegated["exp"].as_i64().unwrap(),
    };
    assert_refused(&request(&s.h.state, &d.assertion(chained)).await, "a delegated token");
    // A service grant of the caller's id (the client `kn-module-host`, no actor).
    let other = s
        .seed_grant(&s.h.core.principal_of(s.tenant, d.caller), CLIENT, None)
        .await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.grant SET client_id = 'kn-module-host', scope = '{}' WHERE id = $1")
        .bind(other.grant)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &other))).await,
        "a service token",
    );
    assert_eq!(delegated_tokens(&s).await, 1);
}

/// C8 (11): the source's client is first-party, and the token is not narrower than the client's
/// default (its client has `apiAccess` and its scope only the identity scopes).
#[sqlx::test(migrations = false)]
async fn refuses_a_third_party_or_narrowed_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let caller = s.h.core.principal_of(s.tenant, d.caller);
    let third = s.seed_grant(&caller, BODY_CLIENT, None).await;
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &third))).await,
        "a third-party client",
    );
    let narrowed = s.seed_grant(&caller, OTHER_CLIENT, None).await;
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &narrowed))).await,
        "a client without apiAccess",
    );
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.grant SET scope = ARRAY['openid', 'records:read'] WHERE id = $1")
        .bind(seeded.grant)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await,
        "a scoped token",
    );
    // The identity scopes alone, or fewer of them, are not narrower.
    sqlx::query("UPDATE identity.grant SET scope = ARRAY['openid'] WHERE id = $1")
        .bind(seeded.grant)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_ok(
        &request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await,
        "openid alone",
    );
    // A client gone from `identity.clients`.
    sqlx::query("UPDATE identity.grant SET client_id = 'gone-spa' WHERE id = $1")
        .bind(third.grant)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &third))).await,
        "an unknown client",
    );
    assert_eq!(delegated_tokens(&s).await, 1);
}

/// C7, C9: `min_lifetime` is 1 to 900 seconds, and the source must have at least that long left.
#[sqlx::test(migrations = false)]
async fn min_lifetime_is_enforced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let source = source_of(&s, &seeded);
    for min in [0, -1, MAX_MIN_LIFETIME_SECONDS + 1] {
        let claims = d.claims(source.clone(), min);
        assert_refused(
            &request(&s.h.state, &claims.sign(&d.key).unwrap()).await,
            &format!("min_lifetime {min}"),
        );
    }
    for min in [1, MAX_MIN_LIFETIME_SECONDS] {
        let claims = d.claims(source.clone(), min);
        let answer = request(&s.h.state, &claims.sign(&d.key).unwrap()).await;
        assert_ok(&answer, &format!("min_lifetime {min}"));
        // The token lives `ttl-seconds` (300) or less: `min_lifetime` bounds the source, not it.
        assert_eq!(answer.body["expires_in"], 300, "min_lifetime {min}");
    }
    let claims = d.claims(d.pat(200), 300);
    assert_refused(
        &request(&s.h.state, &claims.sign(&d.key).unwrap()).await,
        "a PAT with less left",
    );
    let claims = d.claims(d.pat(400), 300);
    assert_ok(
        &request(&s.h.state, &claims.sign(&d.key).unwrap()).await,
        "a PAT with more left",
    );
}

/// C8 (12), C16, for the caller and for the principal, both orders. A mint that waits for a
/// revoke reads its user `INACTIVE` and mints nothing; a revoke that waits for a mint finds its
/// grant and writes its token's marker.
#[sqlx::test(migrations = false)]
async fn a_mint_racing_a_suspend_of_either_user_never_outlives_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, _) = db(pool, connect, Vec::new()).await;
    let tenant = s.tenant_id();
    let caller = s.h.core.principal_of(s.tenant, d.caller);
    for (case, user) in [("caller", d.caller), ("principal", d.actor)] {
        let seeded = s.seed_grant(&caller, CLIENT, None).await;
        let source = source_of(&s, &seeded);
        let before = delegated_tokens(&s).await;

        // Order A: the suspend's revoke holds the user's lock; the mint passed (10) and waits.
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&crate::store::scope(tenant), kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user).await.unwrap();
        let mint = {
            let (state, assertion) = (s.h.state.clone(), d.assertion(source.clone()));
            tokio::spawn(async move { request(&state, &assertion).await })
        };
        s.wait_for_lock_waiters(1).await;
        s.h.core
            .change_principal(s.tenant, user, |p| p.status = "INACTIVE".to_owned());
        let mut revocations = Revocations::new();
        revocations
            .revoke(&s.h.state.outbox, &mut tx, &lock, Selector::User, Reason::UserInactive)
            .await
            .unwrap();
        revocations.commit(&s.h.state.outbox, tx).await.unwrap();
        assert_refused(
            &mint.await.unwrap(),
            &format!("{case}: a mint that waited for a revoke"),
        );
        assert_eq!(delegated_tokens(&s).await, before, "{case}: it minted nothing");

        // Order B: the mint holds both locks (each principal read takes 500 ms); the revoke waits.
        s.h.core
            .change_principal(s.tenant, user, |p| p.status = "ACTIVE".to_owned());
        let seeded = s.seed_grant(&caller, CLIENT, None).await;
        let source = source_of(&s, &seeded);
        s.h.core.track_principal_reads(500);
        let mint = {
            let (state, assertion) = (s.h.state.clone(), d.assertion(source));
            tokio::spawn(async move { request(&state, &assertion).await })
        };
        wait_for_locks_held(&s, 2).await;
        let revoke = {
            let state = s.h.state.clone();
            tokio::spawn(async move {
                sweeps::end_user(&state, tenant, user, Cutoff::All, Reason::UserInactive, false).await
            })
        };
        s.wait_for_lock_waiters(1).await;
        let answer = mint.await.unwrap();
        s.h.core
            .change_principal(s.tenant, user, |p| p.status = "INACTIVE".to_owned());
        revoke.await.unwrap().unwrap();
        s.h.core.track_principal_reads(0);
        assert_ok(&answer, &format!("{case}: a mint that held the locks"));
        let jti = jti_of(&token_claims(&s.h, &answer));
        assert!(
            s.marker_subjects().await.contains(&marker(jti)),
            "{case}: the revoke that waited wrote the new token's marker"
        );
        assert!(
            delegated_grants(&s).await.iter().all(|g| !g.live),
            "{case}: no delegated grant outlived the suspend"
        );
        s.h.core
            .change_principal(s.tenant, user, |p| p.status = "ACTIVE".to_owned());
    }
}

/// C8 (12): the request's `jti` is recorded as the token's `assertion_jti`; a second use is
/// refused, whatever else changed.
#[sqlx::test(migrations = false)]
async fn refuses_a_replayed_jti(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let source = source_of(&s, &seeded);
    let claims = d.claims(source.clone(), 30);
    let assertion = claims.sign(&d.key).unwrap();
    assert_ok(&request(&s.h.state, &assertion).await, "the first use");
    assert_refused(&request(&s.h.state, &assertion).await, "the same request");
    let mut again = d.claims(d.pat(3600), 30);
    again.jti.clone_from(&claims.jti);
    assert_refused(
        &request(&s.h.state, &again.sign(&d.key).unwrap()).await,
        "the same jti, another source",
    );
    assert_eq!(delegated_tokens(&s).await, 1);
    assert_ok(&request(&s.h.state, &d.assertion(source)).await, "a fresh jti");
    assert_eq!(delegated_tokens(&s).await, 2);
}

/// C9: the delegated token's claims: the caller's, `auth_method` `delegated`, `act`, `source`, and
/// no email.
#[sqlx::test(migrations = false)]
async fn claims(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let profile = Uuid::now_v7();
    s.h.core.change_principal(s.tenant, d.caller, |p| {
        p.profile_id = Some(profile);
        p.profile_name = Some("Sales".to_owned());
    });
    // `statusChangedAt` moved to now: the mint's database clock is not before it.
    let answer = request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await;
    assert_ok(&answer, "an access-token source");
    assert_eq!(answer.headers[header::CACHE_CONTROL], "no-store");
    let members: BTreeSet<&str> = answer.body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(members, BTreeSet::from(["access_token", "expires_in", "token_type"]));
    assert_eq!(answer.body["token_type"], "Bearer");
    assert_eq!(answer.body["expires_in"], 300);
    let header: Value =
        serde_json::from_slice(&crate::util::b64url_decode(answer.access_token().split('.').next().unwrap()).unwrap())
            .unwrap();
    assert_eq!(
        (header["typ"].as_str(), header["alg"].as_str()),
        (Some("at+jwt"), Some("RS256"))
    );
    let claims = token_claims(&s.h, &answer);
    let issuer = format!("{ISSUER_BASE}/{SLUG}");
    assert_eq!(claims["iss"], issuer);
    assert_eq!(claims["sub"], d.caller.to_string());
    assert_eq!(claims["aud"], json!([format!("{issuer}/api")]));
    assert_eq!(claims["client_id"], "kn-module-host");
    assert_eq!(claims["scope"], json!([]));
    assert_eq!(claims["tenant_id"], s.tenant.to_string());
    assert_eq!(claims["profile_id"], profile.to_string());
    assert_eq!(claims["profile_name"], "Sales");
    assert_eq!(claims["user_type"], "INTERNAL");
    assert_eq!(claims["auth_method"], "delegated");
    assert_eq!(claims["act"], json!({ "sub": d.actor.to_string() }));
    assert_eq!(
        claims["source"],
        json!({ "type": "access-token", "jti": seeded.jti.to_string() })
    );
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 300);
    assert_eq!(claims["nbf"], claims["iat"]);
    assert_eq!(claims["org_assignment"], d.assignment.to_string());
    assert_eq!(claims["org_node"], s.tenant.to_string());
    jti_of(&claims);
    let names: BTreeSet<&str> = claims.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        names,
        BTreeSet::from([
            "act",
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
            "source",
            "sub",
            "tenant_id",
            "user_type",
        ]),
        "no email, no preferred_username"
    );
    // A PAT source names the PAT, never its `exp`.
    let pat = d.pat(3600);
    let id = pat.reference().to_owned();
    let answer = request(&s.h.state, &d.assertion(pat)).await;
    assert_ok(&answer, "a PAT source");
    assert_eq!(
        token_claims(&s.h, &answer)["source"],
        json!({ "type": "pat", "id": id })
    );
}

/// C9: `exp` is the earlier of `iat + ttl-seconds` and the source's `exp`.
#[sqlx::test(migrations = false)]
async fn exp_is_the_earlier_of_ttl_and_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, vec![(DELEGATED_TOKEN_TTL, json!(600))]).await;
    let answer = request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await;
    assert_ok(&answer, "a long source");
    let claims = token_claims(&s.h, &answer);
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 600);
    assert_eq!(answer.body["expires_in"], 600);

    let short = d.now() + 200;
    let source = expire_source_at(&s, &seeded, short).await;
    let answer = request(&s.h.state, &d.assertion(source)).await;
    assert_ok(&answer, "a short access-token source");
    let claims = token_claims(&s.h, &answer);
    assert_eq!(claims["exp"].as_i64().unwrap(), short, "the source's exp");
    let expires_in = answer.body["expires_in"].as_i64().unwrap();
    assert!((190..=200).contains(&expires_in), "{expires_in}");

    let pat = d.pat(150);
    let pat_exp = pat.exp();
    let answer = request(&s.h.state, &d.assertion(pat)).await;
    assert_ok(&answer, "a short PAT source");
    assert_eq!(token_claims(&s.h, &answer)["exp"].as_i64().unwrap(), pat_exp);
    // The grant row and the token row end with the token.
    let mut admin = s.tdb.admin().await;
    let ends: (i64, i64) = sqlx::query_as(
        "SELECT floor(extract(epoch FROM g.expires_at))::bigint, floor(extract(epoch FROM t.access_expires_at))::bigint \
         FROM identity.grant_token t JOIN identity.grant g ON g.id = t.grant_id WHERE t.access_jti = $1",
    )
    .bind(jti_of(&token_claims(&s.h, &answer)))
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(ends, (pat_exp, pat_exp));
}

/// C9: a source with less life left than `min_lifetime` is refused, and nothing is minted.
#[sqlx::test(migrations = false)]
async fn a_source_about_to_expire_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let source = expire_source_at(&s, &seeded, d.now() + 60).await;
    let claims = d.claims(source.clone(), 120);
    assert_refused(
        &request(&s.h.state, &claims.sign(&d.key).unwrap()).await,
        "an access token",
    );
    let claims = d.claims(d.pat(10), 30);
    assert_refused(&request(&s.h.state, &claims.sign(&d.key).unwrap()).await, "a PAT");
    assert_eq!(delegated_tokens(&s).await, 0);
    assert!(delegated_grants(&s).await.is_empty(), "no grant either");
    let claims = d.claims(source, 30);
    assert_ok(&request(&s.h.state, &claims.sign(&d.key).unwrap()).await, "enough left");
}

/// C9: one live delegated grant per caller, principal and source, one `grant_token` per mint; a
/// grant older than either user's last status change is revoked, never reused.
#[sqlx::test(migrations = false)]
async fn one_live_grant_per_user_actor_and_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let source = source_of(&s, &seeded);
    let (c1, c2) = (d.claims(source.clone(), 30), d.claims(source.clone(), 30));
    let a1 = request(&s.h.state, &c1.sign(&d.key).unwrap()).await;
    let a2 = request(&s.h.state, &c2.sign(&d.key).unwrap()).await;
    assert_ok(&a1, "first");
    assert_ok(&a2, "second");
    let all = delegated_grants(&s).await;
    assert_eq!(all.len(), 1, "one grant per caller, principal and source");
    let first = &all[0];
    assert_eq!(
        (
            first.user,
            first.actor,
            first.source_type.as_str(),
            first.source_ref.as_str(),
            first.client_id.as_str()
        ),
        (
            d.caller,
            d.actor,
            "access-token",
            seeded.jti.to_string().as_str(),
            "kn-module-host"
        )
    );
    let mut admin = s.tdb.admin().await;
    let rows: Vec<(i32, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT generation, access_jti, assertion_jti FROM identity.grant_token WHERE grant_id = $1 ORDER BY generation",
    )
    .bind(first.id)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                0,
                jti_of(&token_claims(&s.h, &a1)),
                Some(Uuid::parse_str(&c1.jti).unwrap())
            ),
            (
                1,
                jti_of(&token_claims(&s.h, &a2)),
                Some(Uuid::parse_str(&c2.jti).unwrap())
            ),
        ]
    );
    // Another source, a PAT source and another install's principal: a grant each.
    let caller = s.h.core.principal_of(s.tenant, d.caller);
    let second = s.seed_grant(&caller, CLIENT, None).await;
    assert_ok(
        &request(&s.h.state, &d.assertion(source_of(&s, &second))).await,
        "another source",
    );
    let pat = d.pat(3600);
    assert_ok(&request(&s.h.state, &d.assertion(pat.clone())).await, "a PAT source");
    assert_ok(&request(&s.h.state, &d.assertion(pat.clone())).await, "the PAT again");
    let other_actor = s.user("other-principal@example.test").await;
    let other = d.with_actor(&s.h, other_actor.user_id);
    assert_ok(
        &request(&s.h.state, &other.assertion(source.clone())).await,
        "another principal",
    );
    let all = delegated_grants(&s).await;
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|g| g.live));
    let pat_grant = all.iter().find(|g| g.source_type == "pat").unwrap();
    assert_eq!(pat_grant.source_ref, pat.reference());
    // A status change of the principal the revoke has not reached: its grants are older than it,
    // so the next mint revokes the one it would reuse and makes another.
    let jti = jti_of(&token_claims(&s.h, &a2));
    s.h.core.change_principal(s.tenant, d.actor, |_| {});
    assert_ok(
        &request(&s.h.state, &d.assertion(source)).await,
        "after a status change",
    );
    let all = delegated_grants(&s).await;
    assert_eq!(all.len(), 5);
    assert_eq!((all[0].live, all[0].reason.as_deref()), (false, Some("user-inactive")));
    assert!(all[4].live && all[4].source_ref == seeded.jti.to_string());
    assert!(s.marker_subjects().await.contains(&marker(jti)));
}

/// C9: no ID token and no refresh token, in the answer or the rows.
#[sqlx::test(migrations = false)]
async fn no_id_or_refresh_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    for source in [source_of(&s, &seeded), d.pat(3600)] {
        let answer = request(&s.h.state, &d.assertion(source)).await;
        assert_ok(&answer, "a mint");
        for member in ["id_token", "refresh_token", "scope"] {
            assert!(answer.body.get(member).is_none(), "{member}");
        }
        assert!(answer.headers.get(header::SET_COOKIE).is_none());
    }
    let mut admin = s.tdb.admin().await;
    let refresh: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.grant_token t JOIN identity.grant g ON g.id = t.grant_id \
         WHERE g.actor_user_id IS NOT NULL AND (t.refresh_hash IS NOT NULL OR t.refresh_expires_at IS NOT NULL \
         OR g.refresh_expires_at IS NOT NULL OR g.code_hash IS NOT NULL OR g.session_sid IS NOT NULL)",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(refresh, 0);
}

/// C9: the cleanup deletes the delegated tokens expired more than
/// `identity.delegated-tokens.retention-hours` ago and the revoked delegated grants left without
/// one; the service tokens keep their own retention, and nothing of another client goes.
#[sqlx::test(migrations = false)]
async fn cleanup_deletes_expired_delegated_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, vec![(DELEGATED_TOKEN_RETENTION, json!(1))]).await;
    let source = source_of(&s, &seeded);
    let a1 = request(&s.h.state, &d.assertion(source.clone())).await;
    let a2 = request(&s.h.state, &d.assertion(source.clone())).await;
    let (j1, j2) = (jti_of(&token_claims(&s.h, &a1)), jti_of(&token_claims(&s.h, &a2)));
    // The principal is suspended and resumed: the old grant is revoked, a new one holds the next.
    s.h.core
        .change_principal(s.tenant, d.actor, |p| p.status = "INACTIVE".to_owned());
    sweeps::end_user(
        &s.h.state,
        s.tenant_id(),
        d.actor,
        Cutoff::All,
        Reason::UserInactive,
        false,
    )
    .await
    .unwrap();
    s.h.core
        .change_principal(s.tenant, d.actor, |p| p.status = "ACTIVE".to_owned());
    let a3 = request(&s.h.state, &d.assertion(source)).await;
    let j3 = jti_of(&token_claims(&s.h, &a3));
    // A service token of the principal, as old as the delegated ones.
    let grant = GrantClaims::new(
        &d.actor.to_string(),
        &s.tenant.to_string(),
        &d.audience,
        d.now(),
        Uuid::new_v4().to_string(),
    );
    let service = request(&s.h.state, &grant.sign(&d.key).unwrap()).await;
    assert_ok(&service, "a service token");
    let j4 = jti_of(&token_claims(&s.h, &service));
    let mut admin = s.tdb.admin().await;
    let age = |jti: Uuid, minutes: i32| {
        sqlx::query(
            "UPDATE identity.grant_token SET access_expires_at = now() - make_interval(mins => $2) WHERE access_jti = $1",
        )
        .bind(jti)
        .bind(minutes)
    };
    // Past the 1 h retention: the old grant's tokens, the service token and the caller's source.
    for jti in [j1, j2, j4, seeded.jti] {
        age(jti, 120).execute(&mut admin).await.unwrap();
    }
    // Within it: the live grant's token expired 10 minutes ago.
    age(j3, 10).execute(&mut admin).await.unwrap();
    let live_grant = delegated_grants(&s).await[1].id;

    let deleted = crate::service_token::cleanup(&s.h.state).await;
    assert_eq!(
        deleted,
        sql::ServiceTokenCleanup {
            delegated_tokens: 2,
            delegated_grants: 1,
            ..Default::default()
        }
    );
    let left = delegated_grants(&s).await;
    assert_eq!(left.iter().map(|g| g.id).collect::<Vec<_>>(), [live_grant]);
    let count = |jti: Uuid| {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM identity.grant_token WHERE access_jti = $1").bind(jti)
    };
    assert_eq!(
        count(j3).fetch_one(&mut admin).await.unwrap(),
        1,
        "within the retention"
    );
    assert_eq!(
        count(j4).fetch_one(&mut admin).await.unwrap(),
        1,
        "the service retention is 24 h"
    );
    assert_eq!(
        count(seeded.jti).fetch_one(&mut admin).await.unwrap(),
        1,
        "another client's row"
    );
    assert_eq!(
        crate::service_token::cleanup(&s.h.state).await,
        sql::ServiceTokenCleanup::default(),
        "a second pass deletes nothing"
    );
}

/// C18: `delegated-token.issued` once per caller, principal and source type per window; its closed
/// event with the repeats and the last token. Actor the caller with `via` the principal, target
/// the delegated grant; no source `jti` in the event.
#[sqlx::test(migrations = false)]
async fn issues_are_audited_once_per_window_and_source_type_with_repeats(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::audit::coalesce::{DELEGATED_TOKEN_ISSUED, close_due};
    use crate::audit::it::named;

    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let source = source_of(&s, &seeded);
    let mut jtis = Vec::new();
    for _ in 0..3 {
        let answer = request(&s.h.state, &d.assertion(source.clone())).await;
        assert_ok(&answer, "an access-token source");
        jtis.push(jti_of(&token_claims(&s.h, &answer)));
    }
    // A PAT source, and another caller: a window each.
    assert_ok(&request(&s.h.state, &d.assertion(d.pat(3600))).await, "a PAT source");
    let bob = s.user("bob@example.test").await;
    let theirs = s.seed_grant(&bob, CLIENT, None).await;
    let mut claims = d.claims(source_of(&s, &theirs), 30);
    claims.sub = bob.user_id.to_string();
    claims.org_assignment = crate::testing::root_assignment(s.tenant, bob.user_id).to_string();
    assert_ok(
        &request(&s.h.state, &claims.sign(&d.key).unwrap()).await,
        "another caller",
    );

    let events = named(&s, DELEGATED_TOKEN_ISSUED).await;
    assert_eq!(events.len(), 3, "one first event per caller, principal and source type");
    let grant = delegated_grants(&s).await[0].id;
    let first = events
        .iter()
        .find(|e| {
            e["payload"]["actor"]["userId"] == d.caller.to_string()
                && e["payload"]["details"]["source"]["type"] == "access-token"
        })
        .unwrap()
        .clone();
    let payload = &first["payload"];
    assert_eq!(payload["actor"]["type"], "user");
    assert_eq!(
        payload["actor"]["via"],
        json!({ "type": "module", "userId": d.actor.to_string() })
    );
    assert_eq!(
        payload["target"],
        json!({ "type": "grant", "id": grant.to_string(), "name": null })
    );
    let details = &payload["details"];
    assert_eq!(details["tenantModule"], d.install.to_string());
    assert_eq!(details["jti"], jtis[0].to_string());
    assert!(details["exp"].is_string());
    assert_eq!(details["coalescing"]["phase"], "first");
    assert!(details.get("repeats").is_none());
    assert_eq!(first["tenantId"], s.tenant.to_string());
    for event in &events {
        let text = event.to_string();
        assert!(!text.contains(&seeded.jti.to_string()), "no source jti");
        assert!(!text.contains(&theirs.jti.to_string()), "no source jti");
    }

    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.audit_window SET ends_at = now() - interval '1 second'")
        .execute(&mut admin)
        .await
        .unwrap();
    close_due(&s.h.state).await;
    let events = named(&s, DELEGATED_TOKEN_ISSUED).await;
    assert_eq!(events.len(), 6, "each window closed");
    let closed = events
        .iter()
        .find(|e| {
            e["payload"]["actor"]["userId"] == d.caller.to_string()
                && e["payload"]["details"]["source"]["type"] == "access-token"
                && e["payload"]["details"]["coalescing"]["phase"] == "closed"
        })
        .unwrap();
    let details = &closed["payload"]["details"];
    assert_eq!(details["repeats"], 2);
    assert_eq!(details["jti"], jtis[2].to_string(), "the window's last token");
    assert_eq!(details["coalescing"]["firstEventId"], first["eventId"]);
    assert_eq!(closed["payload"]["actor"]["via"]["userId"], d.actor.to_string());
    let windows: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.audit_window")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(windows, 0);
}

/// C16: the revoke cascade (spec p1/09b's revoke procedure).
mod revoke {
    use super::*;

    /// `user-inactive` of the principal or of the caller revokes the delegated grants where that
    /// user is the actor or the user, with a marker for each live token.
    #[sqlx::test(migrations = false)]
    async fn user_inactive_revokes_delegated_grants_as_subject_and_actor(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let (s, d, seeded) = db(pool, connect, Vec::new()).await;
        let source = source_of(&s, &seeded);
        let first = request(&s.h.state, &d.assertion(source.clone())).await;
        let pat = request(&s.h.state, &d.assertion(d.pat(3600))).await;
        let jtis = [jti_of(&token_claims(&s.h, &first)), jti_of(&token_claims(&s.h, &pat))];
        // The principal leaves `ACTIVE`: the user rule ends its delegated grants, as actor.
        s.h.core
            .change_principal(s.tenant, d.actor, |p| p.status = "INACTIVE".to_owned());
        let ended = sweeps::user_rule(&s.h.state, s.tenant_id(), d.actor).await.unwrap();
        assert_eq!(ended.grants, 2);
        let markers = s.marker_subjects().await;
        for jti in jtis {
            assert!(markers.contains(&marker(jti)), "a marker for each token");
        }
        let all = delegated_grants(&s).await;
        assert!(
            all.iter()
                .all(|g| !g.live && g.reason.as_deref() == Some("user-inactive"))
        );
        assert!(live(&s, seeded.grant).await, "the caller's own grant stays");

        // A resume, a new token, then the caller leaves `ACTIVE`: as user.
        s.h.core
            .change_principal(s.tenant, d.actor, |p| p.status = "ACTIVE".to_owned());
        let again = request(&s.h.state, &d.assertion(source)).await;
        assert_ok(&again, "after the resume");
        let jti = jti_of(&token_claims(&s.h, &again));
        s.h.core
            .change_principal(s.tenant, d.caller, |p| p.status = "INACTIVE".to_owned());
        sweeps::user_rule(&s.h.state, s.tenant_id(), d.caller).await.unwrap();
        assert!(delegated_grants(&s).await.iter().all(|g| !g.live));
        assert!(!live(&s, seeded.grant).await);
        assert!(s.marker_subjects().await.contains(&marker(jti)));
        // Another reason never reaches the actor's delegated grants.
        s.h.core
            .change_principal(s.tenant, d.caller, |p| p.status = "ACTIVE".to_owned());
        let fresh = s
            .seed_grant(&s.h.core.principal_of(s.tenant, d.caller), CLIENT, None)
            .await;
        assert_ok(
            &request(&s.h.state, &d.assertion(source_of(&s, &fresh))).await,
            "a new mint",
        );
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, d.actor).await.unwrap();
        let mut revocations = Revocations::new();
        revocations
            .revoke(
                &s.h.state.outbox,
                &mut tx,
                &lock,
                Selector::User,
                Reason::PasswordChange,
            )
            .await
            .unwrap();
        revocations.commit(&s.h.state.outbox, tx).await.unwrap();
        assert_eq!(delegated_grants(&s).await.iter().filter(|g| g.live).count(), 1);
    }

    /// Revoking a source grant (here RFC 7009 revocation's reason) revokes the delegated grants
    /// whose source is one of its tokens, and only those.
    #[sqlx::test(migrations = false)]
    async fn revoking_a_source_grant_revokes_its_delegated_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, d, seeded) = db(pool, connect, Vec::new()).await;
        let caller = s.h.core.principal_of(s.tenant, d.caller);
        let other = s.seed_grant(&caller, CLIENT, None).await;
        let one = request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await;
        assert_ok(
            &request(&s.h.state, &d.assertion(source_of(&s, &other))).await,
            "another source",
        );
        assert_ok(&request(&s.h.state, &d.assertion(d.pat(3600))).await, "a PAT source");
        let jti = jti_of(&token_claims(&s.h, &one));
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, d.caller).await.unwrap();
        let mut revocations = Revocations::new();
        let revoked = revocations
            .revoke(
                &s.h.state.outbox,
                &mut tx,
                &lock,
                Selector::Grant(seeded.grant),
                Reason::ClientRevoke,
            )
            .await
            .unwrap();
        revocations.commit(&s.h.state.outbox, tx).await.unwrap();
        assert_eq!(revoked, 2, "the source grant and its delegated grant");
        let all = delegated_grants(&s).await;
        let sourced: Vec<_> = all.iter().filter(|g| g.source_ref == seeded.jti.to_string()).collect();
        assert_eq!(sourced.len(), 1);
        assert_eq!(
            (sourced[0].live, sourced[0].reason.as_deref()),
            (false, Some("client-revoke"))
        );
        assert_eq!(
            all.iter().filter(|g| g.live).count(),
            2,
            "the other sources' grants stay"
        );
        assert!(s.marker_subjects().await.contains(&marker(jti)));
    }

    /// A tenant leaving `ACTIVE` ends the delegated grants through the tenant sweep.
    #[sqlx::test(migrations = false)]
    async fn a_tenant_sweep_revokes_delegated_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, d, seeded) = db(pool, connect, Vec::new()).await;
        let answer = request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await;
        assert_ok(&answer, "a mint");
        let jti = jti_of(&token_claims(&s.h, &answer));
        let swept = sweeps::tenant_rule(&s.h.state, s.tenant, None, &()).await.unwrap();
        assert_eq!(swept.failed, 0);
        let all = delegated_grants(&s).await;
        assert_eq!(all.len(), 1);
        assert_eq!(
            (all[0].live, all[0].reason.as_deref()),
            (false, Some("tenant-inactive"))
        );
        assert!(!live(&s, seeded.grant).await);
        assert!(s.marker_subjects().await.contains(&marker(jti)));
        // The principal alone holds a delegated grant (as actor) when its caller holds no other:
        // the holders' listing names it too.
        let mut admin = s.tdb.admin().await;
        let holders: Vec<Uuid> = {
            sqlx::query(
                "UPDATE identity.grant SET revoked_at = NULL, revoke_reason = NULL WHERE actor_user_id IS NOT NULL",
            )
            .execute(&mut admin)
            .await
            .unwrap();
            let mut tx =
                s.h.state
                    .db
                    .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let users = sql::grant_holders(&mut tx, sql::Holders::All).await.unwrap();
            tx.commit().await.unwrap();
            users
        };
        assert!(holders.contains(&d.actor) && holders.contains(&d.caller), "{holders:?}");
    }
}

// ---- kn-dev spec p8/07 C21: a resource token as a delegation source --------------------------

/// Binds `seeded`'s grant to a new "Sales" assignment of the caller: the assignment and its node.
async fn bind_to_sales(s: &Stack, d: &Delegator, seeded: &Seeded) -> (Uuid, Uuid) {
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, d.caller, node, "Sales", &[]);
    sqlx::query("UPDATE identity.grant SET org_assignment_id = $2, org_node_id = $3 WHERE id = $1")
        .bind(seeded.grant)
        .bind(team)
        .bind(node)
        .execute(&mut s.tdb.admin().await)
        .await
        .unwrap();
    (team, node)
}

/// Kn-dev spec p9/02 R18: the delegated token carries the source grant's binding and its
/// profile, re-read from core under the locks; the delegated grant row holds it.
#[sqlx::test(migrations = false)]
async fn carries_the_source_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, mut d, seeded) = db(pool, connect, Vec::new()).await;
    let (team, node) = bind_to_sales(&s, &d, &seeded).await;
    d.assignment = team;
    let answer = request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await;
    assert_ok(&answer, "the source's assignment");
    let claims = token_claims(&s.h, &answer);
    assert_eq!(claims["org_assignment"], team.to_string());
    assert_eq!(claims["org_node"], node.to_string());
    assert_eq!(claims["profile_name"], "Sales");
    let bound: Uuid =
        sqlx::query_scalar("SELECT org_assignment_id FROM identity.grant WHERE actor_user_id IS NOT NULL")
            .fetch_one(&mut s.tdb.admin().await)
            .await
            .unwrap();
    assert_eq!(bound, team);
}

/// Kn-dev spec p9/02 R18: a request whose `org_assignment` is not the source grant's, or names a
/// suspended assignment, is refused and mints nothing.
#[sqlx::test(migrations = false)]
async fn refuses_a_source_binding_that_differs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, mut d, seeded) = db(pool, connect, Vec::new()).await;
    let (team, _) = bind_to_sales(&s, &d, &seeded).await;
    // The caller's root assignment, not the source's.
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await,
        "another assignment",
    );
    d.assignment = Uuid::now_v7();
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await,
        "an unknown assignment",
    );
    d.assignment = team;
    s.h.core.suspend_assignment(team, jiff::Timestamp::now());
    assert_refused(
        &request(&s.h.state, &d.assertion(source_of(&s, &seeded))).await,
        "a suspended assignment",
    );
    assert_eq!(delegated_tokens(&s).await, 0);
}

/// Kn-dev spec p9/02 R22: an access token revoked by token (a switch) is no source, though its
/// grant lives on.
#[sqlx::test(migrations = false)]
async fn refuses_a_token_revoked_by_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, d, seeded) = db(pool, connect, Vec::new()).await;
    let source = source_of(&s, &seeded);
    sqlx::query(
        "UPDATE identity.grant_token SET revoked_at = now(), revoke_reason = 'assignment-switch' WHERE access_jti = $1",
    )
    .bind(seeded.jti)
    .execute(&mut s.tdb.admin().await)
    .await
    .unwrap();
    assert_refused(
        &request(&s.h.state, &d.assertion(source)).await,
        "a token revoked by token",
    );
    assert_eq!(delegated_tokens(&s).await, 0);
}

fn oauth_resource(install: Uuid, principal: Uuid) -> crate::core_client::OauthResource {
    crate::core_client::OauthResource {
        resource: "https://kelta.example.test/acme/modules/kn-mcp".into(),
        module_id: "kn-mcp".into(),
        install_id: install,
        principal_id: principal,
        title: "Acme MCP".into(),
        permission: "KN_MCP__USE".into(),
        caller_holds: None,
    }
}

/// C21: a resource token whose resource the request claims is admitted for the install whose
/// principal acts.
#[test]
fn resource_source_admitted_for_its_install() {
    let uri = "https://kelta.example.test/acme/modules/kn-mcp";
    assert_eq!(resource_binding(Some(uri), Some(uri)), Ok(Some(uri)));
    let (install, principal) = (Uuid::now_v7(), Uuid::now_v7());
    assert_eq!(
        resource_install(&oauth_resource(install, principal), principal, install),
        Ok(())
    );
}

/// C21: another install's route, another principal or another URI is refused.
#[test]
fn resource_source_of_another_install_refused() {
    let (install, principal) = (Uuid::now_v7(), Uuid::now_v7());
    let route = oauth_resource(install, principal);
    assert_eq!(
        resource_install(&route, principal, Uuid::now_v7()),
        Err(Refusal::InvalidGrant("source_resource_install"))
    );
    assert_eq!(
        resource_install(&route, Uuid::now_v7(), install),
        Err(Refusal::InvalidGrant("source_resource_install"))
    );
    let uri = "https://kelta.example.test/acme/modules/kn-mcp";
    assert_eq!(
        resource_binding(Some(uri), Some("https://kelta.example.test/acme/modules/other")),
        Err(Refusal::InvalidGrant("source_resource_mismatch"))
    );
}

/// C21: a `claims.resource` for a source that is not a resource token, or a resource token
/// without one, is `invalid_grant`.
#[test]
fn resource_claim_without_a_resource_token_refused() {
    let uri = "https://kelta.example.test/acme/modules/kn-mcp";
    assert_eq!(
        resource_binding(None, Some(uri)),
        Err(Refusal::InvalidGrant("source_resource_claim"))
    );
    assert_eq!(
        resource_binding(Some(uri), None),
        Err(Refusal::InvalidGrant("source_resource_unclaimed"))
    );
    assert_eq!(resource_binding(None, None), Ok(None));
}

/// C21 keeps p5/01 C8 (11): a third-party or narrowed source without a resource is refused.
#[test]
fn third_party_source_still_refused() {
    let mut third = crate::consent::tests::app_client(crate::clients::ClientType::Public, true);
    third.first_party = false;
    let scope = vec!["openid".to_owned(), "api".to_owned()];
    assert_eq!(
        first_party_source(Some(&third), &scope),
        Err(Refusal::InvalidGrant("source_third_party"))
    );
    assert_eq!(
        first_party_source(None, &scope),
        Err(Refusal::InvalidGrant("source_client"))
    );
    let mut first = third.clone();
    first.first_party = true;
    first.app = None;
    first.api_access = true;
    let identity = vec!["openid".to_owned()];
    assert!(first_party_source(Some(&first), &identity).is_ok());
    first.api_access = false;
    assert_eq!(
        first_party_source(Some(&first), &identity),
        Err(Refusal::InvalidGrant("source_narrowed"))
    );
}
