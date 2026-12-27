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

/// A user collection with one field of each type a view names.
fn deals(registry: &SystemCollectionRegistry) -> Collection {
    let spec: core_model::CollectionSpec = serde_json::from_value(json!({
        "name": "deals",
        "displayName": "Deals",
        "table": "deals",
        "kind": "data",
        "fields": [
            {"name": "title", "type": "STRING"},
            {"name": "amount", "type": "INTEGER"},
            {"name": "stage", "type": "PICKLIST", "picklist": {"values": [{"value": "open", "label": "open", "active": true}]}},
            {"name": "dueAt", "type": "DATETIME"},
            {"name": "coverUrl", "type": "URL"},
            {"name": "tags", "type": "MULTI_PICKLIST", "picklist": {"values": [{"value": "a", "label": "a", "active": true}]}}
        ]
    }))
    .unwrap();
    registry.resolve_user(&spec).unwrap()
}

fn plain(registry: &SystemCollectionRegistry) -> Collection {
    let spec: core_model::CollectionSpec = serde_json::from_value(json!({
        "name": "notes", "displayName": "Notes", "table": "notes", "kind": "data",
        "fields": [{"name": "title", "type": "STRING"}]
    }))
    .unwrap();
    registry.resolve_user(&spec).unwrap()
}

const LIMITS: Limits = Limits {
    page_max: 100,
    in_max: 200,
};

fn row(value: serde_json::Value) -> Record {
    let mut record: Record = serde_json::from_value(json!({"columns": ["title"], "mode": "table"})).unwrap();
    record.extend(serde_json::from_value::<Record>(value).unwrap());
    record
}

fn pointers(errors: &[FieldError]) -> Vec<String> {
    errors.iter().map(FieldError::pointer).collect()
}

/// R3: a condition the list grammar refuses is refused at its operator or its value.
#[test]
fn a_filter_runs_through_the_list_grammar() {
    let registry = registry();
    let deals = deals(&registry);
    let errors = problems(
        &deals,
        &row(json!({"filters": [
            {"field": "amount", "op": "contains", "value": "x"},
            {"field": "amount", "op": "gt", "value": "many"},
            {"field": "amount", "op": "nope", "value": 1},
            {"field": "stage", "op": "eq", "value": "open"},
            {"field": "amount", "op": "in", "value": [1, 2]},
            {"field": "dueAt", "op": "gte", "value": "2026-11-16T00:00:00Z"},
            {"field": "unknown", "op": "eq", "value": "x"}
        ]})),
        &LIMITS,
    );
    assert_eq!(
        pointers(&errors),
        [
            "/data/attributes/filters/0/op",
            "/data/attributes/filters/1/value",
            "/data/attributes/filters/2/op"
        ]
    );
}

/// R3: sort and group fields must be sortable; an unknown name is the reference guard's.
#[test]
fn sort_and_group_fields_are_sortable() {
    let registry = registry();
    let deals = deals(&registry);
    let errors = problems(
        &deals,
        &row(
            json!({"sort": [{"field": "amount", "direction": "asc"}, {"field": "tags", "direction": "asc"}, {"field": "nope", "direction": "asc"}], "groupBy": "tags"}),
        ),
        &LIMITS,
    );
    assert_eq!(
        pointers(&errors),
        ["/data/attributes/sort/1/field", "/data/attributes/groupBy"]
    );
}

/// R3, R16: each mode field has its type, and a mode with no field to use is refused.
#[test]
fn mode_fields_have_their_types() {
    let registry = registry();
    let deals = deals(&registry);
    let config = json!({"modeConfig": {
        "kanban": {"laneField": "title"},
        "calendar": {"dateField": "title"},
        "gallery": {"imageField": "title"}
    }});
    assert_eq!(
        pointers(&problems(&deals, &row(config), &LIMITS)),
        [
            "/data/attributes/modeConfig/kanban/laneField",
            "/data/attributes/modeConfig/calendar/dateField",
            "/data/attributes/modeConfig/gallery/imageField"
        ]
    );
    let good = json!({"mode": "kanban", "modeConfig": {"kanban": {"laneField": "stage"}, "calendar": {"dateField": "dueAt"}, "gallery": {"imageField": "coverUrl"}}});
    assert!(problems(&deals, &row(good), &LIMITS).is_empty());
    assert!(
        problems(&deals, &row(json!({"mode": "calendar"})), &LIMITS).is_empty(),
        "defaults to dueAt"
    );
    let notes = plain(&registry);
    for mode in ["kanban", "calendar"] {
        assert_eq!(
            pointers(&problems(&notes, &row(json!({"mode": mode})), &LIMITS)),
            ["/data/attributes/mode"]
        );
    }
    assert!(
        problems(&notes, &row(json!({"mode": "gallery"})), &LIMITS).is_empty(),
        "a placeholder"
    );
}

