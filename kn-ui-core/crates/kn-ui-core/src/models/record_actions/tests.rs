//! Kn-dev spec p8/23 R11–R21 on the record-detail slots fixture: its page, a header with the given
//! `actions` prop, and the manifest's `recordActions` rows the test supplies.

use serde_json::{Value, json};

use crate::UiCore;

struct Page {
    core: UiCore,
    now: String,
    /// Every effect the opening steps emitted.
    effects: Vec<Value>,
}

fn components<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    if node["kind"] == "component" {
        out.push(node);
    }
    for children in node["slots"]
        .as_object()
        .into_iter()
        .flat_map(|s| s.values())
    {
        for child in children.as_array().into_iter().flatten() {
            components(child, out);
        }
    }
}

impl Page {
    /// The page with `rows` as the manifest's `recordActions` and `header` as the header's props
    /// (`None`: the default page's, no `actions`).
    fn open(rows: Value, header: Option<Value>, edit: impl FnOnce(&mut Value)) -> Self {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-detail.slots.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        for entry in fixture["catalog"].as_array_mut().into_iter().flatten() {
            if entry["key"] == "kn.record-header" {
                let properties = &mut entry["props"]["properties"];
                properties["statusField"] = json!({"type": "string"});
                properties["highlightFields"] =
                    json!({"type": "array", "items": {"type": "string"}, "maxItems": 6});
                properties["actions"] = json!({"type": "array", "items": {"type": "string"}});
            }
        }
        let definition = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]
            ["definition"]["nodes"][0];
        definition["slots"]["header"][0]["props"] = header.unwrap_or_else(|| json!({}));
        // The composed create panel (kn-dev spec p8/28) needs the drawer and the form in the catalog.
        let render = |name: &str| -> Value {
            let path = format!(
                "{}/../../../kn-protocol/ui/conformance/render/{name}",
                env!("CARGO_MANIFEST_DIR")
            );
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
        };
        for (file, key) in [
            ("dialogs/drawer-open-state.json", "kn.drawer"),
            ("models/kn.record-form.saved.json", "kn.record-form"),
        ] {
            let source = render(file);
            let entry = source["catalog"]
                .as_array()
                .and_then(|entries| entries.iter().find(|entry| entry["key"] == key))
                .cloned()
                .expect("entry");
            fixture["catalog"]
                .as_array_mut()
                .expect("catalog")
                .push(entry);
        }
        fixture["manifest"]["recordActions"] = rows;
        fixture["manifest"]["routes"].as_array_mut().expect("routes").push(json!({
            "area": "app", "name": "records.new", "path": "/r/:collection/new", "permissions": [],
            "target": {"kind": "component", "ref": "kn.record-form",
                       "params": {"collection": {"$route": "collection"}}}
        }));
        fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["tasks"] =
            json!({"canRead": true, "canCreate": true});
        fixture["manifest"]["messages"]["blocks.detail.approvalLocked"] =
            json!("Locked by approval");
        fixture["manifest"]["messages"]["blocks.action.readOnly"] = json!("Read-only");
        edit(&mut fixture);
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        let mut effects = Vec::new();
        // A flow action adds the launchable-flows read after the record's answer (step 5), which
        // shifts the ids the later canned answers use: such a page stops there.
        let steps = if fixture["manifest"]["recordActions"]
            .to_string()
            .contains("\"flow\"")
        {
            6
        } else {
            9
        };
        for step in fixture["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .take(steps)
        {
            let output = core.handle(&step["input"], Some(&now)).to_json();
            effects.extend(output["effects"].as_array().cloned().unwrap_or_default());
        }
        Self { core, now, effects }
    }

    fn tree(&self) -> Value {
        self.core.tree("s1").expect("the session").clone()
    }

    fn model(&self, key: &str) -> Value {
        let tree = self.tree();
        let mut nodes = Vec::new();
        components(&tree["root"], &mut nodes);
        nodes
            .into_iter()
            .find(|node| node["key"] == key)
            .map_or(Value::Null, |node| node["model"].clone())
    }

    fn node(&self, key: &str) -> String {
        let tree = self.tree();
        let mut nodes = Vec::new();
        components(&tree["root"], &mut nodes);
        nodes
            .iter()
            .find(|node| node["key"] == key)
            .and_then(|node| node["id"].as_str())
            .expect("the node")
            .to_owned()
    }

