//! Kn-dev spec p8/30 R4–R10, R16: the pager over a split view's list, against a server that pages
//! `items` two at a time.

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{catalog as base_catalog, definition, list, manifest};

const NOW: &str = "2026-03-31T12:00:00Z";

fn fixture(path: &str) -> Value {
    let full = format!(
        "{}/../../../kn-protocol/ui/conformance/render/{path}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(full).expect("fixture")).expect("json")
}

fn entry(path: &str, key: &str) -> Value {
    fixture(path)["catalog"]
        .as_array()
        .expect("catalog")
        .iter()
        .find(|entry| entry["key"] == key)
        .unwrap_or_else(|| panic!("{key} in {path}"))
        .clone()
}

fn block(key: &str, slots: &[&str], props: Value) -> Value {
    json!({"key": key, "version": "1.0.0", "bundle": null, "surface": "runtime",
        "renderers": ["web", "apple"], "events": [], "a11y": {"pattern": "none"},
        "slots": slots.iter().map(|name| json!({"name": name, "multiple": true})).collect::<Vec<_>>(),
        "props": props})
}

fn catalog() -> Value {
    let mut entries = base_catalog();
    let entries = entries.as_array_mut().expect("catalog");
    entries.retain(|entry| entry["key"] != "kn.record-list");
    entries.push(entry(
        "models/kn.record-list.views-select.json",
        "kn.record-list",
    ));
    entries.push(entry("dialogs/drawer-unsaved.json", "kn.record-form"));
    entries.push(block(
        "kn.split-view",
        &["primary", "detail"],
        json!({"type": "object", "additionalProperties": false, "required": ["selectionState"],
            "properties": {"selectionState": {"type": "string", "x-kn-state": "string"},
                "detailLabel": {"type": "string"}}}),
    ));
    entries.push(block(
        "kn.record-pager",
        &[],
        json!({"type": "object", "additionalProperties": false, "required": ["selectionState"],
            "properties": {"selectionState": {"type": "string", "x-kn-state": "string"}}}),
    ));
    Value::Array(entries.clone())
}

fn node(id: &str, kind: &str, props: Value, slots: Value) -> Value {
    json!({"kind": "component", "id": id, "type": kind, "componentVersion": "1.0.0",
        "props": props, "slots": slots, "events": {}})
}

/// The pager sits beside the split view, so it is drawn with nothing chosen too; `detail` is what
/// the detail pane holds.
fn view(list_props: Value, detail: Vec<Value>) -> Value {
    let mut props = json!({"collection": "items", "selectState": "chosen",
        "routes": {"list": "items.list", "detail": "items.detail"}});
    for (name, value) in list_props.as_object().into_iter().flatten() {
        props[name] = value.clone();
    }
    json!({"schemaVersion": 1,
        "state": {"chosen": {"default": null, "schema": {"type": ["string", "null"], "maxLength": 64}}},
        "sources": {}, "actions": {},
        "nodes": [
            node("split", "kn.split-view", json!({"selectionState": "chosen"}), json!({
                "primary": [node("list", "kn.record-list", props, json!({}))],
                "detail": detail})),
            node("pager", "kn.record-pager", json!({"selectionState": "chosen"}), json!({}))]})
}

fn form() -> Value {
    node(
        "form",
        "kn.record-form",
        json!({"collection": "items", "id": {"$state": "chosen"}, "routes": {"list": "items.list"}}),
        json!({}),
    )
}

/// A server of `items`: records `r1`…, pages of two.
struct Harness {
    core: UiCore,
    ids: Vec<String>,
    /// Status of the next list read; 200 by default.
    list_status: u16,
    /// A record the next `PATCH` takes out of the queue.
    leaves_on_write: Option<String>,
    effects: Vec<Value>,
    /// Every input handed to the core, for the recorded fixtures.
    steps: Vec<Value>,
}

fn record(id: &str) -> Value {
    json!({"type": "items", "id": id, "attributes": {"title": format!("Item {id}"),
        "createdAt": "2026-03-01T08:00:00Z"}, "relationships": {}})
}

impl Harness {
    fn open(count: usize, list_props: Value, detail: Vec<Value>) -> Self {
        let mut manifest = manifest();
        manifest["routes"] = json!([
            {"area": "app", "name": "items.list", "path": "/items", "permissions": [],
             "target": {"kind": "component", "params": {"collection": "items"}, "ref": "kn.record-list"}}]);
        let context = json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
            "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
        let mut harness = Self {
            core: UiCore::new(&catalog(), manifest, context),
            ids: (1..=count).map(|n| format!("r{n}")).collect(),
            list_status: 200,
            leaves_on_write: None,
            effects: Vec::new(),
            steps: Vec::new(),
        };
        harness.send(json!({"kind": "open", "sizeClass": "regular",
            "target": {"definition": view(list_props, detail), "name": "t.queue", "params": {}}}));
        harness
    }

    fn answer_of(&self, effect: &Value) -> Option<(u16, Value)> {
        let path = effect["path"].as_str().unwrap_or_default();
        let query: Vec<(&str, &str)> = effect["query"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pair| Some((pair[0].as_str()?, pair[1].as_str()?)))
            .collect();
        if path == "/api/items" && effect["method"] == "GET" {
            if self.list_status != 200 {
                return Some((self.list_status, json!({"errors": [{"code": "INTERNAL"}]})));
            }
            let number: usize = query
                .iter()
                .find(|(name, _)| *name == "page[number]")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(1);
            let total = self.ids.len();
            let rows: Vec<Value> = self
                .ids
                .iter()
                .skip((number - 1) * 2)
                .take(2)
                .map(|id| record(id))
                .collect();
            return Some((
                200,
                json!({"data": rows, "meta": {"page": {"number": number, "size": 2,
                    "total": total, "totalPages": total.div_ceil(2)}}}),
            ));
        }
        if let Some(id) = path.strip_prefix("/api/items/") {
            return Some((200, json!({"data": record(id)})));
        }
        if path == "/api/collection-definitions/items" {
            return Some((200, definition(json!([]))));
        }
        if path == "/api/field-types" {
            return Some(list(
                vec![json!({"type": "field-types", "id": "STRING",
                    "attributes": {"key": "STRING", "renderer": "text", "storageType": "text"}})],
                None,
            ));
        }
        None
    }

    fn send(&mut self, input: Value) -> Vec<Value> {
        let start = self.effects.len();
        self.steps
            .push(json!({"input": input.clone(), "expect": {}}));
        let output = self.core.handle(&input, Some(NOW)).to_json();
        let mut queue: Vec<Value> = output["effects"].as_array().cloned().unwrap_or_default();
        while !queue.is_empty() {
            let effect = queue.remove(0);
            self.effects.push(effect.clone());
            if effect["kind"] != "http" {
                continue;
            }
            if effect["method"] == "PATCH"
                && let Some(gone) = self.leaves_on_write.take()
            {
                self.ids.retain(|id| *id != gone);
            }
            let Some((status, body)) = self.answer_of(&effect) else {
                continue;
            };
            let answer = json!({"kind": "answer", "id": effect["id"],
                "result": {"status": status, "body": body, "headers": {}}});
            self.steps
                .push(json!({"input": answer.clone(), "expect": {}}));
            let output = self.core.handle(&answer, Some(NOW)).to_json();
            queue.extend(output["effects"].as_array().cloned().unwrap_or_default());
        }
        self.effects[start..].to_vec()
    }

    fn event(&mut self, id: &str, name: &str, payload: Value) -> Vec<Value> {
        let generation = self.core.tree("s1").expect("the session")["generation"].clone();
        self.send(
            json!({"kind": "event", "session": "s1", "generation": generation,
            "node": id, "name": name, "payload": payload}),
        )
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
        walk(&self.core.tree("s1")?["root"], id)
    }

    fn pager(&self) -> Value {
        self.find("pager")
            .map_or(Value::Null, |node| node["model"].clone())
    }

    fn chosen(&self) -> Value {
        self.find("list")
            .and_then(|node| {
                node["model"]["rows"]
                    .as_array()?
                    .iter()
                    .find(|row| row["selected"] == true)
                    .map(|row| row["key"].clone())
            })
            .unwrap_or(Value::Null)
    }

    fn press(&mut self, name: &str) -> Vec<Value> {
        self.event("pager", name, json!({}))
    }
}

fn off(model: &Value, button: &str) -> bool {
    model[button]["disabled"] == true
}

fn list_reads(effects: &[Value]) -> Vec<&Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "http" && effect["path"] == "/api/items")
        .collect()
}

