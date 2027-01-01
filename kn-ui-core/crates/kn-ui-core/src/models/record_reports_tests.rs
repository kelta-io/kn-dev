//! The reports about a record (kn-dev spec p11/07 R6 to R8, K2).

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server, definition, http, server as record_server};
use crate::models::report_harness::{catalog, context, manifest as report_manifest};
use crate::models::report_page::tests::record_in;

const LIST: &str = "GET /api/reports";

fn manifest() -> Value {
    let mut manifest = report_manifest();
    manifest["principal"]["permissions"]["objectPermissions"] =
        json!({"items": {"canRead": true, "canCreate": true, "canEdit": true}});
    manifest
}

fn row(id: &str, title: &str, more: Value) -> Value {
    let mut attributes = json!({"name": id, "displayName": title, "visibility": "private",
        "ownerName": "Ada", "lastRunAt": null, "forParameter": "item"});
    for (name, value) in more.as_object().expect("an object") {
        attributes[name] = value.clone();
    }
    json!({"type": "reports", "id": id, "attributes": attributes})
}

fn list(rows: Vec<Value>) -> (u16, Value) {
    (200, json!({"data": rows}))
}

fn two() -> (u16, Value) {
    list(vec![
        row("a", "Aging", json!({})),
        row(
            "b",
            "Bookings",
            json!({"visibility": "workspace", "ownerName": null}),
        ),
    ])
}

/// A record page's server, its history tracked, without the list.
fn server() -> Server {
    let mut server = record_server(json!([]), Vec::new());
    let mut items = definition(json!([]));
    items["data"]["attributes"]["trackHistory"] = json!(true);
    if let Some(fields) = items["data"]["attributes"]["fields"].as_array_mut() {
        fields.push(json!({"name": "updatedAt", "type": "DATETIME"}));
    }
    server.insert(
        "GET /api/collection-definitions/items".to_owned(),
        (200, items),
    );
    server.insert(
        "GET /api/report-options".to_owned(),
        (
            200,
            json!({"data": {"type": "report-options", "id": "me", "attributes": {"ask": true}}}),
        ),
    );
    server
}

fn with(answer: (u16, Value)) -> Server {
    let mut server = server();
    server.insert(LIST.to_owned(), answer);
    server
}

fn input() -> Value {
    json!({"kind": "open", "sizeClass": "regular", "target": {"recordPage": {"collection": "items"},
        "params": {"collection": "items", "id": "r1"}}})
}

fn open(server: Server, input: Value) -> Page {
    let mut page = Page {
        core: UiCore::new(&catalog(), manifest(), context()),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(input);
    page
}

fn tabs(page: &Page) -> Vec<String> {
    page.model("kn.record-detail")["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|group| group["name"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn asked(effects: &[Value]) -> Vec<Value> {
    http(effects, "GET")
        .into_iter()
        .filter(|effect| effect["path"] == "/api/reports")
        .cloned()
        .collect()
}

/// R3: a tab of a record page that holds only a report the reader may not open is not there.
#[test]
fn a_section_of_a_hidden_report_goes_too() {
    let tab = |id: &str, report: &str| {
        json!({"id": id, "kind": "component", "type": "kn.record-section", "componentVersion": "1.0.0",
            "props": {"title": id}, "events": {}, "slots": {"children": [
                {"id": format!("{id}-report"), "kind": "component", "type": "kn.report",
                    "componentVersion": "1.0.0", "props": {"report": report}, "slots": {}, "events": {}}]}})
    };
    let (_, body) = list(vec![row("s", "Sales", json!({"name": "sales"}))]);
    let page = open(
        with((200, body)),
        json!({"kind": "open", "sizeClass": "regular", "target": {
            "definition": {"schemaVersion": 1, "sources": {}, "state": {}, "actions": {}, "nodes": [
                {"id": "detail", "kind": "component", "type": "kn.record-detail", "componentVersion": "1.0.0",
                    "props": {"collection": "items", "id": "r1"}, "events": {},
                    "slots": {"tabs": [tab("open", "sales"), tab("closed", "secret")]}}]},
            "name": "x.record", "area": "app", "params": {"collection": "items", "id": "r1"}}}),
    );
    assert_eq!(tabs(&page), ["details", "open", "history"]);
}

#[test]
fn arrives_last() {
    let mut page = open(server(), input());
    let paths: Vec<&str> = http(&page.effects, "GET")
        .iter()
        .map(|effect| effect["path"].as_str().unwrap_or_default())
        .collect();
    let at = |path: &str| paths.iter().position(|each| *each == path);
    assert!(at("/api/items/r1") < at("/api/reports"), "{paths:?}");
    assert_eq!(at("/api/report-options"), None);
    let asked = asked(&page.effects);
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0]["query"]
            .as_array()
            .expect("query")
            .contains(&json!(["filter[forCollection]", "items"]))
    );
    assert_eq!(tabs(&page), ["details", "history"]);

    let (status, body) = two();
    page.answer(&asked[0]["id"], status, body);
    assert_eq!(tabs(&page), ["details", "history", "reports"]);
    let detail = page.model("kn.record-detail");
    assert_eq!(detail["tab"], "details");
    assert_eq!(detail["groups"][2]["label"], "Reports");

    // The first workspace report, with its inputs; the other opens on its own page.
    let model = page.model(super::KEY);
    assert_eq!(model["title"], "Bookings");
    assert_eq!(
        model["target"]["reportPage"]["embed"],
        json!({"id": "b", "parameters": {"item": "r1"}, "maxAgeSeconds": 900, "inputs": true})
    );
    assert_eq!(model["moreTitle"], "More for this Items");
    assert_eq!(
        model["more"],
        json!([{"key": "a", "label": "Aging", "owner": "Ada", "link": {"route": "core.app.report",
            "params": {"id": "a"}, "query": {"p.item": "r1"}}}])
    );
}