/// R10, C10: a column is listed once; a page holds up to the largest offered size.
#[test]
fn columns_once_and_page_size_bounded() {
    let registry = registry();
    let deals = deals(&registry);
    let errors = problems(
        &deals,
        &row(json!({"columns": ["title", "amount", "title"], "pageSize": 101})),
        &LIMITS,
    );
    assert_eq!(
        pointers(&errors),
        ["/data/attributes/columns/2", "/data/attributes/pageSize"]
    );
    assert!(problems(&deals, &row(json!({"pageSize": 100})), &LIMITS).is_empty());
}

/// The shapes come from kn-protocol's schemas, one error per failure.
#[test]
fn shapes_follow_the_schemas() {
    let errors = shapes(&row(
        json!({"columns": [], "sort": [{"field": "title", "direction": "up"}]}),
    ));
    let found = pointers(&errors);
    assert!(found.contains(&"/data/attributes/columns".to_owned()), "{found:?}");
    assert!(
        found.contains(&"/data/attributes/sort/0/direction".to_owned()),
        "{found:?}"
    );
    assert!(
        shapes(&row(json!({"columns": ["title", "title"]}))).is_empty(),
        "the index check reports it"
    );
    // Kn-dev spec p8/18 R12: `relative-value.v1` is part of the filters' shape, and a malformed
    // token is the token check's alone.
    let tokens = json!({"filters": [
        {"field": "closesOn", "op": "gte", "value": {"$today": "P0D"}},
        {"field": "rep", "op": "eq", "value": {"$user": "id"}},
        {"field": "closesOn", "op": "gte", "value": {"$today": "soon"}},
        {"field": "closesOn", "op": "gte", "value": {"$soon": 1, "$later": 2}}
    ]});
    assert_eq!(pointers(&shapes(&row(tokens))), Vec::<String>::new());
    let other = shapes(&row(
        json!({"filters": [{"field": "a", "op": "eq", "value": {"plain": 1}}]}),
    ));
    assert_eq!(pointers(&other), vec!["/data/attributes/filters/0/value"]);
}

/// Kn-dev spec p8/36 R21: the split mode is offered to every collection, whatever its fields.
#[test]
fn split_needs_no_field() {
    let registry = registry();
    for collection in [plain(&registry), deals(&registry)] {
        let errors = problems(&collection, &row(json!({"mode": "split"})), &LIMITS);
        assert_eq!(pointers(&errors), Vec::<String>::new());
    }
}

/// Kn-dev spec p8/36 R23: `lineFields` is checked as `columns` is: at most three, each once. The
/// names are the reference guard's, through the schema's `x-kn-ref`.
#[test]
fn line_fields_are_checked() {
    let registry = registry();
    let deals = deals(&registry);
    let split =
        |fields: serde_json::Value| row(json!({"mode": "split", "modeConfig": {"split": {"lineFields": fields}}}));
    let shape_ok = |row: &Record| shapes(row).is_empty();
    let fine = split(json!(["stage", "amount"]));
    assert_eq!(pointers(&problems(&deals, &fine, &LIMITS)), Vec::<String>::new());
    assert!(shape_ok(&fine));
    let twice = problems(&deals, &split(json!(["stage", "stage"])), &LIMITS);
    assert_eq!(pointers(&twice), ["/data/attributes/modeConfig/split/lineFields/1"]);
    assert!(!shape_ok(&split(json!(["a", "b", "c", "d"]))));
    assert!(!shape_ok(&split(json!(["not a name"]))));
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../kn-protocol/schemas/ui/list-view-modes.v1.schema.json"
    ))
    .unwrap();
    assert_eq!(
        schema["properties"]["split"]["properties"]["lineFields"]["items"]["x-kn-ref"],
        schema["properties"]["gallery"]["properties"]["cardFields"]["items"]["x-kn-ref"]
    );
}

