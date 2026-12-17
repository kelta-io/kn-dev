//! Cleanup on record delete (kn-dev spec p6/04 C11): the durable `kn-files-record-deletes` on
//! `KELTA_RECORDS`. A `DELETED` change moves every row of its parent to `DELETING` with their
//! audit events in one `TenantTx` of the event's tenant, and the message is acked after that
//! commit. The rows whose upload link has already expired are finished right after the handler
//! (object, then row); anything left is the sweep's (C12). Every other change is acked with no
//! database work. A redelivered event finds no row to change.
//!
//! An offboarding's erasure (kn-dev spec p9/12 R47): the durable also takes
//! `kelta.record.erased.>`, a `records.erased` event naming 1 to 500 purged records of one
//! collection. Each id is treated as a `DELETED` change of that record, all in one `TenantTx`.
//! It never takes `kelta.record.purged.>`: a purged record's attachments are held for the
//! export (R36) until its erasure.
//!
//! A message whose subject, `Kn-Tenant-Id` header and envelope do not name one tenant is acked
//! unread: it can never succeed. After the last delivery the message is dropped with a warning
//! (kn-files keeps no dead-letter table): the sweep's parent check (C12 step 1) is the backstop.
use crate::attachments::Reason;
use crate::ops::{FINISH_NOW, Files};
use futures::future::BoxFuture;
use kn_config::Live;
use kn_db::TenantId;
use kn_nats::headers::TENANT_ID;
use kn_nats::streams::KELTA_RECORDS;
use kn_nats::work::{
    Backoff, DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSettings,
    WorkSubscription,
};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// The background task's label.
pub const LABEL: &str = "record delete cleanup";
/// The durable consumer group.
pub const CONSUMER: &str = "kn-files-record-deletes";
/// The record changes.
const CHANGED: &str = "kelta.record.changed.>";
/// An offboarding's erased records (kn-dev spec p9/12 R47).
const ERASED: &str = "kelta.record.erased.>";
/// The most ids one `records.erased` names (kn-dev spec p9/12 R54).
pub const MAX_ERASED_IDS: usize = 500;
/// The event type of an erasure.
const ERASED_TYPE: &str = "records.erased";
/// Deliveries before the message is dropped.
pub const MAX_DELIVER: u32 = 10;

/// The subscription: `migrate` creates the durable at the stream's end.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KELTA_RECORDS,
    consumer: CONSUMER,
    filter_subjects: &[CHANGED, ERASED],
    start: Start::New,
};

/// The redelivery delays, `[1, 5, 30, 120, 600]` s; a later attempt waits the last one.
pub fn backoff() -> Backoff {
    Backoff::new(
        [1, 5, 30, 120, 600]
            .into_iter()
            .map(Duration::from_secs)
            .collect(),
    )
}

/// The consumer's knobs: ack wait 30 s, max deliver 10.
pub fn settings() -> WorkSettings {
    WorkSettings {
        ack_wait: Duration::from_secs(30),
        handler_timeout: Duration::from_secs(25),
        max_deliver: MAX_DELIVER,
        nak_delay: Duration::from_secs(1),
        concurrency: 8,
        max_ack_pending: None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<P> {
    event_id: Uuid,
    #[serde(default)]
    event_type: Option<String>,
    tenant_id: Option<Uuid>,
    payload: P,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    collection_name: String,
    record_id: Uuid,
    change_type: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ErasedPayload {
    collection: String,
    ids: Vec<Uuid>,
    /// An offboarding's event names it; an erasure's (kn-dev spec p10/08 R15) does not.
    #[serde(default)]
    offboarding: Option<Uuid>,
    /// Whether the attachments go (p10/08 R15); absent means they do.
    #[serde(default)]
    attachments: Option<bool>,
}

/// A record delete: the tenant, collection and record its subject, header and envelope all name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deleted {
    /// The tenant.
    pub tenant: TenantId,
    /// The collection.
    pub collection: String,
    /// The record id.
    pub record: String,
}

/// An offboarding's erasure: the tenant, collection and records whose attachments go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Erased {
    /// The tenant.
    pub tenant: TenantId,
    /// The collection.
    pub collection: String,
    /// The record ids, 1 to [`MAX_ERASED_IDS`].
    pub records: Vec<String>,
    /// The offboarding that erased them, for an offboarding's event.
    pub offboarding: Option<Uuid>,
    /// Whether their attachments go (kn-dev spec p10/08 R15): `false` leaves them in place.
    pub attachments: bool,
}

/// What a message is: a delete, an erasure, another change, or one that names no tenant
/// consistently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// A `DELETED` change.
    Deleted(Deleted),
    /// A `records.erased` event (kn-dev spec p9/12 R47).
    Erased(Erased),
    /// `CREATED` or `UPDATED`.
    Other,
    /// Unreadable or inconsistent.
    Malformed,
}

