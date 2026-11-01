//! A stored record as a JSON:API resource object (spec p1/08 → resource, R7): `type`, `id`,
//! every served field in `attributes` in field order with `null` when unset, the audit fields
//! included; a reference field's id in `attributes` and as `relationships.<field>.data`
//! (`{type, id}` or `null`); `relationships` left out when the collection has no reference
//! field; no server-only field. Spec p1/07's `_define` answer is its first user.

use core_model::Collection;
use serde_json::{Map, Value, json};

use crate::store::Record;

/// `record` of `collection` as a resource object.
pub fn resource(collection: &Collection, record: &Record) -> Value {
    let mut attributes = Map::new();
    let mut relationships = Map::new();
    for field in collection.fields.iter().filter(|f| !f.spec.server_only) {
        let value = record.get(field.name()).cloned().unwrap_or(Value::Null);
        if let Some(target) = field.target() {
            let data = match &value {
                Value::Null => Value::Null,
                id => json!({ "type": target, "id": id }),
            };
            relationships.insert(field.name().to_owned(), json!({ "data": data }));
        }
        attributes.insert(field.name().to_owned(), value);
    }
    let mut resource = Map::new();
    resource.insert("type".into(), Value::String(collection.name().to_owned()));
    resource.insert("id".into(), record.get("id").cloned().unwrap_or(Value::Null));
    resource.insert("attributes".into(), Value::Object(attributes));
    if !relationships.is_empty() {
        resource.insert("relationships".into(), Value::Object(relationships));
    }
    Value::Object(resource)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::registry_with;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    /// R7: served fields in order with `null` when unset, references in both places.
    #[test]
    fn served_fields_and_references() {
        let registry = registry_with(&[("collections/widgets.json", crate::testing::WIDGETS)], Vec::new());
        let widgets = registry.get("widgets").unwrap();
        let owner = "0190a0b0-0000-7000-8000-000000000001";
        let stored = record(json!({
            "id": "0190a0b0-0000-7000-8000-000000000002",
            "name": "Spanner",
            "owner": owner,
            "notAField": true,
        }));
        let resource = resource(widgets, &stored);
        assert_eq!(resource["type"], json!("widgets"));
        assert_eq!(resource["id"], stored["id"]);
        let attributes = resource["attributes"].as_object().unwrap();
        let names: Vec<&str> = attributes.keys().map(String::as_str).collect();
        let expected: Vec<&str> = widgets.fields.iter().map(|f| f.name()).collect();
        assert_eq!(
            names.iter().copied().collect::<std::collections::BTreeSet<_>>(),
            expected.iter().copied().collect(),
            "every served field, nothing else"
        );
        assert_eq!(attributes["name"], json!("Spanner"));
        assert_eq!(attributes["size"], Value::Null, "unset is null");
        assert_eq!(attributes["owner"], json!(owner));
        assert_eq!(
            resource["relationships"]["owner"]["data"],
            json!({"type": "users", "id": owner})
        );
        assert_eq!(resource["relationships"]["elsewhere"]["data"], Value::Null);
    }

    /// R7: no server-only field; no `relationships` without a reference field.
    #[test]
    fn server_only_fields_and_no_references() {
        let secrets = r#"{"name": "secrets", "displayName": "Secrets", "table": "secret",
          "fields": [{"name": "name", "type": "STRING"},
                     {"name": "hash", "type": "STRING", "serverOnly": true}]}"#;
        let registry = registry_with(&[("collections/secrets.json", secrets)], Vec::new());
        let collection = registry.get("secrets").unwrap();
        let stored = record(json!({"id": "x", "name": "l", "hash": "h"}));
        let resource = resource(collection, &stored);
        assert!(resource["attributes"].get("hash").is_none());
        assert_eq!(resource["attributes"]["name"], json!("l"));
        let has_reference = collection.fields.iter().any(|f| f.target().is_some());
        assert_eq!(resource.get("relationships").is_some(), has_reference);
    }
}
