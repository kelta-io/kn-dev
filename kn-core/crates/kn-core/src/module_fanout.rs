//! The module fan-out (kn-dev spec p4/05 C6, C7, C9): two work consumers copy each event a
//! module subscribed to into `KN_MODULE_DELIVERIES`, one delivery per matching install.
//!
//! `kn-core-module-records` on `KELTA_RECORDS` and `kn-core-module-events` on `KELTA_EVENTS`,
//! created by `provision-streams` at "new" and run by `serve` as the critical tasks
//! [`RECORDS_LABEL`] and [`EVENTS_LABEL`]. For an event with a known tenant the handler reads, in
//! that tenant's `TenantTx`, the subscription rows that match it (its `eventType`, and for a record
//! event its `collectionName`) of installs whose `status` is `active`, and commits. For each match
//! it publishes the source message's body unchanged, with its headers plus `Kn-Delivery-Id` and
//! `Nats-Msg-Id` (both [`delivery_id`]), to `kn.module.delivery.<tenantId>.<installId>.<key>`, and
//! acks the source once every publish is acknowledged, each under the publish deadline (rule 8).
//! A match whose event's `userId` is the install's own principal is skipped (C7).
//!
//! An event with no tenant, for an unknown tenant, or that no row matches is acked and counted
//! (`kn_module_fanout_total{stream, outcome}`). A failure is never acked: the work runtime retries
//! it, then dead-letters it under the fan-out consumer's name, which `kn events dead` replays
//! (spec p4/05 D2: the delivery id as `Nats-Msg-Id` drops the repeat of a publish that was
//! acknowledged before the crash).

use std::sync::Arc;
use std::time::Duration;

use async_nats::HeaderMap;
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId};
use kn_nats::Nats;
use kn_nats::headers::TENANT_ID;
use kn_nats::streams::KELTA_RECORDS;
use kn_nats::work::{DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSubscription};
use kn_settings::Settings;
use opentelemetry::metrics::Counter;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::audit::{PRODUCER, scope_of};
use crate::audit_writer::file_dead_letter;
use crate::streams::KELTA_EVENTS;

/// The record consumer's background task.
pub const RECORDS_LABEL: &str = "module record events";

/// The catalog consumer's background task.
pub const EVENTS_LABEL: &str = "module catalog events";

/// The record consumer's durable.
pub const RECORDS_CONSUMER: &str = "kn-core-module-records";

/// The catalog consumer's durable.
pub const EVENTS_CONSUMER: &str = "kn-core-module-events";

/// `KELTA_RECORDS`' fan-out: created at "new", so no backlog is copied.
pub const RECORDS: WorkSubscription = WorkSubscription {
    stream: &KELTA_RECORDS,
    consumer: RECORDS_CONSUMER,
    filter_subjects: &["kelta.record.changed.>"],
    start: Start::New,
};

/// `KELTA_EVENTS`' fan-out: created at "new".
pub const EVENTS: WorkSubscription = WorkSubscription {
    stream: &KELTA_EVENTS,
    consumer: EVENTS_CONSUMER,
    filter_subjects: &[],
    start: Start::New,
};

/// The delivery's id header: the same on every attempt and on a replay.
pub const DELIVERY_ID: &str = "Kn-Delivery-Id";

/// JetStream's deduplication header.
pub const MESSAGE_ID: &str = "Nats-Msg-Id";

/// The publish deadline's setting, the outbox relay's (rule 8).
const PUBLISH_TIMEOUT_MS: &str = "events.outbox.relay.ack-timeout-ms";

/// The subject of an install's deliveries for subscription `key`.
pub fn delivery_subject(tenant: Uuid, install: Uuid, key: &str) -> String {
    format!("kn.module.delivery.{tenant}.{install}.{key}")
}

