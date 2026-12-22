//! Kn-dev spec p8/27 R3: a `kn.record-list` with `limit`.

use serde_json::{Value, json};

use crate::models::entry_harness::http;
use crate::models::home_harness::{drawn, manifest, open, open_bare, server};

const KEY: &str = "kn.record-list";

fn field_types() -> Value {
    json!({"data": [{"type": "field-types", "id": "STRING", "attributes": {"key": "STRING", "renderer": "text"}}],
        "links": {}})
}

fn definition() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "items", "attributes": {
        "name": "items", "displayName": "Items", "displayField": "title",
        "fields": [{"name": "title", "type": "STRING"}]}}})
}

fn rows() -> Value {
    json!({"data": [
        {"type": "items", "id": "r1", "attributes": {"title": "One"}},
        {"type": "items", "id": "r2", "attributes": {"title": "Two"}}],
        "meta": {"page": {"total": 9, "totalPages": 5}}, "links": {"next": "/acme/api/items?page%5Bnumber%5D=2"}})
}

fn block(limit: Option<u64>) -> Value {
    let mut props = json!({"collection": "items", "columns": ["title"],
        "routes": {"list": "core.app.list", "new": "core.app.new"}});
    if let Some(limit) = limit {
        props["limit"] = json!(limit);
    }
    json!({"type": KEY, "props": props})
}

fn answers(rows_status: u16, definition_status: u16) -> crate::models::entry_harness::Server {
    server(vec![
        (
            "GET /api/collection-definitions/items",
            definition_status,
            definition(),
        ),
        ("GET /api/field-types", 200, field_types()),
        (
            "GET /api/items",
            rows_status,
            if rows_status == 200 {
                rows()
            } else {
                json!({"errors": [{"status": rows_status.to_string()}]})
            },
        ),
    ])
}

#[test]
fn limit_draws_no_toolbar_and_view_all() {
    let page = open_bare(
        block(Some(2)),
        answers(200, 200),
        manifest(&["core.app.list", "core.app.new"]),
    );
    let read = http(&page.effects, "GET")
        .into_iter()
        .find(|effect| effect["path"] == "/api/items")
        .expect("the rows' read")["query"]
        .to_string();
    assert!(read.contains("\"page[size]\",\"2\""), "{read}");
    let model = page.model(KEY);
    assert_eq!(model["status"], "ready", "{model}");
    assert_eq!(model["limit"], 2);
    assert_eq!(model["viewAll"]["link"]["route"], "core.app.list");
    assert_eq!(model["viewAll"]["link"]["params"]["collection"], "items");
    assert!(model["search"].is_null());
    assert_eq!(model["filters"], json!([]));
    assert!(model["create"].is_null());
    assert!(model.get("favorite").is_none());
    assert!(model.get("pagination").is_none());
    assert!(model.get("selection").is_none());
    assert_eq!(model["rows"].as_array().map(Vec::len), Some(2));

    // Without `limit`, nothing of this applies.
    let plain = open_bare(
        block(None),
        answers(200, 200),
        manifest(&["core.app.list", "core.app.new"]),
    );
    let model = plain.model(KEY);
    assert!(model.get("limit").is_none() && model.get("viewAll").is_none());
    assert!(model["pagination"].is_object());
}

#[test]
fn limit_is_quiet_on_403() {
    for (rows, definition) in [(403, 200), (404, 200), (200, 403), (200, 404)] {
        let bare = open_bare(block(Some(5)), answers(rows, definition), manifest(&[]));
        assert_eq!(bare.model(KEY)["status"], "hidden", "{rows} {definition}");
        let sectioned = open(block(Some(5)), answers(rows, definition), manifest(&[]));
        assert!(!drawn(&sectioned, "kn.section"), "{rows} {definition}");
    }
    // A list without `limit` still shows its error, and so does another failure.
    let plain = open_bare(block(None), answers(403, 200), manifest(&[]));
    assert_eq!(plain.model(KEY)["list"]["status"], "error");
    let failed = open_bare(block(Some(5)), answers(500, 200), manifest(&[]));
    assert_eq!(failed.model(KEY)["list"]["status"], "error");
}
