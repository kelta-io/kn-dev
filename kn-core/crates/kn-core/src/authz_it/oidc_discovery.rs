//! OIDC Discovery of `oidc-providers` (kn-dev spec p5/06 C4): the queue kind
//! `core.oidc-discovery` against a local HTTPS issuer, and `POST
//! /{slug}/api/oidc-provider-discoveries`. The document checks without I/O are unit tests in
//! `federation::discovery::tests`.

use super::oidc_providers::{
    document, issuer_server, oidc_credential, provider, provider_row, provider_status, provider_until, serve,
    with_issuer_host,
};
use super::*;

const DISCOVERIES: &str = "oidc-provider-discoveries";

/// Asks for a discovery of `id` again as the tenant's admin.
async fn rediscover(h: &Harness, tenant: &T, user: Uuid, id: &str) -> (StatusCode, Option<String>, Value) {
    let body = json!({"data": {"type": DISCOVERIES,
        "relationships": {"provider": {"data": {"type": "oidc-providers", "id": id}}}}});
    let response = h
        .send(
            Method::POST,
            &api_path(tenant, DISCOVERIES),
            tenant,
            Some(user),
            Some(body),
        )
        .await;
    let retry = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, retry, body)
}

/// C4: each check's code, in order: a destination the egress policy refuses, an answer that is
/// not `200`, a body that is not a JSON object, an issuer other than the row's (before any
/// endpoint is judged), an endpoint that is not `https`, no `code` response type, no `S256`, no
/// algorithm kn-identity verifies, no client authentication it sends. A failed provider is not
/// ready.
#[sqlx::test(migrations = false)]
async fn checks_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let origin = format!("https://localhost:{port}");
    oidc_credential(&h, &h.a, "client", &origin, "kn", "checksSecret1").await;

    let mut cases: Vec<(&str, String, &str)> = Vec::new();
    // Not on the allowlist: the address is the same server's, the host is not.
    cases.push((
        "blocked",
        format!("https://127.0.0.1:{port}/blocked"),
        "DESTINATION_BLOCKED",
    ));
    cases.push(("missing", format!("{origin}/missing"), "UNEXPECTED_ANSWER"));
    routes.lock().unwrap().insert(
        "/text/.well-known/openid-configuration".to_owned(),
        crate::testing::Served::json(b"[\"not an object\"]".to_vec()),
    );
    cases.push(("text", format!("{origin}/text"), "UNEXPECTED_ANSWER"));
    let mut mismatch = document(&format!("{origin}/other"), &origin);
    mismatch["authorization_endpoint"] = json!("http://localhost/authorize");
    serve(&routes, "/mismatch", &mismatch);
    cases.push(("mismatch", format!("{origin}/mismatch"), "ISSUER_MISMATCH"));
    for (name, member, value) in [
        ("plain", "token_endpoint", json!("http://localhost/token")),
        ("implicit", "response_types_supported", json!(["id_token"])),
        ("plainpkce", "code_challenge_methods_supported", json!(["plain"])),
        ("hmac", "id_token_signing_alg_values_supported", json!(["HS256"])),
        (
            "jwtauth",
            "token_endpoint_auth_methods_supported",
            json!(["private_key_jwt"]),
        ),
    ] {
        let issuer = format!("{origin}/{name}");
        let mut doc = document(&issuer, &origin);
        doc[member] = value;
        serve(&routes, &format!("/{name}"), &doc);
        cases.push((name, issuer, "UNSUPPORTED"));
    }
    let mut ids = Vec::new();
    for (name, issuer, _) in &cases {
        ids.push(provider(&h, &h.a, name, issuer, "kn", "client").await);
    }
    for ((name, _, expected), id) in cases.iter().zip(&ids) {
        let row = provider_status(&h, &h.a, id, "error").await;
        assert_eq!(row["discoveryError"], json!(expected), "{name}: {row}");
        assert_eq!(row["discoveredAt"], Value::Null, "{name}: {row}");
        assert_eq!(row["tokenEndpoint"], Value::Null, "{name}: {row}");
    }
    // Absent methods mean client_secret_basic (OIDC Discovery 3).
    let issuer = format!("{origin}/defaults");
    let mut doc = document(&issuer, &origin);
    doc.as_object_mut()
        .unwrap()
        .remove("token_endpoint_auth_methods_supported");
    doc.as_object_mut().unwrap().remove("code_challenge_methods_supported");
    serve(&routes, "/defaults", &doc);
    let id = provider(&h, &h.a, "defaults", &issuer, "kn", "client").await;
    let row = provider_status(&h, &h.a, &id, "discovered").await;
    assert_eq!(row["tokenEndpointAuthMethod"], json!("client_secret_basic"), "{row}");
}

