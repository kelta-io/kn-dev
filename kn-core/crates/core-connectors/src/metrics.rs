//! Metrics (spec p10/16 R41): no tenant, vendor-name or reference label.

/// `kn_connector_calls_total{kind,outcome}`.
pub const CALLS: &str = "kn_connector_calls_total";
/// `kn_connector_call_duration_seconds{kind}`.
pub const DURATION: &str = "kn_connector_call_duration_seconds";
/// `kn_connector_inbound_total{outcome}`.
pub const INBOUND: &str = "kn_connector_inbound_total";
/// `kn_connector_token_refreshes_total{outcome}`.
pub const TOKEN_REFRESHES: &str = "kn_connector_token_refreshes_total";
/// `kn_connector_requests_pending` (gauge).
pub const PENDING: &str = "kn_connector_requests_pending";

/// Each metric and its label names.
pub const METRICS: [(&str, &[&str]); 5] = [
    (CALLS, &["kind", "outcome"]),
    (DURATION, &["kind"]),
    (INBOUND, &["outcome"]),
    (TOKEN_REFRESHES, &["outcome"]),
    (PENDING, &[]),
];

/// The inbound outcomes.
pub const INBOUND_OUTCOMES: [&str; 6] = ["verified", "refused", "duplicate", "orphan", "matched", "ignored"];

/// The label names no connector metric may carry.
pub const FORBIDDEN_LABELS: [&str; 8] = [
    "tenant",
    "tenant_id",
    "connector",
    "vendor",
    "reference",
    "request",
    "operation",
    "slug",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// R41: closed label sets, none naming a tenant, vendor or reference.
    #[test]
    fn no_tenant_vendor_or_reference_label() {
        for (name, labels) in METRICS {
            assert!(name.starts_with("kn_connector_"));
            for label in labels {
                assert!(!FORBIDDEN_LABELS.contains(label), "{name} has {label}");
            }
        }
        assert_eq!(INBOUND_OUTCOMES.len(), 6);
    }
}
