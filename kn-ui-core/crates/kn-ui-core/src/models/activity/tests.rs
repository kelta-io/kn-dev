//! Kn-dev spec p8/25 R20–R22, R26.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::models::entry_harness::*;
use crate::models::tests::vectors;

const KEY: &str = "kn.timeline";

fn entries(page: &Page) -> Vec<Value> {
    page.model(KEY)["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn keys(page: &Page) -> Vec<String> {
    entries(page)
        .iter()
        .map(|entry| entry["key"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn with_entries(rows: Vec<Value>, composer: Value) -> Server {
    let mut server = server(composer, vec![entries_source()]);
    server.insert("GET /api/record-entries".to_owned(), list(rows, None));
    server
}

fn plain_source(name: &str, path: &str) -> Value {
    json!({"type": "activity-sources", "id": name, "attributes": {
        "name": name, "order": 50, "kind": "entries", "path": path,
        "timeField": "createdAt", "titleField": "subject"}})
}

fn mail(id: &str, created: &str) -> Value {
    json!({"type": "mails", "id": id, "attributes": {"createdAt": created, "subject": id}})
}

fn minute(minute: u64) -> String {
    format!("2026-01-01T00:{minute:02}:00Z")
}

#[test]
fn merge_low_water_mark() {
    for case in vectors("activity/merge.json") {
        let sources: Vec<Value> = case["sources"].as_array().cloned().unwrap_or_default();
        let mut list_rows = Vec::new();
        for source in &sources {
            let mut row = plain_source(
                source["name"].as_str().expect("name"),
                &format!("/api/{}", source["name"].as_str().expect("name")),
            );
            row["attributes"]["order"] = source["order"].clone();
            list_rows.push(row);
        }
        let mut server = server(json!([]), list_rows);
        for source in &sources {
            let name = source["name"].as_str().expect("name");
            let rows = source["minutes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, at)| {
                    let time = at.as_u64().map(minute);
                    json!({"id": format!("{index}"), "attributes": {"createdAt": time}})
                })
                .collect();
            let next = (source["more"] == true).then(|| format!("/acme/api/{name}?page[after]=x"));
            server.insert(format!("GET /api/{name}"), list(rows, next.as_deref()));
        }
        // Untracked stamps are dated after the vectors' year; hide the record's.
        server.insert(
            "GET /api/items/r1".to_owned(),
            (
                200,
                json!({"data": {"type": "items", "id": "r1", "attributes": {}}}),
            ),
        );
        let mut page = Page::open(server, manifest());
        open_accordion(&mut page);
        let got: Vec<Value> = entries(&page)
            .iter()
            .map(|entry| {
                let at = entry["time"].as_str().unwrap_or_default();
                json!([entry["source"], at[14..16].parse::<u64>().expect("minute")])
            })
            .collect();
        assert_eq!(
            Value::Array(got),
            case["expect"]["entries"],
            "{}",
            case["name"]
        );
        assert_eq!(
            page.model(KEY)["more"],
            !case["expect"]["holder"].is_null(),
            "{}",
            case["name"]
        );
        // `more` reads the holder on.
        if let Some(holder) = case["expect"]["holder"].as_str() {
            let effects = page.event(KEY, "more", json!({}));
            let read = http(&effects, "GET");
            assert_eq!(read.len(), 1, "{}", case["name"]);
            assert_eq!(read[0]["path"], format!("/api/{holder}"));
        }
    }
}

/// With no `composer` the timeline sits in the side column's collapsed Activity.
fn open_accordion(page: &mut Page) {
    if page.node(KEY).is_null() {
        page.event("kn.accordion-item", "toggle", json!({}));
    }
    assert!(!page.node(KEY).is_null(), "no timeline");
}

#[test]
fn source_failure_names_and_retries() {
    let mut server = server(
        json!(["note"]),
        vec![
            entries_source(),
            plain_source("email-messages", "/api/mails"),
        ],
    );
    server.insert(
        "GET /api/record-entries".to_owned(),
        list(vec![note("e1", "2026-03-30T10:00:00Z", "u2")], None),
    );
    server.insert("GET /api/mails".to_owned(), (503, json!({})));
    let mut page = Page::open(server, manifest());
    let model = page.model(KEY);
    assert_eq!(model["failures"][0]["source"], "email-messages", "{model}");
    assert_eq!(model["data"], "ready");
    assert!(keys(&page).contains(&"record-entries:e1".to_owned()));
    page.server.insert(
        "GET /api/mails".to_owned(),
        list(vec![mail("m1", "2026-03-31T10:00:00Z")], None),
    );
    let effects = page.event(KEY, "retry", json!({"source": "email-messages"}));
    assert_eq!(http(&effects, "GET")[0]["path"], "/api/mails");
    assert_eq!(page.model(KEY)["failures"], json!([]));
    assert_eq!(keys(&page)[0], "email-messages:m1");
}

#[test]
fn silent_403() {
    for status in [401, 403, 404, 424] {
        if status == 401 {
            continue; // A 401 signs the session out (R20 leaves that to the core).
        }
        let mut server = server(
            json!(["note"]),
            vec![plain_source("email-messages", "/api/mails")],
        );
        server.insert("GET /api/mails".to_owned(), (status, json!({})));
        let page = Page::open(server, manifest());
        let model = page.model(KEY);
        assert_eq!(model["failures"], json!([]), "{status}");
        assert_eq!(model["listFailed"], Value::Null);
    }
}

#[test]
fn gated_source_is_not_asked() {
    let server = server(
        json!(["note"]),
        vec![plain_source(
            "file-attachments",
            "/modules/kn-files/attachments",
        )],
    );
    let mut held = manifest();
    held["principal"]["permissions"]["systemPermissions"] = json!({});
    let page = Page::open(server, held);
    assert!(
        page.effects
            .iter()
            .all(|effect| effect["path"] != "/modules/kn-files/attachments")
    );
}

#[test]
fn note_entry() {
    let mut row = note("e1", "2026-03-30T10:00:00Z", "u1");
    row["attributes"]["editedAt"] = json!("2026-03-30T11:00:00Z");
    let page = Page::open(with_entries(vec![row], json!(["note"])), manifest());
    let entry = entries(&page).remove(0);
    assert_eq!(entry["kind"], "note");
    assert_eq!(entry["actor"], "Ada One");
    assert_eq!(entry["note"]["body"]["type"], "doc");
    assert_eq!(entry["note"]["editedText"], "blocks.activity.edited");
    assert_eq!(entry["note"]["task"], Value::Null);
    // The untracked record's stamp is on the timeline too.
    assert!(keys(&page).contains(&"stamp:created".to_owned()));
}

#[test]
fn task_entry_overdue() {
    let rows = vec![
        task("t2", "2026-03-30T10:00:00Z", "2026-03-30", "u1"),
        task("t1", "2026-03-29T10:00:00Z", "2026-03-31", "u2"),
    ];
    let page = Page::open(with_entries(rows, json!(["task"])), manifest());
    let shown = entries(&page);
    assert_eq!(shown[0]["kind"], "task");
    assert_eq!(shown[0]["title"], "Task t2");
    assert_eq!(shown[0]["actor"], "two@example.com");
    assert_eq!(shown[0]["note"]["task"]["overdue"], true);
    assert_eq!(shown[0]["note"]["task"]["assignee"], "Ada One");
    // Due today is not overdue.
    assert_eq!(shown[1]["note"]["task"]["overdue"], false);
}

#[test]
fn actions_follow_gates() {
    let rows = || {
        vec![
            note("mine", "2026-03-30T10:00:00Z", "u1"),
            note("theirs", "2026-03-29T10:00:00Z", "u2"),
            task("assigned", "2026-03-28T10:00:00Z", "2026-04-01", "u1"),
        ]
    };
    let actions = |manifest: Value, read_only: bool| -> Vec<Value> {
        let page = Page::open_with(with_entries(rows(), json!(["note"])), manifest, read_only);
        entries(&page)
            .iter()
            .filter(|entry| !entry["note"].is_null())
            .map(|entry| {
                let actions = &entry["note"]["actions"];
                json!([
                    !actions["edit"].is_null(),
                    !actions["remove"].is_null(),
                    !actions["toggleDone"].is_null()
                ])
            })
            .collect()
    };
    assert_eq!(
        actions(manifest(), false),
        [
            json!([true, true, false]),
            json!([false, false, false]),
            json!([false, false, true])
        ]
    );
    let mut reader = manifest();
    reader["principal"]["permissions"]["objectPermissions"]["items"]["canEdit"] = json!(false);
    // The assignee completes without edit access; the author may not edit.
    assert_eq!(
        actions(reader, false),
        [
            json!([false, false, false]),
            json!([false, false, false]),
            json!([false, false, true])
        ]
    );
    let mut manager = manifest();
    manager["principal"]["permissions"]["systemPermissions"]["MANAGE_RECORD_ENTRIES"] = json!(true);
    assert_eq!(
        actions(manager.clone(), false),
        [
            json!([true, true, false]),
            json!([true, true, false]),
            json!([true, true, true])
        ]
    );
    assert!(
        actions(manager, true)
            .iter()
            .all(|flags| *flags == json!([false, false, false]))
    );
}

#[test]
fn toggle_remove_and_edit_write_and_reread() {
    let rows = vec![
        note("e1", "2026-03-30T10:00:00Z", "u1"),
        task("t1", "2026-03-29T10:00:00Z", "2026-04-01", "u1"),
    ];
    let mut page = Page::open(with_entries(rows, json!(["note", "task"])), manifest());
    let effects = page.event(KEY, "toggleDone", json!({"key": "record-entries:t1"}));
    let patch = http(&effects, "PATCH")[0].clone();
    assert_eq!(patch["path"], "/api/record-entries/t1");
    assert_eq!(
        patch["body"]["data"]["attributes"],
        json!({"status": "done"})
    );
    let after = page.answer(
        &patch["id"],
        200,
        json!({"data": {"type": "record-entries", "id": "t1"}}),
    );
    assert!(
        http(&after, "GET")
            .iter()
            .any(|read| read["path"] == "/api/record-entries")
    );

    page.event(KEY, "edit", json!({"key": "record-entries:e1"}));
    let entry = entries(&page).remove(0);
    assert_eq!(
        entry["note"]["editing"]["fields"][0]["field"], "body",
        "{entry}"
    );
    // Saving with no change sends nothing.
    assert!(
        page.event(KEY, "save", json!({}))
            .iter()
            .all(|e| e["kind"] != "http")
    );
    page.event(KEY, "edit", json!({"key": "record-entries:e1"}));
    page.event(
        KEY,
        "change",
        json!({"field": "body", "value": "<p>New</p>"}),
    );
    let effects = page.event(KEY, "save", json!({}));
    let patch = http(&effects, "PATCH")[0].clone();
    assert_eq!(patch["body"]["data"]["attributes"]["body"]["type"], "doc");
    page.answer(
        &patch["id"],
        200,
        json!({"data": {"type": "record-entries", "id": "e1"}}),
    );
    assert_eq!(entries(&page)[0]["note"]["editing"], Value::Null);

    // Remove asks first.
    assert!(
        page.event(KEY, "remove", json!({"key": "record-entries:e1"}))
            .is_empty()
    );
    assert!(entries(&page)[0]["note"]["confirm"].is_object());
    let effects = page.event(KEY, "confirmRemove", json!({"key": "record-entries:e1"}));
    assert_eq!(
        http(&effects, "DELETE")[0]["path"],
        "/api/record-entries/e1"
    );
}

#[test]
fn pages_follow_links_next_and_refresh_as_many() {
    let mut server = server(json!(["note"]), vec![entries_source()]);
    server.insert(
        "GET /api/record-entries".to_owned(),
        list(
            vec![note("e2", "2026-03-30T10:00:00Z", "u1")],
            Some("/acme/api/record-entries?page%5Bafter%5D=e2"),
        ),
    );
    let mut page = Page::open(server, manifest());
    // The stamp is older than the mark, so it waits.
    assert_eq!(keys(&page), ["record-entries:e2"]);
    page.server.insert(
        "GET /api/record-entries".to_owned(),
        list(vec![note("e1", "2026-03-29T10:00:00Z", "u1")], None),
    );
    let effects = page.event(KEY, "more", json!({}));
    assert_eq!(
        http(&effects, "GET")[0]["query"],
        json!([["page[after]", "e2"]])
    );
    assert_eq!(keys(&page).len(), 3);
}

#[test]
fn a_next_link_elsewhere_is_not_followed() {
    let mut server = server(json!(["note"]), vec![entries_source()]);
    server.insert(
        "GET /api/record-entries".to_owned(),
        list(
            vec![note("e2", "2026-03-30T10:00:00Z", "u1")],
            Some("/acme/api/users?page%5Bafter%5D=e2"),
        ),
    );
    let page = Page::open(server, manifest());
    assert_eq!(page.model(KEY)["more"], false);
}

/// `ui/activity-gates.json` is the contract's (`KN_WRITE_ACTIVITY_GATES=1` writes it).
#[test]
fn activity_gates_are_the_contracts() {
    let root = format!("{}/../../../kn-protocol", env!("CARGO_MANIFEST_DIR"));
    let surface: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{root}/generated/agent-surface.json")).expect("surface"),
    )
    .expect("json");
    let mut gates = BTreeMap::new();
    for operation in surface["operations"].as_array().expect("operations") {
        let Some(gate) = operation["gate"]["system"].as_str() else {
            continue;
        };
        if operation["method"] != "GET" {
            continue;
        }
        let area = operation["area"].as_str().unwrap_or_default();
        let path = operation["path"].as_str().unwrap_or_default();
        let path = if area.starts_with("modules/") {
            format!("/{area}{path}")
        } else {
            path.to_owned()
        };
        gates.insert(shape(&path), gate.to_owned());
    }
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&gates).expect("serializes")
    );
    let file = format!("{root}/ui/activity-gates.json");
    if std::env::var_os("KN_WRITE_ACTIVITY_GATES").is_some() {
        std::fs::write(&file, &text).expect("written");
    }
    let held: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("gates")).expect("json");
    assert_eq!(held, gates, "stale: run with KN_WRITE_ACTIVITY_GATES=1");
}
