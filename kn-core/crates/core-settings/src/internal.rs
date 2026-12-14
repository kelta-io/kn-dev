//! `GET /internal/settings/layers` (spec p1/04 → Internal layers endpoint, C21; kn-protocol
//! `openapi/internal/settings.yaml`): the platform layers read in one `PlatformTx`, and a
//! tenant's layer read in that tenant's own `TenantTx`, both from the database
//! ([`DbLayers`]), never from core's registry or snapshot cache. Authenticated with
//! `KN_INTERNAL_TOKEN` before anything else is read.
//!
//! A reader reacts to a `ConfigChanged` that the outbox published after the write committed, so
//! a database read always sees that write, on every core pod and in every topology. Core's own
//! registry is applied by its own handler for the same event, and nothing orders the two
//! handlers: answering from the registry handed the reader the old value (spec p1/04 §9). The
//! registry stays core's own: this endpoint only reads, so rule 3 is untouched.
//!
//! `GET /internal/settings/effective/{tenantId}` (kn-dev spec p9/08 R21) answers keys' effective
//! values at a tenant and one org node's path, read the same way: the tenant's layer and the path
//! in one `TenantTx`, never the snapshot.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kn_config::{Live, Secret};
use kn_db::{Db, TenantId};
use kn_service::{Routes, TenantStatus};
use kn_settings::{
    LAYERS_PATH, LayerSource as _, Layers, Registry, Scope, SettingsError, SourceDoc, TenantSnapshot, View,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::layers::{DbLayers, TenantScopes};
use crate::quota::QuotaMeter;

/// The path of the quota usage report (spec p2/06 → Usage; kn-protocol
/// `openapi/internal/quotas.yaml`).
pub const QUOTA_USAGE_PATH: &str = "/internal/quota-usage";

/// The most entries one report holds.
pub const MAX_ENTRIES: usize = 1000;

/// The largest `amount` of one entry.
pub const MAX_AMOUNT: i64 = 1_000_000_000;

/// The handler's state.
#[derive(Clone)]
pub struct LayersState {
    layers: DbLayers,
    deadline: Live<Duration>,
    token: Secret<String>,
}

impl std::fmt::Debug for LayersState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayersState").finish_non_exhaustive()
    }
}

impl LayersState {
    /// Reads `layers` for callers that present `token`; each read is bounded by `deadline`, read
    /// at every request (agent guide rule 8).
    pub fn new(layers: DbLayers, deadline: impl Into<Live<Duration>>, token: Secret<String>) -> Self {
        Self {
            layers,
            deadline: deadline.into(),
            token,
        }
    }
}

/// Adds the internal settings routes to `routes` (core's router supplies the state).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    LayersState: axum::extract::FromRef<S>,
{
    routes.get(LAYERS_PATH, layers).get(EFFECTIVE_PATH, effective)
}

/// The path of the effective values at a node (kn-dev spec p9/08 R21).
pub const EFFECTIVE_PATH: &str = "/internal/settings/effective/{tenantId}";

/// The most keys one effective read names.
pub const MAX_EFFECTIVE_KEYS: usize = 20;

/// The quota usage report's state.
#[derive(Clone)]
pub struct QuotaUsageState {
    db: Db,
    meter: QuotaMeter,
    tenants: Arc<dyn TenantScopes>,
    deadline: Live<Duration>,
    token: Secret<String>,
}

impl std::fmt::Debug for QuotaUsageState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuotaUsageState").finish_non_exhaustive()
    }
}

impl QuotaUsageState {
    /// Records with `meter` on `db`, finding tenants through `tenants`, for callers that present
    /// `token`; each report is bounded by `deadline`.
    pub fn new(
        db: Db,
        meter: QuotaMeter,
        tenants: Arc<dyn TenantScopes>,
        deadline: impl Into<Live<Duration>>,
        token: Secret<String>,
    ) -> Self {
        Self {
            db,
            meter,
            tenants,
            deadline: deadline.into(),
            token,
        }
    }
}

