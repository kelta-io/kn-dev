//! The edge's metrics (spec p1/10 → Observability). Counters go through the global OpenTelemetry
//! meter that kn-telemetry installs; with no meter provider they cost nothing. No tenant slug or
//! user id is ever a label.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};

/// `kn_edge_request_duration_seconds{route,method,status}` (histogram, kn-dev spec p5/17 C8):
/// from the request head to the last byte of the answer, every answer (the edge's own and the
/// upstream's). The labels are the metrics route label, the method (`other` outside the
/// standard ones) and the status; never a tenant, a user or a module route's key.
pub const REQUEST_DURATION: &str = "kn_edge_request_duration_seconds";

/// The histogram's bucket bounds, in seconds.
pub const DURATION_BUCKETS: [f64; 14] = [
    0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0,
];

/// `kn_edge_requests_total{route,status}`.
pub const REQUESTS: &str = "kn_edge_requests_total";
/// `kn_edge_auth_refused_total{reason}`.
pub const AUTH_REFUSED: &str = "kn_edge_auth_refused_total";
/// `kn_edge_route_table_rejected_total`.
pub const ROUTE_TABLE_REJECTED: &str = "kn_edge_route_table_rejected_total";
/// `kn_edge_route_policy_rejected_total`.
pub const ROUTE_POLICY_REJECTED: &str = "kn_edge_route_policy_rejected_total";
/// `kn_edge_jwks_refresh_failed_total`.
pub const JWKS_REFRESH_FAILED: &str = "kn_edge_jwks_refresh_failed_total";
/// `kn_edge_downstream_closed_total` (the adapter).
pub const DOWNSTREAM_CLOSED: &str = "kn_edge_downstream_closed_total";
/// `kn_edge_downstream_timeout_total{kind}` (the adapter).
pub const DOWNSTREAM_TIMEOUT: &str = "kn_edge_downstream_timeout_total";
/// `kn_edge_revocation_markers` (gauge).
pub const REVOCATION_MARKERS: &str = "kn_edge_revocation_markers";
/// `kn_edge_revocation_view_staleness_seconds` (gauge, spec 09b X19).
pub const REVOCATION_STALENESS: &str = "kn_edge_revocation_view_staleness_seconds";
/// `kn_edge_principal_cache_total{outcome}`: `hit` or `miss`.
pub const PRINCIPAL_CACHE: &str = "kn_edge_principal_cache_total";