    /// The header's action items.
    fn actions(&self) -> Vec<Value> {
        self.model("kn.record-header")["actions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn press(&mut self, node_key: &str, key: &str) -> Value {
        let node = self.node(node_key);
        let input = json!({"kind": "event", "session": "s1", "generation": "2",
            "node": node, "name": "action", "payload": {"key": key}});
        self.core.handle(&input, Some(&self.now)).to_json()
    }

    fn answer(&mut self, id: &str, status: u16, body: Value, headers: Value) -> Value {
        let input = json!({"kind": "answer", "id": id,
            "result": {"status": status, "body": body, "headers": headers}});
        self.core.handle(&input, Some(&self.now)).to_json()
    }
}

fn effects(output: &Value, kind: &str) -> Vec<Value> {
    output["effects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|effect| effect["kind"] == kind)
        .cloned()
        .collect()
}

fn row(name: &str, kind: &str, config: Value) -> Value {
    json!({"name": name, "collection": "items", "label": name, "kind": kind, "config": config,
           "placement": "primary", "sortOrder": 0})
}

fn header(names: &[&str]) -> Option<Value> {
    Some(json!({"actions": names}))
}

fn item<'a>(items: &'a [Value], key: &str) -> &'a Value {
    items
        .iter()
        .find(|item| item["key"] == key)
        .unwrap_or_else(|| panic!("no {key} in {items:?}"))
}

#[test]
fn update() {
    let mut mark = row(
        "tenant.mark",
        "update",
        json!({"set": {"code": "B-2", "amount": {"$record": "amount"}}}),
    );
    mark["icon"] = json!("check");
    let mut page = Page::open(json!([mark]), header(&["tenant.mark"]), |_| {});
    let actions = page.actions();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["label"], "tenant.mark");
    assert_eq!(actions[0]["icon"], "check");
    assert_eq!(actions[0]["tone"], "primary");
    assert_eq!(actions[0]["busy"], false);
    let output = page.press("kn.record-header", "tenant.mark");
    let http = effects(&output, "http");
    assert_eq!(http.len(), 1, "{output}");
    assert_eq!(http[0]["method"], "PATCH");
    assert_eq!(http[0]["path"], "/api/items/r1");
    assert_eq!(http[0]["headers"]["If-Match"], "W/\"1\"");
    assert_eq!(
        http[0]["body"]["data"]["attributes"],
        json!({"code": "B-2", "amount": 1234.5})
    );
    assert_eq!(page.actions()[0]["busy"], true);
}

#[test]
fn update_needs_edit_rights_on_every_field() {
    let rows = json!([row(
        "tenant.mark",
        "update",
        json!({"set": {"createdAt": "2026-01-01T00:00:00Z"}})
    )]);
    let page = Page::open(rows, header(&["tenant.mark"]), |_| {});
    assert!(
        page.actions().is_empty(),
        "a system-maintained field is not editable"
    );
    let rows = json!([row("tenant.mark", "update", json!({"set": {"code": "B"}}))]);
    let page = Page::open(rows, header(&["tenant.mark"]), |fixture| {
        fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["items"]["canEdit"] =
            json!(false);
    });
    assert!(page.actions().is_empty());
}

#[test]
fn route() {
    let rows = json!([row(
        "tenant.open",
        "route",
        json!({"route": "records.detail", "params": {"collection": "tasks", "id": {"$record": "code"}}})
    )]);
    let mut page = Page::open(rows, header(&["tenant.open"]), |_| {});
    let actions = page.actions();
    assert_eq!(
        actions[0]["link"],
        json!({"route": "records.detail", "params": {"collection": "tasks", "id": "A-1"}})
    );
    // A link is followed by the renderer: a press has no request.
    let output = page.press("kn.record-header", "tenant.open");
    assert!(effects(&output, "http").is_empty(), "{output}");
    // An unlisted route is hidden.
    let rows = json!([row(
        "tenant.open",
        "route",
        json!({"route": "nowhere", "params": {}})
    )]);
    assert!(
        Page::open(rows, header(&["tenant.open"]), |_| {})
            .actions()
            .is_empty()
    );
}

