//! C15: the Tempo adapter scopes before it fetches and drops what is not the tenant's.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::query::tests::{backends, page, request_filter};
use crate::query::{TelemetryQuery as _, TraceId};
use crate::settings::{MAX_RESPONSE_BYTES, TRACES_URL};
use crate::test_support::Stub;
use axum::response::IntoResponse;
use http::StatusCode;
use jiff::Timestamp;
use serde_json::json;
use uuid::Uuid;

fn attr(key: &str, value: Value) -> Value {
    let value = match value {
        Value::String(s) => json!({"stringValue": s}),
        Value::Bool(b) => json!({"boolValue": b}),
        Value::Number(n) => json!({"intValue": n.to_string()}),
        other => other,
    };
    json!({"key": key, "value": value})
}

fn now_ns() -> i128 {
    Timestamp::now().as_nanosecond() - 60_000_000_000
}

fn search_span(span_id: &str, tenant: Option<&str>, route: &str, started: i128) -> Value {
    let mut attributes = vec![
        attr(render::ENTRY_ATTRIBUTE, json!(true)),
        attr(render::ROUTE_ATTRIBUTE, json!(route)),
        attr(render::METHOD_ATTRIBUTE, json!("GET")),
        attr(render::STATUS_ATTRIBUTE, json!(200)),
        attr(render::PATH_ATTRIBUTE, json!("/acme/api/records")),
    ];
    if let Some(tenant) = tenant {
        attributes.push(attr(kn_telemetry::tenant::ATTRIBUTE, json!(tenant)));
    }
    json!({
        "spanID": span_id,
        "startTimeUnixNano": started.to_string(),
        "durationNanos": "1500000",
        "attributes": attributes,
    })
}

fn search_answer(traces: &[(&str, Value)]) -> Value {
    json!({"traces": traces.iter().map(|(id, span)| json!({
        "traceID": id,
        "spanSets": [{"spans": [span], "matched": 1}],
    })).collect::<Vec<_>>()})
}

const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";

/// A stub Tempo: `/api/search` answers `search`, `/api/traces/…` answers `trace`.
async fn tempo(
    search: Value,
    trace: impl Fn() -> axum::response::Response + Send + Sync + 'static,
) -> Stub {
    Stub::start(move |request| {
        if request.path == "/api/search" {
            (StatusCode::OK, axum::Json(search.clone())).into_response()
        } else {
            trace()
        }
    })
    .await
}

/// C15: the scoped search runs first; with no match, the answer is `404` and the trace (here
/// over the cap) is never fetched.
#[tokio::test]
async fn detail_is_scoped_before_it_is_fetched() {
    let stub = tempo(json!({"traces": []}), || {
        (StatusCode::OK, "x".repeat(2 * 1024 * 1024)).into_response()
    })
    .await;
    let backends = backends(&[
        (TRACES_URL, json!(stub.url)),
        (MAX_RESPONSE_BYTES, json!(1_048_576)),
    ])
    .await;
    let scope = TenantScope::for_tests(Uuid::now_v7());
    let error = backends
        .request(&scope, &TraceId::parse(TRACE).unwrap())
        .await
        .unwrap_err();
    assert_eq!(error, QueryError::NotFound);
    let received = stub.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].path, "/api/search");
    let q = received[0].param("q").unwrap();
    assert!(q.contains(&scope.tenant_text()), "{q}");
    assert!(q.contains(&format!("trace:id = \"{TRACE}\"")), "{q}");
    assert_eq!(received[0].param("limit"), Some("1"));
}

