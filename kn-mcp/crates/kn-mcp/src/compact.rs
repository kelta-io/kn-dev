//! `describe_collection`'s compact answer (kn-dev spec p8/37 R20, R21): core's served definition
//! says each field twice, in `fields` and in `schema`, and lists its operators in both. The
//! compact form keeps `schema`, which has every rule of a field, and says each type's operators
//! once. It is built from the caller's own answer and adds nothing to it.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// The members of a `fields` entry a property gains when it does not say them, and the property's
/// name for each. A flag is carried only when it is `true`.
const CARRIED: [(&str, &str); 6] = [
    ("derive", "derive"),
    ("applicableWhen", "applicableWhen"),
    ("deprecated", "deprecated"),
    ("readOnly", "readOnly"),
    ("unique", "x-kn-unique"),
    ("immutable", "x-kn-immutable"),
];

/// The schema's own operator lists, which `operators` replaces.
const OPERATORS: &str = "x-kn-operators";

/// `attributes` (kn-protocol `collection-schema.v1`) in the compact form.
pub(crate) fn of(attributes: &Value) -> Value {
    let fields: Vec<&Map<String, Value>> = attributes
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect();
    let mut schema = attributes.get("schema").cloned().unwrap_or(Value::Null);
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        for property in properties.values_mut().filter_map(Value::as_object_mut) {
            property.remove(OPERATORS);
        }
        for field in &fields {
            let Some(Value::Object(property)) = properties.get_mut(name_of(field)) else {
                continue;
            };
            for (from, to) in CARRIED {
                let said = field
                    .get(from)
                    .filter(|value| !value.is_null() && **value != Value::Bool(false));
                if let Some(value) = said
                    && !property.contains_key(to)
                {
                    property.insert(to.to_owned(), value.clone());
                }
            }
        }
    }
    let member = |name: &str| attributes.get(name).cloned().unwrap_or(Value::Null);
    json!({
        "name": member("name"),
        "displayName": member("displayName"),
        "displayField": member("displayField"),
        "schemaHash": member("schemaHash"),
        "schema": schema,
        "operators": operators(&fields),
        "relatedLists": attributes.get("relatedLists").cloned().unwrap_or_else(|| json!([])),
    })
}

fn name_of(field: &Map<String, Value>) -> &str {
    field
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Each field type's operator names (the list most of its fields have, the first in field order
/// among equals), and under its own name each field whose list is another.
fn operators(fields: &[&Map<String, Value>]) -> Value {
    let named: Vec<(&str, &str, Vec<&str>)> = fields
        .iter()
        .filter_map(|field| {
            let names = field
                .get("operators")?
                .as_array()?
                .iter()
                .filter_map(|operator| operator.get("name").and_then(Value::as_str))
                .collect();
            Some((name_of(field), field.get("type")?.as_str()?, names))
        })
        .collect();
    let mut of_type: BTreeMap<&str, (usize, &Vec<&str>)> = BTreeMap::new();
    for (_, kind, names) in &named {
        let count = named
            .iter()
            .filter(|(_, other, list)| other == kind && list == names)
            .count();
        let most = of_type.entry(kind).or_insert((count, names));
        if count > most.0 {
            *most = (count, names);
        }
    }
    let mut out: Map<String, Value> = of_type
        .iter()
        .map(|(kind, (_, names))| ((*kind).to_owned(), json!(names)))
        .collect();
    for (name, kind, names) in &named {
        if of_type.get(kind).is_some_and(|(_, usual)| *usual != names) {
            out.insert((*name).to_owned(), json!(names));
        }
    }
    Value::Object(out)
}