#[test]
fn module() {
    let rows = json!([row(
        "tenant.close",
        "module",
        json!({"action": "acme.close", "parameters": {"code": {"$record": "code"}}})
    )]);
    let edit = |fixture: &mut Value| fixture["manifest"]["adapters"] = json!({"module": true});
    let mut page = Page::open(rows.clone(), header(&["tenant.close"]), edit);
    let output = page.press("kn.record-header", "tenant.close");
    let http = effects(&output, "http");
    assert_eq!(http[0]["method"], "POST", "{output}");
    assert_eq!(http[0]["path"], "/api/module-action-calls");
    let data = &http[0]["body"]["data"];
    assert_eq!(data["attributes"]["action"], "acme.close");
    assert_eq!(data["attributes"]["parameters"], json!({"code": "A-1"}));
    assert_eq!(
        data["relationships"]["record"]["data"],
        json!({"type": "items", "id": "r1"})
    );
    // Without the module host the action is not shown.
    assert!(
        Page::open(rows, header(&["tenant.close"]), |_| {})
            .actions()
            .is_empty()
    );
}

fn create_related_rows() -> Value {
    json!([row(
        "tenant.task",
        "create-related",
        json!({"collection": "tasks", "field": "item", "values": {"title": {"$record": "name"}}})
    )])
}

/// The node `id` of the page's tree, wherever it is.
fn find_node(tree: &Value, id: &str) -> Option<Value> {
    if tree["id"] == id {
        return Some(tree.clone());
    }
    tree["slots"]
        .as_object()
        .into_iter()
        .flat_map(|slots| slots.values())
        .flat_map(|children| children.as_array().into_iter().flatten())
        .find_map(|child| find_node(child, id))
}

#[test]
fn create_related_opens_panel() {
    let mut page = Page::open(create_related_rows(), header(&["tenant.task"]), |_| {});
    // R15: a press, not a link.
    let item = page.actions()[0].clone();
    assert!(item.get("link").is_none(), "{item}");
    assert!(
        page.tree()["root"]["slots"]["children"]
            .as_array()
            .is_some_and(|children| children.iter().all(|node| node["id"] != "$drawer"))
    );
    let output = page.press("kn.record-header", "tenant.task");
    // No address here: no routeQuery effect.
    assert!(effects(&output, "routeQuery").is_empty(), "{output}");
    let drawer = find_node(&page.tree()["root"], "$drawer").expect("the composed drawer");
    assert_eq!(drawer["key"], "kn.drawer");
    assert_eq!(drawer["props"]["title"], "tenant.task");
    assert_eq!(
        drawer["dialog"],
        json!({"title": "tenant.task", "presentation": "drawer", "size": "md"})
    );
    let form = find_node(&drawer, "$drawer-form").expect("the form");
    assert_eq!(form["key"], "kn.record-form");
    assert_eq!(form["props"]["collection"], "tasks");
    assert_eq!(form["props"]["fieldControls"]["title"]["value"], "Alpha");
    assert_eq!(form["props"]["fieldControls"]["item"]["value"], "r1");
    // The page already read the child's definition: the form is ready at once.
    let form = find_node(&page.tree()["root"], "$drawer-form").expect("the form");
    assert_eq!(form["model"]["status"], "ready", "{form}");
    // `$close` closes it (nothing typed: no question).
    let input = json!({"kind": "event", "session": "s1", "generation": "2",
        "node": "$drawer", "name": "$close", "payload": {}});
    let output = page.core.handle(&input, Some(&page.now)).to_json();
    assert!(effects(&output, "confirm").is_empty(), "{output}");
    assert!(find_node(&page.tree()["root"], "$drawer").is_none());
}

#[test]
fn create_related_deep_link_and_address() {
    // R18: the address reopens the panel once the record is read; a session with an address writes
    // push on open and pop on close.
    let page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
        fixture["steps"][0]["input"]["target"]["query"] =
            json!({"panel": "action:tenant.task", "panelValue": "r1"});
    });
    assert!(find_node(&page.tree()["root"], "$drawer").is_some());
    // An unknown action or another record is ignored.
    for query in [
        json!({"panel": "action:tenant.nope", "panelValue": "r1"}),
        json!({"panel": "action:tenant.task", "panelValue": "r2"}),
        json!({"panel": "action:tenant.task"}),
    ] {
        let page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
            fixture["steps"][0]["input"]["target"]["query"] = query.clone();
        });
        assert!(
            find_node(&page.tree()["root"], "$drawer").is_none(),
            "{query}"
        );
    }
    let mut page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
        fixture["steps"][0]["input"]["target"]["query"] = json!({});
    });
    let output = page.press("kn.record-header", "tenant.task");
    assert_eq!(
        effects(&output, "routeQuery"),
        vec![
            json!({"kind": "routeQuery", "session": "s1", "history": "push",
            "query": {"panel": "action:tenant.task", "panelValue": "r1"}})
        ],
        "{output}"
    );
    let input = json!({"kind": "event", "session": "s1", "generation": "2",
        "node": "$drawer", "name": "$close", "payload": {}});
    let output = page.core.handle(&input, Some(&page.now)).to_json();
    assert_eq!(
        effects(&output, "routeQuery")[0]["history"],
        "pop",
        "{output}"
    );
}

