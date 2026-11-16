//! An item's desired form (spec p2/31 R12, R15): each attribute by its class, read from the
//! schema. Comparison and writes both use it, so a plan and its apply agree.
//!
//! - A value in the file is normalized as stage 6 does, type aliases included.
//! - A **hook-filled** attribute (`x-kn-filled`) the file omits keeps the stored value.
//! - A **field default** the file omits is written explicitly, on create and update alike, since
//!   stage 6 applies defaults only on create. A row that holds nothing there stays as it is, so
//!   an exported tree, which omits nulls, still plans empty.
//! - Any other omitted attribute is null, and the form leaves nulls out.

use core_catalogs::FieldTypeCatalog;
use core_metadata::config::in_item_form;
use core_model::kernel::FIELD_TYPES;
use core_model::{Collection, Field};
use serde_json::{Map, Value};

/// `value` of `field` as stage 6 stores it.
fn normalized(field: &Field, catalog: &FieldTypeCatalog, value: &Value) -> Value {
    if field.key_reference().is_some_and(|r| r.target() == FIELD_TYPES)
        && let Some(entry) = value.as_str().and_then(|input| catalog.resolve(input))
    {
        return Value::String(entry.key.clone());
    }
    if field.target().is_some() {
        return value.clone();
    }
    let coerced = field.storage().coerce(&field.config(), value.clone());
    field.storage().normalize(&field.config(), &coerced)
}

/// The desired form of `file` over `stored` (the row's item form; `None` on create).
pub fn desired_form(
    collection: &Collection,
    catalog: &FieldTypeCatalog,
    file: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
) -> Map<String, Value> {
    let mut form = Map::new();
    for field in collection.fields.iter().filter(|f| in_item_form(f)) {
        let name = field.name();
        let value = match file.get(name).filter(|v| !v.is_null()) {
            Some(value) => Some(normalized(field, catalog, value)),
            None if field.spec.filled => stored.and_then(|s| s.get(name)).cloned(),
            None => match (stored, field.spec.default.as_ref().filter(|d| !d.is_null())) {
                (None, default) => default.cloned(),
                (Some(stored), Some(default)) if stored.contains_key(name) => Some(default.clone()),
                _ => None,
            },
        };
        if let Some(value) = value {
            form.insert(name.to_owned(), value);
        }
    }
    form
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_model::kernel::COLLECTIONS;
    use serde_json::json;

    use super::*;
    use crate::testing::{map, registry};

    /// R12: an authored file that omits a default does not produce a permanent update.
    #[test]
    fn an_omitted_default_is_written_and_a_held_null_stays() {
        let registry = registry();
        let collection = registry.get(COLLECTIONS).unwrap();
        let catalog = registry.catalog();
        let file = map(json!({"name": "a", "displayName": "a"}));
        let created = desired_form(collection, catalog, &file, None);
        assert_eq!(created.get("ownerScope"), Some(&json!("NONE")));
        let differs = map(json!({"name": "a", "displayName": "a", "ownerScope": "ALL"}));
        assert_eq!(
            desired_form(collection, catalog, &file, Some(&differs)).get("ownerScope"),
            Some(&json!("NONE"))
        );
        let nothing = map(json!({"name": "a", "displayName": "a"}));
        assert_eq!(
            desired_form(collection, catalog, &file, Some(&nothing)).get("ownerScope"),
            None
        );
    }
}
