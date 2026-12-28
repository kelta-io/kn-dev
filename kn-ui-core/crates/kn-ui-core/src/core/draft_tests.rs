//! What the user typed across a rebuild of their view (kn-dev spec p2/46 R40, R40a): the drawn tree
//! kept in place, and the drafts of a closed one given back only to the same record's blocks.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::models::lines_harness as lines;

const DEFINITION: &str = "/api/collection-definitions/items";
const RECORD: &str = "/api/items/r1";
const RENDER: &str = "/api/ui-views/acme.page/render";

/// A watched view of a model fixture, whose reads the fixture's own answers serve by path.
struct View {
    core: UiCore,
    served: BTreeMap<String, Value>,
    now: String,
    watches: u64,
}

impl View {
    fn open(part: &str, edit: impl FnOnce(&mut BTreeMap<String, Value>)) -> Self {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{part}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        let steps = file["steps"].as_array().expect("steps");
        let mut served = BTreeMap::new();
        for effect in steps
            .iter()
            .flat_map(|step| step["expect"]["effects"].as_array().expect("effects"))
            .filter(|effect| effect["kind"] == "http" && effect["method"] == "GET")
        {
            if let Some(answer) = steps
                .iter()
                .find(|step| step["input"]["id"] == effect["id"])
            {
                served
                    .entry(effect["path"].as_str().unwrap_or_default().to_owned())
                    .or_insert_with(|| answer["input"]["result"].clone());
            }
        }
        edit(&mut served);
        let mut view = Self {
            core: UiCore::new(
                &file["catalog"],
                file["manifest"].clone(),
                file["context"].clone(),
            ),
            served,
            now: str_of(&file["context"], "now")
                .unwrap_or_default()
                .to_owned(),
            watches: 0,
        };
        view.send(steps[0]["input"].clone());
        view.ack();
        view
    }

    /// One input, then every read it causes; every effect on the way.
    fn send(&mut self, input: Value) -> Vec<Value> {
        let mut inputs = vec![input];
        let mut all = Vec::new();
        while let Some(input) = inputs.pop() {
            for effect in self.core.handle(&input, Some(&self.now)).effects {
                if effect["frame"]["type"] == "view.subscribe" {
                    self.watches += 1;
                }
                if effect["method"] == "GET"
                    && let Some(result) = self.served.get(str_of(&effect, "path").unwrap_or(""))
                {
                    inputs.push(json!({"kind": "answer", "id": effect["id"], "result": result}));
                }
                all.push(effect);
            }
        }
        all
    }

    fn frame(&mut self, kind: &str, reason: Option<&str>) -> Vec<Value> {
        let id = self.core.sessions[0].subscription.clone();
        self.send(json!({"kind": "realtime",
            "frame": {"type": kind, "subscriptionId": id, "reason": reason}}))
    }

    fn ack(&mut self) {
        self.frame("view.subscribed", None);
    }

    fn event(&mut self, node: &str, name: &str, payload: Value) -> Vec<Value> {
        let generation = self.core.sessions[0].generation.to_string();
        self.send(
            json!({"kind": "event", "session": "s1", "generation": generation,
            "node": node, "name": name, "payload": payload}),
        )
    }

    fn change(&mut self, node: &str, field: &str, value: &str) {
        self.event(node, "change", json!({"field": field, "value": value}));
    }

