//! The resolution route's reads (kn-dev spec p10/11 R28, R35): which published set applies to a
//! selector, a date and a node, and that set with its items as JSON:API resources, each item the
//! caller may not read left out (R25).
//!
//! The caller of a record route reads the sets of a field it may read through here only (the
//! collections themselves are readable by `VIEW_SETUP`, R28), so the check that the caller reads
//! the field is the route's; this module judges only the per-key read.
//!
//! **Security path** (spec p10/11).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::defined::{FieldConfig, Holds};
use crate::defined_sets::{ITEMS, SETS};
use crate::defined_write::resolve_set;
use crate::error::WriteError;
use crate::store::Tx;

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
        .map_err(|e| WriteError::Internal(format!("defined values: {e}")))?
    };
}

/// The id of the tenant's root node: the node a caller with none resolves at.
pub async fn root_node(tx: &mut Tx<'_, '_>) -> Result<Option<Uuid>, WriteError> {
    let Some(tenant) = tx.tenant().map(|t| t.as_uuid()) else {
        return Ok(None);
    };
    let query = sqlx::query_scalar::<_, Uuid>("SELECT id FROM org_node WHERE tenant_id = $1 AND parent_id IS NULL")
        .bind(tenant);
    Ok(run!(tx, query, fetch_optional))
}

/// The set R11 resolves for `selector` at `as_of` and `node` (the root when none), `None` when
/// no set does.
pub async fn resolve(
    tx: &mut Tx<'_, '_>,
    field_id: Uuid,
    config: &FieldConfig,
    selector: Option<&BTreeMap<String, String>>,
    as_of: &str,
    node: Option<Uuid>,
) -> Result<Option<Uuid>, WriteError> {
    let node = match node {
        Some(node) => Some(node),
        None => root_node(tx).await?,
    };
    let set = resolve_set(tx, field_id, config, selector, as_of, node, false).await?;
    Ok(set.and_then(|s| Uuid::parse_str(&s).ok()))
}

fn camel(column: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for ch in column.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// A row's JSON in attribute names, without the columns a resource carries elsewhere.
fn attributes(row: &Value, skip: &[&str]) -> Map<String, Value> {
    let renamed = crate::defined_sets::item_attributes(row);
    renamed
        .into_iter()
        .filter(|(k, _)| !skip.contains(&k.as_str()))
        .map(|(k, v)| (if k.contains('_') { camel(&k) } else { k }, v))
        .collect()
}

/// The published set `set` with its items as one JSON:API document: `data` the set, `included`
/// the items the caller may read (a draft only when `draft_ok`). `None` when there is no such
/// set, or it is a draft the caller may not see.
pub async fn serve_set(
    tx: &mut Tx<'_, '_>,
    slug: &str,
    prefixes: &core_model::Prefixes,
    set: Uuid,
    may: &(dyn Holds + Sync),
    draft_ok: bool,
) -> Result<Option<Value>, WriteError> {
    let Some(tenant) = tx.tenant().map(|t| t.as_uuid()) else {
        return Ok(None);
    };
    let query = sqlx::query_scalar::<_, Value>(
        "SELECT to_jsonb(s) FROM field_definition_set s WHERE s.tenant_id = $1 AND s.id = $2",
    )
    .bind(tenant)
    .bind(set);
    let Some(row) = run!(tx, query, fetch_optional) else {
        return Ok(None);
    };
    if row.get("status").and_then(Value::as_str) == Some("draft") && !draft_ok {
        return Ok(None);
    }
    let query = sqlx::query_scalar::<_, Value>(
        "SELECT to_jsonb(d) FROM field_definition d WHERE d.tenant_id = $1 AND d.set_id = $2 \
         ORDER BY d.item_order NULLS LAST, d.key",
    )
    .bind(tenant)
    .bind(set);
    let rows: Vec<Value> = run!(tx, query, fetch_all);
    let skip = [
        "tenant_id",
        "id",
        "set_id",
        "org_node_id",
        "createdAt",
        "createdBy",
        "updatedAt",
        "updatedBy",
        "created_at",
        "created_by",
        "updated_at",
        "updated_by",
    ];
    let set_id = prefixes.wire(SETS, &set.to_string());
    let mut included = Vec::new();
    for row in &rows {
        let readable = row
            .get("read_permission")
            .and_then(Value::as_str)
            .is_none_or(|p| may.holds(p));
        if !readable {
            continue;
        }
        let mut item = attributes(row, &skip);
        // A permission name is the author's business, not the reader's.
        item.remove("readPermission");
        item.remove("writePermission");
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
        included.push(json!({
            "type": ITEMS,
            "id": prefixes.wire(ITEMS, id),
            "attributes": item,
            "relationships": {"set": {"data": {"type": SETS, "id": set_id}}},
        }));
    }
    let mut resource = attributes(&row, &skip);
    let field = row
        .get("field_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    resource.remove("fieldId");
    let data = json!({
        "type": SETS,
        "id": set_id,
        "attributes": resource,
        "relationships": {"field": {"data": {"type": "fields", "id": prefixes.wire("fields", &field)}}},
        "links": {"self": format!("/{slug}/api/{SETS}/{set_id}")},
    });
    Ok(Some(json!({
        "data": data,
        "included": included,
        "links": {"self": format!("/{slug}/api/{SETS}/{set_id}")},
    })))
}
