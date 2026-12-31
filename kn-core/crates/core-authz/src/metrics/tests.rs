#![allow(clippy::unwrap_used)]

use core_model::SystemCollectionRegistry;
use serde_json::json;

use super::*;

fn registry() -> SystemCollectionRegistry {
    use core_model::package::{CORE_FILES, CORE_VERSION};
    let files: Vec<_> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap()
}

/// A user collection with one field of each kind a metric names.
fn tickets(registry: &SystemCollectionRegistry) -> Collection {
    let spec: core_model::CollectionSpec = serde_json::from_value(json!({
        "name": "tickets",
        "displayName": "Tickets",
        "table": "tickets",
        "kind": "data",
        "fields": [
            {"name": "title", "type": "STRING"},
            {"name": "notes", "type": "TEXT"},
            {"name": "hours", "type": "INTEGER"},
            {"name": "cost", "type": "RATE"},
            {"name": "price", "type": "MONEY"},
            {"name": "openedOn", "type": "DATE"},
            {"name": "closedAt", "type": "DATETIME"},
            {"name": "urgent", "type": "BOOLEAN"},
            {"name": "status", "type": "PICKLIST", "picklist": {"values": [
                {"value": "open", "label": "Open", "active": true},
                {"value": "closed", "label": "Closed", "active": true}]}},
            {"name": "tags", "type": "MULTI_PICKLIST", "picklist": {"values": [{"value": "a", "label": "a", "active": true}]}},
            {"name": "body", "type": "RICH_TEXT"},
            {"name": "doubled", "type": "FORMULA", "formula": {"expression": "hours * 2", "returnType": "NUMBER"}}
        ]
    }))
    .unwrap();
    registry.resolve_user(&spec).unwrap()
}

const LIMITS: Limits = Limits {
    max_dimensions: 3,
    in_max: 200,
};

fn row(value: Value) -> Map<String, Value> {
    let mut record: Map<String, Value> = serde_json::from_value(json!({
        "name": "open-tickets",
        "displayName": "Open tickets",
        "collection": "tickets",
        "measure": {"kind": "count"},
        "dimensions": [],
        "format": {"kind": "number"},
        "goodDirection": "up",
        "defaultRange": "30d",
        "active": true
    }))
    .unwrap();
    record.extend(serde_json::from_value::<Map<String, Value>>(value).unwrap());
    record
}

fn check(value: Value) -> Vec<(String, String)> {
    let registry = registry();
    let tickets = tickets(&registry);
    let errors = problems(Some(&tickets), &row(value), &LIMITS);
    assert!(errors.iter().all(|e| e.code() == METRIC_INVALID), "{errors:?}");
    errors
        .iter()
        .map(|e| {
            (
                e.pointer().trim_start_matches("/data/attributes").to_owned(),
                e.message.clone(),
            )
        })
        .collect()
}

fn pointers(value: Value) -> Vec<String> {
    check(value).into_iter().map(|(p, _)| p).collect()
}

/// A valid metric has no problem: a count, a sum of a number, a ratio of two filtered sides.
#[test]
fn a_valid_metric_passes() {
    assert_eq!(pointers(json!({})), Vec::<String>::new());
    assert_eq!(
        pointers(json!({
            "measure": {"kind": "ratio",
                "numerator": {"kind": "sum", "field": "cost", "filter": {"status": {"eq": "closed"}}},
                "denominator": {"kind": "count"}},
            "filter": {"status": {"neq": "open"}, "hours": {"gte": 2}, "urgent": {"eq": true}},
            "timeField": "closedAt",
            "dimensions": [{"field": "status"}, {"field": "urgent", "label": {"$message": "app.urgent"}}],
            "format": {"kind": "percent", "digits": 1},
            "defaultRange": "this-month",
        })),
        Vec::<String>::new()
    );
}

/// R2: sum and avg need a number; min and max also take dates; a formula field is refused.
#[test]
fn measure_types() {
    assert_eq!(
        pointers(json!({"measure": {"kind": "sum", "field": "title"}})),
        ["/measure/field"]
    );
    assert_eq!(
        pointers(json!({"measure": {"kind": "avg", "field": "openedOn"}})),
        ["/measure/field"]
    );
    assert_eq!(
        pointers(json!({"measure": {"kind": "min", "field": "openedOn"}})),
        Vec::<String>::new()
    );
    assert_eq!(
        pointers(json!({"measure": {"kind": "max", "field": "closedAt"}})),
        Vec::<String>::new()
    );
    assert_eq!(
        pointers(json!({"measure": {"kind": "max", "field": "title"}})),
        ["/measure/field"]
    );
    let formula = check(json!({"measure": {"kind": "sum", "field": "doubled"}}));
    assert_eq!(formula.len(), 1);
    assert!(formula[0].1.contains("formula"), "{formula:?}");
    assert_eq!(
        pointers(json!({"measure": {"kind": "sum", "field": "missing"}})),
        ["/measure/field"]
    );
}

/// R2: a ratio cannot nest, one error at the nested side's kind; both sides are checked.
#[test]
fn a_nested_ratio_is_one_problem() {
    assert_eq!(
        pointers(json!({"measure": {"kind": "ratio",
            "numerator": {"kind": "ratio", "numerator": {"kind": "count"}, "denominator": {"kind": "count"}},
            "denominator": {"kind": "count"}}})),
        ["/measure/numerator/kind"]
    );
    assert_eq!(
        pointers(json!({"measure": {"kind": "ratio",
            "numerator": {"kind": "count", "filter": {"title": {"gt": "a"}, "nope": {"eq": "x"}}},
            "denominator": {"kind": "avg", "field": "notes"}}})),
        ["/measure/numerator/filter/nope", "/measure/denominator/field",]
    );
}

