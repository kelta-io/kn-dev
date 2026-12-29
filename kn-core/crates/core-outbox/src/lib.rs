//! Record-change events and the emitter every core event goes through (spec p1/05 →
//! Record-change payload contract, Slim rule, Headers contract).
//!
//! An [`Emitter`] builds the `PlatformEvent` envelope, checks its size against
//! `events.max-payload-bytes` and enqueues it with [`kn_outbox::Outbox`] in the write's
//! transaction, with the trace context of the current span as headers. The tenant of a tenant
//! event (envelope, subject and `X-Tenant-Id`) always comes from the transaction (C6).
//!
//! - [`Emitter::emit_record_changed`]: the record event of one create, update or delete, called
//!   by the write pipeline (slice p1/08) after the row write. Over the limit it is stored slim
//!   (`data` and `previousData` removed, `payloadOmitted: true`); still over, the write fails.
//! - [`Emitter::emit`] / [`Emitter::emit_platform`]: any other enveloped event; over the limit,
//!   the write fails (C10). `core-events` builds `emit_config_changed` on them.
//!
//! The caller commits with [`kn_outbox::Outbox::commit`] and maps [`EmitError`] to
//! `500 INTERNAL_ERROR`.
//!
//! Every tenant event names the org node it is about (kn-dev spec p9/06 R36): the envelope's
//! `orgNodeId` and the outbox row's node, which the relay publishes as `X-Org-Node-Id` (R37). An
//! event that names a node other than the transaction's own is checked with the E1 closure probe
//! in the write's transaction (R38): a node outside its reach is [`EmitError::OutOfReach`].

use std::fmt;
use std::sync::Arc;

use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_audit::AuditQueue;
use kn_config::Live;
use kn_db::{PlatformTx, TenantId, TenantTx};
use kn_nats::headers::{TRACEPARENT, TRACESTATE};
use kn_nats::{EventContext, PlatformEvent, event_types, payload_limit};
use kn_outbox::{EventScope, Headers, Outbox, OutboxError, OutboxMessage, PartitionKey, PendingReceipt, Subject};
use serde::Serialize;
use serde_json::{Map, Value};
use uuid::Uuid;

/// A record as the write pipeline holds it: field name to JSON value.
pub type Record = Map<String, Value>;

/// The field a write always changes; never listed in `changedFields` (R6).
pub const UPDATED_AT: &str = "updatedAt";

/// Why an event was not enqueued. The write fails with `500 INTERNAL_ERROR` and rolls back.
#[derive(Debug, thiserror::Error)]
pub enum EmitError {
    /// The event body is larger than the limit (a record event: even when slim).
    #[error("{event_type} event is {bytes} bytes, over the {limit}-byte limit (events.max-payload-bytes)")]
    TooLarge {
        /// The envelope's `eventType`.
        event_type: String,
        /// The serialized body's size.
        bytes: usize,
        /// The limit it broke.
        limit: usize,
    },
    /// The payload did not serialize.
    #[error("serialize the event: {0}")]
    Json(#[from] serde_json::Error),
    /// The subject, a header or the insert was refused.
    #[error(transparent)]
    Outbox(#[from] OutboxError),
    /// The event names an org node outside the write transaction's reach (kn-dev spec p9/06 R38):
    /// a defect of the emitting code, never the caller's.
    #[error("the {event_type} event names org node {node}, outside the transaction's reach")]
    OutOfReach {
        /// The envelope's `eventType`.
        event_type: String,
        /// The node it named.
        node: Uuid,
    },
    /// The reach probe or the writer's context read failed.
    #[error("read the event's org context: {0}")]
    Db(#[from] sqlx::Error),
}

/// `kelta.record.changed.<tenantId>.<collectionName>`: the record event's subject (internal,
/// name kept; Event families contract).
pub fn record_subject(tenant: TenantId, collection: &str) -> Result<Subject, OutboxError> {
    Subject::new(format!("kelta.record.changed.{tenant}.{collection}"))
}

/// The partition key of a record and of the config event its write emits: (tenant,
/// collection, recordId). Writes to one record are relayed in commit order.
pub fn record_key(tenant: TenantId, collection: &str, record_id: Uuid) -> PartitionKey {
    PartitionKey::new([tenant.to_string(), collection.to_owned(), record_id.to_string()])
}

/// `changeType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeType {
    /// `record.created`.
    Created,
    /// `record.updated`.
    Updated,
    /// `record.deleted`.
    Deleted,
}

impl ChangeType {
    /// The envelope's `eventType`.
    pub fn event_type(self) -> &'static str {
        match self {
            Self::Created => event_types::RECORD_CREATED,
            Self::Updated => event_types::RECORD_UPDATED,
            Self::Deleted => event_types::RECORD_DELETED,
        }
    }
}

/// The record-change payload (`kn-protocol/schemas/events/record-changed.v1.schema.json`). The
/// fields serialize in contract order; `data` and `previousData` are absent and
/// `payloadOmitted` is `true` only in a slim event.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordChanged {
    /// The collection's `name`.
    pub collection_name: String,
    /// The record.
    pub record_id: Uuid,
    /// Created, updated or deleted.
    pub change_type: ChangeType,
    /// The record after a create or update, before a delete; `None` when slim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Record>,
    /// `Some(Some(before))` on an update, `Some(None)` (`null`) otherwise; `None` when slim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_data: Option<Option<Record>>,
    /// The written fields whose value changed, never `updatedAt`; empty unless updated.
    pub changed_fields: Vec<String>,
    /// The collection has a field with masking configured.
    pub contains_masked_fields: bool,
    /// The collection is owner-scoped.
    pub owner_scoped: bool,
    /// The flow run whose record tool wrote (kn-dev spec p3/06 C11); kept in a slim event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_run: Option<Uuid>,
    /// The approval request whose outcome wrote (kn-dev spec p3/11 C10); kept in a slim event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_request: Option<Uuid>,
    /// The bulk record job whose row wrote (kn-dev spec p6/09 C19); kept in a slim event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_job: Option<Uuid>,
    /// The module install's service principal the writing user acted through (kn-dev spec p5/01
    /// C17): the envelope's `userId` stays the user; kept in a slim event. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Uuid>,
    /// The writer's bound assignment at the write's node (kn-dev spec p9/06 R11), checked alive in
    /// the write's transaction; `null` for a system writer or one with none live there.
    pub actor_org_assignment: Option<Uuid>,
    /// When the write's transaction saw that assignment alive (R2's check, the database clock),
    /// RFC 3339 UTC; `null` exactly when `actor_org_assignment` is.
    pub actor_bound_at: Option<String>,
    /// The record's node before the write, only when the write moved it (R36).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_org_node_id: Option<Uuid>,
    /// `true` when `data` and `previousData` were removed for size.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub payload_omitted: bool,
}

