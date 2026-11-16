//! The built `kn-edge` binary end to end: config, NATS, core's and kn-identity's internal APIs,
//! readiness, one proxied request (spec p1/10 test map, smoke).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use common::{Binary, request};

#[tokio::test]
async fn proxies_one_request() {
    let edge = Binary::start().await;

    let mut client = edge.connect().await;
    client
        .write(&request("GET", "/acme/api/public/hello?x=1", &[], b""))
        .await;
    let response = client.response().await.expect("a response");
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.text(), "core");
    assert!(response.header("x-request-id").is_some());

    let forwarded = edge.forwarded.lock().unwrap().clone();
    let hello = forwarded
        .iter()
        .find(|f| f.target == "/acme/api/public/hello?x=1")
        .expect("core got the request");
    assert_eq!(hello.method, "GET");
    assert!(hello.headers.contains_key("kn-assertion"));
    assert!(hello.headers.contains_key("x-request-id"));
    // No OTLP endpoint: no trace, so no trace context (proxy_it::trace_context_is_the_edge_span).
    assert!(!hello.headers.contains_key("traceparent"));

    // The health listener serves only health and info.
    assert_eq!(
        Binary::status_of(edge.health, "/actuator/health/liveness").await,
        Some(200)
    );
    assert_eq!(
        Binary::status_of(edge.health, "/acme/api/public/hello").await,
        Some(404)
    );
}

#[tokio::test]
async fn a_bad_config_exits_78_with_one_line_per_variable() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_kn-edge"))
        .arg("serve")
        .env_clear()
        .env("SERVER_PORT", "not-a-port")
        .env("KN_EDGE_UNKNOWN", "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(78));
    let stderr = String::from_utf8_lossy(&output.stderr);
    for variable in [
        "SERVER_PORT",
        "KN_INTERNAL_TOKEN",
        "KELTA_AUTH_ISSUER_URI",
        "KN_EDGE_UNKNOWN",
    ] {
        assert!(
            stderr
                .lines()
                .any(|l| l.starts_with("config error: ") && l.contains(variable)),
            "no line for {variable}: {stderr}"
        );
    }
}
