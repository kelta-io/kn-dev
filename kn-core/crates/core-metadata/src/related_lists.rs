//! A collection's `relatedLists` and `keyFields` (kn-dev spec p8/23 R1, R2, R8), called by
//! [`crate::collections`]' hooks:
//!
//! - [`normalize`] (stage 6): `null` is `[]`; a system collection takes none from an API caller.
//! - [`problems`] (stage 8): every list names a reference field of a user collection that
//!   targets this one, once; its columns and sort field are fields of the child; every key field
//!   is an active field of this collection that is not of a long type and not protected. Each
//!   refusal carries the member's pointer and its own code.
//!
//! The config graph's restrict edges (`related-lists.v1`, `key-fields.v1` `x-kn-ref`s) keep a
//! named field or collection from being deleted.

use std::collections::{BTreeMap, BTreeSet};

use core_model::SystemCollectionRegistry;
use core_model::kernel::{COLLECTIONS, FIELDS};
use serde_json::Value;
use uuid::Uuid;

use crate::definitions::{flag, invalid, text, uuid};
use crate::error::{FieldError, WriteError};
use crate::store::{self, Record, Tx};

/// The `relatedLists` attribute.
pub const RELATED_LISTS: &str = "relatedLists";
/// The `keyFields` attribute.
pub const KEY_FIELDS: &str = "keyFields";

/// `400`: the list's `field` (or `collection`) is no field of the child.
pub const FIELD_UNKNOWN: &str = "relatedListFieldUnknown";
/// `400`: the list's field does not reference this collection.
pub const TARGET_MISMATCH: &str = "relatedListTargetMismatch";
/// `400`: the same collection and field are listed twice.
pub const DUPLICATE: &str = "relatedListDuplicate";
/// `400`: a column or the sort field is no field of the child.
pub const COLUMN_UNKNOWN: &str = "relatedListColumnUnknown";
/// `400`: an entry's `visibleWhen` is not a BOOLEAN formula over this collection's fields.
pub const WHEN_INVALID: &str = "relatedListWhenInvalid";
const VISIBLE_WHEN: &str = "visibleWhen";
/// `400`: `onCreate` without `edit.create` (kn-dev spec p8/32 R4).
pub const ON_CREATE_INVALID: &str = "relatedListOnCreateInvalid";
/// `400`: a key field is unknown, inactive, of a long type or protected.
pub const KEY_FIELD_INVALID: &str = "keyFieldInvalid";

/// Field types a header strip cannot show in one line (kn-ui-core's `LONG_TYPES`).
pub const LONG_TYPES: [&str; 6] = ["TEXT", "RICH_TEXT", "JSON", "ARRAY", "ENTITLEMENTS", "GEOLOCATION"];

/// The items of `record`'s `relatedLists`: objects only; `None` when the value is not an array.
pub fn items(record: &Record) -> Option<Vec<&serde_json::Map<String, Value>>> {
    match record.get(RELATED_LISTS) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(Value::as_object).collect(),
        Some(_) => None,
    }
}

/// The names in `record`'s `keyFields`; `None` when the value is not an array of strings.
pub fn key_fields(record: &Record) -> Option<Vec<&str>> {
    match record.get(KEY_FIELDS) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(Value::as_str).collect(),
        Some(_) => None,
    }
}

/// Stage 6: `null` (or absent on create) is stored as `[]`; a non-empty value on a system
/// collection from an API caller is refused.
pub fn normalize(user: bool, api: bool, creating: bool, body: &mut Record) -> Result<(), WriteError> {
    for attribute in [RELATED_LISTS, KEY_FIELDS] {
        let empty = match body.get(attribute) {
            None => {
                if creating {
                    body.insert(attribute.into(), Value::Array(Vec::new()));
                }
                continue;
            }
            Some(Value::Null) => true,
            Some(Value::Array(items)) => items.is_empty(),
            Some(_) => false,
        };
        if !user && !empty && api {
            return Err(WriteError::Forbidden(
                "A system collection takes no related lists or key fields: its record page comes from its package"
                    .into(),
            ));
        }
        if empty {
            body.insert(attribute.into(), Value::Array(Vec::new()));
        }
    }
    Ok(())
}

/// What a field row says to the checks.
pub(crate) struct Facts {
    pub(crate) active: bool,
    /// The field's `relationshipType` is set (a `LOOKUP` or `MASTER_DETAIL`).
    pub(crate) reference: bool,
    pub(crate) target: Option<String>,
    pub(crate) system_maintained: bool,
    pub(crate) field_type: String,
    pub(crate) protected: bool,
}