impl RecordChanged {
    /// The slim form: `data` and `previousData` removed, `payloadOmitted: true` (R10).
    #[must_use]
    pub fn slim(self) -> Self {
        Self {
            data: None,
            previous_data: None,
            payload_omitted: true,
            ..self
        }
    }
}

/// What a write did to one record. The records are full rows; server-only fields are removed
/// here.
#[derive(Clone, Copy, Debug)]
pub enum RecordChange<'a> {
    /// The created record.
    Created {
        /// The record as stored.
        record: &'a Record,
    },
    /// An update that changed a row (an update that changed none emits nothing, R8).
    Updated {
        /// The record before the write.
        before: &'a Record,
        /// The record after the write and its hooks.
        after: &'a Record,
        /// The fields the request wrote.
        written: &'a [String],
    },
    /// A delete that removed a row.
    Deleted {
        /// The record before the delete.
        before: &'a Record,
    },
}

/// One record write, as the write pipeline describes it.
#[derive(Clone, Copy, Debug)]
pub struct RecordWrite<'a> {
    /// The collection's `name` (the subject's last token).
    pub collection: &'a str,
    /// The record.
    pub record_id: Uuid,
    /// What happened.
    pub change: RecordChange<'a>,
    /// Fields whose values leave no write, the server-only and the encrypted (R5–R7, spec p2/21
    /// C6); their values are left out of `data` and `previousData`.
    pub withheld: &'a [String],
    /// The protected fields an update supplied. `changedFields` names each, and no value is
    /// compared, so an update is no equality oracle (spec p2/21 R7).
    pub written_protected: &'a [String],
    /// The collection has a field with masking configured (R9).
    pub contains_masked_fields: bool,
    /// The collection is owner-scoped (R9).
    pub owner_scoped: bool,
    /// The flow run whose record tool wrote (kn-dev spec p3/06 C11).
    pub flow_run: Option<Uuid>,
    /// The approval request whose outcome wrote (kn-dev spec p3/11 C10).
    pub approval_request: Option<Uuid>,
    /// The bulk record job whose row wrote (kn-dev spec p6/09 C19).
    pub bulk_job: Option<Uuid>,
    /// The service principal the writing user acted through (kn-dev spec p5/01 C17).
    pub via: Option<Uuid>,
    /// The record's node (kn-dev spec p9/06 R36): after a create or an update, the one it had
    /// before a delete. `None`: a record the tree does not place, the tenant's root.
    pub org_node: Option<Uuid>,
    /// The record's node before an update that moved it; `None` when it did not move.
    pub previous_org_node: Option<Uuid>,
}