#[test]
fn the_one_run_last_is_drawn() {
    let page = open(
        with(list(vec![
            row("a", "Aging", json!({"lastRunAt": "2026-03-01T08:00:00Z"})),
            row("b", "Bookings", json!({"visibility": "workspace"})),
            row("c", "Calls", json!({"lastRunAt": "2026-03-02T08:00:00.5Z"})),
            row("d", "Deals", json!({"forParameter": null})),
        ])),
        input(),
    );
    let model = page.model(super::KEY);
    assert_eq!(model["title"], "Calls");
    assert_eq!(model["more"].as_array().map(Vec::len), Some(2));
}

#[test]
fn ask_sends_the_collection_and_not_the_record() {
    let mut page = open(with(two()), input());
    assert_eq!(page.model(super::KEY)["ask"], Value::Null);
    let effects = page.event(super::KEY, "open", json!({}));
    assert_eq!(http(&effects, "GET").len(), 1);
    assert!(page.event(super::KEY, "open", json!({})).is_empty());
    assert_eq!(
        page.model(super::KEY)["ask"]["label"],
        "Ask about this Items"
    );
    page.event(super::KEY, "question", json!({"value": "What is late?"}));
    let effects = page.event(super::KEY, "ask", json!({}));
    let sent = http(&effects, "POST");
    assert_eq!(sent[0]["path"], "/api/report-drafts");
    assert_eq!(
        sent[0]["body"]["data"]["attributes"]["about"],
        json!({"collection": "items"})
    );
    assert!(!sent[0]["body"].to_string().contains("r1"));
}

#[test]
fn tab_in_the_address_waits() {
    let mut page = open(server(), input());
    page.event("kn.record-detail", "tab", json!({"name": "reports"}));
    assert_eq!(page.model("kn.record-detail")["tab"], "details");
    let asked = asked(&page.effects);
    let (status, body) = two();
    page.answer(&asked[0]["id"], status, body);
    assert_eq!(page.model("kn.record-detail")["tab"], "reports");
}

#[test]
fn hidden_without_reports() {
    for answer in [
        list(Vec::new()),
        (500, json!({})),
        (403, json!({})),
        list(vec![row("d", "Deals", json!({"forParameter": null}))]),
    ] {
        let page = open(with(answer), input());
        assert_eq!(tabs(&page), ["details", "history"]);
        assert_eq!(page.model(super::KEY)["status"], "hidden");
    }
}

#[test]
fn a_list_is_kept_for_five_minutes() {
    let mut page = open(with(two()), input());
    assert!(asked(&page.send(input())).is_empty());
    // Opening a report's own page drops it.
    page.send(json!({"kind": "open", "target": {"reportPage": {"id": "a"}}}));
    assert_eq!(asked(&page.send(input())).len(), 1);

    let later = |page: &mut Page, now: &str| {
        let output = page.core.handle(&input(), Some(now)).to_json();
        let mut asks = 0;
        let mut queue = output["effects"].as_array().cloned().unwrap_or_default();
        while let Some(effect) = queue.pop() {
            asks += usize::from(effect["path"] == "/api/reports");
            let route = format!("GET {}", effect["path"].as_str().unwrap_or_default());
            if let Some((status, body)) = page.server.get(&route) {
                let answer = json!({"kind": "answer", "id": effect["id"],
                    "result": {"status": status, "body": body, "headers": {}}});
                let output = page.core.handle(&answer, Some(now)).to_json();
                queue.extend(output["effects"].as_array().cloned().unwrap_or_default());
            }
        }
        asks
    };
    assert_eq!(later(&mut page, "2026-03-31T12:04:59Z"), 0);
    assert_eq!(later(&mut page, "2026-03-31T12:05:00Z"), 1);

    // A failed read is not kept.
    let mut page = open(with((500, json!({}))), input());
    assert_eq!(asked(&page.send(input())).len(), 1);
}

#[test]
fn not_for_a_preview_a_read_only_page_or_a_system_collection() {
    for name in ["preview", "readOnly"] {
        let mut input = input();
        input[name] = json!(true);
        let page = open(with(two()), input);
        assert!(asked(&page.effects).is_empty(), "{name}");
        assert!(!tabs(&page).contains(&"reports".to_owned()), "{name}");
    }
    let mut server = with(two());
    let mut items = definition(json!([]));
    items["data"]["attributes"]["systemCollection"] = json!(true);
    server.insert(
        "GET /api/collection-definitions/items".to_owned(),
        (200, items),
    );
    let page = open(server, input());
    assert!(asked(&page.effects).is_empty());
    assert!(page.node(super::KEY).is_null());
}

/// Writes the fixture's inputs; see `report_page_tests.rs`.
#[test]
fn record_report_fixtures() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut page = open(with(two()), input());
    page.event(super::KEY, "open", json!({}));
    page.event(
        super::KEY,
        "question",
        json!({"value": "How many were late?"}),
    );
    record_in(
        "kn.record-reports",
        "The reports about a record (kn-dev spec p11/07 R6 to R8): the last tab, there once the answer is; the first report with its inputs, the others as links, and the question.",
        &page,
        (manifest(), context()),
    );
}
