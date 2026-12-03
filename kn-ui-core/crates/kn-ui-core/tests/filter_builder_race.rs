//! The filter builder keeps a row added while its debounce runs (gate run 46718814366,
//! `ui-runtime/list-views.spec.ts › columns, multi-sort and filters reach the URL and a saved
//! view`): a condition completes, its 300 ms debounce starts, and a second row is added before it
//! fires. When the debounce fires and the list reads again, the new row must still be there.

#![allow(clippy::expect_used)] // a missing fixture is the test's own failure

use std::path::Path;

use kn_ui_core::UiCore;
use serde_json::{Value, json};

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/ui/conformance/render/models/kn.record-list.views.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("the fixture")).expect("JSON")
}

/// The builder rows the list's model shows.
fn rows(core: &UiCore) -> Vec<Value> {
    fn find<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
        if node.get("id").and_then(Value::as_str) == Some(id) {
            return Some(node);
        }
        match node {
            Value::Object(map) => map.values().find_map(|child| find(child, id)),
            Value::Array(items) => items.iter().find_map(|child| find(child, id)),
            _ => None,
        }
    }
    let tree = core.tree("s1").expect("the session's tree");
    let list = find(tree, "list").expect("the list node");
    fn builder_rows(value: &Value) -> Option<&Vec<Value>> {
        match value {
            Value::Object(map) => map
                .get("filterBuilder")
                .and_then(|builder| builder.get("rows"))
                .and_then(Value::as_array)
                .or_else(|| map.values().find_map(builder_rows)),
            Value::Array(items) => items.iter().find_map(builder_rows),
            _ => None,
        }
    }
    builder_rows(list)
        .cloned()
        .expect("the list model's filterBuilder rows")
}

#[test]
fn a_row_added_while_the_debounce_runs_survives_it() {
    let file = fixture();
    let steps = file["steps"].as_array().expect("steps");
    let mut core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    // Steps 0–13: the list opens, sorts, adds a row and completes it (amount = 5): the debounce
    // timer is step 13's effect, fired by step 14.
    for step in &steps[..=13] {
        core.handle(&step["input"], step.get("now").and_then(Value::as_str));
    }
    let now = steps[13].get("now").and_then(Value::as_str);
    core.handle(
        &json!({"kind": "event", "session": "s1", "node": "list", "generation": "2", "name": "filterAdd"}),
        now,
    );
    let before = rows(&core);
    assert_eq!(
        before.last().map(|row| row["field"].clone()),
        Some(json!("")),
        "the new empty row: {before:?}"
    );
    // The debounce fires (step 14's input) and the list reads again.
    core.handle(
        &steps[14]["input"],
        steps[14].get("now").and_then(Value::as_str),
    );
    assert_eq!(rows(&core), before, "the added row survives the debounce");
}

#[test]
fn a_read_inside_the_debounce_keeps_the_rows_being_written() {
    let file = fixture();
    let steps = file["steps"].as_array().expect("steps");
    let mut core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    for step in &steps[..=13] {
        core.handle(&step["input"], step.get("now").and_then(Value::as_str));
    }
    let now = steps[13].get("now").and_then(Value::as_str);
    core.handle(
        &json!({"kind": "event", "session": "s1", "node": "list", "generation": "2", "name": "filterAdd"}),
        now,
    );
    let before = rows(&core);
    // A sort before the debounce fires reads the list again (step 9's event, the other way round).
    core.handle(
        &json!({"kind": "event", "session": "s1", "node": "list", "generation": "2", "name": "sort", "payload": {"field": "name", "add": false}}),
        now,
    );
    assert_eq!(
        rows(&core),
        before,
        "a read inside the debounce keeps the rows"
    );
}
