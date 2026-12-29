//! Kn-dev spec p8/29 R4–R9, R11, R14, R16: the card model, what the page holds, the one shared read.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server, catalog as base_catalog, http, list, manifest};

const NOW: &str = "2026-03-31T12:00:00Z";

/// The record-page fixture's catalog with `kn.related-record`.
pub(crate) fn catalog() -> Value {
    let mut entries = base_catalog();
    entries.as_array_mut().expect("catalog").push(
        json!({"key": "kn.related-record", "version": "1.0.0", "bundle": null,
        "surface": "runtime", "renderers": ["web", "apple"], "slots": [], "events": [],
        "a11y": {"pattern": "none"},
        "props": {"type": "object", "additionalProperties": false, "required": ["field"],
            "properties": {
                "field": {"type": "string"},
                "fields": {"type": "array", "maxItems": 6, "items": {"type": "string"}},
                "title": {"type": "string", "x-kn-bindable": true},
                "variant": {"enum": ["card", "chip"], "default": "card"}}}}),
    );
    entries
}

fn related(id: &str, props: Value) -> Value {
    json!({"kind": "component", "id": id, "type": "kn.related-record", "componentVersion": "1.0.0",
        "props": props, "slots": {}, "events": {}})
}

fn definition(body: Vec<Value>) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [
        {"kind": "component", "id": "detail", "type": "kn.record-detail", "componentVersion": "1.5.0",
         "props": {"collection": "deals", "id": "d1", "routes": {"list": "records.list"}},
         "slots": {"body": body}, "events": {}}]})
}

fn field(name: &str, kind: &str, extra: Value) -> Value {
    let mut field = json!({"name": name, "type": kind});
    if let (Some(field), Some(extra)) = (field.as_object_mut(), extra.as_object()) {
        field.extend(extra.clone());
    }
    field
}

fn deals() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "deals", "attributes": {
    "name": "deals", "displayName": "Deals", "displayField": "name", "icon": "briefcase",
    "fields": [
        field("name", "STRING", json!({})),
        field("owner", "LOOKUP", json!({"displayName": "Owner", "reference": {"target": "people"}})),
        field("manager", "LOOKUP", json!({"reference": {"target": "people"}})),
    ]}}})
}

fn people(key_fields: Value) -> Value {
    json!({"data": {"type": "collection-definitions", "id": "people", "attributes": {
    "name": "people", "displayName": "People", "displayField": "name", "icon": "user",
    "keyFields": key_fields,
    "fields": [
        field("name", "STRING", json!({})),
        field("email", "STRING", json!({"displayName": "Email"})),
        field("phone", "STRING", json!({"displayName": "Phone"})),
        field("notes", "TEXT", json!({})),
        field("secret", "STRING", json!({"writeOnly": true})),
    ]}}})
}

fn person() -> Value {
    json!({"type": "people", "id": "p1", "attributes": {"name": "Ada Lovelace",
        "email": "ada@example.com", "phone": null, "notes": "long", "secret": "x"}})
}

fn deal(included: bool, manager: bool) -> Value {
    let mut document = json!({"data": {"type": "deals", "id": "d1",
        "attributes": {"name": "Big deal"},
        "relationships": {"owner": {"data": {"type": "people", "id": "p1"}},
            "manager": {"data": null}}}});
    if included {
        document["included"] = json!([person()]);
    }
    if manager {
        document["data"]["relationships"]["manager"] =
            json!({"data": {"type": "people", "id": "p1"}});
    }
    document
}

fn field_types() -> (u16, Value) {
    list(
        [
            ("STRING", "text"),
            ("TEXT", "textarea"),
            ("LOOKUP", "reference"),
        ]
        .iter()
        .map(|(key, renderer)| {
            json!({"type": "field-types", "id": key,
                    "attributes": {"key": key, "renderer": renderer, "storageType": "text"}})
        })
        .collect(),
        None,
    )
}

fn server(key_fields: Value, record: Value) -> Server {
    BTreeMap::from([
        (
            "GET /api/collection-definitions/deals".to_owned(),
            (200, deals()),
        ),
        (
            "GET /api/collection-definitions/people".to_owned(),
            (200, people(key_fields)),
        ),
        ("GET /api/field-types".to_owned(), field_types()),
        ("GET /api/deals/d1".to_owned(), (200, record)),
    ])
}

