//! Typed local state (spec p2/29 → Typed local state): the closed schema subset, its default,
//! and the formula type a state entry gives an input.

use core_formula::ValueType;
use serde_json::{Map, Value};

use crate::pattern::Patterns;
use crate::value::{Mismatch, check};
use crate::{Report, child, forbidden};

const SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const KEYWORDS: [&str; 15] = [
    "type",
    "maxLength",
    "minLength",
    "pattern",
    "enum",
    "format",
    "minimum",
    "maximum",
    "items",
    "maxItems",
    "properties",
    "required",
    "additionalProperties",
    "x-kn-formula-type",
    "description",
];

/// The concrete type of a schema, without its optional `null`.
fn concrete(schema: &Map<String, Value>) -> Option<&str> {
    match schema.get("type")? {
        Value::String(name) => Some(name),
        Value::Array(names) if names.len() == 2 => {
            let mut names = names.iter().filter_map(Value::as_str);
            let (first, second) = (names.next()?, names.next()?);
            match (first, second) {
                ("null", other) | (other, "null") if other != "null" => Some(other),
                _ => None,
            }
        }
        Value::Array(_) | Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
    }
}

/// Checks one schema of the closed subset.
pub(crate) fn schema(value: &Value, pointer: &str, depth: u64, limit: u64, report: &mut Report) {
    const CODE: &str = "VIEW_STATE_SCHEMA";
    if depth > limit {
        report.error("VIEW_LIMIT_EXCEEDED", pointer, "The state schema is nested too deeply");
        return;
    }
    let Some(members) = value.as_object() else {
        report.error(CODE, pointer, "A state schema is an object");
        return;
    };
    for name in members.keys() {
        if !KEYWORDS.contains(&name.as_str()) {
            report.error(
                CODE,
                child(pointer, name),
                "This schema keyword is not allowed in view state",
            );
        }
    }
    let Some(kind) = concrete(members) else {
        report.error(
            CODE,
            child(pointer, "type"),
            "State has one concrete type, optionally with null",
        );
        return;
    };
    match kind {
        "string" => {
            if members.get("maxLength").and_then(Value::as_u64).is_none() {
                report.error(CODE, child(pointer, "maxLength"), "A string needs a finite maxLength");
            }
            if members.get("x-kn-formula-type").is_some() && members.get("pattern").is_none() {
                report.error(
                    CODE,
                    child(pointer, "pattern"),
                    "An exact decimal needs the decimal wire pattern",
                );
            }
        }
        "integer" => {
            for bound in ["minimum", "maximum"] {
                let safe = members
                    .get(bound)
                    .and_then(Value::as_i64)
                    .is_some_and(|number| number.abs() <= SAFE_INTEGER);
                if !safe {
                    report.error(CODE, child(pointer, bound), "An integer needs a finite safe bound");
                }
            }
        }
        "array" => {
            if members.get("maxItems").and_then(Value::as_u64).is_none() {
                report.error(CODE, child(pointer, "maxItems"), "An array needs a finite maxItems");
            }
            match members.get("items") {
                Some(item) if item.is_object() => schema(item, &child(pointer, "items"), depth + 1, limit, report),
                _ => report.error(CODE, child(pointer, "items"), "An array needs one items schema"),
            }
        }
        "object" => object(members, pointer, depth, limit, report),
        "boolean" | "null" => {}
        _ => report.error(CODE, child(pointer, "type"), "This state type is not supported"),
    }
}

fn object(members: &Map<String, Value>, pointer: &str, depth: u64, limit: u64, report: &mut Report) {
    const CODE: &str = "VIEW_STATE_SCHEMA";
    if members.get("additionalProperties") != Some(&Value::Bool(false)) {
        report.error(
            CODE,
            child(pointer, "additionalProperties"),
            "An object needs additionalProperties: false",
        );
    }
    let Some(properties) = members.get("properties").and_then(Value::as_object) else {
        report.error(CODE, child(pointer, "properties"), "An object needs properties");
        return;
    };
    let base = child(pointer, "properties");
    for (name, sub) in properties {
        if forbidden(name) {
            report.error(CODE, child(&base, name), "This member name is not allowed");
        }
        schema(sub, &child(&base, name), depth + 1, limit, report);
    }
    if let Some(required) = members.get("required").and_then(Value::as_array) {
        for (index, name) in required.iter().enumerate() {
            if !name.as_str().is_some_and(|name| properties.contains_key(name)) {
                report.error(
                    CODE,
                    format!("{pointer}/required/{index}"),
                    "A required member must be declared",
                );
            }
        }
    }
}

/// The mismatches of `value` against an entry's schema.
pub(crate) fn mismatches(patterns: &Patterns, schema: &Value, value: &Value, pointer: &str) -> Vec<Mismatch> {
    let mut out = Vec::new();
    check(patterns, schema, value, pointer, &mut |_, _, _| false, &mut out);
    out
}

/// The formula type of a state entry (spec p2/29 → Typed local state).
pub(crate) fn formula_type(schema: &Value) -> (ValueType, bool) {
    let Some(members) = schema.as_object() else {
        return (ValueType::Json, true);
    };
    let nullable = matches!(members.get("type"), Some(Value::Array(_)));
    let kind = match concrete(members) {
        Some("boolean") => ValueType::Boolean,
        Some("integer") => ValueType::Number,
        Some("string") => match (
            members.get("x-kn-formula-type").and_then(Value::as_str),
            members.get("format").and_then(Value::as_str),
        ) {
            (Some("NUMBER"), _) => ValueType::Number,
            (_, Some("date")) => ValueType::Date,
            (_, Some("date-time")) => ValueType::Datetime,
            _ => ValueType::Text,
        },
        _ => ValueType::Json,
    };
    (kind, nullable)
}
