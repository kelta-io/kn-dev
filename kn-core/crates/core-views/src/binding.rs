//! The closed binding language: `$route`, `$message`, `$state`, `$source`, `$formula`.

use core_formula::{Engine, FieldSchema, FieldType, Limits as FormulaLimits, ValueType};
use serde_json::{Map, Value};

use crate::definition::Walk;
use crate::{child, forbidden, is_name, state};

/// Where a binding sits, which decides what it may reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Position<'a> {
    /// A node's `visible`: a consumer source is refused.
    Visible,
    /// A text prop, a text node or a toast: `$message` is allowed.
    Text,
    /// Any other prop, action value or input.
    Value,
    /// A source's own input, for its dependency edges.
    Source(&'a str),
}

/// Exactly `{"$user": "id"}`: the closed token a client replaces with the signed-in user's id
/// (kn-dev spec p3/12 D4). In a prop it is a literal, judged by the prop's schema; outside props
/// it is an unknown binding.
pub(crate) fn is_user_token(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|members| members.len() == 1 && members.get("$user").and_then(Value::as_str) == Some("id"))
}

/// An object with a `$` member is always read as a binding.
pub(crate) fn is_binding(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|members| members.keys().any(|key| key.starts_with('$')))
}

fn exact(members: &Map<String, Value>, allowed: &[&str]) -> bool {
    members.keys().all(|key| allowed.contains(&key.as_str()))
}

const UNKNOWN: &str = "VIEW_BINDING_UNKNOWN";

/// Checks one binding at `pointer`; the diagnostics of `$source` in a guard stay at `root`.
pub(crate) fn check(value: &Value, pointer: &str, position: Position<'_>, walk: &mut Walk<'_>) {
    check_at(value, pointer, pointer, position, true, walk);
}

fn check_at(value: &Value, pointer: &str, root: &str, position: Position<'_>, formula: bool, walk: &mut Walk<'_>) {
    let Some(members) = value.as_object() else {
        walk.report.error(UNKNOWN, pointer, "A binding is an object");
        return;
    };
    let tags: Vec<&str> = ["$route", "$message", "$state", "$source", "$formula"]
        .into_iter()
        .filter(|tag| members.contains_key(*tag))
        .collect();
    let [tag] = tags.as_slice() else {
        walk.report
            .error(UNKNOWN, pointer, "A binding has exactly one known tag");
        return;
    };
    match *tag {
        "$route" => route(members, pointer, walk),
        "$state" => state_binding(members, pointer, walk),
        "$source" => source(members, pointer, root, position, walk),
        "$message" => message(members, pointer, root, position, walk),
        "$formula" if formula => formula_binding(members, pointer, root, position, walk),
        _ => walk
            .report
            .error(UNKNOWN, pointer, "A formula cannot be a formula's input"),
    }
}

fn route(members: &Map<String, Value>, pointer: &str, walk: &mut Walk<'_>) {
    if !exact(members, &["$route"]) || !members["$route"].as_str().is_some_and(is_name) {
        walk.report
            .error(UNKNOWN, pointer, "A route binding names one parameter");
    }
}

fn state_binding(members: &Map<String, Value>, pointer: &str, walk: &mut Walk<'_>) {
    let name = members["$state"].as_str();
    if !exact(members, &["$state"]) || !name.is_some_and(is_name) {
        walk.report.error(UNKNOWN, pointer, "A state binding names one entry");
        return;
    }
    if !name.is_some_and(|name| walk.state.contains_key(name)) {
        walk.reference("VIEW_STATE_UNRESOLVED", pointer, "The state entry is not declared");
    }
}

fn source(members: &Map<String, Value>, pointer: &str, root: &str, position: Position<'_>, walk: &mut Walk<'_>) {
    let name = members["$source"].as_str().unwrap_or_default();
    if !exact(members, &["$source", "path"]) || !is_name(name) {
        walk.report
            .error(UNKNOWN, pointer, "A source binding is a source name and a path");
        return;
    }
    let Some(path) = members.get("path").and_then(Value::as_array) else {
        walk.report
            .error(UNKNOWN, child(pointer, "path"), "A source binding needs a path");
        return;
    };
    if path.len() as u64 > walk.input.limits.max_binding_segments {
        walk.report.error(
            "VIEW_LIMIT_EXCEEDED",
            child(pointer, "path"),
            "The path has too many segments",
        );
    }
    for (index, segment) in path.iter().enumerate() {
        let safe = match segment {
            Value::String(text) => !text.is_empty() && !forbidden(text),
            Value::Number(number) => number.as_u64().is_some(),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => false,
        };
        if !safe {
            walk.report.error(
                UNKNOWN,
                format!("{pointer}/path/{index}"),
                "This path segment is not allowed",
            );
        }
    }
    let Some(activation) = walk.sources.get(name).copied() else {
        walk.reference("VIEW_SOURCE_UNRESOLVED", root, "The source is not declared");
        return;
    };
    match position {
        Position::Visible if !activation.control => {
            walk.report.error(
                "VIEW_VISIBILITY_SOURCE_MODE",
                root,
                "Visibility may read control sources only; mark the source activation control",
            );
        }
        Position::Source(owner) => {
            if walk.sources.get(owner).is_some_and(|source| source.control) && !activation.control {
                walk.report.error(
                    "VIEW_CONTROL_DEPENDENCY",
                    root,
                    "A control source may depend only on control sources",
                );
            }
            walk.edges.push((owner.to_owned(), name.to_owned()));
        }
        Position::Visible | Position::Text | Position::Value => {}
    }
}

