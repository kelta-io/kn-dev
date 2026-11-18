//! C12, C13: parameters, refusals and the JSON:API answers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::params::{self, Refusal};
use super::*;
use crate::query::{Cursor, LogFilter, Page, RequestFilter, StatusFilter};
use crate::test_support::{Harness, settings, version_files};
use futures::future::BoxFuture;
use http::Method;
use kn_module::testing::CallOptions;
use std::sync::Mutex;

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn now() -> Timestamp {
    "2026-11-17T12:00:00Z".parse().unwrap()
}

fn requests(list: &[(&str, &str)]) -> Result<params::Parsed<RequestFilter>, Refusal> {
    params::requests(&pairs(list), now(), 168)
}

fn logs(list: &[(&str, &str)]) -> Result<params::Parsed<LogFilter>, Refusal> {
    params::logs(&pairs(list), now(), 168)
}

fn refused_at<T: std::fmt::Debug>(result: Result<T, Refusal>, code: &str, parameter: &str) {
    let refusal = result.unwrap_err();
    assert_eq!(
        (refusal.code, refusal.parameter.as_str()),
        (code, parameter),
        "{refusal:?}"
    );
}

#[test]
fn filters_parse_and_refuse() {
    let parsed = requests(&[]).unwrap();
    assert_eq!(parsed.filter.range.to, now());
    assert_eq!(
        parsed
            .filter
            .range
            .to
            .duration_since(parsed.filter.range.from)
            .as_secs(),
        3600
    );
    assert_eq!(
        parsed.page,
        Page {
            size: 50,
            cursor: None
        }
    );

    let parsed = requests(&[
        ("filter[from]", "2026-11-17T10:00:00Z"),
        ("filter[to]", "2026-11-17T11:00:00.5+01:00"),
        ("filter[method]", "POST"),
        ("filter[status]", "5xx"),
        ("filter[path]", "/acme/api/\"x\""),
        ("filter[route]", "core.api.records"),
        ("filter[user]", "0192f4c4-6c8a-7cc3-9b4e-3f1d2a6b9c10"),
        ("filter[requestId]", "req-1.A_b"),
        ("filter[minDurationMs]", "12.5"),
        ("page[size]", "100"),
        ("sort", "-startedAt"),
    ])
    .unwrap();
    assert_eq!(parsed.filter.status, Some(StatusFilter::Class(5)));
    assert_eq!(parsed.filter.min_duration_us, Some(12_500));
    assert_eq!(parsed.page.size, 100);
    assert_eq!(
        parsed.next[0],
        ("filter[from]".to_owned(), "2026-11-17T10:00:00Z".to_owned())
    );
    assert_eq!(parsed.next[1].0, "filter[to]");
    assert_eq!(
        requests(&[("filter[status]", "404")])
            .unwrap()
            .filter
            .status,
        Some(StatusFilter::Exact(404))
    );

    for (name, value) in [
        ("filter[from]", "yesterday"),
        ("filter[to]", "2026-13-01T00:00:00Z"),
        ("filter[method]", "get"),
        ("filter[method]", "TRACE"),
        ("filter[status]", "6xx"),
        ("filter[status]", "99"),
        ("filter[status]", "600"),
        ("filter[status]", "5xx || true"),
        ("filter[path]", ""),
        ("filter[route]", "Core.Api"),
        ("filter[route]", "core api"),
        ("filter[user]", "not-a-uuid"),
        ("filter[requestId]", "a/b"),
        ("filter[minDurationMs]", "-1"),
        ("filter[minDurationMs]", "3600001"),
        ("filter[minDurationMs]", "NaN"),
        ("page[size]", "0"),
        ("page[size]", "101"),
        ("page[cursor]", "garbage"),
    ] {
        refused_at(requests(&[(name, value)]), "INVALID_FILTER", name);
    }
    let long = "a".repeat(201);
    refused_at(
        requests(&[("filter[path]", &long)]),
        "INVALID_FILTER",
        "filter[path]",
    );
    assert!(
        requests(&[("filter[path]", &"é".repeat(200))]).is_ok(),
        "characters, not bytes"
    );

    refused_at(
        requests(&[
            ("filter[from]", "2026-11-17T11:00:00Z"),
            ("filter[to]", "2026-11-17T11:00:00Z"),
        ]),
        "INVALID_RANGE",
        "filter[from]",
    );
    let too_long = requests(&[
        ("filter[from]", "2026-11-01T00:00:00Z"),
        ("filter[to]", "2026-11-17T00:00:00Z"),
    ]);
    let refusal = too_long.unwrap_err();
    assert_eq!(refusal.code, "RANGE_TOO_LONG");
    assert_eq!(
        refusal.meta,
        vec![("maxHours".to_owned(), serde_json::json!(168))]
    );

    let parsed = logs(&[
        ("filter[level]", "warn"),
        ("filter[service]", "kn-core"),
        ("filter[traceId]", "4BF92F3577B34DA6A3CE929D0E0E4736"),
        ("filter[q]", "time\"out"),
        ("page[size]", "500"),
        ("sort", "-timestamp"),
    ])
    .unwrap();
    assert_eq!(
        parsed.filter.trace_id.unwrap().as_str(),
        "4bf92f3577b34da6a3ce929d0e0e4736"
    );
    assert_eq!(logs(&[]).unwrap().page.size, 100);
    for (name, value) in [
        ("filter[level]", "fatal"),
        ("filter[service]", "Kn-Core"),
        ("filter[traceId]", "00000000000000000000000000000000"),
        ("filter[traceId]", "4bf92f35"),
        ("filter[q]", ""),
        ("page[size]", "501"),
    ] {
        refused_at(logs(&[(name, value)]), "INVALID_FILTER", name);
    }
}

