//! The tests a table carries (R33): run on save, on a config plan and by `kn config test`.

use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use crate::definition::{HitPolicy, IoType, Table};
use crate::evaluate::{EvalError, Outcome};

/// One failed test: what it expected and what the table answered (outputs only, R33).
#[derive(Clone, Debug, PartialEq)]
pub struct TestFailure {
    /// The test's index in `tests`.
    pub index: usize,
    /// Its name.
    pub name: String,
    /// What it expected.
    pub expected: Value,
    /// What the table answered.
    pub actual: Value,
}

fn same(kind: Option<IoType>, a: &Value, b: &Value) -> bool {
    match kind {
        Some(IoType::Number) => match (decimal(a), decimal(b)) {
            (Some(a), Some(b)) => a == b,
            _ => a == b,
        },
        Some(IoType::Money) => match (
            core_catalogs::money::wire_members(a),
            core_catalogs::money::wire_members(b),
        ) {
            (Some((x, cx)), Some((y, cy))) => {
                cx == cy && decimal(&Value::String(x.to_owned())) == decimal(&Value::String(y.to_owned()))
            }
            _ => a == b,
        },
        _ => a == b,
    }
}

fn decimal(value: &Value) -> Option<Decimal> {
    match value {
        Value::Number(n) => n.to_string().parse().ok(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn outputs_match(table: &Table, expected: &Value, actual: &Map<String, Value>) -> bool {
    let Some(expected) = expected.as_object() else {
        return false;
    };
    expected.len() == actual.len()
        && expected.iter().all(|(name, value)| {
            actual.get(name).is_some_and(|got| {
                let kind = table
                    .definition
                    .outputs
                    .iter()
                    .find(|o| &o.name == name)
                    .map(|o| o.kind);
                same(kind, value, got)
            })
        })
}

/// What a test expected, as the table answers in the same shape (R33).
fn actual_of(result: &Result<Outcome, EvalError>) -> Value {
    match result {
        Ok(outcome) => outcome.to_json(),
        Err(EvalError::NoMatch) => json!({"error": "NoMatch"}),
        Err(EvalError::Ambiguous { .. }) => json!({"error": "Ambiguous"}),
        Err(EvalError::Limit) => json!({"error": "Limit"}),
        Err(EvalError::InputInvalid { .. }) => json!({"error": "InputInvalid"}),
    }
}

fn passes(table: &Table, expect: &Value, result: &Result<Outcome, EvalError>) -> bool {
    if let Some(error) = expect.get("error").and_then(Value::as_str) {
        return actual_of(result).get("error").and_then(Value::as_str) == Some(error);
    }
    let Ok(outcome) = result else {
        return false;
    };
    if expect.get("matched").and_then(Value::as_bool) != Some(outcome.matched) {
        return false;
    }
    if table.definition.hit_policy == HitPolicy::Collect {
        let Some(want) = expect.get("results").and_then(Value::as_array) else {
            return !outcome.matched || expect.get("results").is_none() && outcome.rows.is_empty();
        };
        return want.len() == outcome.rows.len()
            && want
                .iter()
                .zip(&outcome.rows)
                .all(|(want, hit)| outputs_match(table, want.get("outputs").unwrap_or(&Value::Null), &hit.outputs));
    }
    match outcome.rows.first() {
        None => true,
        Some(hit) => outputs_match(table, expect.get("outputs").unwrap_or(&Value::Null), &hit.outputs),
    }
}

/// Runs every test of the table with the evaluator of R20-R25 (no database) and returns the
/// failures, in order (R33).
pub fn run_tests(table: &Table) -> Vec<TestFailure> {
    table
        .definition
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            let result = table.evaluate(&test.inputs);
            if passes(table, &test.expect, &result) {
                return None;
            }
            Some(TestFailure {
                index,
                name: test.name.clone(),
                expected: test.expect.clone(),
                actual: actual_of(&result),
            })
        })
        .collect()
}