fn facts(row: &Record) -> (String, Facts) {
    (
        text(row, "name").unwrap_or_default().to_owned(),
        Facts {
            active: row.get("active").and_then(Value::as_bool).unwrap_or(true),
            reference: row.get("relationshipType").is_some_and(|v| !v.is_null()),
            target: text(row, "referenceTarget").map(str::to_owned),
            system_maintained: flag(row, "systemMaintained"),
            field_type: text(row, "fieldType").unwrap_or_default().to_owned(),
            protected: crate::protection::is_protected(row),
        },
    )
}

async fn fields_by_id(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    collection: Uuid,
) -> Result<BTreeMap<String, Facts>, WriteError> {
    let fields = registry
        .get(FIELDS)
        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
    let rows = store::find_by(tx, fields, "collectionId", &Value::String(collection.to_string())).await?;
    Ok(rows.iter().map(facts).collect())
}

/// Stage 8: every problem of `after`'s `relatedLists` and `keyFields`, all at once.
pub async fn problems(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    after: &Record,
    changed_lists: bool,
    changed_keys: bool,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    // The documents' own schemas (limits, members, types) first; the checks below need the shape.
    let null = Value::Null;
    if changed_lists {
        errors.extend(crate::theme::shape(
            RELATED_LISTS,
            core_model::protocol::RELATED_LISTS_SCHEMA_ID,
            after.get(RELATED_LISTS).unwrap_or(&null),
        ));
    }
    if changed_keys {
        errors.extend(crate::theme::shape(
            KEY_FIELDS,
            core_model::protocol::KEY_FIELDS_SCHEMA_ID,
            after.get(KEY_FIELDS).unwrap_or(&null),
        ));
    }
    if !errors.is_empty() {
        return Ok(errors);
    }
    let name = text(after, "name").unwrap_or_default().to_owned();
    let id = uuid(after, "id");
    let own = match id {
        Some(id) if tx.tenant().is_some() => fields_by_id(tx, registry, id).await?,
        _ => BTreeMap::new(),
    };
    if changed_keys {
        match key_fields(after) {
            None => errors.push(invalid(KEY_FIELDS, "keyFields is a list of field names")),
            Some(names) => {
                let mut seen = BTreeSet::new();
                for (i, field) in names.iter().enumerate() {
                    let pointer = format!("{KEY_FIELDS}/{i}");
                    let usable = own.get(*field).is_some_and(|facts| {
                        facts.active && !LONG_TYPES.contains(&facts.field_type.as_str()) && !facts.protected
                    });
                    if !usable {
                        errors.push(FieldError::new(
                            &pointer,
                            KEY_FIELD_INVALID,
                            format!(
                                "Field '{field}' cannot be a key field of '{name}': it must be an active field that \
                                 is not protected and not of a long type"
                            ),
                        ));
                    } else if !seen.insert(*field) {
                        errors.push(FieldError::new(
                            &pointer,
                            KEY_FIELD_INVALID,
                            format!("Field '{field}' is listed twice"),
                        ));
                    }
                }
            }
        }
    }
    if !changed_lists {
        return Ok(errors);
    }
    let Some(lists) = items(after) else {
        errors.push(invalid(
            RELATED_LISTS,
            "relatedLists is a list of {\"collection\", \"field\", …} objects",
        ));
        return Ok(errors);
    };
    errors.extend(on_create_problems(&lists));
    if lists.is_empty() || tx.tenant().is_none() {
        return Ok(errors);
    }
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let mut children: BTreeMap<String, Option<BTreeMap<String, Facts>>> = BTreeMap::new();
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for (i, list) in lists.iter().enumerate() {
        let at = |member: &str| format!("{RELATED_LISTS}/{i}/{member}");
        let child = list.get("collection").and_then(Value::as_str).unwrap_or_default();
        let field = list.get("field").and_then(Value::as_str).unwrap_or_default();
        if !children.contains_key(child) {
            let rows = store::find_by(tx, collections, "name", &Value::String(child.to_owned())).await?;
            let row = rows.iter().find(|row| !flag(row, "systemCollection"));
            let loaded = match row.and_then(|row| uuid(row, "id")) {
                Some(row_id) if Some(row_id) == id => {
                    Some(own.iter().map(|(k, v)| (k.clone(), clone_facts(v))).collect())
                }
                Some(row_id) => Some(fields_by_id(tx, registry, row_id).await?),
                None => None,
            };
            children.insert(child.to_owned(), loaded);
        }
        let Some(Some(child_fields)) = children.get(child) else {
            errors.push(FieldError::new(
                &at("collection"),
                FIELD_UNKNOWN,
                format!("Collection '{child}' is not a collection of this tenant"),
            ));
            continue;
        };
        match child_fields.get(field) {
            Some(facts) if facts.active && facts.reference && !facts.system_maintained => {
                if facts.target.as_deref() != Some(name.as_str()) {
                    errors.push(FieldError::new(
                        &at("field"),
                        TARGET_MISMATCH,
                        format!("Field '{field}' of '{child}' does not reference '{name}'"),
                    ));
                }
            }
            Some(_) => errors.push(FieldError::new(
                &at("field"),
                TARGET_MISMATCH,
                format!("Field '{field}' of '{child}' is not an active reference field"),
            )),
            None => errors.push(FieldError::new(
                &at("field"),
                FIELD_UNKNOWN,
                format!("Collection '{child}' has no field '{field}'"),
            )),
        }
        if !seen.insert((child, field)) {
            errors.push(FieldError::new(
                &format!("{RELATED_LISTS}/{i}"),
                DUPLICATE,
                format!("'{child}.{field}' is listed twice"),
            ));
        }
        let columns = list.get("columns").and_then(Value::as_array).into_iter().flatten();
        for (k, column) in columns.enumerate() {
            let column = column.as_str().unwrap_or_default();
            if !child_fields.get(column).is_some_and(|facts| facts.active) {
                errors.push(FieldError::new(
                    &format!("{RELATED_LISTS}/{i}/columns/{k}"),
                    COLUMN_UNKNOWN,
                    format!("Collection '{child}' has no active field '{column}'"),
                ));
            }
        }
        if let Some(sort) = list.get("sortField").and_then(Value::as_str)
            && !child_fields.get(sort).is_some_and(|facts| facts.active)
        {
            errors.push(FieldError::new(
                &at("sortField"),
                COLUMN_UNKNOWN,
                format!("Collection '{child}' has no active field '{sort}'"),
            ));
        }
    }
    Ok(errors)
}

