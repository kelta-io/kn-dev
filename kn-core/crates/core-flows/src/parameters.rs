//! A task's `parameters` against its tool's `inputSchema` (spec p3/02 C3): each literal member is
//! validated, a required member must be given as a literal or a dynamic `.$` member, and a member
//! the schema does not allow is refused. `.$` members may sit at any depth (C2): an object literal
//! that holds one is checked the same way against its property's schema, member by member. A
//! dynamic value, and an array that holds one, is checked when the run reads it (spec p3/03).

use core_catalogs::json_schema;
use serde_json::{Map, Value, json};

use crate::{FLOW_PARAMETERS_INVALID, Problem, escape};

/// A pattern's backtracking budget, as the catalogs check their own schemas.
const BACKTRACK_LIMIT: usize = 1_000_000;

pub(crate) fn problem(at: &str, constraint: &str, message: impl Into<String>) -> Problem {
    let mut problem = Problem::new(FLOW_PARAMETERS_INVALID, at, message);
    problem.meta.insert("constraint".into(), json!(constraint));
    problem
}

/// The annotation of a parameter that is always written in the flow (kn-dev spec p8/42 R3).
const LITERAL: &str = "x-kn-literal";

/// Whether `schema` marks a value literal, itself or a member or item at any depth.
fn wants_literal(schema: &Value) -> bool {
    let within = |keyword: &str| schema.get(keyword).is_some_and(wants_literal);
    schema.get(LITERAL) == Some(&Value::Bool(true))
        || schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|members| members.values().any(wants_literal))
        || within("items")
        || within("additionalProperties")
}

fn literal_only(at: &str, name: &str) -> Problem {
    problem(
        at,
        "literalOnly",
        format!("The parameter '{name}' is always written in the flow: no path can give it"),
    )
}

/// Whether a literal holds a dynamic member at any depth.
pub(crate) fn holds_dynamic(value: &Value) -> bool {
    match value {
        Value::Object(members) => members
            .iter()
            .any(|(key, member)| key.ends_with(".$") || holds_dynamic(member)),
        Value::Array(items) => items.iter().any(holds_dynamic),
        _ => false,
    }
}

/// The problems of `parameters` (at `at`) against `schema`.
pub(crate) fn check(parameters: &Map<String, Value>, schema: &Value, at: &str) -> Vec<Problem> {
    let mut problems = Vec::new();
    let properties = schema.get("properties").and_then(Value::as_object);
    let additional = schema.get("additionalProperties");
    for name in schema.get("required").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = name.as_str() else {
            continue;
        };
        if !parameters.contains_key(name) && !parameters.contains_key(&format!("{name}.$")) {
            problems.push(problem(
                at,
                "required",
                format!("The tool needs the parameter '{name}', as a literal or a dynamic '{name}.$'"),
            ));
        }
    }
    for (key, value) in parameters {
        let here = format!("{at}/{}", escape(key));
        let (name, dynamic) = match key.strip_suffix(".$") {
            Some(name) => (name, true),
            None => (key.as_str(), false),
        };
        let member_schema = match properties.and_then(|p| p.get(name)) {
            Some(schema) => Some(schema),
            None if additional == Some(&Value::Bool(false)) => {
                problems.push(problem(
                    &here,
                    "additionalProperties",
                    format!("The tool takes no parameter '{name}'"),
                ));
                continue;
            }
            None => additional.filter(|a| a.is_object()),
        };
        let Some(member_schema) = member_schema else {
            continue;
        };
        if dynamic {
            // A path anywhere above a literal parameter would give it too.
            if wants_literal(member_schema) {
                problems.push(literal_only(&here, name));
            }
            continue;
        }
        if holds_dynamic(value) {
            if member_schema.get(LITERAL) == Some(&Value::Bool(true)) {
                problems.push(literal_only(&here, name));
                continue;
            }
            match value {
                Value::Object(members) => problems.extend(check(members, member_schema, &here)),
                Value::Array(items) => {
                    if let Some(schema) = member_schema.get("items").filter(|items| wants_literal(items)) {
                        for (index, item) in items.iter().enumerate() {
                            if let Value::Object(members) = item {
                                problems.extend(check(members, schema, &format!("{here}/{index}")));
                            }
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        for violation in json_schema::validate(member_schema, value, BACKTRACK_LIMIT) {
            problems.push(problem(
                &format!("{here}{}", violation.path),
                violation.code,
                format!("Parameter '{name}': {}", violation.message),
            ));
        }
    }
    problems
}
