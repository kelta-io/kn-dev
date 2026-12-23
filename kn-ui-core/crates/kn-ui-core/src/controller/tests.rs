//! The `flow` adapter (kn-dev spec p8/19 R16, R17), driven through kn-protocol's
//! `render/actions/invoke-flow.json`: open, render, the source read, then a click.

use serde_json::{Value, json};

use crate::UiCore;

fn fixture() -> Value {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/actions/invoke-flow.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json")
}

const NOW: &str = "2026-03-31T12:00:00Z";

/// The fixture's first `steps` inputs replayed; the effects of the last one.
fn replay(fixture: &Value, steps: usize) -> (UiCore, Vec<Value>) {
    let mut core = UiCore::new(
        &fixture["catalog"],
        fixture["manifest"].clone(),
        fixture["context"].clone(),
    );
    let mut effects = Vec::new();
    for step in fixture["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .take(steps)
    {
        effects = core.handle(&step["input"], Some(NOW)).effects;
    }
    (core, effects)
}

fn answer(core: &mut UiCore, id: &str, status: u16, body: Value) -> Vec<Value> {
    let input = json!({
        "kind": "answer",
        "id": id,
        "result": {
            "status": status,
            "headers": {"Content-Type": "application/vnd.api+json"},
            "body": body,
        },
    });
    core.handle(&input, Some(NOW)).effects
}

fn http<'a>(effects: &'a [Value], method: &str) -> Vec<&'a Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "http" && effect["method"] == method)
        .collect()
}

fn run_node(core: &UiCore) -> Value {
    let tree = core.tree("s1").expect("the session");
    tree["root"]["slots"]["children"]
        .as_array()
        .and_then(|children| children.iter().find(|node| node["id"] == "run"))
        .cloned()
        .expect("the button")
}

#[test]
fn flow_launch_reads_launchable_flows() {
    let fixture = fixture();
    // Through the click (step 4).
    let (mut core, effects) = replay(&fixture, 5);
    let reads = http(&effects, "GET");
    assert_eq!(reads.len(), 1, "{effects:?}");
    assert_eq!(reads[0]["path"], "/api/launchable-flows");
    assert_eq!(
        reads[0]["query"],
        json!([
            ["filter[name][eq]", "onboard"],
            ["fields[launchable-flows]", "displayName"]
        ])
    );
    let read = reads[0]["id"].as_str().expect("an id").to_owned();
    // The read's displayName names the dialog; its id is the launch's flow.
    let effects = answer(
        &mut core,
        &read,
        200,
        json!({"data": [{"type": "launchable-flows", "id": "f9", "attributes": {"displayName": "Welcome"}}]}),
    );
    let confirm = effects
        .iter()
        .find(|effect| effect["kind"] == "confirm")
        .expect("the dialog");
    assert_eq!(confirm["prompt"]["name"], "Welcome");
    let input = json!({"kind": "answer", "id": confirm["id"], "result": {"confirmed": true}});
    let effects = core.handle(&input, Some(NOW)).effects;
    let launches = http(&effects, "POST");
    assert_eq!(launches.len(), 1, "{effects:?}");
    assert_eq!(launches[0]["path"], "/api/flow-runs");
    assert_eq!(
        launches[0]["body"]["data"]["relationships"]["flow"]["data"],
        json!({"type": "flows", "id": "f9"})
    );
}

#[test]
fn an_empty_launchable_read_fails_before_the_dialog() {
    let fixture = fixture();
    let (mut core, effects) = replay(&fixture, 5);
    let read = http(&effects, "GET")[0]["id"]
        .as_str()
        .expect("an id")
        .to_owned();
    // The caller may not launch it: an empty page, no dialog, no launch, no later action.
    let effects = answer(&mut core, &read, 200, json!({"data": []}));
    assert!(effects.is_empty(), "{effects:?}");
    let node = run_node(&core);
    assert_eq!(node["busy"], false, "{node}");
    assert_eq!(node["failure"]["code"], "VIEW_ACTION_FAILED", "{node}");
}