/// C15, C17 (Craig, 2026-11-23): once the scoped search matched, Tempo's `422` (the trace is
/// over its size limit) is `TELEMETRY_ANSWER_TOO_LARGE`, not `404`; a trace that expired between
/// the search and the fetch (`404`) is still not found, and a `5xx` is unavailable.
#[tokio::test]
async fn detail_trace_refused_as_too_large_is_too_large() {
    let tenant = Uuid::now_v7().hyphenated().to_string();
    let search = search_answer(&[(
        TRACE,
        search_span(
            "00f067aa0ba902b7",
            Some(&tenant),
            "core.api.records",
            now_ns(),
        ),
    )]);
    let scope = TenantScope::for_tests(Uuid::parse_str(&tenant).unwrap());
    for (status, expected) in [
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            QueryError::TooLarge(Backend::Traces),
        ),
        (StatusCode::NOT_FOUND, QueryError::NotFound),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            QueryError::Unavailable(Backend::Traces),
        ),
    ] {
        let stub = tempo(search.clone(), move || {
            (status, "trace exceeds max size").into_response()
        })
        .await;
        let backends = backends(&[(TRACES_URL, json!(stub.url))]).await;
        let error = backends
            .request(&scope, &TraceId::parse(TRACE).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error, expected, "{status}");
        let received = stub.received();
        assert_eq!(received.len(), 2, "{status}");
        assert_eq!(received[1].path, format!("/api/traces/{TRACE}"));
    }
}

#[tokio::test]
async fn detail_drops_other_tenants_spans() {
    let tenant = Uuid::now_v7().hyphenated().to_string();
    let other = Uuid::now_v7().hyphenated().to_string();
    let started = now_ns();
    let search = search_answer(&[(
        TRACE,
        search_span(
            "00f067aa0ba902b7",
            Some(&tenant),
            "core.api.records",
            started,
        ),
    )]);
    let span = |id: &str, parent: &str, tenant: Option<&str>, entry: bool| {
        let mut attributes = vec![
            attr(render::ENTRY_ATTRIBUTE, json!(entry)),
            attr(render::ROUTE_ATTRIBUTE, json!("core.api.records")),
            attr("http.route", json!("/{slug}/api/{collection}")),
            attr("db.statement", json!("SELECT secret")),
        ];
        if let Some(tenant) = tenant {
            attributes.push(attr(kn_telemetry::tenant::ATTRIBUTE, json!(tenant)));
        }
        json!({
            "spanId": id, "parentSpanId": parent, "name": "work", "kind": "SPAN_KIND_SERVER",
            "startTimeUnixNano": started.to_string(),
            "endTimeUnixNano": (started + 2_000_000).to_string(),
            "attributes": attributes, "status": {"code": "STATUS_CODE_ERROR"},
        })
    };
    let trace = json!({"batches": [{
        "resource": {"attributes": [attr("service.name", json!("kn-edge"))]},
        "scopeSpans": [{"spans": [
            span("00f067aa0ba902b7", "", Some(&tenant), true),
            // base64 of 8 bytes, the OTLP JSON form
            span("AAAAAAAAAAE=", "00f067aa0ba902b7", Some(&tenant), false),
            span("00000000000000aa", "00f067aa0ba902b7", Some(&other), false),
            span("00000000000000bb", "00f067aa0ba902b7", None, false),
            span("00000000000000cc", "00000000000000aa", Some(&tenant), false),
        ]}],
    }]});
    let stub = tempo(search, move || {
        (StatusCode::OK, axum::Json(trace.clone())).into_response()
    })
    .await;
    let backends = backends(&[(TRACES_URL, json!(stub.url))]).await;
    let scope = TenantScope::for_tests(Uuid::parse_str(&tenant).unwrap());
    let before = dropped::total(Backend::Traces);
    let detail = backends
        .request(&scope, &TraceId::parse(&TRACE.to_uppercase()).unwrap())
        .await
        .unwrap();
    assert!(dropped::total(Backend::Traces) >= before + 2);
    assert_eq!(detail.trace_id, TRACE);
    let ids: Vec<&str> = detail.spans.iter().map(|s| s.span_id.as_str()).collect();
    assert_eq!(
        ids,
        ["0000000000000001", "00000000000000cc", "00f067aa0ba902b7"]
    );
    // The parent of `cc` is another tenant's span: not listed, so null.
    let cc = detail
        .spans
        .iter()
        .find(|s| s.span_id == "00000000000000cc")
        .unwrap();
    assert_eq!(cc.parent_span_id, None);
    let child = detail
        .spans
        .iter()
        .find(|s| s.span_id == "0000000000000001")
        .unwrap();
    assert_eq!(child.parent_span_id.as_deref(), Some("00f067aa0ba902b7"));
    assert_eq!(child.status, "error");
    assert_eq!(child.kind, "server");
    assert_eq!(child.service.as_deref(), Some("kn-edge"));
    // Only the exposed keys.
    assert_eq!(
        child.attributes.keys().collect::<Vec<_>>(),
        ["http.route", "kn.route"]
    );
    assert_eq!(detail.entries.len(), 1);
    assert_eq!(detail.entries[0].span_id, "00f067aa0ba902b7");
}