fn open(server: Server, manifest: Value, body: Vec<Value>, read_only: bool) -> Page {
    let context = json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
    let mut page = Page {
        core: UiCore::new(&catalog(), manifest, context),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(
        json!({"kind": "open", "sizeClass": "regular", "readOnly": read_only,
        "target": {"definition": definition(body), "name": "t.page",
            "params": {"collection": "deals", "id": "d1"}}}),
    );
    page
}

fn shown(page: &Page, id: &str) -> Value {
    fn walk(node: &Value, id: &str) -> Option<Value> {
        if node["id"] == id {
            return Some(node["model"].clone());
        }
        node["slots"]
            .as_object()?
            .values()
            .flat_map(|children| children.as_array().into_iter().flatten())
            .find_map(|child| walk(child, id))
    }
    let tree = page.core.tree("s1").expect("the session");
    walk(&tree["root"], id).unwrap_or(Value::Null)
}

fn event(page: &mut Page, id: &str, name: &str, payload: Value) -> Vec<Value> {
    let generation = page.core.tree("s1").expect("the session")["generation"].clone();
    page.send(
        json!({"kind": "event", "session": "s1", "generation": generation,
        "node": id, "name": name, "payload": payload}),
    )
}

fn gets_of<'a>(page: &'a Page, path: &str) -> Vec<&'a Value> {
    http(&page.effects, "GET")
        .into_iter()
        .filter(|effect| effect["path"] == path)
        .collect()
}

fn person_route() -> Value {
    // The manifest of the harness has no route: the card has no Open link without one.
    Value::Null
}

fn with_route() -> Value {
    let mut manifest = manifest();
    manifest["routes"] = json!([{"name": "records.detail", "path": "/r/:collection/:id",
        "area": "app", "enabled": true, "permissions": [],
        "target": {"kind": "component", "ref": "kn.record-detail",
            "params": {"collection": {"$route": "collection"}, "id": {"$route": "id"}}}}]);
    manifest
}