#[test]
fn create_related_save_closes_and_reads_again() {
    let mut page = Page::open(create_related_rows(), header(&["tenant.task"]), |_| {});
    let output = page.press("kn.record-header", "tenant.task");
    let json_api = json!({"Content-Type": "application/vnd.api+json"});
    let _ = output;
    let form = find_node(&page.tree()["root"], "$drawer-form").expect("the form");
    assert_eq!(form["model"]["status"], "ready", "{form}");
    // Starting values, no field typed: the cancel closes.
    assert_eq!(form["model"]["cancel"]["close"], true);
    let by_name = |name: &str| {
        form["model"]["fields"]
            .as_array()
            .and_then(|fields| fields.iter().find(|field| field["field"] == name))
            .map(|field| field["value"].clone())
    };
    assert_eq!(by_name("title"), Some(json!("Alpha")));
    assert_eq!(by_name("item"), Some(json!("r1")));
    // Starting values are not unsaved work: closing asks nothing; type, then it asks.
    let change = json!({"kind": "event", "session": "s1", "generation": "2",
        "node": "$drawer-form", "name": "change", "payload": {"field": "title", "value": "Plan B"}});
    page.core.handle(&change, Some(&page.now));
    let close = json!({"kind": "event", "session": "s1", "generation": "2",
        "node": "$drawer", "name": "$close", "payload": {}});
    let output = page.core.handle(&close, Some(&page.now)).to_json();
    let confirm = &effects(&output, "confirm")[0];
    assert_eq!(confirm["prompt"]["testId"], "unsaved", "{output}");
    let keep = json!({"kind": "answer", "id": confirm["id"], "result": {"confirmed": false}});
    page.core.handle(&keep, Some(&page.now));
    assert!(find_node(&page.tree()["root"], "$drawer").is_some());
    // Save: POST, then 201 closes the panel, toasts and reads the record again.
    let submit = json!({"kind": "event", "session": "s1", "generation": "2",
        "node": "$drawer-form", "name": "submit"});
    let output = page.core.handle(&submit, Some(&page.now)).to_json();
    let post = effects(&output, "http")
        .into_iter()
        .find(|effect| effect["method"] == "POST")
        .expect("the POST");
    assert_eq!(post["path"], "/api/tasks");
    assert_eq!(post["body"]["data"]["attributes"]["title"], "Plan B");
    assert_eq!(
        post["body"]["data"]["relationships"]["item"]["data"]["id"],
        "r1"
    );
    let output = page.answer(
        post["id"].as_str().expect("id"),
        201,
        json!({"jsonapi": {"version": "1.1"}, "data": {"type": "tasks", "id": "t9", "attributes": {"title": "Plan B", "item": "r1"}}}),
        json_api,
    );
    assert!(find_node(&page.tree()["root"], "$drawer").is_none());
    assert!(effects(&output, "navigate").is_empty(), "{output}");
    assert_eq!(effects(&output, "toast")[0]["text"], "blocks.form.saved");
    // The page's record reads again.
    assert!(
        effects(&output, "http")
            .iter()
            .any(|effect| effect["path"] == "/api/items/r1"),
        "{output}"
    );
}

#[test]
fn assigned_form_stays_a_link() {
    // R17: an active `form.page` or `form.section` assignment of the child keeps p8/23's link.
    for slot in ["form.page", "form.section"] {
        let page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
            fixture["manifest"]["slotAssignments"] = json!([
                {"name": "a", "slot": slot, "area": "app", "collection": "tasks",
                 "target": {"kind": "view", "ref": "tenant.task-form"}, "title": null, "sortOrder": 0}
            ]);
        });
        assert_eq!(page.actions()[0]["link"]["route"], "records.new", "{slot}");
    }
    // Another collection's, a setup one or another slot's does not.
    for assignment in [
        json!({"slot": "form.page", "area": "app", "collection": "items"}),
        json!({"slot": "form.page", "area": "setup", "collection": "tasks"}),
        json!({"slot": "detail.page", "area": "app", "collection": "tasks"}),
    ] {
        let page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
            fixture["manifest"]["slotAssignments"] = json!([assignment.clone()]);
        });
        assert!(page.actions()[0].get("link").is_none(), "{assignment}");
    }
}

