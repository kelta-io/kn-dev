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
}
