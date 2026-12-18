//! A collection's `rangeKeys` (kn-dev spec p2/48 → Behavior): no two records with equal key values
//! may cover overlapping dates. Modelled on [`crate::unique_constraints`], called by
//! [`crate::collections`]' hooks:
//!
//! - [`normalize`] (stage 6): `null` is `[]`; a system collection takes none (`403`).
//! - [`problems`] (stage 8): every item has distinct fields of the collection that have a column,
//!   are not protected and have a type a gist index can compare (R3), `from` and `to` of one date
//!   type, `from` required (R4); no item repeats another; at most the setting's items (R2).
//! - [`apply`] (stage 10b): the difference between the old and new items becomes
//!   `CreateRangeKey` / `DropRangeKey` in the write's DDL session; rows that already overlap
//!   answer `400` `rangeOverlap` on the item (R10).
//! - [`validate_record`]: a record write whose `to` is not after `from` answers `400`
//!   `rangeInverted` before the database sees it (R6). There is no other application check: the
//!   exclusion constraint is the one authority (R14).
//!
//! The items' names are `x-kn-ref`s (`restrict`, spec p2/08 G2): a field an item names cannot be
//! deleted, which the config graph enforces (`409 IN_USE`).

use std::collections::BTreeSet;
use std::time::Duration;

use core_model::{Collection, RangeItem, RangeKind, SystemCollectionRegistry, UniqueScope};
use core_storage::engine::{self, StorageError};
use kn_db::ColumnType;
use kn_db::ddl::RANGE_KEY_MAX_COLUMNS;
use kn_db::{DdlOp, TenantTx};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{invalid, storage_error, tenant_tx};
use crate::error::{FieldError, WriteError};
use crate::store::{Record, Tx};
use crate::unique_constraints::{Named, fields_of};

/// The attribute.
pub const ATTRIBUTE: &str = "rangeKeys";

/// The setting: how many items one collection can hold (R2).
pub const MAX_PER_COLLECTION: &str = "metadata.range-keys.max-per-collection";
/// The seeded default of [`MAX_PER_COLLECTION`], used only when the setting cannot be read.
pub const DEFAULT_MAX_PER_COLLECTION: u64 = 4;

/// The code of an item whose `from` and `to` are not both `DATE` or both `DATETIME`, or that names
/// a field a gist index cannot compare.
pub const TYPE: &str = "rangeKeyType";
/// The code of an item whose `from` field is not `required`.
pub const FROM_REQUIRED: &str = "rangeKeyFromRequired";
/// The code of an item the existing rows already overlap.
pub const OVERLAP: &str = "rangeOverlap";
/// The code of a record whose `to` is not after `from`.
pub const INVERTED: &str = "rangeInverted";

/// The items of `record`'s `rangeKeys`; `None` when the value is not the contract's shape (the
/// validator reports it).
pub fn items(record: &Record) -> Option<Vec<RangeItem>> {
    match record.get(ATTRIBUTE) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let object = item.as_object()?;
                if object
                    .keys()
                    .any(|k| !matches!(k.as_str(), "key" | "from" | "to" | "scope"))
                {
                    return None;
                }
                let scope = match object.get("scope") {
                    None | Some(Value::Null) => UniqueScope::default(),
                    Some(value) => UniqueScope::parse(value.as_str()?)?,
                };
                let key = object
                    .get("key")?
                    .as_array()?
                    .iter()
                    .map(|f| f.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()?;
                Some(RangeItem {
                    key,
                    from: object.get("from")?.as_str()?.to_owned(),
                    to: object.get("to")?.as_str()?.to_owned(),
                    scope,
                })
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
            "A system collection takes no range key: its storage comes from its package".into(),
        ));
    }
    if empty {
        body.insert(ATTRIBUTE.into(), Value::Array(Vec::new()));
    }
    Ok(())
}

/// Whether a column of type `column_type` has a btree-gist equality operator and no more than a
/// scalar's meaning (R3): text, integer, bigint, numeric, boolean, date, timestamptz, uuid (a
/// lookup).
fn comparable(column_type: ColumnType) -> bool {
    matches!(
        column_type,
        ColumnType::Text
            | ColumnType::Integer
            | ColumnType::BigInt
            | ColumnType::Numeric { .. }
            | ColumnType::Boolean
            | ColumnType::Date
            | ColumnType::Timestamptz
            | ColumnType::Uuid
    )
}