/// Kn-dev spec p8/32 R4: a list the create page offers adds rows.
fn on_create_problems(lists: &[&serde_json::Map<String, Value>]) -> Vec<FieldError> {
    let flag = |value: Option<&Value>| value.and_then(Value::as_bool) == Some(true);
    lists
        .iter()
        .enumerate()
        .filter(|(_, list)| flag(list.get("onCreate")) && !flag(list.get("edit").and_then(|edit| edit.get("create"))))
        .map(|(i, _)| {
            FieldError::new(
                &format!("{RELATED_LISTS}/{i}/onCreate"),
                ON_CREATE_INVALID,
                "A list on the create page adds rows: set edit.create",
            )
        })
        .collect()
}

fn clone_facts(f: &Facts) -> Facts {
    Facts {
        active: f.active,
        reference: f.reference,
        target: f.target.clone(),
        system_maintained: f.system_maintained,
        field_type: f.field_type.clone(),
        protected: f.protected,
    }
}

/// Kn-dev spec p8/24 R19: each entry's `visibleWhen` is a BOOLEAN formula over the parent
/// collection `name` that reads no protected field.
pub(crate) async fn when_problems(
    settings: &kn_settings::Settings,
    context: &crate::hooks::HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    for (i, list) in items(after).into_iter().flatten().enumerate() {
        let Some(expression) = list.get(VISIBLE_WHEN).and_then(Value::as_str) else {
            continue;
        };
        let problem = crate::record_actions::when_problem(settings, context, tx, name, expression, true).await?;
        if let Some((detail, diagnostics)) = problem {
            errors.push(
                FieldError::new(&format!("{RELATED_LISTS}/{i}/{VISIBLE_WHEN}"), WHEN_INVALID, detail)
                    .with_meta(serde_json::Map::from_iter([("diagnostics".to_owned(), diagnostics)])),
            );
        }
    }
    Ok(errors)
}

