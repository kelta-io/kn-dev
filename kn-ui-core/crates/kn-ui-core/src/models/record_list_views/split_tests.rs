//! Kn-dev spec p8/36 R21–R33: the split list and the approval strip, on the shipped catalog,
//! against a server that answers by path.

use serde_json::{Value, json};

use crate::UiCore;

const NOW: &str = "2026-03-31T12:00:00Z";

fn contract(path: &str) -> Value {
    let full = format!(
        "{}/../../../kn-protocol/ui/{path}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(full).expect("contract")).expect("json")
}

/// The compiled entries the shared fixture carries: what a generated record page places.
fn catalog() -> Value {
    contract("conformance/render/models/kn.record-list.split.json")["catalog"].take()
}

fn context() -> Value {
    json!({"capabilities": [], "locale": "x-fixture", "now": NOW, "renderer": "web",
        "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1})
}

fn manifest() -> Value {
    json!({
        "messages": {
            "blocks.detail.approvalAskedBy": "Asked by {name}, {time}",
            "blocks.detail.approvalLocked": "(locked while pending)",
            "blocks.detail.approvalPending": "Waiting for approval",
            "blocks.mode.split": "Split",
            "blocks.recordPager.fullPage": "Open full page",
            "blocks.recordPager.position": "{number} of {total}",
            "recordActions.core.approvals.approve": "Approve",
            "recordActions.core.approvals.cancel": "Cancel approval",
            "recordActions.core.approvals.recall": "Recall",
            "recordActions.core.approvals.reject": "Reject",
        },
        "routes": [
            {"area": "app", "name": "items.list", "path": "/items", "permissions": [],
             "target": {"kind": "component", "params": {"collection": "items"}, "ref": "kn.record-list"}},
            {"area": "app", "name": "items.detail", "path": "/items/:id", "permissions": [],
             "target": {"kind": "component", "ref": "kn.record-detail", "params": {
                "collection": "items", "id": {"$route": "id"},
                "routes": {"list": "items.list", "detail": "items.detail", "edit": "items.edit"},
                "actions": ["core.approvals.submit", "core.approvals.approve",
                    "core.approvals.reject", "core.approvals.recall", "core.approvals.cancel"]}}},
            {"area": "app", "name": "items.edit", "path": "/items/:id/edit", "permissions": [],
             "target": {"kind": "component", "ref": "kn.record-form", "params": {"collection": "items"}}},
        ],
        "principal": {"id": "u1", "permissions": {"objectPermissions": {"items":
            {"canRead": true, "canCreate": true, "canEdit": true, "canDelete": true}}}}
    })
}

fn definition() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "items", "attributes": {
        "name": "items", "displayName": "Items", "displayField": "title", "trackHistory": false,
        "fields": [
            {"name": "title", "type": "STRING", "displayName": "Title"},
            {"name": "stage", "type": "PICKLIST", "displayName": "Stage", "picklist": {"stage": true,
                "values": [{"value": "new", "label": "New"}, {"value": "won", "label": "Won"}]}},
            {"name": "amount", "type": "INTEGER", "displayName": "Amount"},
            {"name": "due", "type": "DATE", "displayName": "Due"},
            {"name": "city", "type": "STRING", "displayName": "City"},
            {"name": "note", "type": "STRING", "displayName": "Note"}]},
        "relationships": {"collection": {"data": {"type": "collections", "id": "c1"}}}}})
}

fn record(id: &str) -> Value {
    json!({"type": "items", "id": id, "attributes": {"title": format!("Item {id}"),
        "stage": "new", "amount": 7, "due": "2026-04-02", "city": "Lund", "note": "Call",
        "updatedAt": "2026-03-01T08:00:00Z"}, "relationships": {}})
}

struct Harness {
    core: UiCore,
    ids: Vec<String>,
    /// `meta.approval` of a single record's read.
    approval: Option<Value>,
    /// The status of the approval request's read.
    request_status: u16,
    /// The collection's shared list views.
    views: Vec<Value>,
    /// Rows of a list page.
    page_size: usize,
    /// Whether a `PATCH` stays unanswered until `reply`.
    hold_saves: bool,
    effects: Vec<Value>,
    steps: Vec<Value>,
}

fn list_target(props: Value) -> Value {
    let mut all = json!({"collection": "items", "views": true,
        "routes": {"list": "items.list", "detail": "items.detail"}});
    for (name, value) in props.as_object().into_iter().flatten() {
        all[name] = value.clone();
    }
    all
}

fn route_target(query: Value) -> Value {
    json!({"component": {"key": "kn.record-list", "props": list_target(json!({}))},
        "params": {}, "query": query})
}

