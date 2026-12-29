//! Checks a value against a schema in the props or state dialect: `type`, `enum`, `const`,
//! bounds, `pattern`, `items`, `properties`, `required`, `additionalProperties` (`false`, or a
//! schema each undeclared member meets, kn-dev spec p8/18 R5) `x-kn-icon` (kn-dev spec p8/14 R5) and `x-kn-value-format` (p8/14 R16: a value format's
//! members fit its kind, [`crate::value_format`]).

use serde_json::Value;

use crate::child;
use crate::pattern::Patterns;

/// One mismatch.
pub(crate) struct Mismatch {
    pub(crate) pointer: String,
    pub(crate) message: std::borrow::Cow<'static, str>,
}

/// The JSON type names of `value`.
fn type_of(value: &Value, wanted: &str) -> bool {
    match wanted {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "number" => value.is_number(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        _ => false,
    }
}

/// Whether `schema`'s `type` admits `value`.
pub(crate) fn admits_type(schema: &Value, value: &Value) -> bool {
    match schema.get("type") {
        None => true,
        Some(Value::String(name)) => type_of(value, name),
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).any(|name| type_of(value, name)),
        Some(_) => false,
    }
}

/// Every mismatch of `value`, deepest pointer first found. `skip` lets a caller take over at a
/// position: it gets the subschema and the value, and returns true when it has dealt with them.
pub(crate) fn check(
    patterns: &Patterns,
    schema: &Value,
    value: &Value,
    pointer: &str,
    skip: &mut dyn FnMut(&Value, &Value, &str) -> bool,
    out: &mut Vec<Mismatch>,
) {
    if skip(schema, value, pointer) {
        return;
    }
    if !admits_type(schema, value) {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The value has the wrong type".into(),
        });
        return;
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The value is not one of the allowed values".into(),
        });
    }
    if let Some(expected) = schema.get("const")
        && expected != value
    {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The value is not the required value".into(),
        });
    }
    // Kn-dev spec p8/40 R16: a value of several shapes (a name, a path, a formula) meets one of
    // them. The shape is picked with bindings set aside, then walked as itself.
    if let Some(shapes) = schema.get("anyOf").and_then(Value::as_array) {
        let fits = |shape: &&Value| {
            let mut found = Vec::new();
            let mut set_aside =
                |schema: &Value, _: &Value, _: &str| schema.get("x-kn-bindable") == Some(&Value::Bool(true));
            check(patterns, shape, value, pointer, &mut set_aside, &mut found);
            found.is_empty()
        };
        match shapes.iter().find(fits) {
            Some(shape) => check(patterns, shape, value, pointer, skip, out),
            None => out.push(Mismatch {
                pointer: pointer.to_owned(),
                message: "The value has none of the allowed shapes".into(),
            }),
        }
    }
    match value {
        Value::String(text) => string(patterns, schema, text, pointer, out),
        Value::Number(_) => number(schema, value, pointer, out),
        Value::Array(items) => {
            if let Some(most) = schema.get("maxItems").and_then(Value::as_u64)
                && items.len() as u64 > most
            {
                out.push(Mismatch {
                    pointer: pointer.to_owned(),
                    message: "The list is too long".into(),
                });
            }
            if let Some(item) = schema.get("items") {
                for (index, entry) in items.iter().enumerate() {
                    check(patterns, item, entry, &format!("{pointer}/{index}"), skip, out);
                }
            }
        }
        Value::Object(members) => {
            if schema.get("x-kn-value-format") == Some(&Value::Bool(true)) {
                out.extend(
                    crate::value_format::problems(value)
                        .into_iter()
                        .map(|problem| Mismatch {
                            pointer: format!("{pointer}{}", problem.pointer),
                            message: problem.detail.into(),
                        }),
                );
            }
            let properties = schema.get("properties").and_then(Value::as_object);
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for name in required.iter().filter_map(Value::as_str) {
                    if !members.contains_key(name) {
                        out.push(Mismatch {
                            pointer: child(pointer, name),
                            message: format!("The member `{name}` is required").into(),
                        });
                    }
                }
            }
            let additional = schema.get("additionalProperties");
            let closed = additional == Some(&Value::Bool(false));
            // Kn-dev spec p8/18 R5: a member `properties` does not name is checked against an
            // `additionalProperties` schema, so a map-typed prop's members are walked like any
            // other position (the client checks `check.rs` and `check.ts` already do).
            let rest = additional.filter(|rest| rest.is_object());
            for (name, entry) in members {
                match properties.and_then(|known| known.get(name)).or(rest) {
                    Some(sub) => check(patterns, sub, entry, &child(pointer, name), skip, out),
                    None if closed => out.push(Mismatch {
                        pointer: child(pointer, name),
                        message: "The member is not declared".into(),
                    }),
                    None => {}
                }
            }
        }
        Value::Null | Value::Bool(_) => {}
    }
}

fn string(patterns: &Patterns, schema: &Value, text: &str, pointer: &str, out: &mut Vec<Mismatch>) {
    let length = text.chars().count() as u64;
    let short = schema
        .get("minLength")
        .and_then(Value::as_u64)
        .is_some_and(|least| length < least);
    let long = schema
        .get("maxLength")
        .and_then(Value::as_u64)
        .is_some_and(|most| length > most);
    if short || long {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The text has the wrong length".into(),
        });
    }
    if let Some(pattern) = schema.get("pattern").and_then(Value::as_str)
        && !patterns.matches(pattern, text)
    {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The text does not match the pattern".into(),
        });
    }
    // Kn-dev spec p8/14 R5: an icon prop names an icon of the set.
    if schema.get("x-kn-icon") == Some(&Value::Bool(true)) && !crate::icons::is_valid(text) {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The text is not an icon of the set".into(),
        });
    }
}

fn number(schema: &Value, value: &Value, pointer: &str, out: &mut Vec<Mismatch>) {
    let Some(number) = value.as_f64() else { return };
    let low = schema
        .get("minimum")
        .and_then(Value::as_f64)
        .is_some_and(|least| number < least);
    let high = schema
        .get("maximum")
        .and_then(Value::as_f64)
        .is_some_and(|most| number > most);
    if low || high {
        out.push(Mismatch {
            pointer: pointer.to_owned(),
            message: "The number is out of range".into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Kn-dev spec p8/37 R17b: a pattern the UI core will not run is refused when the view is
    /// checked: both use the one bounded store.
    #[test]
    fn the_pattern_bound_is_the_cores() {
        let core = include_str!("../../../../kn-ui-core/crates/kn-ui-core/src/values.rs");
        assert!(core.contains("use core_views::pattern::{Patterns, bounded_regex};"));
        let patterns = Patterns::default();
        let problems = |pattern: &str, value: &str| {
            let mut out = Vec::new();
            string(&patterns, &json!({"pattern": pattern}), value, "", &mut out);
            out.len()
        };
        assert_eq!(problems(r"^\w{3}$", "abc"), 0);
        assert_eq!(problems(r"^\w{1000}$", &"a".repeat(1000)), 1);
    }
}