#[test]
fn create_related_needs_the_create_right() {
    // The caller must be allowed to create the child.
    let page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
        fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["tasks"] =
            json!({"canRead": true, "canCreate": false});
    });
    assert!(page.actions().is_empty());
}

fn flows(names: &[&str]) -> Value {
    json!({"data": names.iter().map(|name| json!({
        "type": "launchable-flows", "id": format!("flw_{name}"),
        "attributes": {"name": name, "displayName": format!("Run {name}")}})).collect::<Vec<_>>(),
        "jsonapi": {"version": "1.1"}})
}

#[test]
fn flow() {
    let rows = json!([
        row("tenant.publish", "flow", json!({"flow": "publish"})),
        row("tenant.hidden", "flow", json!({"flow": "other"})),
    ]);
    let mut page = Page::open(rows, header(&["tenant.publish", "tenant.hidden"]), |_| {});
    // The launchable flows are read once for the page; until they answer, no flow action shows.
    let reads: Vec<&Value> = page
        .effects
        .iter()
        .filter(|effect| effect["path"] == "/api/launchable-flows")
        .collect();
    assert_eq!(reads.len(), 1, "{:?}", page.effects);
    assert!(page.actions().is_empty());
    let id = reads[0]["id"].as_str().expect("id").to_owned();
    page.answer(
        &id,
        200,
        flows(&["publish"]),
        json!({"Content-Type": "application/vnd.api+json"}),
    );
    let actions = page.actions();
    assert_eq!(
        actions.len(),
        1,
        "only a launchable flow shows: {actions:?}"
    );
    assert_eq!(actions[0]["key"], "tenant.publish");
    // P8/19's confirmation names the flow; the launch is `POST /api/flow-runs` with this record.
    let output = page.press("kn.record-header", "tenant.publish");
    let confirm = effects(&output, "confirm");
    assert_eq!(confirm[0]["prompt"]["testId"], "flow-launch", "{output}");
    assert_eq!(confirm[0]["prompt"]["name"], "Run publish");
    let id = confirm[0]["id"].as_str().expect("id").to_owned();
    let input = json!({"kind": "answer", "id": id, "result": {"confirmed": true}});
    let output = page.core.handle(&input, Some(&page.now.clone())).to_json();
    let http = effects(&output, "http");
    assert_eq!(http[0]["path"], "/api/flow-runs", "{output}");
    let relationships = &http[0]["body"]["data"]["relationships"];
    assert_eq!(
        relationships["flow"]["data"],
        json!({"type": "flows", "id": "flw_publish"})
    );
    assert_eq!(
        relationships["record"]["data"],
        json!({"type": "items", "id": "r1"})
    );
}

