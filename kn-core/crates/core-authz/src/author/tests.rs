//! Spec p2/41 R16: what a placement asks of its author, from catalog data alone.

#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn descriptor(key: &str, author: Option<&str>, properties: Value) -> Descriptor {
    let mut record = json!({"key": key, "version": "1.0.0", "placements": ["view", "route", "record-action"],
        "propsSchema": {"type": "object", "properties": properties, "additionalProperties": false},
        "events": [], "slots": [{"name": "children", "multiple": true}]});
    if let Some(author) = author {
        record["authorPermission"] = json!(author);
    }
    Descriptor::from_record(&record).unwrap()
}

fn catalog() -> BTreeMap<String, Descriptor> {
    [
        descriptor(
            "kn.record-detail",
            None,
            json!({
                "collection": {"type": "string", "x-kn-writes": "collection", "x-kn-bindable": true},
                "actions": {"type": "array", "items": {"type": "string", "x-kn-ref": {"type": "components", "by": "key"}}},
            }),
        ),
        descriptor(
            "kn.config-editor",
            None,
            json!({"configType": {"type": "string", "x-kn-writes": "configType", "x-kn-bindable": true}}),
        ),
        descriptor("core.users.sign-in-link", Some("MANAGE_USERS"), json!({})),
        descriptor("kn.secret-panel", Some("MANAGE_CREDENTIALS"), json!({})),
        descriptor("kn.page-header", None, json!({"title": {"type": "string"}})),
    ]
    .into_iter()
    .map(|d| (d.key.clone(), d))
    .collect()
}

fn node(id: &str, key: &str, props: Value) -> Value {
    json!({"kind": "component", "id": id, "type": key, "componentVersion": "1.0.0", "props": props,
        "slots": {}, "events": {}})
}

fn view(nodes: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes})
}

fn asks(before: Option<&Value>, after: &Value) -> Vec<(String, Need)> {
    let catalog = catalog();
    let lookup = |key: &str| catalog.get(key);
    let mut found: Vec<(String, Need)> = view_asks(before, after, &lookup)
        .into_iter()
        .map(|ask| (ask.field, ask.need))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

#[test]
fn a_view_node_asks_its_author_permission_and_its_write_targets() {
    let after = view(json!([
        node("secret", "kn.secret-panel", json!({})),
        node(
            "detail",
            "kn.record-detail",
            json!({"collection": "users", "actions": ["core.users.sign-in-link"]})
        ),
        node(
            "bound",
            "kn.record-detail",
            json!({"collection": {"$route": "collection"}})
        ),
        node("title", "kn.page-header", json!({"title": "Hi"})),
    ]));
    assert_eq!(
        asks(None, &after),
        [
            (
                "definition/nodes/0".to_owned(),
                Need::Permission("MANAGE_CREDENTIALS".to_owned())
            ),
            (
                "definition/nodes/1/props/actions".to_owned(),
                Need::Permission("MANAGE_USERS".to_owned())
            ),
            (
                "definition/nodes/1/props/collection".to_owned(),
                Need::Writes("users".to_owned())
            ),
            (
                "definition/nodes/2/props/collection".to_owned(),
                Need::Permission("MODIFY_ALL_DATA".to_owned())
            ),
        ]
    );
}

#[test]
fn an_unchanged_or_removed_node_asks_nothing() {
    let before = view(json!([
        node("secret", "kn.secret-panel", json!({})),
        node("title", "kn.page-header", json!({"title": "Hi"})),
    ]));
    // Moved into a new parent, and the other node removed: nothing new is placed.
    let mut parent = node("title", "kn.page-header", json!({"title": "Hi"}));
    parent["slots"]["children"] = json!([node("secret", "kn.secret-panel", json!({}))]);
    assert!(asks(Some(&before), &view(json!([parent]))).is_empty());
    assert!(asks(Some(&before), &view(json!([]))).is_empty());
    // A changed prop on a placed node asks again.
    let changed = view(json!([node("secret", "kn.secret-panel", json!({"x": 1}))]));
    assert_eq!(asks(Some(&before), &changed).len(), 1);
}

#[test]
fn a_view_action_naming_an_action_key_asks_it() {
    let mut after = view(json!([]));
    after["actions"] = json!({"mint": {"kind": "invoke", "adapter": "core.users.sign-in-link", "operation": "x"}});
    assert_eq!(
        asks(None, &after),
        [(
            "definition/actions/mint".to_owned(),
            Need::Permission("MANAGE_USERS".to_owned())
        )]
    );
}

#[test]
fn a_target_asks_what_it_places() {
    let catalog = catalog();
    let lookup = |key: &str| catalog.get(key);
    let component = json!({"kind": "component", "ref": "kn.record-detail",
        "params": {"collection": "profiles", "actions": ["core.users.sign-in-link"]}});
    let mut found: Vec<(String, Need)> = target_asks(&component, None, &lookup)
        .into_iter()
        .map(|ask| (ask.field, ask.need))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        found,
        [
            (
                "target/params/actions".to_owned(),
                Need::Permission("MANAGE_USERS".to_owned())
            ),
            (
                "target/params/collection".to_owned(),
                Need::Writes("profiles".to_owned())
            ),
        ]
    );
    // A view route's literal param feeds the view's `$route`-bound write prop.
    let editor = view(json!([node(
        "editor",
        "kn.config-editor",
        json!({"configType": {"$route": "configType"}})
    )]));
    let route = json!({"kind": "view", "ref": "core.config-editor", "params": {"configType": "permissions"}});
    let found: Vec<(String, Need)> = target_asks(&route, Some(&editor), &lookup)
        .into_iter()
        .map(|ask| (ask.field, ask.need))
        .collect();
    assert_eq!(
        found,
        [(
            "target/params/configType".to_owned(),
            Need::Writes("permissions".to_owned())
        )]
    );
    let secret = json!({"kind": "component", "ref": "kn.secret-panel"});
    assert_eq!(target_asks(&secret, None, &lookup).len(), 1);
}