/// The range type of a field: `DATE` or `DATETIME`.
fn kind_of(field: &Named) -> Option<RangeKind> {
    match field.column_type? {
        ColumnType::Date => Some(RangeKind::Date),
        ColumnType::Timestamptz => Some(RangeKind::DateTime),
        _ => None,
    }
}

/// Stage 8: every problem of `after`'s items, all at once. `limit` is
/// [`MAX_PER_COLLECTION`].
pub async fn problems(
    tx: &mut Tx<'_, '_>,
    catalog: &core_catalogs::FieldTypeCatalog,
    collection: Option<Uuid>,
    name: &str,
    after: &Record,
    limit: u64,
) -> Result<Vec<FieldError>, WriteError> {
    let Some(items) = items(after) else {
        return Ok(vec![invalid(
            ATTRIBUTE,
            "rangeKeys is a list of {\"key\": [names], \"from\": name, \"to\": name, \"scope\": \"node\" or \"tenant\"}",
        )]);
    };
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let fields = fields_of(tx, catalog, collection).await?;
    let mut errors = Vec::new();
    if u64::try_from(items.len()).unwrap_or(u64::MAX) > limit {
        errors.push(
            invalid(
                ATTRIBUTE,
                format!("A collection can hold at most {limit} range keys ({MAX_PER_COLLECTION})"),
            )
            .with_meta(Map::from_iter([("limit".to_owned(), json!(limit))])),
        );
    }
    for (i, item) in items.iter().enumerate() {
        let at = |member: &str| format!("{ATTRIBUTE}/{i}{member}");
        if item.key.len() > RANGE_KEY_MAX_COLUMNS {
            errors.push(invalid(
                &at("/key"),
                format!("A range key names at most {RANGE_KEY_MAX_COLUMNS} key fields"),
            ));
        }
        // Every name is distinct: no key field twice, and `from` and `to` are neither a key
        // field nor each other.
        let mut seen = BTreeSet::new();
        let members = item
            .key
            .iter()
            .enumerate()
            .map(|(j, f)| (at(&format!("/key/{j}")), f.as_str(), true))
            .chain([
                (at("/from"), item.from.as_str(), false),
                (at("/to"), item.to.as_str(), false),
            ]);
        for (pointer, field, key) in members {
            if !seen.insert(field) {
                errors.push(invalid(&pointer, format!("Field '{field}' is listed twice")));
                continue;
            }
            if fields
                .get(field)
                .is_some_and(|f| f.storage == Some(core_catalogs::StorageType::Money))
            {
                // Kn-dev spec p10/03 R8: no known job needs a ranged or unique amount.
                errors.push(FieldError::new(
                    &pointer,
                    "moneyKey",
                    format!("Field '{field}' of '{name}' is a MONEY field, which a range key cannot name"),
                ));
                continue;
            }
            let usable = fields.get(field).filter(|f| f.column.is_some() && !f.protected);
            match usable.and_then(|f| f.column_type) {
                Some(column_type) if comparable(column_type) => {
                    // `from` and `to` are dates; a key field is any comparable scalar.
                    if !key && !matches!(column_type, ColumnType::Date | ColumnType::Timestamptz) {
                        errors.push(FieldError::new(
                            &pointer,
                            TYPE,
                            format!("Field '{field}' of '{name}' must be a DATE or DATETIME field"),
                        ));
                    }
                }
                _ => errors.push(FieldError::new(
                    &pointer,
                    TYPE,
                    format!("Field '{field}' cannot be part of a range key of '{name}'"),
                )),
            }
        }
        let (from, to) = (fields.get(&item.from), fields.get(&item.to));
        if let (Some(from), Some(to)) = (from, to)
            && let (Some(a), Some(b)) = (kind_of(from), kind_of(to))
            && a != b
        {
            errors.push(FieldError::new(
                &at(""),
                TYPE,
                "'from' and 'to' must both be DATE fields or both be DATETIME fields",
            ));
        }
        if let Some(from) = from
            && kind_of(from).is_some()
            && !from.required
        {
            errors.push(FieldError::new(
                &at("/from"),
                FROM_REQUIRED,
                format!(
                    "Field '{}' must be required: a range key's 'from' cannot be empty",
                    item.from
                ),
            ));
        }
        if let Some(k) = items[..i].iter().position(|earlier| earlier == item) {
            errors.push(invalid(&at(""), format!("Range key {i} repeats range key {k}")));
        }
    }
    Ok(errors)
}

