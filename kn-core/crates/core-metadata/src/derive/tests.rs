//! Unit tests of derived values (kn-dev spec p8/16).

#![allow(clippy::unwrap_used)]

use super::*;
use core_model::DeriveLookup;

const PRODUCTS: &str = r#"{
  "name": "products", "displayName": "Products", "table": "product", "kind": "data",
  "fields": [
    {"name": "name", "type": "STRING"},
    {"name": "listPrice", "type": "DOUBLE"},
    {"name": "doubled", "type": "FORMULA", "formula": {"expression": "listPrice * 2", "returnType": "NUMBER"}}
  ]
}"#;

const ORDER_LINES: &str = r#"{
  "name": "order-lines", "displayName": "Order lines", "table": "order_line", "kind": "data",
  "fields": [
    {"name": "name", "type": "STRING"},
    {"name": "product", "type": "LOOKUP", "reference": {"collection": "products"}},
    {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
    {"name": "quantity", "type": "INTEGER"},
    {"name": "discount", "type": "DOUBLE"},
    {"name": "unitPrice", "type": "DOUBLE"},
    {"name": "net", "type": "DOUBLE"},
    {"name": "label", "type": "STRING"},
    {"name": "due", "type": "DATE"},
    {"name": "flagged", "type": "BOOLEAN"}
  ]
}"#;

fn registry() -> core_model::SystemCollectionRegistry {
    crate::testing::registry_with(
        &[
            ("collections/products.json", PRODUCTS),
            ("collections/order-lines.json", ORDER_LINES),
        ],
        Vec::new(),
    )
}

fn spec(expression: &str, lookups: &[(&str, &str, &str)], editable: bool) -> DeriveSpec {
    DeriveSpec {
        expression: expression.to_owned(),
        lookups: lookups
            .iter()
            .map(|(name, reference, field)| {
                (
                    (*name).to_owned(),
                    DeriveLookup {
                        reference: (*reference).to_owned(),
                        field: (*field).to_owned(),
                    },
                )
            })
            .collect(),
        editable,
    }
}

/// `orderLines` with `derivations` set, and its targets.
fn lines(derivations: &[(&str, DeriveSpec)]) -> (Collection, Targets) {
    let registry = registry();
    let mut collection = registry.get("order-lines").unwrap().clone();
    for (field, derive) in derivations {
        let field = collection.fields.iter_mut().find(|f| f.name() == *field).unwrap();
        field.derive = Some(derive.clone());
    }
    let targets = Targets::from([("products".to_owned(), registry.get("products").unwrap().clone())]);
    (collection, targets)
}

fn problem_of(collection: &Collection, targets: &Targets, field: &str) -> Option<Problem> {
    let limits = crate::rules::stored_limits();
    let formulas = CollectionFormulas::compile(collection, limits).unwrap();
    problem(collection, &formulas, collection.field(field).unwrap(), targets, limits)
}

fn code(problem: Option<Problem>) -> String {
    match problem {
        Some(Problem::Invalid(diagnostic)) => diagnostic.code,
        Some(Problem::Lookup(name, _)) => format!("LOOKUP:{name}"),
        Some(Problem::Cycle(path)) => format!("CYCLE:{}", path.join(">")),
        None => "OK".to_owned(),
    }
}

fn record(value: Value) -> Record {
    serde_json::from_value(value).unwrap()
}

#[test]
fn return_type_must_coerce_to_the_field() {
    // R1: a NUMBER into a DOUBLE; TEXT into a STRING; a DATE into a DATE; null into anything.
    for (field, expression) in [
        ("net", "quantity * 2"),
        ("label", "\"line\""),
        ("due", "TODAY()"),
        ("flagged", "quantity > 3"),
        ("label", "NULL"),
    ] {
        let (collection, targets) = lines(&[(field, spec(expression, &[], false))]);
        assert_eq!(
            code(problem_of(&collection, &targets, field)),
            "OK",
            "{field} = {expression}"
        );
    }
    for (field, expression) in [("net", "\"text\""), ("flagged", "quantity"), ("label", "quantity > 1")] {
        let (collection, targets) = lines(&[(field, spec(expression, &[], false))]);
        assert_eq!(
            code(problem_of(&collection, &targets, field)),
            "RETURN_TYPE",
            "{field} = {expression}"
        );
    }
    // A lookup is typed as its target field, a formula field included.
    let (collection, targets) = lines(&[(
        "unitPrice",
        spec(
            "price + twice",
            &[("price", "product", "listPrice"), ("twice", "product", "doubled")],
            false,
        ),
    )]);
    assert_eq!(code(problem_of(&collection, &targets, "unitPrice")), "OK");
    let (collection, targets) = lines(&[("label", spec("price", &[("price", "product", "listPrice")], false))]);
    assert_eq!(code(problem_of(&collection, &targets, "label")), "RETURN_TYPE");
}