impl Harness {
    fn new() -> Self {
        let catalog = catalog();
        Self {
            core: UiCore::new(&catalog, manifest(), context()),
            ids: ["r1", "r2", "r3"].map(str::to_owned).to_vec(),
            approval: None,
            request_status: 200,
            views: Vec::new(),
            page_size: 25,
            hold_saves: false,
            effects: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn open(&mut self, target: Value) {
        self.send(
            "open",
            json!({"kind": "open", "sizeClass": "regular", "target": target}),
        );
    }

    /// The route list with `query` in its address.
    fn route(query: Value) -> Self {
        let mut page = Self::new();
        page.open(route_target(query));
        page
    }

    fn answer_of(&self, effect: &Value) -> Option<(u16, Value)> {
        let path = effect["path"].as_str().unwrap_or_default();
        let rows = |rows: Vec<Value>| {
            let total = rows.len();
            Some((
                200,
                json!({"data": rows, "meta": {"page": {"number": 1, "size": 25,
                    "total": total, "totalPages": 1}}}),
            ))
        };
        match path {
            "/api/items" if effect["method"] == "GET" => {
                let number: usize = effect["query"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|pair| pair[0] == "page[number]")
                    .and_then(|pair| pair[1].as_str()?.parse().ok())
                    .unwrap_or(1);
                let total = self.ids.len();
                let shown: Vec<Value> = self
                    .ids
                    .iter()
                    .skip((number - 1) * self.page_size)
                    .take(self.page_size)
                    .map(|id| record(id))
                    .collect();
                Some((
                    200,
                    json!({"data": shown, "meta": {"page": {"number": number,
                        "size": self.page_size, "total": total,
                        "totalPages": total.div_ceil(self.page_size)}}}),
                ))
            }
            "/api/collection-definitions/items" => Some((200, definition())),
            "/api/field-types" => rows(
                [
                    ("STRING", "text"),
                    ("INTEGER", "number"),
                    ("DATE", "date"),
                    ("PICKLIST", "picklist"),
                ]
                .iter()
                .map(|(key, renderer)| {
                    json!({"type": "field-types", "id": key,
                        "attributes": {"key": key, "renderer": renderer, "companions": []}})
                })
                .collect(),
            ),
            "/api/list-views" => rows(self.views.clone()),
            "/api/items/_aggregate" => Some((
                200,
                json!({"data": [{"type": "aggregates", "id": "1", "attributes":
                    {"keys": {"stage": "new"}, "values": {"count": self.ids.len()}}}],
                    "meta": {"groups": {"total": 1}}}),
            )),
            "/api/approval-requests/apr_1" if self.request_status == 200 => Some((
                200,
                json!({"data": {"type": "approval-requests", "id": "apr_1", "attributes": {
                        "submittedAt": "2026-03-30T08:15:00Z", "comment": "Over the limit"},
                    "relationships": {"submittedBy": {"data": {"type": "users", "id": "usr_2"}}}},
                    "included": [{"type": "users", "id": "usr_2",
                        "meta": {"displayLabel": "Ada One"}}]}),
            )),
            "/api/approval-requests/apr_1" => Some((
                self.request_status,
                json!({"errors": [{"status": self.request_status.to_string(), "code": "FORBIDDEN"}]}),
            )),
            _ => {
                if let Some(id) = path.strip_prefix("/api/items/") {
                    if !id.starts_with('r') {
                        return Some((
                            404,
                            json!({"errors": [{"status": "404", "code": "NOT_FOUND"}]}),
                        ));
                    }
                    let mut row = record(id);
                    if let Some(approval) = &self.approval {
                        row["meta"] = json!({"approval": approval});
                    }
                    return Some((200, json!({"data": row})));
                }
                path.starts_with("/api/")
                    .then(|| (200, json!({"data": [], "links": {"next": null}})))
            }
        }
    }

    fn send(&mut self, note: &str, input: Value) -> Vec<Value> {
        let start = self.effects.len();
        self.steps
            .push(json!({"input": input.clone(), "expect": {}, "note": note}));
        let output = self.core.handle(&input, Some(NOW)).to_json();
        let mut queue: Vec<Value> = output["effects"].as_array().cloned().unwrap_or_default();
        while !queue.is_empty() {
            let effect = queue.remove(0);
            self.effects.push(effect.clone());
            if effect["kind"] != "http" || (self.hold_saves && effect["method"] == "PATCH") {
                continue;
            }
            let Some((status, body)) = self.answer_of(&effect) else {
                continue;
            };
            let answer = json!({"kind": "answer", "id": effect["id"],
                "result": {"status": status, "body": body, "headers":
                    {"Content-Type": "application/vnd.api+json"}}});
            self.steps
                .push(json!({"input": answer.clone(), "expect": {},
                    "note": format!("{} {}", effect["method"].as_str().unwrap_or_default(),
                        effect["path"].as_str().unwrap_or_default())}));
            let output = self.core.handle(&answer, Some(NOW)).to_json();
            queue.extend(output["effects"].as_array().cloned().unwrap_or_default());
        }
        self.effects[start..].to_vec()
    }

    fn event(&mut self, node: &str, name: &str, payload: Value) -> Vec<Value> {
        let generation = self.core.tree("s1").expect("the session")["generation"].clone();
        self.send(
            name,
            json!({"kind": "event", "session": "s1", "generation": generation,
                "node": node, "name": name, "payload": payload}),
        )
    }

    /// The host's report of a changed address.
    fn address(&mut self, query: Value) -> Vec<Value> {
        self.send(
            "the address changes",
            json!({"kind": "routeQuery", "session": "s1", "query": query}),
        )
    }

    fn answer(&mut self, id: &str, confirmed: bool) -> Vec<Value> {
        self.send(
            "the user answers",
            json!({"kind": "answer", "id": id, "result": {"confirmed": confirmed}}),
        )
    }

    /// Types in the pane's editor of `field` and leaves it, which saves; the save stays in flight.
    fn save(&mut self, field: &str, text: &str) -> String {
        self.hold_saves = true;
        self.edit(field, text);
        let effects = self.event("$split-record", "commitField", json!({"field": field}));
        effects
            .iter()
            .find(|effect| effect["method"] == "PATCH")
            .unwrap_or_else(|| panic!("no save in {effects:?}"))["id"]
            .as_str()
            .expect("an id")
            .to_owned()
    }

    /// The server's answer to the save in flight.
    fn reply(&mut self, id: &str, status: u16, body: Value) -> Vec<Value> {
        self.send(
            "the save is answered",
            json!({"kind": "answer", "id": id, "result": {"status": status, "body": body,
                "headers": {"Content-Type": "application/vnd.api+json"}}}),
        )
    }

    fn root(&self) -> Value {
        self.core.tree("s1").expect("the session")["root"].clone()
    }

    fn find(&self, id: &str) -> Option<Value> {
        fn walk(node: &Value, id: &str) -> Option<Value> {
            if node["id"] == id {
                return Some(node.clone());
            }
            node["slots"]
                .as_object()?
                .values()
                .flat_map(|children| children.as_array().into_iter().flatten())
                .find_map(|child| walk(child, id))
        }
        walk(&self.root(), id)
    }

    fn model(&self, id: &str) -> Value {
        self.find(id)
            .map_or(Value::Null, |node| node["model"].clone())
    }

    /// Types in the pane's inline editor of `field`, and leaves it unsaved.
    fn edit(&mut self, field: &str, text: &str) {
        self.event("$split-record", "editField", json!({"field": field}));
        self.event(
            "$split-record",
            "fieldChange",
            json!({"field": field, "value": text}),
        );
    }

    /// The list's id: `page` on a route.
    fn list(&self) -> Value {
        self.model("page")
    }
}

fn reads<'a>(effects: &'a [Value], path: &str) -> Vec<&'a Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "http" && effect["path"] == path)
        .collect()
}