/// The delivery id (C6): a UUIDv5 of the event id (its namespace), the install id and the
/// subscription key, so a redelivered source event publishes the same id and the stream drops it.
pub fn delivery_id(event: Uuid, install: Uuid, key: &str) -> Uuid {
    Uuid::new_v5(&event, format!("{install}.{key}").as_bytes())
}

/// The stream an event came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `KELTA_RECORDS`: record changes.
    Records,
    /// `KELTA_EVENTS`: every other subscribable entry.
    Events,
}

impl Source {
    /// The counter's `stream` label.
    pub fn stream(self) -> &'static str {
        match self {
            Self::Records => KELTA_RECORDS.name,
            Self::Events => KELTA_EVENTS.name,
        }
    }

    /// The consumer's durable.
    pub fn consumer(self) -> &'static str {
        match self {
            Self::Records => RECORDS_CONSUMER,
            Self::Events => EVENTS_CONSUMER,
        }
    }

    /// Its subscription.
    pub fn subscription(self) -> WorkSubscription {
        match self {
            Self::Records => RECORDS,
            Self::Events => EVENTS,
        }
    }
}

/// What one event did: `kn_module_fanout_total`'s `outcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Malformed, or no tenant the subject, header and envelope agree on, or an unknown tenant.
    Ignored,
    /// No active install subscribes to it.
    NoSubscription,
    /// Every match was the install's own write (C7).
    OwnWrite,
    /// This many deliveries were published.
    Enqueued(usize),
}

impl Outcome {
    /// The counter's label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ignored => "ignored",
            Self::NoSubscription => "no_subscription",
            Self::OwnWrite => "own_write",
            Self::Enqueued(_) => "enqueued",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    event_id: Uuid,
    event_type: String,
    tenant_id: Option<Uuid>,
    user_id: Option<Uuid>,
    #[serde(default)]
    payload: Value,
}

/// One event the fan-out acts on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    /// The tenant.
    pub tenant: TenantId,
    /// The envelope's `eventId`.
    pub event_id: Uuid,
    /// Its `eventType`.
    pub event_type: String,
    /// The collection of a record event; `''` otherwise.
    pub collection: String,
    /// Its `userId`.
    pub user_id: Option<Uuid>,
}

/// The event of `message`, when its subject, `X-Tenant-Id` header and envelope name one tenant.
pub fn received(source: Source, message: &WorkMessage) -> Option<Received> {
    let envelope: Envelope = serde_json::from_slice(&message.payload).ok()?;
    if message.message_id.is_some_and(|id| id != envelope.event_id) {
        return None;
    }
    let (prefix, matched) = match source {
        Source::Records => (
            "kelta.record.changed.",
            envelope.payload.get("collectionName")?.as_str()?,
        ),
        Source::Events => ("kelta.event.", envelope.event_type.as_str()),
    };
    let (token, last) = message.subject.strip_prefix(prefix)?.split_once('.')?;
    if last != matched {
        return None;
    }
    let subject = Uuid::parse_str(token).ok()?;
    let header = message.header(TENANT_ID).and_then(|value| Uuid::parse_str(value).ok());
    if header != Some(subject) || envelope.tenant_id != Some(subject) {
        return None;
    }
    let collection = match source {
        Source::Records => matched.to_owned(),
        Source::Events => String::new(),
    };
    Some(Received {
        tenant: TenantId::from_uuid(subject).ok()?,
        event_id: envelope.event_id,
        event_type: envelope.event_type,
        collection,
        user_id: envelope.user_id,
    })
}

/// The installs a delivery goes to: `(install, subscription key, principal)`.
const MATCHES: &str = "SELECT DISTINCT s.tenant_module_id, s.key, m.principal_id FROM tenant_module_subscription s \
     JOIN tenant_module m ON m.tenant_id = s.tenant_id AND m.id = s.tenant_module_id \
     WHERE s.tenant_id = $1 AND s.event_type = $2 AND s.collection = $3 AND m.status = 'active' \
     ORDER BY 1, 2";

/// The deliveries of one event: subject, delivery id.
type Planned = Vec<(String, Uuid)>;

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(error.to_string())
}