/// C4: a result fetched for an issuer the row no longer has is dropped: the slow first discovery
/// finishes after the issuer change's own discovery, and the row keeps the new issuer's
/// endpoints.
#[sqlx::test(migrations = false)]
async fn a_stale_result_is_dropped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, routes, asked) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let origin = format!("https://localhost:{port}");
    let first = format!("{origin}/first");
    let second = format!("{origin}/second");
    let mut slow = crate::testing::Served::json(document(&first, &format!("{origin}/first")).to_string().into_bytes());
    slow.delay = Duration::from_secs(3);
    routes
        .lock()
        .unwrap()
        .insert("/first/.well-known/openid-configuration".to_owned(), slow);
    serve(&routes, "/second", &document(&second, &format!("{origin}/second")));
    oidc_credential(&h, &h.a, "client", &first, "kn", "staleSecret1").await;
    let id = provider(&h, &h.a, "idp", &first, "kn", "client").await;
    // The first fetch is in flight when the issuer changes.
    for _ in 0..100 {
        if asked.lock().unwrap().iter().any(|p| p.starts_with("/first/")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (status, body) = h
        .patch(&h.a, h.a.admin, "oidc-providers", &id, json!({"issuer": second}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = provider_status(&h, &h.a, &id, "discovered").await;
    assert_eq!(row["tokenEndpoint"], json!(format!("{origin}/second/token")), "{row}");
    // The slow answer has arrived by now, and changed nothing.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let row = provider_row(&h, &h.a, &id).await;
    assert_eq!(row["issuer"], json!(second));
    assert_eq!(row["tokenEndpoint"], json!(format!("{origin}/second/token")), "{row}");
    assert_eq!(row["discoveryStatus"], json!("discovered"), "{row}");
}

/// C4: a failed rediscovery of the same issuer records `error` and its code and keeps the last
/// good endpoints and `discoveredAt`, so the provider stays ready; a rediscovery within the
/// cooldown is `429 OIDC_DISCOVERY_TOO_SOON` with `Retry-After`; a member may not ask.
#[sqlx::test(migrations = false)]
async fn a_failure_keeps_the_last_good_endpoints(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(
        pool,
        connect,
        port,
        &[("federation.discovery.min-interval-seconds", "3600")],
    )
    .await;
    let origin = format!("https://localhost:{port}");
    let issuer = format!("{origin}/idp");
    serve(&routes, "/idp", &document(&issuer, &format!("{origin}/idp")));
    oidc_credential(&h, &h.a, "client", &issuer, "kn", "keptSecret1").await;
    let id = provider(&h, &h.a, "idp", &issuer, "kn", "client").await;
    let good = provider_status(&h, &h.a, &id, "discovered").await;

    serve(&routes, "/idp", &document(&format!("{origin}/elsewhere"), &origin));
    let (status, _, body) = rediscover(&h, &h.a, h.a.admin, &id).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["meta"]["discoveryStatus"], json!("pending"), "{body}");
    let row = provider_status(&h, &h.a, &id, "error").await;
    assert_eq!(row["discoveryError"], json!("ISSUER_MISMATCH"), "{row}");
    for kept in [
        "discoveredAt",
        "authorizationEndpoint",
        "tokenEndpoint",
        "jwksUri",
        "idTokenSigningAlgs",
    ] {
        assert_eq!(row[kept], good[kept], "{kept}: {row}");
    }

    let (status, retry, body) = rediscover(&h, &h.a, h.a.admin, &id).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::TOO_MANY_REQUESTS, "OIDC_DISCOVERY_TOO_SOON"),
        "{body}"
    );
    let retry: u64 = retry.expect("Retry-After").parse().unwrap();
    assert!((1..=3600).contains(&retry), "{retry}");

    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (status, _, body) = rediscover(&h, &h.a, member, &id).await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
        "{status}: {body}"
    );
    // Another tenant's admin does not find it.
    let (status, _, body) = rediscover(&h, &h.b, h.b.admin, &id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// C4: a `5xx` is retried with the queue's backoff and writes nothing until an attempt settles;
/// the retry that finds the document discovers it.
#[sqlx::test(migrations = false)]
async fn transient_failures_are_retried(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, routes, asked) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let origin = format!("https://localhost:{port}");
    let issuer = format!("{origin}/idp");
    let path = "/idp/.well-known/openid-configuration";
    routes.lock().unwrap().insert(
        path.to_owned(),
        crate::testing::Served {
            status: 503,
            content_type: "application/json",
            body: b"{}".to_vec(),
            delay: Duration::ZERO,
        },
    );
    oidc_credential(&h, &h.a, "client", &issuer, "kn", "retriedSecret1").await;
    let id = provider(&h, &h.a, "idp", &issuer, "kn", "client").await;
    for _ in 0..200 {
        if asked.lock().unwrap().iter().any(|p| p == path) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(asked.lock().unwrap().iter().any(|p| p == path), "never fetched");
    let row = provider_row(&h, &h.a, &id).await;
    assert_eq!(
        row["discoveryStatus"],
        json!("pending"),
        "a retried attempt writes nothing: {row}"
    );
    serve(&routes, "/idp", &document(&issuer, &format!("{origin}/idp")));
    let row = provider_status(&h, &h.a, &id, "discovered").await;
    assert_eq!(row["discoveryError"], Value::Null, "{row}");
    let fetched = asked.lock().unwrap().iter().filter(|p| *p == path).count();
    assert!(fetched >= 2, "{fetched}");
}

/// C4: an issuer change clears the discovered endpoints at once (the row is `pending`, not
/// ready), and a failing discovery of the new issuer leaves them cleared.
#[sqlx::test(migrations = false)]
async fn an_issuer_change_clears_the_endpoints(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let origin = format!("https://localhost:{port}");
    let issuer = format!("{origin}/idp");
    serve(&routes, "/idp", &document(&issuer, &format!("{origin}/idp")));
    oidc_credential(&h, &h.a, "client", &issuer, "kn", "clearedSecret1").await;
    let id = provider(&h, &h.a, "idp", &issuer, "kn", "client").await;
    provider_status(&h, &h.a, &id, "discovered").await;

    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            "oidc-providers",
            &id,
            json!({"issuer": format!("{origin}/moved")}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answered = &body["data"]["attributes"];
    assert_eq!(answered["discoveryStatus"], json!("pending"), "{body}");
    for cleared in [
        "discoveredAt",
        "authorizationEndpoint",
        "tokenEndpoint",
        "jwksUri",
        "idTokenSigningAlgs",
    ] {
        assert_eq!(answered[cleared], Value::Null, "{cleared}: {body}");
    }
    let row = provider_until(&h, &h.a, &id, |row| row["discoveryStatus"] == json!("error")).await;
    assert_eq!(row["discoveryError"], json!("UNEXPECTED_ANSWER"), "{row}");
    assert_eq!(row["tokenEndpoint"], Value::Null, "{row}");
    assert_eq!(row["discoveredAt"], Value::Null, "{row}");
}