/// `kn_edge_pat_lookups_total{result}`: `hit`, `miss`, `not_found` or `error` (kn-dev spec
/// p2/01 → Edge).
pub const PAT_LOOKUPS: &str = "kn_edge_pat_lookups_total";
/// `kn_edge_pat_refused_total{reason}`: `shape`, `revoked`, `unknown` or `expired`.
pub const PAT_REFUSED: &str = "kn_edge_pat_refused_total";
/// `kn_edge_delegated_refused_total{reason}` (kn-dev spec p5/01 C19): delegated tokens refused by
/// check 12 or the two principal checks: [`DELEGATED_SOURCE_REVOKED`], [`DELEGATED_ACTOR_INACTIVE`],
/// [`DELEGATED_SUBJECT_INACTIVE`] or [`DELEGATED_MALFORMED`]. No tenant, user or module label.
pub const DELEGATED_REFUSED: &str = "kn_edge_delegated_refused_total";
/// The source credential's marker is held (`j.<jti>` or `pid.<id>`).
pub const DELEGATED_SOURCE_REVOKED: &str = "source-revoked";
/// `act.sub` is not an `ACTIVE`, unretired `SERVICE` principal, or the token predates its status
/// change.
pub const DELEGATED_ACTOR_INACTIVE: &str = "actor-inactive";
/// `sub` is not an `ACTIVE` `INTERNAL` or `PORTAL` principal, or the token predates its status
/// change.
pub const DELEGATED_SUBJECT_INACTIVE: &str = "subject-inactive";
/// `act` or `source` is malformed.
pub const DELEGATED_MALFORMED: &str = "malformed";
/// `kn_edge_impersonation_refused_total{reason}` (kn-dev spec p10/14 R58): impersonation tokens
/// refused: [`IMPERSONATION_READ_ONLY`], [`IMPERSONATION_ACTOR_INACTIVE`],
/// [`IMPERSONATION_TARGET_INACTIVE`] or [`IMPERSONATION_MALFORMED`]. No tenant, user or actor
/// label.
pub const IMPERSONATION_REFUSED: &str = "kn_edge_impersonation_refused_total";
/// A write on a `read-only` token.
pub const IMPERSONATION_READ_ONLY: &str = "read-only";
/// `act.sub` is not an `ACTIVE` `INTERNAL` principal, or the token predates its status change.
pub const IMPERSONATION_ACTOR_INACTIVE: &str = "actor-inactive";
/// `sub` is not an `ACTIVE` `INTERNAL` or `PORTAL` principal, or the token predates its change.
pub const IMPERSONATION_TARGET_INACTIVE: &str = "target-inactive";
/// `act` or `mode` is malformed.
pub const IMPERSONATION_MALFORMED: &str = "malformed";
/// `kn_edge_pat_last_used_dropped_total`: last-used items of a failed batch.
pub const PAT_LAST_USED_DROPPED: &str = "kn_edge_pat_last_used_dropped_total";
/// `kn_edge_quota_usage_dropped_total`: API calls of a failed usage batch (kn-dev spec p2/06).
pub const QUOTA_USAGE_DROPPED: &str = "kn_edge_quota_usage_dropped_total";
/// `kn_edge_audit_dropped_total{reason}`: `access.denied` items the edge lost (kn-dev spec p2/11 →
/// Edge reports): `buffer-full`, `core-unavailable`, `malformed` (core refused the body) or
/// `invalid` (an item the catalog refused).
pub const AUDIT_DROPPED: &str = "kn_edge_audit_dropped_total";
/// `kn_edge_audit_reported_total`: items core took.
pub const AUDIT_REPORTED: &str = "kn_edge_audit_reported_total";
/// `kn_edge_audit_windows_evicted_total`: windows closed early by `edge.audit.max-open-windows`.
pub const AUDIT_WINDOWS_EVICTED: &str = "kn_edge_audit_windows_evicted_total";

/// `kn_edge_module_routes_refused_total`: tenant documents whose `moduleRoutes` member the edge
/// refused on its own (kn-dev spec p4/06 C8). No tenant label.
pub const MODULE_ROUTES_REFUSED: &str = "kn_edge_module_routes_refused_total";
/// `kn_edge_protected_resource_metadata_total{outcome}` (kn-dev spec p8/07 C16): answers of the
/// protected-resource metadata route, [`PRM_OK`] or [`PRM_NOT_FOUND`]. No label holds a URL, a
/// host, a tenant or a user.
pub const PROTECTED_RESOURCE_METADATA: &str = "kn_edge_protected_resource_metadata_total";
/// The metadata document was served.
pub const PRM_OK: &str = "ok";
/// No resource route answered to the path.
pub const PRM_NOT_FOUND: &str = "not-found";
/// The one `route` label of every derived module route (kn-dev spec p4/06 C21): no label carries
/// a module id or a route key.
pub const MODULE_ROUTE_LABEL: &str = "module";

/// The edge's counters.
#[derive(Debug)]
pub struct Metrics {
    requests: Counter<u64>,
    request_duration: Histogram<f64>,
    auth_refused: Counter<u64>,
    route_table_rejected: Counter<u64>,
    route_policy_rejected: Counter<u64>,
    jwks_refresh_failed: Counter<u64>,
    downstream_closed: Counter<u64>,
    downstream_timeout: Counter<u64>,
    principal_cache: Counter<u64>,
    pat_lookups: Counter<u64>,
    pat_refused: Counter<u64>,
    delegated_refused: Counter<u64>,
    impersonation_refused: Counter<u64>,
    pat_last_used_dropped: Counter<u64>,
    quota_usage_dropped: Counter<u64>,
    audit_dropped: Counter<u64>,
    audit_reported: Counter<u64>,
    audit_windows_evicted: Counter<u64>,
    module_routes_refused: Counter<u64>,
    protected_resource_metadata: Counter<u64>,
}

