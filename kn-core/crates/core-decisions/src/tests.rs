#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use core_catalogs::money::CurrencyTable;
use serde_json::{Map, Value, json};

use crate::{EvalError, Limits, Table, run_tests};

fn table_of(attributes: Value) -> Result<Table, Vec<crate::Problem>> {
    Table::from_attributes(
        attributes.as_object().unwrap(),
        &Limits::default(),
        Arc::new(CurrencyTable::packaged()),
    )
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn levels(policy: &str, no_match: &str) -> Value {
    json!({
        "name": "levels",
        "inputs": [{"name": "amount", "type": "NUMBER"}],
        "outputs": [{"name": "level", "type": "NUMBER"}],
        "hitPolicy": policy,
        "noMatch": no_match,
        "rows": [
            {"name": "over-100", "when": "amount > 100", "then": {"level": 3}},
            {"name": "over-10", "when": "amount > 10", "then": {"level": 2}},
            {"name": "any", "when": "true", "then": {"level": 1}}
        ]
    })
}

/// R20, R21: the three hit policies and no match.
#[test]
fn first_unique_collect_and_nomatch() {
    let first = table_of(levels("first", "empty")).unwrap();
    let hit = first.evaluate(&object(json!({"amount": 500}))).unwrap();
    assert_eq!(hit.to_json()["outputs"], json!({"level": 3}));
    assert_eq!(hit.rows.len(), 1);

    let unique = table_of(levels("unique", "empty")).unwrap();
    assert_eq!(
        unique.evaluate(&object(json!({"amount": 500}))).unwrap_err(),
        EvalError::Ambiguous { rows: vec![0, 1, 2] }
    );

    let collect = table_of(levels("collect", "empty")).unwrap();
    let all = collect.evaluate(&object(json!({"amount": 50}))).unwrap().to_json();
    assert_eq!(all["results"].as_array().unwrap().len(), 2);
    assert_eq!(all["results"][0]["row"], 1);

    let mut none = levels("first", "error");
    none["rows"] = json!([{"when": "amount > 100", "then": {"level": 3}}]);
    let none = table_of(none).unwrap();
    assert_eq!(
        none.evaluate(&object(json!({"amount": 5}))).unwrap_err(),
        EvalError::NoMatch
    );
    let mut empty = levels("first", "empty");
    empty["rows"] = json!([{"when": "amount > 100", "then": {"level": 3}}]);
    let answer = table_of(empty)
        .unwrap()
        .evaluate(&object(json!({"amount": 5})))
        .unwrap();
    assert!(!answer.matched);
    assert_eq!(answer.to_json()["outputs"], json!({"level": null}));
}

/// R19: a condition sees the inputs only and is pure; `then` is typed.
#[test]
fn decision_schema_from_inputs() {
    let mut attributes = levels("first", "empty");
    attributes["rows"] = json!([{"when": "price > 1", "then": {"level": 1}}]);
    let problems = table_of(attributes).unwrap_err();
    assert_eq!(problems[0].pointer, "/data/attributes/rows/0/when");
    assert_eq!(problems[0].code, "FORMULA_INVALID");
    assert_eq!(problems[0].diagnostics[0].code, "UNKNOWN_FIELD");

    for expression in [
        "TODAY() > amount",
        "LOOKUP('t','f',NULL,'k',1) > 1",
        "FXRATE('USD','EUR','2026-01-01') > 1",
    ] {
        let mut attributes = levels("first", "empty");
        attributes["rows"] = json!([{"when": expression, "then": {"level": 1}}]);
        let problems = table_of(attributes).unwrap_err();
        assert_eq!(problems[0].diagnostics[0].code, "DECISION_PURE", "{expression}");
    }

    let mut attributes = levels("first", "empty");
    attributes["rows"] = json!([{"when": "amount", "then": {"level": 1}}]);
    assert_eq!(table_of(attributes).unwrap_err()[0].code, "type");

    let mut attributes = levels("first", "empty");
    attributes["rows"] = json!([{"when": "true", "then": {"level": "high"}}, {"when": "true", "then": {"level": 1, "extra": 1}}, {"when": "true", "then": {}}]);
    let problems = table_of(attributes).unwrap_err();
    let pointers: Vec<&str> = problems.iter().map(|p| p.pointer.as_str()).collect();
    assert_eq!(
        pointers,
        [
            "/data/attributes/rows/0/then/level",
            "/data/attributes/rows/1/then/extra",
            "/data/attributes/rows/2/then/level"
        ]
    );
}

/// R18, R23: names, duplicates, limits and identical `unique` conditions.
#[test]
fn definition_checks() {
    let mut attributes = levels("first", "empty");
    attributes["outputs"] = json!([{"name": "amount", "type": "NUMBER"}]);
    assert_eq!(table_of(attributes).unwrap_err()[0].code, "duplicate");

    let mut attributes = levels("first", "empty");
    attributes["inputs"] = json!([{"name": "1bad", "type": "NUMBER"}]);
    assert_eq!(table_of(attributes).unwrap_err()[0].code, "pattern");

    let mut attributes = levels("bogus", "empty");
    attributes["rows"] = json!([]);
    let codes: Vec<&str> = table_of(attributes).unwrap_err().iter().map(|p| p.code).collect();
    assert_eq!(codes, ["enum", "maxItems"]);

    let mut attributes = levels("unique", "empty");
    attributes["rows"] = json!([
        {"when": "amount  > 1", "then": {"level": 1}},
        {"when": "amount > 1", "then": {"level": 2}}
    ]);
    let problems = table_of(attributes).unwrap_err();
    assert_eq!(problems[0].code, "decisionOverlap");
    assert_eq!(problems[0].pointer, "/data/attributes/rows/1/when");

    let limits = Limits {
        max_rows: 2,
        ..Limits::default()
    };
    let problems = Table::from_attributes(
        levels("first", "empty").as_object().unwrap(),
        &limits,
        Arc::new(CurrencyTable::packaged()),
    )
    .unwrap_err();
    assert_eq!(problems[0].code, "maxItems");
}

/// R30: input types, required and unknown inputs.
#[test]
fn inputs_are_checked() {
    let mut attributes = levels("first", "empty");
    attributes["inputs"] =
        json!([{"name": "amount", "type": "NUMBER", "required": true}, {"name": "day", "type": "DATE"}]);
    let table = table_of(attributes).unwrap();
    let invalid = |inputs: Value| table.evaluate(&object(inputs)).unwrap_err();
    assert_eq!(
        invalid(json!({"amount": "x"})),
        EvalError::InputInvalid { input: "amount".into() }
    );
    assert_eq!(invalid(json!({})), EvalError::InputInvalid { input: "amount".into() });
    assert_eq!(
        invalid(json!({"amount": 1, "other": 1})),
        EvalError::InputInvalid { input: "other".into() }
    );
    assert_eq!(
        invalid(json!({"amount": 1, "day": "2026-02-30"})),
        EvalError::InputInvalid { input: "day".into() }
    );
    assert!(
        table
            .evaluate(&object(json!({"amount": "12.50", "day": "2026-02-28"})))
            .is_ok()
    );
}

/// R24: the table shares one step budget; exhausting it is `Decision.Limit`.
#[test]
fn step_budget_is_shared() {
    let mut attributes = levels("collect", "empty");
    let rows: Vec<Value> = (0..50)
        .map(|i| json!({"when": format!("amount > {i} && amount + {i} > 0 && amount * 2 > {i}"), "then": {"level": i}}))
        .collect();
    attributes["rows"] = Value::Array(rows);
    let roomy = table_of(attributes.clone()).unwrap();
    assert!(roomy.evaluate(&object(json!({"amount": 5}))).is_ok());
    let tight = Limits {
        max_eval_steps: 60,
        ..Limits::default()
    };
    let tight = Table::from_attributes(
        attributes.as_object().unwrap(),
        &tight,
        Arc::new(CurrencyTable::packaged()),
    )
    .unwrap();
    assert_eq!(
        tight.evaluate(&object(json!({"amount": 5}))).unwrap_err(),
        EvalError::Limit
    );
}

/// R33: embedded tests, matched, no match, errors, money and number normalization.
#[test]
fn embedded_tests_run() {
    let mut attributes = levels("first", "empty");
    attributes["tests"] = json!([
        {"name": "big", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": 3}}},
        {"name": "text-number", "inputs": {"amount": "20"}, "expect": {"matched": true, "outputs": {"level": 2.0}}},
        {"name": "wrong", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": 1}}}
    ]);
    let table = table_of(attributes).unwrap();
    let failures = run_tests(&table);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].name, "wrong");
    assert_eq!(failures[0].index, 2);
    assert_eq!(failures[0].actual["outputs"], json!({"level": 3}));

    let attributes = json!({
        "name": "fees",
        "inputs": [{"name": "tier", "type": "TEXT"}],
        "outputs": [{"name": "fee", "type": "MONEY"}],
        "hitPolicy": "first",
        "noMatch": "error",
        "rows": [{"when": "tier == 'gold'", "then": {"fee": {"amount": "10.5", "currency": "USD"}}}],
        "tests": [
            {"name": "gold", "inputs": {"tier": "gold"}, "expect": {"matched": true, "outputs": {"fee": {"amount": "10.50", "currency": "USD"}}}},
            {"name": "none", "inputs": {"tier": "tin"}, "expect": {"error": "NoMatch"}}
        ]
    });
    assert!(run_tests(&table_of(attributes).unwrap()).is_empty());
    let bad = json!({
        "name": "fees", "inputs": [{"name": "tier", "type": "TEXT"}], "outputs": [{"name": "fee", "type": "MONEY"}],
        "rows": [{"when": "true", "then": {"fee": {"amount": "10.555", "currency": "USD"}}}]
    });
    assert_eq!(
        table_of(bad).unwrap_err()[0].pointer,
        "/data/attributes/rows/0/then/fee"
    );
}

/// R25: the shared vectors, the same answer on every pod and runtime.
#[test]
fn same_inputs_same_result_on_two_pods() {
    let file: Value = serde_json::from_str(include_str!("../vectors/decisions.vectors.json")).unwrap();
    let table = table_of(file["table"].clone()).unwrap();
    for case in file["cases"].as_array().unwrap() {
        let twice: Vec<Value> = (0..2)
            .map(|_| table.evaluate(case["inputs"].as_object().unwrap()).unwrap().to_json())
            .collect();
        assert_eq!(twice[0], twice[1]);
        assert_eq!(twice[0], case["expect"], "{}", case["inputs"]);
    }
}
