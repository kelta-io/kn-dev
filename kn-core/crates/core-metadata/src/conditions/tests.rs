//! Unit tests of conditional fields (kn-dev spec p8/13).

#![allow(clippy::unwrap_used)]

use super::*;

/// `tools` with `conditions` set: `(field, condition)`.
fn tools(conditions: &[(&str, &str)]) -> Collection {
    let mut collection = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone();
    for (field, condition) in conditions {
        let field = collection.fields.iter_mut().find(|f| f.name() == *field).unwrap();
        field.applicable_when = Some((*condition).to_owned());
    }
    collection
}

fn problem_of(collection: &Collection, field: &str) -> Option<Problem> {
    let limits = crate::rules::stored_limits();
    let formulas = CollectionFormulas::compile(collection, limits).unwrap();
    problem(collection, &formulas, collection.field(field).unwrap(), limits)
}

fn record(value: Value) -> Record {
    serde_json::from_value(value).unwrap()
}

/// Stage 8a′ on one write: `before` on an update, `filled` for encrypted fields.
fn judged(
    collection: &Collection,
    before: Option<Value>,
    body: Value,
    protected: &[&str],
    filled: &[(&str, bool)],
) -> Result<BTreeSet<String>, WriteError> {
    judged_with(collection, before, body, protected, filled, &[])
}

/// [`judged`] with the fields a create's defaults filled.
fn judged_with(
    collection: &Collection,
    before: Option<Value>,
    body: Value,
    protected: &[&str],
    filled: &[(&str, bool)],
    defaulted: &[&str],
) -> Result<BTreeSet<String>, WriteError> {
    let plan = Plan::compile(collection).unwrap();
    let before = before.map(record);
    let body = record(body);
    let protected: BTreeSet<String> = protected.iter().map(|&p| p.to_owned()).collect();
    let filled: BTreeMap<String, bool> = filled.iter().map(|&(k, v)| (k.to_owned(), v)).collect();
    let defaulted: BTreeSet<String> = defaulted.iter().map(|&d| d.to_owned()).collect();
    let environment = Environment::new("2026-12-05T00:00:00Z", "UTC").unwrap();
    judge(
        &plan,
        &Applicability {
            before: before.as_ref(),
            body: &body,
            protected: &protected,
            filled: &filled,
            defaulted: &defaulted,
        },
        &environment,
        Limits::default(),
    )
}

fn validation(result: Result<BTreeSet<String>, WriteError>) -> Vec<(String, String)> {
    match result {
        Err(WriteError::Validation(errors)) => errors
            .into_iter()
            .map(|e| (e.field.clone().unwrap(), e.code().to_owned()))
            .collect(),
        other => panic!("not a validation error: {other:?}"),
    }
}

/// R2: a condition cannot read its own field, directly or through a formula source; another
/// field's condition compiles.
#[test]
fn refuses_own_field() {
    let own = tools(&[("code", "ISBLANK(code)")]);
    let Some(Problem::Invalid(found)) = problem_of(&own, "code") else {
        panic!("own field accepted");
    };
    assert_eq!(found.code, SELF_REFERENCE);
    assert_eq!(problem_of(&tools(&[("code", "size > 2")]), "code"), None);
    // A number is no condition (R1).
    let Some(Problem::Invalid(found)) = problem_of(&tools(&[("code", "size + 1")]), "code") else {
        panic!("a number accepted");
    };
    assert_eq!(found.code, "RETURN_TYPE");
    // Two conditions that read each other cycle (R3).
    let cycle = tools(&[("code", "ISBLANK(serial)"), ("serial", "ISBLANK(code)")]);
    assert_eq!(
        problem_of(&cycle, "code"),
        Some(Problem::Cycle(vec!["code".into(), "serial".into(), "code".into()]))
    );
}

/// R5: a system collection's field, a computed or system-maintained field and a package field take
/// no condition; a tenant's own stored field does.
#[test]
fn refuses_system_and_package_fields() {
    let plain = record(json!({"name": "note", "fieldType": "STRING"}));
    let detail = |error: Option<FieldError>| error.map(|e| (e.field.clone().unwrap(), e.message.clone()));
    assert_eq!(
        detail(standing(&plain, false, true, false)),
        Some((
            ATTRIBUTE.to_owned(),
            "A system collection's field takes no condition".to_owned()
        ))
    );
    assert_eq!(
        detail(standing(&plain, false, false, true)),
        Some((ATTRIBUTE.to_owned(), "A package field takes no condition".to_owned()))
    );
    assert!(standing(&plain, true, false, false).is_some());
    let formula = record(json!({"name": "total", "formula": {"expression": "1"}}));
    assert!(standing(&formula, false, false, false).is_some());
    let maintained = record(json!({"name": "stamp", "systemMaintained": true}));
    assert!(standing(&maintained, false, false, false).is_some());
    assert!(standing(&plain, false, false, false).is_none());

    let collection = tools(&[]);
    assert!(!takes_condition(collection.field("stamp").unwrap()));
    assert!(takes_condition(collection.field("code").unwrap()));
}

