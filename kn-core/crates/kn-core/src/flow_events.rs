//! The flow event consumer (kn-dev spec p3/09 C6): the work consumer `kn-core-flow-events` on
//! `KELTA_EVENTS`, run by `serve` as the critical task `flow event triggers`. For each event it
//! opens the event tenant's `TenantTx` and starts the runs of the tenant's active flows that name
//! the event's type ([`core_flow_runs::events::EventRuns::start`]), in one transaction, then acks.
//!
//! An event it cannot act on (malformed, no tenant the subject, `X-Tenant-Id` and envelope agree
//! on, an unknown tenant, an unknown or non-triggerable type, no flow) is acked and counted in
//! `kn.flow_events.ignored` by reason (`kn_flow_events_ignored_total{reason}`). A failure to start
//! is never acked: the work runtime retries it, then dead-letters it into `event_dead_letter`,
//! which `kn events dead` lists and replays.

use std::sync::Arc;

use core_flow_runs::RunLimits;
use core_flow_runs::events::{Event, EventRuns, Started};
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId};
use kn_nats::headers::{ORG_NODE_ID, TENANT_ID};
use kn_nats::work::{DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSubscription};
use kn_settings::Settings;
use opentelemetry::metrics::Counter;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::audit::{PRODUCER, scope_of};
use crate::audit_writer::file_dead_letter;
use crate::streams::KELTA_EVENTS;

/// The background task's label.
pub const LABEL: &str = "flow event triggers";

/// The durable consumer group.
pub const CONSUMER: &str = "kn-core-flow-events";

/// The consumer's subscription: `migrate` creates the durable at "new" (C4), so an event before
/// the first migrate starts nothing.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KELTA_EVENTS,
    consumer: CONSUMER,
    filter_subjects: &[],
    start: Start::New,
};

/// The reasons an event is acked without a run.
pub mod ignored {
    /// Not a `PlatformEvent` envelope, or its id or type disagrees with the message.
    pub const MALFORMED: &str = "malformed";
    /// The subject, `X-Tenant-Id` and the envelope do not name one tenant.
    pub const NO_TENANT: &str = "no-tenant";
    /// No such tenant.
    pub const UNKNOWN_TENANT: &str = "unknown-tenant";
    /// The event's `orgNodeId` names a node that no longer exists (kn-dev spec p9/06 R39).
    pub const NODE_DELETED: &str = "node-deleted";
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    event_id: Uuid,
    event_type: String,
    tenant_id: Option<Uuid>,
    timestamp: String,
    correlation_id: Option<String>,
    /// The node the event is about (kn-dev spec p9/06 R36).
    #[serde(default)]
    org_node_id: Option<Uuid>,
    payload: Value,
}

/// The event of `message`, and the tenant its subject, header and envelope all name.
fn received(message: &WorkMessage) -> Result<(TenantId, Event), &'static str> {
    let envelope: Envelope = serde_json::from_slice(&message.payload).map_err(|_| ignored::MALFORMED)?;
    if message.message_id.is_some_and(|id| id != envelope.event_id) {
        return Err(ignored::MALFORMED);
    }
    let (token, event_type) = message
        .subject
        .strip_prefix("kelta.event.")
        .and_then(|rest| rest.split_once('.'))
        .ok_or(ignored::MALFORMED)?;
    if event_type != envelope.event_type {
        return Err(ignored::MALFORMED);
    }
    let subject = Uuid::parse_str(token).map_err(|_| ignored::NO_TENANT)?;
    let header = message.header(TENANT_ID).and_then(|value| Uuid::parse_str(value).ok());
    if header != Some(subject) || envelope.tenant_id != Some(subject) {
        return Err(ignored::NO_TENANT);
    }
    // Kn-dev spec p9/06 R37: the relay's `X-Org-Node-Id`, when present, names the envelope's node.
    if let Some(node) = message.header(ORG_NODE_ID)
        && Uuid::parse_str(node).ok() != envelope.org_node_id
    {
        return Err(ignored::MALFORMED);
    }
    let tenant = TenantId::from_uuid(subject).map_err(|_| ignored::NO_TENANT)?;
    Ok((
        tenant,
        Event {
            id: envelope.event_id,
            event_type: envelope.event_type,
            occurred_at: envelope.timestamp,
            correlation_id: envelope.correlation_id,
            payload: envelope.payload,
            org_node: envelope.org_node_id,
        },
    ))
}

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(error.to_string())
}

/// `KELTA_EVENTS`'s work handler.
#[derive(Clone)]
pub struct FlowEvents {
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    runs: EventRuns,
    ignored: Counter<u64>,
}

impl std::fmt::Debug for FlowEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowEvents").finish_non_exhaustive()
    }
}