fn queries(effects: &[Value]) -> Vec<Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "routeQuery")
        .map(|effect| effect["query"].clone())
        .collect()
}

fn confirm_of(effects: &[Value]) -> String {
    effects
        .iter()
        .find(|effect| effect["kind"] == "confirm")
        .unwrap_or_else(|| panic!("no question in {effects:?}"))["id"]
        .as_str()
        .expect("an id")
        .to_owned()
}

/// R22, R25, R26: the list is the primary pane, the generated record page the detail, and
/// the chosen row is in the address.
#[test]
fn split_composes_list_and_record() {
    let mut page = Harness::route(json!({}));
    assert_eq!(page.list()["mode"]["value"], "table");
    let effects = page.event("page", "mode", json!({"mode": "split"}));
    assert_eq!(queries(&effects), [json!({"mode": "split"})], "{effects:?}");
    let split = page.find("$split").expect("the split view");
    assert_eq!(split["key"], "kn.split-view");
    assert_eq!(split["slots"]["primary"][0]["id"], "page");
    // Nothing is chosen, so nothing is read.
    assert!(reads(&page.effects, "/api/items/r1").is_empty());
    let effects = page.event("page", "open", json!({"key": "r2"}));
    assert_eq!(reads(&effects, "/api/items/r2").len(), 1, "{effects:?}");
    assert_eq!(queries(&effects), [json!({"mode": "split", "row": "r2"})]);
    let record = page.model("$split-record");
    assert_eq!(record["title"], "Item r2", "{record}");
    assert_eq!(record["rail"], false);
    let pager = page.model("$split-pager");
    assert_eq!(pager["position"], "2 of 3");
    assert_eq!(pager["fullPage"]["label"], "Open full page");
    assert_eq!(pager["fullPage"]["link"]["route"], "items.detail");
    assert_eq!(pager["fullPage"]["link"]["params"]["id"], "r2");
    // Next moves the record and its address, and reads no list.
    let effects = page.event("$split-pager", "next", json!({}));
    assert_eq!(queries(&effects), [json!({"mode": "split", "row": "r3"})]);
    assert!(reads(&effects, "/api/items").is_empty(), "{effects:?}");
    // Open full page is the record's route.
    let effects = page.event("$split-pager", "open", json!({}));
    assert!(
        effects.iter().any(|effect| effect["kind"] == "navigate"),
        "{effects:?}"
    );
    // Back to the table: the record leaves the address with the mode.
    let effects = page.event("page", "mode", json!({"mode": "table"}));
    assert_eq!(queries(&effects), [json!({"mode": "table"})], "{effects:?}");
    assert!(page.find("$split").is_none());
    assert_eq!(
        page.find("page").expect("the list")["key"],
        "kn.record-list"
    );
    // And split again: the composition is made anew.
    page.event("page", "mode", json!({"mode": "split"}));
    assert_eq!(page.model("$split")["selected"], false);
}

