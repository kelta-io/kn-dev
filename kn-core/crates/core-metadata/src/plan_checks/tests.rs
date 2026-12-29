#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::*;

/// What `wiring::bind` binds, as kn-core's `wiring::tests::bindings` snapshot keeps it: that test
/// fails when the bindings change, so this list is the bound one.
const BINDINGS: &str = include_str!("../../../kn-core/src/snapshots/kn_core__wiring__tests__bindings.snap");

/// The validator hooks bound on `collection`, and on every collection (`*`).
fn bound_validators(collection: &str) -> BTreeSet<String> {
    BINDINGS
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (on, stage, hook) = (parts.next()?, parts.next()?, parts.next()?);
            (stage == "validator" && (on == collection || on == "*")).then(|| hook.to_owned())
        })
        .collect()
}

/// R11: every validator hook bound on `ui-views`, `fields` and `validation-rules` is classified, and nothing else is.
#[test]
fn every_bound_validator_is_classified() {
    for collection in [FIELDS, UI_VIEWS, VALIDATION_RULES] {
        let bound = bound_validators(collection);
        assert!(!bound.is_empty(), "no validator bound on {collection}");
        let classified: BTreeSet<String> = CLASSIFIED
            .iter()
            .filter(|entry| entry.collection == collection)
            .map(|entry| entry.hook.to_owned())
            .collect();
        assert_eq!(
            bound, classified,
            "{collection}: classify every bound validator in plan_checks::CLASSIFIED (kn-dev spec p8/17 R11)"
        );
    }
}

/// R11: an apply-only entry says why, and a plan entry says how the plan runs it.
#[test]
fn apply_only_entries_have_reasons() {
    let mut seen = BTreeSet::new();
    for entry in CLASSIFIED {
        assert!(
            seen.insert((entry.collection, entry.hook)),
            "{} {} twice",
            entry.collection,
            entry.hook
        );
        let text = match entry.runs {
            Runs::Plan(how) => how,
            Runs::ApplyOnly(why) => why,
        };
        assert!(
            text.split_whitespace().count() >= 3,
            "{} {}: {text:?}",
            entry.collection,
            entry.hook
        );
    }
    assert!(CLASSIFIED.iter().any(|entry| matches!(entry.runs, Runs::ApplyOnly(_))));
}

fn registry() -> SystemCollectionRegistry {
    crate::testing::registry_with(&[], Vec::new())
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// A plan that creates collection `orders` with the fields in `fields`.
fn desired(fields: &[Value]) -> BTreeMap<NodeId, Map<String, Value>> {
    let mut items = BTreeMap::new();
    items.insert(
        NodeId::new("collections", "orders"),
        object(json!({"name": "orders", "displayName": "Orders"})),
    );
    for field in fields {
        let key = format!("orders.{}", field["name"].as_str().unwrap());
        items.insert(NodeId::new(FIELDS, &key), object(field.clone()));
    }
    items
}

fn problems(items: &BTreeMap<NodeId, Map<String, Value>>, removed: &BTreeSet<NodeId>, key: &str) -> Vec<FieldError> {
    let registry = registry();
    let stored = Snapshot::default();
    let end = EndState::new(&stored, items, removed);
    let inputs = FieldInputs {
        registry: &registry,
        catalog: registry.catalog(),
        stored: &BTreeMap::new(),
        limits: Limits::default(),
        api: true,
        host: None,
    };
    let content = &items[&NodeId::new(FIELDS, key)];
    field_problems(&end, &inputs, key, content, None).unwrap()
}

/// R10: each `fields` judge the plan runs is the one its hook runs: over the same row and
/// collection, the plan's problems are the hook's.
#[test]
fn hook_and_plan_share_each_judge() {
    let amount = json!({"name": "amount", "collectionId": "orders", "fieldType": "DOUBLE"});
    let total = json!({"name": "total", "collectionId": "orders", "fieldType": "FORMULA",
        "formula": {"expression": "amount * 2", "returnType": "NUMBER"}});
    // A formula over a field the same plan adds compiles.
    let items = desired(&[amount.clone(), total.clone()]);
    assert_eq!(problems(&items, &BTreeSet::new(), "orders.total"), Vec::new());

    // Without it, the plan refuses as the hook's judge does over the same end state.
    let items = desired(std::slice::from_ref(&total));
    let found = problems(&items, &BTreeSet::new(), "orders.total");
    assert!(!found.is_empty(), "a formula over a missing field passes the plan");
    let registry = registry();
    let stored = Snapshot::default();
    let removed = BTreeSet::new();
    let end = EndState::new(&stored, &items, &removed);
    let after = end.field_row("orders.total", &items[&NodeId::new(FIELDS, "orders.total")], None);
    let user = end.collection("orders", &BTreeMap::new()).unwrap();
    let judged = crate::formulas::formula_judge(&crate::formulas::FormulaJudged {
        user: user.clone(),
        rules: &user.rules,
        catalog: registry.catalog(),
        registry: &registry,
        limits: Limits::default(),
        before: None,
        after: &after,
        host: None,
        readable: &|_, _| true,
    });
    assert_eq!(found, judged);

    // A field the plan deletes is gone from the end state its sibling's formula compiles against.
    let items = desired(&[amount, total]);
    let removed = BTreeSet::from([NodeId::new(FIELDS, "orders.amount")]);
    assert!(!problems(&items, &removed, "orders.total").is_empty());

    // The auto-number judge is the hook's.
    let numbered = json!({"name": "ref", "collectionId": "orders", "fieldType": "AUTO_NUMBER"});
    let items = desired(std::slice::from_ref(&numbered));
    let none = BTreeSet::new();
    let end = EndState::new(&stored, &items, &none);
    let after = end.field_row("orders.ref", &items[&NodeId::new(FIELDS, "orders.ref")], None);
    let hook: Vec<FieldError> = crate::auto_number::problem(None, &after).into_iter().collect();
    assert_eq!(hook.len(), 1, "an auto-number field with no definition passes its hook");
    let found = problems(&items, &BTreeSet::new(), "orders.ref");
    for error in &hook {
        assert!(found.contains(error), "{error:?} not in {found:?}");
    }
}

/// R10: the end state lays the desired items over the stored ones and takes the removed out.
#[test]
fn end_state_names_lay_desired_over_stored() {
    let items = desired(&[json!({"name": "amount", "collectionId": "orders", "fieldType": "DOUBLE"})]);
    let stored = Snapshot::default();
    let removed = BTreeSet::from([NodeId::new(FIELDS, "orders.amount")]);
    let end = EndState::new(&stored, &items, &removed);
    assert!(end.removed(FIELDS, "orders.amount"));
    assert!(end.content(FIELDS, "orders.amount").is_none());
    let (present, gone) = end.names("collections");
    assert!(present.contains("orders") && gone.is_empty());
    let user = end.collection("orders", &BTreeMap::new()).unwrap();
    assert!(user.fields.iter().all(|field| field.name != "amount"));
    assert!(user.fields.iter().any(|field| field.is_audit()));
}
