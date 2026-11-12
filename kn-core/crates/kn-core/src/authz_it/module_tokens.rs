//! Core's principal-token client (kn-dev spec p4/02 C20, C22), against a stand-in of
//! kn-identity's `POST /internal/oauth2/token`.

use std::time::{Duration, Instant};

use core_modules::call::CallKind;
use core_modules::ring::Purpose;
use core_modules::token::{TokenError, TokenFor};
use kn_nats::{Delivery, Received};
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::module_calls::{
    Answer, Fixture, INTERNAL_TOKEN, ISSUER_BASE, action, https_module, install, limits, token_answer, value,
    verified_claims,
};

fn who(install: Uuid, principal: Uuid) -> TokenFor<'static> {
    TokenFor {
        install,
        principal,
        tenant_id: Uuid::from_u128(3),
        tenant_slug: "t1",
    }
}

fn inval(subject: &str) -> Delivery {
    Delivery::Message(Received {
        subject: subject.to_owned(),
        payload: bytes::Bytes::new(),
        owner: kn_nats::Owner::Platform,
        message_id: None,
        outbox_seq: None,
        stream_seq: 1,
    })
}

fn form(body: &[u8]) -> Vec<(String, String)> {
    url::form_urlencoded::parse(body).into_owned().collect()
}

/// C19, C20: the request is RFC 7523 §2.1 with `KN_INTERNAL_TOKEN`, and its assertion is signed by
/// the `principal-grant` ring with the claims kn-identity checks.
#[sqlx::test(migrations = false)]
async fn the_grant_request_is_signed_with_the_principal_grant_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let (install, principal) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let token = f.tokens.token(&who(install, principal)).await.unwrap();
    assert_eq!(token.expose(), "principal-token-canary-1");
    let [seen] = f.identity.requests().try_into().unwrap();
    assert!(seen.head.starts_with("POST /internal/oauth2/token "), "{}", seen.head);
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {INTERNAL_TOKEN}")));
    assert_eq!(
        seen.header("content-type").as_deref(),
        Some("application/x-www-form-urlencoded")
    );
    let fields = form(&seen.body);
    let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["grant_type", "assertion"], "no other parameter");
    assert_eq!(fields[0].1, kn_jose::grant::JWT_BEARER);
    let decoded = kn_jose::jws::decode(&fields[1].1, 16_384).unwrap();
    assert_eq!(decoded.header["typ"], "kn-principal-grant+jwt");
    assert_eq!(decoded.header["alg"], "ES256");
    let claims = verified_claims(&f.rings, Purpose::PrincipalGrant, &fields[1].1);
    assert_eq!(claims["iss"], "kn-core");
    assert_eq!(claims["sub"], principal.to_string());
    assert_eq!(claims["aud"], format!("{ISSUER_BASE}/t1"));
    assert_eq!(claims["tenant_id"], Uuid::from_u128(3).to_string());
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 30);
    // A module-call key does not verify it: the rings are separate.
    let module_call = f.rings.ring(Purpose::ModuleCall).unwrap();
    assert!(
        module_call
            .keys()
            .get(decoded.header["kid"].as_str().unwrap())
            .is_none()
    );
}

/// C22: a token is reused until half its lifetime is left, then replaced.
#[sqlx::test(migrations = false)]
async fn reuses_until_half_life(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    f.identity.answer(token_answer("short-lived", 2));
    let for_install = who(Uuid::from_u128(1), Uuid::from_u128(2));
    for _ in 0..3 {
        f.tokens.token(&for_install).await.unwrap();
    }
    assert_eq!(f.identity.requests().len(), 1);
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    f.tokens.token(&for_install).await.unwrap();
    assert_eq!(f.identity.requests().len(), 2);
}

/// C22: one request per install is in flight; another install mints its own.
#[sqlx::test(migrations = false)]
async fn one_request_in_flight_per_install(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let mut slow = token_answer("slow", 900);
    slow.delay = Duration::from_millis(300);
    f.identity.answer(slow);
    let a = who(Uuid::from_u128(1), Uuid::from_u128(2));
    let b = who(Uuid::from_u128(4), Uuid::from_u128(5));
    let (r1, r2, r3, r4) = tokio::join!(
        f.tokens.token(&a),
        f.tokens.token(&a),
        f.tokens.token(&a),
        f.tokens.token(&b)
    );
    for result in [r1, r2, r3, r4] {
        result.unwrap();
    }
    assert_eq!(f.identity.requests().len(), 2);
}