/// R26: an address with its record opens both; one the caller cannot read is not found; another
/// record in the address is shown without a list read.
#[test]
fn split_opens_from_its_address() {
    let mut page = Harness::route(json!({"mode": "split", "row": "r2"}));
    assert_eq!(page.model("$split-record")["title"], "Item r2");
    assert!(queries(&page.effects).is_empty(), "{:?}", page.effects);
    let effects = page.address(json!({"mode": "split", "row": "r3"}));
    assert!(reads(&effects, "/api/items").is_empty(), "{effects:?}");
    assert_eq!(page.model("$split-record")["title"], "Item r3");
    page.address(json!({"mode": "split"}));
    assert_eq!(page.model("$split")["selected"], false);
    let missing = Harness::route(json!({"mode": "split", "row": "gone"}));
    let model = missing.model("$split-record");
    assert_eq!(model["status"], "error", "{model}");
    assert_eq!(model["error"]["status"], 404, "{model}");
}

/// R23: the display value, the stage's badge, then the named fields or the first visible columns.
#[test]
fn split_line_fields() {
    let page = Harness::route(json!({"mode": "split"}));
    let row = page.list()["body"]["cards"][0].clone();
    assert_eq!(row["title"], "Item r1", "{row}");
    assert_eq!(row["badge"]["text"], "New", "{row}");
    let labels = |row: &Value| -> Vec<String> {
        row["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| line["label"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(labels(&row), ["Amount", "Due", "City"]);
    let mut page = Harness::new();
    page.views = vec![json!({"type": "list-views", "id": "v1", "attributes": {
        "name": "work", "displayName": "Work", "isDefault": true, "mode": "split",
        "modeConfig": {"split": {"lineFields": ["note", "amount"]}}}})];
    page.open(route_target(json!({})));
    assert_eq!(page.list()["mode"]["value"], "split");
    assert_eq!(labels(&page.list()["body"]["cards"][0]), ["Note", "Amount"]);
}

/// R27: never a split in a split view or a drawer, nor for a list that writes a selection.
#[test]
fn split_is_not_offered_inside_a_split_or_drawer() {
    let node = |id: &str, key: &str, version: &str, props: Value, slots: Value| {
        json!({"kind": "component", "id": id, "type": key, "componentVersion": version,
            "props": props, "slots": slots, "events": {}})
    };
    let catalog = catalog();
    let version = |key: &str| {
        catalog
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["key"] == key)
            .and_then(|entry| entry["version"].as_str())
            .expect("a version")
            .to_owned()
    };
    let offered = |nodes: Value| {
        let mut page = Harness::new();
        page.open(json!({"definition": {"schemaVersion": 1,
            "state": {"chosen": {"default": null,
                "schema": {"type": ["string", "null"], "maxLength": 64}}},
            "sources": {}, "actions": {}, "nodes": nodes},
            "name": "t.page", "params": {}, "query": {"mode": "split"}}));
        let list = page.model("list");
        let modes: Vec<Value> = list["mode"]["options"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|option| option["value"].clone())
            .collect();
        assert!(!modes.is_empty(), "{list}");
        (
            modes.contains(&json!("split")),
            list["mode"]["value"].clone(),
        )
    };
    let list = |props: Value| {
        node(
            "list",
            "kn.record-list",
            &version("kn.record-list"),
            list_target(props),
            json!({}),
        )
    };
    assert_eq!(offered(json!([list(json!({}))])), (true, json!("split")));
    assert_eq!(
        offered(json!([list(json!({"selectState": "chosen"}))])),
        (false, json!("table"))
    );
    assert_eq!(
        offered(json!([node(
            "split",
            "kn.split-view",
            &version("kn.split-view"),
            json!({"selectionState": "chosen"}),
            json!({"primary": [list(json!({}))], "detail": []})
        )])),
        (false, json!("table"))
    );
}

/// R28: no selection column, and what was selected is let go.
#[test]
fn split_has_no_selection_column() {
    let mut page = Harness::route(json!({}));
    page.event("page", "select", json!({"key": "r1", "selected": true}));
    page.event("page", "mode", json!({"mode": "split"}));
    let list = page.list();
    assert!(list.get("selection").is_none(), "{list}");
    assert!(list.get("columnChooser").is_none(), "{list}");
    page.event("page", "mode", json!({"mode": "table"}));
    assert_ne!(page.list()["selection"]["count"], 1);
}

/// R29: unsaved work in the pane asks before another row, a mode change and an address change.
#[test]
fn split_asks_before_unsaved_work_is_lost() {
    let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
    page.edit("note", "Changed");
    let id = confirm_of(&page.event("page", "open", json!({"key": "r2"})));
    page.answer(&id, false);
    assert_eq!(page.model("$split-record")["title"], "Item r1");
    // The mode: kept on No, left on Yes.
    let effects = page.event("page", "mode", json!({"mode": "table"}));
    assert!(queries(&effects).is_empty(), "{effects:?}");
    page.answer(&confirm_of(&effects), false);
    assert!(page.find("$split").is_some());
    // The address: put back while the question stands.
    let effects = page.address(json!({"mode": "split", "row": "r3"}));
    assert_eq!(
        queries(&effects),
        [json!({"mode": "split", "row": "r1"})],
        "{effects:?}"
    );
    let id = confirm_of(&effects);
    page.address(json!({"mode": "split", "row": "r1"}));
    let effects = page.answer(&id, true);
    assert_eq!(queries(&effects), [json!({"mode": "split", "row": "r3"})]);
    assert_eq!(page.model("$split-record")["title"], "Item r3");
    page.edit("note", "Again");
    let id = confirm_of(&page.event("page", "mode", json!({"mode": "table"})));
    page.answer(&id, true);
    assert!(page.find("$split").is_none());
    assert_eq!(page.list()["mode"]["value"], "table");
}

fn asks(effects: &[Value]) -> bool {
    effects.iter().any(|effect| effect["kind"] == "confirm")
}

fn saved(id: &str) -> Value {
    json!({"data": record(id)})
}

fn refused() -> Value {
    json!({"errors": [{"status": "422", "code": "VALIDATION_FAILED", "detail": "Too long",
        "source": {"pointer": "/data/attributes/note"}}]})
}

/// P8/28 R8a: a move made while an inline edit saves waits for the answer and asks nothing when
/// the save succeeds, whichever way the user moves.
#[test]
fn split_move_waits_for_the_save() {
    let open = || Harness::route(json!({"mode": "split", "row": "r1"}));
    let shown = |page: &Harness| page.model("$split-record")["title"].clone();
    // Next.
    let mut page = open();
    let id = page.save("note", "Changed");
    let effects = page.event("$split-pager", "next", json!({}));
    assert!(!asks(&effects), "{effects:?}");
    assert_eq!(shown(&page), "Item r1");
    let effects = page.reply(&id, 200, saved("r1"));
    assert!(!asks(&effects), "{effects:?}");
    assert_eq!(shown(&page), "Item r2");
    // It moved once: a later save moves nothing.
    let id = page.save("note", "Again");
    page.reply(&id, 200, saved("r2"));
    assert_eq!(shown(&page), "Item r2");
    // The last of two moves counts.
    let id = page.save("note", "More");
    page.event("$split-pager", "previous", json!({}));
    page.event("page", "open", json!({"key": "r3"}));
    page.reply(&id, 200, saved("r2"));
    assert_eq!(shown(&page), "Item r3");
    // The mode, and the address.
    let mut page = open();
    let id = page.save("note", "Changed");
    let effects = page.event("page", "mode", json!({"mode": "table"}));
    assert!(!asks(&effects) && page.find("$split").is_some());
    page.reply(&id, 200, saved("r1"));
    assert!(page.find("$split").is_none());
    let mut page = open();
    let id = page.save("note", "Changed");
    let effects = page.address(json!({"mode": "split", "row": "r3"}));
    assert!(!asks(&effects), "{effects:?}");
    assert_eq!(queries(&effects), [json!({"mode": "split", "row": "r1"})]);
    page.address(json!({"mode": "split", "row": "r1"}));
    let effects = page.reply(&id, 200, saved("r1"));
    assert_eq!(queries(&effects), [json!({"mode": "split", "row": "r3"})]);
    assert_eq!(shown(&page), "Item r3");
}

/// P8/28 R8a, p8/30 R14: the step reaches the row the user stepped to, though the write took the
/// saved record out of the list before its answer, and it turns the page after the save.
#[test]
fn split_step_after_a_save_finds_its_row() {
    let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
    let id = page.save("note", "Changed");
    page.event("$split-pager", "next", json!({}));
    page.ids.remove(0);
    let effects = page.send(
        "the write is announced before it is answered",
        json!({"kind": "realtime", "frame": {"type": "record.changed", "collection": "items",
            "recordId": "r1"}}),
    );
    assert_eq!(reads(&effects, "/api/items").len(), 1, "{effects:?}");
    assert_eq!(
        page.model("$split-pager")["position"],
        "blocks.recordPager.positionGone"
    );
    page.reply(&id, 200, saved("r1"));
    assert_eq!(page.model("$split-record")["title"], "Item r2");
    let mut page = Harness::new();
    page.page_size = 2;
    page.open(route_target(json!({"mode": "split", "row": "r2"})));
    let id = page.save("note", "Changed");
    page.event("$split-pager", "next", json!({}));
    assert_eq!(page.model("$split-record")["title"], "Item r2");
    page.reply(&id, 200, saved("r2"));
    assert_eq!(page.model("$split-record")["title"], "Item r3");
    assert_eq!(page.model("$split-pager")["position"], "3 of 3");
    assert_eq!(page.model("$split-pager")["busy"], false);
}

/// P8/28 R8a: a refused save keeps the record. The field's error or the conflict dialog takes the
/// place of the question; a refusal shown only as a toast asks.
#[test]
fn split_move_stops_at_a_refused_save() {
    let start = |status: u16, body: Value| {
        let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
        let id = page.save("note", "Changed");
        page.event("$split-pager", "next", json!({}));
        let effects = page.reply(&id, status, body);
        assert_eq!(page.model("$split-record")["title"], "Item r1");
        (page, effects)
    };
    let (mut page, effects) = start(422, refused());
    assert!(!asks(&effects), "{effects:?}");
    // The move is gone: a corrected save stays, and a new move asks about the refused edit.
    let id = confirm_of(&page.event("$split-pager", "next", json!({})));
    page.answer(&id, false);
    let id = page.save("note", "Short");
    page.reply(&id, 200, saved("r1"));
    assert_eq!(page.model("$split-record")["title"], "Item r1");
    let (_, effects) = start(
        409,
        json!({"errors": [{"status": "409", "code": "STALE_WRITE"}]}),
    );
    assert!(!asks(&effects), "{effects:?}");
    let (mut page, effects) = start(
        500,
        json!({"errors": [{"status": "500", "code": "INTERNAL"}]}),
    );
    page.answer(&confirm_of(&effects), true);
    assert_eq!(page.model("$split-record")["title"], "Item r2");
}

/// P8/28 R8a: only the value being saved waits; what is typed after it asks.
#[test]
fn split_typing_during_a_save_asks() {
    let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
    page.save("note", "Changed");
    page.event(
        "$split-record",
        "fieldChange",
        json!({"field": "note", "value": "Changed more"}),
    );
    assert!(asks(&page.event("$split-pager", "next", json!({}))));
}

fn pending(extra: Value) -> Value {
    let mut pending = json!({"request": "apr_1", "submittedBy": "usr_2",
        "currentStep": "Manager review", "recallable": false, "cancellable": false,
        "locked": {"update": true, "delete": true}});
    for (name, value) in extra.as_object().into_iter().flatten() {
        pending[name] = value.clone();
    }
    json!({"submittable": false, "pending": pending})
}

fn keys(actions: &Value) -> Vec<&str> {
    actions
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|action| action["key"].as_str())
        .collect()
}