/// Reads `message` (as core's flow record consumer does).
pub fn received(message: &WorkMessage) -> Received {
    let parsed = if let Some(rest) = message.subject.strip_prefix("kelta.record.changed.") {
        changed(message, rest)
    } else if let Some(rest) = message.subject.strip_prefix("kelta.record.erased.") {
        erased(message, rest)
    } else {
        None
    };
    parsed.unwrap_or(Received::Malformed)
}

/// The tenant and collection of a subject's rest, when its tenant token, the `Kn-Tenant-Id`
/// header, the envelope's `tenantId` and its message id all agree.
fn checked<'a, P>(
    message: &WorkMessage,
    rest: &'a str,
    envelope: &Envelope<P>,
) -> Option<(TenantId, &'a str)> {
    if message.message_id.is_some_and(|id| id != envelope.event_id) {
        return None;
    }
    let (token, collection) = rest.split_once('.')?;
    let subject = Uuid::parse_str(token).ok()?;
    let header = message
        .header(TENANT_ID)
        .and_then(|value| Uuid::parse_str(value).ok());
    if header != Some(subject) || envelope.tenant_id != Some(subject) {
        return None;
    }
    Some((TenantId::from_uuid(subject).ok()?, collection))
}

fn changed(message: &WorkMessage, rest: &str) -> Option<Received> {
    let envelope = serde_json::from_slice::<Envelope<Payload>>(&message.payload).ok()?;
    let (tenant, collection) = checked(message, rest, &envelope)?;
    let payload = envelope.payload;
    if payload.collection_name != collection {
        return None;
    }
    match payload.change_type.as_str() {
        "DELETED" => Some(Received::Deleted(Deleted {
            tenant,
            collection: payload.collection_name,
            record: payload.record_id.to_string(),
        })),
        "CREATED" | "UPDATED" => Some(Received::Other),
        _ => None,
    }
}

fn erased(message: &WorkMessage, rest: &str) -> Option<Received> {
    let envelope = serde_json::from_slice::<Envelope<ErasedPayload>>(&message.payload).ok()?;
    let (tenant, collection) = checked(message, rest, &envelope)?;
    if envelope.event_type.as_deref() != Some(ERASED_TYPE) {
        return None;
    }
    let payload = envelope.payload;
    if payload.collection != collection
        || payload.ids.is_empty()
        || payload.ids.len() > MAX_ERASED_IDS
    {
        return None;
    }
    let mut records: Vec<String> = payload.ids.iter().map(Uuid::to_string).collect();
    records.sort();
    records.dedup();
    Some(Received::Erased(Erased {
        tenant,
        collection: payload.collection,
        records,
        offboarding: payload.offboarding,
        attachments: payload.attachments.unwrap_or(true),
    }))
}

/// The handler.
pub struct RecordDeletes {
    files: Files,
    backoff: Backoff,
}

impl RecordDeletes {
    /// A handler over `files`.
    pub fn new(files: Files) -> Self {
        Self {
            files,
            backoff: backoff(),
        }
    }

