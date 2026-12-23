//! The record page the activity and composer tests drive (kn-dev spec p8/25): the default page of
//! `items`, its reads answered by path, on the catalog of the shared record-page fixture.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::UiCore;

const NOW: &str = "2026-03-31T12:00:00Z";

/// What a path answers: `(status, body)`; `None` leaves the read open for the test.
pub(crate) type Server = BTreeMap<String, (u16, Value)>;

pub(crate) struct Page {
    pub(crate) core: UiCore,
    pub(crate) server: Server,
    /// Every effect emitted so far.
    pub(crate) effects: Vec<Value>,
    /// Every input handed to the core, for the harnesses that write fixtures from a run.
    pub(crate) inputs: Vec<Value>,
}

/// The fixture's catalog with the composer and the detail's `footer` slot.
pub(crate) fn catalog() -> Value {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/open/record-page.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut file: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
    let entries = file["catalog"].as_array_mut().expect("catalog");
    for entry in entries.iter_mut() {
        if entry["key"] == "kn.record-detail"
            && !entry["slots"]
                .as_array()
                .is_some_and(|slots| slots.iter().any(|slot| slot["name"] == "footer"))
        {
            entry["slots"]
                .as_array_mut()
                .expect("slots")
                .push(json!({"name": "footer", "multiple": true}));
        }
    }
    if !entries
        .iter()
        .any(|entry| entry["key"] == "kn.record-composer")
    {
        entries.push(
            json!({"key": "kn.record-composer", "version": "1.0.0", "bundle": null,
            "surface": "runtime", "renderers": ["web", "apple"], "slots": [], "events": [],
            "a11y": {"pattern": "none"},
            "props": {"type": "object", "additionalProperties": false, "properties": {
                "collection": {"type": "string", "x-kn-bindable": true},
                "record": {"type": "string", "x-kn-bindable": true}}}}),
        );
    }
    file["catalog"].clone()
}

pub(crate) fn manifest() -> Value {
    json!({
        "messages": {},
        "routes": [],
        "settings": {"edge.connect-origins": ["https://files.example.com"]},
        "moduleRoutes": [
            {"module": "kn-files", "key": "attachments", "path": "/attachments", "methods": ["GET", "POST"]},
            {"module": "kn-files", "key": "completions", "path": "/attachments/*/completions", "methods": ["POST"]}
        ],
        "principal": {"id": "u1", "permissions": {
            "objectPermissions": {"items": {"canRead": true, "canCreate": true, "canEdit": true}},
            "systemPermissions": {"KN_FILES__USE": true}}}
    })
}

pub(crate) fn definition(composer: Value) -> Value {
    json!({"data": {"type": "collection-definitions", "id": "items", "attributes": {
        "name": "items", "displayName": "Items", "displayField": "title", "composer": composer,
        "trackHistory": false,
        "fields": [{"name": "title", "type": "STRING"}, {"name": "createdAt", "type": "DATETIME"}]},
        "relationships": {"collection": {"data": {"type": "collections", "id": "c1"}}}}})
}

pub(crate) fn note(id: &str, created: &str, by: &str) -> Value {
    json!({"type": "record-entries", "id": id,
        "attributes": {"entryType": "note", "createdAt": created,
            "body": {"type": "doc", "version": 1, "children": [
                {"type": "paragraph", "children": [{"type": "text", "text": format!("Note {id}")}]}]}},
        "relationships": {"createdBy": {"data": {"type": "users", "id": by}}}})
}

pub(crate) fn task(id: &str, created: &str, due: &str, assignee: &str) -> Value {
    json!({"type": "record-entries", "id": id,
        "attributes": {"entryType": "task", "title": format!("Task {id}"), "createdAt": created,
            "dueDate": due, "status": "open"},
        "relationships": {"createdBy": {"data": {"type": "users", "id": "u2"}},
            "assignee": {"data": {"type": "users", "id": assignee}}}})
}

pub(crate) fn entries_source() -> Value {
    json!({"type": "activity-sources", "id": "s1", "attributes": {
        "name": "record-entries", "order": 5, "kind": "notes", "path": "/api/record-entries",
        "params": {"filter[recordCollection]": "{collection}", "filter[record]": "{id}",
            "sort": "-createdAt"}}})
}

pub(crate) fn list(rows: Vec<Value>, next: Option<&str>) -> (u16, Value) {
    (200, json!({"data": rows, "links": {"next": next}}))
}