#[test]
fn lookup_name_may_not_shadow_a_field() {
    // R2: a lookup's name names no field; its reference is a single-valued LOOKUP of the
    // collection whose target is known, and its field is the target's.
    let (collection, targets) = lines(&[(
        "unitPrice",
        spec("quantity", &[("quantity", "product", "listPrice")], false),
    )]);
    assert_eq!(code(problem_of(&collection, &targets, "unitPrice")), "LOOKUP:quantity");
    let (collection, targets) = lines(&[("unitPrice", spec("p", &[("p", "label", "listPrice")], false))]);
    assert_eq!(code(problem_of(&collection, &targets, "unitPrice")), "LOOKUP:p");
    let (collection, targets) = lines(&[("unitPrice", spec("p", &[("p", "product", "nothing")], false))]);
    assert_eq!(code(problem_of(&collection, &targets, "unitPrice")), "LOOKUP:p");
    // `users` is not among the resolved targets: its collection is gone for this check.
    let (collection, targets) = lines(&[("label", spec("p", &[("p", "owner", "email")], false))]);
    assert_eq!(code(problem_of(&collection, &targets, "label")), "LOOKUP:p");
    // An unknown identifier is no lookup: it fails to compile.
    let (collection, targets) = lines(&[("unitPrice", spec("nothing * 2", &[], false))]);
    assert_ne!(code(problem_of(&collection, &targets, "unitPrice")), "OK");
}

#[test]
fn refuses_own_field() {
    // R3: neither the expression nor a lookup's reference reads the derived field itself.
    let (collection, targets) = lines(&[("net", spec("net + 1", &[], false))]);
    assert_eq!(code(problem_of(&collection, &targets, "net")), SELF_REFERENCE);
    // R4: a chain is fine, a cycle through two derivations is refused.
    let (collection, targets) = lines(&[
        ("unitPrice", spec("price", &[("price", "product", "listPrice")], false)),
        ("net", spec("unitPrice * quantity", &[], false)),
    ]);
    assert_eq!(code(problem_of(&collection, &targets, "net")), "OK");
    let (collection, targets) = lines(&[
        ("unitPrice", spec("net / 2", &[], false)),
        ("net", spec("unitPrice * quantity", &[], false)),
    ]);
    assert_eq!(
        code(problem_of(&collection, &targets, "net")),
        "CYCLE:net>unitPrice>net"
    );
}

#[test]
fn refused_on_system_package_computed_and_conditional_fields() {
    // R5, on the sent `fields` row.
    let row = |extra: Value| {
        let mut row = record(json!({"name": "x", "fieldType": "STRING", "derive": {"expression": "1"}}));
        row.extend(record(extra));
        row
    };
    let plain = row(json!({}));
    assert!(standing(&plain, false, false, false, false).is_none());
    assert!(
        standing(&plain, false, false, true, false).is_some(),
        "a system collection"
    );
    assert!(standing(&plain, false, false, false, true).is_some(), "a package field");
    assert!(standing(&plain, true, false, false, false).is_some(), "a computed type");
    assert!(
        standing(&plain, false, true, false, false).is_some(),
        "a multi-valued type"
    );
    for extra in [
        json!({"formula": {"expression": "1", "returnType": "NUMBER"}}),
        json!({"systemMaintained": true}),
        json!({"encrypted": true}),
        json!({"defaultValue": "a"}),
        json!({"applicableWhen": "true"}),
    ] {
        assert!(
            standing(&row(extra.clone()), false, false, false, false).is_some(),
            "{extra}"
        );
    }
    // A blank condition is no condition.
    assert!(standing(&row(json!({"applicableWhen": " "})), false, false, false, false).is_none());
}

#[test]
fn blank_reference_gives_null_lookup() {
    // R9: a blank reference makes its lookups null; the expression sees null, not an error.
    let (collection, targets) = lines(&[(
        "unitPrice",
        spec(
            "IF(ISBLANK(price), 0, price)",
            &[("price", "product", "listPrice")],
            false,
        ),
    )]);
    let plan = Plan::compile(&collection, &targets).unwrap();
    let environment = Environment::new("2026-12-05T00:00:00Z", "UTC").unwrap();
    let derivation = &plan.derivations[0];
    let inputs = Map::from_iter([("price".to_owned(), Value::Null)]);
    let value = value(
        &plan,
        &collection,
        derivation,
        &record(json!({"quantity": 2})),
        inputs,
        &environment,
        Limits::default(),
    )
    .unwrap();
    assert_eq!(value.as_f64(), Some(0.0));
    let inputs = Map::from_iter([("price".to_owned(), json!(12.5))]);
    let value = super::value(
        &plan,
        &collection,
        derivation,
        &record(json!({"quantity": 2})),
        inputs,
        &environment,
        Limits::default(),
    )
    .unwrap();
    assert_eq!(value.as_f64(), Some(12.5));
}