    /// Handles one message: the ids it moved to `DELETING` (empty for anything but a delete or
    /// an erasure).
    ///
    /// # Errors
    /// The database failed: the message is redelivered after the backoff.
    pub async fn handle_one(&self, message: &WorkMessage) -> Result<Vec<Uuid>, WorkFailure> {
        let (tenant, collection, records) = match received(message) {
            Received::Deleted(deleted) => {
                (deleted.tenant, deleted.collection, vec![deleted.record])
            }
            // Kn-dev spec p10/08 R15: an erasure that keeps the attachments leaves them readable
            // through the record's own access.
            Received::Erased(erased) if !erased.attachments => return Ok(Vec::new()),
            Received::Erased(erased) => (erased.tenant, erased.collection, erased.records),
            Received::Other | Received::Malformed => return Ok(Vec::new()),
        };
        // An erased record's attachments go exactly as a deleted record's (kn-dev spec p9/12
        // R47: "what a `DELETED` record event does"), so the reason is the same.
        let ids = self
            .files
            .parents_gone(tenant, &collection, &records, Reason::ParentDeleted)
            .await
            .map_err(|error| WorkFailure::Retry {
                error: error.to_string(),
                after: self
                    .backoff
                    .delay(message.deliveries)
                    .unwrap_or(Duration::from_secs(600)),
            })?;
        if !ids.is_empty() {
            let files = self.files.clone();
            let only = ids.clone();
            kn_telemetry::spawn_detached("files finish deleted parent", async move {
                let _ = files.finish(tenant, Some(&only), FINISH_NOW).await;
            });
        }
        Ok(ids)
    }
}

impl WorkHandler for RecordDeletes {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        Box::pin(async move { self.handle_one(message).await.map(drop) })
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            tracing::warn!(
                consumer = %letter.consumer,
                stream_seq = letter.message.stream_seq,
                "a record delete was not applied; the sweep's parent check will find it"
            );
            Ok(())
        })
    }
}

/// The work consumer over `handler`.
pub fn work(nats: &kn_nats::Nats, handler: Arc<dyn WorkHandler>) -> kn_nats::work::Work {
    kn_nats::work::Work::new(nats, SUBSCRIPTION, handler, Live::from(settings()))
}

struct Unused;

impl WorkHandler for Unused {
    fn handle<'a>(&'a self, _: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        Box::pin(async { Err(WorkFailure::Transient("migrate does not consume".into())) })
    }

    fn dead_letter<'a>(&'a self, _: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err("migrate does not consume".into()) })
    }
}