/// C22: the entry goes on `kn.inval.principal.<userId>`, on `reloaded`, on the install's change
/// and on a `401` from kn-identity; a token is cached only while invalidations are followed.
#[sqlx::test(migrations = false)]
async fn dropped_on_principal_invalidation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let (install, principal) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let mints = || f.identity.requests().len();
    f.tokens.token(&who(install, principal)).await.unwrap();
    assert_eq!(f.tokens.len(), 1);
    f.tokens
        .on_inval(&inval(&format!("kn.inval.principal.{}", Uuid::from_u128(9))));
    assert_eq!(f.tokens.len(), 1, "another principal's invalidation keeps it");
    f.tokens.on_inval(&inval(&format!("kn.inval.principal.{principal}")));
    assert!(f.tokens.is_empty());
    f.tokens.token(&who(install, principal)).await.unwrap();
    assert_eq!(mints(), 2);
    f.tokens.on_inval(&Delivery::Reloaded);
    assert!(f.tokens.is_empty());
    f.tokens.token(&who(install, principal)).await.unwrap();
    f.tokens.drop_install(install);
    assert!(f.tokens.is_empty());
    // A 401 from kn-identity drops the entry and fails.
    f.tokens.token(&who(install, principal)).await.unwrap();
    let mut refused = token_answer("", 0);
    refused.status = 401;
    f.tokens.drop_all();
    f.identity.answer(refused);
    assert_eq!(
        f.tokens.token(&who(install, principal)).await.unwrap_err(),
        TokenError::Unavailable
    );
    assert!(f.tokens.is_empty());
}

/// C22: a client that does not follow invalidations yet caches nothing.
#[sqlx::test(migrations = false)]
async fn nothing_is_cached_until_invalidations_are_followed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let fresh = core_modules::token::TokenClient::new(
        &url::Url::parse(&format!("http://127.0.0.1:{}", f.identity.port)).unwrap(),
        kn_config::Secret::new(INTERNAL_TOKEN.to_owned()),
        ISSUER_BASE,
        f.rings.clone(),
        f.settings.clone(),
        core_modules::token::Metrics::global(),
    )
    .unwrap();
    let for_install = who(Uuid::from_u128(1), Uuid::from_u128(2));
    fresh.token(&for_install).await.unwrap();
    fresh.token(&for_install).await.unwrap();
    assert!(fresh.is_empty());
    assert_eq!(f.identity.requests().len(), 2);
}

/// C22: a refused, failed or malformed answer fails the call as `MODULE_TOKEN_UNAVAILABLE`
/// (transient), and the call is never sent without its token.
#[sqlx::test(migrations = false)]
async fn a_failed_request_fails_the_call_transiently_without_sending_it(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, Vec::new()).await;
    let module = https_module(Answer::ok("{}")).await;
    f.allow(module.port).await;
    let base = format!("https://localhost:{}", module.port);
    let calls = f.calls();
    let mut refused = Answer::ok(r#"{"error":"invalid_grant"}"#);
    refused.status = 400;
    let mut oversized = token_answer(&"x".repeat(9 * 1024), 900);
    oversized.status = 200;
    for answer in [refused, Answer::ok("not json"), token_answer("t", 0), oversized] {
        f.identity.answer(answer);
        let error = calls
            .send(&install(&base), action(CallKind::Action), limits())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "MODULE_TOKEN_UNAVAILABLE");
        assert!(error.is_transient());
    }
    assert!(module.requests().is_empty());
    // A call that needs no token is still sent.
    calls
        .send(&install(&base), action(CallKind::Health), limits())
        .await
        .unwrap();
    assert_eq!(module.requests().len(), 1);
}

/// C22, rule 8: the request's deadline is `modules.principal-token.timeout-ms`.
#[sqlx::test(migrations = false)]
async fn timeout_is_enforced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, vec![value(core_modules::token::TIMEOUT, json!(500))]).await;
    let mut slow = token_answer("slow", 900);
    slow.delay = Duration::from_secs(5);
    f.identity.answer(slow);
    let started = Instant::now();
    let error = f
        .tokens
        .token(&who(Uuid::from_u128(1), Uuid::from_u128(2)))
        .await
        .unwrap_err();
    assert_eq!(error, TokenError::Unavailable);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}