#[test]
fn flow_launch_rereads_sources_after_201() {
    let fixture = fixture();
    // Through the confirm's yes (step 6): the launch is out.
    let launched = |status: u16, body: Value| {
        let (mut core, effects) = replay(&fixture, 7);
        let launch = http(&effects, "POST")[0]["id"]
            .as_str()
            .expect("an id")
            .to_owned();
        answer(&mut core, &launch, status, body)
    };
    let effects = launched(
        201,
        json!({"data": {"type": "flow-runs", "id": "r1", "attributes": {"status": "QUEUED"}}}),
    );
    let reads = http(&effects, "GET");
    assert_eq!(reads.len(), 1, "{effects:?}");
    assert_eq!(reads[0]["path"], "/api/items");
    // The read goes out before the event's next action (the toast) runs.
    let toast = effects
        .iter()
        .position(|effect| effect["kind"] == "toast")
        .expect("the list goes on");
    let read = effects
        .iter()
        .position(|effect| effect["kind"] == "http")
        .expect("the read");
    assert!(read < toast, "{effects:?}");

    // A refused launch reads nothing again and ends the list.
    let effects = launched(
        403,
        json!({"errors": [{"status": "403", "code": "FORBIDDEN"}]}),
    );
    assert!(http(&effects, "GET").is_empty(), "{effects:?}");
    assert!(
        effects.iter().all(|effect| effect["kind"] != "toast"),
        "{effects:?}"
    );
}

/// Kn-dev spec p9/13 R13: a relationship the server labels (`meta.label`) keeps that label when
/// no included resource names it, so a list read with one include (`include=customer`) still
/// shows the other reference's name; an included resource's label still wins.
#[test]
fn served_meta_label_names_a_relationship_without_include() {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/models/kn.data-table.include.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let fixture: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json");
    // Open, the ack and the render answer: the two sources read.
    let (mut core, _) = replay(&fixture, 3);
    answer(
        &mut core,
        "e4",
        200,
        json!({
            "data": [
                {"type": "orders", "id": "o1", "attributes": {"name": "First"}, "relationships": {
                    "customer": {"data": {"type": "customers", "id": "c1"}, "meta": {"label": "Served name"}}
                }},
                {"type": "orders", "id": "o2", "attributes": {"name": "Second"}, "relationships": {
                    "customer": {"data": {"type": "customers", "id": "c9"}, "meta": {"label": "Beta Co"}}
                }}
            ],
            "included": [
                {"type": "customers", "id": "c1", "attributes": {"name": "Acme Ltd"}, "meta": {"displayLabel": "Acme Ltd"}}
            ],
            "meta": {"page": {"number": 1, "size": 3, "total": 2, "totalPages": 1}}
        }),
    );
    let tree = core.tree("s1").expect("the session");
    let orders = tree["root"]["slots"]["children"]
        .as_array()
        .and_then(|children| children.iter().find(|node| node["id"] == "orders"))
        .expect("the table");
    let customer = |row: usize| orders["model"]["rows"][row]["cells"][1]["text"].clone();
    assert_eq!(customer(0), "Acme Ltd", "the included resource names c1");
    assert_eq!(customer(1), "Beta Co", "the served label names c9");
    assert!(
        orders["model"]["rows"][1]["cells"][1]
            .get("unavailable")
            .is_none()
    );
}

// ---- kn-dev spec p8/28: drawers ----

fn render_fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json")
}

/// A fixture's first `steps` inputs replayed; every effect they emitted.
fn replay_all(fixture: &Value, steps: usize) -> (UiCore, Vec<Value>) {
    let mut core = UiCore::new(
        &fixture["catalog"],
        fixture["manifest"].clone(),
        fixture["context"].clone(),
    );
    let mut all = Vec::new();
    for step in fixture["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .take(steps)
    {
        all.extend(core.handle(&step["input"], Some(NOW)).effects);
    }
    (core, all)
}

fn find(tree: &Value, id: &str) -> Option<Value> {
    if tree["id"] == id {
        return Some(tree.clone());
    }
    tree["slots"]
        .as_object()
        .into_iter()
        .flat_map(|slots| slots.values())
        .flat_map(|children| children.as_array().into_iter().flatten())
        .find_map(|child| find(child, id))
}

fn node(core: &UiCore, id: &str) -> Option<Value> {
    find(&core.tree("s1").expect("the session")["root"], id)
}

fn event(core: &mut UiCore, node: &str, name: &str, payload: Value) -> Vec<Value> {
    let input = json!({"kind": "event", "session": "s1", "generation": "2",
        "node": node, "name": name, "payload": payload});
    core.handle(&input, Some(NOW)).effects
}

fn of_kind<'a>(effects: &'a [Value], kind: &str) -> Vec<&'a Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == kind)
        .collect()
}

