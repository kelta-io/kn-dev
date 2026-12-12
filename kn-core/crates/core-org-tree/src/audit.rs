//! The org tree's security audit events (kn-dev spec p9/01 R22): one per facet a node write
//! changes, in the write's transaction. They name ids, types, statuses and field names, never a
//! node's `name` or `externalKey` (provider data): the target carries no name.

use core_metadata::WriteError;
use core_metadata::hooks::HookContext;
use core_metadata::store::Tx;
use kn_audit::Target;
use kn_outbox::PendingReceipt;
use serde::Serialize;
use uuid::Uuid;

/// The audit target type of a node.
pub(crate) const TARGET: &str = "org-node";

pub(crate) const CREATED: &str = "org-node.created";
pub(crate) const MOVED: &str = "org-node.moved";
pub(crate) const RETYPED: &str = "org-node.retyped";
pub(crate) const STATUS_CHANGED: &str = "org-node.status-changed";
pub(crate) const UPDATED: &str = "org-node.updated";
pub(crate) const DELETED: &str = "org-node.deleted";

/// Enqueues `event_type` about node `node` with `details`.
pub(crate) async fn record<T: Serialize>(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    event_type: &str,
    node: Uuid,
    details: &T,
) -> Result<PendingReceipt, WriteError> {
    let queue = core_metadata::audit::queue(context)?;
    let event = core_metadata::audit::builder(event_type, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new(TARGET, node.to_string(), None)))
        .details(details)
        .build()
        .map_err(core_metadata::audit::refused)?;
    core_metadata::audit::record(queue, tx, event).await
}
