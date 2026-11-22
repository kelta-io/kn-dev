//! Cleanup on record delete (kn-dev spec p6/04 C11): the durable `kn-files-record-deletes` on
//! `KELTA_RECORDS`. A `DELETED` change moves every row of its parent to `DELETING` with their
//! audit events in one `TenantTx` of the event's tenant, and the message is acked after that
//! commit. The rows whose upload link has already expired are finished right after the handler
//! (object, then row); anything left is the sweep's (C12). Every other change is acked with no
//! database work. A redelivered event finds no row to change.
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
/// The record events.
const SUBJECTS: &str = "kelta.record.changed.>";
/// Deliveries before the message is dropped.
pub const MAX_DELIVER: u32 = 10;

/// The subscription: `migrate` creates the durable at the stream's end.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KELTA_RECORDS,
    consumer: CONSUMER,
    filter_subjects: &[SUBJECTS],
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
struct Envelope {
    event_id: Uuid,
    tenant_id: Option<Uuid>,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    collection_name: String,
    record_id: Uuid,
    change_type: String,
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

/// What a message is: a delete, another change, or one that names no tenant consistently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// A `DELETED` change.
    Deleted(Deleted),
    /// `CREATED` or `UPDATED`.
    Other,
    /// Unreadable or inconsistent.
    Malformed,
}

/// Reads `message` (as core's flow record consumer does).
pub fn received(message: &WorkMessage) -> Received {
    let Ok(envelope) = serde_json::from_slice::<Envelope>(&message.payload) else {
        return Received::Malformed;
    };
    if message.message_id.is_some_and(|id| id != envelope.event_id) {
        return Received::Malformed;
    }
    let Some((token, collection)) = message
        .subject
        .strip_prefix("kelta.record.changed.")
        .and_then(|rest| rest.split_once('.'))
    else {
        return Received::Malformed;
    };
    let Ok(subject) = Uuid::parse_str(token) else {
        return Received::Malformed;
    };
    let header = message
        .header(TENANT_ID)
        .and_then(|value| Uuid::parse_str(value).ok());
    let payload = envelope.payload;
    if header != Some(subject)
        || envelope.tenant_id != Some(subject)
        || payload.collection_name != collection
    {
        return Received::Malformed;
    }
    let Ok(tenant) = TenantId::from_uuid(subject) else {
        return Received::Malformed;
    };
    match payload.change_type.as_str() {
        "DELETED" => Received::Deleted(Deleted {
            tenant,
            collection: payload.collection_name,
            record: payload.record_id.to_string(),
        }),
        "CREATED" | "UPDATED" => Received::Other,
        _ => Received::Malformed,
    }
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

    /// Handles one message: the ids it moved to `DELETING` (empty for anything but a delete).
    ///
    /// # Errors
    /// The database failed: the message is redelivered after the backoff.
    pub async fn handle_one(&self, message: &WorkMessage) -> Result<Vec<Uuid>, WorkFailure> {
        let Received::Deleted(deleted) = received(message) else {
            return Ok(Vec::new());
        };
        let ids = self
            .files
            .parent_gone(
                deleted.tenant,
                &deleted.collection,
                &deleted.record,
                Reason::ParentDeleted,
            )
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
            let tenant = deleted.tenant;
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
