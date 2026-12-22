//! The inbox's record events (kn-dev spec p8/27 R13, closing p10/13 D12): kn-notify writes
//! `notifications` by SQL, so it emits the `record.changed` event core's pipeline would, through
//! core's own [`core_outbox::Emitter`], in the writing `TenantTx` (rule 8). The event's record is
//! the row as core serves it (read back through `core-metadata`'s store: the same field names,
//! `recipient` included, since the realtime check needs it). Only the recipient's sockets
//! receive it (spec p8/27 R27). Retention's delete emits nothing: it removes old rows, and
//! clients re-read on focus.

use std::sync::OnceLock;

use core_model::Collection;
use core_outbox::{Emitter, RecordChange, RecordWrite};
use kn_db::TenantTx;
use kn_nats::EventContext;
use kn_outbox::{Outbox, PendingReceipt};
use uuid::Uuid;

use crate::store::Error;

/// The collection's name.
pub const NOTIFICATIONS: &str = "notifications";

/// What a write did to one inbox row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// A new row.
    Created,
    /// A collapse replaced an unread row's content.
    Collapsed,
    /// `inbox-reads` set `readAt`.
    Read,
}

/// The `notifications` collection of core's own package, built once per process.
fn collection() -> Result<&'static Collection, Error> {
    static COLLECTION: OnceLock<Option<Collection>> = OnceLock::new();
    COLLECTION
        .get_or_init(|| {
            kn_core::wiring::registry()
                .ok()
                .and_then(|registry| registry.get(NOTIFICATIONS).cloned())
        })
        .as_ref()
        .ok_or(Error::Integrity)
}

/// Enqueues the record event of `change` to row `id` in `tx`, the writing transaction, after the
/// row write. The row is read back as core serves it.
///
/// # Errors
/// [`Error::Integrity`] when the row is gone or the collection is unknown, [`Error::Queue`] when
/// the outbox refuses.
pub async fn emit(
    tx: &mut TenantTx<'_>,
    outbox: &Outbox,
    context: &EventContext,
    id: Uuid,
    change: Change,
) -> Result<PendingReceipt, Error> {
    let collection = collection()?;
    let after =
        core_metadata::store::find(&mut core_metadata::Tx::Tenant(tx), collection, id, false)
            .await
            .map_err(|_| Error::Database)?
            .ok_or(Error::Integrity)?;
    let mut before = after.clone();
    let written: Vec<String>;
    let change = match change {
        Change::Created => RecordChange::Created { record: &after },
        Change::Collapsed => {
            written = [
                "title",
                "body",
                "route",
                "params",
                "category",
                "templateKey",
                "deliveryId",
            ]
            .map(str::to_owned)
            .to_vec();
            RecordChange::Updated {
                before: &after,
                after: &after,
                written: &written,
            }
        }
        Change::Read => {
            before.insert("readAt".to_owned(), serde_json::Value::Null);
            written = vec!["readAt".to_owned()];
            RecordChange::Updated {
                before: &before,
                after: &after,
                written: &written,
            }
        }
    };
    let emitter = Emitter::new(outbox.clone(), || None);
    emitter
        .emit_record_changed(
            tx,
            context,
            RecordWrite {
                collection: NOTIFICATIONS,
                record_id: id,
                change,
                withheld: &[],
                written_protected: &[],
                contains_masked_fields: false,
                owner_scoped: true,
                flow_run: None,
                approval_request: None,
                bulk_job: None,
                via: None,
                org_node: None,
                previous_org_node: None,
            },
        )
        .await
        .map_err(|_| Error::Queue)
}