#[test]
fn unknown_parameter_is_refused() {
    for name in [
        "filter[tenant]",
        "q",
        "include",
        "fields[requests]",
        "page[number]",
        "filter[level]",
    ] {
        refused_at(requests(&[(name, "x")]), "INVALID_QUERY", name);
    }
    refused_at(
        logs(&[("filter[status]", "5xx")]),
        "INVALID_QUERY",
        "filter[status]",
    );
    // A repeated parameter is refused, so no value hides behind another.
    refused_at(
        requests(&[("filter[method]", "GET"), ("filter[method]", "POST")]),
        "INVALID_QUERY",
        "filter[method]",
    );
}

#[test]
fn sort_other_than_newest_first_is_refused() {
    for value in ["startedAt", "-durationMs", "", "-startedAt,id"] {
        refused_at(requests(&[("sort", value)]), "INVALID_QUERY", "sort");
    }
    refused_at(logs(&[("sort", "timestamp")]), "INVALID_QUERY", "sort");
}

/// A port that answers fixed rows and records the scopes it was given.
#[derive(Default)]
struct Fixed {
    scopes: Mutex<Vec<TenantScope>>,
    fail: Option<QueryError>,
}

fn row(i: i128) -> RequestRow {
    RequestRow {
        span_id: format!("{i:016x}"),
        trace_id: format!("{i:032x}"),
        request_id: Some("r1".to_owned()),
        started_at: 1_763_380_800_000_000_000 - i,
        duration_ns: 1_234_567,
        method: Some("GET".to_owned()),
        path: Some("<script>alert(1)</script>".to_owned()),
        route: Some("core.api.records".to_owned()),
        status: Some(200),
        user: None,
    }
}

impl TelemetryQuery for Fixed {
    fn requests<'a>(
        &'a self,
        scope: &'a TenantScope,
        _filter: &'a RequestFilter,
        page: &'a Page,
    ) -> BoxFuture<'a, Result<Listed<RequestRow>, QueryError>> {
        self.scopes.lock().unwrap().push(*scope);
        let result = match &self.fail {
            Some(error) => Err(error.clone()),
            None => Ok(Listed {
                rows: (1..=page.size as i128).map(row).collect(),
                next: Some(Cursor {
                    t: 5,
                    id: "0000000000000002".to_owned(),
                }),
            }),
        };
        Box::pin(std::future::ready(result))
    }

    fn request<'a>(
        &'a self,
        scope: &'a TenantScope,
        _trace: &'a TraceId,
    ) -> BoxFuture<'a, Result<TraceDetail, QueryError>> {
        self.scopes.lock().unwrap().push(*scope);
        Box::pin(std::future::ready(Err(QueryError::NotFound)))
    }

    fn logs<'a>(
        &'a self,
        scope: &'a TenantScope,
        _filter: &'a LogFilter,
        _page: &'a Page,
    ) -> BoxFuture<'a, Result<Listed<LogRow>, QueryError>> {
        self.scopes.lock().unwrap().push(*scope);
        Box::pin(std::future::ready(Err(QueryError::Unavailable(
            Backend::Logs,
        ))))
    }
}

