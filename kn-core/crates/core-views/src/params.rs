//! The `$route` keys a definition binds (kn-dev spec p8/10 R6): what a host must pass to open it.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::is_name;

/// Every name of a `{"$route": "<name>"}` binding anywhere in `definition`, sorted and unique.
/// The walk is the binding language's: an object with exactly the `$route` member and a name.
pub fn route_params(definition: &Value) -> Vec<String> {
    let mut found = BTreeSet::new();
    walk(definition, &mut found);
    found.into_iter().collect()
}

fn walk(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(members) => {
            if members.len() == 1
                && let Some(name) = members.get("$route").and_then(Value::as_str)
                && is_name(name)
            {
                found.insert(name.to_owned());
                return;
            }
            members.values().for_each(|child| walk(child, found));
        }
        Value::Array(items) => items.iter().for_each(|child| walk(child, found)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::route_params;

    #[test]
    fn route_params_are_sorted_and_unique() {
        let definition = json!({
            "sources": {"one": {"kind": "record", "collection": "orders", "id": {"$route": "id"}}},
            "nodes": [
                {"key": "kn.text", "props": {"text": {"$route": "region"}}},
                {"key": "kn.text", "props": {"text": {"$formula": "a", "inputs": {"a": {"$route": "id"}}}}},
                {"key": "kn.text", "props": {"text": {"$route": "Bad Name"}}},
                {"key": "kn.text", "props": {"text": {"$route": "x", "extra": 1}}}
            ]
        });
        assert_eq!(route_params(&definition), ["id", "region"]);
        assert!(route_params(&json!({"nodes": []})).is_empty());
    }
}
