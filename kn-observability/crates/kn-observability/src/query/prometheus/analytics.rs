//! Platform-only aggregate analytics metrics (p10/17 R37). No tenant query or arbitrary PromQL
//! enters this adapter. The native route is guarded by MANAGE_TENANTS in core and edge. The
//! backend returns only the fixed metric identifier and a numeric sample; labels are refused.

use super::{Backend, Http, QueryError, Target, answer_data};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// One counter or gauge displayed in the platform dashboard.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalyticsMetric {
    /// Stable identifier for the display row.
    pub id: &'static str,
    /// Human-readable metric name.
    pub label: &'static str,
    /// Unit for the displayed sample.
    pub unit: &'static str,
    /// Time window the aggregation represents.
    pub window: &'static str,
    /// The latest finite sample, or no data.
    pub value: Option<f64>,
}

/// Fixed expressions aggregate away every backend label before returning a result. Counters are
/// increases over the last day; absent samples remain unavailable rather than becoming zero.
type Indicator = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
const METRICS: [Indicator; 13] = [
    (
        "replica-lag",
        "Replica replay lag",
        "seconds",
        "Current worst",
        "max(kn_analytics_replica_lag_seconds)",
    ),
    (
        "freshness",
        "Extraction freshness",
        "seconds",
        "Current worst",
        "max(kn_analytics_freshness_seconds)",
    ),
    (
        "healthy",
        "Declarations without drift",
        "declarations",
        "Current",
        "sum(kn_analytics_drift{kind=\"NONE\"})",
    ),
    (
        "missing-view",
        "Missing views",
        "declarations",
        "Current",
        "sum(kn_analytics_drift{kind=\"MISSING_VIEW\"})",
    ),
    (
        "definition-changed",
        "Changed definitions",
        "declarations",
        "Current",
        "sum(kn_analytics_drift{kind=\"DEFINITION_CHANGED\"})",
    ),
    (
        "orphan-object",
        "Orphan objects",
        "declarations",
        "Current",
        "sum(kn_analytics_drift{kind=\"ORPHAN_OBJECT\"})",
    ),
    (
        "blocked-column",
        "Blocked columns",
        "declarations",
        "Current",
        "sum(kn_analytics_drift{kind=\"BLOCKED_COLUMN\"})",
    ),
    (
        "applied",
        "Successful applies",
        "applies",
        "Last 24 hours",
        "sum(increase(kn_analytics_apply_total{outcome=\"ok\"}[24h]))",
    ),
    (
        "apply-errors",
        "Apply failures",
        "applies",
        "Last 24 hours",
        "sum(increase(kn_analytics_apply_total{outcome=\"error\"}[24h]))",
    ),
    (
        "tombstones",
        "Deletion tombstones",
        "records",
        "Last 24 hours",
        "sum(increase(kn_analytics_tombstones_total[24h]))",
    ),
    (
        "role-ok",
        "Safe role checks",
        "checks",
        "Last 24 hours",
        "sum(increase(kn_analytics_role_check_total{outcome=\"ok\"}[24h]))",
    ),
    (
        "role-unsafe",
        "Unsafe role checks",
        "checks",
        "Last 24 hours",
        "sum(increase(kn_analytics_role_check_total{outcome=\"unsafe\"}[24h]))",
    ),
    (
        "role-absent",
        "Absent reader role",
        "checks",
        "Last 24 hours",
        "sum(increase(kn_analytics_role_check_total{outcome=\"absent\"}[24h]))",
    ),
];

fn expression() -> String {
    METRICS
        .iter()
        .map(|(id, _, _, _, expr)| {
            format!("label_replace({expr}, \"dashboard_metric\", \"{id}\", \"__name__\", \".*\")")
        })
        .collect::<Vec<_>>()
        .join(" or ")
}

fn parse(data: &Value) -> Result<Vec<AnalyticsMetric>, QueryError> {
    let invalid = || QueryError::Failed(Backend::Metrics);
    if data.get("resultType").and_then(Value::as_str) != Some("vector") {
        return Err(invalid());
    }
    let rows = data
        .get("result")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    let mut samples = BTreeMap::new();
    for row in rows {
        let labels = row
            .get("metric")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        let id = labels
            .get("dashboard_metric")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        if labels.len() != 1 || !METRICS.iter().any(|(key, _, _, _, _)| *key == id) {
            return Err(invalid());
        }
        let value = row
            .get("value")
            .and_then(Value::as_array)
            .filter(|pair| pair.len() == 2)
            .and_then(|pair| pair[1].as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n >= 0.0);
        if samples.insert(id, value).is_some() {
            return Err(invalid());
        }
    }
    Ok(METRICS
        .iter()
        .map(|(id, label, unit, window, _)| AnalyticsMetric {
            id,
            label,
            unit,
            window,
            value: samples.get(id).copied().flatten(),
        })
        .collect())
}

type CachedDashboard = (Instant, String, Vec<AnalyticsMetric>);

#[derive(Default)]
pub(crate) struct Dashboard {
    // One in-flight query per replica and a short shared result cache. The backend key contains no
    // credential and does not carry tenant data. Only the separately authorized route uses it.
    cached: tokio::sync::Mutex<Option<CachedDashboard>>,
}

impl Dashboard {
    pub(crate) async fn read(
        &self,
        http: &Http,
        target: &Target,
    ) -> Result<Vec<AnalyticsMetric>, QueryError> {
        let mut cached = self.cached.lock().await;
        let key = format!(
            "{}\n{}",
            target.base,
            target.org_id.as_deref().unwrap_or_default()
        );
        if let Some((at, stored, rows)) = &*cached
            && stored == &key
            && at.elapsed() < Duration::from_secs(15)
        {
            return Ok(rows.clone());
        }
        let (status, body) = http
            .fetch(
                target,
                target.url("/api/v1/query"),
                &[("query", expression())],
            )
            .await?;
        let rows = parse(&answer_data(status, &body)?)?;
        *cached = Some((Instant::now(), key, rows.clone()));
        Ok(rows)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fixed_dashboard_accepts_only_aggregate_samples() {
        let query = expression();
        assert_eq!(query.matches("label_replace(").count(), METRICS.len());
        let answer = json!({"resultType":"vector","result":[{"metric":{"dashboard_metric":"replica-lag"},"value":[0,"7.25"]}]});
        let rows = parse(&answer).unwrap();
        assert_eq!(rows.len(), METRICS.len());
        assert_eq!(rows[0].value, Some(7.25));
        assert!(rows.iter().skip(1).all(|r| r.value.is_none()));
        let mut forged = answer.clone();
        forged["result"][0]["metric"]["tenant"] = json!("other");
        assert!(parse(&forged).is_err());
        forged = answer;
        forged["result"][0]["metric"]["dashboard_metric"] = json!("arbitrary");
        assert!(parse(&forged).is_err());
    }
}
