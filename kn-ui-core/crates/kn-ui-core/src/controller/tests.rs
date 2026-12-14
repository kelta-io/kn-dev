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