#[test]
fn position() {
    let mut page = Harness::open(5, json!({}), vec![]);
    let model = page.pager();
    // R5: with no selection, Next selects the first row and Previous is off.
    assert_eq!(
        model["position"], "blocks.recordPager.positionGone",
        "{model}"
    );
    assert!(off(&model, "previous") && !off(&model, "next"));
    assert_eq!(model["keys"], json!({"next": "j", "previous": "k"}));
    let effects = page.press("next");
    assert_eq!(page.chosen(), "r1");
    assert!(list_reads(&effects).is_empty(), "{effects:?}");
    let model = page.pager();
    assert_eq!(model["position"], "blocks.recordPager.position");
    assert_eq!(model["announce"], "blocks.recordPager.announce");
}

#[test]
fn step_in_page() {
    let mut page = Harness::open(5, json!({}), vec![]);
    page.press("next");
    // R6: the neighbour of the same page is written with no read by the pager.
    let effects = page.press("next");
    assert_eq!(page.chosen(), "r2");
    assert!(list_reads(&effects).is_empty(), "{effects:?}");
    page.press("previous");
    assert_eq!(page.chosen(), "r1");
    // A row click is a choice too, with no announcement of its own.
    page.event("list", "open", json!({"key": "r2"}));
    assert!(page.pager().get("announce").is_none(), "{}", page.pager());
}

