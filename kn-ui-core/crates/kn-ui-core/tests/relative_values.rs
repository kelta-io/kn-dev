//! Relative values in a list view's filters (kn-dev spec p8/18 R12, R15, R16): a shared view
//! with `{"$today": …}` and `{"$user": "id"}` reads each reader's own rows, bound in the user's
//! zone; a load binds once, at its first page read, and its later pages keep that instant.

#![allow(clippy::expect_used)] // a missing fixture is the test's own failure

use std::path::Path;

use kn_ui_core::UiCore;
use serde_json::{Value, json};

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/ui/conformance/render/models/kn.record-list.views.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("the fixture")).expect("JSON")
}

/// The views fixture with the default view's filters replaced by `filters`, and a `owner` lookup
/// to users on the collection.
fn core_with(filters: Value) -> (UiCore, Vec<Value>) {
    let mut file = fixture();
    let steps = file["steps"].as_array_mut().expect("steps");
    steps[4]["input"]["result"]["body"]["data"]["attributes"]["fields"]
        .as_array_mut()
        .expect("fields")
        .push(json!({"name": "owner", "type": "lookup", "reference": {"target": "users"}}));
    steps[5]["input"]["result"]["body"]["data"][0]["attributes"]["filters"] = filters;
    let steps = steps.clone();
    let core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    (core, steps)
}

/// The query of the list read among `effects`.
fn list_query(effects: &[Value]) -> Vec<(String, String)> {
    effects
        .iter()
        .find(|effect| effect["kind"] == "http" && effect["path"] == "/api/items")
        .and_then(|effect| effect["query"].as_array())
        .expect("a list read")
        .iter()
        .filter_map(|pair| Some((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned())))
        .collect()
}

fn filter(query: &[(String, String)], name: &str) -> Option<String> {
    query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

#[test]
fn a_shared_view_binds_today_and_user_for_its_reader() {
    let (mut core, steps) = core_with(json!([
        {"field": "due", "op": "gte", "value": {"$today": "-P7D"}},
        {"field": "owner", "op": "eq", "value": {"$user": "id"}}
    ]));
    // Late evening in Berlin is already the next day there (R15: the user's zone).
    let now = Some("2026-03-31T22:30:00Z");
    let mut last = Vec::new();
    for step in &steps[..=7] {
        last = core.handle(&step["input"], now).effects;
    }
    let query = list_query(&last);
    assert_eq!(
        filter(&query, "filter[due][gte]").as_deref(),
        Some("2026-03-25"),
        "{query:?}"
    );
    assert_eq!(
        filter(&query, "filter[owner][eq]").as_deref(),
        Some("u1"),
        "{query:?}"
    );
}

#[test]
fn later_pages_keep_the_first_pages_instant() {
    let (mut core, steps) = core_with(json!([
        {"field": "due", "op": "gte", "value": {"$today": "P0D"}}
    ]));
    for step in &steps[..=8] {
        core.handle(&step["input"], Some("2026-03-31T12:00:00Z"));
    }
    let event = |name: &str, payload: Value| json!({"kind": "event", "session": "s1", "node": "list", "generation": "2", "name": name, "payload": payload});
    // Two days later, page 2 of the same load: the date the first page bound.
    let later = Some("2026-04-02T12:00:00Z");
    let effects = core
        .handle(&event("page", json!({"number": 2})), later)
        .effects;
    let query = list_query(&effects);
    assert_eq!(
        filter(&query, "filter[due][gte]").as_deref(),
        Some("2026-03-31"),
        "{query:?}"
    );
    assert_eq!(
        filter(&query, "page[number]").as_deref(),
        Some("2"),
        "{query:?}"
    );
    // A new load (a sort reads page 1 again) binds anew.
    let effects = core
        .handle(
            &event("sort", json!({"field": "name", "add": false})),
            later,
        )
        .effects;
    let query = list_query(&effects);
    assert_eq!(
        filter(&query, "filter[due][gte]").as_deref(),
        Some("2026-04-02"),
        "{query:?}"
    );
}

#[test]
fn a_token_on_the_wrong_field_reads_nothing() {
    // `$now` stands on DATETIME only (R11): the view is unavailable rather than sent.
    let (mut core, steps) = core_with(json!([
        {"field": "due", "op": "gte", "value": {"$now": "PT1H"}}
    ]));
    let mut reads = 0;
    for step in &steps[..=7] {
        let effects = core.handle(&step["input"], None).effects;
        reads += effects
            .iter()
            .filter(|effect| effect["kind"] == "http" && effect["path"] == "/api/items")
            .count();
    }
    assert_eq!(reads, 0, "no list read with a token that cannot be bound");
}

fn tree_fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/ui/conformance/render/models/kn.tree.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("the fixture")).expect("JSON")
}

/// The tree fixture up to its hierarchy read, then the hierarchy answered with `filter` on the
/// first level: the effects of that answer.
fn tree_after(filter: Value) -> (UiCore, Vec<Value>) {
    let mut file = tree_fixture();
    let steps = file["steps"].as_array_mut().expect("steps");
    steps[3]["input"]["result"]["body"]["data"][0]["attributes"]["levels"][0]["filter"] = filter;
    let steps = steps.clone();
    let mut core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    let now = Some("2026-03-31T22:30:00Z");
    let mut last = Vec::new();
    for step in &steps[..=3] {
        last = core.handle(&step["input"], now).effects;
    }
    (core, last)
}

fn read_of<'a>(effects: &'a [Value], path: &str) -> Option<&'a Value> {
    effects
        .iter()
        .find(|effect| effect["kind"] == "http" && effect["path"] == path)
}