/// Adds `POST /internal/quota-usage` to `routes`.
pub fn add_quota_usage<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    QuotaUsageState: axum::extract::FromRef<S>,
{
    routes.post(QUOTA_USAGE_PATH, quota_usage)
}

/// One checked report entry.
#[derive(Debug, PartialEq)]
struct Entry {
    tenant: TenantId,
    key: String,
    period_start: jiff::Timestamp,
    amount: i64,
    /// Kn-dev spec p9/11 R26: the node the amount was counted at, recorded beside the total.
    org_node: Option<Uuid>,
}

/// The entries of a report body, or why it is refused (kn-protocol `quotas.yaml`).
fn parse_report(meter: &QuotaMeter, body: &[u8], now: jiff::Timestamp) -> Result<Vec<Entry>, String> {
    let document: serde_json::Value = serde_json::from_slice(body).map_err(|_| "the body is not JSON".to_owned())?;
    let object = document.as_object().ok_or("the body is not an object")?;
    if let Some(name) = object.keys().find(|k| *k != "entries") {
        return Err(format!("unknown member {name}"));
    }
    let entries = object
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or("entries is required")?;
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(format!("entries holds 1 to {MAX_ENTRIES} items"));
    }
    entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let bad = |what: &str| format!("entries[{i}]: {what}");
            let entry = entry.as_object().ok_or_else(|| bad("not an object"))?;
            if let Some(name) = entry
                .keys()
                .find(|k| !["tenantId", "key", "periodStart", "amount", "orgNodeId"].contains(&k.as_str()))
            {
                return Err(bad(&format!("unknown member {name}")));
            }
            let text = |name: &str| entry.get(name).and_then(serde_json::Value::as_str);
            let tenant = text("tenantId")
                .and_then(|t| t.parse::<Uuid>().ok())
                .and_then(|t| TenantId::from_uuid(t).ok())
                .ok_or_else(|| bad("tenantId is not a tenant id"))?;
            let key = text("key")
                .filter(|k| k.len() <= 128)
                .ok_or_else(|| bad("key is required"))?;
            let period_start: jiff::Timestamp = text("periodStart")
                .and_then(|p| p.parse().ok())
                .ok_or_else(|| bad("periodStart is not a date-time"))?;
            let amount = entry
                .get("amount")
                .and_then(serde_json::Value::as_i64)
                .filter(|a| (1..=MAX_AMOUNT).contains(a))
                .ok_or_else(|| bad(&format!("amount is an integer from 1 to {MAX_AMOUNT}")))?;
            let org_node = match entry.get("orgNodeId") {
                None => None,
                Some(node) => Some(
                    node.as_str()
                        .and_then(|n| n.parse::<Uuid>().ok())
                        .ok_or_else(|| bad("orgNodeId is not a UUID"))?,
                ),
            };
            if !meter.reportable(key, period_start, now) {
                return Err(bad(&format!(
                    "{key} is not a period quota, or periodStart is not one of its periods up to now"
                )));
            }
            Ok(Entry {
                tenant,
                key: key.to_owned(),
                period_start,
                amount,
                org_node,
            })
        })
        .collect()
}

