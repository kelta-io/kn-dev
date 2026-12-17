//! The tombstone of a hard delete (kn-dev spec p10/17 R16): one `record_tombstone` row per deleted
//! record of a tenant's user collection, written in the delete's own transaction. It holds no value
//! (collection, record id, node, instant, actor), so an extraction tool sees a record go without
//! the platform keeping what it held. It is not p10/08's `erasure_tombstone` (R16: that slice builds
//! no soft delete, and its table records an erasure's proof, not a deletion's).

use core_model::{Collection, Origin};
use uuid::Uuid;

use crate::error::WriteError;
use crate::pipeline::Request;
use crate::store::{Record, Tx};

/// Writes the tombstone of `deleted` when `collection` is a user collection of a tenant. A system
/// collection, a platform resource and a log leave none: their deletes are configuration, audited
/// elsewhere, and the extraction views read user collections and the exposable system ones, whose
/// deletes this also covers by name.
pub async fn write(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    deleted: &Record,
    request: &Request<'_>,
) -> Result<(), WriteError> {
    let exposable = matches!(collection.name(), "org-nodes" | "org-node-types");
    if collection.origin != Origin::User && !exposable {
        return Ok(());
    }
    let Some(tenant) = tx.tenant() else {
        return Ok(());
    };
    let node = deleted
        .get(core_model::tree::ORG_NODE_FIELD)
        .or_else(|| deleted.get(crate::node_bound::ORG_NODE_ID))
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
        .or_else(|| (collection.name() == "org-nodes").then_some(id));
    let actor = request.stamp(tenant);
    let query = sqlx::query(
        "INSERT INTO record_tombstone (id, tenant_id, collection, record_id, node_id, deleted_by, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $6, $6)",
    )
    .bind(Uuid::now_v7())
    .bind(tenant.as_uuid())
    .bind(collection.name())
    .bind(id)
    .bind(node)
    .bind(actor);
    match tx {
        Tx::Tenant(tx) => query.execute(tx.conn()).await,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.execute(tx.conn()).await,
    }
    .map_err(|e| WriteError::Internal(format!("tombstone: {e}")))?;
    // R37: `kn_analytics_tombstones_total`, no tenant, collection or record label.
    opentelemetry::global::meter("kn-core")
        .u64_counter("kn_analytics_tombstones_total")
        .build()
        .add(1, &[]);
    Ok(())
}
