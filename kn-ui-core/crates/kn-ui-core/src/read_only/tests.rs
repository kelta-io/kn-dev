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

// ---- `kn.record-list` (kn-dev spec p8/17 R17) ----

/// The collections the View's caller may list in these tests; every other collection (`users`, a
/// security area, and the system catalogs such as `field-types`) is refused by the relay.
const LISTABLE: [&str; 2] = ["items", "projects"];

/// The relay's answer for `path` (kn-dev spec p8/08 R14) to a caller who may list [`LISTABLE`]:
/// `listRecords`, `getRecord`, `aggregateRecords` and `getCollectionDefinition` of those, nothing
/// else.
fn relay_admits(path: &str) -> bool {
    let segments: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    match segments[..] {
        ["collection-definitions", name] => LISTABLE.contains(&name),
        [collection] | [collection, _] => LISTABLE.contains(&collection),
        _ => false,
    }
}

fn refused_answer() -> Value {
    json!({"status": 403, "headers": {"Content-Type": "application/vnd.api+json"},
        "body": {"errors": [{"status": "403", "code": "VIEW_REQUEST_REFUSED", "meta": {"reason": "not-in-catalog"}}]}})
}

/// `kn.record-list.json`'s answers by request path: each expected `http` effect's path with the
/// first answer to it. The items definition gains its collection id, so a list with views reads
/// its saved views.
fn answers_by_path(fixture: &Value) -> std::collections::BTreeMap<String, Value> {
    let mut asked = std::collections::BTreeMap::new();
    let mut answers = std::collections::BTreeMap::new();
    for step in fixture["steps"].as_array().into_iter().flatten() {
        let input = &step["input"];
        if input["kind"] == "answer"
            && let Some(path) = input["id"].as_str().and_then(|id| asked.get(id))
        {
            answers
                .entry(String::clone(path))
                .or_insert_with(|| input["result"].clone());
        }
        for effect in step["expect"]["effects"].as_array().into_iter().flatten() {
            if effect["kind"] == "http"
                && let (Some(id), Some(path)) = (effect["id"].as_str(), effect["path"].as_str())
            {
                asked.insert(id.to_owned(), path.to_owned());
            }
        }
    }
    if let Some(items) = answers.get_mut("/api/collection-definitions/items") {
        items["body"]["data"]["relationships"] =
            json!({"collection": {"data": {"type": "collections", "id": "c1"}}});
    }
    answers
}

/// One session of `kn.record-list.json`'s list as the View opens it (a `{definition}` target),
/// with every request answered: refused where `refuses` says, else by path from the fixture, else
/// an empty page.
struct ListSession {
    core: UiCore,
    now: String,
    answers: std::collections::BTreeMap<String, Value>,
    refuses: fn(&str) -> bool,
    /// Every `http` effect that left the core, in order.
    requests: Vec<Value>,
}

impl ListSession {
    fn open(
        read_only: bool,
        query: Value,
        refuses: fn(&str) -> bool,
        edit: impl FnOnce(&mut Value),
    ) -> Self {
        Self::open_with(read_only, query, refuses, edit, |_| {})
    }

    /// [`ListSession::open`] with `answer` applied to the answers by path first.
    fn open_with(
        read_only: bool,
        query: Value,
        refuses: fn(&str) -> bool,
        edit: impl FnOnce(&mut Value),
        answer: impl FnOnce(&mut std::collections::BTreeMap<String, Value>),
    ) -> Self {
        let fixture = fixture("models/kn.record-list.json");
        let mut definition =
            fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
                .clone();
        edit(&mut definition["nodes"][0]["props"]);
        let mut session = Self {
            core: UiCore::new(
                &fixture["catalog"],
                fixture["manifest"].clone(),
                fixture["context"].clone(),
            ),
            now: now(&fixture),
            answers: {
                let mut answers = answers_by_path(&fixture);
                answer(&mut answers);
                answers
            },
            refuses,
            requests: Vec::new(),
        };
        let mut open = json!({"kind": "open", "sizeClass": "regular",
            "target": {"definition": definition, "params": {}, "query": query}});
        if read_only {
            open["readOnly"] = Value::Bool(true);
        }
        let effects = session.core.handle(&open, Some(&session.now)).effects;
        session.settle(effects);
        session
    }