#[test]
fn page_turn() {
    let mut page = Harness::open(5, json!({}), vec![]);
    page.press("next");
    page.press("next");
    // R7: the end of the page turns the list and selects the first row.
    let effects = page.press("next");
    assert_eq!(list_reads(&effects).len(), 1, "{effects:?}");
    assert_eq!(page.chosen(), "r3");
    assert_eq!(page.pager()["busy"], false);
    // Previous turns back and selects the last.
    page.press("previous");
    assert_eq!(page.chosen(), "r2");
}

#[test]
fn ends() {
    let mut page = Harness::open(3, json!({}), vec![]);
    page.press("next");
    assert!(off(&page.pager(), "previous"));
    page.press("previous");
    assert_eq!(page.chosen(), "r1");
    page.press("next");
    page.press("next");
    assert_eq!(page.chosen(), "r3");
    assert!(off(&page.pager(), "next") && !off(&page.pager(), "previous"));
}

/// R9, R16: the record leaves the queue on a write's re-read; Next takes the one that moved up.
#[test]
fn record_left_list() {
    let mut page = Harness::open(5, json!({}), vec![form()]);
    page.press("next");
    page.press("next");
    assert_eq!(page.chosen(), "r2");
    page.leaves_on_write = Some("r2".to_owned());
    page.event("form", "change", json!({"field": "title", "value": "Done"}));
    let effects = page.event("form", "submit", json!({}));
    assert!(
        effects.iter().any(|effect| effect["method"] == "PATCH"),
        "{effects:?}"
    );
    // R16: the list reads again after the write, with no realtime frame.
    assert!(!list_reads(&effects).is_empty(), "{effects:?}");
    let model = page.pager();
    assert_eq!(
        model["position"], "blocks.recordPager.positionGone",
        "{model}"
    );
    assert!(!off(&model, "next") && !off(&model, "previous"), "{model}");
    page.press("next");
    assert_eq!(page.chosen(), "r3");
}