/// The process's counters on the global meter.
pub fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| Metrics::on(&opentelemetry::global::meter("kn-edge")))
}

impl Metrics {
    /// The edge's instruments on `meter`.
    fn on(meter: &opentelemetry::metrics::Meter) -> Self {
        Self {
            requests: meter.u64_counter(REQUESTS).build(),
            request_duration: meter
                .f64_histogram(REQUEST_DURATION)
                .with_unit("s")
                .with_boundaries(DURATION_BUCKETS.to_vec())
                .build(),
            auth_refused: meter.u64_counter(AUTH_REFUSED).build(),
            route_table_rejected: meter.u64_counter(ROUTE_TABLE_REJECTED).build(),
            route_policy_rejected: meter.u64_counter(ROUTE_POLICY_REJECTED).build(),
            jwks_refresh_failed: meter.u64_counter(JWKS_REFRESH_FAILED).build(),
            downstream_closed: meter.u64_counter(DOWNSTREAM_CLOSED).build(),
            downstream_timeout: meter.u64_counter(DOWNSTREAM_TIMEOUT).build(),
            principal_cache: meter.u64_counter(PRINCIPAL_CACHE).build(),
            pat_lookups: meter.u64_counter(PAT_LOOKUPS).build(),
            pat_refused: meter.u64_counter(PAT_REFUSED).build(),
            delegated_refused: meter.u64_counter(DELEGATED_REFUSED).build(),
            impersonation_refused: meter.u64_counter(IMPERSONATION_REFUSED).build(),
            pat_last_used_dropped: meter.u64_counter(PAT_LAST_USED_DROPPED).build(),
            quota_usage_dropped: meter.u64_counter(QUOTA_USAGE_DROPPED).build(),
            audit_dropped: meter.u64_counter(AUDIT_DROPPED).build(),
            audit_reported: meter.u64_counter(AUDIT_REPORTED).build(),
            audit_windows_evicted: meter.u64_counter(AUDIT_WINDOWS_EVICTED).build(),
            module_routes_refused: meter.u64_counter(MODULE_ROUTES_REFUSED).build(),
            protected_resource_metadata: meter.u64_counter(PROTECTED_RESOURCE_METADATA).build(),
        }
    }

    /// One answered request.
    pub fn request(&self, route: &str, status: u16) {
        self.requests.add(
            1,
            &[
                KeyValue::new("route", route.to_owned()),
                KeyValue::new("status", i64::from(status)),
            ],
        );
    }

    /// One answered request's duration.
    pub fn request_duration(&self, route: &str, method: &str, status: u16, seconds: f64) {
        self.request_duration.record(
            seconds,
            &[
                KeyValue::new("route", route.to_owned()),
                KeyValue::new("method", method_label(method)),
                KeyValue::new("status", i64::from(status)),
            ],
        );
    }

    /// One refused credential.
    pub fn auth_refused(&self, reason: &'static str) {
        self.auth_refused.add(1, &[KeyValue::new("reason", reason)]);
    }

    /// One refused `moduleRoutes` member.
    pub fn module_routes_refused(&self) {
        self.module_routes_refused.add(1, &[]);
    }

    /// One answer of the protected-resource metadata route ([`PRM_OK`] or [`PRM_NOT_FOUND`]).
    pub fn protected_resource_metadata(&self, outcome: &'static str) {
        self.protected_resource_metadata
            .add(1, &[KeyValue::new("outcome", outcome)]);
    }

    /// One refused route table.
    pub fn route_table_rejected(&self) {
        self.route_table_rejected.add(1, &[]);
    }

    /// One refused policy set.
    pub fn route_policy_rejected(&self) {
        self.route_policy_rejected.add(1, &[]);
    }

    /// One failed JWKS fetch.
    pub fn jwks_refresh_failed(&self) {
        self.jwks_refresh_failed.add(1, &[]);
    }