/// Records `entries`, one `TenantTx` per tenant: `(recorded, skipped)`.
async fn record(state: &QuotaUsageState, entries: Vec<Entry>) -> Result<(usize, usize), String> {
    let mut by_tenant: BTreeMap<TenantId, Vec<Entry>> = BTreeMap::new();
    for entry in entries {
        by_tenant.entry(entry.tenant).or_default().push(entry);
    }
    let (mut recorded, mut skipped) = (0, 0);
    for (tenant, entries) in by_tenant {
        let scope = match state.tenants.status(tenant).await.map_err(|e| e.to_string())? {
            Some((_, TenantStatus::Decommissioned)) | None => {
                skipped += entries.len();
                continue;
            }
            Some((scope, _)) => scope,
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-settings:internal"))
            .await
            .map_err(|e| e.to_string())?;
        for entry in &entries {
            if let Err(error) = state
                .meter
                .record_at(&mut tx, &entry.key, entry.period_start, entry.amount)
                .await
            {
                let _ = tx.rollback().await;
                return Err(error.to_string());
            }
            // Kn-dev spec p9/11 R26: the node's row; a node that no longer exists keeps only the
            // tenant's total.
            if let Some(node) = entry.org_node
                && let Err(error) = state
                    .meter
                    .record_node_at(&mut tx, node, &entry.key, entry.period_start, entry.amount)
                    .await
            {
                let _ = tx.rollback().await;
                return Err(error.to_string());
            }
        }
        tx.commit().await.map_err(|e| e.to_string())?;
        recorded += entries.len();
    }
    Ok((recorded, skipped))
}

/// `POST /internal/quota-usage`.
pub async fn quota_usage(State(state): State<QuotaUsageState>, headers: HeaderMap, body: Bytes) -> Response {
    if !kn_service::is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let entries = match parse_report(&state.meter, &body, jiff::Timestamp::now()) {
        Ok(entries) => entries,
        Err(problem) => return (StatusCode::BAD_REQUEST, problem).into_response(),
    };
    match tokio::time::timeout(state.deadline.get(), record(&state, entries)).await {
        Ok(Ok((recorded, skipped))) => {
            axum::Json(serde_json::json!({"recorded": recorded, "skipped": skipped})).into_response()
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "record quota usage");
            (StatusCode::SERVICE_UNAVAILABLE, "quota usage not recorded").into_response()
        }
        Err(_) => {
            tracing::warn!("record quota usage: past the request deadline");
            (StatusCode::SERVICE_UNAVAILABLE, "quota usage timed out").into_response()
        }
    }
}

/// The repeated `prefix` values and the `tenantId` of a query string.
fn parse_query(query: Option<&str>) -> Result<(Vec<String>, Option<TenantId>), &'static str> {
    let mut prefixes = Vec::new();
    let mut tenant = None;
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "prefix" if value.len() <= 128 => prefixes.push(value.into_owned()),
            "prefix" => return Err("a prefix is longer than 128 characters"),
            "tenantId" => {
                let id: Uuid = value.parse().map_err(|_| "tenantId is not a UUID")?;
                tenant = Some(TenantId::from_uuid(id).map_err(|_| "tenantId is not a tenant id")?);
            }
            _ => {}
        }
    }
    Ok((prefixes, tenant))
}

/// The answer under `prefixes`, read from the database. The platform layers pass through a
/// [`Registry`] and the tenant layer through a [`TenantSnapshot`], as a consumer's would, so the
/// answer has the shape the registry answered before: undefined keys and unknown tiers dropped,
/// values in key order.
async fn read(layers: &DbLayers, prefixes: &[String], tenant: Option<TenantId>) -> Result<Layers, SettingsError> {
    let mut answer = Registry::from_layers(layers.platform().await?).to_layers(prefixes);
    if let Some(tenant) = tenant {
        let layer = layers.tenant(tenant).await?;
        answer.tenant = Some(TenantSnapshot::new(tenant, layer).to_layer(prefixes));
    }
    Ok(answer)
}

/// `GET /internal/settings/layers`.
pub async fn layers(State(state): State<LayersState>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    if !kn_service::is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (prefixes, tenant) = match parse_query(query.as_deref()) {
        Ok(parsed) => parsed,
        Err(problem) => return (StatusCode::BAD_REQUEST, problem).into_response(),
    };
    match tokio::time::timeout(state.deadline.get(), read(&state.layers, &prefixes, tenant)).await {
        Ok(Ok(answer)) => axum::Json(answer).into_response(),
        Ok(Err(error)) => {
            tracing::warn!(%error, tenant = ?tenant, "read the settings layers");
            (StatusCode::SERVICE_UNAVAILABLE, "settings not available").into_response()
        }
        Err(_) => {
            tracing::warn!(tenant = ?tenant, "read the settings layers: past the request deadline");
            (StatusCode::SERVICE_UNAVAILABLE, "settings read timed out").into_response()
        }
    }
}

