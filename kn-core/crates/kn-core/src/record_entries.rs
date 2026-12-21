//! A record's entries go with it (kn-dev spec p8/25 R6): the work consumer
//! `kn-core-record-entries` on `KELTA_RECORDS` removes the `record-entries` of a deleted or
//! erased record in the event tenant's transaction, and the job type `core.record-entries.sweep`
//! removes what a dropped message left. A message that does not name one tenant consistently is
//! acked unread.

use std::sync::Arc;
use std::time::Duration;

use core_api::RecordsState;
use core_api::records::ToolProjection;
use core_authz::records::RecordGate;
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_query::{EngineError, Fresh};
use core_tenancy::TenantRegistry;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId, TenantScope, TenantTx};
use kn_nats::headers::TENANT_ID;
use kn_nats::streams::KELTA_RECORDS;
use kn_nats::work::{DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSubscription};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::audit::scope_of;
use crate::record_tools::{Asker, RecordAccess, principal_record_access};

/// The background task's label.
pub const LABEL: &str = "record entry cleanup";
/// The durable consumer group.
pub const CONSUMER: &str = "kn-core-record-entries";
/// The record changes.
const CHANGED: &str = "kelta.record.changed.>";
/// An offboarding's or an erasure's purged records.
const ERASED: &str = "kelta.record.erased.>";
/// The sweep's job type.
pub const SWEEP_TYPE: &str = "core.record-entries.sweep";
/// Records checked per read.
const BATCH: usize = 500;

/// The consumer's subscription: `migrate` creates the durable at the stream's end.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KELTA_RECORDS,
    consumer: CONSUMER,
    filter_subjects: &[CHANGED, ERASED],
    start: Start::New,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    event_id: Uuid,
    tenant_id: Option<Uuid>,
    payload: Payload,
}

/// A record change's members, or an erasure's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    collection_name: Option<String>,
    record_id: Option<Uuid>,
    change_type: Option<String>,
    collection: Option<String>,
    ids: Option<Vec<Uuid>>,
}

/// The records a message says are gone.
#[derive(Debug, PartialEq, Eq)]
struct Gone {
    tenant: TenantId,
    collection: String,
    records: Vec<Uuid>,
}

/// `None` for any other change, and for a message that does not name one tenant and collection.
fn gone(message: &WorkMessage) -> Option<Gone> {
    let (rest, erased) = match message.subject.strip_prefix("kelta.record.changed.") {
        Some(rest) => (rest, false),
        None => (message.subject.strip_prefix("kelta.record.erased.")?, true),
    };
    let envelope: Envelope = serde_json::from_slice(&message.payload).ok()?;
    if message.message_id.is_some_and(|id| id != envelope.event_id) {
        return None;
    }
    let (token, collection) = rest.split_once('.')?;
    let subject = Uuid::parse_str(token).ok()?;
    let header = message.header(TENANT_ID).and_then(|value| Uuid::parse_str(value).ok());
    if header != Some(subject) || envelope.tenant_id != Some(subject) {
        return None;
    }
    let payload = envelope.payload;
    let (named, records) = if erased {
        (payload.collection?, payload.ids?)
    } else {
        if payload.change_type.as_deref() != Some("DELETED") {
            return None;
        }
        (payload.collection_name?, vec![payload.record_id?])
    };
    if named != collection || records.is_empty() {
        return None;
    }
    Some(Gone {
        tenant: TenantId::from_uuid(subject).ok()?,
        collection: named,
        records,
    })
}

/// Removes the entries about `records` of `collection`; the number removed.
async fn remove(tx: &mut TenantTx<'_>, collection: &str, records: &[Uuid]) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("DELETE FROM record_entry WHERE tenant_id = $1 AND record_collection = $2 AND record_id = ANY($3)")
        .bind(tenant)
        .bind(collection)
        .bind(records)
        .execute(tx.conn())
        .await
        .map(|done| done.rows_affected())
}

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(error.to_string())
}

/// The consumer.
#[derive(Clone, Debug)]
pub struct RecordEntryCleanup {
    db: Db,
    tenants: TenantRegistry,
}