impl RecordWrite<'_> {
    /// The change's `changeType`.
    pub fn payload_change_type(&self) -> ChangeType {
        match self.change {
            RecordChange::Created { .. } => ChangeType::Created,
            RecordChange::Updated { .. } => ChangeType::Updated,
            RecordChange::Deleted { .. } => ChangeType::Deleted,
        }
    }

    /// The full (not slim) payload.
    pub fn payload(&self) -> RecordChanged {
        let strip = |record: &Record| -> Record {
            record
                .iter()
                .filter(|(field, _)| !self.withheld.contains(field))
                .map(|(field, value)| (field.clone(), value.clone()))
                .collect()
        };
        let (change_type, data, previous_data, changed_fields) = match self.change {
            RecordChange::Created { record } => (ChangeType::Created, strip(record), None, Vec::new()),
            RecordChange::Updated { before, after, written } => (
                ChangeType::Updated,
                strip(after),
                Some(strip(before)),
                changed_fields(before, after, written)
                    .into_iter()
                    .chain(self.written_protected.iter().cloned())
                    .collect(),
            ),
            RecordChange::Deleted { before } => (ChangeType::Deleted, strip(before), None, Vec::new()),
        };
        RecordChanged {
            collection_name: self.collection.to_owned(),
            record_id: self.record_id,
            change_type,
            data: Some(data),
            previous_data: Some(previous_data),
            changed_fields,
            contains_masked_fields: self.contains_masked_fields,
            owner_scoped: self.owner_scoped,
            flow_run: self.flow_run,
            approval_request: self.approval_request,
            bulk_job: self.bulk_job,
            via: self.via,
            actor_org_assignment: None,
            actor_bound_at: None,
            previous_org_node_id: self.previous_org_node.filter(|before| Some(*before) != self.org_node),
            payload_omitted: false,
        }
    }

    /// The record event of this write for `tenant`, with a new `eventId`, at the record's node,
    /// written by `writer` (its assignment and when it was seen alive, R11).
    pub fn event(
        &self,
        tenant: TenantId,
        context: &EventContext,
        writer: Option<WriterBinding>,
    ) -> PlatformEvent<RecordChanged> {
        let mut payload = self.payload();
        if let Some(writer) = writer {
            payload.actor_org_assignment = Some(writer.assignment);
            payload.actor_bound_at = Some(writer.bound_at.to_string());
        }
        let context = EventContext {
            org_node: Some(self.org_node.unwrap_or_else(|| tenant.as_uuid())),
            ..context.clone()
        };
        PlatformEvent::new(
            payload.change_type.event_type(),
            Some(tenant.as_uuid()),
            &context,
            payload,
        )
    }
}

/// The writer's binding a record event carries (kn-dev spec p9/06 R11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriterBinding {
    /// The writer's bound assignment at the write transaction's node.
    pub assignment: Uuid,
    /// When the write's transaction saw it alive (the database clock after R3's check).
    pub bound_at: Timestamp,
}

/// Reads a writer's binding in the write's transaction (kn-dev spec p9/06 R2, R11): core's org
/// tree (`core_org_tree::hop::Writers`) implements it; the emitter knows no tree table but the
/// closure.
pub trait WriterBindings: Send + Sync {
    /// `user`'s assignment at `tx`'s node, checked alive with R3's check and stamped with the
    /// database clock; `None` when the user holds none there or it has ended.
    fn binding<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        user: Uuid,
    ) -> BoxFuture<'a, Result<Option<WriterBinding>, sqlx::Error>>;
}

/// E1 (kn-dev spec p9/03 R7): one probe of the closure's primary key.
const PROBE: &str = "SELECT EXISTS (SELECT 1 FROM public.org_node_closure c \
                     WHERE c.tenant_id = $1 AND c.ancestor_id = $2 AND c.descendant_id = $3)";

/// R38: whether `node` is in `tx`'s reach. The transaction's own node always is.
async fn in_reach(tx: &mut TenantTx<'_>, node: Uuid) -> Result<bool, sqlx::Error> {
    if node == tx.node() {
        return Ok(true);
    }
    sqlx::query_scalar(PROBE)
        .bind(tx.tenant().as_uuid())
        .bind(tx.node())
        .bind(node)
        .fetch_one(tx.conn())
        .await
}

