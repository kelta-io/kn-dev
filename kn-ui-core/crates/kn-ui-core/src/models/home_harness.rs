//! A page of the home blocks (kn-dev spec p8/27): a view definition of a section holding one block,
//! its reads answered by `METHOD path`, on the shared `entry_harness::Page`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server};

const NOW: &str = "2026-03-31T12:00:00Z";

fn entry(key: &str, props: Value, slots: Value) -> Value {
    json!({"key": key, "version": "1.0.0", "bundle": null, "surface": "runtime",
        "renderers": ["web", "apple"], "slots": slots, "events": [],
        "a11y": {"pattern": "none"},
        "props": {"type": "object", "additionalProperties": true, "properties": props}})
}

pub(crate) fn catalog() -> Value {
    json!([
        entry(
            "kn.inbox",
            json!({"limit": {"type": "integer"}, "unreadOnly": {"type": "boolean"}}),
            json!([])
        ),
        entry("kn.recent-items", json!({}), json!([])),
        entry("kn.favorites", json!({}), json!([])),
        entry(
            "kn.record-list",
            json!({"collection": {"type": "string"}, "limit": {"type": "integer"},
            "routes": {"type": "object"}, "fixedFilters": {"type": "array"}, "columns": {"type": "array"},
            "servedColumns": {"type": "array"}, "filters": {"type": "array"}, "emptyState": {"type": "object"}}),
            json!([])
        ),
        entry(
            "kn.section",
            json!({"title": {"type": "string"}}),
            json!([{"name": "children", "multiple": true}])
        ),
    ])
}

pub(crate) fn manifest(routes: &[&str]) -> Value {
    json!({
        "messages": {},
        "routes": routes.iter().map(|name| json!({"name": name, "area": "app", "path": format!("/{name}"),
            "permissions": [], "target": {"kind": "view", "ref": "x"}})).collect::<Vec<_>>(),
        "settings": {},
        "principal": {"id": "u1", "permissions": {"objectPermissions": {}, "systemPermissions": {}}}
    })
}

/// A page whose view is one `kn.section` holding `block` (`type`, `props`).
pub(crate) fn open(block: Value, server: Server, manifest: Value) -> Page {
    open_in(block, server, manifest, true)
}

/// The same with the block at the top of the view.
pub(crate) fn open_bare(block: Value, server: Server, manifest: Value) -> Page {
    open_in(block, server, manifest, false)
}

fn open_in(block: Value, server: Server, manifest: Value, sectioned: bool) -> Page {
    let context = json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
    let mut page = Page {
        core: UiCore::new(&catalog(), manifest, context),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    let node = |id: &str, kind: &str, props: Value, slots: Value| {
        json!({"id": id, "kind": "component", "type": kind, "componentVersion": "1.0.0",
            "props": props, "slots": slots, "events": {}})
    };
    let inner = node(
        "block",
        block["type"].as_str().expect("type"),
        block["props"].clone(),
        json!({}),
    );
    let top = if sectioned {
        node(
            "section",
            "kn.section",
            json!({"title": "S"}),
            json!({"children": [inner]}),
        )
    } else {
        inner
    };
    page.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"definition": {"schemaVersion": 1, "nodes": [top], "sources": {}, "state": {}, "actions": {}},
            "name": "home.test", "area": "app"}}));
    page
}

pub(crate) fn server(rows: Vec<(&str, u16, Value)>) -> Server {
    rows.into_iter()
        .map(|(route, status, body)| (route.to_owned(), (status, body)))
        .collect::<BTreeMap<_, _>>()
}

/// `node("kn.section")` as seen from the tree, `Value::Null` when it is not drawn.
pub(crate) fn drawn(page: &Page, key: &str) -> bool {
    !page.node(key).is_null()
}
