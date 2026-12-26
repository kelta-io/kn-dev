//! A stored record as a JSON:API resource object (spec p1/08 → resource, R7; spec p2/40 →
//! Resources, D6): `type`, `id`, every served non-reference field in `attributes` in field order
//! with `null` when unset; every reference field (the audit `createdBy` and `updatedBy`
//! included) only in `relationships`, its `data` `{type, id}` or `null`; `links.self`
//! `/{slug}/api/<collection>/<id>`; no server-only field. kn-jsonapi's builder keeps the member
//! rules (no `links` or `relationships` inside an attribute value, D7). Spec p2/03 → Resource
//! contract: each to-many relationship of the collection, with `links.related` the child list
//! filtered on this record (`data` only when an include path reaches it, added by the record
//! routes).

use core_model::Collection;
use kn_jsonapi::{DocumentError, Identifier, LinkBuilder, Relationship, Resource};
use serde_json::Value;

use crate::store::Record;

/// `record` of `collection` as a resource object, or the member rule its stored values break.
pub fn resource(collection: &Collection, record: &Record, links: &LinkBuilder) -> Result<Value, DocumentError> {
    resource_with(collection, links, |_| true, |name| record.get(name).cloned())
}

/// Construct a projected resource without cloning fields that projection omits. Computed
/// callers supply evaluated values separately; the immutable stored snapshot remains untouched.
pub fn resource_with(
    collection: &Collection,
    links: &LinkBuilder,
    keep: impl Fn(&str) -> bool,
    mut value_of: impl FnMut(&str) -> Option<Value>,
) -> Result<Value, DocumentError> {
    let id = match value_of("id") {
        Some(Value::String(id)) => id,
        Some(other) => other.to_string(),
        None => String::new(),
    };
    // Kn-dev spec p10/09 R14: the wire id, with the prefix of the resource's collection.
    let id = collection.prefixes.wire(collection.name(), &id);
    let mut resource = Resource::new(collection.name(), id.clone()).self_link(links.resource(collection.name(), &id));
    for field in collection
        .fields
        .iter()
        .filter(|f| !f.spec.server_only && keep(f.name()))
    {
        let value = value_of(field.name()).unwrap_or(Value::Null);
        let value = if field.entry.is_defined_values() {
            wire_defined_value(&collection.prefixes, &value)
        } else if collection.name() == "defined-value-revalidation-results" {
            let target = match field.name() {
                "fromSet" | "toSet" => Some(crate::defined_sets::SETS.to_owned()),
                "record" => value_of("recordCollection").and_then(|name| name.as_str().map(str::to_owned)),
                _ => None,
            };
            match (target, value) {
                (Some(target), Value::String(id)) => Value::String(collection.prefixes.wire(&target, &id)),
                (_, value) => value,
            }
        } else if collection.name() == "audit-events"
            && field.name() == "targetId"
            && value_of("targetType").as_ref().and_then(Value::as_str) == Some("pat")
            && let Value::String(id) = &value
        {
            // Spec p10/09 R31: the audit row retains its stored target for its digest,
            // while the PAT identifier served to an audit reader is the registered wire id.
            Value::String(collection.prefixes.wire("personal-access-tokens", id))
        } else {
            value
        };
        // Kn-dev spec p3/11 C3: a polymorphic reference's type is its sibling's value.
        let polymorphic = field.type_field().and_then(|sibling| match value_of(sibling) {
            Some(Value::String(target)) => Some(target),
            _ => None,
        });
        match field.target().map(str::to_owned).or(polymorphic) {
            Some(target) => {
                let data = match &value {
                    Value::Null => None,
                    // R15: the prefix of the relationship's target collection.
                    Value::String(id) => Some(Identifier::new(&target, collection.prefixes.wire(&target, id))),
                    other => Some(Identifier::new(
                        &target,
                        collection.prefixes.wire(&target, &other.to_string()),
                    )),
                };
                resource = resource.relationship(field.name(), Relationship::to_one(data));
            }
            None => resource = resource.attribute(field.name(), value),
        }
    }
    for to_many in collection
        .to_many
        .iter()
        .filter(|relationship| keep(&relationship.name))
    {
        let related = LinkBuilder::with_query(
            &links.path(&[to_many.child.as_str()]),
            &[(format!("filter[{}][eq]", to_many.field), id.as_str())],
        );
        resource = resource.relationship(&to_many.name, Relationship::related(related));
    }
    resource.build()
}

