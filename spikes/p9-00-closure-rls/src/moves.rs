//! Node writes (spec §2.1 → Node writes, C3): one per-tenant transaction advisory lock, then the
//! closure rows of the moved subtree are rewritten. Records are never touched.

use anyhow::{Result, bail};
use sqlx::PgConnection;
use uuid::Uuid;

/// The first key of the tree lock ("knot" in ASCII); the second is kn-db's folding of the tenant.
pub const TREE_LOCK_CLASS: i32 = 0x6B6E_6F74;

pub fn tree_lock_key(tenant: Uuid) -> i32 {
    kn_db::ddl::ddl_lock_key(kn_db::TenantId::from_uuid(tenant).expect("tenant"))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Moved {
    Done,
    /// `q` is in `s`'s subtree.
    Cycle,
    /// The move would put a node deeper than the cap (slice 01's `quota.max-tree-depth`).
    TooDeep,
}

/// Moves subtree `s` under `q`, inside the caller's tenant transaction (the app role; the tree
/// tables carry `tenant_isolation` only).
pub async fn move_subtree(
    conn: &mut PgConnection,
    tenant: Uuid,
    s: Uuid,
    q: Uuid,
) -> Result<Moved> {
    move_subtree_capped(conn, tenant, s, q, None).await
}

/// [`move_subtree`], refused when a node of the moved subtree would end deeper than `max_depth`
/// (checked under the tree lock, as slice 01's depth quota will be). Without a cap, random moves
/// drift a tree to depth 100+ and its closure grows tenfold (R8's first 10-minute run).
pub async fn move_subtree_capped(
    conn: &mut PgConnection,
    tenant: Uuid,
    s: Uuid,
    q: Uuid,
    max_depth: Option<i32>,
) -> Result<Moved> {
    if s == tenant {
        bail!("the root never moves");
    }
    sqlx::query("SELECT pg_advisory_xact_lock($1, $2)")
        .bind(TREE_LOCK_CLASS)
        .bind(tree_lock_key(tenant))
        .execute(&mut *conn)
        .await?;
    let cycle: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tenant)
    .bind(s)
    .bind(q)
    .fetch_one(&mut *conn)
    .await?;
    if cycle {
        return Ok(Moved::Cycle);
    }
    if let Some(cap) = max_depth {
        let deepest: i32 = sqlx::query_scalar(
            "SELECT (SELECT depth FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $1 AND descendant_id = $3) \
                    + 1 + (SELECT max(depth) FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2)",
        )
        .bind(tenant)
        .bind(s)
        .bind(q)
        .fetch_one(&mut *conn)
        .await?;
        if deepest > cap {
            return Ok(Moved::TooDeep);
        }
    }
    // Every (strict ancestor of s, node of s's subtree) row goes.
    sqlx::query(
        "DELETE FROM org_node_closure c USING org_node_closure sub, org_node_closure anc \
         WHERE sub.tenant_id = $1 AND sub.ancestor_id = $2 \
           AND anc.tenant_id = $1 AND anc.descendant_id = $2 AND anc.ancestor_id <> $2 \
           AND c.tenant_id = $1 AND c.ancestor_id = anc.ancestor_id AND c.descendant_id = sub.descendant_id",
    )
    .bind(tenant)
    .bind(s)
    .execute(&mut *conn)
    .await?;
    // Every (ancestor-or-self of q, node of s's subtree) row comes, with its depth.
    sqlx::query(
        "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) \
         SELECT $1, a.ancestor_id, d.descendant_id, a.depth + 1 + d.depth \
         FROM org_node_closure a, org_node_closure d \
         WHERE a.tenant_id = $1 AND a.descendant_id = $3 AND d.tenant_id = $1 AND d.ancestor_id = $2",
    )
    .bind(tenant)
    .bind(s)
    .bind(q)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE org_node SET parent_id = $3, updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(s)
    .bind(q)
    .execute(&mut *conn)
    .await?;
    Ok(Moved::Done)
}