/// Check the existing rows of a collection for the keys its plan proposes adding. A key with a
/// field that is not yet stored is checked when it is applied after the field has been created.
pub async fn plan_problems(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    collection: &str,
    before: &Record,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    if registry.get(collection).is_some() {
        return Ok(Vec::new());
    }
    let (Some(old), Some(new)) = (items(before), items(after)) else {
        return Ok(Vec::new());
    };
    let added: Vec<_> = new.iter().enumerate().filter(|(_, item)| !old.contains(item)).collect();
    if added.is_empty() {
        return Ok(Vec::new());
    }
    let Some(stored) = core_storage::definition::load_by_name(tx, collection, false).await? else {
        return Ok(Vec::new());
    };
    let mut write = Tx::Tenant(tx);
    let catalog = crate::fields::tenant_catalog(registry, &mut write).await?;
    let fields = fields_of(&mut write, &catalog, Some(stored.id)).await?;
    let mut errors = Vec::new();
    for (i, item) in added {
        let Some(key) = item
            .key
            .iter()
            .map(|name| {
                let field = fields.get(name)?;
                (!field.protected && field.column_type.is_some_and(comparable))
                    .then_some(field.column.as_ref()?)
                    .cloned()
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let (Some(from), Some(to)) = (fields.get(&item.from), fields.get(&item.to)) else {
            continue;
        };
        let (Some(from_col), Some(to_col), Some(kind)) = (&from.column, &to.column, kind_of(from)) else {
            continue;
        };
        if from.protected || to.protected || kind_of(to) != Some(kind) {
            continue;
        }
        let kind = match kind {
            RangeKind::Date => kn_db::RangeKind::Date,
            RangeKind::DateTime => kn_db::RangeKind::DateTime,
        };
        let scope = core_storage::plan::unique_scope(item.scope);
        let (inverted, overlaps) =
            engine::range_conflicts(tenant_tx(&mut write)?, collection, &key, from_col, to_col, kind, scope).await?;
        if inverted {
            errors.push(FieldError::new(
                &format!("{ATTRIBUTE}/{i}"),
                INVERTED,
                "Existing records have inverted periods; fix them before adding the range key",
            ));
        } else if overlaps {
            errors.push(FieldError::new(
                &format!("{ATTRIBUTE}/{i}"),
                OVERLAP,
                "Existing records have overlapping periods; fix them before adding the range key",
            ));
        }
    }
    Ok(errors)
}

/// Stage 10b: creates the constraints of `after`'s new items and drops those of `before`'s
/// removed ones, in the write's DDL session on `table`.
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
    let added: Vec<(usize, &RangeItem)> = new.iter().enumerate().filter(|(_, n)| !old.contains(n)).collect();
    let removed: Vec<&RangeItem> = old.iter().filter(|o| !new.contains(o)).collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(());
    }
    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
    let fields = fields_of(tx, &catalog, Some(collection)).await?;
    let column = |f: &str| -> Result<String, WriteError> {
        fields
            .get(f)
            .and_then(|n| n.column.clone())
            .ok_or_else(|| WriteError::Internal(format!("range key field '{f}' has no column")))
    };
    let parts = |item: &RangeItem| -> Result<(Vec<String>, String, String, kn_db::RangeKind), WriteError> {
        let kind = fields
            .get(&item.from)
            .and_then(kind_of)
            .map(|k| match k {
                RangeKind::Date => kn_db::RangeKind::Date,
                RangeKind::DateTime => kn_db::RangeKind::DateTime,
            })
            .ok_or_else(|| WriteError::Internal(format!("range key field '{}' is not a date", item.from)))?;
        Ok((
            item.key.iter().map(|f| column(f)).collect::<Result<_, _>>()?,
            column(&item.from)?,
            column(&item.to)?,
            kind,
        ))
    };
    let mut ops = Vec::new();
    for item in &removed {
        // A removed item whose field was already dropped cannot be parsed: its constraint went
        // with the column.
        let Ok((key, from, to, kind)) = parts(item) else {
            continue;
        };
        ops.push(DdlOp::DropRangeKey {
            table: table.to_owned(),
            key,
            from,
            to,
            kind,
            scope: core_storage::plan::unique_scope(item.scope),
        });
    }
    let mut created = Vec::new();
    for (i, item) in &added {
        let (key, from, to, kind) = parts(item)?;
        created.push((*i, key.clone(), from.clone(), to.clone()));
        ops.push(DdlOp::CreateRangeKey {
            table: table.to_owned(),
            key,
            from,
            to,
            kind,
            scope: core_storage::plan::unique_scope(item.scope),
        });
    }
    match engine::apply(tenant_tx(tx)?, lock_timeout, &ops).await {
        Ok(()) => Ok(()),
        Err(StorageError::Overlap {
            key,
            from,
            to,
            inverted,
        }) => {
            let (i, item) = created
                .iter()
                .find(|(_, k, f, t)| *k == key && *f == from && *t == to)
                .map(|(i, ..)| (*i, &new[*i]))
                .ok_or_else(|| WriteError::Internal("an overlap no range key names".into()))?;
            let names: Vec<String> = item
                .key
                .iter()
                .chain([&item.from, &item.to])
                .map(|f| format!("'{f}'"))
                .collect();
            let (code, detail) = if inverted {
                (
                    INVERTED,
                    "have rows whose end is before their start; fix them before adding the key",
                )
            } else {
                (OVERLAP, "have overlapping periods; fix them before adding the key")
            };
            Err(WriteError::field(FieldError::new(
                &format!("{ATTRIBUTE}/{i}"),
                code,
                format!("Fields {} {detail}", names.join(", ")),
            )))
        }
        Err(e) => Err(storage_error(e, table, None)),
    }
}

