//! Spec p5/18 C3–C7, C22: the metrics adapter against stub Prometheus APIs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::query::TelemetryQuery as _;
use crate::query::tests::backends;
use crate::settings::{
    CALLS_METRIC, MAX_CONCURRENT_QUERIES, METRICS_ORG_ID, METRICS_URL, ORG_ID, TIMEOUT_MS,
};
use crate::test_support::{Recorded, Stub};
use axum::response::IntoResponse;
use http::StatusCode;
use kn_config::Secret;
use kn_telemetry::tenant::LOKI_ATTRIBUTE as TENANT;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use url::Url;
use uuid::Uuid;

const CALLS: &str = "traces_spanmetrics_calls_total";
const BUCKET: &str = "traces_spanmetrics_latency_bucket";

fn hour() -> Range {
    let to = Timestamp::now();
    Range {
        from: to.checked_sub(jiff::SignedDuration::from_hours(1)).unwrap(),
        to,
    }
}

fn base(route: Option<&str>, method: Option<&str>) -> MetricFilter {
    MetricFilter {
        range: hour(),
        route: route.map(str::to_owned),
        method: method.map(str::to_owned),
    }
}

fn vector(result: Value) -> Value {
    json!({"status": "success", "data": {"resultType": "vector", "result": result}})
}

fn matrix(result: Value) -> Value {
    json!({"status": "success", "data": {"resultType": "matrix", "result": result}})
}

fn names() -> Value {
    json!({"status": "success", "data": [CALLS, BUCKET]})
}

fn series(labels: Value, value: &str) -> Value {
    json!({"metric": labels, "value": [1_700_000_000.0, value]})
}

/// The answer of a stub store holding tenant `tenant`'s numbers: 8 × `200` and 2 × `401` on
/// `core.api GET`, 5 × `500` on `core.api POST`; sums and quantiles to match.
fn store(tenant: String) -> impl Fn(&Recorded) -> axum::response::Response + Send + Sync {
    move |recorded| {
        let t = tenant.as_str();
        if recorded.path.ends_with("/label/__name__/values") {
            return axum::Json(names()).into_response();
        }
        let query = recorded.param("query").unwrap_or_default().to_owned();
        let grouped = query.contains("kn_route, http_request_method");
        let body = if recorded.path.ends_with("/query_range") {
            let start: i64 = recorded.param("start").unwrap().parse().unwrap();
            matrix(json!([{
                "metric": {TENANT: t},
                "values": [[start, "2.4"], [start + 60, "NaN"]],
            }]))
        } else if query.starts_with("histogram_quantile") {
            let value = if query.contains("0.5,") {
                "0.01"
            } else {
                "0.2"
            };
            if grouped {
                vector(json!([
                    series(
                        json!({TENANT: t, "kn_route": "core.api", "http_request_method": "GET"}),
                        value
                    ),
                    series(
                        json!({TENANT: t, "kn_route": "core.api", "http_request_method": "POST"}),
                        "NaN"
                    ),
                ]))
            } else {
                vector(json!([series(json!({TENANT: t}), value)]))
            }
        } else if query.contains("http_response_status_code)") {
            if grouped {
                vector(json!([
                    series(
                        json!({TENANT: t, "kn_route": "core.api", "http_request_method": "GET", "http_response_status_code": "200"}),
                        "7.6"
                    ),
                    series(
                        json!({TENANT: t, "kn_route": "core.api", "http_request_method": "GET", "http_response_status_code": "401"}),
                        "2.2"
                    ),
                    series(
                        json!({TENANT: t, "kn_route": "core.api", "http_request_method": "POST", "http_response_status_code": "500"}),
                        "5"
                    ),
                ]))
            } else {
                vector(json!([
                    series(
                        json!({TENANT: t, "http_response_status_code": "200"}),
                        "7.6"
                    ),
                    series(
                        json!({TENANT: t, "http_response_status_code": "401"}),
                        "2.2"
                    ),
                    series(json!({TENANT: t, "http_response_status_code": "500"}), "5"),
                ]))
            }
        } else if query.contains("_sum{") {
            vector(json!([series(
                json!({TENANT: t, "kn_route": "core.api", "http_request_method": "GET"}),
                "1.5"
            )]))
        } else if query.contains("_count{") {
            vector(json!([series(
                json!({TENANT: t, "kn_route": "core.api", "http_request_method": "GET"}),
                "10"
            )]))
        } else {
            json!({"status": "error", "errorType": "bad_data", "error": "unexpected"})
        };
        axum::Json(body).into_response()
    }
}