#[test]
fn record_left_the_last_page() {
    let mut page = Harness::open(3, json!({}), vec![form()]);
    for _ in 0..3 {
        page.press("next");
    }
    assert_eq!(page.chosen(), "r3");
    page.ids.pop();
    page.event("list", "retryList", json!({}));
    let model = page.pager();
    assert!(off(&model, "next") && !off(&model, "previous"), "{model}");
    page.press("previous");
    assert_eq!(page.chosen(), "r2");
}

#[test]
fn empty() {
    let page = Harness::open(0, json!({}), vec![]);
    let model = page.pager();
    assert!(off(&model, "next") && off(&model, "previous"), "{model}");
}

#[test]
fn read_failure() {
    let mut page = Harness::open(5, json!({}), vec![]);
    page.press("next");
    page.press("next");
    page.list_status = 500;
    let effects = page.press("next");
    assert_eq!(list_reads(&effects).len(), 1, "{effects:?}");
    // R7: the selection stays; the list shows its error and rereads the old page on retry.
    assert_eq!(
        page.find("list").expect("list")["model"]["list"]["status"],
        "error"
    );
    assert_eq!(page.pager()["busy"], false);
    page.list_status = 200;
    let effects = page.event("list", "retryList", json!({}));
    let read = list_reads(&effects);
    assert!(
        read[0]["query"]
            .as_array()
            .expect("query")
            .contains(&json!(["page[number]", "1"])),
        "{read:?}"
    );
    assert_eq!(page.chosen(), "r2");
}

#[test]
fn disabled_in_unordered_modes() {
    let page = Harness::open(3, json!({"hierarchy": "tree"}), vec![]);
    let model = page.pager();
    assert!(off(&model, "next") && off(&model, "previous"), "{model}");
    assert_eq!(model["reason"], "blocks.recordPager.unordered");
    assert!(model.get("position").is_none());
}

fn confirm_of(effects: &[Value]) -> Value {
    let confirms: Vec<&Value> = effects
        .iter()
        .filter(|effect| effect["kind"] == "confirm")
        .collect();
    assert_eq!(confirms.len(), 1, "{effects:?}");
    assert_eq!(confirms[0]["prompt"]["testId"], "unsaved");
    confirms[0]["id"].clone()
}

impl Harness {
    fn answer(&mut self, id: &Value, confirmed: bool) -> Vec<Value> {
        self.send(json!({"kind": "answer", "id": id, "result": {"confirmed": confirmed}}))
    }

    fn typed(&self) -> Value {
        self.find("form").expect("the form")["model"]["fields"][0]["value"].clone()
    }

    fn type_in_form(&mut self) {
        self.event(
            "form",
            "change",
            json!({"field": "title", "value": "Typed"}),
        );
    }
}

/// R14: a pager step, a row choice and Back each ask before unsaved input is dropped.
#[test]
fn dirty_detail_asks_first() {
    let mut page = Harness::open(5, json!({}), vec![form()]);
    page.press("next");
    page.type_in_form();
    assert_eq!(page.find("split").expect("split")["model"]["unsaved"], true);
    // A step: Keep leaves the record and the edit.
    let id = confirm_of(&page.press("next"));
    assert_eq!(page.chosen(), "r1");
    page.answer(&id, false);
    assert_eq!((page.chosen(), page.typed()), (json!("r1"), json!("Typed")));
    // A row choice.
    let id = confirm_of(&page.event("list", "open", json!({"key": "r2"})));
    assert_eq!(page.chosen(), "r1");
    page.answer(&id, false);
    assert_eq!((page.chosen(), page.typed()), (json!("r1"), json!("Typed")));
    // Back.
    let id = confirm_of(&page.event("split", "back", json!({})));
    page.answer(&id, false);
    assert_eq!((page.chosen(), page.typed()), (json!("r1"), json!("Typed")));
    // Discard: the step happens, and the new record's form is clean.
    let id = confirm_of(&page.press("next"));
    page.answer(&id, true);
    assert_eq!(page.chosen(), "r2");
    assert_ne!(page.typed(), "Typed");
    assert_eq!(
        page.find("split").expect("split")["model"]["unsaved"],
        false
    );
    // Across the page's end: nothing turns until Discard.
    page.type_in_form();
    let effects = page.press("next");
    assert!(list_reads(&effects).is_empty(), "{effects:?}");
    let id = confirm_of(&effects);
    let effects = page.answer(&id, true);
    assert_eq!(list_reads(&effects).len(), 1, "{effects:?}");
    assert_eq!(page.chosen(), "r3");
    // Back with Discard clears the selection.
    page.type_in_form();
    let id = confirm_of(&page.event("split", "back", json!({})));
    page.answer(&id, true);
    assert_eq!(
        page.find("split").expect("split")["model"]["selected"],
        false
    );
}