#[test]
fn runtime_failure_is_derived_value_error() {
    // R13, R15: the runtime code; the field named only when the caller may see it.
    let (collection, targets) = lines(&[("net", spec("quantity / 0", &[], false))]);
    let plan = Plan::compile(&collection, &targets).unwrap();
    let environment = Environment::new("2026-12-05T00:00:00Z", "UTC").unwrap();
    let code = value(
        &plan,
        &collection,
        &plan.derivations[0],
        &record(json!({"quantity": 2})),
        Map::new(),
        &environment,
        Limits::default(),
    )
    .unwrap_err();
    let named = failure("net", false, &code);
    let WriteError::Derived(derived) = &named else {
        panic!("{named:?}")
    };
    let DerivedError {
        status,
        code: c,
        field,
        meta,
        ..
    } = &**derived;
    assert_eq!((*status, *c, field.as_deref()), (422, DERIVED_VALUE_ERROR, Some("net")));
    assert_eq!(meta.get("field"), Some(&json!("net")));
    let hidden = failure("net", true, &code);
    let WriteError::Derived(derived) = &hidden else {
        panic!("{hidden:?}")
    };
    let DerivedError {
        field, meta, detail, ..
    } = &**derived;
    assert!(field.is_none() && !meta.contains_key("field") && !detail.contains("net"));
    assert_eq!(meta.get("diagnostic"), Some(&json!(code)));
}

#[test]
fn source_hidden_refuses_write() {
    // R14: a source the writer may not read refuses the write; a hidden derived field is not
    // named.
    let (collection, targets) = lines(&[
        (
            "unitPrice",
            spec("price * (1 - discount)", &[("price", "product", "listPrice")], false),
        ),
        ("net", spec("unitPrice * quantity", &[], false)),
    ]);
    let plan = Plan::compile(&collection, &targets).unwrap();
    let all: Vec<&Derivation> = plan.derivations.iter().collect();
    assert!(refuse_hidden_sources(&all, |_| false).is_ok());
    let refused = refuse_hidden_sources(&all, |name| name == "discount").unwrap_err();
    let WriteError::Derived(derived) = &refused else {
        panic!("{refused:?}")
    };
    let DerivedError {
        status, field, meta, ..
    } = &**derived;
    assert_eq!((*status, field.as_deref()), (403, Some("unitPrice")));
    assert_eq!(meta.get("reason"), Some(&json!(SOURCE_HIDDEN)));
    // The reference is a source too; a hidden derived field is refused without its name.
    let refused = refuse_hidden_sources(&all, |name| name == "product" || name == "unitPrice").unwrap_err();
    let WriteError::Derived(derived) = &refused else {
        panic!("{refused:?}")
    };
    let DerivedError { field, .. } = &**derived;
    assert!(field.is_none());
}

#[test]
fn running_follows_supplied_sources_in_dependency_order() {
    // R8, R9, R10, R11.
    let (mut collection, targets) = lines(&[
        ("net", spec("unitPrice * quantity", &[], false)),
        (
            "unitPrice",
            spec("price * (1 - discount)", &[("price", "product", "listPrice")], true),
        ),
        ("label", spec("TEXT(quantity)", &[], false)),
    ]);
    let plan = Plan::compile(&collection, &targets).unwrap();
    let names = |running: Vec<&Derivation>| running.iter().map(|d| d.field.clone()).collect::<Vec<_>>();
    // Dependency order: unitPrice before net.
    assert_eq!(
        names(running(&plan, true, &record(json!({})))),
        ["unitPrice", "net", "label"]
    );
    // An update derives only what a supplied source reaches, through earlier derivations.
    assert_eq!(
        names(running(&plan, false, &record(json!({"discount": 0.1})))),
        ["unitPrice", "net"]
    );
    assert_eq!(
        names(running(&plan, false, &record(json!({"product": null})))),
        ["unitPrice", "net"]
    );
    assert!(running(&plan, false, &record(json!({"due": "2026-01-01"}))).is_empty());
    // An editable derived field the body supplies is the caller's; what reads it still derives.
    assert_eq!(
        names(running(&plan, true, &record(json!({"unitPrice": 3})))),
        ["net", "label"]
    );
    assert_eq!(names(running(&plan, false, &record(json!({"unitPrice": 3})))), ["net"]);
    // An immutable derived field is derived on create only.
    collection.spec.immutable_fields.push("label".to_owned());
    let plan = Plan::compile(&collection, &targets).unwrap();
    assert_eq!(names(running(&plan, false, &record(json!({"quantity": 2})))), ["net"]);
    assert_eq!(
        names(running(&plan, true, &record(json!({"quantity": 2})))),
        ["unitPrice", "net", "label"]
    );
}

#[test]
fn reads_names_own_and_foreign_sources() {
    let (collection, targets) = lines(&[(
        "unitPrice",
        spec("price * (1 - discount)", &[("price", "product", "listPrice")], false),
    )]);
    let reads = reads(&collection, &targets);
    let sources = reads.get("unitPrice").cloned().flatten().unwrap();
    assert_eq!(
        sources.own,
        BTreeSet::from(["discount".to_owned(), "product".to_owned()])
    );
    assert_eq!(
        sources.foreign,
        BTreeMap::from([("products".to_owned(), BTreeSet::from(["listPrice".to_owned()]))])
    );
}
