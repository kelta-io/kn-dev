//! A collection's `uniqueConstraints` (spec p2/05 → Unique constraints contract), called by
//! [`crate::collections`]' hooks:
//!
//! - [`normalize`] (stage 6): `null` is `[]`; a system collection takes none (`403`).
//! - [`problems`] (stage 8): every item names 1 to 31 distinct fields of the collection that have
//!   a column and are not `vector` or `bytes`; no two items have the same set.
//! - [`apply`] (stage 10b): the difference between the old and new items becomes
//!   `CreateUniqueKey` / `DropUniqueKey` in the write's DDL session; rows that already repeat a
//!   new key answer `400` `unique` on the item.
//! - [`naming`]: the field-delete guard's refusal of a field an item names.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use core_catalogs::{FieldTypeCatalog, StorageType};
use core_model::SystemCollectionRegistry;
use core_model::spec::audit_fields;
use core_storage::engine::{self, StorageError};
use kn_db::DdlOp;
use kn_db::ddl::UNIQUE_KEY_MAX_COLUMNS;
use serde_json::Value;
use uuid::Uuid;

use crate::definitions::{invalid, storage_error, tenant_tx};
use crate::error::{FieldError, WriteError};
use crate::store::{Record, Tx, on_conn};

/// The attribute.
pub const ATTRIBUTE: &str = "uniqueConstraints";

/// The items of `record`'s `uniqueConstraints`, each a list of field names; `None` when the value
/// is not the contract's shape (the validator reports it).
pub fn items(record: &Record) -> Option<Vec<Vec<String>>> {
    match record.get(ATTRIBUTE) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let object = item.as_object().filter(|o| o.len() == 1)?;
                object
                    .get("fields")?
                    .as_array()?
                    .iter()
                    .map(|f| f.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .collect(),
        Some(_) => None,
    }
}

/// Stage 6: `null` (or absent on create) is stored as `[]`; a non-empty value on a system
/// collection from an API caller is refused.
pub fn normalize(user: bool, api: bool, creating: bool, body: &mut Record) -> Result<(), WriteError> {
    let empty = match body.get(ATTRIBUTE) {
        None => {
            if creating {
                body.insert(ATTRIBUTE.into(), Value::Array(Vec::new()));
            }
            return Ok(());
        }
        Some(Value::Null) => true,
        Some(Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    };
    if !user && !empty && api {
        return Err(WriteError::Forbidden(
            "A system collection takes no unique constraint: its storage comes from its package".into(),
        ));
    }
    if empty {
        body.insert(ATTRIBUTE.into(), Value::Array(Vec::new()));
    }
    Ok(())
}

/// One field of the collection as an item may name it.
struct Named {
    column: Option<String>,
    storage: Option<StorageType>,
}

/// The collection's fields by name: its stored rows, and on create the audit fields its effect
/// adds.
async fn fields_of(
    tx: &mut Tx<'_, '_>,
    catalog: &FieldTypeCatalog,
    collection: Option<Uuid>,
) -> Result<HashMap<String, Named>, WriteError> {
    let mut named = HashMap::new();
    let storage = |type_key: &str| catalog.get(type_key).map(|e| e.storage_type);
    if let Some((id, tenant)) = collection.zip(tx.tenant()) {
        let query = sqlx::query_as::<_, (String, String, Option<String>)>(
            "SELECT name, type, column_name FROM field WHERE tenant_id = $1 AND collection_id = $2",
        )
        .bind(tenant.as_uuid())
        .bind(id);
        let rows: Vec<(String, String, Option<String>)> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
        for (name, type_key, column) in rows {
            named.insert(
                name,
                Named {
                    column,
                    storage: storage(&type_key),
                },
            );
        }
    }
    if named.is_empty() {
        for spec in audit_fields() {
            named.insert(
                spec.name.clone(),
                Named {
                    column: Some(spec.column_name()),
                    storage: storage(&spec.type_key),
                },
            );
        }
    }
    Ok(named)
}

/// Stage 8: every problem of `after`'s items, all at once.
pub async fn problems(
    tx: &mut Tx<'_, '_>,
    catalog: &FieldTypeCatalog,
    collection: Option<Uuid>,
    name: &str,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let Some(items) = items(after) else {
        return Ok(vec![invalid(
            ATTRIBUTE,
            "uniqueConstraints is a list of {\"fields\": [names]}",
        )]);
    };
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let fields = fields_of(tx, catalog, collection).await?;
    let mut errors = Vec::new();
    let mut sets: Vec<BTreeSet<&str>> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if item.is_empty() || item.len() > UNIQUE_KEY_MAX_COLUMNS {
            errors.push(invalid(
                &format!("{ATTRIBUTE}/{i}/fields"),
                format!("A unique constraint names 1 to {UNIQUE_KEY_MAX_COLUMNS} fields"),
            ));
        }
        let mut seen = BTreeSet::new();
        for (j, field) in item.iter().enumerate() {
            let pointer = format!("{ATTRIBUTE}/{i}/fields/{j}");
            if !seen.insert(field.as_str()) {
                errors.push(invalid(&pointer, format!("Field '{field}' is listed twice")));
                continue;
            }
            let usable = fields.get(field).is_some_and(|f| {
                f.column.is_some() && !matches!(f.storage, Some(StorageType::Vector | StorageType::Bytes) | None)
            });
            if !usable {
                errors.push(invalid(
                    &pointer,
                    format!("Field '{field}' cannot be part of a unique constraint of '{name}'"),
                ));
            }
        }
        if let Some(k) = sets.iter().position(|s| *s == seen) {
            errors.push(invalid(
                &format!("{ATTRIBUTE}/{i}"),
                format!("Unique constraint {i} repeats constraint {k}"),
            ));
        }
        sets.push(seen);
    }
    Ok(errors)
}

