//! The org-node path a settings read resolves through (kn-dev spec p9/08 R1, C4): a node and its
//! ancestors below the root, nearest first, read from `org_node_closure` in the caller's
//! transaction. Nothing caches a path, so a move applies at the next request.

use kn_db::{TableTenancy, TenantTx};
use uuid::Uuid;

/// The path of `node` in `tx`'s tenant: `Some` with the node and its ancestors below the root,
/// nearest first (empty for the root), or `None` when `node` names no node of the tenant.
pub async fn path_in(tx: &mut TenantTx<'_>, node: Uuid) -> Result<Option<Vec<Uuid>>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT ancestor_id FROM org_node_closure \
         WHERE tenant_id = $1 AND descendant_id = $2 ORDER BY depth",
    )
    .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
    .bind(node)
    .fetch_all(tx.conn())
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(below_root(rows, tenant)))
}

/// `ancestors` (nearest first) without the root, whose id is the tenant's.
fn below_root(ancestors: Vec<Uuid>, tenant: Uuid) -> Vec<Uuid> {
    ancestors.into_iter().filter(|id| *id != tenant).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C4: the path is nearest first and never holds the root.
    #[test]
    fn the_path_is_nearest_first_without_the_root() {
        let (root, a, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        assert_eq!(below_root(vec![b, a, root], root), vec![b, a]);
        assert!(below_root(vec![root], root).is_empty());
    }
}
