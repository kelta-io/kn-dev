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

/// Kn-dev spec p8/40 R40: a host that reads `account.region` (text) and `account.quota` (number).
#[derive(Debug)]
struct Accounts;

impl crate::RelatedCatalog for Accounts {
    fn resolve(&self, path: &str) -> Result<FieldType, crate::Refusal> {
        let value_type = match path {
            "account.region" => ValueType::Text,
            "account.quota" => ValueType::Number,
            _ => return Err(crate::Refusal::new("RELATED_REFERENCE", "Not a reference")),
        };
        Ok(FieldType {
            value_type,
            nullable: false,
        })
    }
}

fn related_engine() -> Engine {
    Engine::with_capabilities(crate::Capabilities {
        related: Some(std::sync::Arc::new(Accounts)),
        ..crate::Capabilities::default()
    })
}

/// R40, R43, R52: a path is one operand of the end field's type, always nullable; every old
/// expression means what it did; each refusal stands at the path.
#[test]
fn paths_parse_and_old_formulas_are_unchanged() {
    let engine = related_engine();
    let schema = schema();
    let compiled = engine
        .compile(
            "IF(count > 1, account.region, 'none')",
            Some(&schema),
            Limits::default(),
        )
        .unwrap();
    assert_eq!(compiled.field_refs(), ["count", "account.region"]);
    assert_eq!(compiled.inferred_type(), ValueType::Text);
    assert!(compiled.nullable());
    assert_eq!(
        engine
            .evaluate(
                &compiled,
                &record(json!({"count": 2, "account.region": "EMEA"})),
                &environment(),
                Limits::default()
            )
            .unwrap(),
        json!("EMEA")
    );
    // The type of the end counts: text and a number do not add up to a boolean condition.
    assert_eq!(
        engine
            .compile("account.quota AND true", Some(&schema), Limits::default())
            .is_ok(),
        engine
            .compile("count AND true", Some(&schema), Limits::default())
            .is_ok()
    );
    let refused = |engine: &Engine, expression: &str| {
        let problem = engine
            .compile(expression, Some(&schema), Limits::default())
            .unwrap_err();
        (problem.code, problem.position)
    };
    assert_eq!(
        refused(&engine, "'é' = status.name"),
        ("RELATED_REFERENCE".to_owned(), Some(6))
    );
    assert_eq!(
        refused(&Engine::default(), "count > 1 AND account.region = 'x'"),
        ("RELATED_UNAVAILABLE".to_owned(), Some(14))
    );
    assert_eq!(
        refused(&engine, "count + missing"),
        ("UNKNOWN_FIELD".to_owned(), Some(8))
    );
    for old in ["count*.5", "1.+count", "count/2.5", "MAX(count,.5)"] {
        assert_eq!(
            engine.extract_field_refs(old, Limits::default()).unwrap(),
            ["count"],
            "{old}"
        );
    }
    for broken in [
        "account.",
        "account .region",
        "account. region",
        "account..region",
        ".region",
        "a.LEN('x')",
    ] {
        assert_eq!(
            engine
                .compile(broken, Some(&schema), Limits::default())
                .unwrap_err()
                .code,
            "SYNTAX",
            "{broken}"
        );
    }
}

/// R43: the prior-value functions compare the record with itself only.
#[test]
fn prior_values_take_no_path() {
    for expression in ["PRIORVALUE(account.region)", "ISCHANGED(account.region)"] {
        let problem = related_engine()
            .compile_rule(expression, Some(&schema()), Limits::default())
            .unwrap_err();
        assert_eq!(problem.code, "RELATED_UNAVAILABLE", "{expression}");
        assert_eq!(problem.position, expression.find("account").map(|at| at as u32));
    }
}

/// Kn-dev spec p8/40 R21: the catalog the formula editor reads names every function of the
/// engine once, with the argument count the engine asks for.
#[test]
fn function_catalog_matches_builtins() {
    let catalog: Json =
        serde_json::from_str(include_str!("../../../../kn-protocol/ui/formula-functions.json")).unwrap();
    let listed: BTreeMap<&str, usize> = catalog["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let name = entry["name"].as_str().unwrap();
            assert_eq!(entry["messageKey"], format!("blocks.fieldBinder.functions.{name}"));
            let required = entry["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|argument| argument.get("optional") != Some(&json!(true)))
                .count();
            (name, required)
        })
        .collect();
    assert_eq!(listed.len(), catalog["functions"].as_array().unwrap().len());
    let mut engine: BTreeMap<&str, usize> = crate::builtins::ALL
        .iter()
        .map(|builtin| (builtin.name(), builtin.min_args()))
        .collect();
    for function in crate::CalendarFn::ALL {
        engine.insert(function.formula_name(), function.arity().0);
    }
    engine.insert("LOOKUP", 5);
    engine.insert("LOOKUPREQUIRED", 5);
    engine.insert("DECIDE", 2);
    engine.insert("PRIORVALUE", 1);
    engine.insert("ISCHANGED", 1);
    assert_eq!(listed.keys().collect::<Vec<_>>(), engine.keys().collect::<Vec<_>>());
    for (name, required) in listed {
        // The references take some functions with no argument at all (`LEN()`); the editor offers
        // the one they are for.
        let least = engine[name];
        let forgiven = least == 0 && required == 1 && !matches!(name, "TODAY" | "NOW");
        assert!(required == least || forgiven, "{name}: {required} for {least}");
    }
}
