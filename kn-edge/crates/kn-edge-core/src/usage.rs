//! API-call usage (kn-dev spec p2/06 → Usage; kn-protocol `openapi/internal/quotas.yaml`).
//!
//! Every request the edge forwards on an API path (`/{slug}/api/**`) with a resolved tenant adds
//! one to that tenant's count for the current UTC day. [`ApiCalls::report`] sends the counts to
//! core's `POST /internal/quota-usage` as entries of the `period` quota
//! [`API_CALLS_QUOTA`], at most [`MAX_ENTRIES`] per call, every
//! `edge.quota.usage-window-seconds` (startup's `quota usage` task). A report is a delta, so a
//! batch is sent once: a failed batch is logged, counted and dropped. The number is advisory:
//! it feeds the tenant's usage read, and the daily budget that enforces it is a later slice.
//!
//! Kn-dev spec p9/11 R26: the count is per (tenant, org node, UTC day). The node is the verified
//! credential's `nid`, the tenant's root for a call with no binding; each entry carries it as
//! `orgNodeId`, and core records the tenant's total and the node's row.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::clients::CoreApi;
use crate::metrics::metrics;

/// The `period` quota the edge's API calls count against (core's package).
pub const API_CALLS_QUOTA: &str = "quota.api-calls-per-day";

/// The most entries one report carries (the contract's `maxItems`).
pub const MAX_ENTRIES: usize = 1000;

/// The largest `amount` of one entry (the contract's `maximum`); a larger count is split.
pub const MAX_AMOUNT: u64 = 1_000_000_000;

/// One entry of a usage report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageEntry {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The quota's key.
    pub key: String,
    /// The UTC start of the period the calls fell in.
    pub period_start: Timestamp,
    /// The calls, 1 to [`MAX_AMOUNT`].
    pub amount: u64,
    /// The org node the calls were made at (kn-dev spec p9/11 R26).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_node_id: Option<Uuid>,
}

/// The body of `POST /internal/quota-usage`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageReport {
    /// 1 to [`MAX_ENTRIES`] entries.
    pub entries: Vec<UsageEntry>,
}

/// The UTC day `at` falls in, as its start.
pub fn day_of(at: Timestamp) -> Timestamp {
    at.to_zoned(TimeZone::UTC)
        .start_of_day()
        .map_or(at, |start| start.timestamp())
}

/// The API calls the edge forwarded since the last report, per tenant, org node and UTC day.
pub struct ApiCalls {
    core: std::sync::Arc<dyn CoreApi>,
    counts: Mutex<HashMap<(Uuid, Uuid, Timestamp), u64>>,
}

impl std::fmt::Debug for ApiCalls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiCalls").finish_non_exhaustive()
    }
}

