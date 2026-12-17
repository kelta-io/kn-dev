//! Unit tests of the prior-value functions (kn-dev spec p2/47 R16, R17).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use serde_json::{Map, Value as Json, json};

use crate::{Engine, Environment, FieldSchema, FieldType, Limits, ValueType};

fn schema() -> FieldSchema {
    BTreeMap::from([
        (
            "count".to_owned(),
            FieldType {
                value_type: ValueType::Number,
                nullable: true,
            },
        ),
        (
            "status".to_owned(),
            FieldType {
                value_type: ValueType::Text,
                nullable: true,
            },
        ),
    ])
}

fn environment() -> Environment {
    Environment::new("2026-11-06T00:00:00Z", "UTC").unwrap()
}

fn record(value: Json) -> Map<String, Json> {
    value.as_object().unwrap().clone()
}

/// R16: both functions compile in a rule and nowhere else, whatever the case or the nesting.
#[test]
fn prior_value_only_in_rules() {
    let engine = Engine::default();
    let schema = schema();
    for expression in [
        "PRIORVALUE(count)",
        "ISCHANGED(status)",
        "priorvalue(count) > 1",
        "IF(true, ISCHANGED(status), false)",
        "NOT(ISBLANK(PRIORVALUE(status)))",
    ] {
        let refused = engine
            .compile(expression, Some(&schema), Limits::default())
            .unwrap_err();
        assert_eq!(refused.code, "PRIOR_VALUE_UNAVAILABLE", "{expression}");
        let refused = engine.compile(expression, None, Limits::default()).unwrap_err();
        assert_eq!(refused.code, "PRIOR_VALUE_UNAVAILABLE", "{expression}");
    }
    assert!(
        engine
            .compile_rule("count > PRIORVALUE(count)", Some(&schema), Limits::default())
            .is_ok()
    );
}

/// R16: the argument is a literal field of the collection.
#[test]
fn prior_value_takes_a_field_name() {
    let engine = Engine::default();
    let schema = schema();
    for expression in [
        "PRIORVALUE(1)",
        "PRIORVALUE(count + 1)",
        "ISCHANGED(missing)",
        "PRIORVALUE()",
    ] {
        assert!(
            engine
                .compile_rule(expression, Some(&schema), Limits::default())
                .is_err(),
            "{expression}"
        );
    }
}

/// R17: naming a field in a prior-value function is a read of it, and the host is told which
/// stored values the rule needs.
#[test]
fn a_prior_value_is_a_read_and_a_need() {
    let engine = Engine::default();
    let schema = schema();
    let compiled = engine
        .compile_rule("ISCHANGED(status) && count > 1", Some(&schema), Limits::default())
        .unwrap();
    let mut refs: Vec<&str> = compiled.field_refs().iter().map(String::as_str).collect();
    refs.sort_unstable();
    assert_eq!(refs, ["count", "status"]);
    assert_eq!(compiled.prior_refs(), ["status"]);
    let plain = engine.compile("count > 1", Some(&schema), Limits::default()).unwrap();
    assert!(plain.prior_refs().is_empty());
}

/// R16: the stored value and the comparison.
#[test]
fn rule_evaluation_reads_the_stored_record() {
    let engine = Engine::default();
    let schema = schema();
    let compiled = engine
        .compile_rule(
            "ISCHANGED(status) && count < PRIORVALUE(count)",
            Some(&schema),
            Limits::default(),
        )
        .unwrap();
    let run = |after: Json, before: Option<Json>| {
        let before = before.map(record);
        engine
            .evaluate_rule(
                &compiled,
                &record(after),
                before.as_ref(),
                &environment(),
                Limits::default(),
            )
            .unwrap()
    };
    assert_eq!(
        run(
            json!({"status": "B", "count": 1}),
            Some(json!({"status": "A", "count": 5}))
        ),
        json!(true)
    );
    assert_eq!(
        run(
            json!({"status": "A", "count": 1}),
            Some(json!({"status": "A", "count": 5}))
        ),
        json!(false)
    );
    // A create has no stored record: the prior value is blank, and nothing is less than blank.
    assert_eq!(run(json!({"status": "A", "count": 1}), None), json!(false));
}
