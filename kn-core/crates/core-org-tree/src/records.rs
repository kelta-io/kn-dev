//! The records half of the `org-nodes` delete guard of kn-dev spec p9/03 R30: a node that holds a
//! record of any `node` collection is not deleted. [`crate::assignments`]' guard answers it, after
//! the node's assignments, in one `409 IN_USE` (reviewer N4).

use core_metadata::WriteError;
use core_metadata::hooks::HookContext;
use core_metadata::store::Tx;
use core_model::Prefixes;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::closure::failed;

/// The records at `node`, one `LIMIT` probe per `node` table (its `no_<t>` index): at most
/// `left` dependants `{type, key, path: "/orgNode"}`, the key the record's wire id (at least
/// one per table that holds any), and how many collections hold records there.
pub(crate) async fn dependants(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    node: Uuid,
    left: usize,
) -> Result<(Vec<Value>, u64), WriteError> {
    // A node is deleted in its tenant's own transaction; a platform write has no table.
    let Tx::Tenant(tx) = tx else {
        return Ok((Vec::new(), 0));
    };
    let tenant = tx.tenant().as_uuid();
    let owners: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, coalesce(id_prefix, '') FROM collection WHERE tenant_id = $1 AND tree_scope = 'node' \
         AND system_collection IS NOT TRUE ORDER BY name",
    )
    .bind(tenant)
    .fetch_all(tx.conn())
    .await
    .map_err(failed("node collections"))?;
    let mut dependants = Vec::new();
    let mut collections = 0u64;
    for (name, prefix) in owners {
        let prefixes = Prefixes::of([(name.as_str(), prefix.as_str())]);
        let table = tx.user_table(&name)?.quoted();
        let limit = i64::try_from(left.saturating_sub(dependants.len()).max(1)).unwrap_or(1);
        let mut qb =
            sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT t.id FROM {table} AS t WHERE t.tenant_id = "));
        qb.push_bind(tenant)
            .push(format!(" AND t.{} = ", kn_db::ORG_NODE_COLUMN))
            .push_bind(node)
            .push(" ORDER BY t.id LIMIT ")
            .push_bind(limit);
        let ids: Vec<Uuid> = qb
            .build_query_scalar()
            .fetch_all(tx.conn())
            .await
            .map_err(failed("node records"))?;
        if ids.is_empty() {
            continue;
        }
        collections += 1;
        for id in ids {
            if dependants.len() < left {
                let key = prefixes.wire(&name, &id.to_string());
                dependants.push(json!({"type": name, "key": key, "path": "/orgNode"}));
            }
        }
    }
    // Kn-dev spec p9/06 R63: unfinished work at the node blocks it too; finished work keeps the
    // node id with no foreign key.
    for (name, sql) in UNFINISHED {
        let limit = i64::try_from(left.saturating_sub(dependants.len()).max(1)).unwrap_or(1);
        let ids: Vec<Uuid> = sqlx::query_scalar(sql)
            .bind(tenant)
            .bind(node)
            .bind(limit)
            .fetch_all(tx.conn())
            .await
            .map_err(failed("unfinished work"))?;
        if ids.is_empty() {
            continue;
        }
        collections += 1;
        for id in ids {
            if dependants.len() < left {
                dependants.push(json!({"type": name, "key": context.pipeline.wire_id(name, id), "path": "/orgNode"}));
            }
        }
    }
    Ok((dependants, collections))
}

/// The unfinished work at a node (kn-dev spec p9/06 R63): `$1` tenant, `$2` node, `$3` limit.
const UNFINISHED: [(&str, &str); 2] = [
    (
        "flow-runs",
        "SELECT id FROM flow_run WHERE tenant_id = $1 AND org_node_id = $2 \
         AND status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED') ORDER BY id LIMIT $3",
    ),
    (
        "bulk-jobs",
        "SELECT id FROM bulk_job WHERE tenant_id = $1 AND org_node_id = $2 \
         AND status NOT IN ('COMPLETED', 'FAILED', 'CANCELLED') ORDER BY id LIMIT $3",
    ),
];
