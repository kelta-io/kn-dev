//! `kn.property-list`'s model (kn-dev spec p4/16 G9, p2/46 R25): the pairs of its `value`, by
//! name. The port of `property-list/PropertyList.tsx` `properties`.

use serde_json::Value;

use crate::json::object;
use crate::models::data_table::shown;

/// An object's own entries, or a list's `{key, value}` items (the shape of OpenTelemetry
/// attributes), sorted by name in code-unit order; each value as text, an object or list as JSON.
pub(crate) fn property_list_model(value: Option<&Value>) -> Value {
    let mut pairs: Vec<(String, String)> = match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let name = item
                    .as_object()?
                    .get("key")?
                    .as_str()
                    .filter(|key| !key.is_empty())?;
                Some((name.to_owned(), shown(item.get("value"))))
            })
            .collect(),
        Some(Value::Object(members)) => members
            .iter()
            .map(|(name, inner)| (name.clone(), shown(Some(inner))))
            .collect(),
        _ => Vec::new(),
    };
    // JS compares UTF-16 code units; the stable sort keeps a list's duplicate names in order.
    pairs.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let pairs: Vec<Value> = pairs
        .into_iter()
        .map(|(name, text)| object([("name", Value::from(name)), ("value", Value::from(text))]))
        .collect();
    object([("pairs", Value::Array(pairs))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs() {
        let model =
            property_list_model(Some(&serde_json::json!({"b": {"x": 1}, "a": 2, "c": null})));
        assert_eq!(
            model,
            serde_json::json!({"pairs": [
                {"name": "a", "value": "2"}, {"name": "b", "value": "{\"x\":1}"}, {"name": "c", "value": ""}
            ]})
        );
        let model = property_list_model(Some(&serde_json::json!([
            {"key": "z", "value": true}, {"key": "", "value": 1}, {"value": 2}, 3, {"key": "y", "value": "t"}
        ])));
        assert_eq!(
            model,
            serde_json::json!({"pairs": [{"name": "y", "value": "t"}, {"name": "z", "value": "true"}]})
        );
        assert_eq!(property_list_model(None), serde_json::json!({"pairs": []}));
    }
}