async fn metrics_backends(url: &str, extra: &[(&str, Value)]) -> crate::query::Backends {
    let mut values = vec![(METRICS_URL, json!(url)), (TIMEOUT_MS, json!(1_000))];
    values.extend_from_slice(extra);
    backends(&values).await
}

fn queries(stub: &Stub) -> Vec<String> {
    stub.received()
        .iter()
        .filter_map(|r| r.param("query").map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn counts_come_from_one_query_and_add_up() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let stub = Stub::start(store(tenant.hyphenated().to_string())).await;
    let backends = metrics_backends(&stub.url, &[]).await;
    let summary = backends
        .metric_summary(&scope, &base(None, None))
        .await
        .unwrap();
    let counts = &summary.counts;
    assert_eq!(counts.requests, 8 + 2 + 5);
    assert_eq!(counts.requests, counts.statuses.values().sum::<u64>() + 8);
    assert_eq!((counts.client_errors, counts.server_errors), (2, 5));
    assert_eq!((counts.auth_failures, counts.rate_limited), (2, 0));
    assert_eq!(counts.error_rate(), Some(0.4667));
    assert_eq!(summary.latency.avg, Some(150.0));
    assert_eq!(summary.latency.p50, Some(10.0));
    assert_eq!(summary.latency.p99, Some(200.0));
    let sent = queries(&stub);
    assert_eq!(sent.len(), 6, "{sent:?}");
    assert_eq!(
        sent.iter().filter(|q| q.contains(CALLS)).count(),
        1,
        "every count from one query: {sent:?}"
    );

    let endpoints = backends
        .metric_endpoints(
            &scope,
            &EndpointFilter {
                base: base(None, None),
            },
        )
        .await
        .unwrap();
    let mut rows = endpoints.rows;
    rows.sort_by(|a, b| a.method.cmp(&b.method));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].method, "GET");
    assert_eq!(rows[0].counts.requests, 10);
    assert_eq!(rows[0].counts.statuses.get(&401), Some(&2));
    assert_eq!(rows[0].latency.avg, Some(150.0));
    assert_eq!(rows[1].counts.server_errors, 5);
    assert_eq!(rows[1].latency.p95, None, "NaN is null");
    assert_eq!(rows[1].latency.avg, None);
}

/// C4, C7: a WebSocket's span lasts as long as its connection, so no latency query reads a `101`,
/// with or without filters; the counts keep it.
#[tokio::test]
async fn upgraded_connections_count_but_have_no_latency() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let matcher = "http_response_status_code!=\"101\"";
    for route in [None, Some("realtime.socket")] {
        let stub = Stub::start(store(tenant.hyphenated().to_string())).await;
        let backends = metrics_backends(&stub.url, &[]).await;
        let base = || base(route, Some("GET"));
        backends.metric_summary(&scope, &base()).await.unwrap();
        backends
            .metric_endpoints(&scope, &EndpointFilter { base: base() })
            .await
            .unwrap();
        for metric in [SeriesMetric::Latency, SeriesMetric::Requests] {
            let filter = SeriesFilter {
                base: base(),
                metric,
                quantiles: Quantile::ALL.to_vec(),
                step_seconds: 60,
            };
            backends.metric_series(&scope, &filter).await.unwrap();
        }
        let sent = queries(&stub);
        let (counts, latency): (Vec<_>, Vec<_>) = sent.iter().partition(|q| q.contains(CALLS));
        // The summary and the endpoints send one count and five latency queries each, the two
        // series one count and three quantiles.
        assert_eq!((counts.len(), latency.len()), (3, 13), "{sent:?}");
        assert!(counts.iter().all(|q| !q.contains("101")), "{counts:?}");
        assert!(latency.iter().all(|q| q.contains(matcher)), "{latency:?}");
    }
}

