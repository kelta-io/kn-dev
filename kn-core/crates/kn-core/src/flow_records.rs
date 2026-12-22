//! The flow record consumer (kn-dev spec p3/07 C3–C7): the work consumer `kn-core-flow-records` on
//! `KELTA_RECORDS`, run by `serve` as the critical task `flow record triggers`. For each record
//! event it opens the event tenant's `TenantTx`, reads the tenant's active record flows on the
//! event's collection ([`RecordRuns::flows`]), matches each (C4: change types, `fields`, and the
//! `condition` over the stored values, a slim event's on the record read again), and starts a
//! run of each match ([`RecordRuns::start`]) as its writer or the flow's `runAs` (C5), with
//! `$.record` and `$.trigger` as that user reads them (C6, through the record tools'
//! [`record_tools::projection`]), all in one transaction, then acks.
//!
//! An event that names no tenant consistently, an unknown tenant or a collection no active flow
//! names is acked and counted `no_flow`; one no flow matches, `no_match`; one that started runs,
//! `started` (`kn_flow_record_events_total{outcome}`). A failure to start is never acked: the work
//! runtime retries it, then dead-letters it into `event_dead_letter`, which `kn events dead`
//! lists and replays.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_api::RecordsState;
use core_api::records::ToolProjection;
use core_authz::RecordGate;
use core_flow_runs::RunLimits;
use core_flow_runs::records::{self as runs, Acting, Change, RecordFlow, RecordRun, RecordRuns};
use core_formula::{Environment, Limits};
use core_metadata::record_triggers::{self, Condition, RecordTrigger};
use core_metadata::store::{self, Record, Tx};
use core_model::Collection;
use core_query::{EngineError, Fresh};
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId, TenantTx};
use kn_nats::headers::{ORG_NODE_ID, TENANT_ID};
use kn_nats::streams::KELTA_RECORDS;
use kn_nats::work::{DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSubscription};
use kn_settings::Settings;
use opentelemetry::metrics::Counter;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit::{PRODUCER, scope_of};
use crate::audit_writer::file_dead_letter;
use crate::record_tools;

/// The background task's label.
pub const LABEL: &str = "flow record triggers";

/// The durable consumer group.
pub const CONSUMER: &str = "kn-core-flow-records";

/// The record events.
const SUBJECTS: &str = "kelta.record.changed.>";

/// The consumer's subscription: `migrate` creates the durable at the stream's end (C3), so no
/// backlog is replayed.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KELTA_RECORDS,
    consumer: CONSUMER,
    filter_subjects: &[SUBJECTS],
    start: Start::New,
};

/// What an event did: `kn_flow_record_events_total`'s `outcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No active flow names its collection, or it names no tenant the platform has.
    NoFlow,
    /// Flows name the collection; none matched, or every match already ran (a redelivery).
    NoMatch,
    /// It started this many runs, refused ones included.
    Started(usize),
    /// Its `orgNodeId` names a node that no longer exists: no run (kn-dev spec p9/06 R39).
    NodeDeleted,
}

