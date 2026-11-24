//! Kn-dev spec p6/12 C28: a record's delete deletes its documents, and a collection's delete
//! deletes its collection's documents, in the delete's transaction, each with its
//! `document.deleted` event (reason `record-deleted` or `collection-deleted`). Bound as delete
//! guards (they run once every guard passed, before the row goes), so a `MASTER_DETAIL`
//! cascade's deletes take their documents too.

use std::sync::Arc;

use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead};
use core_metadata::store::Tx;
use core_metadata::{Record, WriteError};
use core_model::Collection;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{events, store};

/// The every-collection guard's name.
pub const RECORD_DOCUMENTS: &str = "document-record-delete";
/// The `collections` guard's name.
pub const COLLECTION_DOCUMENTS: &str = "document-collection-delete";

/// Binds both guards.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    builder
        .delete_guard_every(RECORD_DOCUMENTS, Arc::new(RecordDocuments))
        .delete_guard("collections", COLLECTION_DOCUMENTS, Arc::new(CollectionDocuments))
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
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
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
            // A document's root is a tenant's own collection (C3): a system row has none.
            let name = context.collection.name();
            if context.registry.get(name).is_some() {
                return Ok(Vec::new());
            }
            let Some(id) = record
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| id.parse::<Uuid>().ok())
            else {
                return Ok(Vec::new());
            };
            let Some(tx) = tenant(tx) else {
                return Ok(Vec::new());
            };
            let gone = store::delete_of_record(tx, name, id)
                .await
                .map_err(|e| database(&e))?
                .into_iter()
                .map(|(document, template, bytes)| (document, template, id, bytes))
                .collect();
            removed(&context, tx, "record-deleted", name, gone).await
        })
    }
}

/// A collection's documents go with its definition.
struct CollectionDocuments;

impl DeleteGuard for CollectionDocuments {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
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
            let gone = store::delete_of_collection(tx, &name).await.map_err(|e| database(&e))?;
            removed(&context, tx, "collection-deleted", &name, gone).await
        })
    }
}