fn rows(peek: &Value) -> Vec<String> {
    peek["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| row["field"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn fields_prop() {
    let page = open(
        server(json!(["phone"]), deal(true, false)),
        with_route(),
        // `notes` is long, `secret` write-only, `ghost` not in the definition: left out whole.
        vec![related(
            "card",
            json!({"field": "owner", "fields": ["email", "notes", "secret", "ghost", "phone"]}),
        )],
        false,
    );
    let model = shown(&page, "card");
    assert_eq!(model["status"], "ready", "{model}");
    assert_eq!(model["variant"], "card");
    assert_eq!(model["title"], "Owner");
    let peek = &model["peek"];
    assert_eq!(peek["status"], "ready", "{peek}");
    assert_eq!(rows(peek), ["email", "phone"], "{peek}");
    assert_eq!(peek["rows"][0]["label"], "Email");
    assert_eq!(peek["rows"][0]["value"]["text"], "ada@example.com");
    // R5: a field with no value shows its dash.
    assert_eq!(peek["rows"][1]["value"]["empty"], true, "{peek}");
    assert_eq!(peek["value"]["text"], "Ada Lovelace");
    assert_eq!(peek["value"]["icon"], "user");
    assert!(peek["open"].is_object(), "{peek}");
    assert_eq!(peek["openLabel"], "blocks.relatedRecord.open");
    // A `title` prop replaces the label.
    let titled = open(
        server(json!([]), deal(true, false)),
        with_route(),
        vec![related(
            "card",
            json!({"field": "owner", "title": "Account owner"}),
        )],
        false,
    );
    assert_eq!(shown(&titled, "card")["peek"]["title"], "Account owner");
}

#[test]
fn key_fields_default() {
    let page = open(
        server(
            json!(["notes", "phone", "secret", "ghost", "email"]),
            deal(true, false),
        ),
        with_route(),
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    assert_eq!(rows(&shown(&page, "card")["peek"]), ["phone", "email"]);
}

#[test]
fn title_only() {
    let page = open(
        server(json!([]), deal(true, false)),
        with_route(),
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    let peek = shown(&page, "card")["peek"].clone();
    assert_eq!(peek["status"], "ready");
    assert_eq!(peek["rows"], json!([]));
    assert_eq!(peek["value"]["text"], "Ada Lovelace");
    assert!(peek["open"].is_object());
    // R7: a null reference is "empty", with no link.
    let empty = shown(&page, "card");
    assert_eq!(empty["status"], "ready");
    let none = open(
        server(json!(["email"]), deal(true, false)),
        with_route(),
        vec![related("none", json!({"field": "manager"}))],
        false,
    );
    let none = shown(&none, "none")["peek"].clone();
    assert_eq!(none["status"], "empty", "{none}");
    assert!(none.get("open").is_none() && none.get("rows").is_none());
    assert_eq!(none["value"]["empty"], true);
    let _ = person_route();
}

#[test]
fn uses_included_then_refs() {
    // The included resource: no read at all.
    let included = open(
        server(json!(["email"]), deal(true, false)),
        with_route(),
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    assert!(gets_of(&included, "/api/people/p1").is_empty());
    assert_eq!(shown(&included, "card")["peek"]["status"], "ready");

    // No included resource (the cap): the detail's own `refs` read of the targets holds the row.
    let mut refs = server(json!(["email"]), deal(false, false));
    refs.insert(
        "GET /api/people".to_owned(),
        (200, json!({"data": [person()]})),
    );
    let refs = open(
        refs,
        with_route(),
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    assert!(
        gets_of(&refs, "/api/people/p1").is_empty(),
        "{:?}",
        refs.effects
    );
    let peek = shown(&refs, "card")["peek"].clone();
    assert_eq!(peek["status"], "ready", "{peek}");
    assert_eq!(rows(&peek), ["email"]);
}

#[test]
fn one_get_shared() {
    // Neither: the refs read finds nothing (a record the caller may not read is left out), so one
    // `GET /api/people/p1` serves two cards and a peek of the same record, after the refs read.
    let mut answers = server(json!(["email"]), deal(false, false));
    answers.insert("GET /api/people".to_owned(), (200, json!({"data": []})));
    let mut page = open(
        answers,
        with_route(),
        vec![
            related("one", json!({"field": "owner"})),
            related("two", json!({"field": "owner", "fields": ["email"]})),
            related("chip", json!({"field": "owner", "variant": "chip"})),
        ],
        false,
    );
    let reads = gets_of(&page, "/api/people/p1");
    assert_eq!(reads.len(), 1, "{:?}", page.effects);
    let refs_at = page
        .effects
        .iter()
        .position(|effect| effect["path"] == "/api/people")
        .expect("the refs read");
    let get_at = page
        .effects
        .iter()
        .position(|effect| effect["path"] == "/api/people/p1")
        .expect("the read");
    assert!(refs_at < get_at);
    // It is out; answer it once and all three show the row.
    let id = reads[0]["id"].clone();
    assert_eq!(shown(&page, "one")["peek"]["status"], "loading");
    page.answer(&id, 200, json!({"data": person()}));
    for node in ["one", "two"] {
        assert_eq!(shown(&page, node)["peek"]["status"], "ready", "{node}");
    }
    // The chip opening finds the row: no second read.
    event(&mut page, "chip", "peek", json!({"field": "owner"}));
    assert_eq!(gets_of(&page, "/api/people/p1").len(), 1);
    assert_eq!(shown(&page, "chip")["peek"]["status"], "ready");

    // A gone target (the read answers 404) is unavailable, as one with no read.
    let mut gone = server(json!(["email"]), deal(false, false));
    gone.insert("GET /api/people".to_owned(), (200, json!({"data": []})));
    gone.insert(
        "GET /api/people/p1".to_owned(),
        (404, json!({"errors": [{"status": "404"}]})),
    );
    let gone = open(
        gone,
        with_route(),
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    let peek = shown(&gone, "card")["peek"].clone();
    assert_eq!(peek["status"], "unavailable", "{peek}");
    assert_eq!(peek["value"]["unavailable"], "blocks.reference.unavailable");
    assert!(peek.get("rows").is_none() && peek.get("open").is_none());
}

#[test]
fn no_read_without_permission() {
    let mut denied = with_route();
    denied["principal"]["permissions"]["objectPermissions"]["people"] = json!({"canRead": false});
    let page = open(
        server(json!(["email"]), deal(false, false)),
        denied,
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    assert!(
        gets_of(&page, "/api/people/p1").is_empty(),
        "{:?}",
        page.effects
    );
    assert_eq!(shown(&page, "card")["peek"]["status"], "unavailable");
}

#[test]
fn peek_reads_once() {
    let mut answers = server(json!(["email"]), deal(false, false));
    answers.insert("GET /api/people".to_owned(), (200, json!({"data": []})));
    answers.insert(
        "GET /api/people/p1".to_owned(),
        (200, json!({"data": person()})),
    );
    let mut page = open(
        answers,
        with_route(),
        vec![related(
            "chip",
            json!({"field": "owner", "variant": "chip"}),
        )],
        false,
    );
    // R14: a chip reads only when its peek opens; its text is known from the label it holds.
    // (The record has no projected label here, so the chip reads at once for its text.)
    let before = gets_of(&page, "/api/people/p1").len();
    assert_eq!(before, 1);
    assert_eq!(shown(&page, "chip")["peek"]["status"], "ready");
    event(&mut page, "chip", "peek", json!({"field": "owner"}));
    event(&mut page, "chip", "peekClose", json!({"field": "owner"}));
    event(&mut page, "chip", "peek", json!({"field": "owner"}));
    assert_eq!(gets_of(&page, "/api/people/p1").len(), 1);

    // With a label already known (the included resource without its fields would too): a chip
    // whose target the page holds under a projected label reads on `peek` only.
    let mut projected = server(json!(["email"]), deal(false, false));
    projected.insert("GET /api/people".to_owned(), (200, json!({"data": []})));
    projected.insert(
        "GET /api/people/p1".to_owned(),
        (200, json!({"data": person()})),
    );
    let mut record = deal(false, false);
    record["data"]["relationships"]["owner"]["meta"] = json!({"label": "Ada"});
    projected.insert("GET /api/deals/d1".to_owned(), (200, record));
    let mut page = open(
        projected,
        with_route(),
        vec![related(
            "chip",
            json!({"field": "owner", "variant": "chip"}),
        )],
        false,
    );
    assert!(gets_of(&page, "/api/people/p1").is_empty());
    let model = shown(&page, "chip");
    assert_eq!(model["peek"]["status"], "loading");
    assert_eq!(model["peek"]["value"]["text"], "Ada");
    assert!(model["peek"]["value"]["link"].is_object());
    let effects = event(&mut page, "chip", "peek", json!({"field": "owner"}));
    assert_eq!(http(&effects, "GET").len(), 1);
    assert_eq!(shown(&page, "chip")["peek"]["status"], "ready");
    assert_eq!(
        shown(&page, "chip")["peek"]["value"]["text"],
        "Ada Lovelace"
    );
    event(&mut page, "chip", "peekClose", json!({"field": "owner"}));
    let again = event(&mut page, "chip", "peek", json!({"field": "owner"}));
    assert!(http(&again, "GET").is_empty());

    // The detail's own re-read forgets what was read (R8): a closed peek is not read again, an
    // open one is, once.
    let reread = event(&mut page, "detail", "reloadRecord", json!({}));
    let target = |effects: &[Value]| {
        http(effects, "GET")
            .iter()
            .filter(|effect| effect["path"] == "/api/people/p1")
            .count()
    };
    assert_eq!(target(&reread), 0);
    event(&mut page, "chip", "peek", json!({"field": "owner"}));
    assert_eq!(gets_of(&page, "/api/people/p1").len(), 2);
    let reread = event(&mut page, "detail", "reloadRecord", json!({}));
    assert_eq!(target(&reread), 1, "{reread:?}");
    assert_eq!(shown(&page, "chip")["peek"]["status"], "ready");
}

#[test]
fn close_cancels() {
    let mut answers = server(json!(["email"]), deal(false, false));
    answers.insert("GET /api/people".to_owned(), (200, json!({"data": []})));
    let mut record = deal(false, false);
    record["data"]["relationships"]["owner"]["meta"] = json!({"label": "Ada"});
    answers.insert("GET /api/deals/d1".to_owned(), (200, record));
    let mut page = open(
        answers,
        with_route(),
        vec![related(
            "chip",
            json!({"field": "owner", "variant": "chip"}),
        )],
        false,
    );
    let effects = event(&mut page, "chip", "peek", json!({"field": "owner"}));
    let read = http(&effects, "GET");
    assert_eq!(read.len(), 1, "{effects:?}");
    let id = read[0]["id"].clone();
    let closed = event(&mut page, "chip", "peekClose", json!({"field": "owner"}));
    assert!(
        closed
            .iter()
            .any(|effect| effect["kind"] == "cancel" && effect["id"] == id),
        "{closed:?}"
    );
    // The late answer changes nothing.
    page.answer(&id, 200, json!({"data": person()}));
    assert_eq!(shown(&page, "chip")["peek"]["status"], "loading");
    // Opening again asks again.
    let again = event(&mut page, "chip", "peek", json!({"field": "owner"}));
    assert_eq!(http(&again, "GET").len(), 1);
}

#[test]
fn field_list_peek_and_reads_are_gets() {
    // R11, R9: the default field list peeks a reference whose target names key fields, and no
    // peek or card writes anything.
    let mut answers = server(json!(["email"]), deal(true, false));
    answers.insert(
        "GET /api/collection-definitions/deals".to_owned(),
        (200, deals()),
    );
    let mut page = open(answers, with_route(), vec![], true);
    let detail = shown(&page, "detail");
    let owner = detail["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .find(|field| field["field"] == "owner")
        .expect("owner")
        .clone();
    assert_eq!(owner["peek"]["status"], "ready", "{owner}");
    assert_eq!(rows(&owner["peek"]), ["email"]);
    assert_eq!(owner["peek"]["title"], "Owner");
    // No peek on a null reference; none on a value with no key fields of its target.
    let manager = detail["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .find(|field| field["field"] == "manager")
        .expect("manager");
    assert!(manager.get("peek").is_none());
    event(&mut page, "detail", "peek", json!({"field": "owner"}));
    event(&mut page, "detail", "peekClose", json!({"field": "owner"}));
    assert!(
        page.effects
            .iter()
            .filter(|effect| effect["kind"] == "http")
            .all(|effect| effect["method"] == "GET"),
        "{:?}",
        page.effects
    );

    let bare = open(
        server(json!([]), deal(true, false)),
        with_route(),
        vec![],
        false,
    );
    let detail = shown(&bare, "detail");
    assert!(
        detail["fields"]
            .as_array()
            .expect("fields")
            .iter()
            .all(|field| field.get("peek").is_none())
    );
}

#[test]
fn a_card_never_records_a_visit() {
    // R9: the page's own record read writes `ui.recent`; a card or peek of another record does not.
    let mut answers = server(json!(["email"]), deal(false, false));
    answers.insert("GET /api/people".to_owned(), (200, json!({"data": []})));
    answers.insert(
        "GET /api/people/p1".to_owned(),
        (200, json!({"data": person()})),
    );
    let page = open(
        answers,
        with_route(),
        vec![related("card", json!({"field": "owner"}))],
        false,
    );
    // Every other request of the page: reads, and the recents' own-setting read of the page's record.
    let paths: Vec<String> = page
        .effects
        .iter()
        .filter(|effect| effect["kind"] == "http")
        .map(|effect| format!("{} {}", effect["method"], effect["path"]))
        .collect();
    assert!(
        paths.iter().all(|path| path.starts_with("\"GET\"")),
        "{paths:?}"
    );
    // The one own-setting read is the page's own record's (the recents); the card's target adds none.
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.contains("setting-values"))
            .count(),
        1,
        "{paths:?}"
    );
}

// ---- the conformance fixtures ----
//
// `KN_WRITE_RELATED_RECORD_FIXTURES=1 cargo nextest run -p kn-ui-core write_fixtures` writes the
// inputs of `render/models/kn.related-record.json`, `kn.record-detail.peek.json` and
// `kn.record-field.peek.json` (every read answered as the server below would, an event where a
// renderer sends one); `KN_WRITE_CORE_FIXTURES=1 KN_FIXTURE=peek` and `…=kn.related-record` then
// record their `expect`, which a reviewer reads like code.

pub(crate) struct Recorder {
    core: UiCore,
    steps: Vec<Value>,
    server: Server,
    render: Value,
}

impl Recorder {
    pub(crate) fn new(catalog: &Value, manifest: Value, server: Server, definition: Value) -> Self {
        let context = json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
            "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
        let render = json!({"data": {"attributes": {"area": "app",
            "contentHash": "59c46a6933591c99d31ec275f0e1c0c33586a0b5d06ed3158d2cdec0d610da16",
            "contractVersion": 1, "definition": definition, "viewVersion": 1},
            "id": "acme.page",
            "meta": {"effectiveLimits": {"maxActions": 64, "maxActionsPerEvent": 8,
                "maxBindingSegments": 16, "maxBytes": 262144, "maxDepth": 32, "maxNodes": 500,
                "maxSourceConcurrency": 4, "maxSourcePageSize": 200, "maxSources": 12,
                "sourceTimeoutMs": 5000},
                "viewStamp": {"authzRevision": "1", "catalogGeneration": "1",
                    "globalGeneration": "1", "limitGeneration": "1",
                    "subjectId": "0190a0c0-0000-7000-8000-000000000001",
                    "tenantId": "0190a0c0-0000-7000-8000-000000000002"}},
            "type": "view-renders"}, "jsonapi": {"version": "1.1"}});
        let mut recorder = Self {
            core: UiCore::new(catalog, manifest, context),
            steps: Vec::new(),
            server,
            render,
        };
        recorder.input(
            "open",
            json!({"kind": "open", "sizeClass": "regular", "target": {"view": "acme.page"}}),
        );
        recorder
    }

    /// Hands the core an input, then answers what it asks until it is quiet.
    fn input(&mut self, note: &str, input: Value) {
        self.steps
            .push(json!({"input": input.clone(), "note": note, "expect": {}}));
        let output = self.core.handle(&input, Some(NOW)).to_json();
        let mut queue: Vec<Value> = output["effects"].as_array().cloned().unwrap_or_default();
        while !queue.is_empty() {
            let effect = queue.remove(0);
            let next = if effect["kind"] == "realtime.send"
                && effect["frame"]["type"] == "view.subscribe"
            {
                Some((
                    "the ack".to_owned(),
                    json!({"frame": {"sequence": "1", "subscriptionId": effect["frame"]["subscriptionId"],
                        "type": "view.subscribed",
                        "watchGeneration": "0190a0c0-0000-7000-8000-0000000000aa"}, "kind": "realtime"}),
                ))
            } else if effect["kind"] == "http" {
                let path = effect["path"].as_str().unwrap_or_default();
                let (status, body) = if path == "/api/ui-views/acme.page/render" {
                    Some((200, self.render.clone()))
                } else {
                    self.server.get(&format!("GET {path}")).cloned()
                }
                .map_or((None, Value::Null), |(status, body)| (Some(status), body));
                status.map(|status| {
                    (
                        format!("answer: GET {path}"),
                        json!({"id": effect["id"], "kind": "answer", "result": {"body": body,
                            "headers": {"Content-Type": "application/vnd.api+json", "ETag": "W/\"1\""},
                            "status": status}}),
                    )
                })
            } else {
                None
            };
            if let Some((note, input)) = next {
                self.steps
                    .push(json!({"input": input.clone(), "note": note, "expect": {}}));
                let output = self.core.handle(&input, Some(NOW)).to_json();
                queue.extend(output["effects"].as_array().cloned().unwrap_or_default());
            }
        }
    }

    fn event(&mut self, note: &str, node: &str, name: &str, payload: Value) {
        let generation = self.core.tree("s1").expect("the session")["generation"].clone();
        self.input(
            note,
            json!({"kind": "event", "session": "s1", "generation": generation, "node": node,
                "name": name, "payload": payload}),
        );
    }

    pub(crate) fn write(self, name: &str, description: &str, catalog: Value, manifest: Value) {
        let file = json!({"catalog": catalog, "context": {"capabilities": [], "locale": "x-fixture",
            "now": NOW, "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1},
            "description": description, "manifest": manifest, "runners": ["core"], "steps": self.steps});
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = serde_json::to_string_pretty(&file).expect("json");
        std::fs::write(path, format!("{text}\n")).expect("write");
    }
}

fn fixture_catalog() -> Value {
    let keep = ["kn.record-detail", "kn.record-field", "kn.related-record"];
    Value::Array(
        catalog()
            .as_array()
            .expect("catalog")
            .iter()
            .filter(|entry| keep.contains(&entry["key"].as_str().unwrap_or_default()))
            .cloned()
            .collect(),
    )
}

fn fixture_manifest() -> Value {
    let mut manifest = with_route();
    manifest["messages"] = json!({
        "blocks.reference.unavailable": "Not available",
        "blocks.relatedRecord.loading": "Loading",
        "blocks.relatedRecord.none": "None",
        "blocks.relatedRecord.open": "Open",
        "blocks.value.empty": "—",
        "blocks.detail.details": "Details"});
    manifest["routes"] = json!([{"name": "records.detail", "path": "/r/:collection/:id",
        "area": "app", "enabled": true, "permissions": [],
        "target": {"kind": "component", "ref": "kn.record-detail",
            "params": {"collection": {"$route": "collection"}, "id": {"$route": "id"}}}}]);
    manifest
}

fn fixture_deals() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "deals", "attributes": {
    "name": "deals", "displayName": "Deals", "displayField": "name", "icon": "briefcase",
    "fields": [
        field("name", "STRING", json!({})),
        field("owner", "LOOKUP", json!({"displayName": "Owner", "reference": {"target": "people"}})),
        field("manager", "LOOKUP", json!({"displayName": "Manager", "reference": {"target": "people"}})),
        field("assistant", "LOOKUP", json!({"displayName": "Assistant", "reference": {"target": "people"}})),
        field("reviewer", "LOOKUP", json!({"displayName": "Reviewer", "reference": {"target": "people"}})),
        field("team", "LOOKUP", json!({"displayName": "Team", "reference": {"target": "teams"}})),
        field("colleague", "LOOKUP", json!({"displayName": "Colleague", "reference": {"target": "people"}})),
    ]}}})
}

fn fixture_people() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "people", "attributes": {
    "name": "people", "displayName": "People", "displayField": "name", "icon": "user",
    "keyFields": ["email", "phone", "notes", "secret"],
    "fields": [
        field("name", "STRING", json!({})),
        field("email", "STRING", json!({"displayName": "Email"})),
        field("phone", "STRING", json!({"displayName": "Phone"})),
        field("level", "STRING", json!({"displayName": "Level", "display": {"rules": [
            {"when": "level = \"gold\"", "tone": "success"}]}})),
        field("notes", "TEXT", json!({})),
        field("secret", "STRING", json!({"writeOnly": true})),
    ]}}})
}