/// R2: the shape: `count` names no field, every other kind does, no unknown member.
#[test]
fn measure_shape() {
    assert!(!pointers(json!({"measure": {"kind": "sum"}})).is_empty());
    assert!(!pointers(json!({"measure": {"kind": "count", "field": "hours"}})).is_empty());
    assert!(!pointers(json!({"measure": {"kind": "median", "field": "hours"}})).is_empty());
}

/// R3: at most max-dimensions, distinct, each admitting eq and not a formula.
#[test]
fn dimension_rules() {
    assert_eq!(
        pointers(json!({"dimensions": [{"field": "status"}, {"field": "status", "label": "Status"}]})),
        ["/dimensions/1/field"]
    );
    assert_eq!(
        pointers(json!({"dimensions": [{"field": "body"}, {"field": "doubled"}, {"field": "gone"}]})),
        ["/dimensions/0/field", "/dimensions/1/field", "/dimensions/2/field"]
    );
    assert_eq!(
        pointers(json!({"dimensions": [
            {"field": "status"}, {"field": "urgent"}, {"field": "hours"}, {"field": "title"}]})),
        ["/dimensions"]
    );
}

/// R3: the format is the value format object, with no `style`; the default follows the measure.
#[test]
fn format_rules_and_default() {
    assert_eq!(
        pointers(json!({"format": {"kind": "number", "style": "compact"}})),
        ["/format/style"]
    );
    assert!(!pointers(json!({"format": {"kind": "fancy"}})).is_empty());
    assert_eq!(
        default_format(Some(&json!({"kind": "ratio"}))),
        json!({"kind": "percent"})
    );
    assert_eq!(
        default_format(Some(&json!({"kind": "sum", "field": "x"}))),
        json!({"kind": "number"})
    );
    assert_eq!(default_format(None), json!({"kind": "number"}));
}

/// R4: literals only, through the list grammar: a binding, `$me` or a relative date is refused at
/// its operator, as are an operator the type does not take and a value the parser refuses.
#[test]
fn filter_rules() {
    let mut at = pointers(json!({"filter": {"title": {"eq": "$me"}, "openedOn": {"gte": "$today"}}}));
    at.sort();
    assert_eq!(at, ["/filter/openedOn/gte", "/filter/title/eq"]);
    // A binding object fails the shape: values are literals.
    assert!(!pointers(json!({"filter": {"title": {"eq": {"$state": "who"}}}})).is_empty());
    let mut at =
        pointers(json!({"filter": {"hours": {"contains": "x"}, "cost": {"gt": "many"}, "status": {"eq": "open"}}}));
    at.sort();
    assert_eq!(at, ["/filter/cost/gt", "/filter/hours/contains"]);
    assert_eq!(pointers(json!({"filter": {"doubled": {"eq": 2}}})), ["/filter/doubled"]);
}

/// R5: `timeField` is a DATE or DATETIME; `defaultRange` is a preset key, checked only with a
/// `timeField`.
#[test]
fn time_field_and_default_range() {
    assert_eq!(pointers(json!({"timeField": "title"})), ["/timeField"]);
    assert_eq!(pointers(json!({"timeField": "openedOn"})), Vec::<String>::new());
    assert_eq!(
        pointers(json!({"timeField": "openedOn", "defaultRange": "fortnight"})),
        ["/defaultRange"]
    );
    assert_eq!(pointers(json!({"defaultRange": "fortnight"})), Vec::<String>::new());
    assert!(is_preset("30d") && is_preset("this-quarter") && !is_preset("fortnight"));
}

/// R5: a name that is no user collection is one problem at `collection`, and no field is checked.
#[test]
fn the_collection_is_a_user_collection() {
    let errors = problems(
        None,
        &row(json!({"collection": "users", "measure": {"kind": "sum", "field": "x"}})),
        &LIMITS,
    );
    let at: Vec<String> = errors.iter().map(FieldError::pointer).collect();
    assert_eq!(at, ["/data/attributes/collection"]);
    assert_eq!(errors[0].code(), METRIC_INVALID);
}

/// Kn-dev spec p10/03 R28: a metric's measure never sums a `MONEY` field as a bare number: the
/// save refuses it at the measure's `field`, pointing to the currency-closed `_aggregate`.
#[test]
fn a_money_measure_is_refused_at_save() {
    for kind in ["sum", "avg", "min", "max"] {
        let found = check(json!({"measure": {"kind": kind, "field": "price"}}));
        assert_eq!(found.len(), 1, "{kind}: {found:?}");
        assert_eq!(found[0].0, "/measure/field");
        assert!(found[0].1.contains("MONEY"), "{found:?}");
    }
    assert!(pointers(json!({"measure": {"kind": "count"}})).is_empty());
}

/// R5: a direct write answers `422` with every `METRIC_INVALID`; a `format` member that does not
/// fit its kind (p8/14 R16) alone stays the pipeline's `400` field error.
#[test]
fn a_direct_write_is_refused_with_422() {
    let metric = invalid("measure/field", "no such field");
    let format = core_metadata::value_display::mismatch("format/digits", "does not fit");
    let refused = refusal(vec![format.clone(), metric.clone()]).unwrap_err();
    assert_eq!(refused.status(), 422);
    let WriteError::Rule(errors) = refused else {
        panic!("not a rule's refusal");
    };
    assert_eq!(errors, [metric]);
    assert_eq!(refusal(vec![format.clone()]).unwrap(), [format]);
    assert!(refusal(Vec::new()).unwrap().is_empty());
}