/// One stream's fan-out handler.
#[derive(Clone)]
pub struct ModuleFanout {
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    nats: Nats,
    source: Source,
    outcomes: Counter<u64>,
}

impl std::fmt::Debug for ModuleFanout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleFanout")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl ModuleFanout {
    /// The fan-out of `source`, publishing on `nats`.
    pub fn new(db: Db, tenants: TenantRegistry, settings: Settings, nats: Nats, source: Source) -> Self {
        let outcomes = opentelemetry::global::meter(PRODUCER)
            .u64_counter("kn.module.fanout")
            .with_description("Events the module fan-out read, by stream and outcome")
            .build();
        Self {
            db,
            tenants,
            settings,
            nats,
            source,
            outcomes,
        }
    }

    /// The deliveries `event` makes, read in the tenant's transaction; `None` for an unknown tenant.
    async fn planned(&self, event: &Received) -> Result<Option<(Planned, usize)>, WorkFailure> {
        let Some(scope) = scope_of(&self.db, &self.tenants, event.tenant)
            .await
            .map_err(transient)?
        else {
            return Ok(None);
        };
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:module_fanout"))
            .await
            .map_err(transient)?;
        let rows: Vec<(Uuid, String, Uuid)> = sqlx::query_as(MATCHES)
            .bind(event.tenant.as_uuid())
            .bind(&event.event_type)
            .bind(&event.collection)
            .fetch_all(tx.conn())
            .await
            .map_err(transient)?;
        tx.commit().await.map_err(transient)?;
        let matched = rows.len();
        let planned = rows
            .into_iter()
            .filter(|(_, _, principal)| event.user_id != Some(*principal))
            .map(|(install, key, _)| {
                (
                    delivery_subject(event.tenant.as_uuid(), install, &key),
                    delivery_id(event.event_id, install, &key),
                )
            })
            .collect();
        Ok(Some((planned, matched)))
    }

    /// Publishes one delivery and waits for the stream's acknowledgement, under the deadline.
    async fn publish(&self, message: &WorkMessage, subject: String, id: Uuid) -> Result<(), WorkFailure> {
        let mut headers = HeaderMap::new();
        for (name, value) in &message.headers {
            if !name.eq_ignore_ascii_case(MESSAGE_ID) && !name.eq_ignore_ascii_case(DELIVERY_ID) {
                headers.append(name.as_str(), value.as_str());
            }
        }
        let id = id.to_string();
        headers.insert(DELIVERY_ID, id.as_str());
        headers.insert(MESSAGE_ID, id.as_str());
        let deadline = Duration::from_millis(self.settings.platform().u64_or(PUBLISH_TIMEOUT_MS, 5000).max(100));
        let sent = async {
            let ack = self
                .nats
                .jetstream()
                .publish_with_headers(subject, headers, message.payload.clone())
                .await
                .map_err(transient)?;
            ack.await.map(drop).map_err(transient)
        };
        tokio::time::timeout(deadline, sent)
            .await
            .map_err(|_| transient("the delivery stream did not acknowledge in time"))?
    }

    /// What one message did: `Ok` is acked.
    pub async fn fan_out(&self, message: &WorkMessage) -> Result<Outcome, WorkFailure> {
        let Some(event) = received(self.source, message) else {
            return Ok(Outcome::Ignored);
        };
        let Some((planned, matched)) = self.planned(&event).await? else {
            return Ok(Outcome::Ignored);
        };
        if matched == 0 {
            return Ok(Outcome::NoSubscription);
        }
        if planned.is_empty() {
            return Ok(Outcome::OwnWrite);
        }
        let count = planned.len();
        for (subject, id) in planned {
            self.publish(message, subject, id).await?;
        }
        Ok(Outcome::Enqueued(count))
    }

    async fn handle_one(&self, message: &WorkMessage) -> Result<(), WorkFailure> {
        let outcome = self.fan_out(message).await?;
        tracing::debug!(outcome = outcome.label(), subject = %message.subject, "module fan-out");
        self.outcomes.add(
            1,
            &[
                opentelemetry::KeyValue::new("stream", self.source.stream()),
                opentelemetry::KeyValue::new("outcome", outcome.label()),
            ],
        );
        Ok(())
    }

    /// The tenant a dead letter is filed under: only one the message names consistently and that
    /// exists.
    async fn file(&self, letter: &DeadLetter) -> Result<(), String> {
        let scope = match received(self.source, &letter.message) {
            Some(event) => scope_of(&self.db, &self.tenants, event.tenant).await?,
            None => None,
        };
        file_dead_letter(&self.db, scope, letter).await
    }
}