/// Creates the durable at the stream's end, or updates it in place (migrate).
///
/// # Errors
/// NATS failed, or the stream does not exist (core's migrate provisions it).
pub async fn durable(nats: &kn_nats::Nats) -> Result<(), kn_nats::NatsError> {
    work(nats, Arc::new(Unused)).durable().await.map(drop)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use serde_json::json;

    fn message(tenant: Uuid, header: Uuid, change: &str) -> WorkMessage {
        let event = Uuid::now_v7();
        WorkMessage {
            subject: format!("kelta.record.changed.{tenant}.cases"),
            headers: vec![(TENANT_ID.to_owned(), header.to_string())],
            payload: Bytes::from(
                serde_json::to_vec(&json!({
                    "eventId": event,
                    "tenantId": tenant,
                    "payload": {"collectionName": "cases", "recordId": Uuid::nil(), "changeType": change},
                }))
                .unwrap(),
            ),
            message_id: Some(event),
            stream_seq: 1,
            deliveries: 1,
        }
    }

    #[test]
    fn a_delete_names_its_parent_and_others_are_other() {
        let tenant = Uuid::now_v7();
        let Received::Deleted(deleted) = received(&message(tenant, tenant, "DELETED")) else {
            panic!("a delete");
        };
        assert_eq!(
            (deleted.collection.as_str(), deleted.record),
            ("cases", Uuid::nil().to_string())
        );
        assert_eq!(
            received(&message(tenant, tenant, "UPDATED")),
            Received::Other
        );
    }

    #[test]
    fn a_tenant_that_disagrees_is_malformed() {
        let tenant = Uuid::now_v7();
        assert_eq!(
            received(&message(tenant, Uuid::now_v7(), "DELETED")),
            Received::Malformed
        );
    }

    fn erased(tenant: Uuid, header: Uuid, envelope: Uuid, ids: &[Uuid]) -> WorkMessage {
        let event = Uuid::now_v7();
        WorkMessage {
            subject: format!("kelta.record.erased.{tenant}.cases"),
            headers: vec![(TENANT_ID.to_owned(), header.to_string())],
            payload: Bytes::from(
                serde_json::to_vec(&json!({
                    "eventId": event,
                    "eventType": "records.erased",
                    "tenantId": envelope,
                    "orgNodeId": tenant,
                    "occurredAt": "2026-12-13T00:00:00Z",
                    "payload": {"collection": "cases", "ids": ids, "offboarding": Uuid::nil()},
                }))
                .unwrap(),
            ),
            message_id: Some(event),
            stream_seq: 1,
            deliveries: 1,
        }
    }

    /// p9/12 R47: a well-formed erasure names its tenant, collection and each record once.
    #[test]
    fn an_erasure_names_its_records() {
        let tenant = Uuid::now_v7();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let Received::Erased(found) = received(&erased(tenant, tenant, tenant, &[b, a, b])) else {
            panic!("an erasure");
        };
        let mut expected = vec![a.to_string(), b.to_string()];
        expected.sort();
        assert_eq!(found.tenant.as_uuid(), tenant);
        assert_eq!(found.collection, "cases");
        assert_eq!(found.records, expected);
        assert_eq!(found.offboarding, Some(Uuid::nil()));
        assert!(found.attachments);
    }

    /// p9/12 R47: the subject's, the header's and the envelope's tenant must agree.
    #[test]
    fn an_erasure_whose_tenant_disagrees_is_malformed() {
        let tenant = Uuid::now_v7();
        let ids = [Uuid::now_v7()];
        assert_eq!(
            received(&erased(tenant, Uuid::now_v7(), tenant, &ids)),
            Received::Malformed
        );
        assert_eq!(
            received(&erased(tenant, tenant, Uuid::now_v7(), &ids)),
            Received::Malformed
        );
    }

    /// p9/12 R54: 1 to 500 ids; none or more is malformed, as is another collection or type.
    #[test]
    fn an_erasure_out_of_bounds_is_malformed() {
        let tenant = Uuid::now_v7();
        let many: Vec<Uuid> = (0..=MAX_ERASED_IDS).map(|_| Uuid::now_v7()).collect();
        assert_eq!(
            received(&erased(tenant, tenant, tenant, &many)),
            Received::Malformed
        );
        assert!(matches!(
            received(&erased(tenant, tenant, tenant, &many[..MAX_ERASED_IDS])),
            Received::Erased(found) if found.records.len() == MAX_ERASED_IDS
        ));
        assert_eq!(
            received(&erased(tenant, tenant, tenant, &[])),
            Received::Malformed
        );
        let mut elsewhere = erased(tenant, tenant, tenant, &[Uuid::now_v7()]);
        elsewhere.subject = format!("kelta.record.erased.{tenant}.notes");
        assert_eq!(received(&elsewhere), Received::Malformed);
        let mut purged = erased(tenant, tenant, tenant, &[Uuid::now_v7()]);
        purged.subject = format!("kelta.record.purged.{tenant}.cases");
        assert_eq!(received(&purged), Received::Malformed);
    }

    #[test]
    fn the_backoff_and_limit_are_the_specs() {
        let backoff = backoff();
        assert_eq!(backoff.delay(1), Some(Duration::from_secs(1)));
        assert_eq!(backoff.delay(5), Some(Duration::from_secs(600)));
        assert_eq!(settings().max_deliver, 10);
        assert!(settings().handler_timeout < settings().ack_wait);
    }
}

#[cfg(test)]
mod it;
