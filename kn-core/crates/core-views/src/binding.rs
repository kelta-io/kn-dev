//! The closed binding language: `$route`, `$message`, `$state`, `$source`, `$formula`.

use core_formula::{Engine, FieldSchema, FieldType, Limits as FormulaLimits, ValueType};
use serde_json::{Map, Value};

use crate::definition::{SourceFacts, Walk};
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
    let mut all_safe = true;
    for (index, segment) in path.iter().enumerate() {
        let safe = match segment {
            // `relationships` is `result_shape`'s to admit or refuse, by its place (p8/20 R4).
            Value::String(text) => !text.is_empty() && (text == RELATIONSHIPS || !forbidden(text)),
            Value::Number(number) => number.as_u64().is_some(),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => false,
        };
        if !safe {
            all_safe = false;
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
    if all_safe {
        result_shape(path, activation, pointer, walk);
    }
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

/// JSON:API 1.1's top-level members, and `error` (the read's error, kn-ui-core `resolve_source`).
const TOP_LEVEL: [&str; 5] = ["data", "included", "links", "meta", "error"];
/// A resource object's members (JSON:API 1.1 §7.2).
const RESOURCE: [&str; 6] = ["type", "id", "attributes", "relationships", "links", "meta"];

const RELATIONSHIPS: &str = "relationships";

/// Kn-dev spec p8/20 R1–R3: the one place a path may name `relationships`, a to-one reference's id
/// (or type) in a `record` or `query` source's record. `true` when the path is refused or the
/// check is done; `false` when the path names no relationship.
fn reference_id(path: &[Value], source: SourceFacts<'_>, pointer: &str, walk: &mut Walk<'_>) -> bool {
    let Some(at) = path.iter().position(|segment| segment.as_str() == Some(RELATIONSHIPS)) else {
        return false;
    };
    let mut refuse = |index: usize, message: &str| {
        walk.report
            .error("VIEW_SOURCE_PATH_INVALID", format!("{pointer}/path/{index}"), message);
        true
    };
    let (placed, shape) = match source.kind {
        "record" => (
            at == 1,
            "A reference's id is [\"data\", \"relationships\", <field>, \"data\", \"id\"]",
        ),
        "query" => (
            at == 2 && path[1].is_number(),
            "A reference's id is [\"data\", 0, \"relationships\", <field>, \"data\", \"id\"]",
        ),
        _ => (false, "Only a record or query source's path reads a reference"),
    };
    if !placed || path[0].as_str() != Some("data") {
        return refuse(at, shape);
    }
    let field = at + 1;
    let Some(segment) = path.get(field) else { return true };
    let Some(name) = segment.as_str().filter(|name| *name != RELATIONSHIPS) else {
        return refuse(field, shape);
    };
    for (index, segment) in path.iter().enumerate().skip(field + 1) {
        let fits = match index - field {
            1 => segment.as_str() == Some("data"),
            2 => matches!(segment.as_str(), Some("id" | "type")),
            _ => false,
        };
        if !fits {
            return refuse(index, shape);
        }
    }
    if !source.select.is_empty() && !source.select.iter().any(|item| item.as_str() == Some(name)) {
        return refuse(
            field,
            "The source's select does not name this reference, so its result has no id",
        );
    }
    let known = walk.input.catalog.collection_fields(source.collection);
    if known.is_some_and(|fields| !fields.iter().any(|item| item.name == name && item.references.is_some())) {
        walk.reference(
            "VIEW_SOURCE_UNRESOLVED",
            &format!("{pointer}/path/{field}"),
            "This is not a reference field of the source's collection",
        );
    }
    true
}

/// Kn-dev spec p8/11 R1: a source binding's path starts at the source's whole result, whose shape
/// a `record`, `query`, `aggregate`, `metric` or `report` source fixes. A `module-route` source's answer is
/// the module's and stays unchecked. A path that stops early is valid.
fn result_shape(path: &[Value], source: SourceFacts<'_>, pointer: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_PATH_INVALID";
    if reference_id(path, source, pointer, walk) {
        return;
    }
    if source.kind == "report" {
        // Kn-dev spec p11/02 R41: a dataset in block form is `{rows, total}`.
        if path
            .first()
            .is_some_and(|first| !matches!(first.as_str(), Some("rows" | "total")))
        {
            walk.report.error(
                CODE,
                format!("{pointer}/path/0"),
                "A report source's result starts with rows or total: use [\"total\", \"<value>\"]",
            );
        }
        return;
    }
    let (start, list) = match source.kind {
        "record" => (
            "A record source's result starts with data, meta or error: use [\"data\", \"attributes\", …]",
            false,
        ),
        "query" => (
            "A query source's result starts with data, meta or error: use [\"data\", 0, \"attributes\", …]",
            true,
        ),
        "aggregate" => (
            "An aggregate source's result starts with data, meta or error: use [\"data\", \"attributes\", \"groups\"]",
            false,
        ),
        "metric" => (
            "A metric source's result starts with data, meta or error: use [\"data\", \"attributes\", …]",
            false,
        ),
        _ => return,
    };
    let at = |index: usize| format!("{pointer}/path/{index}");
    let Some(first) = path.first() else { return };
    if !first.as_str().is_some_and(|text| TOP_LEVEL.contains(&text)) {
        walk.report.error(CODE, at(0), start);
        return;
    }
    if first.as_str() != Some("data") {
        return;
    }
    let mut member = 1;
    if list {
        match path.get(1) {
            None => return,
            Some(Value::Number(_)) => member = 2,
            Some(_) => {
                walk.report.error(
                    CODE,
                    at(1),
                    "A query's data is a list of records: use an index, as [\"data\", 0, \"attributes\", …]",
                );
                return;
            }
        }
    }
    let Some(segment) = path.get(member) else { return };
    if !segment.as_str().is_some_and(|text| RESOURCE.contains(&text)) {
        walk.report.error(
            CODE,
            at(member),
            "After data comes a member of a resource: type, id, attributes, relationships, links or meta",
        );
        return;
    }
    if segment.as_str() != Some("attributes") || !matches!(source.kind, "record" | "query") {
        return;
    }
    let field = member + 1;
    let Some(name) = path.get(field).and_then(Value::as_str) else {
        return;
    };
    let known = walk.input.catalog.collection_fields(source.collection);
    if known.is_some_and(|fields| !fields.iter().any(|item| item.name == name)) {
        walk.reference(
            "VIEW_SOURCE_UNRESOLVED",
            &at(field),
            "This field is not part of the source's collection",
        );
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
