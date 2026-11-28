#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn row(levels: Value) -> Record {
    json!({"name": "work", "displayName": "Work", "levels": levels})
        .as_object()
        .unwrap()
        .clone()
}

fn pointers(errors: &[FieldError]) -> Vec<String> {
    errors.iter().map(FieldError::pointer).collect()
}

/// C1, C2: the schema's examples are valid rows.
#[test]
fn examples_are_valid() {
    let (schema, _) = core_model::protocol::schema_node(LEVELS_SCHEMA_ID).unwrap();
    for example in schema.document["examples"].as_array().unwrap() {
        assert_eq!(problems(&row(example.clone())), Vec::new(), "{example}");
    }
}

/// C2: a join chain, a read-model field or a status history is no member of a level.
#[test]
fn old_members_are_refused() {
    for member in [
        "joins",
        "from",
        "history",
        "record_label",
        "node_kind",
        "search_key",
        "parent_node",
    ] {
        let mut level = json!({"key": "a", "collection": "things", "label": "name"});
        level[member] = json!("x");
        assert!(!problems(&row(json!([level]))).is_empty(), "{member}");
    }
    assert!(!problems(&row(json!([]))).is_empty(), "a tree has a level");
}

/// C1: keys unique, the root without parent, every other level after its parent or recursive.
#[test]
fn level_order() {
    let errors = problems(&row(json!([
        {"key": "a", "collection": "as", "label": "name", "parent": {"level": "b", "field": "b"}},
        {"key": "b", "collection": "bs", "label": "name", "parent": {"level": "c", "field": "c"}},
        {"key": "c", "collection": "cs", "label": "name"},
        {"key": "a", "collection": "ds", "label": "name", "recursive": "up"}
    ])));
    assert_eq!(
        pointers(&errors),
        vec![
            "/data/attributes/levels/0/parent",
            "/data/attributes/levels/0/parent/level",
            "/data/attributes/levels/1/parent/level",
            "/data/attributes/levels/2/parent",
            "/data/attributes/levels/3/key",
        ]
    );
}