fn fixture_teams() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "teams", "attributes": {
        "name": "teams", "displayName": "Teams", "displayField": "name",
        "fields": [field("name", "STRING", json!({}))]}}})
}

fn fixture_person(id: &str, name: &str, email: &str) -> Value {
    json!({"type": "people", "id": id, "attributes": {"name": name, "email": email,
        "phone": null, "level": "gold", "notes": "long", "secret": "x"}})
}

/// A deal with `owner` included, `manager` readable by nobody, no `assistant`, `reviewer` labelled
/// by the server but not included, and a `team` whose collection names no key fields.
fn fixture_server() -> Server {
    let mut server = server(json!(["email"]), deal(true, false));
    server.insert(
        "GET /api/collection-definitions/deals".to_owned(),
        (200, fixture_deals()),
    );
    server.insert(
        "GET /api/collection-definitions/people".to_owned(),
        (200, fixture_people()),
    );
    server.insert(
        "GET /api/collection-definitions/teams".to_owned(),
        (200, fixture_teams()),
    );
    server.insert(
        "GET /api/deals/d1".to_owned(),
        (
            200,
            json!({"data": {"type": "deals", "id": "d1", "attributes": {"name": "Big deal"},
                "relationships": {
                    "owner": {"data": {"type": "people", "id": "p1"}},
                    "manager": {"data": {"type": "people", "id": "p2"}},
                    "assistant": {"data": null},
                    "reviewer": {"data": {"type": "people", "id": "p3"}, "meta": {"label": "Grace Hopper"}},
                    "team": {"data": {"type": "teams", "id": "t1"}, "meta": {"label": "Core"}},
                    "colleague": {"data": {"type": "people", "id": "p4"}}}},
                "included": [fixture_person("p1", "Ada Lovelace", "ada@example.com")]}),
        ),
    );
    // The follow-up read of the references the page's include did not cover: p4 is readable, p2 is not.
    server.insert(
        "GET /api/people".to_owned(),
        (
            200,
            json!({"data": [fixture_person("p4", "Alan Turing", "alan@example.com")]}),
        ),
    );
    // The batched read of the two referenced definitions (R11).
    server.insert(
        "GET /api/collection-definitions".to_owned(),
        (
            200,
            json!({"data": [fixture_people()["data"].clone(), fixture_teams()["data"].clone()]}),
        ),
    );
    server.insert(
        "GET /api/people/p2".to_owned(),
        (
            404,
            json!({"errors": [{"status": "404", "code": "NOT_FOUND"}]}),
        ),
    );
    server.insert(
        "GET /api/people/p3".to_owned(),
        (
            200,
            json!({"data": fixture_person("p3", "Grace Hopper", "grace@example.com")}),
        ),
    );
    server
}