/// The written fields whose value differs between `before` and `after`, in written order,
/// without `updatedAt` (R6).
fn changed_fields(before: &Record, after: &Record, written: &[String]) -> Vec<String> {
    written
        .iter()
        .filter(|field| field.as_str() != UPDATED_AT && before.get(*field) != after.get(*field))
        .cloned()
        .collect()
}

/// An enveloped event before its envelope: where it goes and what it says.
#[derive(Clone, Debug)]
pub struct Event<T> {
    /// The subject (for a tenant event, built from the transaction's tenant).
    pub subject: Subject,
    /// The partition key.
    pub key: PartitionKey,
    /// The envelope's `eventType` (the `event-types` catalog).
    pub event_type: &'static str,
    /// The org node the event is about (kn-dev spec p9/06 R36), checked in the write's reach
    /// (R38). `None`: the tenant's root, for an event about the whole tenant (`ConfigChanged`, an
    /// authorization revision), which any binding may emit.
    pub org_node: Option<Uuid>,
    /// The payload.
    pub payload: T,
}

type ServerMaxPayload = Arc<dyn Fn() -> Option<usize> + Send + Sync>;

/// Builds, size-checks and enqueues events. Cloning is cheap.
#[derive(Clone)]
pub struct Emitter {
    outbox: Outbox,
    audit: Option<AuditQueue>,
    writers: Option<Arc<dyn WriterBindings>>,
    server_max_payload: ServerMaxPayload,
    max_payload_setting: Live<u64>,
}

impl fmt::Debug for Emitter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Emitter")
            .field("outbox", &self.outbox)
            .field("limit", &self.limit())
            .finish_non_exhaustive()
    }
}

impl Emitter {
    /// An emitter on `outbox`. `server_max_payload` reads the NATS server's `max_payload`
    /// (`Nats::server_max_payload`), `None` until the process has connected once.
    pub fn new(outbox: Outbox, server_max_payload: impl Fn() -> Option<usize> + Send + Sync + 'static) -> Self {
        Self {
            outbox,
            audit: None,
            writers: None,
            server_max_payload: Arc::new(server_max_payload),
            max_payload_setting: Live::fixed(0),
        }
    }

    /// The same emitter with core's audit queue (spec p2/11). Without one, an audited write fails:
    /// an action never commits without its audit event.
    #[must_use]
    pub fn with_audit(self, audit: AuditQueue) -> Self {
        Self {
            audit: Some(audit),
            ..self
        }
    }

    /// The same emitter reading each record writer's binding through `writers` (kn-dev spec p9/06
    /// R11). Without it a record event carries `actorOrgAssignment: null`.
    #[must_use]
    pub fn with_writer_bindings(self, writers: Arc<dyn WriterBindings>) -> Self {
        Self {
            writers: Some(writers),
            ..self
        }
    }

    /// The audit queue.
    pub fn audit(&self) -> Option<&AuditQueue> {
        self.audit.as_ref()
    }

    /// The same emitter with `events.max-payload-bytes` (default `0`: the server's
    /// `max_payload` minus 65 536 bytes), read at every emit: core passes the live setting
    /// (spec p1/04).
    #[must_use]
    pub fn with_max_payload_setting(self, bytes: impl Into<Live<u64>>) -> Self {
        Self {
            max_payload_setting: bytes.into(),
            ..self
        }
    }

    /// The outbox, to commit with.
    pub fn outbox(&self) -> &Outbox {
        &self.outbox
    }

    /// The largest body an event may have now (Slim rule, Q23).
    pub fn limit(&self) -> usize {
        payload_limit(self.max_payload_setting.get(), (self.server_max_payload)())
    }

    /// Enqueues the record event of `write` in `tx`, the write's own transaction, after the row
    /// write. The tenant comes from `tx` (C6); `context` names the request and the acting
    /// principal (C7, C8). Over the limit the event is stored slim; still over, it fails (C10).
    pub async fn emit_record_changed(
        &self,
        tx: &mut TenantTx<'_>,
        context: &EventContext,
        write: RecordWrite<'_>,
    ) -> Result<PendingReceipt, EmitError> {
        let tenant = tx.tenant();
        // R38: the written row's node, checked in the write's reach (its RLS check already kept
        // the row there). A record the tree does not place names the root unprobed, as an event
        // about the whole tenant does.
        if let Some(node) = write.org_node
            && !in_reach(tx, node).await?
        {
            return Err(EmitError::OutOfReach {
                event_type: write.payload_change_type().event_type().to_owned(),
                node,
            });
        }
        let writer = match (&self.writers, context.user_id) {
            (Some(writers), Some(user)) => writers.binding(tx, user).await?,
            _ => None,
        };
        let event = write.event(tenant, context, writer);
        let limit = self.limit();
        let mut body = event.to_bytes()?;
        if body.len() > limit {
            let slim = PlatformEvent {
                payload: event.payload.clone().slim(),
                ..event.clone()
            };
            body = slim.to_bytes()?;
            check_size(&event.event_type, body.len(), limit)?;
        }
        let msg = OutboxMessage::new(
            record_subject(tenant, write.collection)?,
            body,
            record_key(tenant, write.collection, write.record_id),
        )
        .with_id(event.event_id)
        .with_headers(trace_headers()?)
        .with_org_node(event.org_node_id);
        Ok(self.outbox.enqueue(tx, msg).await?)
    }

