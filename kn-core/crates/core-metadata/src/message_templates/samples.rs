//! The values a preview renders with (kn-dev spec p8/45 R36): the caller's, and a sample for every
//! declared variable it gave none for.

use core_catalogs::{document_schema::escape, json_schema};
use serde_json::{Map, Value, json};

use crate::FieldError;

/// The address a preview is sent to, in `recipient.email`.
pub const RECIPIENT: &str = "person@example.com";
/// What a variable that is an address looks like.
const ADDRESS: &str = "https://example.com/";

/// What is wrong with `given`, each error at `values/<name>` and below; no error carries a value.
pub fn errors(variables: &Value, given: &Map<String, Value>, backtrack_limit: usize) -> Vec<FieldError> {
    let mut errors = Vec::new();
    for (name, value) in given {
        let at = format!("values/{}", escape(name));
        let Some(schema) = variables.get("properties").and_then(|all| all.get(name)) else {
            errors.push(FieldError::new(
                &at,
                "undeclaredVariable",
                "The template declares no such variable",
            ));
            continue;
        };
        for problem in json_schema::validate(schema, value, backtrack_limit) {
            errors.push(FieldError::new(
                &format!("{at}{}", problem.path),
                problem.code,
                "The value does not fit its variable",
            ));
        }
    }
    errors
}

/// A value for every variable `variables` declares: the one in `given`, else a sample.
pub fn values(variables: &Value, given: &Map<String, Value>) -> Map<String, Value> {
    members(variables, |name| given.get(name).cloned())
}

fn members(schema: &Value, given: impl Fn(&str) -> Option<Value>) -> Map<String, Value> {
    let declared = schema.get("properties").and_then(Value::as_object);
    declared
        .into_iter()
        .flatten()
        .map(|(name, schema)| (name.clone(), given(name).unwrap_or_else(|| sample(name, schema))))
        .collect()
}

/// A sample of `schema`: its first example, else the first value it may have, else one by its type.
fn sample(name: &str, schema: &Value) -> Value {
    let first = |keyword: &str| schema.get(keyword)?.as_array()?.first().cloned();
    if let Some(value) = first("examples")
        .or_else(|| schema.get("const").cloned())
        .or_else(|| first("enum"))
    {
        return value;
    }
    let kind = match schema.get("type") {
        Some(Value::Array(kinds)) => kinds
            .iter()
            .filter_map(Value::as_str)
            .find(|kind| *kind != "null")
            .unwrap_or("null"),
        Some(kind) => kind.as_str().unwrap_or("string"),
        None => "string",
    };
    let title = schema.get("title").and_then(Value::as_str).unwrap_or(name);
    match kind {
        "number" | "integer" => json!(1),
        "boolean" => json!(true),
        "null" => Value::Null,
        "array" => json!([sample(title, schema.get("items").unwrap_or(&Value::Null))]),
        "object" => Value::Object(members(schema, |_| None)),
        _ if schema.get("format").and_then(Value::as_str) == Some("uri") => json!(ADDRESS),
        _ => json!(format!("[{title}]")),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R36: a sample by what the variable says of itself, and the caller's value before any.
    #[test]
    fn a_value_not_given_is_a_sample() {
        let variables = json!({"type": "object", "properties": {
            "item": {"type": "string"},
            "due": {"type": "string", "title": "Due date"},
            "link": {"type": "string", "format": "uri"},
            "given": {"type": "string", "examples": ["Ada"]},
            "state": {"type": "string", "enum": ["late", "early"]},
            "both": {"type": "string", "enum": ["a", "b"], "examples": ["b"]},
            "fixed": {"const": "x"},
            "maybe": {"type": ["null", "integer"]},
            "none": {"type": "null"},
            "amount": {"type": "number"}, "on": {"type": "boolean"},
            "rows": {"type": "array", "items": {"type": "object", "properties": {
                "label": {"type": "string"}, "value": {"type": "integer"}}}},
            "tags": {"type": "array", "title": "Tag"},
            "who": {"type": "object", "properties": {"name": {}}},
            "mine": {"type": "string"},
        }});
        let given = json!({"mine": "yes", "on": false}).as_object().unwrap().clone();
        assert_eq!(errors(&variables, &given, 1_000), []);
        assert_eq!(
            Value::Object(values(&variables, &given)),
            json!({
                "item": "[item]", "due": "[Due date]", "link": "https://example.com/", "given": "Ada",
                "state": "late", "both": "b", "fixed": "x", "maybe": 1, "none": null, "amount": 1, "on": false,
                "rows": [{"label": "[label]", "value": 1}], "tags": ["[Tag]"], "who": {"name": "[name]"},
                "mine": "yes",
            })
        );
        assert!(values(&json!({"type": "object"}), &given).is_empty());
    }

    /// A value is for a declared variable and fits it; the error is at it and says nothing of it.
    #[test]
    fn a_given_value_fits_its_variable() {
        let variables = json!({"type": "object", "properties": {
            "who": {"type": "object", "properties": {"age": {"type": "integer"}}}, "on": {"type": "boolean"}}});
        let given = json!({"who": {"age": "private"}, "on": "private", "a/b": 1, "tenant": {}});
        let found: Vec<(String, String)> = errors(&variables, given.as_object().unwrap(), 1_000)
            .into_iter()
            .map(|error| {
                assert!(!error.message.contains("private"));
                (error.field.unwrap(), error.code.unwrap())
            })
            .collect();
        let expect = |at: &str, code: &str| found.contains(&(at.to_owned(), code.to_owned()));
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(expect("values/who/age", "type"), "{found:?}");
        assert!(expect("values/on", "type"), "{found:?}");
        assert!(expect("values/a~1b", "undeclaredVariable"), "{found:?}");
        assert!(expect("values/tenant", "undeclaredVariable"), "{found:?}");
    }
}