/// Writes `render/models/kn.record-pager.json` (inputs only; `KN_WRITE_CORE_FIXTURES=1`
/// records what the core answers): the pager in a split view's detail pane, where a page draws it.
#[test]
fn write_fixtures() {
    if std::env::var("KN_WRITE_PAGER_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut definition = view(json!({}), Vec::new());
    let pager = definition["nodes"]
        .as_array_mut()
        .expect("nodes")
        .pop()
        .expect("pager");
    definition["nodes"][0]["slots"]["detail"] = json!([pager]);
    let keep = ["kn.record-list", "kn.split-view", "kn.record-pager"];
    let entries: Vec<Value> = catalog()
        .as_array()
        .expect("catalog")
        .iter()
        .filter(|entry| keep.contains(&entry["key"].as_str().unwrap_or_default()))
        .cloned()
        .collect();
    let mut manifest = manifest();
    manifest["messages"] = json!({
        "blocks.recordPager.announce": "Record {number} of {total}: {name}",
        "blocks.recordPager.next": "Next record",
        "blocks.recordPager.position": "{number} of {total}",
        "blocks.recordPager.positionGone": "— of {total}",
        "blocks.recordPager.previous": "Previous record",
        "blocks.splitView.back": "Back"});
    manifest["routes"] = json!([{"area": "app", "name": "items.list", "path": "/items",
        "permissions": [],
        "target": {"kind": "component", "params": {"collection": "items"}, "ref": "kn.record-list"}}]);
    let write = |path: &str, description: &str, steps: &[(&str, &str, Value)]| {
        let mut harness = Harness::open(5, json!({}), Vec::new());
        harness.core = UiCore::new(
            &Value::Array(entries.clone()),
            manifest.clone(),
            json!({"capabilities": [], "locale": "x-fixture", "now": NOW, "renderer": "web",
                "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1}),
        );
        harness.steps = Vec::new();
        harness.send(json!({"kind": "open", "sizeClass": "regular",
            "target": {"definition": definition.clone(), "name": "t.queue", "params": {}}}));
        for (node, name, payload) in steps {
            harness.event(node, name, payload.clone());
        }
        let file = json!({"catalog": entries, "context": {"capabilities": [], "locale": "x-fixture",
            "now": NOW, "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin",
            "weekStart": 1},
            "description": description, "manifest": manifest, "runners": ["core"],
            "steps": harness.steps});
        let full = format!(
            "{}/../../../kn-protocol/ui/conformance/render/{path}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = serde_json::to_string_pretty(&file).expect("json");
        std::fs::write(full, format!("{text}\n")).expect("write");
    };
    let open = ("list", "open", json!({"key": "r1"}));
    write(
        "models/kn.record-pager.json",
        "kn.record-pager (kn-dev spec p8/30 R4–R8): a row is chosen; Next steps within the page with no read, then turns the list's page and selects its first row; Previous turns back and selects the last.",
        &[
            open,
            ("pager", "next", json!({})),
            ("pager", "next", json!({})),
            ("pager", "previous", json!({})),
        ],
    );
}