impl RecordEntryCleanup {
    /// The consumer of `db`'s tenants.
    pub fn new(db: Db, tenants: TenantRegistry) -> Self {
        Self { db, tenants }
    }

    /// What one message removed.
    pub(crate) async fn apply(&self, message: &WorkMessage) -> Result<u64, WorkFailure> {
        let Some(gone) = gone(message) else {
            return Ok(0);
        };
        let Some(scope) = scope_of(&self.db, &self.tenants, gone.tenant)
            .await
            .map_err(transient)?
        else {
            return Ok(0);
        };
        kn_telemetry::tenant::record(&tracing::Span::current(), scope.id().as_uuid());
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:record_entries"))
            .await
            .map_err(transient)?;
        let removed = remove(&mut tx, &gone.collection, &gone.records)
            .await
            .map_err(transient)?;
        tx.commit().await.map_err(transient)?;
        Ok(removed)
    }
}

impl WorkHandler for RecordEntryCleanup {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        Box::pin(async move { self.apply(message).await.map(drop) })
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            tracing::warn!(
                consumer = %letter.consumer,
                stream_seq = letter.message.stream_seq,
                "a record delete left its entries; the sweep removes them"
            );
            Ok(())
        })
    }
}

/// The work handler over `consumer`.
pub fn handler(consumer: RecordEntryCleanup) -> Arc<dyn WorkHandler> {
    Arc::new(consumer)
}

/// Kn-dev spec p8/25 Q9: whether a user reads a record, by the record-access decision.
pub(crate) struct AssigneeReads {
    records: RecordsState<RecordGate>,
}

impl AssigneeReads {
    pub(crate) fn new(records: RecordsState<RecordGate>) -> Arc<Self> {
        Arc::new(Self { records })
    }
}

impl core_api::AssigneeAccess for AssigneeReads {
    fn reads<'a>(
        &'a self,
        tenant: TenantId,
        user: Uuid,
        collection: &'a str,
        record: &'a str,
    ) -> BoxFuture<'a, Option<bool>> {
        async move {
            let asker = Asker {
                principal: user,
                via: None,
                binding: None,
            };
            let ids = [record.to_owned()];
            principal_record_access(&self.records, tenant, asker, collection, &ids, RecordAccess::Read)
                .await
                .ok()?
                .first()
                .copied()
        }
        .boxed()
    }
}

/// An entry as a record flow's state holds it for `actor` (kn-dev spec p8/25 R19): entries are
/// read through their record, so all of it for an actor who reads that record, else nothing.
pub(crate) async fn projection(
    records: &RecordsState<RecordGate>,
    tenant: TenantId,
    actor: Uuid,
    via: Option<Uuid>,
    entries: &core_model::Collection,
    values: &core_metadata::store::Record,
) -> Result<Option<ToolProjection>, core_api::ApiError> {
    let text = |name: &str| values.get(name).and_then(serde_json::Value::as_str);
    let (Some(collection), Some(record)) = (text("recordCollection"), text("record")) else {
        return Ok(None);
    };
    let ids = [entries.prefixes.wire(collection, record)];
    let asker = Asker {
        principal: actor,
        via,
        binding: None,
    };
    let read = principal_record_access(records, tenant, asker, collection, &ids, RecordAccess::Read).await?;
    Ok((read.first() == Some(&true)).then(|| ToolProjection::through_record(entries)))
}

/// The job type `core.record-entries.sweep`: one tenant's entries whose record is gone.
pub(crate) struct Sweep {
    records: RecordsState<RecordGate>,
}

impl Sweep {
    pub(crate) fn new(records: RecordsState<RecordGate>) -> Arc<Self> {
        Arc::new(Self { records })
    }