#[test]
fn closed_drawer_reads_nothing() {
    // R2: through the render answer the drawer is not drawn and its source is not read.
    let fixture = render_fixture("dialogs/drawer-open-state.json");
    let (core, effects) = replay_all(&fixture, 3);
    assert!(node(&core, "side").is_none());
    assert!(
        http(&effects, "GET")
            .iter()
            .all(|read| read["path"] != "/api/items"),
        "{effects:?}"
    );
    // Opened, it reads; closed again, it holds nothing.
    let (mut core, effects) = replay_all(&fixture, 4);
    assert_eq!(
        http(&effects, "GET").last().expect("a read")["path"],
        "/api/items"
    );
    event(&mut core, "side", "$close", json!({}));
    assert!(node(&core, "side").is_none());
}

#[test]
fn state_opens_and_close_writes_null() {
    let fixture = render_fixture("dialogs/drawer-open-state.json");
    let (mut core, _) = replay_all(&fixture, 4);
    let side = node(&core, "side").expect("open while the entry is a string");
    assert_eq!(
        side["dialog"],
        json!({"title": "Detail", "presentation": "drawer", "size": "md"})
    );
    // The child reads the entry: the user close wrote null.
    assert_eq!(node(&core, "shown").expect("shown")["text"], "r1");
    event(&mut core, "side", "$close", json!({}));
    assert!(node(&core, "side").is_none());
    assert_eq!(
        node(&core, "pick").expect("input")["model"]["value"],
        Value::Null
    );
    // An empty string is closed too.
    event(&mut core, "pick", "change", json!({"value": "r2"}));
    assert!(node(&core, "side").is_some());
    event(&mut core, "pick", "change", json!({"value": ""}));
    assert!(node(&core, "side").is_none());
}

#[test]
fn second_drawer_closes_first() {
    let fixture = render_fixture("dialogs/drawer-replace.json");
    let (mut core, _) = replay_all(&fixture, 4);
    assert!(node(&core, "a").is_some() && node(&core, "b").is_none());
    event(&mut core, "inb", "change", json!({"value": "y"}));
    assert!(node(&core, "a").is_none(), "the first closed");
    assert_eq!(
        node(&core, "b").expect("the second")["dialog"]["size"],
        "lg"
    );
    // The first's entry was written null.
    assert_eq!(
        node(&core, "ina").expect("input")["model"]["value"],
        Value::Null
    );
}

#[test]
fn drawer_address_is_pushed_popped_and_followed() {
    let fixture = render_fixture("dialogs/drawer-route-query.json");
    let (mut core, effects) = replay_all(&fixture, 4);
    let routes = of_kind(&effects, "routeQuery");
    assert_eq!(routes.len(), 1, "{effects:?}");
    assert_eq!(routes[0]["history"], "push");
    assert_eq!(
        routes[0]["query"],
        json!({"panel": "side", "panelValue": "r1"})
    );
    // One drawer replaced by another is a replace.
    let effects = event(&mut core, "pick", "change", json!({"value": "r5"}));
    let routes = of_kind(&effects, "routeQuery");
    assert_eq!(routes[0]["history"], "replace", "{effects:?}");
    let effects = event(&mut core, "side", "$close", json!({}));
    let routes = of_kind(&effects, "routeQuery");
    assert_eq!(routes[0]["history"], "pop");
    assert_eq!(routes[0]["query"], json!({}));
    // The address takes the core's own writes: the host's input for the same query does nothing.
    let input = json!({"kind": "routeQuery", "session": "s1", "query": {"panel": "side", "panelValue": "r7"}});
    let output = core.handle(&input, Some(NOW));
    assert!(of_kind(&output.effects, "routeQuery").is_empty());
    assert!(node(&core, "side").is_some());
    // Back with nothing unsaved closes it.
    let input = json!({"kind": "routeQuery", "session": "s1", "query": {}});
    core.handle(&input, Some(NOW));
    assert!(node(&core, "side").is_none());
}