    fn settle(&mut self, effects: Vec<Value>) {
        let mut queue: std::collections::VecDeque<Value> = effects.into();
        let mut rounds = 0;
        while let Some(effect) = queue.pop_front() {
            rounds += 1;
            assert!(rounds < 500, "the list never settles");
            let result = match effect["kind"].as_str() {
                Some("http") => {
                    self.requests.push(effect.clone());
                    let path = effect["path"].as_str().unwrap_or_default();
                    if (self.refuses)(path) {
                        refused_answer()
                    } else {
                        self.answers.get(path).cloned().unwrap_or_else(|| {
                            json!({"status": 200, "headers": {}, "body": {"data": [], "links": {},
                                "meta": {"page": {"number": 1, "size": 25, "total": 0, "totalPages": 0}}}})
                        })
                    }
                }
                Some("timer") if effect["afterMs"].as_u64().is_some_and(|ms| ms <= 1000) => {
                    json!({"fired": true})
                }
                _ => continue,
            };
            let Some(id) = effect["id"].as_str() else {
                continue;
            };
            let answer = json!({"kind": "answer", "id": id, "result": result});
            queue.extend(self.core.handle(&answer, Some(&self.now)).effects);
        }
    }

    fn event(&mut self, name: &str, payload: Value) -> Vec<Value> {
        let effects = event(&mut self.core, &self.now.clone(), "list", name, payload);
        self.settle(effects.clone());
        effects
    }

    fn model(&self) -> Value {
        let tree = self.core.tree("s1").expect("the session");
        let mut found = Value::Null;
        find(&tree["root"], "list", &mut found);
        found["model"].clone()
    }

    fn paths(&self) -> Vec<&str> {
        self.requests
            .iter()
            .filter_map(|request| request["path"].as_str())
            .collect()
    }
}

/// The list with every prop R17 names, `views` on and its row actions, as an admin page sets it.
fn full_list(props: &mut Value) {
    props["views"] = Value::Bool(true);
    props["rowActions"] = json!(["edit", "delete"]);
}

fn no_refusal(_: &str) -> bool {
    false
}

fn list_view_read(path: &str) -> bool {
    path.starts_with("/api/list-views")
        || path.starts_with("/api/me/list-views")
        || path.starts_with("/api/me/setting-values")
}