/// A defined-values pin is a set identifier inside the otherwise opaque JSON value.
pub fn wire_defined_value(prefixes: &core_model::Prefixes, value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(set) = value.get_mut("set")
        && let Some(id) = set.as_str()
    {
        *set = Value::String(prefixes.wire(crate::defined_sets::SETS, id));
    }
    value
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::testing::registry_with;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    fn links() -> LinkBuilder {
        LinkBuilder::new("acme")
    }

    /// Spec p2/40 R6, R7, D6: served non-reference fields as attributes with `null` when unset;
    /// every reference (the audit references too) a relationship only; `links.self`.
    #[test]
    fn references_are_relationships_only() {
        let registry = registry_with(&[("collections/widgets.json", crate::testing::WIDGETS)], Vec::new());
        let widgets = registry.get("widgets").unwrap();
        let owner = "0190a0b0-0000-7000-8000-000000000001";
        let stored = record(json!({
            "id": "0190a0b0-0000-7000-8000-000000000002",
            "name": "Spanner",
            "owner": owner,
            "notAField": true,
        }));
        let resource = resource(widgets, &stored, &links()).unwrap();
        assert_eq!(resource["type"], json!("widgets"));
        // Kn-dev spec p10/09 R14: the wire id, in the id and the link.
        let wire = kn_wire_id::encode(
            kn_wire_id::Prefix::parse("wdg").unwrap(),
            uuid::Uuid::parse_str("0190a0b0-0000-7000-8000-000000000002").unwrap(),
        );
        assert!(wire.starts_with("wdg_"));
        assert_eq!(resource["links"]["self"], json!(format!("/acme/api/widgets/{wire}")));
        assert_eq!(resource["id"], json!(wire));
        let attributes = resource["attributes"].as_object().unwrap();
        let names: Vec<&str> = attributes.keys().map(String::as_str).collect();
        let expected: Vec<&str> = widgets
            .fields
            .iter()
            .filter(|f| f.target().is_none())
            .map(|f| f.name())
            .collect();
        assert_eq!(
            names.iter().copied().collect::<std::collections::BTreeSet<_>>(),
            expected.iter().copied().collect(),
            "every served non-reference field, nothing else"
        );
        assert_eq!(attributes["name"], json!("Spanner"));
        assert_eq!(attributes["size"], Value::Null, "unset is null");
        assert!(attributes.get("owner").is_none(), "a reference is no attribute");
        assert!(attributes.get("createdBy").is_none());
        assert_eq!(resource["relationships"]["createdBy"]["data"], Value::Null);
        // R15: the prefix of the relationship's target collection.
        assert_eq!(resource["relationships"]["owner"]["data"]["type"], json!("users"));
        let owner_id = resource["relationships"]["owner"]["data"]["id"].as_str().unwrap();
        assert_eq!(
            kn_wire_id::decode_as(kn_wire_id::Prefix::parse("usr").unwrap(), owner_id)
                .unwrap()
                .to_string(),
            owner
        );
        assert_eq!(resource["relationships"]["elsewhere"]["data"], Value::Null);
    }

    /// A PAT audit target uses the same wire identifier as the token resource (p10/09 R31).
    #[test]
    fn audit_pat_target_serves_wire_id() {
        let registry = registry_with(&[], Vec::new());
        let audit = registry.get("audit-events").unwrap();
        let stored_id = "0190a0b0-0000-7000-8000-000000000001";
        let wire = audit.prefixes.wire("personal-access-tokens", stored_id);
        assert!(wire.starts_with("pat_"));
        for (target_type, target_id, expected) in [
            ("pat", stored_id, wire.as_str()),
            ("pat", wire.as_str(), wire.as_str()),
            ("route", stored_id, stored_id),
            ("oauth-client", "kelta-platform", "kelta-platform"),
        ] {
            let stored = record(json!({
                "id": "0190a0b0-0000-7000-8000-000000000002",
                "targetType": target_type,
                "targetId": target_id,
            }));
            let served = resource(audit, &stored, &links()).unwrap();
            assert_eq!(served["attributes"]["targetId"], json!(expected));
            assert_eq!(stored["targetId"], json!(target_id));
        }
    }

    /// R7: no server-only field; `relationships` holds the references (the audit ones always).
    #[test]
    fn server_only_fields_and_no_references() {
        let secrets = r#"{"name": "secrets", "displayName": "Secrets", "table": "secret",
          "fields": [{"name": "name", "type": "STRING"},
                     {"name": "hash", "type": "STRING", "serverOnly": true}]}"#;
        let registry = registry_with(&[("collections/secrets.json", secrets)], Vec::new());
        let collection = registry.get("secrets").unwrap();
        let stored = record(json!({"id": "x", "name": "l", "hash": "h"}));
        let resource = resource(collection, &stored, &links()).unwrap();
        assert!(resource["attributes"].get("hash").is_none());
        assert_eq!(resource["attributes"]["name"], json!("l"));
        let has_reference = collection.fields.iter().any(|f| f.target().is_some());
        assert_eq!(resource.get("relationships").is_some(), has_reference);
    }
}
