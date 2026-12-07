//! Kn-dev spec p4/06 C8, C21: the values the edge records for module routes, read back through an
//! in-memory OpenTelemetry exporter. A derived route counts under the one route label `module`
//! (`kn_edge_requests_total{route,status}` and `kn_edge_request_duration_seconds{route,method,status}`);
//! a path under the module prefix that no derived route matches counts under the route the table
//! matched, `core.modules.routes`; no label carries the module id, the route key or the tenant;
//! and a tenant document whose `moduleRoutes` member the edge refuses counts once in
//! `kn_edge_module_routes_refused_total`.
//!
//! The edge's instruments live on the global meter, made once per process. This binary holds this
//! one test, so the provider it installs is the only one its instruments ever see, whatever the
//! test runner.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use std::time::Duration;

use common::{Running, Upstream, request};
use kn_edge_core::metrics::{MODULE_ROUTE_LABEL, MODULE_ROUTES_REFUSED, REQUEST_DURATION, REQUESTS};
use kn_edge_core::testing::EdgeBuilder;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, Metric, MetricData, ResourceMetrics};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};

/// Every exported metric of the last flush.
fn flushed(provider: &SdkMeterProvider, exporter: &InMemoryMetricExporter) -> Vec<ResourceMetrics> {
    exporter.reset();
    provider.force_flush().unwrap();
    exporter.get_finished_metrics().unwrap()
}