#[test]
fn record_list_reads_no_list_view() {
    // The control: an ordinary session with `views` reads the saved views.
    let control = ListSession::open(false, json!({}), no_refusal, full_list);
    assert!(
        control.paths().iter().any(|path| list_view_read(path)),
        "{:?}",
        control.paths()
    );
    assert!(
        control.model().get("views").is_some(),
        "{}",
        control.model()
    );

    let mut list = ListSession::open(true, json!({}), |path| !relay_admits(path), full_list);
    let model = list.model();
    assert_eq!(model["status"], "ready", "{model}");
    assert_eq!(model["list"]["status"], "ready", "{model}");
    // No picker, mode switcher, column chooser, filter builder or save control.
    for member in [
        "views",
        "mode",
        "modeField",
        "columnChooser",
        "filterBuilder",
        "dialog",
    ] {
        assert!(model.get(member).is_none(), "{member}: {model}");
    }
    // The props' table: `columnLayout`'s headings, `defaultSort`, `filters`.
    let columns: Vec<&str> = model["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|column| column["label"].as_str())
        .collect();
    assert!(columns.contains(&"Total"), "{model}");
    let amount = model["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|column| column["field"] == "amount")
        .expect("the amount column");
    assert_eq!(amount["sort"], "desc", "{model}");
    let filters: Vec<&str> = model["filters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|filter| filter["field"].as_str())
        .collect();
    assert_eq!(filters, ["state", "tags"], "{model}");
    // The list's reads go with the fixed filter and the default sort.
    let first = list
        .requests
        .iter()
        .find(|request| request["path"] == "/api/items")
        .expect("the page");
    assert!(
        first["query"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|pair| pair == &json!(["sort", "-amount"])),
        "{first}"
    );
    // What views mode would do instead does nothing: no saved view, mode choice or column write.
    for (name, payload) in [
        ("mode", json!({"mode": "kanban"})),
        ("selectView", json!({"view": "v1"})),
        ("columns", json!({"fields": ["name"]})),
        ("group", json!({"field": "state"})),
        ("viewSave", Value::Null),
        ("dialogSubmit", Value::Null),
    ] {
        let effects = list.event(name, payload);
        assert!(writes(&effects).is_empty(), "{name}: {effects:?}");
    }
    assert!(
        !list.paths().iter().any(|path| list_view_read(path)),
        "{:?}",
        list.paths()
    );
    assert!(
        list.requests
            .iter()
            .all(|request| request["method"] == "GET"),
        "{:?}",
        list.requests
    );
}

#[test]
fn record_list_without_aggregate_has_no_totals() {
    // The control: grouped by the URL, an ordinary views list reads its totals.
    let group = json!({"group": "state"});
    let control = ListSession::open(false, group.clone(), no_refusal, full_list);
    assert!(
        control
            .paths()
            .iter()
            .any(|path| path.ends_with("/_aggregate")),
        "{:?}",
        control.paths()
    );
    // Read-only, with `_aggregate` refused too: the table draws, with no totals and no error.
    let list = ListSession::open(
        true,
        group,
        |path| !relay_admits(path) || path.ends_with("/_aggregate"),
        full_list,
    );
    let model = list.model();
    assert_eq!(model["status"], "ready", "{model}");
    assert_eq!(model["list"]["status"], "ready", "{model}");
    assert!(model["list"]["error"].is_null(), "{model}");
    assert!(model.get("groups").is_none(), "{model}");
    assert_eq!(model["rows"].as_array().map(Vec::len), Some(2), "{model}");
    assert!(
        !list
            .paths()
            .iter()
            .any(|path| path.ends_with("/_aggregate")),
        "{:?}",
        list.paths()
    );
}

fn project_cell(model: &Value, row: usize) -> Value {
    let index = model["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .position(|column| column["field"] == "project")
        .expect("the project column");
    model["rows"][row]["cells"][index].clone()
}

/// The project the first row references, as a record id.
const PROJECT: &str = "0190a0c0-0000-7000-8000-000000000001";

/// The fixture's answers with the first row's project, and its read, under [`PROJECT`].
fn project_ids(answers: &mut std::collections::BTreeMap<String, Value>) {
    if let Some(items) = answers.get_mut("/api/items") {
        items["body"]["data"][0]["relationships"]["project"]["data"]["id"] = Value::from(PROJECT);
    }
    if let Some(projects) = answers.get_mut("/api/projects") {
        projects["body"]["data"][0]["id"] = Value::from(PROJECT);
    }
}

#[test]
fn record_list_reference_refused_shows_id() {
    let refuses: fn(&str) -> bool =
        |path| path == "/api/projects" || path == "/api/collection-definitions/projects";
    let list = ListSession::open_with(true, json!({}), refuses, |_| {}, project_ids);
    let model = list.model();
    assert_eq!(model["list"]["status"], "ready", "{model}");
    assert!(
        list.paths().contains(&"/api/projects"),
        "{:?}",
        list.paths()
    );
    // The target's read was refused: its id, unlinked.
    assert_eq!(project_cell(&model, 0), json!({"text": PROJECT}), "{model}");
    // A projected label is the server's own, as before.
    assert_eq!(project_cell(&model, 1)["text"], "Projected", "{model}");
    // The control: an ordinary session shows a refused target as unavailable.
    let control = ListSession::open_with(false, json!({}), refuses, |_| {}, project_ids);
    let cell = project_cell(&control.model(), 0);
    assert!(cell.get("unavailable").is_some(), "{cell}");
    // Answered, the label shows as before.
    let read = ListSession::open_with(true, json!({}), no_refusal, |_| {}, project_ids);
    assert_eq!(project_cell(&read.model(), 0)["text"], "Apollo");
}

/// Kn-dev spec p8/17 R17: every read a read-only `kn.record-list` makes, through each thing a
/// person can do with it, is one the relay admits for a caller who may list the collection, or
/// one of these, which the relay refuses and the list draws without.
const REFUSED_READS: [(&str, &str); 2] = [
    (
        "/api/field-types",
        "a system catalog: the core reads it as empty, so every field draws as text",
    ),
    (
        "/api/collection-definitions/users",
        "a security area's definition: the related column `owner.email` is left out",
    ),
];

#[test]
fn record_list_reads_are_listed() {
    let mut list = ListSession::open(true, json!({}), |path| !relay_admits(path), full_list);
    assert_eq!(list.model()["list"]["status"], "ready", "{}", list.model());
    for (name, payload) in [
        ("search", json!({"text": "Al"})),
        ("sort", json!({"field": "name"})),
        ("filter", json!({"field": "state", "value": "open"})),
        ("filterText", json!({"field": "tags", "text": "[\"red\"]"})),
        ("page", json!({"number": 2})),
        ("retryList", Value::Null),
        ("open", json!({"key": "r1"})),
        ("delete", json!({"key": "r1"})),
        ("confirmDelete", Value::Null),
    ] {
        list.event(name, payload);
    }
    let effects = list.core.handle(
        &json!({"kind": "realtime", "frame": {"type": "record.changed", "collection": "items",
            "recordId": "r1", "changeType": "UPDATED", "timestamp": "2026-11-28T10:00:00Z"}}),
        Some(&list.now.clone()),
    );
    list.settle(effects.effects);

    let mut refused = std::collections::BTreeSet::new();
    for request in &list.requests {
        let path = request["path"].as_str().unwrap_or_default();
        assert_eq!(request["method"], "GET", "{request}");
        if relay_admits(path) {
            // A JSON:API family the operation's tool declares.
            for pair in request["query"].as_array().into_iter().flatten() {
                let name = pair[0].as_str().unwrap_or_default();
                assert!(
                    ["filter[", "page[", "fields["]
                        .iter()
                        .any(|family| name.starts_with(family))
                        || matches!(name, "sort" | "include"),
                    "{request}"
                );
            }
        } else {
            assert!(
                REFUSED_READS.iter().any(|(listed, _)| *listed == path),
                "an unlisted read: {request}"
            );
            refused.insert(path.to_owned());
        }
    }
    let listed: std::collections::BTreeSet<String> = REFUSED_READS
        .iter()
        .map(|(path, _)| (*path).to_owned())
        .collect();
    assert_eq!(refused, listed, "each listed read is still made");
    // The page reads happened: the list, its search and its sort.
    let pages = list
        .requests
        .iter()
        .filter(|request| request["path"] == "/api/items")
        .count();
    assert!(pages >= 6, "{:?}", list.paths());
}

/// Kn-dev spec p8/26 R30: a read-only session draws no selection column and no bar, Export is
/// drawn disabled and a press reports `inert`, and no job or file leaves the core.
#[test]
fn selection_and_export_are_inert() {
    use crate::models::list_selection::tests::{Harness, Setup};
    let setup = || Setup {
        read_only: true,
        ..Setup::default()
    };
    // The control: an ordinary session draws both and saves the export.
    let mut control = Harness::open(Setup::default(), None);
    assert!(control.model().get("selection").is_some());
    control.event("export", json!({"scope": "view", "format": "csv"}));
    assert_eq!(control.saved.len(), 1);

    let mut h = Harness::open(setup(), None);
    let model = h.model();
    assert_eq!(model["status"], "ready", "{model}");
    assert!(model.get("selection").is_none(), "{model}");
    assert!(model.get("bar").is_none(), "{model}");
    assert!(
        h.model()["rows"][0].get("selected").is_none()
            && h.model()["rows"][0].get("title").is_none()
    );
    assert_eq!(
        model["export"]["disabled"]["reason"],
        "blocks.action.readOnly"
    );
    let mut effects = Vec::new();
    for (name, payload) in [
        ("select", json!({"key": "r1"})),
        ("selectPage", Value::Null),
        ("barAction", json!({"key": "publish"})),
        ("confirmBulk", Value::Null),
        ("export", json!({"scope": "view", "format": "csv"})),
    ] {
        effects.extend(h.event(name, payload));
    }
    assert!(h.model().get("bulkConfirm").is_none() && h.model().get("bar").is_none());
    assert!(h.saved.is_empty(), "no file is saved: {:?}", h.saved);
    assert!(h.writes().is_empty(), "{:?}", h.writes());
    assert!(
        effects
            .iter()
            .any(|effect| effect["kind"] == "inert" && effect["action"] == "invoke"),
        "{effects:?}"
    );
    // The guard itself: egress never emits a saved file of a read-only session.
    let mut io = Io::default();
    io.read_only.insert(1);
    let file = crate::egress::SaveRequest {
        path: "/api/items/_export",
        query: &[],
        accept: "text/csv",
        name: "items.csv",
    };
    let cont = || HttpCont::Block {
        controller: 1,
        node: "n".into(),
        step: "s".into(),
    };
    assert_eq!(io.save(1, &file, cont()), None);
    assert!(io.save(2, &file, cont()).is_some());
}

/// Kn-dev spec p11/03 R8: the two computations leave a read-only session, by their exact paths, and
/// nothing beside them.
#[test]
fn only_the_two_computations_leave_as_a_post() {
    let mut io = Io::default();
    io.read_only.insert(1);
    let sent = |request: Request| {
        let mut request = Some(request);
        !io.refuses(1, &request.take().expect("a request"))
    };
    for path in super::COMPUTATIONS {
        assert!(sent(Request::post(path, json!({}), 1000)), "{path}");
        let mut other = Request::post(path, json!({}), 1000);
        other.method = "PATCH";
        assert!(!sent(other), "PATCH {path}");
        let mut asked = Request::post(path, json!({}), 1000);
        asked.query.push(("a".to_owned(), "b".to_owned()));
        assert!(!sent(asked), "{path} with a query");
    }
    for path in [
        "/api/report-runs/",
        "/api/report-runs/r1",
        "/api/report-runs?mode=background",
        "/api/report-previews/../reports",
        "/api/Report-Runs",
        "/api/report-drills",
        "/api/report-drivers",
        "/api/report-drafts",
        "/api/reports",
    ] {
        assert!(!sent(Request::post(path, json!({}), 1000)), "{path}");
    }
}

/// Kn-dev spec p11/03 R8: the core's guard, kn-mcp's relay, the view app's host and core's
/// computations name the same two paths.
#[test]
fn computations_agree() {
    let named = |file: &str, after: &str| -> std::collections::BTreeSet<String> {
        let path = format!("{}/../../../{file}", env!("CARGO_MANIFEST_DIR"));
        let source = std::fs::read_to_string(&path).expect("the source");
        let (_, rest) = source
            .split_once(after)
            .unwrap_or_else(|| panic!("no {after} in {file}"));
        let (list, _) = rest.split_once("];").expect("the list's end");
        list.split(['"', '\''])
            .filter(|part| part.starts_with("/api/"))
            .map(str::to_owned)
            .collect()
    };
    let own: std::collections::BTreeSet<String> = super::COMPUTATIONS.map(str::to_owned).into();
    assert_eq!(
        named(
            "kn-mcp/crates/kn-mcp/src/view.rs",
            "pub const COMPUTATIONS: [(&str, &str); 2] = ["
        ),
        own
    );
    assert_eq!(
        named(
            "kn-sdk-web/packages/mcp-view/src/host.ts",
            "export const COMPUTATIONS: readonly string[] = ["
        ),
        own
    );
    assert!(own.is_subset(&named(
        "kn-core/crates/core-authz/src/delegated.rs",
        "pub const COMPUTE_ONLY: &[&str] = &["
    )));
}