#[test]
fn a_session_without_an_address_writes_no_route_query() {
    // R14a: `open` carried no `query`.
    let mut fixture = render_fixture("dialogs/drawer-route-query.json");
    fixture["steps"][0]["input"]["target"]
        .as_object_mut()
        .expect("target")
        .remove("query");
    let (_, effects) = replay_all(&fixture, 4);
    assert!(of_kind(&effects, "routeQuery").is_empty(), "{effects:?}");
}

#[test]
fn dirty_drawer_asks_before_close() {
    let fixture = render_fixture("dialogs/drawer-unsaved.json");
    // Through the form's definition: it is ready and clean; a close asks nothing.
    let (mut core, _) = replay_all(&fixture, 6);
    let effects = event(&mut core, "side", "$close", json!({}));
    assert!(of_kind(&effects, "confirm").is_empty(), "{effects:?}");
    assert!(node(&core, "side").is_none());
    // Open again, type: it asks; Keep leaves the drawer and the value.
    event(&mut core, "pick", "change", json!({"value": "n2"}));
    event(
        &mut core,
        "create",
        "change",
        json!({"field": "name", "value": "Beta"}),
    );
    let effects = event(&mut core, "side", "$close", json!({}));
    let confirms = of_kind(&effects, "confirm");
    assert_eq!(confirms.len(), 1, "{effects:?}");
    assert_eq!(confirms[0]["prompt"]["testId"], "unsaved");
    assert_eq!(confirms[0]["prompt"]["title"], "blocks.unsaved.title");
    let keep = json!({"kind": "answer", "id": confirms[0]["id"], "result": {"confirmed": false}});
    core.handle(&keep, Some(NOW));
    let form = node(&core, "create").expect("the form stays");
    assert_eq!(form["model"]["fields"][0]["value"], "Beta");
    // Discard closes it.
    let effects = event(&mut core, "side", "$close", json!({}));
    let id = of_kind(&effects, "confirm")[0]["id"].clone();
    core.handle(
        &json!({"kind": "answer", "id": id, "result": {"confirmed": true}}),
        Some(NOW),
    );
    assert!(node(&core, "side").is_none());
}

#[test]
fn dirty_drawer_asks_when_replaced_and_when_back_closes_it() {
    // R5, R8: a second drawer opening over a dirty one asks first; Keep puts the newcomer back.
    let mut fixture = render_fixture("dialogs/drawer-unsaved.json");
    // A second, plain drawer by its own entry.
    let render =
        fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"].clone();
    let mut definition = render;
    definition["state"]["other"] =
        json!({"default": null, "schema": {"maxLength": 64, "type": ["string", "null"]}});
    let nodes = definition["nodes"].as_array_mut().expect("nodes");
    nodes.push(json!({"kind": "component", "id": "two", "type": "kn.text-input",
        "componentVersion": "1.0.0", "props": {"state": "other", "label": "Other"}, "slots": {}, "events": {}}));
    nodes.push(json!({"kind": "component", "id": "side2", "type": "kn.drawer",
        "componentVersion": "1.0.0", "props": {"title": "Other", "openState": "other"}, "slots": {}, "events": {}}));
    fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"] = definition;
    fixture["steps"][0]["input"]["target"]["query"] = json!({});
    let (mut core, _) = replay_all(&fixture, 7);
    let effects = event(&mut core, "two", "change", json!({"value": "z"}));
    let confirms = of_kind(&effects, "confirm");
    assert_eq!(confirms.len(), 1, "{effects:?}");
    assert!(
        node(&core, "side2").is_none(),
        "the newcomer waits for the answer"
    );
    assert!(node(&core, "side").is_some());
    let keep = json!({"kind": "answer", "id": confirms[0]["id"], "result": {"confirmed": false}});
    core.handle(&keep, Some(NOW));
    assert!(node(&core, "side").is_some() && node(&core, "side2").is_none());
    // Back (an address without the panel) while dirty: the address is put back and it asks.
    let input = json!({"kind": "routeQuery", "session": "s1", "query": {}});
    let output = core.handle(&input, Some(NOW));
    let routes = of_kind(&output.effects, "routeQuery");
    assert_eq!(routes.len(), 1, "{:?}", output.effects);
    assert_eq!(routes[0]["history"], "push");
    assert_eq!(
        routes[0]["query"],
        json!({"panel": "side", "panelValue": "n1"})
    );
    let confirm = of_kind(&output.effects, "confirm");
    assert_eq!(confirm.len(), 1);
    assert!(node(&core, "side").is_some());
    // Discard closes it and the entry's pop follows.
    let id = confirm[0]["id"].clone();
    let output = core.handle(
        &json!({"kind": "answer", "id": id, "result": {"confirmed": true}}),
        Some(NOW),
    );
    assert!(node(&core, "side").is_none());
    assert_eq!(of_kind(&output.effects, "routeQuery")[0]["history"], "pop");
}

