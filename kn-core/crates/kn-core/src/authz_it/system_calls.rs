//! Kn-dev spec p4/07 C9 on the core process as `serve` wires it: `POST /internal/port-calls`,
//! the port broker's route for system modules. The caller and the tenant come from a
//! `Kn-System-Call` signed with kn-identity's ring, verified with kn-identity's JWKS (a stand-in
//! here, serving kn-protocol's test-only RSA key of `system-call-vectors.json`), never from the
//! body or the internal token. The provider is a native stand-in of kn-notify's port.

use axum::response::IntoResponse as _;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kn_jose::system_call::{SystemCallClaims, SystemCallKey};

use super::*;

const PATH: &str = "/internal/port-calls";
const PORT: &str = "kn-notify.send";

/// kn-protocol `schemas/modules/system-call-vectors.json`, vendored (9083502).
fn vectors() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/system-call-vectors.json")).unwrap()
}

/// DER of one unsigned big-endian INTEGER.
fn der_integer(bytes: &[u8], out: &mut Vec<u8>) {
    let mut value: Vec<u8> = bytes.iter().copied().skip_while(|b| *b == 0).collect();
    if value.first().is_none_or(|b| b & 0x80 != 0) {
        value.insert(0, 0);
    }
    out.push(0x02);
    der_length(value.len(), out);
    out.extend_from_slice(&value);
}

fn der_length(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(u8::try_from(len).unwrap());
    } else {
        let bytes: Vec<u8> = len.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
        out.push(0x80 | u8::try_from(bytes.len()).unwrap());
        out.extend_from_slice(&bytes);
    }
}

/// The vectors' test-only key as kn-identity holds its ring: a PKCS#1 `RSAPrivateKey`.
fn signing_key() -> SystemCallKey {
    let all = vectors();
    let jwk = &all["key"];
    let mut body = Vec::new();
    der_integer(&[0], &mut body);
    for member in ["n", "e", "d", "p", "q", "dp", "dq", "qi"] {
        der_integer(
            &URL_SAFE_NO_PAD.decode(jwk[member].as_str().unwrap()).unwrap(),
            &mut body,
        );
    }
    let mut der = vec![0x30];
    der_length(body.len(), &mut der);
    der.extend_from_slice(&body);
    let kid = all["jwks"]["keys"][0]["kid"].as_str().unwrap().to_owned();
    SystemCallKey::from_pkcs1_der(&kn_config::Secret::new(der), kid).unwrap()
}

/// A `Kn-System-Call` from `module_id` in `tenant` for `body`, with `jti`.
pub(super) fn system_call(module_id: &str, tenant: Uuid, body: &[u8], jti: Uuid) -> String {
    let now = jiff::Timestamp::now().as_second();
    SystemCallClaims::bind(
        module_calls::ISSUER_BASE,
        module_id,
        &tenant.to_string(),
        body,
        now,
        30,
        jti.to_string(),
    )
    .unwrap()
    .sign(&signing_key())
    .unwrap()
}