#[tokio::test]
async fn range_is_aligned_to_the_step() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let stub = Stub::start(store(tenant.hyphenated().to_string())).await;
    let backends = metrics_backends(&stub.url, &[]).await;
    let from: Timestamp = "2026-11-17T10:00:17Z".parse().unwrap();
    let to: Timestamp = "2026-11-17T11:02:41Z".parse().unwrap();
    let filter = SeriesFilter {
        base: MetricFilter {
            range: Range { from, to },
            route: None,
            method: None,
        },
        metric: SeriesMetric::Requests,
        quantiles: Vec::new(),
        step_seconds: 300,
    };
    let answer = backends.metric_series(&scope, &filter).await.unwrap();
    assert_eq!(answer.range.from.to_string(), "2026-11-17T10:00:00Z");
    assert_eq!(answer.range.to.to_string(), "2026-11-17T11:00:00Z");
    let points = &answer.series[0].points;
    assert_eq!(points.len(), 13);
    assert!(
        points
            .windows(2)
            .all(|w| w[1].at.as_second() - w[0].at.as_second() == 300)
    );
    assert_eq!(points[0].value, Some(2.4));
    assert_eq!(points[1].value, Some(0.0), "a count with no sample is 0");
    let range = stub
        .received()
        .into_iter()
        .find(|r| r.path.ends_with("/query_range"))
        .unwrap();
    assert_eq!(range.param("step"), Some("300"));
    assert!(range.param("query").unwrap().contains("[300s]"));

    // The summary aligns to the minute.
    let summary = align(Range { from, to }, 60);
    assert_eq!(summary.from.to_string(), "2026-11-17T10:00:00Z");
    assert_eq!(summary.to.to_string(), "2026-11-17T11:02:00Z");
    let short = align(
        Range {
            from: "2026-11-17T10:00:10Z".parse().unwrap(),
            to: "2026-11-17T10:00:20Z".parse().unwrap(),
        },
        60,
    );
    assert_eq!(short.to.as_second() - short.from.as_second(), 60);
}

#[tokio::test]
async fn nan_latency_is_null_and_missing_counts_are_zero() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let stub = Stub::start(|recorded: &Recorded| {
        if recorded.path.ends_with("/label/__name__/values") {
            return axum::Json(names()).into_response();
        }
        if recorded.path.ends_with("/query_range") {
            return axum::Json(matrix(json!([]))).into_response();
        }
        axum::Json(vector(json!([]))).into_response()
    })
    .await;
    let backends = metrics_backends(&stub.url, &[]).await;
    let summary = backends
        .metric_summary(&scope, &base(None, None))
        .await
        .unwrap();
    assert_eq!(summary.counts, Counts::default());
    assert_eq!(summary.latency, LatencyMs::default());
    let latency = backends
        .metric_series(
            &scope,
            &SeriesFilter {
                base: base(None, None),
                metric: SeriesMetric::Latency,
                quantiles: vec![Quantile::P95],
                step_seconds: 60,
            },
        )
        .await
        .unwrap();
    assert!(latency.series[0].points.iter().all(|p| p.value.is_none()));
    let errors = backends
        .metric_series(
            &scope,
            &SeriesFilter {
                base: base(None, None),
                metric: SeriesMetric::ServerErrors,
                quantiles: Vec::new(),
                step_seconds: 60,
            },
        )
        .await
        .unwrap();
    assert!(errors.series[0].points.iter().all(|p| p.value == Some(0.0)));
    assert!(errors.series[0].points.len() >= 60);
}

#[test]
fn error_rate_is_null_without_requests() {
    assert_eq!(Counts::default().error_rate(), None);
    let mut counts = Counts::default();
    counts.add(200, 3);
    assert_eq!(counts.error_rate(), Some(0.0));
    counts.add(429, 1);
    assert_eq!(counts.error_rate(), Some(0.25));
    assert_eq!(counts.rate_limited, 1);
    counts.add(404, 0);
    assert!(
        !counts.statuses.contains_key(&404),
        "a zero count is no status"
    );
}

#[tokio::test]
async fn series_without_the_tenant_are_dropped_and_counted() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let other = Uuid::now_v7().hyphenated().to_string();
    let mine = tenant.hyphenated().to_string();
    let stub = Stub::start(move |recorded: &Recorded| {
        if recorded.path.ends_with("/label/__name__/values") {
            return axum::Json(names()).into_response();
        }
        // A backend that ignores the matchers: every tenant's series, and one with none.
        axum::Json(vector(json!([
            series(
                json!({TENANT: mine, "http_response_status_code": "200"}),
                "3"
            ),
            series(
                json!({TENANT: other, "http_response_status_code": "200"}),
                "1000"
            ),
            series(json!({"http_response_status_code": "200"}), "1000"),
            series(
                json!({TENANT: mine.to_uppercase(), "http_response_status_code": "200"}),
                "1000"
            ),
        ])))
        .into_response()
    })
    .await;
    let backends = metrics_backends(&stub.url, &[]).await;
    let before = dropped::total(Backend::Metrics);
    let summary = backends
        .metric_summary(&scope, &base(None, None))
        .await
        .unwrap();
    assert_eq!(summary.counts.requests, 3);
    assert!(dropped::total(Backend::Metrics) - before >= 3 * 6);
}

