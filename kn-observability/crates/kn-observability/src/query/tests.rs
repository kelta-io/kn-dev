//! C17: backend behaviour, against stub backends.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::routes::params;
use crate::settings::{LOGS_URL, MAX_RESPONSE_BYTES, ORG_ID, TIMEOUT_MS, TRACES_URL};
use crate::test_support::{Stub, settings};
use axum::response::IntoResponse;
use http::StatusCode;
use serde_json::json;

pub(crate) fn range() -> Range {
    let to = Timestamp::now();
    Range {
        from: to.checked_sub(jiff::SignedDuration::from_hours(1)).unwrap(),
        to,
    }
}

pub(crate) fn request_filter() -> RequestFilter {
    RequestFilter {
        range: range(),
        method: None,
        status: None,
        path: None,
        route: None,
        user: None,
        request_id: None,
        min_duration_us: None,
    }
}

pub(crate) fn log_filter() -> LogFilter {
    LogFilter {
        range: range(),
        level: None,
        service: None,
        trace_id: None,
        q: None,
    }
}

pub(crate) fn page(size: usize) -> Page {
    Page { size, cursor: None }
}

pub(crate) async fn backends(values: &[(&str, Value)]) -> Backends {
    let settings = settings(values).await;
    let core = Url::parse("http://127.0.0.1:1").unwrap();
    let credentials = Arc::new(CredentialReader::new(&core, Secret::new("t".to_owned())).unwrap());
    Backends::new(settings, credentials).unwrap()
}

fn scope() -> TenantScope {
    TenantScope::for_tests(uuid::Uuid::now_v7())
}

async fn both(stub: &str, extra: &[(&str, Value)]) -> Backends {
    let mut values = vec![
        (TRACES_URL, json!(stub)),
        (LOGS_URL, json!(stub)),
        (TIMEOUT_MS, json!(1_000)),
    ];
    values.extend_from_slice(extra);
    backends(&values).await
}

async fn query_both(backends: &Backends) -> (QueryError, QueryError) {
    let scope = scope();
    let traces = backends
        .requests(&scope, &request_filter(), &page(10))
        .await
        .unwrap_err();
    let logs = backends
        .logs(&scope, &log_filter(), &page(10))
        .await
        .unwrap_err();
    (traces, logs)
}