/// kn-identity's internal listener: `GET /internal/jwks` behind the internal token; how many
/// times it was read.
pub(super) async fn identity() -> (url::Url, Arc<Mutex<usize>>) {
    let reads = Arc::new(Mutex::new(0_usize));
    let counted = reads.clone();
    let jwks = vectors()["jwks"].clone();
    let app = axum::Router::new().route(
        "/internal/jwks",
        axum::routing::get(move |headers: axum::http::HeaderMap| {
            let (counted, jwks) = (counted.clone(), jwks.clone());
            async move {
                let bearer = headers.get("authorization").and_then(|v| v.to_str().ok());
                if bearer != Some(&format!("Bearer {TOKEN}")) {
                    return axum::http::StatusCode::UNAUTHORIZED.into_response();
                }
                *counted.lock().unwrap() += 1;
                axum::Json(jwks).into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (url::Url::parse(&format!("http://{addr}/")).unwrap(), reads)
}

/// kn-notify's native port: `POST /modules/kn-notify/ports/kn-notify.send/send` answers a queued
/// message and records each request's headers and body.
async fn provider() -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    let app = axum::Router::new().route(
        "/modules/kn-notify/ports/kn-notify.send/send",
        axum::routing::post(move |headers: axum::http::HeaderMap, body: axum::Json<Value>| {
            let kept = kept.clone();
            async move {
                let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
                kept.lock().unwrap().push(json!({
                    "authorization": header("authorization"),
                    "accessToken": header("kn-access-token"),
                    "idempotencyKey": header("idempotency-key"),
                    "body": body.0,
                }));
                axum::Json(json!({"output": {"id": "m-1", "status": "QUEUED", "locale": "en", "replayed": false}}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/modules/kn-notify"), seen)
}

/// The core process with kn-identity's keys at the stand-in and kn-notify's native port. The
/// seeded kn-identity (`1.1.0`) requires `kn-notify.send`, which kn-notify's registered `2.0.0`
/// provides natively.
async fn harness(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) -> (Harness, Arc<Mutex<usize>>, Arc<Mutex<Vec<Value>>>) {
    let (identity, reads) = identity().await;
    let (address, seen) = provider().await;
    let native = core_modules::native::NativeAddresses::of([("kn-notify", address.as_str())]).unwrap();
    let h = Harness::with_identity(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://platform.example.test\"")],
        identity,
        native,
    )
    .await;
    (h, reads, seen)
}

fn body(extra: Value) -> Vec<u8> {
    let mut body = json!({"port": PORT, "op": "send",
        "input": {"to": "ada@example.com", "templateKey": "user.invite"},
        "idempotencyKey": "intent-1"});
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    body.to_string().into_bytes()
}

/// One call: `token`, then `system_call` when given, and the exact `body` bytes.
async fn post(
    h: &Harness,
    token: Option<&str>,
    system_call: Option<&str>,
    body: &[u8],
) -> (StatusCode, String, Option<String>) {
    let mut request = h
        .http
        .post(h.running.url(PATH))
        .header("content-type", "application/json")
        .body(body.to_vec());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(call) = system_call {
        request = request.header("kn-system-call", call);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    (status, response.text().await.unwrap(), cache)
}

/// C9 (1), (2), (4): the internal token alone names no caller; a call without a system call, with
/// another body's digest or a replayed `jti` is `401` with no body; a caller whose seeded manifest
/// does not require the port, or that is not a distribution module, is `403 PORT_NOT_DECLARED`.
#[sqlx::test(migrations = false)]
async fn port_calls_need_the_token_and_a_requiring_system_module(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, reads, seen) = harness(pool, connect).await;
    let tenant = h.a.uuid();
    let sent = body(json!({}));
    let call = system_call("kn-identity", tenant, &sent, Uuid::new_v4());

    for token in [None, Some("wrong")] {
        let (status, text, _) = post(&h, token, Some(&call), &sent).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(text.is_empty(), "{text}");
    }
    let (status, text, _) = post(&h, Some(TOKEN), None, &sent).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(text.is_empty(), "{text}");
    // Another body's digest.
    let other = body(json!({"idempotencyKey": "intent-2"}));
    let (status, text, _) = post(&h, Some(TOKEN), Some(&call), &other).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(text.is_empty(), "{text}");
    assert!(seen.lock().unwrap().is_empty(), "a refused call reaches no provider");

    // kn-edge's seeded manifest requires no port; an unknown module is no distribution module.
    for module in ["kn-edge", "acc-crm"] {
        let call = system_call(module, tenant, &sent, Uuid::new_v4());
        let (status, text, _) = post(&h, Some(TOKEN), Some(&call), &sent).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{module}: {text}");
        let error: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(error["errors"][0]["code"], json!("PORT_NOT_DECLARED"), "{text}");
    }

    // The call, then its replay.
    let (status, text, cache) = post(&h, Some(TOKEN), Some(&call), &sent).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    let (status, text, _) = post(&h, Some(TOKEN), Some(&call), &sent).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a jti is single use");
    assert!(text.is_empty(), "{text}");
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(*reads.lock().unwrap(), 1, "the keys are read once and kept");
}

/// C9 (3), (5), (6): the caller and the tenant are the system call's: a body naming `module` or
/// `tenantId` is `400`; a tenant that is not `ACTIVE` is `404 TENANT_NOT_FOUND`; the provider is
/// called natively for the system call's tenant with the caller as a `SYSTEM` caller, and the
/// answer is the plain result.
#[sqlx::test(migrations = false)]
async fn port_calls_take_the_module_and_tenant_from_the_system_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, _, seen) = harness(pool, connect).await;
    let tenant = h.a.uuid();
    for extra in [json!({"module": "kn-edge"}), json!({"tenantId": h.b.uuid()})] {
        let sent = body(extra.clone());
        let call = system_call("kn-identity", tenant, &sent, Uuid::new_v4());
        let (status, text, _) = post(&h, Some(TOKEN), Some(&call), &sent).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{extra}: {text}");
    }
    let sent = body(json!({}));
    let call = system_call("kn-identity", Uuid::now_v7(), &sent, Uuid::new_v4());
    let (status, text, _) = post(&h, Some(TOKEN), Some(&call), &sent).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    let error: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(error["errors"][0]["code"], json!("TENANT_NOT_FOUND"), "{text}");
    assert!(seen.lock().unwrap().is_empty());

    let call = system_call("kn-identity", tenant, &sent, Uuid::new_v4());
    let (status, text, _) = post(&h, Some(TOKEN), Some(&call), &sent).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["port"], json!(PORT));
    assert_eq!(result["op"], json!("send"));
    assert_eq!(result["version"], json!(1));
    assert_eq!(result["provider"], json!("kn-notify"));
    assert_eq!(result["outcome"], json!("output"));
    assert_eq!(result["output"]["status"], json!("QUEUED"));
    assert_eq!(result["error"], Value::Null);

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0]["accessToken"],
        Value::Null,
        "a native call carries no access token"
    );
    let token = seen[0]["authorization"]
        .as_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap();
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(claims["aud"], json!("kn-native://kn-notify"), "{claims}");
    assert_eq!(claims["tenant_id"], json!(tenant.to_string()), "{claims}");
    assert_eq!(
        claims["caller"],
        json!({"sub": "kn-identity", "user_type": "SYSTEM", "source": "port"})
    );
    assert_eq!(
        seen[0]["body"]["caller"]["module"],
        json!("kn-identity"),
        "{}",
        seen[0]["body"]
    );
    assert_eq!(seen[0]["body"]["input"]["to"], json!("ada@example.com"));
}
