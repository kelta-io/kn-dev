//! Graceful shutdown of the built binary (spec p1/10 → Startup, readiness and shutdown; M6):
//! kn-service owns the timing (`service.shutdown.*`; the defaults here: a 5 s drain delay, a
//! 30 s deadline).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::time::{Duration, Instant};

use common::{Binary, request};

/// SIGTERM: readiness answers 503 while the listener keeps serving, an in-flight request
/// finishes, the listener stops after the drain delay, and the process exits 0 inside the
/// deadline.
#[tokio::test]
async fn sigterm_drains_then_exits_0_inside_the_deadline() {
    let mut edge = Binary::start().await;
    let mut slow = edge.connect().await;
    slow.write(&request("GET", "/acme/api/public/slow", &[], b"")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let signalled = Instant::now();
    edge.sigterm();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        Binary::status_of(edge.addr, "/actuator/health/readiness").await,
        Some(503),
        "readiness during the drain"
    );
    assert_eq!(
        Binary::status_of(edge.addr, "/actuator/health/liveness").await,
        Some(200)
    );

    let response = slow.response().await.expect("the in-flight request finished");
    assert_eq!(response.status, 200);
    assert!(response.closes(), "the in-flight response did not close its connection");

    let code = edge.exit_code(Duration::from_secs(40)).await;
    assert_eq!(code, Some(0));
    let took = signalled.elapsed();
    assert!(
        took >= Duration::from_secs(4),
        "exited before the drain delay: {took:?}"
    );
    assert!(took < Duration::from_secs(30), "exited after the deadline: {took:?}");
    assert_eq!(Binary::status_of(edge.addr, "/actuator/health/liveness").await, None);
}

/// Kn-dev spec p2/11 → Edge reports: a denial reaches core at shutdown over the real internal
/// client, and its open window closes, though the interval and the window have not ended.
#[tokio::test]
async fn sigterm_reports_open_windows_to_core() {
    let mut edge = Binary::start_with(|builder| {
        builder.core.set_principal_permissions(builder.user, &[]);
        builder
            .layers
            .set_platform_value("edge.audit.flush-ms", serde_json::json!(60_000));
    })
    .await;
    let bearer = format!("Bearer {}", edge.builder.token());
    for _ in 0..3 {
        let mut denied = edge.connect().await;
        denied
            .write(&request("GET", "/acme/api/users", &[("Authorization", &bearer)], b""))
            .await;
        assert_eq!(denied.response().await.unwrap().status, 403);
    }
    assert!(
        edge.builder.core.audit_reports().is_empty(),
        "the interval has not ended"
    );

    edge.sigterm();
    assert_eq!(edge.exit_code(Duration::from_secs(40)).await, Some(0));
    let items: Vec<_> = edge
        .builder
        .core
        .audit_reports()
        .into_iter()
        .flat_map(|report| report.events)
        .collect();
    assert_eq!(items.len(), 2, "first and closed");
    let closed: serde_json::Value = serde_json::from_str(items[1].payload.details.get()).unwrap();
    assert_eq!(closed["coalescing"]["phase"], "closed");
    assert_eq!(closed["repeats"], 2);
}

/// During the drain every response carries `Connection: close`, on reused and new connections.
#[tokio::test]
async fn connection_close_during_drain() {
    let mut edge = Binary::start().await;
    let mut kept = edge.connect().await;
    kept.write(&request("GET", "/acme/api/public/one", &[], b"")).await;
    let first = kept.response().await.unwrap();
    assert_eq!(first.status, 200);
    assert!(!first.closes());

    edge.sigterm();
    tokio::time::sleep(Duration::from_millis(500)).await;

    kept.write(&request("GET", "/acme/api/public/two", &[], b"")).await;
    let second = kept.response().await.expect("the reused connection is served");
    assert_eq!(second.status, 200);
    assert!(second.closes());
    assert!(kept.closed_within(Duration::from_secs(5)).await);

    let mut fresh = edge.connect().await;
    fresh.write(&request("GET", "/robots.txt", &[], b"")).await;
    let third = fresh.response().await.unwrap();
    assert_eq!(third.status, 200);
    assert!(third.closes());

    assert_eq!(edge.exit_code(Duration::from_secs(40)).await, Some(0));
}
