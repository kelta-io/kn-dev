//! Natural keys (R30): the values that identify a record across installs, joined by the
//! collection's `naturalKeySeparator` (`:` by default). A reference part contributes its
//! target's natural key; an array part is a set, rendered sorted and joined by `,`. So today's
//! string forms are data, not code: a field is `<collection>.<name>` (kernel `fields`, separator
//! `.`), a validation rule `<collection>:<name>`, a picklist value `<source>:<value>`, a unique
//! constraint `<collection>:<sorted fields>`, anything else its name.

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, StoredRead, Trigger, ValidatorHook};
use crate::messages::render;
use crate::store::{self, Record, Tx};

/// The hook name of [`NaturalKeyUnique`] in the binding snapshot.
pub const UNIQUE_NATURAL_KEY: &str = "unique-natural-key";

/// A validator for a collection whose natural key has several fields: a record whose key another
/// record holds answers `400` `unique` on the key's last field (spec p2/04: one grant per
/// profile and target). A one-field key is the field's own `unique`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NaturalKeyUnique;

impl ValidatorHook for NaturalKeyUnique {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let collection = context.collection;
            // A personal row is unique among its owner's rows: the table's constraint.
            if crate::personal::is_personal(collection, after) {
                return Ok(Vec::new());
            }
            let names = collection.natural_key();
            let mut key = Vec::with_capacity(names.len());
            for name in &names {
                let Some(field) = collection.field(name) else {
                    return Ok(Vec::new());
                };
                match after.get(name) {
                    Some(value) if !value.is_null() => key.push((field, value)),
                    _ if field.spec.required == Some(true) => return Ok(Vec::new()),
                    _ => key.push((field, &Value::Null)),
                }
            }
            let Some(last) = names.last() else {
                return Ok(Vec::new());
            };
            let except = before
                .or(Some(after))
                .and_then(|r| r.get("id"))
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            if store::key_taken(tx, collection, &key, except).await? {
                return Ok(vec![FieldError::new(last, "unique", render("unique", &[]))]);
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // Writing any part tests the whole key against the other rows.
        let key = collection.natural_key();
        let names: Vec<&str> = key.iter().map(String::as_str).collect();
        key.iter()
            .flat_map(|part| StoredRead::each(&Trigger::Field(part.clone()), collection.name(), &names))
            .collect()
    }
}

/// The natural key of `record`. `target_key(collection, value)` gives the natural key of the
/// record a reference value names. `None` when a part is missing or unresolvable.
pub fn natural_key(
    collection: &Collection,
    record: &Map<String, Value>,
    target_key: &mut dyn FnMut(&str, &Value) -> Option<String>,
) -> Option<String> {
    parts(collection, record, target_key).map(|parts| parts.join(collection.spec.natural_key_separator()))
}

