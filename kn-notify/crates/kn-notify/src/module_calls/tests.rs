//! Core's signed native calls against the served module protocol (kn-dev spec p4/07 C15, C18,
//! spec p4/02 M1–M14), with the core stand-in of `api::tests`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::api::{
    HEALTH_PATH,
    tests::{Native, Stack, native_claims},
};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn health(tenant: Uuid) -> Native<'static> {
    Native {
        method: Method::GET,
        path: HEALTH_PATH,
        tenant: Some(tenant),
        body: None,
        idempotency_key: None,
        caller: None,
    }
}

async fn status(request: reqwest::RequestBuilder) -> (StatusCode, String) {
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.text().await.unwrap())
}

/// The claims `stack.native` signs for `call` in tenant a, to tamper with.
fn claims(call: &Native<'_>) -> kn_jose::call::CallClaims {
    native_claims(call, "alpha")
}

/// M1–M13 on kn-notify's native base: every refused call is `401` with no body, and a refused
/// call writes nothing.
#[sqlx::test(migrations = false)]
async fn m1_to_m12_on_the_native_base(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let call = health(stack.core.a);
    let (ok, body) = status(stack.native(&call)).await;
    assert_eq!((ok, body.as_str()), (StatusCode::OK, r#"{"status":"ok"}"#));
    let key = &stack.module_key;
    let sign = |claims: &kn_jose::call::CallClaims| claims.sign(key).unwrap();
    let mut refused: Vec<(&str, reqwest::RequestBuilder)> = Vec::new();
    refused.push((
        "no credential",
        stack.http.get(format!("{}{HEALTH_PATH}", stack.served.url)),
    ));
    refused.push(("not a JWS", stack.native_with(&call, "not.a.jws")));
    let mut wrong = claims(&call);
    wrong.aud = "kn-native://kn-other".to_owned();
    refused.push(("aud", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    wrong.iss = "https://other.test/api/modules".to_owned();
    refused.push(("iss", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    wrong.sub = "kn-other".to_owned();
    refused.push(("sub", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    wrong.iat -= 600;
    wrong.exp -= 600;
    refused.push(("expired", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    wrong.htm = "POST".to_owned();
    refused.push(("htm", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    wrong.htu = format!("{NATIVE_BASE}/ports/kn-notify.send/send");
    refused.push(("htu", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    wrong.body_sha256 = kn_jose::sha256_b64url(b"{}");
    refused.push(("body", stack.native_with(&call, &sign(&wrong))));
    let keyed = Native {
        idempotency_key: Some("k-1"),
        ..call.clone()
    };
    let token = sign(&claims(&call));
    refused.push(("idk", stack.native_with(&keyed, &token)));
    refused.push((
        "access token",
        stack
            .native_with(&call, &sign(&claims(&call)))
            .header("kn-access-token", "a-user-token"),
    ));
    let mut wrong = claims(&call);
    wrong.tenant_slug = Some("beta".to_owned());
    refused.push(("slug", stack.native_with(&call, &sign(&wrong))));
    let mut wrong = claims(&call);
    let unknown = Uuid::now_v7().to_string();
    wrong.tenant_id = Some(unknown);
    refused.push(("unknown tenant", stack.native_with(&call, &sign(&wrong))));
    let (other, _) = kn_jose::SigningKey::generate().unwrap();
    refused.push((
        "unknown kid",
        stack.native_with(&call, &claims(&call).sign(&other).unwrap()),
    ));
    for (check, request) in refused {
        assert_eq!(
            status(request).await,
            (StatusCode::UNAUTHORIZED, String::new()),
            "{check}"
        );
    }
    // M11: one assertion is admitted once.
    let token = sign(&claims(&call));
    assert_eq!(
        status(stack.native_with(&call, &token)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        status(stack.native_with(&call, &token)).await.0,
        StatusCode::UNAUTHORIZED,
        "replayed jti"
    );
    // The rest of M13: a tenant that is not ACTIVE is refused.
    stack.core.active.store(false, Ordering::SeqCst);
    assert_eq!(
        status(stack.native(&call)).await.0,
        StatusCode::UNAUTHORIZED,
        "inactive tenant"
    );
    stack.core.active.store(true, Ordering::SeqCst);
    // A tenant call never reaches another tenant: b's call is b's.
    assert_eq!(
        status(stack.native(&health(stack.core.b))).await.0,
        StatusCode::OK
    );
    stack.stop().await;
}

/// The keys: an unknown `kid` refetches core's set once, a rotation's set replaces the old (a
/// `kid` no longer listed is refused), the `ConfigChanged` refresh reads the new set, and while
/// no set can be read the call is `503` with `Retry-After: 1`. A failed refresh keeps the set.
#[sqlx::test(migrations = false)]
async fn keys_refetch_on_config_changed_and_unknown_kid(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let call = health(stack.core.a);
    let calls = stack.api.calls.clone();
    let reads = || stack.core.jwks_reads.load(Ordering::SeqCst);
    // The first call loads the set.
    assert_eq!(status(stack.native(&call)).await.0, StatusCode::OK);
    assert_eq!(reads(), 1);
    let first = stack.module_key.public_key().kid().to_owned();
    assert_eq!(calls.kids(), vec![first.clone()]);
    assert_eq!(status(stack.native(&call)).await.0, StatusCode::OK);
    // A rotation: the new kid refetches once and is admitted; the old one is dropped.
    let (second, _) = kn_jose::SigningKey::generate().unwrap();
    *stack.core.module_keys.lock().unwrap() = vec![second.public_key().clone()];
    let before = reads();
    let token = claims(&call).sign(&second).unwrap();
    assert_eq!(
        status(stack.native_with(&call, &token)).await.0,
        StatusCode::OK
    );
    assert_eq!(reads(), before + 1);
    assert_eq!(calls.kids(), vec![second.public_key().kid().to_owned()]);
    let old = claims(&call).sign(&stack.module_key).unwrap();
    assert_eq!(
        status(stack.native_with(&call, &old)).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        reads(),
        before + 1,
        "an unknown kid refetches at most once per 10 s"
    );
    // ConfigChanged of module-signing-keys refreshes at once, whatever the interval.
    let (third, _) = kn_jose::SigningKey::generate().unwrap();
    *stack.core.module_keys.lock().unwrap() = vec![third.public_key().clone()];
    calls.refresh().await.unwrap();
    assert_eq!(calls.kids(), vec![third.public_key().kid().to_owned()]);
    let token = claims(&call).sign(&third).unwrap();
    assert_eq!(
        status(stack.native_with(&call, &token)).await.0,
        StatusCode::OK
    );
    // A failed refresh keeps the set.
    stack.core.jwks_down.store(true, Ordering::SeqCst);
    assert!(calls.refresh().await.is_err());
    assert_eq!(calls.kids(), vec![third.public_key().kid().to_owned()]);
    assert_eq!(
        status(stack.native_with(&call, &claims(&call).sign(&third).unwrap()))
            .await
            .0,
        StatusCode::OK
    );
    // No set and no core: 503 with Retry-After: 1, and no body.
    let unreachable = Calls::with_deadline(
        core_client::Client::new(
            url::Url::parse("http://127.0.0.1:9/").unwrap(),
            kn_config::Secret::new("internal-test-token".to_owned()),
        )
        .unwrap(),
        stack.api.settings.clone(),
        std::time::Duration::from_millis(500),
    );
    let token = claims(&call).sign(&third).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    assert_eq!(unreachable.admit(&headers).await, Err(Refused::Unavailable));
    assert!(unreachable.kids().is_empty());
    let response = Refused::Unavailable.into_response();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    stack.stop().await;
}

/// One raw request: the head, then `prefix` of a body that never ends. The answer's status line.
async fn raw(stack: &Stack, authorization: Option<&str>) -> String {
    let address = stack
        .served
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut head = format!(
        "POST {} HTTP/1.1\r\nhost: {address}\r\ncontent-type: application/json\r\ncontent-length: 1000000\r\n",
        crate::ports::PATH
    );
    if let Some(value) = authorization {
        head.push_str(&format!("authorization: {value}\r\n"));
    }
    head.push_str("\r\n{\"callId\":");
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut answer = vec![0; 1024];
    let read = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut answer))
        .await
        .expect("a refused call answers before its body")
        .unwrap();
    String::from_utf8_lossy(&answer[..read])
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// C18: a call refused by M1–M3 (no credential, not a JWS, an unknown `kid`) is answered from
/// its headers: the body, which never ends here, is not read.
#[sqlx::test(migrations = false)]
async fn a_refused_call_reads_no_body(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = json!({});
    let call = Native::post(crate::ports::PATH, stack.core.a, &body);
    let (other, _) = kn_jose::SigningKey::generate().unwrap();
    let unknown = format!("Bearer {}", claims(&call).sign(&other).unwrap());
    for authorization in [
        None,
        Some("Bearer not.a.jws"),
        Some("Basic a2VsdGE="),
        Some(unknown.as_str()),
    ] {
        assert_eq!(
            raw(&stack, authorization).await,
            "HTTP/1.1 401 Unauthorized"
        );
    }
    stack.stop().await;
}

/// C15, C23: `scope: platform` is only a native credential test's; a tenant call there is
/// refused, and a platform-scope claim on any other route is refused.
#[sqlx::test(migrations = false)]
async fn platform_scope_only_on_credential_tests(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let call = health(stack.core.a);
    let mut platform = claims(&call);
    platform.tenant_id = None;
    platform.tenant_slug = None;
    platform.scope = Some("platform".to_owned());
    let token = platform.sign(&stack.module_key).unwrap();
    assert_eq!(
        status(stack.native_with(&call, &token)).await,
        (StatusCode::UNAUTHORIZED, String::new())
    );
    let body: Value = json!({"to": "ada@example.com"});
    for path in [crate::ports::PATH, crate::tools::PATH, crate::api::JOB_PATH] {
        let call = Native::post(path, stack.core.a, &body);
        let mut platform = claims(&call);
        platform.tenant_id = None;
        platform.tenant_slug = None;
        platform.scope = Some("platform".to_owned());
        let token = platform.sign(&stack.module_key).unwrap();
        assert_eq!(
            status(stack.native_with(&call, &token)).await,
            (StatusCode::UNAUTHORIZED, String::new()),
            "{path}"
        );
    }
    // The credential test with a tenant is admitted (kn-dev spec p5/12 C11): this body is not a
    // credential test, so it is `400`, never a send.
    let call = Native::post(crate::api::CREDENTIAL_TEST_PATH, stack.core.a, &body);
    assert_eq!(status(stack.native(&call)).await.0, StatusCode::BAD_REQUEST);
    let mut admin = stack.store.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    stack.stop().await;
}