/// R31, R32: the strip's text, its buttons per caller, and the menu without them.
#[test]
fn approval_strip_holds_the_decision() {
    let open = |approval: Value, status: u16| {
        let mut page = Harness::new();
        page.approval = Some(approval);
        page.request_status = status;
        page.open(route_target(json!({"mode": "split", "row": "r1"})));
        page.model("$split-record")
    };
    let model = open(
        pending(json!({"assignment": "aas_1", "cancellable": true})),
        200,
    );
    let strip = &model["approval"];
    assert_eq!(strip["label"], "Waiting for approval", "{strip}");
    assert_eq!(strip["step"], "Manager review");
    assert_eq!(strip["comment"], "Over the limit");
    assert!(
        strip["asked"]
            .as_str()
            .is_some_and(|text| text.starts_with("Asked by Ada One, ")),
        "{strip}"
    );
    assert_eq!(
        keys(&strip["actions"]),
        ["core.approvals.reject", "core.approvals.approve"]
    );
    assert_eq!(strip["actions"][1]["tone"], "primary");
    let menu = keys(&model["menu"]);
    assert!(!menu.contains(&"core.approvals.approve"), "{menu:?}");
    assert!(menu.contains(&"core.approvals.cancel"), "{menu:?}");
    // The submitter recalls; a reader has no button; a refused read shows no comment.
    let model = open(pending(json!({"recallable": true})), 403);
    assert_eq!(
        keys(&model["approval"]["actions"]),
        ["core.approvals.recall"]
    );
    assert_eq!(model["approval"]["comment"], Value::Null);
    assert_eq!(model["approval"]["asked"], Value::Null);
    let model = open(pending(json!({})), 200);
    assert_eq!(model["approval"]["actions"], json!([]));
}