impl FlowEvents {
    /// The consumer of `db`'s tenants; runs start on `runs`' queue.
    pub fn new(db: Db, tenants: TenantRegistry, settings: Settings, runs: EventRuns) -> Self {
        let ignored = opentelemetry::global::meter(PRODUCER)
            .u64_counter("kn.flow_events.ignored")
            .with_description("Events on KELTA_EVENTS that started no run, by reason")
            .build();
        Self {
            db,
            tenants,
            settings,
            runs,
            ignored,
        }
    }

    fn ignore(&self, reason: &'static str) {
        self.ignored.add(1, &[opentelemetry::KeyValue::new("reason", reason)]);
    }

    /// What one message did: `Ok(Started)` is acked.
    pub(crate) async fn start(&self, message: &WorkMessage) -> Result<Started, WorkFailure> {
        let (tenant, event) = match received(message) {
            Ok(received) => received,
            Err(reason) => return Ok(Started::Ignored(reason)),
        };
        let Some(scope) = scope_of(&self.db, &self.tenants, tenant).await.map_err(transient)? else {
            return Ok(Started::Ignored(ignored::UNKNOWN_TENANT));
        };
        // Checked: the subject, the header and the envelope name one existing tenant.
        kn_telemetry::tenant::record(&tracing::Span::current(), scope.id().as_uuid());
        let limits = RunLimits::of(&self.settings, tenant).await;
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:flow_events"))
            .await
            .map_err(transient)?;
        // Kn-dev spec p9/06 R39: a node deleted since the event starts no run.
        if let Some(node) = event.org_node
            && !core_org_tree::hop::node_exists(&mut tx, node)
                .await
                .map_err(transient)?
        {
            tx.rollback().await.map_err(transient)?;
            return Ok(Started::Ignored(ignored::NODE_DELETED));
        }
        let started = self.runs.start(&mut tx, &limits, &event).await.map_err(transient)?;
        match started {
            Started::Ignored(_) | Started::Runs(0) => tx.rollback().await.map_err(transient)?,
            Started::Runs(_) => {
                tx.commit().await.map_err(transient)?;
                self.runs.queue().wake();
            }
        }
        Ok(started)
    }

    async fn handle_one(&self, message: &WorkMessage) -> Result<(), WorkFailure> {
        if let Started::Ignored(reason) = self.start(message).await? {
            tracing::debug!(reason, subject = %message.subject, "event started no run");
            self.ignore(reason);
        }
        Ok(())
    }

    /// The tenant a dead letter is filed under: only one the message names consistently and that
    /// exists.
    async fn file(&self, letter: &DeadLetter) -> Result<(), String> {
        let scope = match received(&letter.message) {
            Ok((tenant, _)) => scope_of(&self.db, &self.tenants, tenant).await?,
            Err(_) => None,
        };
        file_dead_letter(&self.db, scope, letter).await
    }
}

/// The span of one delivery: a root of its own, stamped with the delivery's tenant once the
/// message names it consistently and it exists (kn-dev spec p5/17 C5).
pub const DELIVERY_SPAN: &str = "kn.flow.event-delivery";

impl WorkHandler for FlowEvents {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        let span = tracing::info_span!(parent: None, DELIVERY_SPAN, stream_seq = message.stream_seq);
        Box::pin(tracing::Instrument::instrument(self.handle_one(message), span))
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.file(letter))
    }
}

/// The handler as the work runtime takes it.
pub fn handler(events: FlowEvents) -> Arc<dyn WorkHandler> {
    Arc::new(events)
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

    #[test]
    fn subject_header_and_envelope_must_name_one_tenant() {
        let tenant = Uuid::now_v7();
        let other = Uuid::now_v7();
        let body = |tenant: Uuid| {
            serde_json::json!({
                "eventId": Uuid::now_v7(),
                "eventType": "pat.created",
                "tenantId": tenant,
                "timestamp": "2026-11-09T10:00:00Z",
                "payload": {"details": {}},
            })
        };
        let subject = format!("kelta.event.{tenant}.pat.created");
        let ok = received(&message(&subject, Some(&tenant.to_string()), body(tenant)));
        assert!(ok.is_ok_and(|(id, event)| id.as_uuid() == tenant && event.event_type == "pat.created"));
        let header = received(&message(&subject, Some(&other.to_string()), body(tenant)));
        assert_eq!(header.err(), Some(ignored::NO_TENANT));
        let envelope = received(&message(&subject, Some(&tenant.to_string()), body(other)));
        assert_eq!(envelope.err(), Some(ignored::NO_TENANT));
        let typed = received(&message(
            &format!("kelta.event.{tenant}.pat.revoked"),
            Some(&tenant.to_string()),
            body(tenant),
        ));
        assert_eq!(typed.err(), Some(ignored::MALFORMED));
    }
}