impl Outcome {
    /// The counter's label.
    pub fn label(self) -> &'static str {
        match self {
            Self::NoFlow => "no_flow",
            Self::NoMatch => "no_match",
            Self::Started(_) => "started",
            Self::NodeDeleted => "node-deleted",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    event_id: Uuid,
    tenant_id: Option<Uuid>,
    user_id: Option<String>,
    timestamp: String,
    correlation_id: Option<String>,
    /// The record's node after the write (kn-dev spec p9/06 R36).
    #[serde(default)]
    org_node_id: Option<Uuid>,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    collection_name: String,
    record_id: Uuid,
    change_type: String,
    data: Option<Record>,
    #[serde(default)]
    previous_data: Option<Record>,
    #[serde(default)]
    changed_fields: Vec<String>,
    approval_request: Option<Uuid>,
    /// The install a delegated write acted through (kn-dev spec p5/01 C17).
    #[serde(default)]
    via: Option<Uuid>,
    #[serde(default)]
    payload_omitted: bool,
    /// The writer's bound assignment (kn-dev spec p9/06 R11).
    #[serde(default)]
    actor_org_assignment: Option<Uuid>,
    /// When the write's transaction saw the writer's context alive (R11).
    #[serde(default)]
    actor_bound_at: Option<jiff::Timestamp>,
}

/// One record event, as the consumer acts on it.
#[derive(Clone, Debug)]
struct Received {
    change: Change,
    /// `CREATED`, `UPDATED` or `DELETED`.
    kind: String,
    /// The stored values (after a create or an update, before a delete); `None` when slim.
    data: Option<Record>,
    /// The values before an update.
    previous: Option<Record>,
    changed: Vec<String>,
    omitted: bool,
}

/// The event of `message`, and the tenant its subject, header and envelope all name.
fn received(message: &WorkMessage) -> Option<(TenantId, Received)> {
    let envelope: Envelope = serde_json::from_slice(&message.payload).ok()?;
    if message.message_id.is_some_and(|id| id != envelope.event_id) {
        return None;
    }
    let (token, collection) = message.subject.strip_prefix("kelta.record.changed.")?.split_once('.')?;
    let subject = Uuid::parse_str(token).ok()?;
    let header = message.header(TENANT_ID).and_then(|value| Uuid::parse_str(value).ok());
    let payload = envelope.payload;
    if header != Some(subject) || envelope.tenant_id != Some(subject) || payload.collection_name != collection {
        return None;
    }
    // Kn-dev spec p9/06 R37: the relay's `X-Org-Node-Id`, when present, names the envelope's node.
    if let Some(node) = message.header(ORG_NODE_ID)
        && Uuid::parse_str(node).ok() != envelope.org_node_id
    {
        return None;
    }
    if !matches!(payload.change_type.as_str(), "CREATED" | "UPDATED" | "DELETED") {
        return None;
    }
    let tenant = TenantId::from_uuid(subject).ok()?;
    Some((
        tenant,
        Received {
            change: Change {
                event_id: envelope.event_id,
                occurred_at: envelope.timestamp,
                correlation_id: envelope.correlation_id,
                collection: payload.collection_name,
                record_id: payload.record_id,
                writer: envelope.user_id.as_deref().and_then(|id| Uuid::parse_str(id).ok()),
                via: payload.via,
                approval: payload.approval_request.is_some(),
                org_node: envelope.org_node_id,
                writer_assignment: payload.actor_org_assignment,
                writer_bound_us: payload.actor_bound_at.map(|at| at.as_microsecond()),
            },
            kind: payload.change_type,
            data: payload.data,
            previous: payload.previous_data,
            changed: payload.changed_fields,
            omitted: payload.payload_omitted,
        },
    ))
}

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(error.to_string())
}

fn refused(error: &core_api::ApiError) -> WorkFailure {
    WorkFailure::Transient(format!("{} {}", error.status(), error.code()))
}

/// Whether `flow` matches the change (C4) over `values`, the record's stored values. A condition
/// that no longer compiles matches nothing.
fn matches(
    flow: &RecordFlow,
    collection: &Collection,
    event: &Received,
    values: &Record,
    environment: &Environment,
    limits: Limits,
) -> bool {
    let Some(config) = RecordTrigger::of(&flow.trigger) else {
        return false;
    };
    let changed: BTreeSet<String> = event.changed.iter().cloned().collect();
    if !config.admits(&event.kind, &changed) {
        return false;
    }
    let Some(expression) = config.condition.as_deref() else {
        return true;
    };
    match Condition::compile(collection, expression, limits) {
        Ok(condition) => condition.holds(values, environment, limits),
        Err(diagnostic) => {
            tracing::warn!(flow = %flow.name, code = %diagnostic.code, "a record trigger's condition no longer compiles");
            false
        }
    }
}

/// `$.trigger` and `$.record` of a run whose actor reads the collection through `projection`
/// (C6): only fields it reads, none whose value an event lacks. `None`: the record's type and id.
fn state(
    event: &Received,
    collection: &core_model::Collection,
    values: &Record,
    projection: Option<&ToolProjection>,
) -> (Value, Value) {
    let Some(projection) = projection else {
        // Kn-dev spec p10/09 R37: the run state holds wire ids.
        let wire = collection
            .prefixes
            .wire(collection.name(), &event.change.record_id.to_string());
        let record = json!({"type": event.change.collection, "id": wire});
        return (
            runs::trigger(&event.change, &event.kind, &[], None, event.omitted),
            record,
        );
    };
    let changed: Vec<String> = event
        .changed
        .iter()
        .filter(|field| projection.reads(field))
        .cloned()
        .collect();
    let previous = match (&event.previous, event.omitted) {
        (Some(previous), false) => Some(projection.previous(previous)),
        _ => None,
    };
    let trigger = runs::trigger(&event.change, &event.kind, &changed, previous, event.omitted);
    (trigger, projection.resource(values))
}