#[test]
fn when_fails_closed() {
    let mut rows = Vec::new();
    for (name, when) in [
        ("tenant.yes", "code = \"A-1\""),
        ("tenant.no", "code = \"B-2\""),
        ("tenant.broken", "amount >"),
        ("tenant.text", "name"),
        ("tenant.unknown", "nope = 1"),
        ("tenant.null", "TRUE"),
    ] {
        let mut each = row(
            name,
            "route",
            json!({"route": "records.list", "params": {"collection": "items"}}),
        );
        each["visibleWhen"] = json!(when);
        rows.push(each);
    }
    let names: Vec<&str> = rows.iter().filter_map(|row| row["name"].as_str()).collect();
    let page = Page::open(Value::Array(rows.clone()), header(&names), |_| {});
    let shown: Vec<String> = page
        .actions()
        .iter()
        .map(|action| action["key"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(shown, ["tenant.yes", "tenant.null"], "{shown:?}");
}

fn confirmed_update() -> Vec<Value> {
    let mut each = row("tenant.mark", "update", json!({"set": {"code": "B-2"}}));
    each["confirm"] = json!({"message": "Mark it?"});
    vec![each]
}

#[test]
fn busy_ignores_double_press() {
    let mut page = Page::open(
        Value::Array(confirmed_update()),
        header(&["tenant.mark"]),
        |_| {},
    );
    let first = page.press("kn.record-header", "tenant.mark");
    let confirm = effects(&first, "confirm");
    assert_eq!(confirm.len(), 1, "{first}");
    assert_eq!(confirm[0]["prompt"]["name"], "Mark it?");
    assert_eq!(page.actions()[0]["busy"], true);
    let second = page.press("kn.record-header", "tenant.mark");
    assert!(
        effects(&second, "confirm").is_empty() && effects(&second, "http").is_empty(),
        "{second}"
    );
    // Declined: nothing is sent and the control is free again.
    let id = confirm[0]["id"].as_str().expect("id");
    let input = json!({"kind": "answer", "id": id, "result": {"confirmed": false}});
    let output = page.core.handle(&input, Some(&page.now.clone())).to_json();
    assert!(effects(&output, "http").is_empty());
    assert_eq!(page.actions()[0]["busy"], false);
}

fn sent(page: &mut Page) -> String {
    let output = page.press("kn.record-header", "tenant.mark");
    effects(&output, "http")[0]["id"]
        .as_str()
        .expect("id")
        .to_owned()
}

fn done() -> Value {
    json!({"data": {"type": "items", "id": "r1", "attributes": {"code": "B-2"}}, "jsonapi": {"version": "1.1"}})
}

#[test]
fn reread_after_success() {
    let rows = json!([row(
        "tenant.mark",
        "update",
        json!({"set": {"code": "B-2"}})
    )]);
    let mut page = Page::open(rows, header(&["tenant.mark"]), |fixture| {
        fixture["manifest"]["messages"]["blocks.action.done"] = json!("Done.");
    });
    let id = sent(&mut page);
    let output = page.answer(
        &id,
        200,
        done(),
        json!({"Content-Type": "application/vnd.api+json"}),
    );
    let toasts = effects(&output, "toast");
    assert_eq!(toasts[0]["severity"], "success", "{output}");
    assert_eq!(toasts[0]["text"], "Done.");
    let reads: Vec<Value> = effects(&output, "http")
        .into_iter()
        .filter(|request| request["method"] == "GET")
        .collect();
    assert!(
        reads
            .iter()
            .any(|request| request["path"] == "/api/items/r1"),
        "{output}"
    );
    assert_eq!(page.actions()[0]["busy"], false);
}

#[test]
fn refusal_shows_the_servers_detail() {
    let rows = json!([row(
        "tenant.mark",
        "update",
        json!({"set": {"code": "B-2"}})
    )]);
    let mut page = Page::open(rows, header(&["tenant.mark"]), |_| {});
    let id = sent(&mut page);
    let body = json!({"errors": [{"status": "422", "code": "VALIDATION_FAILED", "detail": "Not allowed now."}]});
    let output = page.answer(&id, 422, body, json!({}));
    assert_eq!(
        effects(&output, "toast")[0]["text"],
        "Not allowed now.",
        "{output}"
    );
    assert_eq!(page.actions()[0]["busy"], false);
}

#[test]
fn stale_write() {
    let rows = json!([row(
        "tenant.mark",
        "update",
        json!({"set": {"code": "B-2"}})
    )]);
    let mut page = Page::open(rows, header(&["tenant.mark"]), |_| {});
    let id = sent(&mut page);
    let body = json!({"errors": [{"status": "409", "code": "STALE_WRITE", "detail": "Changed."}]});
    page.answer(&id, 409, body, json!({}));
    let detail = page.model("kn.record-detail");
    assert!(detail["conflict"].is_object(), "the reload offer: {detail}");
}

#[test]
fn locked_disabled() {
    let rows = json!([
        row("tenant.mark", "update", json!({"set": {"code": "B-2"}})),
        row(
            "tenant.open",
            "route",
            json!({"route": "records.list", "params": {"collection": "items"}})
        ),
    ]);
    let mut page = Page::open(rows, header(&["tenant.mark", "tenant.open"]), |fixture| {
        fixture["steps"][5]["input"]["result"]["body"]["data"]["meta"] =
            json!({"approval": {"pending": {"locked": {"update": true, "delete": true}}}});
    });
    let actions = page.actions();
    assert_eq!(
        item(&actions, "tenant.mark")["disabled"]["reason"],
        "Locked by approval"
    );
    assert!(
        item(&actions, "tenant.open").get("disabled").is_none(),
        "a route is not a write"
    );
    let output = page.press("kn.record-header", "tenant.mark");
    assert!(effects(&output, "http").is_empty(), "{output}");
}

#[test]
fn read_only_inert() {
    let rows = json!([row(
        "tenant.mark",
        "update",
        json!({"set": {"code": "B-2"}})
    )]);
    let mut page = Page::open(rows, header(&["tenant.mark"]), |fixture| {
        fixture["steps"][0]["input"]["readOnly"] = json!(true);
    });
    let actions = page.actions();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["disabled"]["reason"], "Read-only");
    let output = page.press("kn.record-header", "tenant.mark");
    assert!(effects(&output, "http").is_empty(), "{output}");
    assert_eq!(effects(&output, "inert").len(), 1, "{output}");
}

#[test]
fn read_only_create_related_is_inert() {
    // R19: no drawer opens in a read-only session.
    let mut page = Page::open(create_related_rows(), header(&["tenant.task"]), |fixture| {
        fixture["steps"][0]["input"]["readOnly"] = json!(true);
    });
    let output = page.press("kn.record-header", "tenant.task");
    assert_eq!(effects(&output, "inert").len(), 1, "{output}");
    assert!(find_node(&page.tree()["root"], "$drawer").is_none());
}

#[test]
fn order_placement_and_the_menu() {
    let mut rows = Vec::new();
    for (name, order, placement) in [
        ("tenant.d", 5, "menu"),
        ("tenant.b", 1, "primary"),
        ("tenant.a", 1, "primary"),
        ("tenant.c", 2, "primary"),
        ("tenant.e", 3, "primary"),
    ] {
        let mut each = row(
            name,
            "route",
            json!({"route": "records.list", "params": {"collection": "items"}}),
        );
        each["sortOrder"] = json!(order);
        each["placement"] = json!(placement);
        rows.push(each);
    }
    // The default page's header: no `actions` prop, so at most three primary buttons, the first
    // with the primary tone; the rest are in the More menu, before Delete.
    let page = Page::open(Value::Array(rows), None, |fixture| {
        fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]["nodes"]
            [0]["props"]["routes"] = json!({"list": "records.list"});
    });
    let actions = page.actions();
    let keys: Vec<&str> = actions.iter().filter_map(|a| a["key"].as_str()).collect();
    assert_eq!(keys, ["tenant.a", "tenant.b", "tenant.c"]);
    assert_eq!(actions[0]["tone"], "primary");
    assert_eq!(actions[1]["tone"], "neutral");
    let menu = page.model("kn.record-detail")["menu"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let keys: Vec<&str> = menu.iter().filter_map(|a| a["key"].as_str()).collect();
    assert_eq!(
        keys,
        ["tenant.e", "tenant.d", "delete"],
        "Delete stays last"
    );
}

// ---- `log-activity` (kn-dev spec p8/25 R27) ----

/// The slots page with a `composer` on the collection and one `log-activity` action.
fn log_page(config: Value, edit: impl FnOnce(&mut Value)) -> Page {
    Page::open(
        json!([row("tenant.log", "log-activity", config)]),
        header(&["tenant.log"]),
        |fixture| {
            fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"]["composer"] =
                json!(["note", "task"]);
            edit(fixture);
        },
    )
}

#[test]
fn log_activity_creates_an_entry() {
    let mut page = log_page(
        json!({"entryType": "task", "title": "Call them", "dueInDays": 3, "assignee": "$caller"}),
        |_| {},
    );
    let actions = page.actions();
    assert_eq!(actions.len(), 1, "{actions:?}");
    let output = page.press("kn.record-header", "tenant.log");
    let http = effects(&output, "http");
    assert_eq!(http.len(), 1, "{output}");
    assert_eq!(http[0]["method"], "POST");
    assert_eq!(http[0]["path"], "/api/record-entries");
    assert_eq!(
        http[0]["headers"]["Content-Type"],
        "application/vnd.api+json"
    );
    let data = &http[0]["body"]["data"];
    assert_eq!(
        data["attributes"],
        json!({"entryType": "task", "title": "Call them",
            "dueDate": "2026-04-03"})
    );
    assert_eq!(
        data["relationships"]["assignee"]["data"],
        json!({"type": "users", "id": "u1"})
    );
    assert_eq!(page.actions()[0]["busy"], true);
    assert!(effects(&page.press("kn.record-header", "tenant.log"), "http").is_empty());
}

#[test]
fn log_activity_follows_its_gates() {
    // A type the collection does not enable.
    let off = log_page(json!({"entryType": "note", "title": "x"}), |fixture| {
        fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"]["composer"] =
            json!(["task"]);
    });
    assert!(off.actions().is_empty());
    // No update on the record.
    let reader = log_page(json!({"entryType": "note", "title": "x"}), |fixture| {
        fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["items"]["canEdit"] =
            json!(false);
    });
    assert!(reader.actions().is_empty());
    // No title and no body, and no composer on the page to open.
    let blank = log_page(json!({"entryType": "note"}), |_| {});
    assert!(blank.actions().is_empty());
    // An assignee field the record has no value in: the task has none.
    let mut unset = log_page(
        json!({"entryType": "task", "title": "x", "assignee": {"$record": "nobody"}}),
        |_| {},
    );
    if let Some(action) = unset.actions().first() {
        assert_eq!(action["key"], "tenant.log");
        let output = unset.press("kn.record-header", "tenant.log");
        assert!(
            effects(&output, "http")[0]["body"]["data"]["relationships"]
                .get("assignee")
                .is_none()
        );
    }
}

/// Kn-dev spec p8/28 R8: an inline edit of a record field inside a drawer is unsaved work only
/// while its value differs from the record's.
#[test]
fn inline_edit_in_a_drawer_is_unsaved_work() {
    let wrapped = || {
        Page::open(json!([]), None, |fixture| {
            let definition = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]
                ["definition"];
            let page = definition["nodes"][0].clone();
            definition["nodes"] = json!([{"kind": "component", "id": "side", "type": "kn.drawer",
                "componentVersion": "1.0.0", "props": {"title": "Item", "openState": "picked"},
                "slots": {"children": [page]}, "events": {}}]);
            definition["state"] = json!({"picked": {"default": "r1",
                "schema": {"type": ["string", "null"], "maxLength": 64}}});
        })
    };
    let send = |page: &mut Page, node: &str, name: &str, payload: Value| {
        let input = json!({"kind": "event", "session": "s1", "generation": "2",
            "node": node, "name": name, "payload": payload});
        page.core.handle(&input, Some(&page.now)).to_json()
    };
    // Editing, nothing changed: closing asks nothing.
    let mut page = wrapped();
    assert!(find_node(&page.tree()["root"], "side").is_some());
    send(&mut page, "f-name", "editField", json!({}));
    let output = send(&mut page, "side", "$close", json!({}));
    assert!(effects(&output, "confirm").is_empty(), "{output}");
    assert!(find_node(&page.tree()["root"], "side").is_none());
    // A changed value asks; the original value again does not.
    let mut page = wrapped();
    send(&mut page, "f-name", "editField", json!({}));
    send(
        &mut page,
        "f-name",
        "fieldChange",
        json!({"value": "Alpha 2"}),
    );
    let output = send(&mut page, "side", "$close", json!({}));
    assert_eq!(effects(&output, "confirm").len(), 1, "{output}");
    assert!(find_node(&page.tree()["root"], "side").is_some());
    let mut page = wrapped();
    send(&mut page, "f-name", "editField", json!({}));
    send(
        &mut page,
        "f-name",
        "fieldChange",
        json!({"value": "Alpha 2"}),
    );
    send(
        &mut page,
        "f-name",
        "fieldChange",
        json!({"value": "Alpha"}),
    );
    let output = send(&mut page, "side", "$close", json!({}));
    assert!(effects(&output, "confirm").is_empty(), "{output}");
    // R8a: while the edit saves, the close waits for the answer.
    let mut page = wrapped();
    send(&mut page, "f-name", "editField", json!({}));
    send(
        &mut page,
        "f-name",
        "fieldChange",
        json!({"value": "Alpha 2"}),
    );
    let output = send(&mut page, "f-name", "commitField", json!({}));
    let id = effects(&output, "http")[0]["id"].clone();
    let output = send(&mut page, "side", "$close", json!({}));
    assert!(effects(&output, "confirm").is_empty(), "{output}");
    assert!(find_node(&page.tree()["root"], "side").is_some());
    let answer = json!({"kind": "answer", "id": id, "result": {"status": 200, "headers": {},
        "body": {"data": {"type": "items", "id": "r1", "attributes": {}}}}});
    page.core.handle(&answer, Some(&page.now));
    assert!(find_node(&page.tree()["root"], "side").is_none());
}