/// `KN_WRITE_SPLIT_FIXTURES=1` writes the inputs of these fixtures from these runs;
/// `KN_WRITE_CORE_FIXTURES=1 KN_FIXTURE=…` then records what the core answers.
#[test]
fn write_fixtures() {
    if std::env::var("KN_WRITE_SPLIT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let write = |name: &str, description: &str, page: Harness| {
        let file = json!({"catalog": catalog(), "context": context(), "description": description,
            "manifest": manifest(), "runners": ["core"], "steps": page.steps});
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = serde_json::to_string_pretty(&file).expect("json");
        std::fs::write(path, format!("{text}\n")).expect("write");
    };
    let mut page = Harness::route(json!({}));
    page.event("page", "mode", json!({"mode": "split"}));
    page.event("page", "open", json!({"key": "r1"}));
    page.event("$split-pager", "next", json!({}));
    page.event("page", "group", json!({"field": "stage"}));
    page.event("page", "mode", json!({"mode": "table"}));
    write(
        "kn.record-list.split.json",
        "kn.record-list in split mode (kn-dev spec p8/36 R21–R28): the mode composes the list and the chosen record's generated page, a row and Next choose the record and write it to the address, grouping keeps the split, and Table takes it apart.",
        page,
    );
    let mut page = Harness::route(json!({"mode": "split", "row": "r2"}));
    page.address(json!({"mode": "split", "row": "r3"}));
    page.edit("note", "Changed");
    let id = confirm_of(&page.address(json!({"mode": "split", "row": "gone"})));
    page.address(json!({"mode": "split", "row": "r3"}));
    page.answer(&id, true);
    page.address(json!({"mode": "split"}));
    write(
        "kn.record-list.split-route.json",
        "A split list's address (kn-dev spec p8/36 R26, R29): it opens with its record, another row in it is shown without a list read, unsaved work asks and holds the old address until the answer, an unreadable id is not found, and no row is nothing chosen.",
        page,
    );
    let saving = || {
        let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
        let id = page.save("note", "Changed");
        page.event("$split-pager", "next", json!({}));
        (page, id)
    };
    let (mut page, id) = saving();
    page.reply(&id, 200, saved("r1"));
    write(
        "kn.record-list.split-save.json",
        "Next while an inline edit saves (kn-dev spec p8/28 R8a): no question; the pane keeps its record until the save is answered, then shows the next one.",
        page,
    );
    let (mut page, id) = saving();
    page.reply(&id, 422, refused());
    let id = confirm_of(&page.event("$split-pager", "next", json!({})));
    page.answer(&id, true);
    write(
        "kn.record-list.split-save-refused.json",
        "Next while an inline edit saves, and the save is refused (kn-dev spec p8/28 R8a): the pane stays and the field shows the error; Next again asks, and Discard goes on.",
        page,
    );
    let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
    let id = page.save("city", "Oslo");
    page.event("$split-record", "editField", json!({"field": "amount"}));
    let errors = [("/data/attributes/due", "Must be later")];
    page.reply(&id, 422, refusal("VALIDATION_RULE_FAILED", &errors));
    let id = page.save("city", "Oslo");
    page.event("$split-record", "editField", json!({"field": "amount"}));
    page.reply(&id, 200, saved("r1"));
    page.edit("amount", "abc");
    page.event("$split-record", "commitField", json!({"field": "amount"}));
    let id = confirm_of(&page.event("$split-record", "editField", json!({"field": "note"})));
    page.answer(&id, true);
    write(
        "kn.record-list.split-edits.json",
        "One inline edit at a time (kn-dev spec p8/28 R8b): a refusal about another field shows at the open one, and the field opened meanwhile does not take its place; opened during a save that succeeds, it opens on the record read again; text the field refuses asks before another edit.",
        page,
    );
    let mut page = Harness::new();
    page.approval = Some(pending(json!({"assignment": "aas_1", "cancellable": true})));
    page.open(json!({"component": {"key": "kn.record-detail", "props": {
        "collection": "items", "id": "r1",
        "routes": {"list": "items.list", "edit": "items.edit"},
        "actions": ["core.approvals.submit", "core.approvals.approve", "core.approvals.reject",
            "core.approvals.recall", "core.approvals.cancel"]}},
        "params": {}, "query": {}}));
    page.event("page", "action", json!({"key": "core.approvals.approve"}));
    page.approval = Some(pending(json!({"recallable": true})));
    page.event("page", "retry", json!({}));
    page.approval = Some(json!({"submittable": true, "pending": null}));
    page.event("page", "retry", json!({}));
    write(
        "kn.record-detail.approval-strip.json",
        "The approval strip (kn-dev spec p8/36 R31–R33): what waits, who asked, when and why; Reject and Approve for the approver, out of the menu; Recall for a submitter; and nothing once no request is pending.",
        page,
    );
}

