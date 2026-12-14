//! The org tree's SQL (kn-dev spec p9/01 → The shape, C7): every read and write of
//! `org_node_closure`, and the reads of `org_node` and `org_node_type` the hooks judge by. Each
//! runs in the write's transaction and names its tenant (`tenant_id = $1`), so it isolates under
//! row-level security and without it (`kn_db::testing::predicate_only_tx`). Node rows themselves
//! are written by the pipeline; only [`crate::create_root`] inserts one.

use core_metadata::WriteError;
use core_metadata::store::Tx;
use serde_json::Value;
use uuid::Uuid;

/// Runs `$query` (a built sqlx query) on the transaction's executor with `$fetch`.
macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
    };
}

/// The transaction's tenant.
pub(crate) fn tenant_of(tx: &Tx<'_, '_>) -> Result<Uuid, WriteError> {
    tx.tenant()
        .map(|tenant| tenant.as_uuid())
        .ok_or_else(|| WriteError::Internal("the org tree is a tenant's rows".into()))
}

pub(crate) fn failed(what: &'static str) -> impl Fn(sqlx::Error) -> WriteError {
    move |e| WriteError::Internal(format!("org tree {what}: {e}"))
}

/// A node as the checks read it: its type and its depth (its closure row from the root).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub node_type: String,
    pub depth: i64,
}

/// Node `node`'s type and depth, or `None` when the tenant has no such node.
pub(crate) async fn placed(tx: &mut Tx<'_, '_>, node: Uuid) -> Result<Option<Placed>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_as::<_, (String, i16)>(
        "SELECT n.node_type, c.depth FROM org_node n \
         JOIN org_node_closure c ON c.tenant_id = n.tenant_id AND c.descendant_id = n.id \
              AND c.ancestor_id = n.tenant_id \
         WHERE n.tenant_id = $1 AND n.id = $2",
    )
    .bind(tenant)
    .bind(node);
    let row = run!(tx, query, fetch_optional).map_err(failed("node read"))?;
    Ok(row.map(|(node_type, depth)| Placed {
        node_type,
        depth: i64::from(depth),
    }))
}

/// Type `name`'s `allowedParents`, read `FOR SHARE` so it cannot change under the write (R17), or
/// `None` when the tenant has no such type.
pub(crate) async fn allowed_parents(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Vec<String>>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, Value>(
        "SELECT allowed_parents FROM org_node_type WHERE tenant_id = $1 AND name = $2 FOR SHARE",
    )
    .bind(tenant)
    .bind(name);
    let row = run!(tx, query, fetch_optional).map_err(failed("type read"))?;
    Ok(row.map(|value| names(&value)))
}

/// The type names of an `allowedParents` value.
pub(crate) fn names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Whether `node` is `ancestor` or lies below it: one primary-key probe (C7).
pub(crate) async fn is_below(tx: &mut Tx<'_, '_>, ancestor: Uuid, node: Uuid) -> Result<bool, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure \
         WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tenant)
    .bind(ancestor)
    .bind(node);
    run!(tx, query, fetch_one).map_err(failed("cycle probe"))
}

/// How far below `node` its deepest descendant lies (0 for a leaf).
pub(crate) async fn subtree_height(tx: &mut Tx<'_, '_>, node: Uuid) -> Result<i64, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, Option<i16>>(
        "SELECT max(depth) FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2",
    )
    .bind(tenant)
    .bind(node);
    let height = run!(tx, query, fetch_one).map_err(failed("subtree height"))?;
    Ok(i64::from(height.unwrap_or(0)))
}

/// The first child of `node`, in id order, whose type does not list `node_type` (R12).
pub(crate) async fn child_refusing(
    tx: &mut Tx<'_, '_>,
    node: Uuid,
    node_type: &str,
) -> Result<Option<Uuid>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, Uuid>(
        "SELECT n.id FROM org_node n \
         JOIN org_node_type t ON t.tenant_id = n.tenant_id AND t.name = n.node_type \
         WHERE n.tenant_id = $1 AND n.parent_id = $2 AND NOT (t.allowed_parents ? $3) \
         ORDER BY n.id LIMIT 1",
    )
    .bind(tenant)
    .bind(node)
    .bind(node_type);
    run!(tx, query, fetch_optional).map_err(failed("children read"))
}

/// How many children `node` has (R13).
pub(crate) async fn children(tx: &mut Tx<'_, '_>, node: Uuid) -> Result<i64, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM org_node WHERE tenant_id = $1 AND parent_id = $2")
        .bind(tenant)
        .bind(node);
    run!(tx, query, fetch_one).map_err(failed("children count"))
}

