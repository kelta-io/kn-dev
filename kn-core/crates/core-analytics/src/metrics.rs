//! The metric names (kn-dev spec p10/17 R37). None carries a tenant, view or column label: a
//! label would make cardinality the tenants' choice (spec p5/13 C22).

/// Replica replay lag in seconds.
pub const REPLICA_LAG_SECONDS: &str = "kn_analytics_replica_lag_seconds";
/// Seconds since the newest change of a declaration's views.
pub const FRESHNESS_SECONDS: &str = "kn_analytics_freshness_seconds";
/// Declarations by drift kind.
pub const DRIFT: &str = "kn_analytics_drift";
/// Applies by outcome.
pub const APPLY_TOTAL: &str = "kn_analytics_apply_total";
/// Tombstones written.
pub const TOMBSTONES_TOTAL: &str = "kn_analytics_tombstones_total";
/// Role checks by outcome.
pub const ROLE_CHECK: &str = "kn_analytics_role_check";

/// Counts one apply by `outcome` (`ok` or `error`).
pub fn applied(outcome: &'static str) {
    opentelemetry::global::meter("kn-core")
        .u64_counter(APPLY_TOTAL)
        .build()
        .add(1, &[opentelemetry::KeyValue::new("outcome", outcome)]);
}

/// Every metric with its only labels.
pub const METRICS: [(&str, &[&str]); 6] = [
    (REPLICA_LAG_SECONDS, &[]),
    (FRESHNESS_SECONDS, &[]),
    (DRIFT, &["kind"]),
    (APPLY_TOTAL, &["outcome"]),
    (TOMBSTONES_TOTAL, &[]),
    (ROLE_CHECK, &["outcome"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec p10/17 R37: no tenant, view or column label.
    #[test]
    fn no_tenant_view_or_column_label() {
        for (name, labels) in METRICS {
            assert!(name.starts_with("kn_analytics_"));
            for label in labels {
                assert!(
                    !["tenant", "tenant_id", "view", "column", "declaration", "schema"].contains(label),
                    "{name}"
                );
            }
        }
    }
}
