//! Kn-dev spec p6/12 C28: a record's delete deletes its documents, and a collection's delete
//! deletes its collection's documents, in the delete's transaction, each with its
//! `document.deleted` event (reason `record-deleted` or `collection-deleted`). Bound as delete
//! guards (they run once every guard passed, before the row goes), so a `MASTER_DETAIL`
//! cascade's deletes take their documents too.
//!
//! Kn-dev spec p6/17 R33, R34: their form documents go the same way, and a document whose
//! `keepUntil` is ahead refuses the delete with `409 DOCUMENT_KEPT`.

use std::sync::Arc;

use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead};
use core_metadata::store::Tx;
use core_metadata::{Record, WriteError};
use core_model::Collection;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{codes, events, store};
use crate::form_documents;

/// The every-collection guard's name.
pub const RECORD_DOCUMENTS: &str = "document-record-delete";
/// The `collections` guard's name.
pub const COLLECTION_DOCUMENTS: &str = "document-collection-delete";

/// Binds both guards.
pub fn bind(builder: HooksBuilder, settings: &kn_settings::Settings) -> HooksBuilder {
    builder
        .delete_guard_every(RECORD_DOCUMENTS, Arc::new(RecordDocuments))
        .delete_guard(
            "collections",
            COLLECTION_DOCUMENTS,
            Arc::new(CollectionDocuments(settings.clone())),
        )
}

/// `409 DOCUMENT_KEPT` with `meta.keepUntil` (kn-dev spec p6/17 R33).
pub(crate) fn document_kept(until: Option<String>) -> WriteError {
    WriteError::Conflict {
        code: codes::KEPT,
        detail: "a signed document must be kept until its date".to_owned(),
        meta: serde_json::Map::from_iter([("keepUntil".to_owned(), json!(until))]),
    }
}

/// Refuses while a document of `collection`, or of its `record`, must be kept.
async fn refuse_kept(tx: &mut kn_db::TenantTx<'_>, collection: &str, record: Option<Uuid>) -> Result<(), WriteError> {
    match store::kept(tx, collection, record).await.map_err(|e| database(&e))? {
        Some((until, zone)) => Err(document_kept(super::read::day(until, &zone))),
        None => Ok(()),
    }
}

/// The id of a tenant's own record; `None` for a system row, which roots no document (C3).
fn own_record(context: &HookContext<'_>, record: &Record) -> Option<Uuid> {
    if context.registry.get(context.collection.name()).is_some() {
        return None;
    }
    record.get("id").and_then(Value::as_str).and_then(|id| id.parse().ok())
}

fn database(error: &sqlx::Error) -> WriteError {
    WriteError::Internal(error.to_string())
}

fn tenant<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Option<&'t mut kn_db::TenantTx<'db>> {
    match tx {
        Tx::Tenant(tx) => Some(tx),
        _ => None,
    }
}

/// `document.deleted` for each removed document, and the usage lowered by their bytes.
async fn removed(
    context: &HookContext<'_>,
    tx: &mut kn_db::TenantTx<'_>,
    reason: &str,
    collection: &str,
    gone: Vec<(Uuid, String, Uuid, i64)>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let freed: i64 = gone.iter().map(|(_, _, _, bytes)| *bytes).sum();
    store::add_usage(tx, -freed).await.map_err(|e| database(&e))?;
    let queue = core_metadata::audit::queue(context)?;
    let mut pending = Vec::with_capacity(gone.len());
    for (id, template, record, _) in gone {
        let details: Value = json!({
            "template": template,
            "collection": collection,
            "record": record.to_string(),
            "reason": reason,
        });
        // C36: a cascade's actor is `system`; the delete's own event names its caller.
        let event = kn_audit::AuditEvent::builder(events::DELETED)
            .actor(kn_audit::Actor::system())
            .correlation(context.correlation_id.map(str::to_owned))
            .target(Some(kn_audit::Target::new("document", id.to_string(), None)))
            .details(&details)
            .build()
            .map_err(core_metadata::audit::refused)?;
        pending.push(core_metadata::audit::record(queue, &mut Tx::Tenant(tx), event).await?);
    }
    Ok(pending)
}

/// A user record's documents go with it.
struct RecordDocuments;

impl DeleteGuard for RecordDocuments {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            match (own_record(&context, record), tenant(tx)) {
                (Some(id), Some(tx)) => refuse_kept(tx, context.collection.name(), Some(id)).await,
                _ => Ok(()),
            }
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let name = context.collection.name();
            let (Some(id), Some(tx)) = (own_record(&context, record), tenant(tx)) else {
                return Ok(Vec::new());
            };
            let mut pending = form_documents::cascade::deleted(&context, tx, name, Some(id)).await?;
            let gone = store::delete_of_record(tx, name, id)
                .await
                .map_err(|e| database(&e))?
                .into_iter()
                .map(|(document, template, bytes)| (document, template, id, bytes))
                .collect();
            pending.extend(removed(&context, tx, "record-deleted", name, gone).await?);
            Ok(pending)
        })
    }
}

/// A collection's documents go with its definition.
struct CollectionDocuments(kn_settings::Settings);

impl DeleteGuard for CollectionDocuments {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Some(name) = record.get("name").and_then(Value::as_str) else {
                return Ok(());
            };
            let signed = match tenant(tx) {
                Some(tx) => {
                    refuse_kept(tx, name, None).await?;
                    form_documents::store::signed_records(tx, name)
                        .await
                        .map_err(|e| database(&e))?
                }
                None => return Ok(()),
            };
            if signed.is_empty() {
                return Ok(());
            }
            // R33: a signed form of a record on legal hold stays, so its collection does.
            let held = core_metadata::erasure::held_set(tx, &self.0).await?;
            if held.collections.iter().any(|c| c == name) || signed.iter().any(|r| held.records.contains(r)) {
                let holds = core_metadata::erasure::active_holds(tx).await?;
                return Err(WriteError::record_on_hold(holds.first().map_or("", |h| &h.name)));
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let Some(name) = record.get("name").and_then(Value::as_str).map(str::to_owned) else {
                return Ok(Vec::new());
            };
            let Some(tx) = tenant(tx) else {
                return Ok(Vec::new());
            };
            let mut pending = form_documents::cascade::deleted(&context, tx, &name, None).await?;
            let gone = store::delete_of_collection(tx, &name).await.map_err(|e| database(&e))?;
            pending.extend(removed(&context, tx, "collection-deleted", &name, gone).await?);
            Ok(pending)
        })
    }
}