async fn call(
    harness: &Harness,
    router: &axum::Router,
    key: &str,
    rest: &str,
) -> (StatusCode, Value) {
    let call = harness
        .platform
        .route_call(key, Method::GET, rest, None, &CallOptions::default());
    let answer = harness.platform.send(router.clone(), &call).await.unwrap();
    assert_eq!(answer.content_type(), Some(kn_jsonapi::MEDIA_TYPE));
    (answer.status, answer.json().unwrap())
}

#[tokio::test]
async fn routes_answer_json_api_with_the_call_s_tenant() {
    let harness = Harness::start().await;
    let fixed = Arc::new(Fixed::default());
    let api = Api::new(fixed.clone(), settings(&[]).await);
    let module = api
        .register(harness.builder(version_files()))
        .build()
        .unwrap();
    let router = module.router();

    let (status, body) = call(&harness, &router, REQUESTS, "/requests?page%5Bsize%5D=2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let violations = kn_jsonapi::check::document(&body);
    assert!(violations.is_empty(), "{violations:?} {body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2);
    assert_eq!(body["data"][0]["type"], "requests");
    assert_eq!(body["data"][0]["attributes"]["durationMs"], 1.234);
    assert_eq!(
        body["data"][0]["attributes"]["path"],
        "<script>alert(1)</script>"
    );
    assert_eq!(body["meta"]["sampleRatio"], 1.0);
    let next = body["links"]["next"].as_str().unwrap();
    assert!(
        next.contains("/modules/kn-observability/requests?filter%5Bfrom%5D="),
        "{next}"
    );
    assert!(
        next.contains("page%5Bsize%5D=2") && next.contains("page%5Bcursor%5D="),
        "{next}"
    );
    // The next link's parameters parse back, cursor included.
    let query = next.split_once('?').unwrap().1;
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    assert!(
        params::requests(&pairs, Timestamp::now(), 168)
            .unwrap()
            .page
            .cursor
            .is_some()
    );

    let (status, body) = call(
        &harness,
        &router,
        REQUESTS,
        "/requests?filter%5Btenant%5D=x",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["errors"][0]["code"], "INVALID_QUERY");
    assert_eq!(body["errors"][0]["source"]["parameter"], "filter[tenant]");

    let (status, body) = call(&harness, &router, REQUEST, "/requests/zz").await;
    assert_eq!(
        (status, body["errors"][0]["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("INVALID_TRACE_ID"))
    );
    let (status, body) = call(
        &harness,
        &router,
        REQUEST,
        &format!("/requests/{}", "ab".repeat(16)),
    )
    .await;
    assert_eq!(
        (status, body["errors"][0]["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("REQUEST_NOT_FOUND"))
    );

    let (status, body) = call(&harness, &router, LOGS, "/logs").await;
    assert_eq!(status, StatusCode::FAILED_DEPENDENCY);
    assert_eq!(body["errors"][0]["code"], "TELEMETRY_UNAVAILABLE");
    assert_eq!(body["errors"][0]["meta"]["backend"], "logs");

    let scopes = fixed.scopes.lock().unwrap();
    assert_eq!(scopes.len(), 3, "refused calls never reach the port");
    assert!(
        scopes
            .iter()
            .all(|scope| scope.tenant() == harness.platform.tenant_id())
    );
}

#[tokio::test]
async fn backend_failures_answer_424_with_their_backend() {
    let harness = Harness::start().await;
    for (error, code) in [
        (
            QueryError::Unavailable(Backend::Traces),
            "TELEMETRY_UNAVAILABLE",
        ),
        (
            QueryError::Failed(Backend::Traces),
            "TELEMETRY_QUERY_FAILED",
        ),
        (
            QueryError::TooLarge(Backend::Traces),
            "TELEMETRY_ANSWER_TOO_LARGE",
        ),
    ] {
        let fixed = Arc::new(Fixed {
            fail: Some(error),
            ..Fixed::default()
        });
        let module = Api::new(fixed, settings(&[]).await)
            .register(harness.builder(version_files()))
            .build()
            .unwrap();
        let (status, body) = call(&harness, &module.router(), REQUESTS, "/requests").await;
        assert_eq!(status, StatusCode::FAILED_DEPENDENCY);
        assert_eq!(body["errors"][0]["code"], code);
        assert_eq!(body["errors"][0]["meta"]["backend"], "traces");
    }
}