#[tokio::test]
async fn timeout_is_unavailable() {
    // Accepts and never answers.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let backends = both(&url, &[]).await;
    let started = std::time::Instant::now();
    let (traces, logs) = query_both(&backends).await;
    assert_eq!(traces, QueryError::Unavailable(Backend::Traces));
    assert_eq!(logs, QueryError::Unavailable(Backend::Logs));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn backend_5xx_is_unavailable() {
    let stub = Stub::json(StatusCode::BAD_GATEWAY, json!({})).await;
    let (traces, logs) = query_both(&both(&stub.url, &[]).await).await;
    assert_eq!(traces, QueryError::Unavailable(Backend::Traces));
    assert_eq!(logs, QueryError::Unavailable(Backend::Logs));
}

#[tokio::test]
async fn backend_4xx_is_query_failed() {
    let stub = Stub::json(
        StatusCode::BAD_REQUEST,
        json!({"error": "parse error at 1:7"}),
    )
    .await;
    let (traces, logs) = query_both(&both(&stub.url, &[]).await).await;
    assert_eq!(traces, QueryError::Failed(Backend::Traces));
    assert_eq!(logs, QueryError::Failed(Backend::Logs));
}

#[tokio::test]
async fn redirect_is_not_followed() {
    let elsewhere = Stub::json(StatusCode::OK, json!({"traces": []})).await;
    let location = format!("{}/api/search", elsewhere.url);
    let stub = Stub::start(move |_| {
        (
            StatusCode::FOUND,
            [(http::header::LOCATION, location.clone())],
        )
            .into_response()
    })
    .await;
    let (traces, logs) = query_both(&both(&stub.url, &[]).await).await;
    assert_eq!(traces, QueryError::Failed(Backend::Traces));
    assert_eq!(logs, QueryError::Failed(Backend::Logs));
    assert_eq!(stub.received().len(), 2);
    assert!(elsewhere.received().is_empty());
}

#[tokio::test]
async fn oversized_answer_is_too_large() {
    let stub = Stub::start(|_| {
        let body = format!(
            "{{\"traces\":[],\"pad\":\"{}\"}}",
            "x".repeat(2 * 1024 * 1024)
        );
        (
            StatusCode::OK,
            [(http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response()
    })
    .await;
    let backends = both(&stub.url, &[(MAX_RESPONSE_BYTES, json!(1_048_576))]).await;
    let (traces, logs) = query_both(&backends).await;
    assert_eq!(traces, QueryError::TooLarge(Backend::Traces));
    assert_eq!(logs, QueryError::TooLarge(Backend::Logs));
}

#[tokio::test]
async fn not_configured_is_unavailable() {
    let (traces, logs) = query_both(&backends(&[]).await).await;
    assert_eq!(traces, QueryError::Unavailable(Backend::Traces));
    assert_eq!(logs, QueryError::Unavailable(Backend::Logs));
    let detail = backends(&[])
        .await
        .request(&scope(), &TraceId::parse(&"ab".repeat(16)).unwrap())
        .await
        .unwrap_err();
    assert_eq!(detail, QueryError::Unavailable(Backend::Traces));
}

#[tokio::test]
async fn org_id_is_sent_when_set() {
    let traces = Stub::json(StatusCode::OK, json!({"traces": []})).await;
    let logs = Stub::json(
        StatusCode::OK,
        json!({"status": "success", "data": {"result": []}}),
    )
    .await;
    let scope = scope();
    let unset = backends(&[(TRACES_URL, json!(traces.url)), (LOGS_URL, json!(logs.url))]).await;
    unset
        .requests(&scope, &request_filter(), &page(10))
        .await
        .unwrap();
    unset.logs(&scope, &log_filter(), &page(10)).await.unwrap();
    let set = backends(&[
        (TRACES_URL, json!(traces.url)),
        (LOGS_URL, json!(logs.url)),
        (ORG_ID, json!("kelta-platform")),
    ])
    .await;
    set.requests(&scope, &request_filter(), &page(10))
        .await
        .unwrap();
    set.logs(&scope, &log_filter(), &page(10)).await.unwrap();
    for stub in [&traces, &logs] {
        let received = stub.received();
        assert_eq!(received.len(), 2);
        assert!(received[0].headers.get("x-scope-orgid").is_none());
        assert_eq!(
            received[1].headers.get("x-scope-orgid").unwrap(),
            "kelta-platform"
        );
        assert!(
            received
                .iter()
                .all(|r| r.headers.get(http::header::AUTHORIZATION).is_none())
        );
    }
}

#[test]
fn cursor_round_trips_and_bad_cursor_is_refused() {
    let cursor = Cursor {
        t: 1_763_000_000_123_456_789,
        id: "00f067aa0ba902b7".to_owned(),
    };
    let encoded = encode_cursor(&cursor, "f");
    assert!(
        encoded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert_eq!(decode_cursor(&encoded, "f"), Some(cursor));
    for bad in ["", "not base64!", "e30", &"A".repeat(600)] {
        assert_eq!(decode_cursor(bad, "f"), None, "{bad}");
    }
    let refusal = params::requests(
        &[("page[cursor]".to_owned(), "e30".to_owned())],
        Timestamp::now(),
        168,
    )
    .unwrap_err();
    assert_eq!(refusal.code, "INVALID_FILTER");
    assert_eq!(refusal.parameter, "page[cursor]");
}

#[test]
fn cursor_of_other_filters_is_refused() {
    let now = Timestamp::now();
    let pairs = |method: &str| {
        vec![
            ("filter[from]".to_owned(), "2026-11-17T10:00:00Z".to_owned()),
            ("filter[to]".to_owned(), "2026-11-17T11:00:00Z".to_owned()),
            ("filter[method]".to_owned(), method.to_owned()),
        ]
    };
    let first = params::requests(&pairs("GET"), now, 168).unwrap();
    let cursor = encode_cursor(
        &Cursor {
            t: 1,
            id: "a".to_owned(),
        },
        &params::request_fingerprint(&first.filter),
    );
    let mut same = pairs("GET");
    same.push(("page[cursor]".to_owned(), cursor.clone()));
    assert!(
        params::requests(&same, now, 168)
            .unwrap()
            .page
            .cursor
            .is_some()
    );
    let mut other = pairs("POST");
    other.push(("page[cursor]".to_owned(), cursor.clone()));
    assert_eq!(
        params::requests(&other, now, 168).unwrap_err().parameter,
        "page[cursor]"
    );
    // The range is part of what the cursor is bound to.
    let mut moved = pairs("GET");
    moved[1].1 = "2026-11-17T11:30:00Z".to_owned();
    moved.push(("page[cursor]".to_owned(), cursor));
    assert_eq!(
        params::requests(&moved, now, 168).unwrap_err().parameter,
        "page[cursor]"
    );
}