#[test]
fn a_tree_level_today_waits_on_its_definition_and_binds_by_kind() {
    let (mut core, effects) = tree_after(json!([
        {"field": "startsOn", "op": "lte", "value": {"$today": "P0D"}}
    ]));
    // R13: the level's collection's definition first, no roots read yet.
    let definition =
        read_of(&effects, "/api/collection-definitions/templates").expect("the definition read");
    assert!(read_of(&effects, "/api/templates").is_none(), "{effects:?}");
    let id = definition["id"].clone();
    let answer = json!({"kind": "answer", "id": id, "result": {
        "status": 200,
        "headers": {"Content-Type": "application/vnd.api+json"},
        "body": {"data": {"type": "collection-definitions", "id": "templates", "attributes": {
            "name": "templates",
            "fields": [{"name": "name", "type": "string"}, {"name": "startsOn", "type": "datetime"}]
        }}}
    }});
    let effects = core.handle(&answer, Some("2026-03-31T22:30:00Z")).effects;
    let roots = read_of(&effects, "/api/templates").expect("the roots read");
    // DATETIME: the instant Berlin's April 1 starts (R15).
    assert!(
        roots["query"]
            .as_array()
            .expect("query")
            .contains(&json!(["filter[startsOn][lte]", "2026-03-31T22:00:00Z"])),
        "{roots}"
    );
}

#[test]
fn a_dollar_string_in_a_tree_level_is_a_literal() {
    let (_, effects) = tree_after(json!([
        {"field": "code", "op": "eq", "value": "$today"}
    ]));
    let roots = read_of(&effects, "/api/templates").expect("the roots read at once");
    assert!(
        roots["query"]
            .as_array()
            .expect("query")
            .contains(&json!(["filter[code][eq]", "$today"])),
        "{roots}"
    );
}

/// Kn-dev spec p8/18 R7: with `id` set (an edit), `fieldControls.<field>.value` is ignored and
/// the control shows the record's value.
#[test]
fn an_edit_ignores_a_starting_value() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/ui/conformance/render/models/kn.record-form.edit.json");
    let mut file: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("the fixture")).expect("JSON");
    let steps = file["steps"].as_array_mut().expect("steps");
    steps[2]["input"]["result"]["body"]["data"]["attributes"]["definition"]["nodes"][0]["props"]
        ["fieldControls"] = json!({"name": {"value": "Ignored"}});
    let steps = steps.clone();
    let mut core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    for step in &steps[..=5] {
        core.handle(&step["input"], step.get("now").and_then(Value::as_str));
    }
    fn name_value(node: &Value) -> Option<Value> {
        match node {
            Value::Object(map) => {
                if map.get("field") == Some(&json!("name")) && map.contains_key("renderer") {
                    return map.get("value").cloned();
                }
                map.values().find_map(name_value)
            }
            Value::Array(items) => items.iter().find_map(name_value),
            _ => None,
        }
    }
    let tree = core.tree("s1").expect("the tree");
    assert_eq!(
        name_value(tree),
        Some(json!("Alpha")),
        "the record's value, not the starting one"
    );
}

/// Kn-dev spec p8/18 Q1: the builder's relative mode. A DATE field's row takes `$today` moved by
/// days; the row shows the token, the read sends the bound date, and `null` returns the row to
/// its text. A token the field does not take is ignored.
#[test]
fn the_builder_sends_a_relative_row() {
    let (mut core, steps) = core_with(json!([]));
    let now = Some("2026-03-31T12:00:00Z");
    for step in &steps[..=8] {
        core.handle(&step["input"], now);
    }
    let event = |name: &str, payload: Value| json!({"kind": "event", "session": "s1", "node": "list", "generation": "2", "name": name, "payload": payload});
    core.handle(&event("filterAdd", json!({})), now);
    core.handle(
        &event("filterField", json!({"key": 1, "value": "due"})),
        now,
    );
    core.handle(&event("filterOp", json!({"key": 1, "value": "gte"})), now);
    // `$user` on a DATE field is refused: nothing changes.
    let refused = core.handle(
        &event(
            "filterRelative",
            json!({"key": 1, "value": {"$user": "id"}}),
        ),
        now,
    );
    assert!(
        refused
            .effects
            .iter()
            .all(|effect| effect["kind"] != "timer"),
        "{refused:?}"
    );
    let effects = core
        .handle(
            &event(
                "filterRelative",
                json!({"key": 1, "value": {"$today": "-P7D"}}),
            ),
            now,
        )
        .effects;
    let timer = effects
        .iter()
        .find(|effect| effect["kind"] == "timer")
        .expect("the builder's debounce");
    let rows = builder_rows(&core);
    assert_eq!(rows[0]["relative"], json!({"$today": "-P7D"}), "{rows:?}");
    let fired = json!({"kind": "answer", "id": timer["id"], "result": {"fired": true}});
    let effects = core.handle(&fired, now).effects;
    let query = list_query(&effects);
    assert_eq!(
        filter(&query, "filter[due][gte]").as_deref(),
        Some("2026-03-24"),
        "{query:?}"
    );
    // Back to the text.
    core.handle(
        &event("filterRelative", json!({"key": 1, "value": null})),
        now,
    );
    assert!(builder_rows(&core)[0].get("relative").is_none());
}

fn builder_rows(core: &UiCore) -> Vec<Value> {
    fn rows(value: &Value) -> Option<&Vec<Value>> {
        match value {
            Value::Object(map) => map
                .get("filterBuilder")
                .and_then(|builder| builder.get("rows"))
                .and_then(Value::as_array)
                .or_else(|| map.values().find_map(rows)),
            Value::Array(items) => items.iter().find_map(rows),
            _ => None,
        }
    }
    rows(core.tree("s1").expect("the tree"))
        .cloned()
        .expect("the builder rows")
}