/// Flushes until `done` holds: the adapter records an answer's duration after it writes the
/// answer, so a client can read it first.
async fn flushed_until(
    provider: &SdkMeterProvider,
    exporter: &InMemoryMetricExporter,
    done: impl Fn(&[ResourceMetrics]) -> bool,
) -> Vec<ResourceMetrics> {
    let started = std::time::Instant::now();
    loop {
        let finished = flushed(provider, exporter);
        if done(&finished) || started.elapsed() > common::PATIENCE {
            return finished;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The table route of the `module-routes` handler (kn-core's `routes.json`).
const HANDLER_ROUTE: &str = "core.modules.routes";

/// The samples of `kn_edge_request_duration_seconds` under the module prefix's two labels.
fn module_samples(finished: &[ResourceMetrics]) -> u64 {
    if find(finished, REQUEST_DURATION).is_none() {
        return 0;
    }
    durations(finished)
        .iter()
        .filter(|(labels, _, _)| {
            labels.contains(&format!("route={MODULE_ROUTE_LABEL}"))
                || labels.contains(&format!("route={HANDLER_ROUTE}"))
        })
        .map(|(_, count, _)| count)
        .sum()
}

fn find<'a>(finished: &'a [ResourceMetrics], name: &str) -> Option<&'a Metric> {
    finished
        .iter()
        .flat_map(|resource| resource.scope_metrics())
        .flat_map(|scope| scope.metrics())
        .find(|metric| metric.name() == name)
}

/// A point's labels as sorted `key=value` pairs.
fn labels<'a>(attributes: impl Iterator<Item = &'a opentelemetry::KeyValue>) -> Vec<String> {
    let mut labels: Vec<String> = attributes
        .map(|kv| format!("{}={}", kv.key.as_str(), kv.value))
        .collect();
    labels.sort();
    labels
}

/// `kn_edge_requests_total`'s points: (labels, value).
fn requests(finished: &[ResourceMetrics]) -> Vec<(Vec<String>, u64)> {
    let metric = find(finished, REQUESTS).expect("the request counter is exported");
    let AggregatedMetrics::U64(MetricData::Sum(data)) = metric.data() else {
        panic!("{REQUESTS} is not a u64 sum");
    };
    data.data_points()
        .map(|point| (labels(point.attributes()), point.value()))
        .collect()
}

/// `kn_edge_request_duration_seconds`' points: (labels, count, sum).
fn durations(finished: &[ResourceMetrics]) -> Vec<(Vec<String>, u64, f64)> {
    let metric = find(finished, REQUEST_DURATION).expect("the duration histogram is exported");
    assert_eq!(metric.unit(), "s");
    let AggregatedMetrics::F64(MetricData::Histogram(data)) = metric.data() else {
        panic!("{REQUEST_DURATION} is not an f64 histogram");
    };
    data.data_points()
        .map(|point| (labels(point.attributes()), point.count(), point.sum()))
        .collect()
}

fn refused(finished: &[ResourceMetrics]) -> u64 {
    let Some(metric) = find(finished, MODULE_ROUTES_REFUSED) else {
        return 0;
    };
    let AggregatedMetrics::U64(MetricData::Sum(data)) = metric.data() else {
        panic!("{MODULE_ROUTES_REFUSED} is not a u64 sum");
    };
    data.data_points()
        .map(|point| {
            assert_eq!(point.attributes().count(), 0, "no label on {MODULE_ROUTES_REFUSED}");
            point.value()
        })
        .sum()
}

fn on(route: &str, labels: &[&str]) -> Vec<String> {
    let mut labels: Vec<String> = labels.iter().map(|label| (*label).to_owned()).collect();
    labels.push(format!("route={route}"));
    labels.sort();
    labels
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn module_routes_record_their_values_under_the_module_label() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    opentelemetry::global::set_meter_provider(provider.clone());

    // A tenant whose module routes load: one forwarded call, one miss under the module prefix.
    let upstream = Upstream::ok().await;
    let builder = EdgeBuilder::new();
    builder
        .core
        .set_module_routes(builder.tenant, Some(kn_edge_core::testing::module_routes()));
    let edge = Running::start_with(builder, upstream.addr, common::test_routes(), &[], Duration::ZERO).await;
    let token = edge.token();
    let bearer = format!("Bearer {token}");
    let served = edge
        .send(&request(
            "GET",
            "/acme/modules/acc-x/plans?q=1",
            &[("Authorization", &bearer), ("Connection", "close")],
            b"",
        ))
        .await;
    assert_eq!(served.status, 200, "{}", served.text());
    let missed = edge
        .send(&request(
            "GET",
            "/acme/modules/acc-x/nothing",
            &[("Authorization", &bearer), ("Connection", "close")],
            b"",
        ))
        .await;
    assert_eq!(missed.status, 404, "{}", missed.text());
    assert_eq!(upstream.seen().len(), 1, "only the served call reaches core");

    let finished = flushed_until(&provider, &exporter, |finished| module_samples(finished) >= 2).await;
    let mut counted = requests(&finished);
    counted.sort();
    assert_eq!(
        counted,
        [
            (on(HANDLER_ROUTE, &["status=404"]), 1),
            (on(MODULE_ROUTE_LABEL, &["status=200"]), 1),
        ],
        "every request of this edge, by route and status"
    );
    let timed = durations(&finished);
    let served_time = timed
        .iter()
        .find(|(labels, _, _)| *labels == on(MODULE_ROUTE_LABEL, &["method=GET", "status=200"]))
        .unwrap_or_else(|| panic!("the served call's duration: {timed:?}"));
    assert_eq!(served_time.1, 1, "{timed:?}");
    assert!(served_time.2 > 0.0 && served_time.2 < 10.0, "{timed:?}");
    let missed_time = timed
        .iter()
        .find(|(labels, _, _)| *labels == on(HANDLER_ROUTE, &["method=GET", "status=404"]))
        .unwrap_or_else(|| panic!("the miss's duration: {timed:?}"));
    assert_eq!(missed_time.1, 1, "{timed:?}");
    assert_eq!(timed.len(), 2, "{timed:?}");
    // No label of any request point names the tenant, the module or a route key.
    for (labels, _) in &counted {
        for forbidden in ["acme", "acc-x", "plans", "nothing"] {
            assert!(!labels.iter().any(|l| l.contains(forbidden)), "{labels:?}");
        }
    }
    for (labels, _, _) in &timed {
        for forbidden in ["acme", "acc-x", "plans", "nothing"] {
            assert!(!labels.iter().any(|l| l.contains(forbidden)), "{labels:?}");
        }
    }
    assert_eq!(refused(&finished), 0);

    // A tenant document whose member the edge refuses: it loads, the prefix answers `503`, and
    // the refusal counts once.
    let builder = EdgeBuilder::new();
    let mut member = kn_edge_core::testing::module_routes();
    member[0]["path"] = serde_json::json!("/modules/other/plans");
    builder.core.set_module_routes(builder.tenant, Some(member));
    let refusing = Running::start_with(builder, upstream.addr, common::test_routes(), &[], Duration::ZERO).await;
    let token = refusing.token();
    let answer = refusing
        .send(&request(
            "GET",
            "/acme/modules/acc-x/plans",
            &[("Authorization", &format!("Bearer {token}")), ("Connection", "close")],
            b"",
        ))
        .await;
    assert_eq!(answer.status, 503, "{}", answer.text());
    let finished = flushed_until(&provider, &exporter, |finished| refused(finished) >= 1).await;
    assert_eq!(refused(&finished), 1);
    assert_eq!(upstream.seen().len(), 1, "a refused member forwards nothing");
}
