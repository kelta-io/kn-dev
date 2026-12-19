//! C12, C13: parameters, refusals and the JSON:API answers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::params::{self, Refusal};
use super::*;
use crate::query::{
    Cursor, EndpointFilter, EndpointsAnswer, LogFilter, MetricFilter, MetricSeries, MetricSummary,
    Page, Point, Quantile, RequestFilter, SeriesAnswer, SeriesFilter, SeriesMetric, StatusFilter,
};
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
    trace: Option<TraceDetail>,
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
    fn analytics_dashboard(
        &self,
    ) -> BoxFuture<'_, Result<Vec<crate::query::prometheus::analytics::AnalyticsMetric>, QueryError>>
    {
        Box::pin(std::future::ready(match &self.fail {
            Some(error) => Err(error.clone()),
            None => Ok(vec![]),
        }))
    }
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
        let result = self.trace.clone().ok_or(QueryError::NotFound);
        Box::pin(std::future::ready(result))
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

    fn metric_summary<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a MetricFilter,
    ) -> BoxFuture<'a, Result<MetricSummary, QueryError>> {
        self.scopes.lock().unwrap().push(*scope);
        let mut counts = Counts::default();
        counts.add(200, 8);
        counts.add(401, 2);
        let result = match &self.fail {
            Some(error) => Err(error.clone()),
            None => Ok(MetricSummary {
                range: filter.range,
                counts,
                latency: LatencyMs {
                    avg: Some(12.5),
                    p50: Some(10.0),
                    p95: None,
                    p99: None,
                },
            }),
        };
        Box::pin(std::future::ready(result))
    }

    fn metric_series<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a SeriesFilter,
    ) -> BoxFuture<'a, Result<SeriesAnswer, QueryError>> {
        self.scopes.lock().unwrap().push(*scope);
        let quantiles: Vec<Option<Quantile>> = if filter.quantiles.is_empty() {
            vec![None]
        } else {
            filter.quantiles.iter().copied().map(Some).collect()
        };
        let series = quantiles
            .into_iter()
            .map(|quantile| MetricSeries {
                metric: filter.metric,
                quantile,
                step_seconds: filter.step_seconds,
                points: vec![
                    Point {
                        at: filter.base.range.from,
                        value: Some(1.0),
                    },
                    Point {
                        at: filter.base.range.to,
                        value: None,
                    },
                ],
            })
            .collect();
        Box::pin(std::future::ready(Ok(SeriesAnswer {
            range: filter.base.range,
            series,
        })))
    }

    fn metric_endpoints<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a EndpointFilter,
    ) -> BoxFuture<'a, Result<EndpointsAnswer, QueryError>> {
        self.scopes.lock().unwrap().push(*scope);
        let rows = vec![
            endpoint(Some("core.api"), "GET", &[(200, 10)], Some(5.0)),
            endpoint(Some("core.api"), "POST", &[(200, 1), (500, 3)], Some(50.0)),
            endpoint(None, "_OTHER", &[(401, 2)], None),
        ];
        Box::pin(std::future::ready(Ok(EndpointsAnswer {
            range: filter.base.range,
            rows,
        })))
    }
}