/// The server of a record page whose collection has `composer`, with the sources given.
pub(crate) fn server(composer: Value, sources: Vec<Value>) -> Server {
    BTreeMap::from([
        (
            "GET /api/collection-definitions/items".to_owned(),
            (200, definition(composer)),
        ),
        (
            "GET /api/field-types".to_owned(),
            list(
                [
                    ("STRING", "text"),
                    ("RICH_TEXT", "rich_text"),
                    ("LOOKUP", "reference"),
                    ("DATE", "date"),
                ]
                .iter()
                .map(|(key, renderer)| {
                    json!({"type": "field-types", "id": key,
                            "attributes": {"key": key, "renderer": renderer}})
                })
                .collect(),
                None,
            ),
        ),
        (
            "GET /api/items/r1".to_owned(),
            (
                200,
                json!({"data": {"type": "items", "id": "r1",
                "attributes": {"title": "One", "createdAt": "2026-03-01T08:00:00Z",
                    "updatedAt": "2026-03-01T08:00:00Z"},
                "relationships": {"createdBy": {"data": {"type": "users", "id": "u2"}}}}}),
            ),
        ),
        ("GET /api/activity-sources".to_owned(), list(sources, None)),
        (
            "GET /api/users".to_owned(),
            list(
                vec![
                    json!({"type": "users", "id": "u1", "attributes": {"firstName": "Ada", "lastName": "One"}}),
                    json!({"type": "users", "id": "u2", "attributes": {"email": "two@example.com"}}),
                ],
                None,
            ),
        ),
    ])
}

fn walk<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["slots"]
        .as_object()?
        .values()
        .flat_map(|children| children.as_array().into_iter().flatten())
        .find_map(|child| walk(child, key))
}

impl Page {
    pub(crate) fn open(server: Server, manifest: Value) -> Self {
        Self::open_with(server, manifest, false)
    }

    pub(crate) fn open_with(server: Server, manifest: Value, read_only: bool) -> Self {
        let context = json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
            "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
        let mut page = Self {
            core: UiCore::new(&catalog(), manifest, context),
            server,
            effects: Vec::new(),
            inputs: Vec::new(),
        };
        let open = json!({"kind": "open", "sizeClass": "regular", "readOnly": read_only,
            "target": {"recordPage": {"collection": "items"},
                "params": {"collection": "items", "id": "r1"}}});
        page.send(open);
        page
    }

    /// Hands the core an input, then answers every read the server knows until it is quiet.
    /// Returns the effects of this call.
    pub(crate) fn send(&mut self, input: Value) -> Vec<Value> {
        let start = self.effects.len();
        self.inputs.push(input.clone());
        let output = self.core.handle(&input, Some(NOW)).to_json();
        let mut queue: Vec<Value> = output["effects"].as_array().cloned().unwrap_or_default();
        while !queue.is_empty() {
            let effect = queue.remove(0);
            self.effects.push(effect.clone());
            if effect["kind"] != "http" {
                continue;
            }
            let route = format!(
                "{} {}",
                effect["method"].as_str().unwrap_or_default(),
                effect["path"].as_str().unwrap_or_default()
            );
            let Some((status, body)) = self.server.get(&route).cloned() else {
                continue;
            };
            let answer = json!({"kind": "answer", "id": effect["id"],
                "result": {"status": status, "body": body, "headers": {}}});
            self.inputs.push(answer.clone());
            let output = self.core.handle(&answer, Some(NOW)).to_json();
            queue.extend(output["effects"].as_array().cloned().unwrap_or_default());
        }
        self.effects[start..].to_vec()
    }

    pub(crate) fn answer(&mut self, id: &Value, status: u16, body: Value) -> Vec<Value> {
        self.send(json!({"kind": "answer", "id": id,
            "result": {"status": status, "body": body, "headers": {}}}))
    }

    pub(crate) fn node(&self, key: &str) -> Value {
        let tree = self.core.tree("s1").expect("the session");
        walk(&tree["root"], key).cloned().unwrap_or(Value::Null)
    }

    pub(crate) fn model(&self, key: &str) -> Value {
        self.node(key)["model"].clone()
    }

    /// A renderer's event of the node of `key`.
    pub(crate) fn event(&mut self, key: &str, name: &str, payload: Value) -> Vec<Value> {
        let generation = self.core.tree("s1").expect("the session")["generation"].clone();
        let node = self.node(key)["id"].clone();
        assert!(node.is_string(), "no {key} node");
        self.send(
            json!({"kind": "event", "session": "s1", "generation": generation,
            "node": node, "name": name, "payload": payload}),
        )
    }
}

pub(crate) fn http<'a>(effects: &'a [Value], method: &str) -> Vec<&'a Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "http" && effect["method"] == method)
        .collect()
}