/// `KELTA_RECORDS`' flow handler.
#[derive(Clone)]
pub struct FlowRecords {
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    records: RecordsState<RecordGate>,
    runs: RecordRuns,
    outcomes: Counter<u64>,
}

impl std::fmt::Debug for FlowRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowRecords").finish_non_exhaustive()
    }
}

impl FlowRecords {
    /// The consumer of `db`'s tenants: collections resolve and states project through `records`;
    /// runs start on `runs`' queue.
    pub fn new(
        db: Db,
        tenants: TenantRegistry,
        settings: Settings,
        records: RecordsState<RecordGate>,
        runs: RecordRuns,
    ) -> Self {
        let outcomes = opentelemetry::global::meter(PRODUCER)
            .u64_counter("kn.flow_record_events")
            .with_description("Record events on KELTA_RECORDS the flow consumer acked, by outcome")
            .build();
        Self {
            db,
            tenants,
            settings,
            records,
            runs,
            outcomes,
        }
    }

    /// What one message did: `Ok` is acked.
    pub(crate) async fn start(&self, message: &WorkMessage) -> Result<Outcome, WorkFailure> {
        let Some((tenant, event)) = received(message) else {
            return Ok(Outcome::NoFlow);
        };
        let Some(scope) = scope_of(&self.db, &self.tenants, tenant).await.map_err(transient)? else {
            return Ok(Outcome::NoFlow);
        };
        // Checked: the subject, the header and the envelope name one existing tenant.
        kn_telemetry::tenant::record(&tracing::Span::current(), scope.id().as_uuid());
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:flow_records"))
            .await
            .map_err(transient)?;
        let outcome = self.within(&mut tx, tenant, &event).await?;
        match outcome {
            Outcome::Started(runs) if runs > 0 => {
                tx.commit().await.map_err(transient)?;
                self.runs.queue().wake();
            }
            _ => tx.rollback().await.map_err(transient)?,
        }
        Ok(outcome)
    }

    /// The event's runs, in `tx`, the event tenant's transaction (C3).
    async fn within(&self, tx: &mut TenantTx<'_>, tenant: TenantId, event: &Received) -> Result<Outcome, WorkFailure> {
        let flows = self.runs.flows(tx, &event.change.collection).await.map_err(transient)?;
        if flows.is_empty() {
            return Ok(Outcome::NoFlow);
        }
        // Kn-dev spec p9/06 R39: a node deleted since the write starts no run.
        if let Some(node) = event.change.org_node
            && !core_org_tree::hop::node_exists(tx, node).await.map_err(transient)?
        {
            return Ok(Outcome::NodeDeleted);
        }
        let collection = match self
            .records
            .engine()
            .resolve(tx, &event.change.collection, Fresh::Registry)
            .await
        {
            Ok(resolved) => resolved.collection,
            Err(EngineError::CollectionNotFound(_)) => return Ok(Outcome::NoMatch),
            Err(error) => return Err(transient(error)),
        };
        // C4: a slim event is matched on the record read again; one gone has every field null.
        let values = match (&event.data, event.omitted) {
            (Some(values), false) => values.clone(),
            _ => store::find(&mut Tx::Tenant(tx), &collection, event.change.record_id, false)
                .await
                .map_err(transient)?
                .unwrap_or_else(|| Record::from_iter([("id".to_owned(), json!(event.change.record_id))])),
        };
        let (environment, limits) = record_triggers::evaluation(&self.settings, tenant)
            .await
            .map_err(transient)?;
        let mut matched = Vec::new();
        for flow in &flows {
            if !self.runs.started(tx, flow, &event.change).await.map_err(transient)?
                && matches(flow, &collection, event, &values, &environment, limits)
            {
                matched.push(flow);
            }
        }
        if matched.is_empty() {
            return Ok(Outcome::NoMatch);
        }
        let run_limits = RunLimits::of(&self.settings, tenant).await;
        let depth = self.runs.depth(tx, &event.change).await.map_err(transient)?;
        for flow in &matched {
            let acting = self
                .runs
                .acting(tx, &run_limits, flow, &event.change, depth)
                .await
                .map_err(transient)?;
            let (trigger, record) = match &acting {
                Acting::As { user, via, .. } => {
                    let projection = if collection.name() == core_authz::record_entries::RECORD_ENTRIES {
                        crate::record_entries::projection(&self.records, tenant, *user, *via, &collection, &values)
                            .await
                    } else {
                        record_tools::projection(&self.records, tenant, *user, *via, tx, &collection).await
                    }
                    .map_err(|error| refused(&error))?;
                    state(event, &collection, &values, projection.as_ref())
                }
                // C5, C7: a refused run keeps no state and names no field.
                Acting::Refused { .. } => (
                    runs::trigger(&event.change, &event.kind, &[], None, event.omitted),
                    Value::Null,
                ),
            };
            let run = RecordRun {
                flow,
                change: &event.change,
                depth,
                trigger,
                record,
            };
            self.runs
                .start(tx, &run_limits, &acting, run)
                .await
                .map_err(transient)?;
        }
        Ok(Outcome::Started(matched.len()))
    }