fn view(body: Vec<Value>) -> Value {
    definition(body)["nodes"].clone()
}

#[test]
fn write_fixtures() {
    if std::env::var("KN_WRITE_RELATED_RECORD_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let manifest = fixture_manifest();

    // The block: a card (ready from the included resource), one whose target is unreadable (one
    // read, unavailable), a null reference (empty), a chip that reads when its peek opens.
    let nodes = view(vec![
        related(
            "card",
            json!({"field": "owner", "fields": ["email", "phone", "level"]}),
        ),
        related(
            "unavailable",
            json!({"field": "manager", "title": "Line manager"}),
        ),
        related("empty", json!({"field": "assistant"})),
        related("refs", json!({"field": "colleague"})),
        related("chip", json!({"field": "reviewer", "variant": "chip"})),
    ]);
    let definition =
        json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes});
    let mut recorder = Recorder::new(&catalog(), manifest.clone(), fixture_server(), definition);
    recorder.event(
        "the chip's peek opens: its one read",
        "chip",
        "peek",
        json!({"field": "reviewer"}),
    );
    recorder.event(
        "the peek closes: the read is kept",
        "chip",
        "peekClose",
        json!({"field": "reviewer"}),
    );
    recorder.event(
        "it opens again: no second read",
        "chip",
        "peek",
        json!({"field": "reviewer"}),
    );
    recorder.write(
        "kn.related-record",
        "kn.related-record (kn-dev spec p8/29 R4–R8, R14, R16): a card with the chosen fields of the included target (a field the definition does not serve or that is long or write-only is left out, a tone as on a record page), a card of a target the follow-up read of references holds, a card whose target the caller cannot read (one read, `unavailable` with no rows or link), a null reference (`empty`, `None`, no link), and a chip whose peek reads its target only when it opens (`loading` then `ready`, kept for the next opening).",
        fixture_catalog(),
        manifest.clone(),
    );

    // The default field list: a peek on each reference value that links and has key fields.
    let nodes = json!([{"kind": "component", "id": "detail", "type": "kn.record-detail",
        "componentVersion": "1.5.0",
        "props": {"collection": "deals", "id": "d1", "routes": {"list": "records.list"}},
        "slots": {}, "events": {}}]);
    let definition =
        json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes});
    let mut recorder = Recorder::new(&catalog(), manifest.clone(), fixture_server(), definition);
    recorder.event(
        "owner's peek opens: the included resource is held, no read",
        "detail",
        "peek",
        json!({"field": "owner"}),
    );
    recorder.event(
        "colleague's peek opens: the follow-up read holds it, no read",
        "detail",
        "peek",
        json!({"field": "colleague"}),
    );
    recorder.event(
        "it closes",
        "detail",
        "peekClose",
        json!({"field": "colleague"}),
    );
    recorder.write(
        "kn.record-detail.peek",
        "kn.record-detail's field list with a peek on its reference values (kn-dev spec p8/29 R11, R16): `peek` on a value that links (its target held as the included resource or a row of the follow-up read) and whose target names key fields, `ready`; none on a null reference, an unreadable one, a label the server projected (unlinked), or a value whose target has no key fields. `peek {field}` finds the row held and reads nothing.",
        fixture_catalog(),
        manifest.clone(),
    );

    // The same on a `kn.record-field`, the event sent on that node.
    let nodes = view(vec![
        json!({"kind": "component", "id": "owner", "type": "kn.record-field",
        "componentVersion": "1.1.0", "props": {"field": "owner"}, "slots": {}, "events": {}}),
        json!({"kind": "component", "id": "reviewer", "type": "kn.record-field",
        "componentVersion": "1.1.0", "props": {"field": "reviewer"}, "slots": {}, "events": {}}),
    ]);
    let definition =
        json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes});
    let mut recorder = Recorder::new(&catalog(), manifest.clone(), fixture_server(), definition);
    recorder.event(
        "the owner's peek opens on its record field",
        "owner",
        "peek",
        json!({"field": "owner"}),
    );
    recorder.event("it closes", "owner", "peekClose", json!({"field": "owner"}));
    recorder.write(
        "kn.record-field.peek",
        "kn.record-field with a peek on its reference value (kn-dev spec p8/29 R11, R16): the events are sent on the field's own node.",
        fixture_catalog(),
        manifest,
    );
}