impl WorkHandler for ModuleFanout {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        Box::pin(self.handle_one(message))
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.file(letter))
    }
}

/// The handler as the work runtime takes it.
pub fn handler(fanout: ModuleFanout) -> Arc<dyn WorkHandler> {
    Arc::new(fanout)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn message(subject: &str, header: Option<&str>, body: Value) -> WorkMessage {
        WorkMessage {
            subject: subject.to_owned(),
            headers: header
                .map(|h| vec![(TENANT_ID.to_owned(), h.to_owned())])
                .unwrap_or_default(),
            payload: serde_json::to_vec(&body).unwrap().into(),
            message_id: None,
            stream_seq: 1,
            deliveries: 1,
        }
    }

    /// C6: the delivery id is stable for one event, install and key, and differs on each.
    #[test]
    fn the_delivery_id_is_stable_across_redelivery() {
        let (event, install) = (Uuid::now_v7(), Uuid::now_v7());
        let id = delivery_id(event, install, "orders");
        assert_eq!(id, delivery_id(event, install, "orders"));
        assert_eq!(id.get_version_num(), 5);
        assert_ne!(id, delivery_id(event, install, "other"));
        assert_ne!(id, delivery_id(event, Uuid::now_v7(), "orders"));
        assert_ne!(id, delivery_id(Uuid::now_v7(), install, "orders"));
        let tenant = Uuid::now_v7();
        assert_eq!(
            delivery_subject(tenant, install, "orders"),
            format!("kn.module.delivery.{tenant}.{install}.orders")
        );
    }

    /// C6: a record event names its collection; a catalog event its type; each names one tenant.
    #[test]
    fn an_event_names_one_tenant() {
        let tenant = Uuid::now_v7();
        let t = tenant.to_string();
        let record = json!({"eventId": Uuid::now_v7(), "eventType": "record.created", "tenantId": tenant,
            "userId": null, "timestamp": "2026-11-12T10:00:00Z", "payload": {"collectionName": "orders"}});
        let found = received(
            Source::Records,
            &message(&format!("kelta.record.changed.{t}.orders"), Some(&t), record.clone()),
        )
        .unwrap();
        assert_eq!(
            (found.event_type.as_str(), found.collection.as_str()),
            ("record.created", "orders")
        );
        assert!(
            received(
                Source::Records,
                &message(&format!("kelta.record.changed.{t}.other"), Some(&t), record.clone())
            )
            .is_none()
        );
        assert!(
            received(
                Source::Records,
                &message(&format!("kelta.record.changed.{t}.orders"), None, record)
            )
            .is_none()
        );
        let event = json!({"eventId": Uuid::now_v7(), "eventType": "acc-billing.paid", "tenantId": tenant,
            "timestamp": "2026-11-12T10:00:00Z", "payload": {}});
        let found = received(
            Source::Events,
            &message(&format!("kelta.event.{t}.acc-billing.paid"), Some(&t), event.clone()),
        )
        .unwrap();
        assert_eq!(found.collection, "");
        assert!(
            received(
                Source::Events,
                &message(&format!("kelta.event.{t}.acc-billing.other"), Some(&t), event)
            )
            .is_none()
        );
    }
}