    /// One downstream connection the client closed (the adapter, M5).
    pub fn downstream_closed(&self) {
        self.downstream_closed.add(1, &[]);
    }

    /// One downstream deadline hit (`header`, `body`, `write`).
    pub fn downstream_timeout(&self, kind: &'static str) {
        self.downstream_timeout.add(1, &[KeyValue::new("kind", kind)]);
    }

    /// One principal-cache lookup.
    pub fn principal_cache(&self, hit: bool) {
        self.principal_cache
            .add(1, &[KeyValue::new("outcome", if hit { "hit" } else { "miss" })]);
    }

    /// One PAT lookup (`hit`, `miss`, `not_found`, `error`).
    pub fn pat_lookup(&self, result: &'static str) {
        self.pat_lookups.add(1, &[KeyValue::new("result", result)]);
    }

    /// One refused PAT (`shape`, `revoked`, `unknown`, `expired`).
    pub fn pat_refused(&self, reason: &'static str) {
        self.pat_refused.add(1, &[KeyValue::new("reason", reason)]);
    }

    /// One refused delegated token (kn-dev spec p5/01 C19).
    pub fn delegated_refused(&self, reason: &'static str) {
        self.delegated_refused.add(1, &[KeyValue::new("reason", reason)]);
    }

    /// An impersonation token refused (kn-dev spec p10/14 R58).
    pub fn impersonation_refused(&self, reason: &'static str) {
        self.impersonation_refused.add(1, &[KeyValue::new("reason", reason)]);
    }

    /// Last-used items dropped with a failed batch.
    pub fn pat_last_used_dropped(&self, items: u64) {
        self.pat_last_used_dropped.add(items, &[]);
    }

    /// API calls dropped with a failed usage batch.
    pub fn quota_usage_dropped(&self, calls: u64) {
        self.quota_usage_dropped.add(calls, &[]);
    }

    /// Audit items lost, by reason.
    pub fn audit_dropped(&self, reason: &'static str, items: u64) {
        self.audit_dropped.add(items, &[KeyValue::new("reason", reason)]);
    }

    /// Audit items core took.
    pub fn audit_reported(&self, items: u64) {
        self.audit_reported.add(items, &[]);
    }

    /// Audit windows closed early.
    pub fn audit_windows_evicted(&self, windows: u64) {
        self.audit_windows_evicted.add(windows, &[]);
    }
}

/// The method label: a standard method, else `other`, so a client cannot grow the series.
pub fn method_label(method: &str) -> &'static str {
    match method {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        _ => "other",
    }
}