/// R11: a condition that cannot be evaluated refuses the write as a rule error naming its field,
/// before any R7 or R8 error.
#[test]
fn evaluation_error_is_rule_error() {
    let collection = tools(&[("code", "1 / (size - size) > 0"), ("serial", "size > 1")]);
    let refused = judged(
        &collection,
        None,
        json!({"name": "a", "size": 4, "serial": "s"}),
        &[],
        &[],
    );
    let Err(WriteError::Rule(errors)) = refused else {
        panic!("not a rule error: {refused:?}");
    };
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].field.as_deref(), Some("code"));
    assert_eq!(errors[0].code(), crate::rules::VALIDATION_RULE_ERROR);
    assert_eq!(errors[0].meta["field"], "code");
    assert_eq!(errors[0].meta["diagnostics"][0]["code"], "DIVISION_BY_ZERO");
}

/// R7–R9 on plain fields: a field that does not apply refuses a value, a required one that applies
/// must be given, and an update runs only the conditions it touches.
#[test]
fn applies_follows_the_record() {
    let mut collection = tools(&[("code", "size > 2")]);
    collection
        .fields
        .iter_mut()
        .find(|f| f.name() == "code")
        .unwrap()
        .required = true;
    assert_eq!(
        validation(judged(
            &collection,
            None,
            json!({"name": "a", "size": 1, "code": "x"}),
            &[],
            &[]
        )),
        [("code".to_owned(), NOT_APPLICABLE.to_owned())]
    );
    assert_eq!(
        validation(judged(&collection, None, json!({"name": "a", "size": 5}), &[], &[])),
        [("code".to_owned(), "nullable".to_owned())]
    );
    judged(&collection, None, json!({"name": "a", "size": 1}), &[], &[]).unwrap();
    // A stale value is refused unless the same write clears it (Q1).
    let stored = json!({"name": "a", "size": 5, "code": "x"});
    assert!(judged(&collection, Some(stored.clone()), json!({"size": 1}), &[], &[]).is_err());
    judged(&collection, Some(stored), json!({"size": 1, "code": null}), &[], &[]).unwrap();
    // An unrelated edit of a record that breaks the condition is not judged (R9, Q2).
    let broken = json!({"name": "a", "size": 1, "code": "x"});
    judged(&collection, Some(broken), json!({"name": "b"}), &[], &[]).unwrap();
    // A create's default of a field that does not apply is left out, not refused (R7).
    let dropped = judged_with(
        &collection,
        None,
        json!({"name": "a", "size": 1, "code": "d"}),
        &[],
        &[],
        &["code"],
    );
    assert_eq!(dropped.unwrap(), BTreeSet::from(["code".to_owned()]));
    let kept = judged_with(
        &collection,
        None,
        json!({"name": "a", "size": 5, "code": "d"}),
        &[],
        &[],
        &["code"],
    );
    assert!(kept.unwrap().is_empty());
}

/// R12: an encrypted conditional field is judged by `filled` alone, never by a value.
#[test]
fn never_opens_protected_values() {
    let mut collection = tools(&[("secret", "size > 2")]);
    collection
        .fields
        .iter_mut()
        .find(|f| f.name() == "secret")
        .unwrap()
        .spec
        .encrypted = true;
    // The body holds no protected value: only the write's `protected` names and `filled`.
    assert_eq!(
        validation(judged(
            &collection,
            None,
            json!({"name": "a", "size": 1}),
            &["secret"],
            &[("secret", true)]
        )),
        [("secret".to_owned(), NOT_APPLICABLE.to_owned())]
    );
    judged(
        &collection,
        None,
        json!({"name": "a", "size": 1}),
        &["secret"],
        &[("secret", false)],
    )
    .unwrap();
    // A stored column that holds a value, on an update that makes the field stop applying.
    let stored = json!({"name": "a", "size": 5});
    assert_eq!(
        validation(judged(
            &collection,
            Some(stored.clone()),
            json!({"size": 1}),
            &[],
            &[("secret", true)]
        )),
        [("secret".to_owned(), NOT_APPLICABLE.to_owned())]
    );
    judged(&collection, Some(stored), json!({"size": 1}), &[], &[("secret", false)]).unwrap();
    // A body value under the encrypted field's name is never read: `filled` decides.
    judged(
        &collection,
        None,
        json!({"name": "a", "size": 1, "secret": "x"}),
        &[],
        &[("secret", false)],
    )
    .unwrap();
    // A condition that reads an encrypted field is refused at save (R2).
    let mut reads = tools(&[("code", "ISBLANK(secret)")]);
    reads
        .fields
        .iter_mut()
        .find(|f| f.name() == "secret")
        .unwrap()
        .spec
        .encrypted = true;
    let Some(Problem::Invalid(found)) = problem_of(&reads, "code") else {
        panic!("a protected source accepted");
    };
    assert_eq!(found.code, PROTECTED_FIELD);
}
