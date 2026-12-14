//! The ancestor-read audit (kn-dev spec p9/06 R57–R59, a security path): a read bound at node N
//! that returned rows strictly below N writes one `records.ancestor-read` event, in a write
//! transaction of its own, before the answer is sent. A refused enqueue fails the read.

use std::collections::BTreeSet;

use core_metadata::{Actor, WriteError};
use kn_audit::{AuditEvent, AuditQueue, details::RecordsAncestorRead};
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use uuid::Uuid;

/// The tenant setting that turns the audit off (R59): `on` (default) or `off`.
pub const ANCESTOR_READS: &str = "audit.ancestor-reads";
/// The platform setting that caps the node ids an event lists (R57, R59).
pub const ANCESTOR_READS_MAX_NODES: &str = "audit.ancestor-reads.max-nodes";
/// Its default.
pub const DEFAULT_MAX_NODES: u64 = 20;
/// Its schema's bounds.
const MAX_NODES_BOUNDS: (u64, u64) = (1, 100);
/// The event type.
pub const ANCESTOR_READ: &str = "records.ancestor-read";

/// Who read, for the event: the request's actor (as its writes name it), request id and client.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a> {
    /// The reader; `None` is an anonymous read.
    pub actor: Option<&'a Actor>,
    /// The request id.
    pub correlation: Option<&'a str>,
    /// The request's client.
    pub client: Option<&'a kn_audit::Client>,
}

/// Whether `value` (the tenant's `audit.ancestor-reads`) leaves the audit on: anything but `off`.
pub fn enabled(value: Option<&str>) -> bool {
    value != Some("off")
}

/// The node cap from the platform value, clamped to its schema's bounds.
pub fn max_nodes(value: u64) -> usize {
    usize::try_from(value.clamp(MAX_NODES_BOUNDS.0, MAX_NODES_BOUNDS.1)).unwrap_or(usize::MAX)
}

/// The event's details for `rows` (one node per returned row) when `below` holds the distinct
/// nodes strictly below the binding's: `None` when no row is below it.
pub fn details(
    collection: &str,
    rows: &[Uuid],
    below: &BTreeSet<Uuid>,
    max_nodes: usize,
) -> Option<RecordsAncestorRead> {
    let row_count = rows.iter().filter(|node| below.contains(node)).count();
    if row_count == 0 {
        return None;
    }
    let reached: BTreeSet<Uuid> = rows.iter().copied().filter(|node| below.contains(node)).collect();
    Some(RecordsAncestorRead {
        collection: collection.to_owned(),
        nodes: reached.iter().copied().take(max_nodes).collect(),
        node_count: u64::try_from(reached.len()).unwrap_or(u64::MAX),
        row_count: u64::try_from(row_count).unwrap_or(u64::MAX),
    })
}

/// **The one ancestor-read audit** (R58): `rows` holds the node of each row a read of
/// `collection` returned (an include's rows too); `tx` is a write transaction bound at the
/// reader's node N, which it judges against. Rows at N and rows at N's ancestors (a
/// `down-and-up` read) do not count; a root binding counts every row below the root. Enqueues
/// one `records.ancestor-read` in `tx` and returns its receipt, or `None` when no row is below
/// N. A closed lane is `503`, the member limit `429 AUDIT_LIMIT_EXCEEDED` (p2/11): the read
/// fails with it.
pub async fn ancestor_read(
    tx: &mut TenantTx<'_>,
    queue: &AuditQueue,
    reader: Reader<'_>,
    collection: &str,
    rows: &[Uuid],
    max_nodes: usize,
) -> Result<Option<PendingReceipt>, WriteError> {
    let below = below(tx, rows).await?;
    let Some(details) = details(collection, rows, &below, max_nodes) else {
        return Ok(None);
    };
    let event = match reader.actor {
        Some(actor) => core_metadata::audit::builder(ANCESTOR_READ, actor, reader.correlation, reader.client),
        None => AuditEvent::builder(ANCESTOR_READ)
            .actor(kn_audit::Actor::anonymous())
            .correlation(reader.correlation.map(str::to_owned))
            .client(reader.client.cloned()),
    };
    // The reader's own audited action: the member limit counts it (p2/11).
    let user = match reader.actor {
        Some(Actor::User { user_id, .. }) => Some(*user_id),
        _ => None,
    };
    let event = event
        .user(user)
        .details(&details)
        .build()
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    kn_audit::enqueue(queue, tx, event)
        .await
        .map(Some)
        .map_err(core_metadata::audit::refused)
}

/// The distinct nodes of `rows` strictly below `tx`'s binding: one closure read, none when every
/// row sits at the binding's node.
pub async fn below(tx: &mut TenantTx<'_>, rows: &[Uuid]) -> Result<BTreeSet<Uuid>, WriteError> {
    let node = tx.node();
    let candidates: Vec<Uuid> = rows
        .iter()
        .copied()
        .filter(|row| *row != node)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let tenant = tx.tenant().as_uuid();
    let below: Vec<Uuid> = sqlx::query_scalar(
        "SELECT descendant_id FROM org_node_closure \
         WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = ANY($3) AND depth > 0",
    )
    .bind(tenant)
    .bind(node)
    .bind(&candidates)
    .fetch_all(tx.conn())
    .await
    .map_err(WriteError::Database)?;
    Ok(below.into_iter().collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// R57: only rows at nodes strictly below count; the node list is distinct, sorted and capped,
    /// `nodeCount` counts them all.
    #[test]
    fn details_count_rows_below() {
        let below: BTreeSet<Uuid> = [id(3), id(2), id(4)].into();
        // id(1) is the binding's node or an ancestor: not in `below`.
        let rows = [id(1), id(3), id(2), id(3), id(4), id(1)];
        let details = details("accounts", &rows, &below, 2).unwrap();
        assert_eq!(details.collection, "accounts");
        assert_eq!(details.nodes, vec![id(2), id(3)]);
        assert_eq!(details.node_count, 3);
        assert_eq!(details.row_count, 4);
        assert!(super::details("accounts", &[id(1), id(1)], &below, 20).is_none());
        assert!(super::details("accounts", &[], &below, 20).is_none());
    }

    /// R59: only `off` turns it off; the cap is clamped to 1–100.
    #[test]
    fn setting_values() {
        assert!(enabled(None));
        assert!(enabled(Some("on")));
        assert!(!enabled(Some("off")));
        assert_eq!(max_nodes(0), 1);
        assert_eq!(max_nodes(20), 20);
        assert_eq!(max_nodes(1000), 100);
    }
}
