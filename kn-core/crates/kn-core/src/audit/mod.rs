//! Core's side of the security audit log (spec p2/11): its audit queue and relay, the writer's
//! tables ([`crate::audit_writer`]), the edge's intake ([`intake`]), the receipt lookup
//! ([`receipts`]), the capacity it reads ([`capacity`]) and its pending pass ([`pending`]).
//!
//! Audit rows live in the schema `audit_queue`, never in `public.outbox`: a full `KN_AUDIT` then
//! delays audit alone and `KN_CONFIG` and `KN_INVAL` keep flowing. The relay holds one pool
//! connection across each publish, so the pool is sized for both relays.

pub mod capacity;
pub mod intake;
pub mod pending;
pub mod receipts;

#[cfg(test)]
pub(crate) mod it;
#[cfg(test)]
mod retention_it;

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::FromRef;
use kn_audit::{AuditQueue, CapacityView, Metrics, PendingStore};
use kn_config::Secret;
use kn_db::{Db, SchemaName, TenantId, TenantScope};
use kn_outbox::{Outbox, QueueSchema};
use kn_service::Routes;
use kn_settings::Settings;
use opentelemetry::metrics::{Counter, Gauge};
use serde_json::Value;
use uuid::Uuid;

use core_tenancy::{TenantRegistry, reads};

/// The producer named on core's events.
pub const PRODUCER: &str = "kn-core";

/// The schema of core's audit queue.
pub const QUEUE_SCHEMA: &str = "audit_queue";

/// Name of the audit relay background task.
pub const AUDIT_RELAY: &str = "audit outbox relay";

/// Name of the pending pass background task.
pub const PENDING_PASS: &str = "audit pending pass";

/// Name of the writer background task.
pub const AUDIT_WRITER: &str = "audit writer";

/// The schema of core's audit queue, for `outbox dead`.
///
/// # Panics
///
/// Never: [`QUEUE_SCHEMA`] is a valid schema name.
#[allow(clippy::expect_used)]
pub fn outbox_schema() -> QueueSchema {
    QueueSchema::named(&SchemaName::parse(QUEUE_SCHEMA).expect("audit_queue is a valid schema name"))
}

/// Core's audit outbox, its partitions not loaded yet.
pub fn outbox() -> Outbox {
    Outbox::in_schema(outbox_schema())
}

/// Core's audit queue on `outbox`: every tenant open until the pending pass reads it.
pub fn queue(outbox: Outbox) -> AuditQueue {
    let meter = opentelemetry::global::meter(PRODUCER);
    AuditQueue::new(
        outbox,
        PendingStore::core(),
        PRODUCER,
        Arc::new(CapacityView::new(
            kn_audit::CapacitySettings::default(),
            Metrics::new(&meter),
        )),
    )
}

/// The instruments of the writer and the intake (spec p2/11 → Metrics).
#[derive(Clone, Debug)]
pub struct AuditMetrics {
    intake_rejected: Counter<u64>,
    conflicting_replay: Counter<u64>,
    storage_bytes: Gauge<u64>,
}

impl AuditMetrics {
    /// The instruments on core's meter.
    pub fn new() -> Self {
        let meter = opentelemetry::global::meter(PRODUCER);
        Self {
            intake_rejected: meter
                .u64_counter("kn.core.audit.intake_rejected")
                .with_description("Edge report items skipped, by reason")
                .build(),
            conflicting_replay: meter
                .u64_counter("kn.core.audit.conflicting_replay")
                .with_description("Events whose id is stored with another digest")
                .build(),
            storage_bytes: meter
                .u64_gauge("kn.core.audit.storage_bytes")
                .with_description("A tenant's stored audit bytes")
                .build(),
        }
    }

    pub(crate) fn rejected(&self, reason: &'static str) {
        self.intake_rejected
            .add(1, &[opentelemetry::KeyValue::new("reason", reason)]);
    }

    pub(crate) fn conflict(&self) {
        self.conflicting_replay.add(1, &[]);
    }

    pub(crate) fn storage(&self, tenant: Uuid, bytes: u64) {
        self.storage_bytes
            .record(bytes, &[opentelemetry::KeyValue::new("tenant", tenant.to_string())]);
    }
}

impl Default for AuditMetrics {
    fn default() -> Self {
        Self::new()
    }
}

/// Each audit entry's `detailsSchema`, read once from the vendored catalog: a const of the release,
/// so no registry and no `ConfigChanged` handler stands between the writer and it.
#[derive(Clone, Debug)]
pub struct DetailsSchemas(Arc<HashMap<String, Value>>);

/// The pattern backtrack limit of a details check: the catalog's schemas hold no pattern a caller
/// supplies.
const BACKTRACK_LIMIT: usize = 100_000;

impl DetailsSchemas {
    /// The schemas of the embedded catalog.
    ///
    /// # Errors
    ///
    /// The catalog does not parse.
    pub fn load() -> Result<Self, String> {
        let entries = kn_audit::catalog::file_entries()?;
        Ok(Self(Arc::new(
            entries
                .into_iter()
                .filter_map(|entry| entry.details_schema.map(|schema| (entry.event_type, schema)))
                .collect(),
        )))
    }

    /// Whether `details` fits the entry's schema.
    pub fn accepts(&self, event_type: &str, details: &Value) -> bool {
        self.0
            .get(event_type)
            .is_some_and(|schema| core_catalogs::json_schema::validate(schema, details, BACKTRACK_LIMIT).is_empty())
    }
}

/// `details.coalescing`'s window and phase, the uniqueness key of a receipt.
pub(crate) fn window_of(details: &Value) -> (Option<Uuid>, Option<String>) {
    let coalescing = details.get("coalescing");
    let window = coalescing
        .and_then(|c| c.get("windowId"))
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    let phase = coalescing
        .and_then(|c| c.get("phase"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    (window, phase)
}

/// The scope of `tenant`: the registry, then the table, since an event of a tenant another
/// replica just created can arrive before this one's `ConfigChanged`. `None`: no such tenant.
pub(crate) async fn scope_of(
    db: &Db,
    tenants: &TenantRegistry,
    tenant: TenantId,
) -> Result<Option<TenantScope>, String> {
    if let Some(found) = tenants.get(tenant) {
        return Ok(Some(found.scope()));
    }
    let found = reads::tenant(db, tenant).await.map_err(|e| e.to_string())?;
    Ok(found.map(|found| found.scope()))
}

/// The state of `/internal/audit-*`.
#[derive(Clone)]
pub struct AuditState {
    pub(crate) db: Db,
    pub(crate) token: Secret<String>,
    pub(crate) settings: Settings,
    pub(crate) tenants: TenantRegistry,
    pub(crate) queue: AuditQueue,
    pub(crate) metrics: AuditMetrics,
    pub(crate) details: DetailsSchemas,
}

impl std::fmt::Debug for AuditState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditState").finish_non_exhaustive()
    }
}

/// The internal audit routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AuditState: FromRef<S>,
{
    routes
        .post("/internal/audit-events", intake::report)
        .post("/internal/audit-receipts/lookup", receipts::lookup)
}