#[tokio::test]
async fn list_drops_rows_without_the_tenant() {
    let tenant = Uuid::now_v7().hyphenated().to_string();
    let other = Uuid::now_v7().hyphenated().to_string();
    let t = now_ns();
    let search = search_answer(&[
        (
            "1",
            search_span("0000000000000001", Some(&tenant), "core.api.records", t),
        ),
        (
            "2",
            search_span("0000000000000002", Some(&other), "core.api.records", t - 1),
        ),
        (
            "3",
            search_span("0000000000000003", None, "core.api.records", t - 2),
        ),
        (
            "4",
            search_span(
                "0000000000000004",
                Some(&tenant),
                "module.kn-observability.requests",
                t - 3,
            ),
        ),
        (
            "5",
            search_span("0000000000000005", Some(&tenant), "core.api.records", t - 4),
        ),
    ]);
    let stub = tempo(search, || StatusCode::NOT_FOUND.into_response()).await;
    let backends = backends(&[(TRACES_URL, json!(stub.url))]).await;
    let scope = TenantScope::for_tests(Uuid::parse_str(&tenant).unwrap());
    let before = dropped::total(Backend::Traces);
    let listed = backends
        .requests(&scope, &request_filter(), &page(10))
        .await
        .unwrap();
    assert!(dropped::total(Backend::Traces) >= before + 2);
    let ids: Vec<&str> = listed.rows.iter().map(|r| r.span_id.as_str()).collect();
    assert_eq!(
        ids,
        ["0000000000000001", "0000000000000005"],
        "own route left out"
    );
    assert_eq!(listed.rows[0].trace_id, format!("{:0>32}", "1"));
    assert_eq!(listed.rows[0].status, Some(200));
    assert_eq!(listed.next, None);
    let q = stub.received()[0].param("q").unwrap().to_owned();
    assert!(
        q.starts_with(&format!(
            "{{ span.kn.entry = true && span.{} = \"{tenant}\"",
            kn_telemetry::tenant::ATTRIBUTE
        )),
        "{q}"
    );
    // P10: the search itself leaves the module's own calls out, and keeps a span with no route.
    assert!(
        q.contains(r#"(span.kn.route = nil || span.kn.route !~ "module\\.kn-observability\\..*")"#),
        "{q}"
    );
    let received = &stub.received()[0];
    assert_eq!(received.param("spss"), Some("1"));
    assert_eq!(received.param("most_recent"), Some("true"));

    // Named by filter[route], the module's own route is listed.
    let mut own = request_filter();
    own.route = Some("module.kn-observability.requests".to_owned());
    let listed = backends.requests(&scope, &own, &page(10)).await.unwrap();
    assert!(listed.rows.iter().any(|r| r.span_id == "0000000000000004"));
    let q = stub
        .received()
        .last()
        .unwrap()
        .param("q")
        .unwrap()
        .to_owned();
    assert!(!q.contains("span.kn.route = nil"), "{q}");

    // A page of one has a next cursor; the next page starts after it.
    let first = backends
        .requests(&scope, &request_filter(), &page(1))
        .await
        .unwrap();
    assert_eq!(first.rows.len(), 1);
    let cursor = first.next.clone().unwrap();
    let second = backends
        .requests(
            &scope,
            &request_filter(),
            &Page {
                size: 1,
                cursor: Some(cursor),
            },
        )
        .await
        .unwrap();
    assert_eq!(second.rows[0].span_id, "0000000000000005");
}

#[test]
fn ids_are_hex() {
    assert_eq!(
        hex_id("00F067AA0BA902B7", 8).as_deref(),
        Some("00f067aa0ba902b7")
    );
    assert_eq!(
        hex_id("AAAAAAAAAAE=", 8).as_deref(),
        Some("0000000000000001")
    );
    assert_eq!(hex_id("nope", 8), None);
}