/// The recorded fixtures say what their notes claim, read from the tree their steps build (the
/// recorder writes what the core does, right or wrong).
#[test]
fn the_fixtures_show_what_they_claim() {
    fn replay(name: &str, steps: usize) -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        let mut core = UiCore::new(
            &file["catalog"],
            file["manifest"].clone(),
            file["context"].clone(),
        );
        for step in &file["steps"].as_array().expect("steps")[..steps] {
            core.handle(&step["input"], Some(NOW));
        }
        core.tree("s1").cloned().expect("the session")
    }
    fn model(tree: &Value, id: &str) -> Value {
        fn walk(node: &Value, id: &str) -> Option<Value> {
            if node["id"] == id {
                return Some(node["model"].clone());
            }
            node["slots"]
                .as_object()?
                .values()
                .flat_map(|children| children.as_array().into_iter().flatten())
                .find_map(|child| walk(child, id))
        }
        walk(&tree["root"], id).unwrap_or(Value::Null)
    }
    fn count(name: &str) -> usize {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        file["steps"].as_array().expect("steps").len()
    }

    let all = count("kn.related-record");
    // Before the chip's peek opens: its text and link are the server's label, its card loading.
    let tree = replay("kn.related-record", all - 4);
    let chip = model(&tree, "chip")["peek"].clone();
    assert_eq!(chip["status"], "loading", "{chip}");
    assert_eq!(chip["value"]["text"], "Grace Hopper");
    assert!(chip["value"]["link"].is_object());
    let tree = replay("kn.related-record", all);
    let peek = |id: &str| model(&tree, id)["peek"].clone();
    assert_eq!(peek("chip")["status"], "ready");
    assert_eq!(peek("chip")["value"]["text"], "Grace Hopper");
    assert_eq!(rows(&peek("chip")), ["email", "phone"]);
    let card = peek("card");
    assert_eq!(rows(&card), ["email", "phone", "level"], "{card}");
    assert_eq!(card["rows"][2]["value"]["tone"], "success", "{card}");
    assert_eq!(card["rows"][1]["value"]["empty"], true);
    assert_eq!(peek("refs")["status"], "ready");
    assert_eq!(peek("refs")["value"]["text"], "Alan Turing");
    let gone = peek("unavailable");
    assert_eq!(gone["status"], "unavailable", "{gone}");
    assert_eq!(gone["title"], "Line manager");
    assert_eq!(peek("empty")["status"], "empty");
    assert_eq!(peek("empty")["value"]["text"], "None");

    for (name, id) in [
        ("kn.record-detail.peek", "detail"),
        ("kn.record-field.peek", "owner"),
    ] {
        let tree = replay(name, count(name));
        let shown = model(&tree, id);
        let peeks: Vec<(String, String)> = match shown["fields"].as_array() {
            Some(fields) => fields
                .iter()
                .filter(|field| field.get("peek").is_some())
                .map(|field| {
                    (
                        field["field"].as_str().unwrap_or_default().to_owned(),
                        field["peek"]["status"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .collect(),
            None => vec![(
                "owner".to_owned(),
                shown["peek"]["status"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )],
        };
        if id == "detail" {
            // Included, held by the follow-up read: peeks. A null, an unreadable one, an
            // unlinked label and a target with no key fields: none.
            assert_eq!(
                peeks,
                [
                    ("owner".to_owned(), "ready".to_owned()),
                    ("colleague".to_owned(), "ready".to_owned())
                ],
                "{shown}"
            );
        } else {
            assert_eq!(peeks, [("owner".to_owned(), "ready".to_owned())], "{shown}");
            assert!(model(&tree, "reviewer").get("peek").is_none());
        }
    }
}