    fn local(&self, node: &str, name: &str) -> Value {
        self.core.sessions[0]
            .controller
            .as_ref()
            .and_then(|controller| controller.local(node, name))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn status(&self) -> Value {
        self.core.tree("s1").expect("a tree")["root"]["status"].clone()
    }

    /// The view closes on an access change and is admitted afresh.
    fn rebuild(&mut self) {
        self.frame("view.invalidated", Some("access"));
        assert_eq!(self.status(), "pending");
        self.ack();
        assert_eq!(self.status(), "ready");
    }
}

/// The tree of a page with no watch closed and mounted again.
fn rebuild_local(core: &mut UiCore) {
    let controller = core.sessions[0].controller.as_ref().expect("open");
    let definition = controller.definition.clone();
    core.halt(0, false);
    core.sessions[0].generation += 1;
    core.open_definition(0, definition, None);
}

fn form(edit: impl FnOnce(&mut BTreeMap<String, Value>)) -> View {
    View::open("kn.record-form.conditional", edit)
}

/// A lost socket, a renewed token and a config refresh leave the page and its typing alone.
#[test]
fn a_recheck_leaves_typing_alone() {
    let mut view = form(|_| {});
    view.change("create", "name", "Beta");
    let drawn = view.core.tree("s1").cloned();
    for (kind, reason) in [
        ("disconnected", None),
        ("credentialsLost", None),
        ("view.invalidated", Some("refresh")),
        ("view.invalidated", Some("resync")),
    ] {
        view.frame(kind, reason);
        assert_eq!(view.core.tree("s1").cloned(), drawn, "{kind}");
        view.ack();
        assert_eq!(view.core.tree("s1").cloned(), drawn, "{kind}, admitted");
        assert!(view.core.sessions[0].readmit.bound.is_none(), "{kind}");
    }
}

#[test]
fn a_rebuilt_view_gives_a_create_form_its_typing_back() {
    let mut view = form(|_| {});
    view.change("create", "name", "Beta");
    view.change("create", "country", "GB");
    view.rebuild();
    assert_eq!(view.local("create", "values")["name"], "Beta");
    assert_eq!(view.local("create", "dirty"), json!(["name", "country"]));
    // What the fields decide follows them: GB takes the NHS number, not the SSN.
    assert_eq!(view.local("create", "notApplicable"), json!(["ssn"]));
    let sent = view.event("create", "submit", Value::Null);
    let post = sent.iter().find(|e| e["method"] == "POST").expect("a save");
    let body: Value = match &post["body"] {
        Value::String(text) => serde_json::from_str(text).expect("json"),
        body => body.clone(),
    };
    assert_eq!(body["data"]["attributes"]["name"], "Beta");
}

/// An edit keeps the version it was typed on, so a record changed meanwhile answers
/// `409 STALE_WRITE` and its other change is never overwritten unseen.
#[test]
fn a_rebuilt_edit_saves_against_the_version_it_was_typed_on() {
    let mut view = form(|_| {});
    view.event("c-name", "change", json!({"value": "Gamma"}));
    let record = view.served.get_mut(RECORD).expect("the record");
    record["headers"]["ETag"] = json!("W/\"2\"");
    record["body"]["data"]["attributes"]["country"] = json!("GB");
    view.rebuild();
    let values = view.local("edit", "values");
    assert_eq!(
        (&values["name"], &values["country"]),
        (&json!("Gamma"), &json!("GB"))
    );
    assert_eq!(view.local("edit", "dirty"), json!(["name"]));
    assert_eq!(view.local("edit", "etag"), "W/\"1\"");
}

/// With nothing typed the form reads as new: the fresh version and values.
#[test]
fn an_untouched_form_takes_the_fresh_record() {
    let mut view = form(|_| {});
    let record = view.served.get_mut(RECORD).expect("the record");
    record["headers"]["ETag"] = json!("W/\"2\"");
    record["body"]["data"]["attributes"]["name"] = json!("Other");
    view.rebuild();
    assert_eq!(view.local("edit", "values")["name"], "Other");
    assert_eq!(view.local("edit", "etag"), "W/\"2\"");
}

/// A second rebuild, before the form's record answered, still has the typing.
#[test]
fn a_draft_not_taken_back_yet_survives_another_rebuild() {
    let mut view = form(|_| {});
    view.event("c-name", "change", json!({"value": "Gamma"}));
    let record = view.served.remove(RECORD).expect("the record");
    view.rebuild();
    assert_eq!(view.local("edit", "recordStatus"), "loading");
    view.served.insert(RECORD.to_owned(), record);
    view.rebuild();
    assert_eq!(view.local("edit", "values")["name"], "Gamma");
}

/// Another record under the same node never takes the draft.
#[test]
fn a_draft_is_only_its_records() {
    let mut view = form(|_| {});
    view.event("c-name", "change", json!({"value": "Gamma"}));
    let record = view.served[RECORD].clone();
    view.served.insert("/api/items/r2".to_owned(), record);
    let render = view.served.get_mut(RENDER).expect("the render");
    let attributes = &mut render["body"]["data"]["attributes"];
    attributes["definition"]["nodes"][1]["props"]["id"] = json!("r2");
    view.rebuild();
    assert_eq!(view.local("edit", "values")["name"], "Alpha");
    assert_eq!(view.local("edit", "dirty"), json!([]));
}

/// A secret is never a draft (p2/41 R17's rule): a close loses it.
#[test]
fn a_write_only_value_is_not_kept() {
    let mut view = form(|served| {
        served.get_mut(DEFINITION).expect("the definition")["body"]["data"]["attributes"]["fields"]
            [0]["writeOnly"] = json!(true);
    });
    view.change("create", "name", "hunter2");
    view.change("create", "country", "GB");
    view.frame("view.invalidated", Some("access"));
    let kept = format!("{:?}", view.core.sessions[0].drafts);
    assert!(kept.contains("GB") && !kept.contains("hunter2"), "{kept}");
}

/// A denial, on the watch or on the render, drops what was typed.
#[test]
fn a_denial_drops_the_drafts() {
    for on_the_watch in [true, false] {
        let mut view = form(|_| {});
        view.change("create", "name", "Beta");
        if on_the_watch {
            view.frame("view.denied", None);
        } else {
            view.served
                .insert(RENDER.to_owned(), json!({"status": 404, "headers": {}}));
            view.frame("view.invalidated", Some("access"));
            assert!(view.core.sessions[0].drafts.is_some());
            view.ack();
        }
        assert_eq!(view.status(), "error");
        assert!(view.core.sessions[0].drafts.is_none());
    }
}

/// A setup view keeps its tree through a lost socket too (p2/41 D8, D10).
#[test]
fn a_setup_view_keeps_its_tree_through_a_lost_socket() {
    let mut view = form(|_| {});
    view.change("create", "name", "Beta");
    view.core.sessions[0].setup = true;
    let drawn = view.core.tree("s1").cloned();
    let effects = view.frame("disconnected", None);
    assert_eq!(view.core.tree("s1").cloned(), drawn);
    assert!(effects.iter().any(|effect| effect["path"] == RENDER));
}

#[test]
fn a_rebuilt_record_page_opens_its_inline_edit_again() {
    let mut view = View::open("kn.record-detail", |_| {});
    view.event("detail", "editField", json!({"field": "name"}));
    view.event(
        "detail",
        "fieldChange",
        json!({"field": "name", "value": "Alpha 2"}),
    );
    let etag = view.local("detail", "etag");
    view.served.get_mut(RECORD).expect("the record")["headers"]["ETag"] = json!("W/\"9\"");
    view.rebuild();
    assert_eq!(view.local("detail", "editing")["value"], "Alpha 2");
    assert_eq!(view.local("detail", "etag"), etag);
}

/// A create form's draft lines come back with their form, each row's values with it.
#[test]
fn a_rebuilt_create_page_keeps_its_lines() {
    let mut page = lines::open(&lines::edit());
    lines::number(&mut page, "SO-1");
    let first = lines::add_line(&mut page, None, "A", "2");
    lines::add_line(&mut page, Some(&first), "B", "3");
    let before = lines::grid(&page)["rows"].clone();
    rebuild_local(&mut page.core);
    page.send(json!({"kind": "messages", "messages": lines::manifest(true)["messages"]}));
    assert_eq!(lines::grid(&page)["rows"], before);
    let sent = lines::submit(&mut page);
    assert!(
        sent.iter()
            .any(|effect| effect["path"] == "/api/operations"),
        "{sent:?}"
    );
}

#[test]
fn a_rebuilt_record_page_keeps_its_composer() {
    let mut view = View::open("kn.record-composer", |_| {});
    view.event("composer", "expand", json!({}));
    view.event("composer", "setType", json!({"type": "task"}));
    view.change("composer", "title", "Call them");
    let draft = view.local("composer", "draft");
    assert_eq!(draft["values"]["title"], "Call them");
    rebuild_local(&mut view.core);
    view.send(json!({"kind": "context", "context": view.core.context.clone()}));
    assert_eq!(view.local("composer", "draft"), draft);
}

/// The view's own state comes back; a value the new schema refuses does not.
#[test]
fn a_rebuilt_view_keeps_its_state() {
    for changed in [false, true] {
        let mut view = View::open("../dialogs/drawer-open-state", |_| {});
        let picked = |view: &View| {
            let controller = view.core.sessions[0].controller.as_ref().expect("open");
            controller.state_value("picked").cloned()
        };
        let start = picked(&view);
        view.event("pick", "change", json!({"value": "r1"}));
        assert_eq!(picked(&view), Some(json!("r1")));
        if changed {
            let render = view.served.get_mut(RENDER).expect("the render");
            let attributes = &mut render["body"]["data"]["attributes"];
            attributes["definition"]["state"]["picked"]["schema"]["maxLength"] = json!(1);
        }
        view.rebuild();
        let expected = if changed { start } else { Some(json!("r1")) };
        assert_eq!(picked(&view), expected);
    }
}

/// An open dialog is open again, so the form in it shows its draft.
#[test]
fn a_rebuilt_view_opens_its_dialog_again() {
    let mut view = View::open("../dialogs/open-close", |_| {});
    view.event("opener", "click", Value::Null);
    let open = |view: &View| {
        let controller = view.core.sessions[0].controller.as_ref().expect("open");
        controller.dialog_open("dialog")
    };
    assert!(open(&view));
    view.rebuild();
    assert!(open(&view));
}

/// A stored row opens again on the row as it reads now: the typed cell and its version kept, every
/// other cell fresh, and nothing the closed tree read held meanwhile.
#[test]
fn a_rebuilt_grid_opens_its_row_on_the_fresh_one() {
    const ROWS: &str = "/api/quote-lines";
    let mut view = View::open("kn.related-list.edit", |_| {});
    view.event("lines", "editCell", json!({"key": "l1", "field": "name"}));
    view.event(
        "lines",
        "cellChange",
        json!({"key": "l1", "field": "name", "value": "Mine"}),
    );
    let etag = view.local("lines", "draft")["etag"].clone();
    let answer = view.served.remove(ROWS).expect("the rows");
    view.rebuild();
    let waiting = view.local("lines", "returning");
    assert_eq!(waiting["values"], json!({"name": "Mine"}));
    assert_eq!(view.local("lines", "draft"), Value::Null);

    let mut fresh = answer;
    let row = &mut fresh["body"]["data"][0]["attributes"];
    row["quantity"] = json!(9);
    row["updatedAt"] = json!("2026-03-31T12:00:07Z");
    view.served.insert(ROWS.to_owned(), fresh);
    view.rebuild();
    let draft = view.local("lines", "draft");
    assert_eq!(draft["values"]["name"], "Mine");
    assert_eq!(draft["values"]["quantity"], "9");
    assert_eq!((&draft["dirty"], &draft["etag"]), (&json!(["name"]), &etag));
    assert_eq!(view.local("lines", "returning"), Value::Null);
}

/// A new line of a grid comes back whole: nothing of it was read.
#[test]
fn a_rebuilt_grid_keeps_its_new_row() {
    let mut view = View::open("kn.related-list.edit", |_| {});
    view.event("lines", "addRow", json!({}));
    view.event(
        "lines",
        "cellChange",
        json!({"key": "new:1", "field": "name", "value": "Freight"}),
    );
    let draft = view.local("lines", "draft");
    view.rebuild();
    assert_eq!(view.local("lines", "draft"), draft);
}