/// The open inline editor of the pane: `(field, value, error)`.
fn editor(page: &Harness) -> Option<(String, Value, Value)> {
    fn walk(value: &Value) -> Option<(String, Value, Value)> {
        match value {
            Value::Object(map) => {
                if let (Some(Value::String(field)), Some(editing)) = (
                    map.get("field"),
                    map.get("editing").filter(|editing| editing.is_object()),
                ) {
                    return Some((
                        field.clone(),
                        editing["value"].clone(),
                        editing["error"].clone(),
                    ));
                }
                map.values().find_map(walk)
            }
            Value::Array(items) => items.iter().find_map(walk),
            _ => None,
        }
    }
    walk(&page.model("$split-record"))
}

fn refusal(code: &str, errors: &[(&str, &str)]) -> Value {
    let errors: Vec<Value> = errors
        .iter()
        .map(|(pointer, detail)| {
            json!({"status": "422", "code": code, "detail": detail,
                "source": {"pointer": pointer}})
        })
        .collect();
    json!({"errors": errors})
}

/// P8/28 R8b: a refusal always shows at the open field, whichever field or record it names, and
/// the block goes on working.
#[test]
fn inline_refusal_of_another_field_shows_at_the_open_one() {
    let open = || Harness::route(json!({"mode": "split", "row": "r1"}));
    for (errors, shown) in [
        (vec![("/data/attributes/city", "Too long")], "Too long"),
        // A rule whose `errorField` is another field.
        (
            vec![("/data/attributes/due", "Must be later")],
            "Due: Must be later",
        ),
        // A rule with no `errorField` (p2/26 C2), and a field the caller does not know.
        (vec![("/data/attributes/_record", "Not now")], "Not now"),
        (vec![("/data/attributes/hidden", "Not this")], "Not this"),
        // The open field's own message comes first.
        (
            vec![
                ("/data/attributes/amount", "Too high"),
                ("/data/attributes/city", "Too long"),
            ],
            "Too long Amount: Too high",
        ),
    ] {
        let mut page = open();
        let id = page.save("city", "Oslo");
        page.reply(&id, 422, refusal("VALIDATION_RULE_FAILED", &errors));
        assert_eq!(
            editor(&page),
            Some(("city".to_owned(), json!("Oslo"), json!(shown))),
            "{errors:?}"
        );
        // The editor still answers.
        page.event("$split-record", "cancelField", json!({"field": "city"}));
        assert_eq!(editor(&page), None);
    }
}

