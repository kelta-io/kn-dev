//! Form documents that go with something else (kn-dev spec p6/17 R33, R34): with their record,
//! their collection, their document, an erasure or the retention job. Each has its
//! `form-document.deleted`, by `system`.

use core_metadata::WriteError;
use core_metadata::hooks::HookContext;
use kn_audit::{AuditError, AuditEvent, AuditQueue};
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::json;
use uuid::Uuid;

use super::{events, store};

/// `form-document.deleted` of each of `gone`.
pub(crate) async fn audit(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    reason: &str,
    correlation: Option<&str>,
    gone: Vec<store::Gone>,
) -> Result<Vec<PendingReceipt>, AuditError> {
    let mut pending = Vec::with_capacity(gone.len());
    for (id, template, collection, record) in gone {
        let details = super::details(&template, &collection, record, json!({"reason": reason}));
        let event = AuditEvent::builder(events::DELETED)
            .actor(kn_audit::Actor::system())
            .correlation(correlation.map(str::to_owned))
            .target(Some(kn_audit::Target::new("form-document", id.to_string(), None)))
            .details(&details)
            .build()?;
        pending.push(kn_audit::enqueue(queue, tx, event).await?);
    }
    Ok(pending)
}

/// Before `record` of `collection` goes, or the whole collection: deletes the unsigned forms and
/// names the signed ones, which go with their documents.
pub(crate) async fn deleted(
    context: &HookContext<'_>,
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Option<Uuid>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let internal = |e: sqlx::Error| WriteError::Internal(e.to_string());
    let mut gone = store::delete_unsigned(tx, collection, record).await.map_err(internal)?;
    gone.extend(store::signed_of(tx, collection, record).await.map_err(internal)?);
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let reason = if record.is_some() {
        "record-deleted"
    } else {
        "collection-deleted"
    };
    let queue = core_metadata::audit::queue(context)?;
    audit(queue, tx, reason, context.correlation_id, gone)
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))
}
