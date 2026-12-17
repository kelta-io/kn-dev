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
use core_model::spec::audit_fields;
use core_model::{SystemCollectionRegistry, UniqueItem, UniqueScope};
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

/// The items of `record`'s `uniqueConstraints`, each its field names and scope (absent is
/// `node`, kn-dev spec p9/03 R31); `None` when the value is not the contract's shape (the
/// validator reports it).
pub fn items(record: &Record) -> Option<Vec<UniqueItem>> {
    match record.get(ATTRIBUTE) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let object = item.as_object()?;
                if object.keys().any(|k| k != "fields" && k != "scope") {
                    return None;
                }
                let scope = match object.get("scope") {
                    None | Some(Value::Null) => UniqueScope::default(),
                    Some(value) => UniqueScope::parse(value.as_str()?)?,
                };
                let fields = object
                    .get("fields")?
                    .as_array()?
                    .iter()
                    .map(|f| f.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()?;
                Some(UniqueItem { fields, scope })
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

/// `name`, `type`, `column_name`, `encrypted`, `classification`, `required` of a `field` row.
type FieldRow = (String, String, Option<String>, bool, Option<String>, Option<bool>);

/// One field of the collection as an item may name it.
pub(crate) struct Named {
    pub(crate) column: Option<String>,
    pub(crate) storage: Option<StorageType>,
    /// The column's type (kn-dev spec p2/48 R3: a range key takes a few).
    pub(crate) column_type: Option<kn_db::ColumnType>,
    /// Spec p2/21 R13: a sealed value has no index.
    pub(crate) protected: bool,
    /// The field's `required` (an audit field always has a value).
    pub(crate) required: bool,
}

/// The collection's fields by name: its stored rows, and on create the audit fields its effect
/// adds.
pub(crate) async fn fields_of(
    tx: &mut Tx<'_, '_>,
    catalog: &FieldTypeCatalog,
    collection: Option<Uuid>,
) -> Result<HashMap<String, Named>, WriteError> {
    let mut named = HashMap::new();
    let storage = |type_key: &str| catalog.get(type_key).and_then(|e| e.storage_type);
    let column_type = |type_key: &str| catalog.get(type_key).and_then(core_storage::plan::column_type);
    if let Some((id, tenant)) = collection.zip(tx.tenant()) {
        let query = sqlx::query_as::<_, FieldRow>(
            "SELECT name, type, column_name, encrypted, classification, required FROM field \
             WHERE tenant_id = $1 AND collection_id = $2",
        )
        .bind(tenant.as_uuid())
        .bind(id);
        let rows: Vec<FieldRow> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
        let audit: BTreeSet<String> = audit_fields().iter().map(|a| a.name.clone()).collect();
        for (name, type_key, column, encrypted, classification, required) in rows {
            named.insert(
                name.clone(),
                Named {
                    column,
                    storage: storage(&type_key),
                    column_type: column_type(&type_key),
                    protected: encrypted || classification.as_deref() == Some("secret"),
                    required: required == Some(true) || audit.contains(&name),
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
                    column_type: column_type(&spec.type_key),
                    protected: false,
                    required: true,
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
            "uniqueConstraints is a list of {\"fields\": [names], \"scope\": \"node\" or \"tenant\"}",
        )]);
    };
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let fields = fields_of(tx, catalog, collection).await?;
    let mut errors = Vec::new();
    let mut sets: Vec<BTreeSet<&str>> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let item = &item.fields;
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
            if fields.get(field).is_some_and(|f| f.storage == Some(StorageType::Money)) {
                // Kn-dev spec p10/03 R8: no known job needs a unique amount.
                errors.push(FieldError::new(
                    &pointer,
                    "moneyKey",
                    format!("Field '{field}' of '{name}' is a MONEY field, which a unique constraint cannot name"),
                ));
                continue;
            }
            let usable = fields.get(field).is_some_and(|f| {
                f.column.is_some()
                    && !f.protected
                    && !matches!(f.storage, Some(StorageType::Vector | StorageType::Bytes) | None)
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
    // An item whose scope changed is a new index too (kn-dev spec p9/03 R31).
    let added: Vec<(usize, &UniqueItem)> = new.iter().enumerate().filter(|(_, n)| !old.contains(n)).collect();
    let removed: Vec<&UniqueItem> = old.iter().filter(|o| !new.contains(o)).collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(());
    }
    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
    let fields = fields_of(tx, &catalog, Some(collection)).await?;
    let columns = |item: &UniqueItem| -> Result<Vec<String>, WriteError> {
        item.fields
            .iter()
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
            scope: core_storage::plan::unique_scope(item.scope),
        });
    }
    let mut created = Vec::new();
    for (i, item) in &added {
        let columns = columns(item)?;
        created.push((*i, columns.clone()));
        ops.push(DdlOp::CreateUniqueKey {
            table: table.to_owned(),
            columns,
            scope: core_storage::plan::unique_scope(item.scope),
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
            let names: Vec<String> = item.fields.iter().map(|f| format!("'{f}'")).collect();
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
            Some(vec![UniqueItem {
                fields: vec!["a".to_owned(), "b".to_owned()],
                scope: UniqueScope::Node,
            }])
        );
        assert_eq!(
            items(&record(json!([{"fields": ["a"], "scope": "tenant"}]))).map(|i| i[0].scope),
            Some(UniqueScope::Tenant)
        );
        for bad in [
            json!({}),
            json!([{"fields": "a"}]),
            json!([{"fields": ["a"], "x": 1}]),
            json!([{"fields": ["a"], "scope": "branch"}]),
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
