//! Kn-dev spec p8/10 R14: a read-only session never writes. Each test drives kn-protocol's render
//! fixtures with `readOnly: true` on the open.

use serde_json::{Value, json};

use crate::UiCore;
use crate::egress::Request;
use crate::io::{HttpCont, Io};

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json")
}

fn now(fixture: &Value) -> String {
    fixture["context"]["now"]
        .as_str()
        .unwrap_or("2026-01-01T00:00:00Z")
        .to_owned()
}

/// The fixture's first `steps` inputs, each `open` read-only, and every effect they produced.
fn replay(fixture: &Value, steps: usize) -> (UiCore, Vec<Value>) {
    replay_as(fixture, steps, true)
}

/// [`replay`], with `read_only` the open's flag: `false` is each test's control.
fn replay_as(fixture: &Value, steps: usize, read_only: bool) -> (UiCore, Vec<Value>) {
    let mut core = UiCore::new(
        &fixture["catalog"],
        fixture["manifest"].clone(),
        fixture["context"].clone(),
    );
    let now = now(fixture);
    let mut effects = Vec::new();
    for step in fixture["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .take(steps)
    {
        let mut input = step["input"].clone();
        if input["kind"] == "open" && read_only {
            input["readOnly"] = Value::Bool(true);
        }
        effects.extend(core.handle(&input, Some(&now)).effects);
    }
    (core, effects)
}

/// `kn.record-detail.json` up to its related list's first page: the record page drawn.
fn record_page() -> (UiCore, Value, String) {
    record_page_as(true)
}

fn record_page_as(read_only: bool) -> (UiCore, Value, String) {
    let fixture = fixture("models/kn.record-detail.json");
    let (core, _) = replay_as(&fixture, 8, read_only);
    let now = now(&fixture);
    (core, fixture, now)
}

fn detail_model(core: &UiCore) -> Value {
    let tree = core.tree("s1").expect("the session");
    let mut found = Value::Null;
    find(&tree["root"], "detail", &mut found);
    found["model"].clone()
}

fn find(node: &Value, id: &str, out: &mut Value) {
    if node["id"] == id {
        *out = node.clone();
        return;
    }
    for children in node["slots"]
        .as_object()
        .into_iter()
        .flat_map(|slots| slots.values())
    {
        for child in children.as_array().into_iter().flatten() {
            find(child, id, out);
        }
    }
}

fn event(core: &mut UiCore, now: &str, node: &str, name: &str, payload: Value) -> Vec<Value> {
    let generation = core.tree("s1").expect("session")["generation"].clone();
    let mut input = json!({"kind": "event", "session": "s1", "generation": generation, "node": node, "name": name});
    if !payload.is_null() {
        input["payload"] = payload;
    }
    core.handle(&input, Some(now)).effects
}

fn writes(effects: &[Value]) -> Vec<&Value> {
    effects
        .iter()
        .filter(|effect| matches!(effect["kind"].as_str(), Some("http" | "upload")))
        .filter(|effect| effect["method"] != "GET")
        .collect()
}

#[test]
fn permissions_report_no_write() {
    let (core, _, _) = record_page();
    let model = detail_model(&core);
    assert_eq!(model["status"], "ready", "{model}");
    let (control, _, _) = record_page_as(false);
    assert!(
        !detail_model(&control)["edit"].is_null(),
        "the control may edit"
    );
    // The manifest grants every permission on `items`; the session reports none of the writes.
    assert!(model["edit"].is_null(), "{model}");
    let fields = model["fields"].as_array().expect("fields");
    assert!(!fields.is_empty());
    for field in fields {
        assert_eq!(field["editable"], false, "{field}");
    }
    for list in model["relatedLists"].as_array().into_iter().flatten() {
        assert!(list.get("new").is_none_or(Value::is_null), "{list}");
    }
}

#[test]
fn non_get_http_never_leaves_the_core() {
    // The guard itself, below every block.
    let mut io = Io::default();
    io.read_only.insert(1);
    let cont = || HttpCont::Block {
        controller: 1,
        node: "n".into(),
        step: "s".into(),
    };
    let id = io
        .http(1, Request::post("/api/items", json!({}), 1000), cont())
        .expect("an id");
    assert!(io.effects.is_empty(), "nothing emitted: {:?}", io.effects);
    assert_eq!(io.refused, vec![id]);
    assert!(io.pending.contains_key(&id), "answered locally");
    io.http(1, Request::get("/api/items", Vec::new(), 1000), cont())
        .expect("a GET");
    assert_eq!(io.effects[0]["method"], "GET");
    // Another session's write still leaves.
    io.effects.clear();
    io.http(2, Request::post("/api/items", json!({}), 1000), cont())
        .expect("an id");
    assert_eq!(io.effects[0]["method"], "POST");

    // Through the record page: an inline commit and a delete send nothing, where an ordinary
    // session sends both.
    let drive = |read_only: bool| {
        let (mut core, _, now) = record_page_as(read_only);
        let mut effects = Vec::new();
        for (name, payload) in [
            ("editField", json!({"field": "name"})),
            ("fieldChange", json!({"field": "name", "value": "Alpha 2"})),
            ("commitField", json!({"field": "name"})),
            ("delete", Value::Null),
            ("confirmDelete", Value::Null),
            ("save", Value::Null),
        ] {
            effects.extend(event(&mut core, &now, "detail", name, payload));
        }
        effects
    };
    let control = drive(false);
    assert!(
        writes(&control)
            .iter()
            .any(|effect| effect["method"] == "PATCH"),
        "the control writes: {control:?}"
    );
    let effects = drive(true);
    assert!(writes(&effects).is_empty(), "{effects:?}");
}

#[test]
fn own_setting_is_refused_locally() {
    let fixture = fixture("models/kn.split-view.json");
    let now = now(&fixture);
    // The control: an ordinary session stores the preference with a PATCH.
    let (_, control) = replay_as(&fixture, 5, false);
    assert!(
        writes(&control)
            .iter()
            .any(|effect| effect["method"] == "PATCH"),
        "{control:?}"
    );
    let (mut core, _) = replay(&fixture, 3);
    let effects = event(
        &mut core,
        &now,
        "left",
        "divider",
        json!({"key": "ArrowRight"}),
    );
    let read = effects
        .iter()
        .find(|effect| effect["kind"] == "http")
        .expect("the preference read");
    assert_eq!(read["method"], "GET");
    let answer = fixture["steps"][4]["input"]["result"].clone();
    let effects = core
        .handle(
            &json!({"kind": "answer", "id": read["id"], "result": answer}),
            Some(&now),
        )
        .effects;
    assert!(
        writes(&effects).is_empty(),
        "the PATCH stays in the core: {effects:?}"
    );
    // Answered in the same turn: nothing waits for the host.
    assert!(
        !effects.iter().any(|effect| effect["kind"] == "timer"),
        "no guard timer of a request that never left: {effects:?}"
    );
}

/// The preview fixture's definition, opened as a local target, with `submitForm` added.
fn actions_core(read_only: bool, wired: &[&str]) -> (UiCore, String) {
    let fixture = fixture("actions/preview-inert.json");
    let mut definition =
        fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"].clone();
    definition["actions"]["send"] = json!({"kind": "submitForm", "nodeId": "all"});
    for node in definition["nodes"].as_array_mut().into_iter().flatten() {
        if node["id"] == "all" {
            node["events"]["click"] = json!(wired);
        }
    }
    let mut manifest = fixture["manifest"].clone();
    manifest["routes"] = json!([{"area": "app", "name": "acme.home", "path": "/home", "permissions": [],
        "target": {"kind": "component", "ref": "kn.button", "params": {}}}]);
    let mut core = UiCore::new(&fixture["catalog"], manifest, fixture["context"].clone());
    let now = now(&fixture);
    let mut open =
        json!({"kind": "open", "target": {"definition": definition}, "sizeClass": "regular"});
    if read_only {
        open["readOnly"] = Value::Bool(true);
    }
    core.handle(&open, Some(&now));
    (core, now)
}

fn click(core: &mut UiCore, now: &str) -> Vec<Value> {
    let generation = core.tree("s1").expect("session")["generation"].clone();
    core.handle(
        &json!({"kind": "event", "session": "s1", "generation": generation, "node": "all", "name": "click"}),
        Some(now),
    )
    .effects
}

#[test]
fn submit_and_invoke_are_inert() {
    let (mut core, now) = actions_core(true, &["call", "send"]);
    let effects = click(&mut core, &now);
    let inert: Vec<&str> = effects
        .iter()
        .filter(|effect| effect["kind"] == "inert")
        .filter_map(|effect| effect["action"].as_str())
        .collect();
    assert_eq!(inert, ["invoke", "submitForm"], "{effects:?}");
    assert!(writes(&effects).is_empty(), "{effects:?}");
}

#[test]
fn navigate_runs() {
    let (mut core, now) = actions_core(true, &["go"]);
    let effects = click(&mut core, &now);
    assert!(
        effects
            .iter()
            .any(|effect| effect["kind"] == "navigate" && effect["route"] == "acme.home"),
        "{effects:?}"
    );
    assert!(!effects.iter().any(|effect| effect["kind"] == "inert"));
}

#[test]
fn favorite_and_record_actions_are_absent() {
    let fixture = fixture("models/kn.record-detail.json");
    // A full page: a detail route (the favourite's) and a record action the menu would list.
    let mut changed = fixture.clone();
    let props = &mut changed["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
        ["nodes"][0]["props"];
    props["actions"] = json!(["items.approve"]);
    props["routes"]["detail"] = json!("records.detail");
    let (mut core, _) = replay(&changed, 8);
    let model = detail_model(&core);
    assert_eq!(model["menu"], json!([]), "{model}");
    assert_eq!(model["actions"], json!([]), "{model}");
    assert!(model["favorite"].is_null(), "{model}");
    // The record's own page is the header's link into the workspace (R18).
    assert_eq!(
        model["open"],
        json!({"route": "records.detail", "params": {"collection": "items", "id": "r1"}}),
        "{model}"
    );
    // A host-run record action is reported inert, never run.
    let now = now(&fixture);
    let effects = event(
        &mut core,
        &now,
        "detail",
        "action",
        json!({"key": "items.approve"}),
    );
    assert!(
        !effects
            .iter()
            .any(|effect| effect["kind"] == "recordAction"),
        "{effects:?}"
    );
}
