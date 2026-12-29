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

/// The actual Pingora transport forwards the same body it hashes on the bounded browser route,
/// including chunked framing, and leaves ordinary native assertions unchanged.
#[tokio::test]
async fn browser_enrollment_proof_binds_the_replayed_body_only() {
    use axum::body::Bytes;
    use kn_service::assertion::web_enrollment;
    let verifier = Arc::new(std::sync::OnceLock::<Verifier>::new());
    let nonces = Arc::new(std::sync::Mutex::new(Vec::new()));
    let router = axum::Router::new().fallback({
        let verifier = verifier.clone();
        let nonces = nonces.clone();
        move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let verifier = verifier.clone();
            let nonces = nonces.clone();
            async move {
                let assertion = verifier.get().unwrap().verify(&headers, &method, &uri).unwrap();
                let proof = assertion.web_enrollment.as_ref();
                if let Some(proof) = proof {
                    nonces.lock().unwrap().push(*proof.nonce());
                }
                axum::Json(json!({
                    "proof": proof.is_some(),
                    "bound": proof.is_some_and(|proof| proof.matches(&body)),
                    "credential": assertion.credential.is_some(),
                    "bodyLength": body.len(),
                    "protectedHeader": headers.contains_key(web_enrollment::FORWARDED_HEADER),
                }))
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let mut routes = test_routes();
    routes.push(json!({"id":"notify.push-devices.register","owner":"kn-notify","base":"root","tenant":true,
        "path":"/api/notify/push-devices","methods":["POST"],"target":{"service":"kn-notify"},"auth":"required","maxBodyBytes":8192}));
    let edge = Running::start_with(EdgeBuilder::new(), upstream, routes, &[], Duration::ZERO).await;
    let keys = AssertionKeys::from_pems([edge.edge.signer().public_key_pem()]).unwrap();
    verifier.set(Verifier::new(keys, web_enrollment::AUDIENCE)).unwrap();
    let app = "kca_01jz0000000000000000000000";
    let bearer = format!(
        "Bearer {}",
        edge.builder.token_with(|claim| {
            claim["auth_method"] = json!("app");
            claim["client_id"] = json!(app);
        })
    );
    let path = "/acme/api/notify/push-devices";
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Content-Type", "application/vnd.api+json"),
        ("Kn-Web-Enrollment-Assertion", "client-forged"),
    ];
    let body = serde_json::to_vec(&json!({"data":{"type":"push-devices","attributes":{
        "platform":"web", "appId":app,"keyVersion":"v1","locale":"en",
        "subscription":{"endpoint":"https://example.test/private","p256dh":"point","auth":"secret"}
    }}}))
    .unwrap();
    assert_eq!(web_enrollment::parse_body(&body).unwrap().app_id, app);
    let mut head = kn_edge_core::testing::head("POST", path, &headers);
    head.content_length = Some(body.len() as u64);
    let kn_edge_core::Decision::Forward(mut plan) = edge.edge.decide(&head, kn_edge_core::Phase::Ready).await else {
        panic!("browser candidate not admitted");
    };
    assert_eq!(
        plan.web_enrollment_read_limit(),
        Some(body.len() as u64),
        "admitted route must request bounded proof read: {plan:?}"
    );
    edge.edge.complete_web_enrollment(&mut plan, &body);
    let assertion = verifier
        .get()
        .unwrap()
        .verify(&plan.set, &Method::POST, &path.parse().unwrap())
        .unwrap();
    assert!(
        assertion
            .web_enrollment
            .as_ref()
            .is_some_and(|proof| proof.matches(&body)),
        "direct signer must bind the body"
    );
    let response = edge.send(&common::request("POST", path, &headers, &body)).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({"proof":true,"bound":true,"credential":true,"bodyLength":body.len(),"protectedHeader":false})
    );

    let split = body.len() / 2;
    let mut chunked = format!("POST {path} HTTP/1.1\r\nHost: app.example.test\r\nAuthorization: {bearer}\r\nContent-Type: application/vnd.api+json\r\nTransfer-Encoding: chunked\r\n\r\n").into_bytes();
    for part in [&body[..split], &body[split..]] {
        chunked.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
        chunked.extend_from_slice(part);
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let response = edge.send(&chunked).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({"proof":true,"bound":true,"credential":true,"bodyLength":body.len(),"protectedHeader":false})
    );
    {
        let nonces = nonces.lock().unwrap();
        assert_eq!(nonces.len(), 2);
        assert_ne!(nonces[0], nonces[1]);
    }
    for (target, raw) in [
        (
            path.to_owned(),
            String::from_utf8_lossy(&body)
                .replace("\"platform\":\"web\"", "\"platform\":\"apple\",\"platform\":\"web\""),
        ),
        (
            path.to_owned(),
            String::from_utf8_lossy(&body).replace("\"platform\":\"web\"", "\"platform\":\"apple\""),
        ),
        (format!("{path}?extra=1"), String::from_utf8_lossy(&body).into_owned()),
    ] {
        let response = edge
            .send(&common::request("POST", &target, &headers, raw.as_bytes()))
            .await;
        assert_eq!(response.status, 200, "{}", response.text());
        let result = response.json();
        assert_eq!(result["proof"], false);
        assert_eq!(result["credential"], false);
        assert_eq!(result["bodyLength"], raw.len());
    }
}