/// The `orgNode` and repeated `key` values of an effective read's query string.
fn parse_effective(query: Option<&str>) -> Result<(Option<Uuid>, Vec<String>), &'static str> {
    let mut node = None;
    let mut keys: Vec<String> = Vec::new();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "orgNode" => node = Some(value.parse::<Uuid>().map_err(|_| "orgNode is not a UUID")?),
            "key" if value.is_empty() || value.len() > 128 => return Err("a key is empty or too long"),
            "key" if keys.iter().any(|k| *k == value) => {}
            "key" => keys.push(value.into_owned()),
            _ => {}
        }
    }
    if keys.is_empty() || keys.len() > MAX_EFFECTIVE_KEYS {
        return Err("name 1 to 20 keys");
    }
    Ok((node, keys))
}

/// Why an effective read is not answered.
enum EffectiveRefusal {
    /// `400`.
    Bad(String),
    /// `404`: no such tenant.
    NoTenant,
    /// `503`.
    Unavailable(SettingsError),
}

/// The answer of an effective read (kn-protocol `effective-settings.v1`).
async fn read_effective(
    layers: &DbLayers,
    tenant: TenantId,
    node: Option<Uuid>,
    keys: &[String],
) -> Result<Value, EffectiveRefusal> {
    let registry = Arc::new(Registry::from_layers(
        layers.platform().await.map_err(EffectiveRefusal::Unavailable)?,
    ));
    for key in keys {
        if !registry.definition(key).is_some_and(|d| d.allows(Scope::OrgNode)) {
            return Err(EffectiveRefusal::Bad(format!(
                "{key} is not a setting that takes the org-node scope"
            )));
        }
    }
    let Some((layer, used, path)) = layers
        .tenant_at(tenant, node)
        .await
        .map_err(EffectiveRefusal::Unavailable)?
    else {
        return Err(EffectiveRefusal::NoTenant);
    };
    let view = View::new(registry.clone(), Some(Arc::new(TenantSnapshot::new(tenant, layer)))).with_nodes(path);
    let mut settings = Map::new();
    for key in keys {
        let (value, source) = match view.effective(key) {
            Ok(effective) => (effective.value.clone(), SourceDoc::from(effective.source)),
            Err(_) => (
                registry
                    .definition(key)
                    .map(|d| d.default.clone())
                    .unwrap_or(Value::Null),
                SourceDoc {
                    scope: "default",
                    scope_id: None,
                },
            ),
        };
        settings.insert(key.clone(), json!({"value": value, "source": source}));
    }
    Ok(json!({
        "tenantId": tenant.as_uuid(),
        "orgNodeId": used,
        "settings": settings,
    }))
}