    async fn handle_one(&self, message: &WorkMessage) -> Result<(), WorkFailure> {
        let outcome = self.start(message).await?;
        tracing::debug!(outcome = outcome.label(), subject = %message.subject, "record event");
        self.outcomes
            .add(1, &[opentelemetry::KeyValue::new("outcome", outcome.label())]);
        Ok(())
    }

    /// The tenant a dead letter is filed under: only one the message names consistently and that
    /// exists.
    async fn file(&self, letter: &DeadLetter) -> Result<(), String> {
        let scope = match received(&letter.message) {
            Some((tenant, _)) => scope_of(&self.db, &self.tenants, tenant).await?,
            None => None,
        };
        file_dead_letter(&self.db, scope, letter).await
    }
}

/// The span of one delivery: a root of its own, stamped with the delivery's tenant once the
/// message names it consistently and it exists (kn-dev spec p5/17 C5).
pub const DELIVERY_SPAN: &str = "kn.flow.record-delivery";

impl WorkHandler for FlowRecords {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        let span = tracing::info_span!(parent: None, DELIVERY_SPAN, stream_seq = message.stream_seq);
        Box::pin(tracing::Instrument::instrument(self.handle_one(message), span))
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.file(letter))
    }
}

/// The handler as the work runtime takes it.
pub fn handler(records: FlowRecords) -> Arc<dyn WorkHandler> {
    Arc::new(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(subject: &str, header: Option<&str>, body: Value) -> WorkMessage {
        WorkMessage {
            subject: subject.to_owned(),
            headers: header
                .map(|value| vec![(TENANT_ID.to_owned(), value.to_owned())])
                .unwrap_or_default(),
            payload: serde_json::to_vec(&body).unwrap_or_default().into(),
            message_id: None,
            stream_seq: 1,
            deliveries: 1,
        }
    }

    fn body(tenant: Uuid, collection: &str) -> Value {
        json!({
            "eventId": Uuid::now_v7(),
            "eventType": "record.updated",
            "tenantId": tenant,
            "userId": Uuid::nil(),
            "timestamp": "2026-11-09T10:00:00Z",
            "payload": {
                "collectionName": collection,
                "recordId": Uuid::now_v7(),
                "changeType": "UPDATED",
                "data": {"status": "open"},
                "previousData": {"status": "new"},
                "changedFields": ["status"],
                "containsMaskedFields": false,
                "ownerScoped": false,
            },
        })
    }

    /// R6: the subject, `X-Tenant-Id`, the envelope and the payload name one tenant and collection.
    #[test]
    fn subject_header_envelope_and_payload_must_agree() {
        let tenant = Uuid::now_v7();
        let other = Uuid::now_v7();
        let subject = format!("kelta.record.changed.{tenant}.invoices");
        let ok = received(&message(&subject, Some(&tenant.to_string()), body(tenant, "invoices")));
        assert!(ok.is_some_and(|(id, event)| {
            id.as_uuid() == tenant
                && event.kind == "UPDATED"
                && event.changed == ["status"]
                && event.change.writer == Some(Uuid::nil())
                && !event.change.approval
        }));
        assert!(received(&message(&subject, Some(&other.to_string()), body(tenant, "invoices"))).is_none());
        assert!(received(&message(&subject, Some(&tenant.to_string()), body(other, "invoices"))).is_none());
        assert!(received(&message(&subject, Some(&tenant.to_string()), body(tenant, "orders"))).is_none());
    }

    /// C5: an approval's change names its request in the payload.
    #[test]
    fn an_approval_request_marks_the_change() {
        let tenant = Uuid::now_v7();
        let mut approved = body(tenant, "invoices");
        approved["payload"]["approvalRequest"] = json!(Uuid::now_v7());
        let subject = format!("kelta.record.changed.{tenant}.invoices");
        let event = received(&message(&subject, Some(&tenant.to_string()), approved));
        assert!(event.is_some_and(|(_, event)| event.change.approval));
    }
}