    pub(crate) async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let failed = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("record entry sweep: {e}"));
        let db = self.records.db();
        let begin = || db.begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:record_entries"));
        let mut tx = begin().await.map_err(|e| failed(&e))?;
        let tenant_id = tenant.id().as_uuid();
        let collections: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT record_collection FROM record_entry WHERE tenant_id = $1")
                .bind(tenant_id)
                .fetch_all(tx.conn())
                .await
                .map_err(|e| failed(&e))?;
        tx.rollback().await.map_err(|e| failed(&e))?;
        let mut removed = 0_u64;
        for name in collections {
            let mut after = Uuid::nil();
            loop {
                // One batch a transaction: the check and the delete see the same records.
                let mut tx = begin().await.map_err(|e| failed(&e))?;
                let ids: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT DISTINCT record_id FROM record_entry \
                     WHERE tenant_id = $1 AND record_collection = $2 AND record_id > $3 \
                     ORDER BY record_id LIMIT $4",
                )
                .bind(tenant_id)
                .bind(&name)
                .bind(after)
                .bind(i64::try_from(BATCH).unwrap_or(i64::MAX))
                .fetch_all(tx.conn())
                .await
                .map_err(|e| failed(&e))?;
                let Some(last) = ids.last().copied() else {
                    tx.rollback().await.map_err(|e| failed(&e))?;
                    break;
                };
                after = last;
                let present: std::collections::BTreeSet<Uuid> = match self
                    .records
                    .engine()
                    .resolve(&mut tx, &name, Fresh::Database { lock: false })
                    .await
                {
                    Ok(resolved) => core_metadata::store::find_ids(
                        &mut core_metadata::store::Tx::Tenant(&mut tx),
                        &resolved.collection,
                        &ids,
                    )
                    .await
                    .map_err(|e| failed(&e))?
                    .iter()
                    .filter_map(|row| row.get("id")?.as_str().and_then(|id| Uuid::parse_str(id).ok()))
                    .collect(),
                    Err(EngineError::CollectionNotFound(_)) => Default::default(),
                    Err(error) => return Err(failed(&error)),
                };
                let gone: Vec<Uuid> = ids.iter().copied().filter(|id| !present.contains(id)).collect();
                removed += remove(&mut tx, &name, &gone).await.map_err(|e| failed(&e))?;
                tx.commit().await.map_err(|e| failed(&e))?;
                if ids.len() < BATCH {
                    break;
                }
            }
        }
        Ok(TypeOutput {
            output: json!({ "removed": removed }),
            dry_run: Some(removed == 0),
        })
    }
}

impl TypeHandler for Sweep {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        // A dropped message is rare: the sweep is the backstop, not the path.
        async move {
            tokio::time::timeout(Duration::from_secs(280), self.sweep(run.tenant))
                .await
                .map_err(|_| TypeFailure::Transient("record entry sweep: out of time".into()))?
        }
        .boxed()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use bytes::Bytes;

    use super::*;

    fn message(subject: &str, tenant: Uuid, payload: serde_json::Value) -> WorkMessage {
        let event = Uuid::now_v7();
        let body = json!({"eventId": event, "tenantId": tenant, "payload": payload});
        WorkMessage {
            subject: subject.into(),
            headers: vec![(TENANT_ID.to_owned(), tenant.to_string())],
            payload: Bytes::from(body.to_string()),
            message_id: Some(event),
            stream_seq: 1,
            deliveries: 1,
        }
    }

    #[test]
    fn only_a_delete_or_an_erasure_removes() {
        let tenant = Uuid::now_v7();
        let id = Uuid::now_v7();
        let change = |kind: &str| json!({"collectionName": "c", "recordId": id, "changeType": kind});
        let subject = format!("kelta.record.changed.{tenant}.c");
        assert_eq!(
            gone(&message(&subject, tenant, change("DELETED"))).unwrap().records,
            [id]
        );
        assert!(gone(&message(&subject, tenant, change("UPDATED"))).is_none());
        let erased = format!("kelta.record.erased.{tenant}.c");
        let named = json!({"collection": "c", "ids": [id]});
        assert!(gone(&message(&erased, tenant, named.clone())).is_some());
        let other = format!("kelta.record.erased.{}.c", Uuid::now_v7());
        assert!(gone(&message(&other, tenant, named)).is_none());
    }
}