    /// Enqueues a tenant event of `tx`'s tenant at the event's node, checked in `tx`'s reach
    /// (R38). Over the limit it fails (C10).
    pub async fn emit<T: Serialize>(
        &self,
        tx: &mut TenantTx<'_>,
        context: &EventContext,
        event: Event<T>,
    ) -> Result<PendingReceipt, EmitError> {
        if let Some(node) = event.org_node
            && !in_reach(tx, node).await?
        {
            return Err(EmitError::OutOfReach {
                event_type: event.event_type.to_owned(),
                node,
            });
        }
        let msg = self.message(Some(tx.tenant()), context, event)?;
        Ok(self.outbox.enqueue(tx, msg).await?)
    }

    /// Enqueues an event from a platform transaction: a tenant event of `scope`'s tenant or a
    /// platform event (`tenantId` `null`; C27). Over the limit it fails (C10). A platform
    /// transaction reads no tenant's tree, so the node is not probed: platform writers are
    /// platform infrastructure (kn-dev spec p9/06 R38 binds the tenant transactions).
    pub async fn emit_platform<T: Serialize>(
        &self,
        tx: &mut PlatformTx<'_>,
        scope: EventScope,
        context: &EventContext,
        event: Event<T>,
    ) -> Result<PendingReceipt, EmitError> {
        let tenant = match scope {
            EventScope::Tenant(tenant) => Some(tenant),
            EventScope::Platform => None,
        };
        let msg = self.message(tenant, context, event)?;
        Ok(self.outbox.enqueue_platform(tx, scope, msg).await?)
    }

    /// [`Emitter::emit_platform`] of many events of `tenant`, in order, in a few statements. One
    /// event over the limit fails them all (C10).
    pub async fn emit_platform_all<T: Serialize>(
        &self,
        tx: &mut PlatformTx<'_>,
        tenant: TenantId,
        context: &EventContext,
        events: Vec<Event<T>>,
    ) -> Result<Vec<PendingReceipt>, EmitError> {
        let msgs = events
            .into_iter()
            .map(|event| self.message(Some(tenant), context, event))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.outbox.enqueue_platform_all(tx, tenant, msgs).await?)
    }

    fn message<T: Serialize>(
        &self,
        tenant: Option<TenantId>,
        context: &EventContext,
        event: Event<T>,
    ) -> Result<OutboxMessage, EmitError> {
        let context = EventContext {
            org_node: event.org_node,
            ..context.clone()
        };
        let envelope = PlatformEvent::new(event.event_type, tenant.map(|t| t.as_uuid()), &context, event.payload);
        let body = envelope.to_bytes()?;
        check_size(event.event_type, body.len(), self.limit())?;
        Ok(OutboxMessage::new(event.subject, body, event.key)
            .with_id(envelope.event_id)
            .with_headers(trace_headers()?)
            .with_org_node(envelope.org_node_id))
    }
}

fn check_size(event_type: &str, bytes: usize, limit: usize) -> Result<(), EmitError> {
    if bytes > limit {
        return Err(EmitError::TooLarge {
            event_type: event_type.to_owned(),
            bytes,
            limit,
        });
    }
    Ok(())
}

/// `traceparent` and `tracestate` of the current span, when a trace is active (R11).
fn trace_headers() -> Result<Headers, OutboxError> {
    use opentelemetry::trace::TraceContextExt as _;
    use tracing_opentelemetry::OpenTelemetrySpanExt as _;

    let mut headers = Headers::new();
    let context = tracing::Span::current().context();
    let span = context.span();
    let span_context = span.span_context();
    if span_context.is_valid() {
        headers.insert(
            TRACEPARENT,
            format!(
                "00-{}-{}-{:02x}",
                span_context.trace_id(),
                span_context.span_id(),
                span_context.trace_flags().to_u8()
            ),
        )?;
        let state = span_context.trace_state().header();
        if !state.is_empty() {
            headers.insert(TRACESTATE, state)?;
        }
    }
    Ok(headers)
}

#[cfg(test)]
mod tests;
