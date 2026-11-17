//! The edge's metrics (spec p1/10 → Observability). Counters go through the global OpenTelemetry
//! meter that kn-telemetry installs; with no meter provider they cost nothing. No tenant slug or
//! user id is ever a label.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;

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
/// The one `route` label of every derived module route (kn-dev spec p4/06 C21): no label carries
/// a module id or a route key.
pub const MODULE_ROUTE_LABEL: &str = "module";

/// The edge's counters.
#[derive(Debug)]
pub struct Metrics {
    requests: Counter<u64>,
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
    pat_last_used_dropped: Counter<u64>,
    quota_usage_dropped: Counter<u64>,
    audit_dropped: Counter<u64>,
    audit_reported: Counter<u64>,
    audit_windows_evicted: Counter<u64>,
    module_routes_refused: Counter<u64>,
}

/// The process's counters on the global meter.
pub fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-edge");
        Metrics {
            requests: meter.u64_counter(REQUESTS).build(),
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
            pat_last_used_dropped: meter.u64_counter(PAT_LAST_USED_DROPPED).build(),
            quota_usage_dropped: meter.u64_counter(QUOTA_USAGE_DROPPED).build(),
            audit_dropped: meter.u64_counter(AUDIT_DROPPED).build(),
            audit_reported: meter.u64_counter(AUDIT_REPORTED).build(),
            audit_windows_evicted: meter.u64_counter(AUDIT_WINDOWS_EVICTED).build(),
            module_routes_refused: meter.u64_counter(MODULE_ROUTES_REFUSED).build(),
        }
    })
}

impl Metrics {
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

    /// One refused credential.
    pub fn auth_refused(&self, reason: &'static str) {
        self.auth_refused.add(1, &[KeyValue::new("reason", reason)]);
    }

    /// One refused `moduleRoutes` member.
    pub fn module_routes_refused(&self) {
        self.module_routes_refused.add(1, &[]);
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

#[cfg(test)]
mod tests {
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
            PAT_LAST_USED_DROPPED,
            QUOTA_USAGE_DROPPED,
            AUDIT_DROPPED,
            AUDIT_REPORTED,
            AUDIT_WINDOWS_EVICTED,
            MODULE_ROUTES_REFUSED,
        ] {
            assert!(name.starts_with("kn_edge_"), "{name}");
        }
        // Recording without a provider is a no-op, never a panic.
        metrics().request("core.api", 200);
        metrics().auth_refused("signature");
        metrics().module_routes_refused();
        metrics().delegated_refused(DELEGATED_MALFORMED);
    }
}