#[test]
fn series_with_invalid_labels_are_dropped() {
    let tenant = "t";
    let shape = Shape::Instant { time: 0 };
    let required = Required {
        method: true,
        status: true,
    };
    let ok = json!({TENANT: tenant, "kn_route": "core.api", "http_request_method": "_OTHER", "http_response_status_code": "404"});
    let mut bad = Vec::new();
    for (key, value) in [
        ("kn_route", "<script>"),
        ("kn_route", "Core.Api"),
        ("http_request_method", "PROPFIND"),
        ("http_request_method", "other"),
        ("http_response_status_code", "99"),
        ("http_response_status_code", "600"),
        ("http_response_status_code", "2xx"),
        ("http_response_status_code", "0200"),
    ] {
        let mut labels = ok.clone();
        labels[key] = json!(value);
        bad.push(series(labels, "1"));
    }
    let mut no_method = ok.clone();
    no_method
        .as_object_mut()
        .unwrap()
        .remove("http_request_method");
    bad.push(series(no_method, "1"));
    let mut all = bad.clone();
    all.push(series(ok, "1"));
    let data = json!({"resultType": "vector", "result": all});
    let before = dropped::total(Backend::Metrics);
    let kept = checked(&data, shape, tenant, required).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].method.as_deref(), Some("_OTHER"));
    assert_eq!(kept[0].status, Some(404));
    assert!(dropped::total(Backend::Metrics) - before >= bad.len() as u64);
    // The wrong result type is refused.
    assert!(
        checked(
            &data,
            Shape::Range {
                start: 0,
                end: 0,
                step: 60
            },
            tenant,
            required
        )
        .is_none()
    );
}

#[tokio::test]
async fn missing_metric_is_query_failed_not_zeros() {
    let scope = TenantScope::for_tests(Uuid::now_v7());
    let stub = Stub::start(|recorded: &Recorded| {
        if recorded.path.ends_with("/label/__name__/values") {
            return axum::Json(json!({"status": "success", "data": [CALLS]})).into_response();
        }
        axum::Json(vector(json!([]))).into_response()
    })
    .await;
    let backends = metrics_backends(&stub.url, &[]).await;
    assert_eq!(
        backends
            .metric_summary(&scope, &base(None, None))
            .await
            .unwrap_err(),
        QueryError::MetricMissing
    );
    assert!(
        queries(&stub).is_empty(),
        "no query runs before the probe passes"
    );
    let probe = &stub.received()[0];
    let matched: Vec<&str> = probe
        .query
        .iter()
        .filter(|(n, _)| n == "match[]")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(matched, [CALLS, BUCKET]);
    // A renamed metric is probed under its new name.
    let renamed = metrics_backends(&stub.url, &[(CALLS_METRIC, json!("other_calls_total"))]).await;
    assert_eq!(
        renamed
            .metric_summary(&scope, &base(None, None))
            .await
            .unwrap_err(),
        QueryError::MetricMissing
    );
}

#[tokio::test]
async fn probe_is_cached_once_found() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let stub = Stub::start(store(tenant.hyphenated().to_string())).await;
    let backends = metrics_backends(&stub.url, &[]).await;
    backends
        .metric_summary(&scope, &base(None, None))
        .await
        .unwrap();
    backends
        .metric_summary(&scope, &base(Some("core.api"), None))
        .await
        .unwrap();
    let probes = stub
        .received()
        .iter()
        .filter(|r| r.path.ends_with("/label/__name__/values"))
        .count();
    assert_eq!(probes, 1);
}