fn message(members: &Map<String, Value>, pointer: &str, root: &str, position: Position<'_>, walk: &mut Walk<'_>) {
    if position != Position::Text {
        walk.report
            .error("VIEW_BINDING_POSITION", pointer, "A message binding fits text only");
        return;
    }
    let key = members["$message"].as_str().unwrap_or_default();
    let shaped = key.len() <= 120 && key.contains('.') && key.starts_with(|c: char| c.is_ascii_lowercase());
    if !exact(members, &["$message", "values"]) || !shaped {
        walk.report
            .error(UNKNOWN, pointer, "A message binding is a key and optional values");
        return;
    }
    if let Some(values) = members.get("values") {
        let Some(values) = values.as_object() else {
            walk.report.error(
                UNKNOWN,
                child(pointer, "values"),
                "A message's values are named bindings",
            );
            return;
        };
        for (name, value) in values {
            let at = format!("{}/{}", child(pointer, "values"), name);
            if !is_name(name) {
                walk.report.error(UNKNOWN, at, "This value name is not allowed");
                continue;
            }
            check_at(value, &at, root, Position::Value, false, walk);
        }
    }
}

fn formula_binding(
    members: &Map<String, Value>,
    pointer: &str,
    root: &str,
    position: Position<'_>,
    walk: &mut Walk<'_>,
) {
    const CODE: &str = "VIEW_FORMULA_INVALID";
    let Some(expression) = members["$formula"].as_str().filter(|text| !text.is_empty()) else {
        walk.report
            .error(UNKNOWN, pointer, "A formula binding holds an expression");
        return;
    };
    if !exact(members, &["$formula", "inputs"]) {
        walk.report.error(
            UNKNOWN,
            pointer,
            "A formula binding is an expression and optional inputs",
        );
        return;
    }
    let empty = Map::new();
    let inputs = match members.get("inputs") {
        None => &empty,
        Some(Value::Object(inputs)) => inputs,
        Some(_) => {
            walk.report.error(
                UNKNOWN,
                child(pointer, "inputs"),
                "A formula's inputs are named bindings",
            );
            return;
        }
    };
    let mut schema = FieldSchema::new();
    let mut typed = true;
    for (name, input) in inputs {
        let at = format!("{}/{}", child(pointer, "inputs"), name);
        if !is_name(name) {
            walk.report.error(UNKNOWN, at, "This input name is not allowed");
            continue;
        }
        check_at(input, &at, root, position, false, walk);
        match input_type(input, walk) {
            Some((value_type, nullable)) => {
                schema.insert(name.clone(), FieldType { value_type, nullable });
            }
            None => typed = false,
        }
    }
    let engine = Engine::default();
    let limits = FormulaLimits::default();
    if typed {
        let report = engine.check(expression, Some(&schema), limits);
        if !report.valid {
            walk.report
                .error(CODE, pointer, "The formula is not valid for its inputs");
        } else if position == Position::Visible
            && !matches!(report.inferred_type, Some(ValueType::Boolean | ValueType::Unknown))
        {
            walk.report.error(CODE, pointer, "A visibility formula must be boolean");
        }
        return;
    }
    // A source field whose type the caller cannot name: the expression's own check, and its
    // references, still run; the browser's typed evaluation decides the rest.
    match engine.extract_field_refs(expression, limits) {
        Ok(fields) => {
            if fields.iter().any(|field| !inputs.contains_key(field)) {
                walk.report
                    .error(CODE, pointer, "The formula reads a name that is not an input");
            }
        }
        Err(_) => walk.report.error(CODE, pointer, "The formula is not valid"),
    }
}

/// The formula type of a plain binding; `None` when it cannot be told here.
fn input_type(input: &Value, walk: &Walk<'_>) -> Option<(ValueType, bool)> {
    let members = input.as_object()?;
    if members.contains_key("$route") {
        return Some((ValueType::Text, true));
    }
    if let Some(name) = members.get("$state").and_then(Value::as_str) {
        return Some(
            walk.state
                .get(name)
                .map_or((ValueType::Json, true), |schema| state::formula_type(schema)),
        );
    }
    let name = members.get("$source")?.as_str()?;
    let source = walk.sources.get(name)?;
    let path = members.get("path")?.as_array()?;
    let field = path.iter().rev().find_map(Value::as_str)?;
    if field == "id" {
        return Some((ValueType::Text, true));
    }
    let attributes = path.iter().any(|segment| segment.as_str() == Some("attributes"));
    attributes
        .then(|| walk.input.catalog.field_type(source.collection, field))
        .flatten()
        .map(|kind| (kind, true))
}