#[test]
fn views_list_with_select_state_chooses_rows_and_cards() {
    // R4a: table rows and gallery cards have no link, the chosen one is selected.
    let fixture = render_fixture("models/kn.record-list.views-select.json");
    let (mut core, _) = replay_all(&fixture, 9);
    let rows = node(&core, "list").expect("list")["model"]["body"]["rows"].clone();
    assert!(rows.as_array().is_some_and(|rows| !rows.is_empty()));
    for row in rows.as_array().expect("rows") {
        assert_eq!(row["link"], Value::Null, "{row}");
        assert_eq!(row["selected"], false);
    }
    let effects = event(&mut core, "list", "open", json!({"key": "r2"}));
    assert!(of_kind(&effects, "navigate").is_empty());
    let list = node(&core, "list").expect("list");
    assert_eq!(list["model"]["body"]["rows"][1]["selected"], true);
    event(&mut core, "list", "mode", json!({"mode": "gallery"}));
    let cards = node(&core, "list").expect("list")["model"]["body"]["cards"].clone();
    assert_eq!(cards[0]["link"], Value::Null);
    assert_eq!(cards[1]["selected"], true, "{cards}");
    assert_eq!(cards[0]["selected"], false);
}

#[test]
fn a_changed_grid_row_draft_is_unsaved_work() {
    // R8: a line-grid row draft with changed fields; an opened but untouched one is not.
    let mut fixture = render_fixture("models/kn.related-list.edit.json");
    let drawer = render_fixture("dialogs/drawer-open-state.json")["catalog"][0].clone();
    fixture["catalog"]
        .as_array_mut()
        .expect("catalog")
        .push(drawer);
    let definition =
        &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"];
    let page = definition["nodes"][0].clone();
    definition["nodes"] = json!([{"kind": "component", "id": "side", "type": "kn.drawer",
        "componentVersion": "1.0.0", "props": {"title": "Quote", "openState": "picked"},
        "slots": {"children": [page]}, "events": {}}]);
    definition["state"] = json!({"picked": {"default": "q1",
        "schema": {"type": ["string", "null"], "maxLength": 64}}});
    // The row is open (step 8) and untouched: no question. Typing (step 9) makes it one.
    let (mut core, _) = replay_all(&fixture, 9);
    let effects = event(&mut core, "side", "$close", json!({}));
    assert!(of_kind(&effects, "confirm").is_empty(), "{effects:?}");
    let (mut core, _) = replay_all(&fixture, 10);
    let effects = event(&mut core, "side", "$close", json!({}));
    assert_eq!(of_kind(&effects, "confirm").len(), 1, "{effects:?}");
    assert!(node(&core, "side").is_some());
}

/// Kn-dev spec p8/31 R20: a preview reports a move and writes nothing.
#[test]
fn a_preview_move_is_inert() {
    use crate::models::record_move::harness::{TREE, fixture, replay};
    let mut file = fixture(TREE);
    file["steps"][0]["input"]["preview"] = serde_json::Value::Bool(true);
    let mut drawn = replay(&file, None);
    let effects = drawn.send(
        "board",
        "move",
        serde_json::json!({"key": "v1", "to": {"at": 0.5}}),
    );
    assert!(
        effects.iter().any(|effect| effect["kind"] == "inert"),
        "{effects:?}"
    );
    assert!(effects.iter().all(|effect| effect["method"] != "PATCH"));
    let model = drawn.model("board");
    let rows = model["rows"].as_array().expect("rows");
    assert!(rows.iter().all(|row| row.get("busy").is_none()), "{model}");
}
