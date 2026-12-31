//! Kn-dev spec p11/02 R33: `servedColumns`, a `reference` filter and `emptyState`.

use serde_json::{Value, json};

use crate::models::entry_harness::{Server, http};
use crate::models::home_harness::{manifest, open_bare, server};

const KEY: &str = "kn.record-list";

fn definition(name: &str, fields: &Value) -> Value {
    json!({"data": {"type": "collection-definitions", "id": name, "attributes": {
        "name": name, "displayName": name, "displayField": "title", "fields": fields}}})
}

fn rows(some: bool) -> Value {
    let rows = if some {
        json!([
            {"type": "papers", "id": "r1", "attributes": {"title": "One", "audience": "all",
                "madeBy": "Ada", "openedAt": "2026-05-04T10:00:00Z"}},
            {"type": "papers", "id": "r2", "attributes": {"title": "Two", "audience": "new",
                "madeBy": null, "openedAt": null}}])
    } else {
        json!([])
    };
    json!({"data": rows, "meta": {"page": {"total": 2, "totalPages": 1, "number": 1, "size": 25}}})
}

fn answers(some: bool, folders: u16) -> Server {
    let text = json!([{"name": "title", "type": "STRING"}]);
    let papers = json!([{"name": "title", "type": "STRING"},
        {"name": "folder", "type": "LOOKUP", "reference": {"target": "folders", "kind": "LOOKUP"}}]);
    server(vec![
        (
            "GET /api/collection-definitions/papers",
            200,
            definition("papers", &papers),
        ),
        (
            "GET /api/collection-definitions/folders",
            200,
            definition("folders", &text),
        ),
        (
            "GET /api/field-types",
            200,
            json!({"data": [
                {"type": "field-types", "id": "STRING", "attributes": {"key": "STRING", "renderer": "text"}},
                {"type": "field-types", "id": "PICKLIST", "attributes": {"key": "PICKLIST", "renderer": "picklist"}},
                {"type": "field-types", "id": "DATETIME", "attributes": {"key": "DATETIME", "renderer": "datetime"}}],
                "links": {}}),
        ),
        (
            "GET /api/folders",
            folders,
            json!({"data": [
                {"type": "folders", "id": "f2", "attributes": {"title": "Sales"}},
                {"type": "folders", "id": "f1", "attributes": {"title": "money"}}]}),
        ),
        ("GET /api/papers", 200, rows(some)),
    ])
}

fn block() -> Value {
    json!({"type": KEY, "props": {"collection": "papers", "columns": ["title"],
        "routes": {"list": "core.app.list"},
        "servedColumns": [
            {"attribute": "madeBy", "label": "Owner"},
            {"attribute": "audience", "label": "Who", "type": "choice",
                "options": [{"value": "all", "label": "Everyone"}]},
            {"attribute": "openedAt", "label": "Last run", "type": "datetime"}],
        "filters": [{"control": "reference", "field": "folder", "op": "eq", "label": "Folder",
            "options": [{"value": "", "label": "All folders"}]}],
        "emptyState": {"title": "No papers yet", "hint": "Write one.",
            "hintPermission": "CREATE_PAPERS"}}})
}

#[test]
fn served_attributes_are_columns_in_words() {
    let page = open_bare(block(), answers(true, 200), manifest(&["core.app.list"]));
    let model = page.model(KEY);
    let columns: Vec<_> = model["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .map(|column| (column["label"].clone(), column["sortable"].clone()))
        .collect();
    assert_eq!(
        json!(columns),
        json!([
            ["title", true],
            ["Owner", false],
            ["Who", false],
            ["Last run", false]
        ])
    );
    let first = &model["rows"][0]["cells"];
    assert_eq!(first[1]["text"], "Ada");
    assert!(first[2].to_string().contains("Everyone"), "{first}");
    assert!(
        first[3]["text"]
            .as_str()
            .is_some_and(|t| t.contains("2026")),
        "{first}"
    );
    let second = &model["rows"][1]["cells"];
    assert_eq!(second[1]["empty"], true);
    // A value without words is shown as served.
    assert!(second[2].to_string().contains("new"), "{second}");
}

#[test]
fn a_reference_filter_offers_the_records_and_filters_by_id() {
    let mut page = open_bare(block(), answers(true, 200), manifest(&["core.app.list"]));
    let filter = &page.model(KEY)["filters"][0];
    assert_eq!(filter["control"], "select");
    assert_eq!(
        filter["options"],
        json!([{"value": "", "label": "All folders"}, {"value": "f1", "label": "money"},
            {"value": "f2", "label": "Sales"}])
    );
    page.effects.clear();
    page.event(KEY, "filter", json!({"field": "folder", "value": "f2"}));
    let read = http(&page.effects, "GET")
        .into_iter()
        .find(|effect| effect["path"] == "/api/papers")
        .expect("a read")["query"]
        .to_string();
    assert!(read.contains("\"filter[folder][eq]\",\"f2\""), "{read}");

    // A refused read of the folders leaves the filter's own option.
    let page = open_bare(block(), answers(true, 403), manifest(&["core.app.list"]));
    assert_eq!(
        page.model(KEY)["filters"][0]["options"],
        json!([{"value": "", "label": "All folders"}])
    );
}

#[test]
fn the_empty_state_says_its_own_words() {
    let page = open_bare(block(), answers(false, 200), manifest(&["core.app.list"]));
    let model = page.model(KEY);
    assert_eq!(model["emptyText"], "No papers yet");
    assert!(model.get("emptyHint").is_none(), "{model}");

    let mut held = manifest(&["core.app.list"]);
    held["principal"]["permissions"]["systemPermissions"]["CREATE_PAPERS"] = json!(true);
    let mut page = open_bare(block(), answers(false, 200), held);
    assert_eq!(page.model(KEY)["emptyHint"], "Write one.");
    // A filtered list is not an empty library.
    page.event(KEY, "filter", json!({"field": "folder", "value": "f2"}));
    let model = page.model(KEY);
    assert_ne!(model["emptyText"], "No papers yet");
    assert!(model.get("emptyHint").is_none());
}