/// Stage 10b: creates the indexes of `after`'s new items and drops those of `before`'s removed
/// ones, in the write's DDL session on `table`.
pub async fn apply(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
    collection: Uuid,
    table: &str,
    before: Option<&Record>,
    after: &Record,
) -> Result<(), WriteError> {
    let old = before.and_then(items).unwrap_or_default();
    let new = items(after).unwrap_or_default();
    // An item kept as it was keeps its index; a new column order is a new index.
    let added: Vec<(usize, &Vec<String>)> = new.iter().enumerate().filter(|(_, n)| !old.contains(n)).collect();
    let removed: Vec<&Vec<String>> = old.iter().filter(|o| !new.contains(o)).collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(());
    }
    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
    let fields = fields_of(tx, &catalog, Some(collection)).await?;
    let columns = |item: &Vec<String>| -> Result<Vec<String>, WriteError> {
        item.iter()
            .map(|f| {
                fields
                    .get(f)
                    .and_then(|n| n.column.clone())
                    .ok_or_else(|| WriteError::Internal(format!("unique constraint field '{f}' has no column")))
            })
            .collect()
    };
    let mut ops = Vec::new();
    for item in &removed {
        ops.push(DdlOp::DropUniqueKey {
            table: table.to_owned(),
            columns: columns(item)?,
        });
    }
    let mut created = Vec::new();
    for (i, item) in &added {
        let columns = columns(item)?;
        created.push((*i, columns.clone()));
        ops.push(DdlOp::CreateUniqueKey {
            table: table.to_owned(),
            columns,
        });
    }
    match engine::apply(tenant_tx(tx)?, lock_timeout, &ops).await {
        Ok(()) => Ok(()),
        Err(StorageError::DuplicateKey { columns }) => {
            let (i, item) = created
                .iter()
                .find(|(_, c)| *c == columns)
                .map(|(i, _)| (*i, &new[*i]))
                .ok_or_else(|| WriteError::Internal("a duplicate key no item names".into()))?;
            let names: Vec<String> = item.iter().map(|f| format!("'{f}'")).collect();
            Err(WriteError::field(FieldError::new(
                &format!("{ATTRIBUTE}/{i}"),
                "unique",
                format!(
                    "Fields {} have duplicate values; remove them before making them unique",
                    names.join(", ")
                ),
            )))
        }
        Err(e) => Err(storage_error(e, table, None)),
    }
}

/// The field-delete guard's refusal (`409` `IN_USE`) when an item of collection `collection`
/// names field `field`.
pub async fn naming(tx: &mut Tx<'_, '_>, collection: Uuid, field: &str) -> Result<Option<Vec<String>>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let query = sqlx::query_scalar::<_, Option<Value>>(
        "SELECT unique_constraints FROM collection WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant.as_uuid())
    .bind(collection);
    let stored: Option<Option<Value>> = on_conn!(tx, |conn| query.fetch_optional(conn).await)?;
    let mut record = Record::new();
    record.insert(ATTRIBUTE.into(), stored.flatten().unwrap_or(Value::Null));
    Ok(items(&record)
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.iter().any(|f| f == field)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        let mut r = Record::new();
        r.insert(ATTRIBUTE.into(), value);
        r
    }

    #[test]
    fn items_read_the_contract_shape() {
        assert_eq!(items(&Record::new()), Some(vec![]));
        assert_eq!(items(&record(Value::Null)), Some(vec![]));
        assert_eq!(
            items(&record(json!([{"fields": ["a", "b"]}]))),
            Some(vec![vec!["a".to_owned(), "b".to_owned()]])
        );
        for bad in [
            json!({}),
            json!([{"fields": "a"}]),
            json!([{"fields": ["a"], "x": 1}]),
            json!([["a"]]),
        ] {
            assert_eq!(items(&record(bad.clone())), None, "{bad}");
        }
    }

    #[test]
    fn null_is_empty_and_system_collections_take_none() {
        let mut body = record(Value::Null);
        assert!(normalize(true, true, false, &mut body).is_ok());
        assert_eq!(body[ATTRIBUTE], json!([]));
        let mut created = Record::new();
        assert!(normalize(true, true, true, &mut created).is_ok());
        assert_eq!(created[ATTRIBUTE], json!([]));
        let mut system = record(json!([{"fields": ["email"]}]));
        assert!(matches!(
            normalize(false, true, false, &mut system),
            Err(WriteError::Forbidden(_))
        ));
        assert!(normalize(false, false, false, &mut system).is_ok());
        assert!(normalize(false, true, false, &mut record(json!([]))).is_ok());
    }
}