/// A collection with the field kinds a relative value names (kn-dev spec p8/18 R11).
fn dated(registry: &SystemCollectionRegistry) -> Collection {
    let spec: core_model::CollectionSpec = serde_json::from_value(json!({
        "name": "deals", "displayName": "Deals", "table": "deals", "kind": "data",
        "fields": [
            {"name": "status", "type": "STRING"},
            {"name": "closesOn", "type": "DATE"},
            {"name": "updated", "type": "DATETIME"},
            {"name": "rep", "type": "LOOKUP", "reference": {"collection": "users"}},
            {"name": "node", "type": "LOOKUP", "reference": {"collection": "org-nodes"}}
        ]
    }))
    .unwrap();
    registry.resolve_user(&spec).unwrap()
}

/// Kn-dev spec p8/18 R10–R12: kn-protocol `ui/conformance/relative-value/tokens.json` through a
/// list view's filter: a valid token passes exactly where a literal of its field's type would, an
/// invalid one is `invalidToken` at the value.
#[test]
fn relative_values_follow_the_conformance_file() {
    let registry = registry();
    let deals = dated(&registry);
    let file: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../kn-protocol/ui/conformance/relative-value/tokens.json"
    ))
    .unwrap();
    let nodes = registry.get("org-nodes").unwrap();
    for case in file["cases"].as_array().unwrap() {
        // Kn-dev spec p9/13 R5: `id` of `org-nodes` and of another collection, and a lookup to
        // `org-nodes`.
        let (collection, field) = match case["field"].as_str() {
            Some("DATE") => (&deals, "closesOn"),
            Some("DATETIME") => (&deals, "updated"),
            Some("USER") => (&deals, "rep"),
            Some("ORG_NODE") => (&deals, "node"),
            Some("ORG_NODE_ID") => (nodes, "id"),
            Some("ID") => (&deals, "id"),
            _ => (&deals, "status"),
        };
        let errors = problems(
            collection,
            &row(json!({"filters": [{"field": field, "op": case["op"], "value": case["value"]}]})),
            &LIMITS,
        );
        // An operator the field's type does not take is refused at `op` first.
        let at_op = errors.iter().any(|error| error.pointer().ends_with("/op"));
        if case["valid"] == json!(true) {
            assert_eq!(pointers(&errors), Vec::<String>::new(), "{}", case["name"]);
        } else if !at_op {
            assert_eq!(
                pointers(&errors),
                vec!["/data/attributes/filters/0/value"],
                "{}",
                case["name"]
            );
            assert_eq!(errors[0].code(), "invalidToken", "{}", case["name"]);
        }
    }
}

/// Kn-dev spec p8/18 R11, R12: a token is never an item of a list, and the acceptance cases'
/// refusals are `invalidToken` at the value.
#[test]
fn a_token_in_a_list_or_on_the_wrong_field_is_invalid_token() {
    let registry = registry();
    let deals = dated(&registry);
    for filter in [
        json!({"field": "rep", "op": "in", "value": [{"$user": "id"}]}),
        json!({"field": "status", "op": "eq", "value": {"$today": "P0D"}}),
        json!({"field": "closesOn", "op": "gte", "value": {"$now": "PT0S"}}),
        json!({"field": "status", "op": "eq", "value": {"$user": "id"}}),
        json!({"field": "closesOn", "op": "gte", "value": {"$today": "PT6H"}}),
        json!({"field": "closesOn", "op": "gte", "value": {"$today": "soon"}}),
        json!({"field": "rep", "op": "gt", "value": {"$user": "id"}}),
    ] {
        let errors = problems(&deals, &row(json!({"filters": [filter]})), &LIMITS);
        assert_eq!(pointers(&errors), vec!["/data/attributes/filters/0/value"], "{filter}");
        assert_eq!(errors[0].code(), "invalidToken", "{filter}");
    }
    let fine = json!([
        {"field": "closesOn", "op": "gte", "value": {"$today": "P0D"}},
        {"field": "closesOn", "op": "lte", "value": {"$today": "P14D"}},
        {"field": "updated", "op": "gte", "value": {"$now": "-PT6H"}},
        {"field": "rep", "op": "eq", "value": {"$user": "id"}}
    ]);
    assert_eq!(
        pointers(&problems(&deals, &row(json!({"filters": fine})), &LIMITS)),
        Vec::<String>::new()
    );
}