/// The nodes of type `name`, at most `limit` in id order, and how many there are (R3).
pub(crate) async fn nodes_of_type(tx: &mut Tx<'_, '_>, name: &str, limit: i64) -> Result<(Vec<Uuid>, i64), WriteError> {
    let tenant = tenant_of(tx)?;
    let count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM org_node WHERE tenant_id = $1 AND node_type = $2")
        .bind(tenant)
        .bind(name);
    let count = run!(tx, count, fetch_one).map_err(failed("type use count"))?;
    if count == 0 {
        return Ok((Vec::new(), 0));
    }
    let ids = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM org_node WHERE tenant_id = $1 AND node_type = $2 ORDER BY id LIMIT $3",
    )
    .bind(tenant)
    .bind(name)
    .bind(limit);
    let ids = run!(tx, ids, fetch_all).map_err(failed("type use"))?;
    Ok((ids, count))
}

/// The schedules whose fan-out names type `name` (kn-dev spec p9/06 R22): at most `limit` ids.
pub(crate) async fn schedules_of_type(tx: &mut Tx<'_, '_>, name: &str, limit: i64) -> Result<Vec<Uuid>, WriteError> {
    let tenant = tenant_of(tx)?;
    let ids = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM scheduled_job WHERE tenant_id = $1 AND fan_out ->> 'nodeType' = $2 ORDER BY id LIMIT $3",
    )
    .bind(tenant)
    .bind(name)
    .bind(limit);
    run!(tx, ids, fetch_all).map_err(failed("schedule fan-outs"))
}

/// A created node's closure rows (R10): `(n, n, 0)`, and `(a, n, d + 1)` for every `(a, parent, d)`.
pub(crate) async fn insert_node(tx: &mut Tx<'_, '_>, node: Uuid, parent: Uuid) -> Result<(), WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query(
        "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) \
         SELECT $1, ancestor_id, $2, depth + 1 FROM org_node_closure \
         WHERE tenant_id = $1 AND descendant_id = $3 \
         UNION ALL SELECT $1, $2, $2, 0",
    )
    .bind(tenant)
    .bind(node)
    .bind(parent);
    run!(tx, query, execute).map_err(failed("closure insert"))?;
    Ok(())
}

/// The move of `node`'s subtree under `parent` (C7, the result's statements 1 and 2; the pipeline's
/// own update is statement 3). Returns how many nodes moved, `node` included.
pub(crate) async fn move_subtree(tx: &mut Tx<'_, '_>, node: Uuid, parent: Uuid) -> Result<i64, WriteError> {
    let tenant = tenant_of(tx)?;
    // 1. Every (strict ancestor of node, node of its subtree) row goes.
    let delete = sqlx::query(
        "DELETE FROM org_node_closure c USING org_node_closure sub, org_node_closure anc \
         WHERE sub.tenant_id = $1 AND sub.ancestor_id = $2 \
           AND anc.tenant_id = $1 AND anc.descendant_id = $2 AND anc.ancestor_id <> $2 \
           AND c.tenant_id = $1 AND c.ancestor_id = anc.ancestor_id AND c.descendant_id = sub.descendant_id",
    )
    .bind(tenant)
    .bind(node);
    run!(tx, delete, execute).map_err(failed("closure move"))?;
    // 2. Every (ancestor-or-self of parent, node of the subtree) row comes, with its depth.
    let insert = sqlx::query(
        "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) \
         SELECT $1, a.ancestor_id, d.descendant_id, a.depth + 1 + d.depth \
         FROM org_node_closure a, org_node_closure d \
         WHERE a.tenant_id = $1 AND a.descendant_id = $3 AND d.tenant_id = $1 AND d.ancestor_id = $2",
    )
    .bind(tenant)
    .bind(node)
    .bind(parent);
    run!(tx, insert, execute).map_err(failed("closure move"))?;
    let count =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2")
            .bind(tenant)
            .bind(node);
    run!(tx, count, fetch_one).map_err(failed("subtree count"))
}

/// A deleted leaf's closure rows (R13): every row it is the descendant of, its own included. A
/// leaf is no other node's ancestor.
pub(crate) async fn delete_leaf(tx: &mut Tx<'_, '_>, node: Uuid) -> Result<(), WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query("DELETE FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = $2")
        .bind(tenant)
        .bind(node);
    run!(tx, query, execute).map_err(failed("closure delete"))?;
    Ok(())
}

/// R14: whether `node` or one of its ancestors is `SUSPENDED`, one probe of its ancestors through
/// the descendant index. A node of another tenant, or none, is not suspended.
pub async fn effectively_suspended(tx: &mut kn_db::TenantTx<'_>, node: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure c \
         JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
         WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND s.status = 'SUSPENDED')",
    )
    .bind(tenant)
    .bind(node)
    .fetch_one(tx.conn())
    .await
}