#[tokio::test]
async fn error_answers_map_to_424_codes() {
    let scope = TenantScope::for_tests(Uuid::now_v7());
    let cases: Vec<(StatusCode, Value, QueryError)> = vec![
        (
            StatusCode::TOO_MANY_REQUESTS,
            json!({}),
            QueryError::Unavailable(Backend::Metrics),
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"status": "error", "errorType": "unavailable"}),
            QueryError::Unavailable(Backend::Metrics),
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({"status": "error", "errorType": "execution", "error": "too many samples"}),
            QueryError::TooLarge(Backend::Metrics),
        ),
        (
            StatusCode::BAD_REQUEST,
            json!({"status": "error", "errorType": "bad_data"}),
            QueryError::Failed(Backend::Metrics),
        ),
        (
            StatusCode::BAD_REQUEST,
            json!({"status": "error", "errorType": "timeout"}),
            QueryError::Unavailable(Backend::Metrics),
        ),
        (
            StatusCode::OK,
            json!({"status": "error", "errorType": "execution"}),
            QueryError::TooLarge(Backend::Metrics),
        ),
        (
            StatusCode::OK,
            json!({"status": "error", "errorType": "internal"}),
            QueryError::Failed(Backend::Metrics),
        ),
        (
            StatusCode::OK,
            json!({"status": "success", "warnings": ["results may be partial: store unavailable"], "data": {"resultType": "vector", "result": []}}),
            QueryError::Unavailable(Backend::Metrics),
        ),
        (
            StatusCode::OK,
            json!({"status": "success", "data": {"resultType": "matrix", "result": []}}),
            QueryError::Failed(Backend::Metrics),
        ),
        (
            StatusCode::OK,
            json!("not prometheus"),
            QueryError::Failed(Backend::Metrics),
        ),
        (
            StatusCode::FOUND,
            json!({}),
            QueryError::Failed(Backend::Metrics),
        ),
    ];
    for (status, body, expected) in cases {
        let answer = body.clone();
        let stub = Stub::start(move |recorded: &Recorded| {
            if recorded.path.ends_with("/label/__name__/values") {
                return axum::Json(names()).into_response();
            }
            (status, axum::Json(answer.clone())).into_response()
        })
        .await;
        let backends = metrics_backends(&stub.url, &[]).await;
        assert_eq!(
            backends
                .metric_summary(&scope, &base(None, None))
                .await
                .unwrap_err(),
            expected,
            "{status} {body}"
        );
    }
    // A warning that is not about partial data is ignored.
    assert!(answer_data(StatusCode::OK, br#"{"status":"success","warnings":["PromQL info: metric might not be a counter"],"data":{}}"#).is_ok());
}

#[tokio::test]
async fn one_failing_call_fails_the_route() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let good = store(tenant.hyphenated().to_string());
    let stub = Stub::start(move |recorded: &Recorded| {
        if recorded.param("query").is_some_and(|q| q.contains("0.99,")) {
            return (StatusCode::BAD_GATEWAY, "").into_response();
        }
        good(recorded)
    })
    .await;
    let backends = metrics_backends(&stub.url, &[]).await;
    assert_eq!(
        backends
            .metric_summary(&scope, &base(None, None))
            .await
            .unwrap_err(),
        QueryError::Unavailable(Backend::Metrics)
    );
}

#[tokio::test]
async fn not_configured_is_unavailable() {
    let scope = TenantScope::for_tests(Uuid::now_v7());
    let backends = backends(&[]).await;
    assert_eq!(
        backends
            .metric_summary(&scope, &base(None, None))
            .await
            .unwrap_err(),
        QueryError::Unavailable(Backend::Metrics)
    );
}