/// The active fields of user collection `name` by name, `None` when no user collection has it.
pub(crate) async fn user_fields(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<BTreeMap<String, Facts>>, WriteError> {
    if tx.tenant().is_none() {
        return Ok(None);
    }
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let rows = store::find_by(tx, collections, "name", &Value::String(name.to_owned())).await?;
    let Some(id) = rows
        .iter()
        .find(|row| !flag(row, "systemCollection"))
        .and_then(|row| uuid(row, "id"))
    else {
        return Ok(None);
    };
    Ok(Some(fields_by_id(tx, registry, id).await?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        value.as_object().cloned().unwrap()
    }

    /// R1, R8: a create stores `[]` for an absent member, `null` is `[]`, and a system collection
    /// takes none from an API caller (its record page comes from its package).
    #[test]
    fn normalize_defaults_to_empty_and_refuses_a_system_collection() {
        let mut body = record(json!({}));
        normalize(true, true, true, &mut body).unwrap();
        assert_eq!(body["relatedLists"], json!([]));
        assert_eq!(body["keyFields"], json!([]));

        let mut body = record(json!({"relatedLists": null, "keyFields": ["a"]}));
        normalize(true, true, false, &mut body).unwrap();
        assert_eq!(body["relatedLists"], json!([]));
        assert_eq!(body["keyFields"], json!(["a"]));

        let mut body = record(json!({}));
        normalize(true, true, false, &mut body).unwrap();
        assert!(body.is_empty(), "an update without the members leaves them alone");

        let mut body = record(json!({"keyFields": ["a"]}));
        assert!(normalize(false, true, false, &mut body).is_err());
        let mut body = record(json!({"keyFields": ["a"]}));
        assert!(
            normalize(false, false, false, &mut body).is_ok(),
            "a package may ship them"
        );
        let mut body = record(json!({"relatedLists": [], "keyFields": null}));
        assert!(
            normalize(false, true, false, &mut body).is_ok(),
            "an empty value is no list"
        );
    }

    /// The readers say `None` for a wrong shape, so the schema check reports it, not a panic.
    #[test]
    fn readers_tolerate_a_wrong_shape() {
        let row = record(json!({"relatedLists": [{"collection": "x"}], "keyFields": ["a", "b"]}));
        assert_eq!(items(&row).unwrap().len(), 1);
        assert_eq!(key_fields(&row).unwrap(), ["a", "b"]);
        let row = record(json!({"relatedLists": "x", "keyFields": [1]}));
        assert!(items(&row).is_none());
        assert!(key_fields(&row).is_none());
        assert_eq!(items(&record(json!({}))).unwrap().len(), 0);
    }

    /// Kn-dev spec p8/32 R4: `onCreate` needs `edit.create`; `edit` takes its own members only.
    #[test]
    fn on_create_needs_edit_create_and_edit_is_typed() {
        let list = |extra: Value| {
            let mut entry = json!({"collection": "lines", "field": "order"});
            entry
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().cloned().unwrap());
            record(json!({"relatedLists": [entry]}))
        };
        let pointers = |row: &Record| {
            on_create_problems(&items(row).unwrap())
                .into_iter()
                .map(|e| (e.code().to_owned(), e.field.clone()))
                .collect::<Vec<_>>()
        };
        for bad in [
            json!({"onCreate": true}),
            json!({"onCreate": true, "edit": {}}),
            json!({"onCreate": true, "edit": {"create": false}}),
        ] {
            assert_eq!(
                pointers(&list(bad)),
                [(ON_CREATE_INVALID.to_owned(), Some("relatedLists/0/onCreate".to_owned()))]
            );
        }
        for good in [
            json!({"onCreate": true, "edit": {"create": true}}),
            json!({"onCreate": false}),
            json!({"edit": {"delete": true}}),
        ] {
            assert_eq!(pointers(&list(good)), []);
        }

        let shape = |edit: Value| {
            let row = list(json!({"edit": edit}));
            crate::theme::shape(
                RELATED_LISTS,
                core_model::protocol::RELATED_LISTS_SCHEMA_ID,
                row.get(RELATED_LISTS).unwrap(),
            )
            .into_iter()
            .map(|e| (e.code().to_owned(), e.field.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
        };
        assert_eq!(
            shape(
                json!({"create": true, "delete": true, "orderField": "position", "parentField": "parent",
                "maxDepth": 2, "totals": [{"measure": "sum", "field": "amount"}], "totalsOf": "roots", "minRows": 1})
            ),
            Vec::<(String, String)>::new()
        );
        assert_eq!(
            shape(json!({"sort": true})),
            [("additionalProperties".to_owned(), "relatedLists/0/edit/sort".to_owned())]
        );
        assert_eq!(
            shape(json!({"minRows": 21})),
            [("maximum".to_owned(), "relatedLists/0/edit/minRows".to_owned())]
        );
    }
}
