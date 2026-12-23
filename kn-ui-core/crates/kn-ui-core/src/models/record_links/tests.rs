//! Kn-dev spec p8/27 R5–R9: `kn.recent-items`, `kn.favorites` and the page's own recording.

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{self, Page, http};
use crate::models::home_harness::{manifest, open, open_bare, server};
use crate::models::record_links::moved_to_front;

fn entry(collection: &str, id: &str) -> (String, String) {
    (collection.to_owned(), id.to_owned())
}

fn stored(entries: &[(&str, &str)]) -> Value {
    json!({"data": [{"type": "setting-values", "id": "sv1",
        "attributes": {"key": "ui.recent",
            "value": entries.iter().map(|(c, i)| json!({"collection": c, "id": i})).collect::<Vec<_>>()}}]})
}

/// The record page of `items/r1` with `ui.recent` as given.
fn page_with(entries: &[(&str, &str)], settings: Value, read_only: bool) -> Page {
    let mut server = entry_harness::server(json!([]), vec![]);
    server.insert(
        "GET /api/me/setting-values".to_owned(),
        (200, stored(entries)),
    );
    server.insert(
        "PATCH /api/me/setting-values/sv1".to_owned(),
        (200, json!({"data": {"type": "setting-values", "id": "sv1", "attributes": {"key": "ui.recent", "value": []}}})),
    );
    let mut manifest = entry_harness::manifest();
    manifest["settings"] = settings;
    Page::open_with(server, manifest, read_only)
}

fn patched(page: &Page) -> Vec<Value> {
    http(&page.effects, "PATCH")
        .into_iter()
        .filter(|effect| effect["path"] == "/api/me/setting-values/sv1")
        .cloned()
        .collect()
}

#[test]
fn route_record_moves_to_front() {
    let page = page_with(&[("x", "a"), ("items", "r1"), ("y", "b")], json!({}), false);
    let patches = patched(&page);
    assert_eq!(patches.len(), 1, "{:?}", page.effects);
    assert_eq!(
        patches[0]["body"]["data"]["attributes"]["value"],
        json!([{"collection": "items", "id": "r1"}, {"collection": "x", "id": "a"}, {"collection": "y", "id": "b"}])
    );
    // One write per opening: a later read of the same record writes nothing more.
    let mut page = page;
    let before = page.effects.len();
    page.event("kn.record-detail", "reload", json!({}));
    assert!(
        http(&page.effects[before..], "PATCH")
            .iter()
            .all(|e| e["path"] != "/api/me/setting-values/sv1")
    );
}

#[test]
fn already_first_writes_nothing() {
    let page = page_with(&[("items", "r1"), ("x", "a")], json!({}), false);
    assert!(patched(&page).is_empty(), "{:?}", page.effects);
    assert!(http(&page.effects, "POST").is_empty());
}

#[test]
fn first_value_is_created_and_a_failure_is_dropped() {
    let mut server = entry_harness::server(json!([]), vec![]);
    server.insert(
        "GET /api/me/setting-values".to_owned(),
        (200, json!({"data": []})),
    );
    server.insert(
        "POST /api/me/setting-values".to_owned(),
        (500, json!({"errors": [{"status": "500"}]})),
    );
    let page = Page::open(server, entry_harness::manifest());
    let posts: Vec<&Value> = http(&page.effects, "POST")
        .into_iter()
        .filter(|effect| effect["path"] == "/api/me/setting-values")
        .collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["body"]["data"]["attributes"]["key"], "ui.recent");
    // The page still draws: the write failed quietly.
    assert!(!page.node("kn.record-detail").is_null());
}

#[test]
fn another_record_is_not_recorded() {
    // A drawer or peek: a detail of another id than the page's route params.
    let mut server = entry_harness::server(json!([]), vec![]);
    server.insert(
        "GET /api/items/r9".to_owned(),
        (
            200,
            json!({"data": {"type": "items", "id": "r9", "attributes": {"title": "Nine"}}}),
        ),
    );
    server.insert("GET /api/me/setting-values".to_owned(), (200, stored(&[])));
    let context = json!({"capabilities": [], "locale": "x-fixture", "now": "2026-03-31T12:00:00Z",
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
    let mut page = Page {
        core: UiCore::new(
            &entry_harness::catalog(),
            entry_harness::manifest(),
            context,
        ),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"component": {"key": "kn.record-detail", "props": {"collection": "items", "id": "r9"}},
            "params": {"collection": "items", "id": "r1"}}}));
    assert!(
        page.effects.iter().all(|e| !e["path"]
            .as_str()
            .unwrap_or_default()
            .contains("setting-values")),
        "{:?}",
        page.effects
    );
}

#[test]
fn read_only_session_records_nothing() {
    let page = page_with(&[("x", "a")], json!({}), true);
    assert!(page.effects.iter().all(|e| {
        !e["path"]
            .as_str()
            .unwrap_or_default()
            .contains("setting-values")
    }),);
}

