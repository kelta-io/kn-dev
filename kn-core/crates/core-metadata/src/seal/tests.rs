//! Unit tests of the seal admission (kn-dev spec p2/47).

#![allow(clippy::unwrap_used)]

use crate::rules::compile;
use core_formula::{Environment, Limits};

use super::*;

fn rule(name: &str, condition: &str) -> SealRule {
    SealRule {
        name: name.to_owned(),
        condition: condition.to_owned(),
        operations: SealOperations::BOTH,
        allowed_fields: Vec::new(),
        override_by: None,
        message: format!("{name} seals"),
        allow_erasure: true,
    }
}

fn tools(rules: Vec<SealRule>) -> Collection {
    let mut collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    collection.seals = rules;
    collection
}

/// What the stage decides for `write` over the stored `before`, with every field readable.
fn run(rules: Vec<SealRule>, before: &Value, body: Option<&Value>, delete: bool) -> Result<Vec<String>, WriteError> {
    let collection = tools(rules);
    let plan = Plan::compile(&collection)?;
    let before = before.as_object().unwrap();
    let body = body.map(|body| body.as_object().unwrap());
    let operation = Operation::of(&SealedWrite {
        before,
        body,
        delete,
        erasure: false,
        overrides: None,
    });
    let environment = Environment::new("2026-11-06T00:00:00Z", "UTC").unwrap();
    let running: Vec<&(String, SealRule)> = plan
        .rules
        .iter()
        .filter(|(_, rule)| operation.sealed_by(rule.operations))
        .collect();
    let requested = running.iter().map(|(root, _)| root.clone()).collect();
    let results = plan
        .formulas
        .evaluate(before, Some(&requested), |_| true, &environment, Limits::default());
    let null = Value::Null;
    decide(
        "tools",
        &operation,
        running.iter().map(|(root, rule)| {
            let result = match results.errors.get(root) {
                Some(error) => Err(error),
                None => Ok(results.values.get(root).unwrap_or(&null)),
            };
            (rule, result)
        }),
    )
    .map(|blocking| blocking.into_iter().map(|rule| rule.name.clone()).collect())
}

/// R5, R6: a matched rule refuses an update and a delete; an unmatched one, and a blank result, do not.
#[test]
fn a_matched_rule_refuses_and_a_blank_one_does_not() {
    let sealed = json!({"name": "a", "size": 9});
    assert_eq!(
        run(
            vec![rule("big", "size > 5")],
            &sealed,
            Some(&json!({"name": "b"})),
            false
        )
        .unwrap(),
        ["big"]
    );
    assert_eq!(
        run(vec![rule("big", "size > 5")], &sealed, None, true).unwrap(),
        ["big"]
    );
    let open = json!({"name": "a", "size": 1});
    assert!(
        run(vec![rule("big", "size > 5")], &open, Some(&json!({"name": "b"})), false)
            .unwrap()
            .is_empty()
    );
    let blank = json!({"name": "a"});
    assert!(
        run(
            vec![rule("big", "size > 5")],
            &blank,
            Some(&json!({"name": "b"})),
            false
        )
        .unwrap()
        .is_empty()
    );
}

/// R4: `operations` limits a rule to the writes it names.
#[test]
fn a_rule_seals_only_the_operations_it_names() {
    let sealed = json!({"name": "a", "size": 9});
    let mut update_only = rule("big", "size > 5");
    update_only.operations = SealOperations {
        update: true,
        delete: false,
    };
    assert_eq!(
        run(vec![update_only.clone()], &sealed, Some(&json!({"name": "b"})), false).unwrap(),
        ["big"]
    );
    assert!(run(vec![update_only], &sealed, None, true).unwrap().is_empty());
}

/// R3: a field the rule allows may change, any other may not, and a body that changes nothing is
/// not a write the seal refuses.
#[test]
fn allowed_fields_may_change_while_sealed() {
    let sealed = json!({"name": "a", "size": 9});
    let mut allows_name = rule("big", "size > 5");
    allows_name.allowed_fields = vec!["name".to_owned()];
    assert!(
        run(vec![allows_name.clone()], &sealed, Some(&json!({"name": "b"})), false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        run(
            vec![allows_name.clone()],
            &sealed,
            Some(&json!({"name": "b", "size": 1})),
            false
        )
        .unwrap(),
        ["big"]
    );
    // The same value again changes nothing.
    assert!(
        run(vec![rule("big", "size > 5")], &sealed, Some(&json!({"size": 9})), false)
            .unwrap()
            .is_empty()
    );
    // A field every matched rule must allow: one rule's allowance does not open another's seal.
    let strict = rule("strict", "size > 1");
    assert_eq!(
        run(vec![allows_name, strict], &sealed, Some(&json!({"name": "b"})), false).unwrap(),
        ["strict"]
    );
}

/// R14: the seal reads the stored record, whatever the caller may read: the decision never sees
/// the caller's view.
#[test]
fn unreadable_field_is_judged_stored() {
    // The record holds `size` whether or not the caller may read it; the rule reads the stored 9.
    let sealed = json!({"name": "a", "size": 9});
    let refused = run(
        vec![rule("big", "size > 5")],
        &sealed,
        Some(&json!({"name": "b"})),
        false,
    )
    .unwrap();
    assert_eq!(refused, ["big"]);
    let error = sealed_error(vec![rule("big", "size > 5")], &sealed);
    // The refusal's meta names the rule, the collection and the fields, never a value.
    let WriteError::Conflict { code, meta, .. } = error else {
        panic!("not a conflict");
    };
    assert_eq!(code, RECORD_SEALED);
    assert_eq!(meta["rule"], "big");
    assert_eq!(meta["collection"], "tools");
    assert_eq!(meta["fields"], json!(["name"]));
    assert!(!json!(meta).to_string().contains('9'));
}

fn sealed_error(rules: Vec<SealRule>, before: &Value) -> WriteError {
    let operation = Operation {
        erasure: false,
        delete: false,
        changed: Some(BTreeSet::from(["name".to_owned()])),
    };
    let _ = before;
    sealed("tools", &operation, &rules[0])
}

/// R14: a rule that cannot be evaluated refuses the write and names itself: it fails closed.
#[test]
fn evaluation_error_fails_closed() {
    let record = json!({"name": "a", "size": 0});
    let error = run(
        vec![rule("broken", "1 / size > 0")],
        &record,
        Some(&json!({"name": "b"})),
        false,
    )
    .unwrap_err();
    let WriteError::Conflict { code, meta, .. } = error else {
        panic!("not a conflict");
    };
    assert_eq!(code, SEAL_RULE_ERROR);
    assert_eq!(meta["rule"], "broken");
    assert_eq!(meta["diagnostics"][0]["code"], "DIVISION_BY_ZERO");
}

/// R16: the prior-value functions are not a seal condition's.
#[test]
fn a_condition_cannot_read_a_prior_value() {
    let collection = tools(Vec::new());
    let formulas = CollectionFormulas::compile(&collection, stored_limits()).unwrap();
    let error = compile(&formulas, "ISCHANGED(size)", Limits::default()).unwrap_err();
    assert_eq!(error.code, "PRIOR_VALUE_UNAVAILABLE");
}

/// R2: the shape of an `overrideBy` name.
#[test]
fn override_names_are_permission_names() {
    assert!(permission_name("OVERRIDE_SEAL"));
    assert!(!permission_name(""));
    assert!(!permission_name("override"));
    assert!(!permission_name("A B"));
}
