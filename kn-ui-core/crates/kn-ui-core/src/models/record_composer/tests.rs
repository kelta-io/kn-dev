//! Kn-dev spec p8/25 R23, R24.

use serde_json::{Value, json};

use crate::models::entry_harness::*;

const KEY: &str = "kn.record-composer";

fn page(composer: Value) -> Page {
    Page::open(server(composer, vec![entries_source()]), manifest())
}

fn doc(text: &str) -> Value {
    json!({"type": "doc", "version": 1, "children": [
        {"type": "paragraph", "children": [{"type": "text", "text": text}]}]})
}

#[test]
fn types_follow_enabled() {
    let shown = page(json!(["note", "task", "file"])).model(KEY);
    assert_eq!(shown["shown"], true, "{shown}");
    assert_eq!(shown["expanded"], false);
    assert_eq!(shown["type"], "note");
    assert_eq!(shown["types"].as_array().map(Vec::len), Some(2), "{shown}");
    assert!(shown["attach"].is_object());

    let task = page(json!(["task"])).model(KEY);
    assert_eq!(task["type"], "task");
    assert!(task["attach"].is_null());

    let files = page(json!(["file"])).model(KEY);
    assert_eq!(files["type"], Value::Null);
    assert!(files["attach"].is_object());

    // No `composer`: the default page places none (R24).
    assert!(page(json!([])).node(KEY).is_null());

    // No KN_FILES__USE: no attach control.
    let mut held = manifest();
    held["principal"]["permissions"]["systemPermissions"] = json!({});
    let page_without = Page::open(server(json!(["note", "file"]), vec![]), held);
    assert!(page_without.model(KEY)["attach"].is_null());

    // May not update the record: nothing to draw.
    let mut reader = manifest();
    reader["principal"]["permissions"]["objectPermissions"]["items"]["canEdit"] = json!(false);
    let read = Page::open(server(json!(["note"]), vec![]), reader);
    assert_eq!(read.model(KEY), json!({"shown": false}));

    // A read-only session never draws it.
    let read_only = Page::open_with(server(json!(["note"]), vec![]), manifest(), true);
    assert_eq!(read_only.model(KEY), json!({"shown": false}));
}