/// P8/28 R8b: a field opened while another saves waits for the answer, and opens on the record
/// read after it. The last one asked for counts.
#[test]
fn inline_edit_opened_during_a_save_waits() {
    let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
    let id = page.save("note", "Changed");
    page.event("$split-record", "editField", json!({"field": "amount"}));
    let effects = page.event("$split-record", "editField", json!({"field": "city"}));
    assert!(!asks(&effects), "{effects:?}");
    assert_eq!(editor(&page).map(|open| open.0).as_deref(), Some("note"));
    let effects = page.reply(&id, 200, saved("r1"));
    assert_eq!(reads(&effects, "/api/items/r1").len(), 1, "{effects:?}");
    assert_eq!(
        editor(&page),
        Some(("city".to_owned(), json!("Lund"), Value::Null))
    );
    // It waited once: a later save opens nothing.
    page.event("$split-record", "cancelField", json!({"field": "city"}));
    let id = page.save("note", "Again");
    page.reply(&id, 200, saved("r1"));
    assert_eq!(editor(&page), None);
}

/// P8/28 R8b: a refused save keeps its own editor and text; the waiting edit does not open, then
/// or after a later save.
#[test]
fn inline_refusal_keeps_its_editor_over_the_waiting_one() {
    for (status, body) in [
        (422, refused()),
        (
            500,
            json!({"errors": [{"status": "500", "detail": "Down"}]}),
        ),
    ] {
        let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
        let id = page.save("note", "Changed");
        page.event("$split-record", "editField", json!({"field": "city"}));
        page.reply(&id, status, body);
        let (field, value, _) = editor(&page).expect("the refused edit stays");
        assert_eq!((field.as_str(), value), ("note", json!("Changed")));
        let effects = page.event("$split-record", "commitField", json!({"field": "note"}));
        let id = effects
            .iter()
            .find(|effect| effect["method"] == "PATCH")
            .expect("a second save")["id"]
            .as_str()
            .expect("an id")
            .to_owned();
        page.reply(&id, 200, saved("r1"));
        assert_eq!(editor(&page), None);
    }
}

/// P8/28 R8b: text the field refuses is not dropped by opening another field: the user is asked.
#[test]
fn inline_text_not_saved_asks_before_another_edit() {
    let mut page = Harness::route(json!({"mode": "split", "row": "r1"}));
    page.edit("amount", "abc");
    page.event("$split-record", "commitField", json!({"field": "amount"}));
    // The open field again changes nothing.
    page.event("$split-record", "editField", json!({"field": "amount"}));
    let kept = editor(&page).expect("the editor");
    assert_eq!((kept.0.as_str(), &kept.1), ("amount", &json!("abc")));
    let effects = page.event("$split-record", "editField", json!({"field": "city"}));
    let question = confirm_of(&effects);
    assert_eq!(editor(&page), Some(kept.clone()));
    page.answer(&question, false);
    assert_eq!(editor(&page), Some(kept));
    let effects = page.event("$split-record", "editField", json!({"field": "city"}));
    page.answer(&confirm_of(&effects), true);
    assert_eq!(
        editor(&page),
        Some(("city".to_owned(), json!("Lund"), Value::Null))
    );
    // An edit with no change gives way at once.
    let effects = page.event("$split-record", "editField", json!({"field": "note"}));
    assert!(!asks(&effects), "{effects:?}");
    assert_eq!(editor(&page).map(|open| open.0).as_deref(), Some("note"));
}
