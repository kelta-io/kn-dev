//! The closed JSON Schema subset the state dialect and the props dialect share (`valueProblem`).

use std::cell::RefCell;
use std::collections::HashMap;

use regex::Regex;
use serde_json::Value;

use crate::json::{as_f64, is_safe_integer, own_value, same_json};

thread_local! {
    static PATTERNS: RefCell<HashMap<String, Option<Regex>>> = RefCell::new(HashMap::new());
}

/// Whether `pattern` (a JSON Schema `pattern`, unanchored) matches; a pattern that does not
/// compile matches nothing.
pub(crate) fn pattern_matches(pattern: &str, value: &str) -> bool {
    PATTERNS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache
            .entry(pattern.to_owned())
            .or_insert_with(|| Regex::new(pattern).ok())
            .as_ref()
            .is_some_and(|regex| regex.is_match(value))
    })
}

fn matches_type(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => is_safe_integer(value),
        "number" => as_f64(value).is_some_and(f64::is_finite),
        "null" => value.is_null(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

/// The first place `value` breaks `schema`, as a pointer relative to the value (`""` is the value
/// itself), or `None` when it conforms.
pub(crate) fn value_problem(schema: &Value, value: &Value) -> Option<String> {
    problem_at(schema, value, String::new())
}

fn problem_at(schema: &Value, value: &Value, pointer: String) -> Option<String> {
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        return if options
            .iter()
            .any(|option| value_problem(option, value).is_none())
        {
            None
        } else {
            Some(pointer)
        };
    }
    if let Some(kind) = schema.get("type") {
        let fits = match kind {
            Value::String(name) => matches_type(name, value),
            Value::Array(names) => names
                .iter()
                .filter_map(Value::as_str)
                .any(|name| matches_type(name, value)),
            _ => false,
        };
        if !fits {
            return Some(pointer);
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.iter().any(|option| same_json(option, value))
    {
        return Some(pointer);
    }
    if let Some(constant) = schema.get("const")
        && !same_json(constant, value)
    {
        return Some(pointer);
    }
    if let Value::String(text) = value {
        let size = text.chars().count() as f64;
        let over = schema
            .get("maxLength")
            .and_then(as_f64_ref)
            .is_some_and(|max| size > max);
        let under = schema
            .get("minLength")
            .and_then(as_f64_ref)
            .is_some_and(|min| size < min);
        let pattern = schema
            .get("pattern")
            .and_then(Value::as_str)
            .is_some_and(|p| !pattern_matches(p, text));
        if over || under || pattern {
            return Some(pointer);
        }
    }
    if value.is_number() {
        let number = as_f64(value).unwrap_or(f64::NAN);
        let under = schema
            .get("minimum")
            .and_then(as_f64_ref)
            .is_some_and(|min| number < min);
        let over = schema
            .get("maximum")
            .and_then(as_f64_ref)
            .is_some_and(|max| number > max);
        if under || over {
            return Some(pointer);
        }
    }
    if let Value::Array(items) = value {
        let size = items.len() as f64;
        let over = schema
            .get("maxItems")
            .and_then(as_f64_ref)
            .is_some_and(|max| size > max);
        let under = schema
            .get("minItems")
            .and_then(as_f64_ref)
            .is_some_and(|min| size < min);
        if over || under {
            return Some(pointer);
        }
        if let Some(inner) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                if let Some(problem) = problem_at(inner, item, format!("{pointer}/{index}")) {
                    return Some(problem);
                }
            }
        }
    }
    if let Value::Object(map) = value {
        for name in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !map.contains_key(name) {
                return Some(format!("{pointer}/{name}"));
            }
        }
        let properties = schema.get("properties");
        let additional = schema.get("additionalProperties");
        for (name, member) in map {
            let declared =
                properties.and_then(|declared| own_value(declared, &Value::String(name.clone())));
            if let Some(declared) = declared {
                if let Some(problem) = problem_at(declared, member, format!("{pointer}/{name}")) {
                    return Some(problem);
                }
            } else if additional == Some(&Value::Bool(false)) {
                return Some(format!("{pointer}/{name}"));
            } else if let Some(inner) = additional.filter(|inner| inner.is_object())
                && let Some(problem) = problem_at(inner, member, format!("{pointer}/{name}"))
            {
                return Some(problem);
            }
        }
    }
    None
}

fn as_f64_ref(value: &Value) -> Option<f64> {
    as_f64(value)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::value_problem;

    #[test]
    fn the_subset_reports_the_first_place() {
        let schema = json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "string", "maxLength": 2}}});
        assert_eq!(value_problem(&schema, &json!({"a": "ok"})), None);
        assert_eq!(
            value_problem(&schema, &json!({"a": "long"})).as_deref(),
            Some("/a")
        );
        assert_eq!(value_problem(&schema, &json!({})).as_deref(), Some("/a"));
        assert_eq!(
            value_problem(&json!({"type": "integer"}), &json!(1.0)),
            None
        );
        assert_eq!(
            value_problem(
                &json!({"anyOf": [{"type": "null"}, {"type": "string"}]}),
                &json!(3)
            )
            .as_deref(),
            Some("")
        );
    }
}