fn endpoint(
    route: Option<&str>,
    method: &str,
    statuses: &[(u16, u64)],
    p95: Option<f64>,
) -> EndpointRow {
    let mut counts = Counts::default();
    for (status, n) in statuses {
        counts.add(*status, *n);
    }
    EndpointRow {
        route: route.map(str::to_owned),
        method: method.to_owned(),
        counts,
        latency: LatencyMs {
            p95,
            ..LatencyMs::default()
        },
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

fn series(list: &[(&str, &str)]) -> Result<SeriesFilter, Refusal> {
    params::metric_series(&pairs(list), now(), 720, 60)
}

/// Spec p5/18 C8, C10: every metrics parameter is parsed before the port; R14's unknown metric
/// and every hostile value are refused at their parameter.
#[test]
fn metric_filters_parse_and_refuse() {
    let summary = params::metric_summary(&pairs(&[]), now(), 720).unwrap();
    assert_eq!(summary.range.to, now());
    assert_eq!(summary.route, None);
    let summary = params::metric_summary(
        &pairs(&[("filter[route]", "core.api"), ("filter[method]", "_OTHER")]),
        now(),
        720,
    )
    .unwrap();
    assert_eq!(summary.route.as_deref(), Some("core.api"));
    assert_eq!(summary.method.as_deref(), Some("_OTHER"));
    for name in ["filter[tenant]", "metric", "step", "filter[metric]", "sort"] {
        refused_at(
            params::metric_summary(&pairs(&[(name, "x")]), now(), 720),
            "INVALID_QUERY",
            name,
        );
    }
    refused_at(
        params::metric_summary(
            &pairs(&[("filter[from]", "2025-01-01T00:00:00Z")]),
            now(),
            720,
        ),
        "RANGE_TOO_LONG",
        "filter[from]",
    );

    let latency = series(&[("filter[metric]", "latency")]).unwrap();
    assert_eq!(latency.quantiles, Quantile::ALL);
    let one = series(&[
        ("filter[metric]", "latency"),
        ("filter[quantile]", "p99,p50,p99"),
    ])
    .unwrap();
    assert_eq!(one.quantiles, [Quantile::P50, Quantile::P99]);
    assert!(
        series(&[("filter[metric]", "requests")])
            .unwrap()
            .quantiles
            .is_empty()
    );
    for metric in SeriesMetric::ALL {
        assert_eq!(
            series(&[("filter[metric]", metric.as_str())])
                .unwrap()
                .metric,
            metric
        );
    }
    refused_at(series(&[]), "INVALID_FILTER", "filter[metric]");
    let negate_tenant = format!("core.api\",{}!=\"", kn_telemetry::tenant::LOKI_ATTRIBUTE);
    for (name, value) in [
        ("filter[metric]", "active_requests"),
        ("filter[metric]", "up"),
        ("filter[metric]", ""),
        ("filter[route]", "core.api\"} or vector(1) #"),
        ("filter[route]", negate_tenant.as_str()),
        ("filter[method]", "GET|POST"),
        ("filter[method]", "GET\"} or {"),
        ("filter[method]", "other"),
        ("filter[step]", "1m])) or sum(rate(x[1m"),
        ("filter[step]", "+300"),
        ("filter[step]", "86401"),
        ("filter[quantile]", "0.5) or vector(1"),
        ("filter[quantile]", "p90"),
        ("filter[quantile]", ""),
    ] {
        let list = if name == "filter[metric]" {
            vec![(name, value)]
        } else {
            vec![("filter[metric]", "latency"), (name, value)]
        };
        refused_at(series(&list), "INVALID_FILTER", name);
    }
    refused_at(
        series(&[("filter[metric]", "requests"), ("filter[quantile]", "p50")]),
        "INVALID_FILTER",
        "filter[quantile]",
    );

    let endpoints = params::metric_endpoints(&pairs(&[]), now(), 720).unwrap();
    assert_eq!(endpoints.size, 20);
    assert!(!endpoints.has_errors);
    assert_eq!(
        endpoints.sort,
        params::Sort {
            key: params::SortKey::Requests,
            descending: true
        }
    );
    for value in ["tenant", "-startedAt", "requests,p95", "--p95", ""] {
        refused_at(
            params::metric_endpoints(&pairs(&[("sort", value)]), now(), 720),
            "INVALID_QUERY",
            "sort",
        );
    }
    for (name, value) in [
        ("filter[hasErrors]", "yes"),
        ("page[size]", "0"),
        ("page[size]", "101"),
    ] {
        refused_at(
            params::metric_endpoints(&pairs(&[(name, value)]), now(), 720),
            "INVALID_FILTER",
            name,
        );
    }
}

/// R3, C8: the default step is the smallest of the ladder with at most 360 points.
#[test]
fn default_step_follows_the_ladder() {
    let step = |hours: &str, min: u64| {
        let from = now()
            .checked_sub(jiff::SignedDuration::from_hours(hours.parse().unwrap()))
            .unwrap()
            .to_string();
        params::metric_series(
            &pairs(&[("filter[metric]", "requests"), ("filter[from]", &from)]),
            now(),
            8784,
            min,
        )
        .unwrap()
        .step_seconds
    };
    assert_eq!(step("1", 60), 60);
    assert_eq!(step("6", 60), 60);
    assert_eq!(step("24", 60), 300);
    assert_eq!(step("168", 60), 1800);
    assert_eq!(step("720", 60), 7200);
    assert_eq!(step("8784", 60), 86_400);
    assert_eq!(step("1", 120), 300, "never below the minimum step");
}

/// C8: a step below the minimum or with more than 1000 points is `STEP_TOO_SMALL` with the
/// smallest step the range allows.
#[test]
fn step_too_small_and_too_many_points() {
    let day = now()
        .checked_sub(jiff::SignedDuration::from_hours(24))
        .unwrap()
        .to_string();
    let with = |step: &str| {
        series(&[
            ("filter[metric]", "requests"),
            ("filter[from]", &day),
            ("filter[step]", step),
        ])
    };
    for step in ["1", "0", "59", "60"] {
        let refusal = with(step).unwrap_err();
        assert_eq!(
            (refusal.code, refusal.parameter.as_str()),
            ("STEP_TOO_SMALL", "filter[step]")
        );
        assert_eq!(
            refusal.meta,
            vec![("minStepSeconds".to_owned(), Value::from(87))]
        );
    }
    assert_eq!(with("87").unwrap().step_seconds, 87);
    assert_eq!(with("300").unwrap().step_seconds, 300);
    let hour = series(&[("filter[metric]", "requests"), ("filter[step]", "30")]).unwrap_err();
    assert_eq!(
        hour.meta,
        vec![("minStepSeconds".to_owned(), Value::from(60))]
    );
}

/// C8: sort by any column, a null last both ways, ties by route then method.
#[test]
fn endpoint_sort_and_ties() {
    let rows = || {
        vec![
            endpoint(Some("b"), "GET", &[(200, 5)], Some(9.0)),
            endpoint(Some("a"), "POST", &[(200, 5)], None),
            endpoint(Some("a"), "GET", &[(200, 5), (500, 1)], Some(1.0)),
            endpoint(None, "GET", &[(404, 2)], Some(9.0)),
        ]
    };
    let order = |key, descending| {
        let mut rows = rows();
        sort_endpoints(&mut rows, Sort { key, descending });
        rows.iter()
            .map(|row| format!("{} {}", row.method, row.route.as_deref().unwrap_or("-")))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        order(SortKey::Requests, true),
        ["GET a", "POST a", "GET b", "GET -"]
    );
    assert_eq!(
        order(SortKey::P95, true),
        ["GET -", "GET b", "GET a", "POST a"]
    );
    assert_eq!(
        order(SortKey::P95, false),
        ["GET a", "GET -", "GET b", "POST a"]
    );
    assert_eq!(
        order(SortKey::Errors, true),
        ["GET -", "GET a", "POST a", "GET b"]
    );
    assert_eq!(
        order(SortKey::Route, false),
        ["GET a", "POST a", "GET b", "GET -"]
    );
    assert_eq!(
        order(SortKey::Route, true),
        ["GET b", "GET a", "POST a", "GET -"]
    );
}

/// Spec p5/18 C1: the request log's `filter[method]` takes `_OTHER`, so an `_OTHER` endpoint row
/// opens its requests.
#[test]
fn other_method_is_a_request_filter() {
    let parsed = requests(&[("filter[method]", "_OTHER")]).unwrap();
    assert_eq!(parsed.filter.method.as_deref(), Some("_OTHER"));
    refused_at(
        requests(&[("filter[method]", "OTHER")]),
        "INVALID_FILTER",
        "filter[method]",
    );
}

#[tokio::test]
async fn metric_routes_answer_json_api() {
    let harness = Harness::start().await;
    let fixed = Arc::new(Fixed::default());
    let module = Api::new(fixed.clone(), settings(&[]).await)
        .register(harness.builder(version_files()))
        .build()
        .unwrap();
    let router = module.router();

    let (status, body) = call(&harness, &router, METRICS_SUMMARY, "/metrics/summary").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let violations = kn_jsonapi::check::document(&body);
    assert!(violations.is_empty(), "{violations:?} {body}");
    assert_eq!(body["data"]["type"], "metric-summaries");
    assert_eq!(body["data"]["id"], "summary");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["requests"], 10);
    assert_eq!(attributes["clientErrors"], 2);
    assert_eq!(attributes["authFailures"], 2);
    assert_eq!(attributes["errorRate"], 0.2);
    assert_eq!(
        attributes["latencyMs"],
        json!({"avg": 12.5, "p50": 10.0, "p95": null, "p99": null})
    );
    assert_eq!(body["meta"]["sampleRatio"], 1.0);
    let iso = |v: &Value| v.as_str().unwrap().len() == 20 && v.as_str().unwrap().ends_with('Z');
    assert!(
        iso(&body["meta"]["from"]) && iso(&body["meta"]["to"]),
        "{body}"
    );

    let (status, body) = call(
        &harness,
        &router,
        METRICS_SERIES,
        "/metrics/series?filter%5Bmetric%5D=latency&filter%5Bquantile%5D=p95",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(kn_jsonapi::check::document(&body).is_empty(), "{body}");
    assert_eq!(body["data"][0]["id"], "latency.p95");
    assert_eq!(body["data"][0]["attributes"]["unit"], "ms");
    assert_eq!(body["data"][0]["attributes"]["stepSeconds"], 60);
    assert_eq!(
        body["data"][0]["attributes"]["points"][1]["value"],
        Value::Null
    );

    let (status, body) = call(
        &harness,
        &router,
        METRICS_ENDPOINTS,
        "/metrics/endpoints?filter%5BhasErrors%5D=true&sort=-errors&page%5Bsize%5D=1",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(kn_jsonapi::check::document(&body).is_empty(), "{body}");
    assert_eq!(body["meta"]["total"], 2);
    let rows = body["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["type"], "metric-endpoints");
    assert_eq!(rows[0]["id"], "POST core.api");
    assert_eq!(rows[0]["attributes"]["statuses"], json!({"500": 3}));
    assert_eq!(rows[0]["attributes"]["serverErrors"], 3);

    let (status, body) = call(
        &harness,
        &router,
        METRICS_SERIES,
        "/metrics/series?filter%5Bmetric%5D=up",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["errors"][0]["source"]["parameter"], "filter[metric]");
    let scopes = fixed.scopes.lock().unwrap();
    assert_eq!(scopes.len(), 3, "refused calls never reach the port");
    assert!(
        scopes
            .iter()
            .all(|scope| scope.tenant() == harness.platform.tenant_id())
    );
}

#[tokio::test]
async fn metric_failures_answer_424_with_the_metrics_backend() {
    let harness = Harness::start().await;
    for (error, code, reason) in [
        (
            QueryError::Unavailable(Backend::Metrics),
            "TELEMETRY_UNAVAILABLE",
            None,
        ),
        (
            QueryError::TooLarge(Backend::Metrics),
            "TELEMETRY_ANSWER_TOO_LARGE",
            None,
        ),
        (
            QueryError::Failed(Backend::Metrics),
            "TELEMETRY_QUERY_FAILED",
            None,
        ),
        (
            QueryError::MetricMissing,
            "TELEMETRY_QUERY_FAILED",
            Some("metric-missing"),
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
        let (status, body) = call(
            &harness,
            &module.router(),
            METRICS_SUMMARY,
            "/metrics/summary",
        )
        .await;
        assert_eq!(status, StatusCode::FAILED_DEPENDENCY);
        assert_eq!(body["errors"][0]["code"], code);
        assert_eq!(body["errors"][0]["meta"]["backend"], "metrics");
        assert_eq!(body["errors"][0]["meta"]["reason"].as_str(), reason);
    }
}

fn span(id: &str, parent: Option<&str>, at: i128) -> SpanRow {
    let mut attributes = Map::new();
    attributes.insert("http.route".to_owned(), json!("<b>core.api.records</b>"));
    SpanRow {
        span_id: id.to_owned(),
        parent_span_id: parent.map(str::to_owned),
        name: format!("span {id}"),
        service: Some("kn-core".to_owned()),
        kind: "server",
        started_at: at,
        duration_ns: 2_000_000,
        status: "ok",
        attributes,
    }
}

/// Kn-dev spec p4/16 C10: a trace's spans as resources for the view's interval tree, and one span
/// with its attributes for the property list; the path's ids are checked, a span the trace does
/// not hold is `404`, and the answer is the call's tenant's trace only.
#[tokio::test]
async fn span_routes_answer_the_trace_s_spans_as_resources() {
    let harness = Harness::start().await;
    let trace = "ab".repeat(16);
    let fixed = Arc::new(Fixed {
        trace: Some(TraceDetail {
            trace_id: trace.clone(),
            entries: vec![row(1)],
            spans: vec![
                span("00000000000000a1", None, 1_000),
                span("00000000000000a2", Some("00000000000000a1"), 2_000),
            ],
        }),
        ..Fixed::default()
    });
    let api = Api::new(fixed.clone(), settings(&[]).await);
    let module = api
        .register(harness.builder(version_files()))
        .build()
        .unwrap();
    let router = module.router();

    let (status, body) = call(
        &harness,
        &router,
        REQUEST_SPANS,
        &format!("/requests/{trace}/spans"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let violations = kn_jsonapi::check::document(&body);
    assert!(violations.is_empty(), "{violations:?} {body}");
    let data = body["data"].as_array().unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data[1]["type"], "spans");
    assert_eq!(data[1]["id"], "00000000000000a2");
    assert_eq!(data[1]["attributes"]["parentSpanId"], "00000000000000a1");
    assert_eq!(data[1]["attributes"]["durationMs"], 2.0);
    assert!(data[1]["attributes"].get("spanId").is_none());

    let (status, body) = call(
        &harness,
        &router,
        REQUEST_SPAN,
        &format!("/requests/{trace}/spans/00000000000000a2"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], "00000000000000a2");
    assert_eq!(
        body["data"]["attributes"]["attributes"]["http.route"],
        "<b>core.api.records</b>"
    );

    for (key, rest, code) in [
        (
            REQUEST_SPAN,
            format!("/requests/{trace}/spans/00000000000000ff"),
            "SPAN_NOT_FOUND",
        ),
        (
            REQUEST_SPAN,
            format!("/requests/{trace}/spans/zz"),
            "INVALID_SPAN_ID",
        ),
        (
            REQUEST_SPANS,
            "/requests/zz/spans".to_owned(),
            "INVALID_TRACE_ID",
        ),
    ] {
        let (_, body) = call(&harness, &router, key, &rest).await;
        assert_eq!(body["errors"][0]["code"], code, "{rest}");
    }
    let (status, body) = call(
        &harness,
        &router,
        REQUEST_SPANS,
        &format!("/requests/{trace}/spans?filter%5Btenant%5D=x"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["errors"][0]["code"], "INVALID_QUERY");
    assert!(
        fixed
            .scopes
            .lock()
            .unwrap()
            .iter()
            .all(|scope| scope.tenant() == harness.platform.tenant_id())
    );
}

/// Kn-dev spec p4/16 C10: a trace's log lines without a range read the whole allowed window; any
/// other log query keeps the last hour.
#[test]
fn a_trace_s_logs_default_to_the_allowed_window() {
    let trace = "ab".repeat(16);
    let parsed = logs(&[("filter[traceId]", trace.as_str())]).unwrap();
    assert_eq!(
        parsed
            .filter
            .range
            .to
            .duration_since(parsed.filter.range.from),
        jiff::SignedDuration::from_hours(168)
    );
    let parsed = logs(&[]).unwrap();
    assert_eq!(
        parsed
            .filter
            .range
            .to
            .duration_since(parsed.filter.range.from),
        jiff::SignedDuration::from_hours(1)
    );
}
