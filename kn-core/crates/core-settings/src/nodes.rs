//! The org-node path a settings read resolves through (kn-dev spec p9/08 R1, C4): a node and its
//! ancestors below the root, nearest first, read from `org_node_closure` in the caller's
//! transaction. Nothing caches a path, so a move applies at the next request.

use std::collections::{BTreeMap, BTreeSet};

use kn_db::{TableTenancy, TenantTx};
use sea_query::extension::postgres::PgFunc;
use sea_query::{Alias, Expr, ExprTrait as _, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder as _;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::service::SettingsFailure;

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

/// The nodes in the reach of `node` in `tx`'s tenant (kn-dev spec p9/07 R29): `node` and every
/// node below it; empty when `node` names no node of the tenant.
pub async fn subtree_in(tx: &mut TenantTx<'_>, node: Uuid) -> Result<BTreeSet<Uuid>, sqlx::Error> {
    let rows: Vec<Uuid> =
        sqlx::query_scalar("SELECT descendant_id FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2")
            .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
            .bind(node)
            .fetch_all(tx.conn())
            .await?;
    Ok(rows.into_iter().collect())
}

/// The display name of each of `names` that names a row of the core collection `collection` by
/// its natural key (kn-dev spec p9/07 R30), read in `tx`. The table, key and display columns come
/// from core's embedded package, never from a request; a collection it does not hold, or one
/// without a single-field key, answers each name as itself.
pub async fn display_names_in(
    tx: &mut TenantTx<'_>,
    collection: &str,
    names: &[String],
) -> Result<BTreeMap<String, String>, SettingsFailure> {
    let as_is = || names.iter().map(|n| (n.clone(), n.clone())).collect();
    let package = core_model::package::core().map_err(|e| SettingsFailure::Unavailable(e.join("; ")))?;
    let Some(spec) = package.collections.iter().find(|c| c.name == collection) else {
        return Ok(as_is());
    };
    let key = match spec.natural_key.as_deref() {
        Some([key]) => key.as_str(),
        Some(_) => return Ok(as_is()),
        None => "name",
    };
    let column_of = |field: &str| {
        spec.field(field).map_or_else(
            || core_model::spec::snake_case(field),
            core_model::FieldSpec::column_name,
        )
    };
    let key_column = column_of(key);
    let display_column = spec
        .display_field
        .as_deref()
        .map_or_else(|| key_column.clone(), column_of);
    // The table and columns come from the package; sea-query quotes them and binds the values.
    let mut select = Query::select();
    select
        .expr(Expr::col(Alias::new(key_column.as_str())).cast_as(Alias::new("text")))
        .expr(Expr::col(Alias::new(display_column.as_str())).cast_as(Alias::new("text")))
        .from(Alias::new(spec.table.as_str()))
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tx.tenant_predicate(TableTenancy::Tenant).value()))
        .and_where(Expr::col(Alias::new(key_column.as_str())).eq(PgFunc::any(Expr::val(names.to_vec()))));
    let (text, values) = select.build_sqlx(PostgresQueryBuilder);
    let rows: Vec<(String, Option<String>)> = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build_query_as()
        .fetch_all(tx.conn())
        .await?;
    Ok(rows
        .into_iter()
        .map(|(name, display)| {
            let display = display.unwrap_or_else(|| name.clone());
            (name, display)
        })
        .collect())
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