/// Kn-dev spec p2/48 R6: the errors of a record write whose `to` is not after `from`, judged on
/// the record the write leaves (`body` over `stored`) and only for a range key whose `from` or `to`
/// the write sets. A `DATE` range is closed, so `to == from` is one day; a `DATETIME` range is
/// half-open, so `to == from` is empty and refused.
pub fn validate_record(collection: &Collection, body: &Record, stored: Option<&Record>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    for key in &collection.range_keys {
        if !body.contains_key(&key.from) && !body.contains_key(&key.to) {
            continue;
        }
        let value = |field: &str| {
            body.get(field)
                .or_else(|| stored.and_then(|s| s.get(field)))
                .and_then(Value::as_str)
        };
        let (Some(from), Some(to)) = (value(&key.from), value(&key.to)) else {
            continue;
        };
        let inverted = match key.kind {
            RangeKind::Date => to < from,
            RangeKind::DateTime => match (from.parse::<jiff::Timestamp>(), to.parse::<jiff::Timestamp>()) {
                (Ok(from), Ok(to)) => to <= from,
                // Not a timestamp: the field's type check reports it.
                _ => false,
            },
        };
        if inverted {
            let relation = match key.kind {
                RangeKind::Date => "must not be before",
                RangeKind::DateTime => "must be after",
            };
            errors.push(FieldError::new(
                &key.to,
                INVERTED,
                format!("Field '{}' {relation} '{}'", key.to, key.from),
            ));
        }
    }
    errors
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
            items(&record(json!([{"key": ["a", "b"], "from": "f", "to": "t"}]))),
            Some(vec![RangeItem {
                key: vec!["a".to_owned(), "b".to_owned()],
                from: "f".to_owned(),
                to: "t".to_owned(),
                scope: UniqueScope::Node,
            }])
        );
        assert_eq!(
            items(&record(json!([{"key": [], "from": "f", "to": "t", "scope": "tenant"}]))).map(|i| i[0].scope),
            Some(UniqueScope::Tenant)
        );
        for bad in [
            json!({}),
            json!([{"from": "f", "to": "t"}]),
            json!([{"key": "a", "from": "f", "to": "t"}]),
            json!([{"key": [], "from": "f"}]),
            json!([{"key": [], "from": "f", "to": 1}]),
            json!([{"key": [], "from": "f", "to": "t", "x": 1}]),
            json!([{"key": [], "from": "f", "to": "t", "scope": "branch"}]),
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
        let mut system = record(json!([{"key": [], "from": "f", "to": "t"}]));
        assert!(matches!(
            normalize(false, true, false, &mut system),
            Err(WriteError::Forbidden(_))
        ));
        assert!(normalize(false, false, false, &mut system).is_ok());
        assert!(normalize(false, true, false, &mut record(json!([]))).is_ok());
    }
}
