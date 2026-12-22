//! Kn-dev spec p8/27 R30: `kn.inbox`.

use serde_json::{Value, json};

use crate::models::entry_harness::http;
use crate::models::home_harness::{drawn, manifest, open, open_bare, server};

const KEY: &str = "kn.inbox";

fn row(id: &str, created: &str, read: Value, route: Value) -> Value {
    json!({"type": "notifications", "id": id, "attributes": {
        "title": format!("Title {id}"), "body": "Body", "createdAt": created, "readAt": read,
        "archivedAt": null, "route": route, "params": {"id": "r1"}}})
}

fn rows() -> Value {
    json!({"data": [
        row("n2", "2026-03-31T10:00:00Z", Value::Null, json!("core.app.record")),
        row("n1", "2026-03-30T10:00:00Z", Value::Null, Value::Null),
        row("n0", "2026-03-29T10:00:00Z", json!("2026-03-29T11:00:00Z"), json!("gone.route")),
    ], "links": {"next": null}})
}

fn block(props: Value) -> Value {
    json!({"type": KEY, "props": props})
}

#[test]
fn opening_the_page_marks_nothing_read() {
    let page = open(
        block(json!({})),
        server(vec![("GET /api/notifications", 200, rows())]),
        manifest(&["core.app.record", "core.app.inbox"]),
    );
    assert!(http(&page.effects, "PATCH").is_empty());
    assert!(http(&page.effects, "POST").is_empty());
    let model = page.model(KEY);
    assert_eq!(model["status"], "ready", "{model}");
    let items = model["items"].as_array().expect("items");
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["unread"], true);
    assert_eq!(items[2]["unread"], false);
    assert_eq!(items[0]["opens"], true);
    // A route the manifest does not list does not open.
    assert_eq!(items[2]["opens"], false);
    assert!(model["markAll"].is_object());
    assert!(model["viewAll"].is_null() && model["more"].is_null());
}

#[test]
fn open_marks_read_then_navigates_to_a_listed_route() {
    let mut page = open(
        block(json!({})),
        server(vec![
            ("GET /api/notifications", 200, rows()),
            (
                "PATCH /api/notifications/n2",
                200,
                json!({"data": row("n2", "2026-03-31T10:00:00Z", json!("2026-03-31T12:00:00Z"), Value::Null)}),
            ),
        ]),
        manifest(&["core.app.record"]),
    );
    let effects = page.event(KEY, "open", json!({"key": "n2"}));
    let patches = http(&effects, "PATCH");
    assert_eq!(patches.len(), 1, "{effects:?}");
    assert_eq!(
        patches[0]["body"]["data"]["attributes"]["readAt"],
        "2026-03-31T12:00:00Z"
    );
    let navigates: Vec<&Value> = effects.iter().filter(|e| e["kind"] == "navigate").collect();
    assert_eq!(navigates.len(), 1, "{effects:?}");
    assert_eq!(navigates[0]["route"], "core.app.record");
    assert_eq!(navigates[0]["params"]["id"], "r1");
    assert_eq!(page.model(KEY)["items"][0]["unread"], false);

    // A read row is not written again, and one without a route only stays.
    let again = page.event(KEY, "open", json!({"key": "n1"}));
    assert_eq!(http(&again, "PATCH").len(), 1);
    assert!(again.iter().all(|effect| effect["kind"] != "navigate"));
}

#[test]
fn mark_all_sends_the_newest_created_at_once() {
    let mut page = open(
        block(json!({})),
        server(vec![
            ("GET /api/notifications", 200, rows()),
            (
                "POST /api/notify/inbox-reads",
                201,
                json!({"data": {"type": "inbox-reads", "id": "i1", "attributes": {"updated": 2}}, "meta": {"updated": 2}}),
            ),
        ]),
        manifest(&[]),
    );
    let effects = page.event(KEY, "markAll", json!({}));
    let posts = http(&effects, "POST");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["path"], "/api/notify/inbox-reads");
    assert_eq!(
        posts[0]["body"]["data"]["attributes"]["before"],
        "2026-03-31T10:00:00Z"
    );
    let model = page.model(KEY);
    assert!(
        model["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|item| item["unread"] == false)
    );
    assert!(model["markAll"].is_null(), "nothing unread: hidden");
}

#[test]
fn mark_all_is_hidden_after_a_404() {
    let mut page = open(
        block(json!({})),
        server(vec![
            ("GET /api/notifications", 200, rows()),
            (
                "POST /api/notify/inbox-reads",
                404,
                json!({"errors": [{"status": "404"}]}),
            ),
        ]),
        manifest(&[]),
    );
    page.event(KEY, "markAll", json!({}));
    assert!(page.model(KEY)["markAll"].is_null());
}

#[test]
fn limit_reads_a_page_of_that_size_and_links_to_the_inbox() {
    let page = open(
        block(json!({"limit": 5, "unreadOnly": true})),
        server(vec![("GET /api/notifications", 200, rows())]),
        manifest(&["core.app.inbox"]),
    );
    let reads = http(&page.effects, "GET");
    let query = reads
        .iter()
        .find(|effect| effect["path"] == "/api/notifications")
        .expect("the read")["query"]
        .to_string();
    assert!(query.contains("\"page[size]\",\"5\""), "{query}");
    assert!(query.contains("filter[readAt][isnull]"), "{query}");
    assert!(query.contains("filter[archivedAt][isnull]"), "{query}");
    let model = page.model(KEY);
    assert_eq!(model["viewAll"]["link"]["route"], "core.app.inbox");
    assert!(model["more"].is_null());
}

#[test]
fn show_more_follows_links_next() {
    let mut first = rows();
    first["links"]["next"] = json!("/acme/api/notifications?page%5Bnumber%5D=2");
    let mut page = open(
        block(json!({})),
        server(vec![("GET /api/notifications", 200, first)]),
        manifest(&[]),
    );
    assert!(page.model(KEY)["more"].is_object());
    let effects = page.event(KEY, "more", json!({}));
    let reads = http(&effects, "GET");
    assert_eq!(reads.len(), 1, "{effects:?}");
    assert!(
        reads[0]["query"].to_string().contains("page[number]"),
        "{effects:?}"
    );
}

#[test]
fn a_403_or_404_draws_nothing_and_the_section_goes_too() {
    for status in [403, 404] {
        let errors = json!({"errors": [{"status": status.to_string()}]});
        let bare = open_bare(
            block(json!({})),
            server(vec![("GET /api/notifications", status, errors.clone())]),
            manifest(&[]),
        );
        assert_eq!(bare.model(KEY)["status"], "hidden");
        let page = open(
            block(json!({})),
            server(vec![("GET /api/notifications", status, errors)]),
            manifest(&[]),
        );
        assert!(
            !drawn(&page, "kn.section"),
            "a section of only hidden blocks is not drawn"
        );
    }
    // Any other failure is the retryable error and the section stays.
    let page = open(
        block(json!({})),
        server(vec![(
            "GET /api/notifications",
            500,
            json!({"errors": [{"status": "500"}]}),
        )]),
        manifest(&[]),
    );
    assert_eq!(page.model(KEY)["status"], "error");
    assert!(drawn(&page, "kn.section"));
}
