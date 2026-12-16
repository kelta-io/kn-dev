//! The read side of defined values (kn-dev spec p10/11 R24, R25): which keys of a
//! `DEFINED_VALUES` field's `values` the caller may not read. The access stage adds them to the
//! caller's [`ReadScope`], and every read path (a get, a list, an include, `_history`, `_diff`)
//! leaves them out as if the set did not define them.
//!
//! A key is denied when **any** definition of that key, in any set of the field, names a read
//! permission the caller's profile lacks: an upper bound that never serves a key a set gates, at
//! the cost of hiding a same-named key of another set from a caller who could read it there.
//!
//! **Security path** (spec p10/11).

use std::collections::BTreeSet;

use core_model::Collection;
use core_query::ReadScope;
use kn_db::TenantTx;

use core_api::ApiError;
use crate::records::RecordCaller;

/// `scope` with the denied keys of each `DEFINED_VALUES` field of `collection` the scope serves.
pub async fn with_denials(
    tx: &mut TenantTx<'_>,
    caller: &RecordCaller,
    collection: &Collection,
    mut scope: ReadScope,
) -> Result<ReadScope, ApiError> {
    let fields: Vec<_> = collection
        .fields
        .iter()
        .filter(|f| f.entry.is_defined_values() && scope.admits_field(f.name()))
        .collect();
    if fields.is_empty() {
        return Ok(scope);
    }
    let tenant = tx.tenant().as_uuid();
    for field in fields {
        let Some(field_id) = field.id else { continue };
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT d.key, d.read_permission FROM field_definition d \
             JOIN field_definition_set s ON s.tenant_id = d.tenant_id AND s.id = d.set_id \
             WHERE d.tenant_id = $1 AND s.field_id = $2 AND d.read_permission IS NOT NULL",
        )
        .bind(tenant)
        .bind(field_id)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
        let denied: BTreeSet<String> = rows
            .into_iter()
            .filter(|(_, permission)| match caller {
                RecordCaller::User(principal) => !principal.granted().any(|held| held == permission),
                _ => true,
            })
            .map(|(key, _)| key)
            .collect();
        scope = scope.with_denied_keys(field.name(), denied);
    }
    Ok(scope)
}