#[test]
fn task_needs_title() {
    let mut page = page(json!(["note", "task"]));
    page.event(KEY, "setType", json!({"type": "task"}));
    let model = page.model(KEY);
    let fields: Vec<&Value> = model["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|field| &field["field"])
        .collect();
    assert_eq!(fields, ["title", "assignee", "dueDate", "body"]);
    assert_eq!(model["canSubmit"], false);
    assert!(http(&page.event(KEY, "submit", json!({})), "POST").is_empty());

    page.event(
        KEY,
        "change",
        json!({"field": "title", "value": "Call them"}),
    );
    page.event(
        KEY,
        "change",
        json!({"field": "dueDate", "value": "2026-04-02"}),
    );
    page.event(KEY, "change", json!({"field": "assignee", "value": "u2"}));
    assert_eq!(page.model(KEY)["canSubmit"], true);
    let effects = page.event(KEY, "submit", json!({}));
    let post = http(&effects, "POST");
    assert_eq!(post.len(), 1, "{effects:?}");
    assert_eq!(post[0]["path"], "/api/record-entries");
    assert_eq!(
        post[0]["body"]["data"],
        json!({"type": "record-entries",
            "attributes": {"entryType": "task",                 "title": "Call them", "dueDate": "2026-04-02"},
            "relationships": {
                "record": {"data": {"type": "items", "id": "r1"}},
                "assignee": {"data": {"type": "users", "id": "u2"}}}})
    );
}

#[test]
fn submit_busy_ignores_double() {
    let mut page = page(json!(["note", "task"]));
    // A title typed for a task is not sent with a note.
    page.event(KEY, "setType", json!({"type": "task"}));
    page.event(KEY, "change", json!({"field": "title", "value": "Stray"}));
    page.event(KEY, "setType", json!({"type": "note"}));
    page.event(
        KEY,
        "change",
        json!({"field": "body", "value": doc("Spoke to them").to_string()}),
    );
    let effects = page.event(KEY, "submit", json!({}));
    let post = http(&effects, "POST")[0].clone();
    assert_eq!(
        post["body"]["data"]["attributes"],
        json!({"entryType": "note", "body": doc("Spoke to them")})
    );
    assert_eq!(page.model(KEY)["busy"], true);
    assert!(http(&page.event(KEY, "submit", json!({})), "POST").is_empty());

    // Success: the form clears and the timeline reads again (R26).
    let after = page.answer(
        &post["id"],
        201,
        json!({"data": {"type": "record-entries", "id": "e9"}}),
    );
    assert!(
        http(&after, "GET")
            .iter()
            .any(|read| read["path"] == "/api/record-entries"),
        "{after:?}"
    );
    let model = page.model(KEY);
    assert_eq!(model["busy"], false);
    assert_eq!(model["expanded"], false);
    assert_eq!(model["canSubmit"], false);
}

#[test]
fn failure_keeps_draft() {
    let mut page = page(json!(["task"]));
    page.event(KEY, "change", json!({"field": "title", "value": "Call"}));
    let effects = page.event(KEY, "submit", json!({}));
    let post = http(&effects, "POST")[0].clone();
    page.answer(
        &post["id"],
        400,
        json!({"errors": [
            {"code": "reference", "detail": "Not a user you may pick.",
             "source": {"pointer": "/data/relationships/assignee"}},
            {"code": "x", "detail": "Also this."}]}),
    );
    let model = page.model(KEY);
    assert_eq!(model["expanded"], true, "{model}");
    assert_eq!(model["failure"], "Also this.");
    let fields = model["fields"].as_array().expect("fields");
    assert_eq!(fields[0]["value"], "Call");
    assert_eq!(fields[1]["error"], "Not a user you may pick.");

    let effects = page.event(KEY, "submit", json!({}));
    let post = http(&effects, "POST")[0].clone();
    page.answer(
        &post["id"],
        422,
        json!({"errors": [{"code": "ENTRY_LIMIT_REACHED", "detail": "Too many."}]}),
    );
    assert_eq!(page.model(KEY)["failure"], "Too many.");

    page.event(KEY, "cancel", json!({}));
    let model = page.model(KEY);
    assert_eq!(model["expanded"], false);
    assert_eq!(model["failure"], Value::Null);
}

#[test]
fn attach_runs_upload_chain() {
    let mut page = page(json!(["note", "file"]));
    let effects = page.event(KEY, "attach", json!({}));
    let pick = effects
        .iter()
        .find(|effect| effect["kind"] == "files.pick")
        .expect("a pick")
        .clone();
    let effects = page.send(json!({"kind": "answer", "id": pick["id"], "result": {"files": [
        {"file": "f1", "name": "a.txt", "size": 3, "type": "text/plain", "sha256": "a".repeat(64)}]}}));
    let create = http(&effects, "POST")[0].clone();
    assert_eq!(create["path"], "/modules/kn-files/attachments");
    assert_eq!(create["body"]["data"]["type"], "attachments");
    assert_eq!(create["body"]["data"]["attributes"]["collection"], "items");
    assert_eq!(create["body"]["data"]["attributes"]["record"], "r1");
    assert_eq!(page.model(KEY)["attach"]["busy"], true);
    // A second press while one runs asks for no file.
    assert!(
        page.event(KEY, "attach", json!({}))
            .iter()
            .all(|e| e["kind"] != "files.pick")
    );

    let effects = page.answer(
        &create["id"],
        201,
        json!({"data": {"type": "attachments", "id": "a1"}, "meta": {"upload": {
            "url": "https://files.example.com/k?sig=1", "method": "PUT", "headers": {}}}}),
    );
    let upload = effects
        .iter()
        .find(|e| e["kind"] == "upload")
        .expect("upload")
        .clone();
    let effects = page.send(json!({"kind": "answer", "id": upload["id"],
        "result": {"status": 200, "headers": {}}}));
    let complete = http(&effects, "POST")[0].clone();
    assert_eq!(
        complete["path"],
        "/modules/kn-files/attachments/a1/completions"
    );
    let after = page.answer(
        &complete["id"],
        200,
        json!({"data": {"type": "attachments", "id": "a1"}}),
    );
    assert!(
        http(&after, "GET")
            .iter()
            .any(|read| read["path"] == "/api/record-entries"),
        "{after:?}"
    );
    let attach = page.model(KEY)["attach"].clone();
    assert_eq!(attach["busy"], false);
    assert_eq!(attach["done"]["name"], "a.txt");
}