#[test]
fn capped_at_setting() {
    let page = page_with(
        &[("x", "a"), ("y", "b"), ("z", "c")],
        json!({"ui.recent.max": 2}),
        false,
    );
    let patches = patched(&page);
    assert_eq!(patches.len(), 1);
    assert_eq!(
        patches[0]["body"]["data"]["attributes"]["value"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    // Pure: no duplicate, newest first, an invalid stored value is replaced.
    assert_eq!(
        moved_to_front(&json!("junk"), &entry("a", "1"), 10),
        Some(json!([{"collection": "a", "id": "1"}]))
    );
    assert_eq!(
        moved_to_front(
            &json!([{"collection": "a", "id": "1"}]),
            &entry("a", "1"),
            10
        ),
        None
    );
}

fn definition(name: &str, display: &str) -> Value {
    json!({"data": {"type": "collection-definitions", "id": name, "attributes": {
        "name": name, "displayName": display, "displayField": "title",
        "fields": [{"name": "title", "type": "STRING"}]}}})
}

fn records(collection: &str, rows: &[(&str, &str)]) -> Value {
    json!({"data": rows.iter().map(|(id, title)| json!({"type": collection, "id": id,
        "attributes": {"title": title}})).collect::<Vec<_>>()})
}

#[test]
fn recent_items_title_by_collection_and_hide_what_is_not_returned() {
    let page = open(
        json!({"type": "kn.recent-items", "props": {}}),
        server(vec![
            (
                "GET /api/me/setting-values",
                200,
                stored(&[("items", "a"), ("items", "gone"), ("other", "o1")]),
            ),
            (
                "GET /api/collection-definitions",
                200,
                json!({"data": [definition("items", "Items")["data"].clone(), definition("other", "Other")["data"].clone()]}),
            ),
            ("GET /api/items", 200, records("items", &[("a", "Alpha")])),
            ("GET /api/other", 200, records("other", &[("o1", "Omega")])),
        ]),
        manifest(&["core.app.record"]),
    );
    let model = page.model("kn.recent-items");
    assert_eq!(model["status"], "ready", "{model}");
    let labels: Vec<&str> = model["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["label"].as_str())
        .collect();
    assert_eq!(labels, ["Alpha", "Omega"]);
    assert_eq!(model["items"][0]["link"]["route"], "core.app.record");
    assert_eq!(model["items"][0]["link"]["params"]["id"], "a");
    // The titles are one read per collection.
    let reads: Vec<&Value> = http(&page.effects, "GET")
        .into_iter()
        .filter(|e| e["path"] == "/api/items")
        .collect();
    assert_eq!(reads.len(), 1);
    assert!(reads[0]["query"].to_string().contains("filter[id][in]"));
}

#[test]
fn recent_items_empty_and_quiet() {
    let empty = open(
        json!({"type": "kn.recent-items", "props": {}}),
        server(vec![(
            "GET /api/me/setting-values",
            200,
            json!({"data": []}),
        )]),
        manifest(&[]),
    );
    let model = empty.model("kn.recent-items");
    assert_eq!(model["status"], "ready");
    assert!(model["emptyText"].is_string());
    let errors = json!({"errors": [{"status": "403"}]});
    let bare = open_bare(
        json!({"type": "kn.recent-items", "props": {}}),
        server(vec![("GET /api/me/setting-values", 403, errors.clone())]),
        manifest(&[]),
    );
    assert_eq!(bare.model("kn.recent-items")["status"], "hidden");
    let quiet = open(
        json!({"type": "kn.recent-items", "props": {}}),
        server(vec![("GET /api/me/setting-values", 403, errors)]),
        manifest(&[]),
    );
    assert!(
        quiet.node("kn.section").is_null(),
        "a section of only hidden blocks is not drawn"
    );
}

#[test]
fn favorites_keep_stored_order_and_hide_unreadable_records() {
    let menu = json!({"data": [{"type": "ui-menus", "id": "m1", "attributes": {"items": [
        {"key": "favorite-1", "route": "core.app.record", "params": {"collection": "items", "id": "a"}},
        {"key": "favorite-2", "route": "core.app.record", "params": {"collection": "items", "id": "hidden"}},
        {"key": "favorite-3", "route": "core.app.inbox", "label": "Inbox"},
        {"key": "favorite-4", "route": "unlisted.route"}
    ]}}]});
    let page = open(
        json!({"type": "kn.favorites", "props": {}}),
        server(vec![
            ("GET /api/me/ui-menus", 200, menu),
            (
                "GET /api/collection-definitions/items",
                200,
                definition("items", "Items"),
            ),
            ("GET /api/items", 200, records("items", &[("a", "Alpha")])),
        ]),
        manifest(&["core.app.record", "core.app.inbox"]),
    );
    let model = page.model("kn.favorites");
    assert_eq!(model["status"], "ready", "{model}");
    let labels: Vec<&str> = model["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["label"].as_str())
        .collect();
    assert_eq!(labels, ["Alpha", "Inbox"]);
}