/// The entry span's `http.request.method` (kn-dev spec p5/18 C1): a standard method, else
/// OpenTelemetry's `_OTHER`. The method is a span metrics dimension, so a raw method would let
/// any anonymous caller create series without bound; the raw method of an `_OTHER` request is
/// not recorded. [`method_label`]'s `other` on the edge's own histogram is unchanged.
pub fn span_method(method: &str) -> &'static str {
    match method_label(method) {
        "other" => "_OTHER",
        standard => standard,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn names_carry_the_edge_prefix() {
        for name in [
            REQUESTS,
            AUTH_REFUSED,
            ROUTE_TABLE_REJECTED,
            ROUTE_POLICY_REJECTED,
            JWKS_REFRESH_FAILED,
            DOWNSTREAM_CLOSED,
            DOWNSTREAM_TIMEOUT,
            REVOCATION_MARKERS,
            REVOCATION_STALENESS,
            PRINCIPAL_CACHE,
            PAT_LOOKUPS,
            PAT_REFUSED,
            DELEGATED_REFUSED,
            IMPERSONATION_REFUSED,
            PAT_LAST_USED_DROPPED,
            QUOTA_USAGE_DROPPED,
            AUDIT_DROPPED,
            AUDIT_REPORTED,
            AUDIT_WINDOWS_EVICTED,
            MODULE_ROUTES_REFUSED,
            PROTECTED_RESOURCE_METADATA,
        ] {
            assert!(name.starts_with("kn_edge_"), "{name}");
        }
        // Recording without a provider is a no-op, never a panic.
        metrics().request("core.api", 200);
        metrics().auth_refused("signature");
        metrics().module_routes_refused();
        metrics().delegated_refused(DELEGATED_MALFORMED);
    }

    /// kn-dev spec p8/07 C16: `kn_edge_protected_resource_metadata_total{outcome}` is registered
    /// and its one label is `outcome`, `ok` or `not-found`.
    #[test]
    fn prm_metric_is_registered() {
        use opentelemetry::metrics::MeterProvider as _;
        use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
        use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};

        assert!(PROTECTED_RESOURCE_METADATA.starts_with("kn_edge_"));
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();
        let metrics = Metrics::on(&provider.meter("test"));
        metrics.protected_resource_metadata(PRM_OK);
        metrics.protected_resource_metadata(PRM_NOT_FOUND);
        metrics.protected_resource_metadata(PRM_NOT_FOUND);
        provider.force_flush().unwrap();
        let finished = exporter.get_finished_metrics().unwrap();
        let counter = finished
            .iter()
            .flat_map(|resource| resource.scope_metrics())
            .flat_map(|scope| scope.metrics())
            .find(|metric| metric.name() == PROTECTED_RESOURCE_METADATA)
            .expect("the counter is exported");
        let AggregatedMetrics::U64(MetricData::Sum(data)) = counter.data() else {
            panic!("not a u64 sum");
        };
        let mut outcomes: Vec<(String, u64)> = data
            .data_points()
            .map(|point| {
                let labels: Vec<_> = point.attributes().collect();
                assert_eq!(labels.len(), 1, "{labels:?}");
                assert_eq!(labels[0].key.as_str(), "outcome");
                (labels[0].value.to_string(), point.value())
            })
            .collect();
        outcomes.sort();
        assert_eq!(outcomes, [("not-found".to_owned(), 2), ("ok".to_owned(), 1)]);
    }

    /// kn-dev spec p5/17 C2: every answer is one sample of
    /// `kn_edge_request_duration_seconds{route,method,status}` (seconds, fixed buckets), with no
    /// tenant label and a bounded method label.
    #[test]
    fn request_duration_histogram() {
        use opentelemetry::metrics::MeterProvider as _;
        use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
        use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};

        assert!(REQUEST_DURATION.starts_with("kn_edge_"));
        assert!(DURATION_BUCKETS.windows(2).all(|pair| pair[0] < pair[1]));
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();
        let metrics = Metrics::on(&provider.meter("test"));
        metrics.request_duration("core.api", "GET", 200, 0.012);
        metrics.request_duration("core.api", "BREW", 404, 0.5);
        provider.force_flush().unwrap();
        let finished = exporter.get_finished_metrics().unwrap();
        let histogram = finished
            .iter()
            .flat_map(|resource| resource.scope_metrics())
            .flat_map(|scope| scope.metrics())
            .find(|metric| metric.name() == REQUEST_DURATION)
            .expect("the histogram is exported");
        assert_eq!(histogram.unit(), "s");
        let AggregatedMetrics::F64(MetricData::Histogram(data)) = histogram.data() else {
            panic!("not an f64 histogram");
        };
        let points: Vec<_> = data.data_points().collect();
        assert_eq!(points.len(), 2);
        for point in &points {
            assert_eq!(point.bounds().collect::<Vec<_>>(), DURATION_BUCKETS.to_vec());
            let keys: Vec<_> = point.attributes().map(|kv| kv.key.as_str().to_owned()).collect();
            assert_eq!(keys.len(), 3, "{keys:?}");
            for key in ["route", "method", "status"] {
                assert!(keys.iter().any(|k| k == key), "{key} in {keys:?}");
            }
        }
        let methods: Vec<String> = points
            .iter()
            .flat_map(|point| {
                point
                    .attributes()
                    .filter(|kv| kv.key.as_str() == "method")
                    .map(|kv| kv.value.to_string())
            })
            .collect();
        assert!(
            methods.contains(&"GET".to_owned()) && methods.contains(&"other".to_owned()),
            "{methods:?}"
        );
    }
}
