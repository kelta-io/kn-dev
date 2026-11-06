//! A request through the real edge reaches an upstream whose kn-service `Verifier` (audience =
//! the route's service, keys = the edge's public key) accepts the `Kn-Assertion` with the right
//! `sub`, `tid`, `amr`, `htm`, `htu` and `cip` (spec p1/10 → Assertion, spec p2/11 C16).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, Method, StatusCode, Uri};
use common::{Running, test_routes};
use kn_edge_core::testing::EdgeBuilder;
use kn_service::assertion::{Amr, AssertionKeys, Verifier};
use serde_json::json;

async fn verifying_upstream(verifier: Arc<std::sync::OnceLock<Verifier>>) -> std::net::SocketAddr {
    let router = axum::Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap| {
        let verifier = verifier.clone();
        async move {
            let verifier = verifier.get().expect("the verifier is set");
            match verifier.verify(&headers, &method, &uri) {
                Ok(assertion) => (
                    StatusCode::OK,
                    axum::Json(json!({
                        "tenant": assertion.tenant.to_string(),
                        "subject": assertion.subject.map(|s| s.to_string()),
                        "amr": assertion.amr.map(|a| matches!(a, Amr::Oidc)),
                        "clientIp": assertion.client_ip.map(|ip| ip.to_string()),
                    })),
                ),
                Err(e) => (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": e.to_string()}))),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

#[tokio::test]
async fn the_upstream_verifier_accepts_the_assertion() {
    let verifier = Arc::new(std::sync::OnceLock::new());
    let upstream = verifying_upstream(verifier.clone()).await;
    let edge = Running::start_with(EdgeBuilder::new(), upstream, test_routes(), &[], Duration::ZERO).await;
    let keys = AssertionKeys::from_pems([edge.edge.signer().public_key_pem()]).unwrap();
    verifier.set(Verifier::new(keys, "kn-core")).ok().unwrap();

    // A signed-in request: sub, tid and amr, bound to the method and the path and query.
    let bearer = format!("Bearer {}", edge.token());
    let response = edge
        .get(
            "/acme/api/users?page%5Bsize%5D=5&sort=name",
            &[("Authorization", &bearer), ("X-Forwarded-For", "198.51.100.77")],
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["tenant"], edge.builder.tenant.to_string());
    assert_eq!(body["subject"], edge.builder.user.to_string());
    assert_eq!(body["amr"], true);
    assert_eq!(body["clientIp"], "127.0.0.1", "the socket peer: no proxy is trusted");

    // An anonymous request on a public route: tid only.
    let response = edge.get("/acme/api/public/x", &[]).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["tenant"], edge.builder.tenant.to_string());
    assert!(body["subject"].is_null());
    assert!(body["amr"].is_null());

    // Another method on the same target is bound to that method.
    let response = edge
        .send(&common::request("DELETE", "/acme/api/public/x", &[], b""))
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
}