/// The parts of [`natural_key`], in key order. A key is compared as a whole and never split
/// back into parts (spec p2/08 K2): a part may hold the separator. An optional field with no
/// value adds no part (spec p2/23 C10: `tenant:<key>` beside `profile:<name>:<key>`).
pub fn parts(
    collection: &Collection,
    record: &Map<String, Value>,
    target_key: &mut dyn FnMut(&str, &Value) -> Option<String>,
) -> Option<Vec<String>> {
    let key = collection.natural_key();
    if key.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(key.len());
    for name in &key {
        let field = collection.field(name)?;
        let Some(value) = record.get(name).filter(|v| !v.is_null()) else {
            if field.spec.required == Some(true) {
                return None;
            }
            continue;
        };
        parts.push(match field.target() {
            Some(target) => target_key(target, value)?,
            None => scalar(value)?,
        });
    }
    Some(parts)
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(items) => {
            let mut parts: Vec<String> = items.iter().map(scalar).collect::<Option<_>>()?;
            parts.sort();
            Some(parts.join(","))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::testing::registry_with;

    const VALUES: &str = r#"{"name": "picklist-values", "displayName": "Picklist Values", "table": "picklist_value",
        "naturalKey": ["source", "value"],
        "fields": [{"name": "source", "type": "STRING"}, {"name": "value", "type": "STRING"}]}"#;
    const UNIQUES: &str = r#"{"name": "unique-constraints", "displayName": "Unique Constraints", "table": "unique_constraint",
        "naturalKey": ["collectionId", "fieldNames"],
        "fields": [{"name": "collectionId", "type": "MASTER_DETAIL", "reference": {"collection": "collections"}},
                   {"name": "fieldNames", "type": "JSON"}]}"#;
    const MENU_ITEMS: &str = r#"{"name": "menu-items", "displayName": "Menu Items", "table": "menu_item",
        "naturalKey": ["menu", "parentLabel", "label"],
        "fields": [{"name": "menu", "type": "STRING"}, {"name": "parentLabel", "type": "STRING"},
                   {"name": "label", "type": "STRING"}]}"#;

    /// R30: today's string forms, from data.
    #[test]
    fn formats_match_reference() {
        let registry = registry_with(
            &[
                ("collections/picklist-values.json", VALUES),
                ("collections/unique-constraints.json", UNIQUES),
                ("collections/menu-items.json", MENU_ITEMS),
            ],
            Vec::new(),
        );
        let mut collection_name = |target: &str, value: &Value| {
            assert_eq!(target, "collections");
            Some(if value == "c1" {
                "accounts".to_owned()
            } else {
                "contacts".to_owned()
            })
        };
        let key = |name: &str, record: Value, f: &mut dyn FnMut(&str, &Value) -> Option<String>| {
            natural_key(registry.get(name).unwrap(), record.as_object().unwrap(), f)
        };
        assert_eq!(
            key(
                "fields",
                json!({"collectionId": "c1", "name": "industry"}),
                &mut collection_name
            )
            .as_deref(),
            Some("accounts.industry")
        );
        assert_eq!(
            key(
                "validation-rules",
                json!({"collectionId": "c2", "name": "email_required"}),
                &mut collection_name
            )
            .as_deref(),
            Some("contacts:email_required")
        );
        assert_eq!(
            key(
                "picklist-values",
                json!({"source": "industry", "value": "Retail"}),
                &mut collection_name
            )
            .as_deref(),
            Some("industry:Retail")
        );
        assert_eq!(
            key(
                "unique-constraints",
                json!({"collectionId": "c1", "fieldNames": ["name", "code"]}),
                &mut collection_name
            )
            .as_deref(),
            Some("accounts:code,name")
        );
        assert_eq!(
            key(
                "menu-items",
                json!({"menu": "main", "parentLabel": "Sales", "label": "Leads"}),
                &mut collection_name
            )
            .as_deref(),
            Some("main:Sales:Leads")
        );
        assert_eq!(
            key("profiles", json!({"name": "Standard User"}), &mut collection_name).as_deref(),
            Some("Standard User")
        );
        assert_eq!(
            key("collections", json!({"name": "accounts"}), &mut collection_name).as_deref(),
            Some("accounts")
        );
        assert_eq!(
            key("field-types", json!({"key": "STRING"}), &mut collection_name).as_deref(),
            Some("STRING")
        );
        assert_eq!(
            key("tenants", json!({"slug": "acme"}), &mut collection_name).as_deref(),
            Some("acme")
        );
        assert_eq!(key("profiles", json!({}), &mut collection_name), None, "a missing part");
    }

    /// Spec p2/23 C10: an optional part with no value adds nothing, so a tenant value keeps
    /// `tenant:<key>` beside a profile's `profile:<name>:<key>`.
    #[test]
    fn an_optional_part_with_no_value_adds_nothing() {
        let registry = registry_with(&[], Vec::new());
        let collection = registry.get("setting-values").unwrap();
        let mut name_of = |_: &str, _: &Value| Some("Sales".to_owned());
        let profile = json!({"scope": "profile", "profileId": "p1", "key": "ui.nav.menu"});
        let tenant = json!({"scope": "tenant", "profileId": null, "key": "ui.nav.menu"});
        assert_eq!(
            natural_key(collection, profile.as_object().unwrap(), &mut name_of).as_deref(),
            Some("profile:Sales:ui.nav.menu")
        );
        assert_eq!(
            natural_key(collection, tenant.as_object().unwrap(), &mut name_of).as_deref(),
            Some("tenant:ui.nav.menu")
        );
        let missing = json!({"scope": "tenant", "profileId": null});
        assert_eq!(
            natural_key(collection, missing.as_object().unwrap(), &mut name_of),
            None,
            "a required part stays required"
        );
    }

    /// Spec p2/08 K2: parts may hold the separator; keys are computed from rows and compared
    /// whole, so two items whose parts differ can only collide as strings (K1 refuses that).
    #[test]
    fn keys_are_compared_never_parsed() {
        let registry = registry_with(&[("collections/picklist-values.json", VALUES)], Vec::new());
        let values = registry.get("picklist-values").unwrap();
        let mut none = |_: &str, _: &Value| None;
        let a = json!({"source": "a:b", "value": "c"});
        let b = json!({"source": "a", "value": "b:c"});
        let key_a = natural_key(values, a.as_object().unwrap(), &mut none).unwrap();
        let key_b = natural_key(values, b.as_object().unwrap(), &mut none).unwrap();
        assert_eq!(key_a, "a:b:c");
        assert_eq!(key_a, key_b, "the composition collides; the parts do not");
        assert_ne!(
            parts(values, a.as_object().unwrap(), &mut none),
            parts(values, b.as_object().unwrap(), &mut none)
        );
        let fields = registry.get("fields").unwrap();
        let mut name = |_: &str, _: &Value| Some("orders.v2".to_owned());
        let field = json!({"collectionId": "c", "name": "total.net"});
        assert_eq!(
            natural_key(fields, field.as_object().unwrap(), &mut name).as_deref(),
            Some("orders.v2.total.net"),
            "a `.` inside a part is kept as is"
        );
    }
}