#[tokio::test]
async fn credential_and_org_id_only_to_the_metrics_origin() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let stub = Stub::start(store(tenant.hyphenated().to_string())).await;
    // The metrics org id wins over the shared one; the shared one applies when it is unset.
    let own = metrics_backends(
        &stub.url,
        &[(ORG_ID, json!("shared")), (METRICS_ORG_ID, json!("spans"))],
    )
    .await;
    own.metric_summary(&scope, &base(None, None)).await.unwrap();
    assert!(
        stub.received()
            .iter()
            .all(|r| r.headers.get("x-scope-orgid").unwrap() == "spans")
    );
    let shared_stub = Stub::start(store(tenant.hyphenated().to_string())).await;
    let shared = metrics_backends(&shared_stub.url, &[(ORG_ID, json!("shared"))]).await;
    shared
        .metric_summary(&scope, &base(None, None))
        .await
        .unwrap();
    assert!(
        shared_stub
            .received()
            .iter()
            .all(|r| r.headers.get("x-scope-orgid").unwrap() == "shared")
    );

    // The credential and the org id go to the configured origin only.
    let elsewhere = Stub::json(StatusCode::OK, names()).await;
    let target = Target {
        backend: Backend::Metrics,
        base: Url::parse(&stub.url).unwrap(),
        timeout: Duration::from_secs(1),
        cap: 1 << 20,
        org_id: Some("spans".to_owned()),
        authorization: Some(Secret::new("Bearer metrics".to_owned())),
    };
    let http = Http::new().unwrap();
    http.fetch(&target, target.url("/api/v1/label/__name__/values"), &[])
        .await
        .unwrap();
    http.fetch(&target, Url::parse(&elsewhere.url).unwrap(), &[])
        .await
        .unwrap();
    let last = stub.received().pop().unwrap();
    assert_eq!(
        last.headers.get(http::header::AUTHORIZATION).unwrap(),
        "Bearer metrics"
    );
    let other = &elsewhere.received()[0];
    assert!(other.headers.get(http::header::AUTHORIZATION).is_none());
    assert!(other.headers.get("x-scope-orgid").is_none());
}

#[tokio::test]
async fn answers_are_cached_per_tenant_and_query() {
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let stub = Stub::start(move |recorded: &Recorded| {
        if recorded.path.ends_with("/label/__name__/values") {
            return axum::Json(names()).into_response();
        }
        let query = recorded.param("query").unwrap_or_default();
        let tenant = if query.contains(&a.hyphenated().to_string()) {
            a
        } else {
            b
        };
        store(tenant.hyphenated().to_string())(recorded)
    })
    .await;
    let backends = metrics_backends(&stub.url, &[]).await;
    let filter = base(None, None);
    let (sa, sb) = (TenantScope::for_tests(a), TenantScope::for_tests(b));
    let first = backends.metric_summary(&sa, &filter).await.unwrap();
    let again = backends.metric_summary(&sa, &filter).await.unwrap();
    assert_eq!(first, again);
    assert_eq!(queries(&stub).len(), 6, "the second summary is the cache's");
    backends.metric_summary(&sb, &filter).await.unwrap();
    assert_eq!(
        queries(&stub).len(),
        12,
        "another tenant never reads a's cache"
    );
    backends
        .metric_summary(&sa, &base(Some("core.api"), None))
        .await
        .unwrap();
    assert_eq!(queries(&stub).len(), 18, "another query is another key");
    assert!(
        queries(&stub)[12..]
            .iter()
            .all(|q| q.contains(&a.hyphenated().to_string()))
    );
}

#[tokio::test]
async fn per_tenant_concurrency_is_capped() {
    let tenant = Uuid::now_v7();
    let scope = TenantScope::for_tests(tenant);
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (a, p) = (active.clone(), peak.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let tenant_text = tenant.hyphenated().to_string();
    let app = axum::Router::new().fallback(move |request: axum::extract::Request| {
        let (a, p, t) = (a.clone(), p.clone(), tenant_text.clone());
        async move {
            let now = a.fetch_add(1, Ordering::SeqCst) + 1;
            p.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            a.fetch_sub(1, Ordering::SeqCst);
            let uri = request.uri().clone();
            let query: Vec<(String, String)> = uri
                .query()
                .map(|q| {
                    url::form_urlencoded::parse(q.as_bytes())
                        .into_owned()
                        .collect()
                })
                .unwrap_or_default();
            let recorded = Recorded {
                path: uri.path().to_owned(),
                query,
                headers: http::HeaderMap::new(),
                body: bytes::Bytes::new(),
            };
            store(t)(&recorded)
        }
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let backends = Arc::new(
        metrics_backends(
            &url,
            &[
                (MAX_CONCURRENT_QUERIES, json!(2)),
                (TIMEOUT_MS, json!(5_000)),
            ],
        )
        .await,
    );
    let mut tasks = Vec::new();
    for i in 0..3 {
        let (backends, scope) = (backends.clone(), scope);
        tasks.push(tokio::spawn(async move {
            let route = format!("core.api.r{i}");
            backends
                .metric_summary(&scope, &base(Some(&route), None))
                .await
        }));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert!(
        peak.load(Ordering::SeqCst) <= 2,
        "{}",
        peak.load(Ordering::SeqCst)
    );
    assert_eq!(peak.load(Ordering::SeqCst), 2);
}