/// `GET /internal/settings/effective/{tenantId}` (kn-dev spec p9/08 R21).
pub async fn effective(
    State(state): State<LayersState>,
    headers: HeaderMap,
    Path(tenant): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    if !kn_service::is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(tenant) = tenant.parse::<Uuid>().ok().and_then(|id| TenantId::from_uuid(id).ok()) else {
        return (StatusCode::BAD_REQUEST, "tenantId is not a tenant id").into_response();
    };
    let (node, keys) = match parse_effective(query.as_deref()) {
        Ok(parsed) => parsed,
        Err(problem) => return (StatusCode::BAD_REQUEST, problem).into_response(),
    };
    let read = read_effective(&state.layers, tenant, node, &keys);
    let mut response = match tokio::time::timeout(state.deadline.get(), read).await {
        Ok(Ok(answer)) => axum::Json(answer).into_response(),
        Ok(Err(EffectiveRefusal::Bad(problem))) => (StatusCode::BAD_REQUEST, problem).into_response(),
        Ok(Err(EffectiveRefusal::NoTenant)) => StatusCode::NOT_FOUND.into_response(),
        Ok(Err(EffectiveRefusal::Unavailable(error))) => {
            tracing::warn!(%error, tenant = %tenant, "read the effective settings at a node");
            (StatusCode::SERVICE_UNAVAILABLE, "settings not available").into_response()
        }
        Err(_) => {
            tracing::warn!(tenant = %tenant, "read the effective settings at a node: past the request deadline");
            (StatusCode::SERVICE_UNAVAILABLE, "settings read timed out").into_response()
        }
    };
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn meter() -> QuotaMeter {
        let settings = kn_settings::Settings::new(
            std::sync::Arc::new(kn_settings::testing::StaticLayers::new(kn_settings::Layers::default())),
            crate::definitions::fallback_registry(),
        );
        QuotaMeter::new(crate::quota::Quotas::fixed(crate::quota::embedded(), settings))
    }

    #[test]
    fn report_grammar() {
        let now: jiff::Timestamp = "2026-11-02T10:00:00Z".parse().unwrap();
        let t = Uuid::now_v7();
        let entry = |key: &str, start: &str, amount: i64| serde_json::json!({"tenantId": t, "key": key, "periodStart": start, "amount": amount});
        let body =
            |entries: Vec<serde_json::Value>| serde_json::to_vec(&serde_json::json!({"entries": entries})).unwrap();
        let ok = parse_report(
            &meter(),
            &body(vec![entry("quota.api-calls-per-day", "2026-11-02T00:00:00Z", 5)]),
            now,
        )
        .unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].amount, 5);
        for bad in [
            entry("quota.max-users", "2026-11-02T00:00:00Z", 5),
            entry("quota.api-calls-per-day", "2026-11-02T01:00:00Z", 5),
            entry("quota.api-calls-per-day", "2026-11-03T00:00:00Z", 5),
            entry("quota.api-calls-per-day", "2026-11-02T00:00:00Z", 0),
            entry("quota.api-calls-per-day", "2026-11-02T00:00:00Z", MAX_AMOUNT + 1),
        ] {
            assert!(parse_report(&meter(), &body(vec![bad.clone()]), now).is_err(), "{bad}");
        }
        assert!(parse_report(&meter(), &body(Vec::new()), now).is_err());
        // Kn-dev spec p9/11 R26: an entry may name the node it was counted at.
        let node = Uuid::now_v7();
        let mut at_node = entry("quota.api-calls-per-day", "2026-11-02T00:00:00Z", 5);
        at_node["orgNodeId"] = serde_json::json!(node);
        let parsed = parse_report(&meter(), &body(vec![at_node.clone()]), now).unwrap();
        assert_eq!(parsed[0].org_node, Some(node));
        at_node["orgNodeId"] = serde_json::json!("not-a-node");
        assert!(parse_report(&meter(), &body(vec![at_node]), now).is_err());
        let many = vec![entry("quota.api-calls-per-day", "2026-11-02T00:00:00Z", 1); MAX_ENTRIES + 1];
        assert!(parse_report(&meter(), &body(many), now).is_err());
    }

    /// Kn-dev spec p9/08 R21: 1 to 20 keys, repeated; a node is a UUID.
    #[test]
    fn effective_query_grammar() {
        let node = Uuid::now_v7();
        let (parsed, keys) = parse_effective(Some(&format!("orgNode={node}&key=a&key=b&key=a"))).unwrap();
        assert_eq!(parsed, Some(node));
        assert_eq!(keys, ["a", "b"]);
        assert!(parse_effective(Some("orgNode=x&key=a")).is_err());
        assert!(parse_effective(None).is_err(), "no key");
        let many: Vec<String> = (0..21).map(|i| format!("key=k{i}")).collect();
        assert!(parse_effective(Some(&many.join("&"))).is_err(), "more than twenty keys");
        let twenty: Vec<String> = (0..20).map(|i| format!("key=k{i}")).collect();
        assert_eq!(parse_effective(Some(&twenty.join("&"))).unwrap().1.len(), 20);
    }

    #[test]
    fn query_grammar() {
        let t = Uuid::now_v7();
        let (p, id) = parse_query(Some(&format!("prefix=edge.&prefix=identity.&tenantId={t}"))).unwrap();
        assert_eq!(p, ["edge.", "identity."]);
        assert_eq!(id.unwrap().as_uuid(), t);
        assert_eq!(parse_query(None).unwrap(), (Vec::new(), None));
        assert!(parse_query(Some("tenantId=nope")).is_err());
    }
}