impl ApiCalls {
    /// Counts reported to `core`.
    pub fn new(core: std::sync::Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            counts: Mutex::new(HashMap::new()),
        }
    }

    /// One forwarded API call of `tenant` at `node` (its root when the call has no binding) at
    /// `at`.
    pub fn record(&self, tenant: Uuid, node: Uuid, at: Timestamp) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry((tenant, node, day_of(at))).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// The calls not yet reported.
    pub fn pending(&self) -> u64 {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .sum()
    }

    /// Sends every count in batches of at most [`MAX_ENTRIES`]. Returns the calls dropped with
    /// failed batches.
    pub async fn report(&self) -> u64 {
        let counts = std::mem::take(&mut *self.counts.lock().unwrap_or_else(PoisonError::into_inner));
        let mut entries: Vec<UsageEntry> = Vec::new();
        for ((tenant, node, day), mut count) in counts {
            while count > 0 {
                let amount = count.min(MAX_AMOUNT);
                entries.push(UsageEntry {
                    tenant_id: tenant,
                    key: API_CALLS_QUOTA.to_owned(),
                    period_start: day,
                    amount,
                    org_node_id: Some(node),
                });
                count -= amount;
            }
        }
        entries.sort_by_key(|e| (e.tenant_id, e.period_start, e.org_node_id));
        let mut dropped = 0u64;
        for chunk in entries.chunks(MAX_ENTRIES) {
            let report = UsageReport {
                entries: chunk.to_vec(),
            };
            if let Err(error) = self.core.quota_usage(&report).await {
                let calls: u64 = chunk.iter().map(|e| e.amount).sum();
                tracing::warn!(%error, entries = chunk.len(), calls, "quota usage batch dropped");
                metrics().quota_usage_dropped(calls);
                dropped += calls;
            }
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use super::*;
    use crate::testing::FakeCore;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn days_are_utc_days() {
        assert_eq!(day_of(at("2026-11-02T23:59:59Z")), at("2026-11-02T00:00:00Z"));
        assert_eq!(day_of(at("2026-11-03T00:00:00Z")), at("2026-11-03T00:00:00Z"));
        assert_eq!(day_of(at("2026-11-03T01:30:00+02:00")), at("2026-11-02T00:00:00Z"));
    }

    #[tokio::test]
    async fn calls_are_reported_per_tenant_and_day() {
        let core = Arc::new(FakeCore::default());
        let calls = ApiCalls::new(core.clone());
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        for _ in 0..3 {
            calls.record(a, a, at("2026-11-02T10:00:00Z"));
        }
        calls.record(a, a, at("2026-11-03T00:00:01Z"));
        calls.record(b, b, at("2026-11-02T12:00:00Z"));
        assert_eq!(calls.pending(), 5);
        assert_eq!(calls.report().await, 0);
        assert_eq!(calls.pending(), 0);
        let reports = core.quota_usage_reports();
        assert_eq!(reports.len(), 1);
        let mut got: Vec<(Uuid, Timestamp, u64)> = reports[0]
            .entries
            .iter()
            .map(|e| {
                assert_eq!(e.key, API_CALLS_QUOTA);
                (e.tenant_id, e.period_start, e.amount)
            })
            .collect();
        got.sort();
        let mut want = vec![
            (a, at("2026-11-02T00:00:00Z"), 3),
            (a, at("2026-11-03T00:00:00Z"), 1),
            (b, at("2026-11-02T00:00:00Z"), 1),
        ];
        want.sort();
        assert_eq!(got, want);
        assert_eq!(calls.report().await, 0, "nothing new: no call");
        assert_eq!(core.quota_usage_reports().len(), 1);
    }

    #[tokio::test]
    async fn batches_hold_at_most_the_max_and_a_failed_one_is_dropped() {
        let core = Arc::new(FakeCore::default());
        let calls = ApiCalls::new(core.clone());
        for _ in 0..(MAX_ENTRIES + 1) {
            let tenant = Uuid::now_v7();
            calls.record(tenant, tenant, at("2026-11-02T10:00:00Z"));
        }
        assert_eq!(calls.report().await, 0);
        let sizes: Vec<usize> = core.quota_usage_reports().iter().map(|r| r.entries.len()).collect();
        assert_eq!(sizes, [MAX_ENTRIES, 1]);

        let tenant = Uuid::now_v7();
        calls.record(tenant, tenant, at("2026-11-02T10:00:00Z"));
        core.fail_endpoint("quota-usage", true);
        assert_eq!(calls.report().await, 1);
        core.fail_endpoint("quota-usage", false);
        assert_eq!(calls.report().await, 0);
        assert_eq!(core.quota_usage_reports().len(), 2, "a dropped batch is not resent");
    }

    #[test]
    fn the_body_is_the_contract_shape() {
        let report = UsageReport {
            entries: vec![UsageEntry {
                tenant_id: Uuid::nil(),
                key: API_CALLS_QUOTA.to_owned(),
                period_start: at("2026-11-02T00:00:00Z"),
                amount: 2,
                org_node_id: Some(Uuid::nil()),
            }],
        };
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::json!({"entries": [{
                "tenantId": "00000000-0000-0000-0000-000000000000",
                "key": "quota.api-calls-per-day",
                "periodStart": "2026-11-02T00:00:00Z",
                "amount": 2,
                "orgNodeId": "00000000-0000-0000-0000-000000000000"
            }]})
        );
    }

    /// Kn-dev spec p9/11 R26: a tenant's calls are counted apart per node, each entry naming it;
    /// the root's are the tenant id's.
    #[tokio::test]
    async fn calls_are_reported_per_node() {
        let core = Arc::new(FakeCore::default());
        let calls = ApiCalls::new(core.clone());
        let (tenant, branch) = (Uuid::now_v7(), Uuid::now_v7());
        calls.record(tenant, branch, at("2026-11-02T10:00:00Z"));
        calls.record(tenant, branch, at("2026-11-02T11:00:00Z"));
        calls.record(tenant, tenant, at("2026-11-02T12:00:00Z"));
        assert_eq!(calls.report().await, 0);
        let mut got: Vec<(Uuid, Option<Uuid>, u64)> = core.quota_usage_reports()[0]
            .entries
            .iter()
            .map(|e| (e.tenant_id, e.org_node_id, e.amount))
            .collect();
        got.sort();
        let mut want = vec![(tenant, Some(branch), 2), (tenant, Some(tenant), 1)];
        want.sort();
        assert_eq!(got, want);
    }
}
