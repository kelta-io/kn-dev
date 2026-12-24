//! Kn-dev spec p8/26: the selection, the bar, the job and Export, on the views list the way the
//! route list is drawn. [`Harness`] opens `kn.record-list.views.json`'s list over five records
//! (two a page) and answers every request itself; a test says only what the user does. Its inputs
//! are the fixture `render/models/kn.record-list.selection.json`
//! (`KN_WRITE_SELECTION_FIXTURE=1 cargo nextest run -p kn-ui-core write_selection_fixture`, then
//! record it with `KN_WRITE_CORE_FIXTURES=1 KN_FIXTURE=selection`).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::UiCore;

pub(crate) fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json")
}

const NAMES: [(&str, &str); 5] = [
    ("r1", "Alpha"),
    ("r2", "Beta"),
    ("r3", "Gamma"),
    ("r4", "Delta"),
    ("r5", "Epsilon"),
];

fn ok(body: Value) -> Value {
    json!({"status": 200, "headers": {"Content-Type": "application/vnd.api+json"}, "body": body})
}

/// A request handler a test adds: `(method, path, body)` to an answer.
pub(crate) type Handler = Box<dyn FnMut(&str, &str, &Value) -> Option<Value>>;

pub(crate) struct Harness {
    pub(crate) core: UiCore,
    pub(crate) now: String,
    pub(crate) log: Vec<Value>,
    pub(crate) requests: Vec<Value>,
    pub(crate) saved: Vec<Value>,
    pub(crate) effects: Vec<Value>,
    pub(crate) handler: Option<Handler>,
    slow: BTreeMap<String, u64>,
    answers: BTreeMap<String, Value>,
}

/// What a test may change before the list opens.
pub(crate) struct Setup {
    pub(crate) read_only: bool,
    pub(crate) max: Option<u64>,
    pub(crate) system: Vec<&'static str>,
    pub(crate) selectable: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            read_only: false,
            max: None,
            system: vec!["RUN_BULK_ACTIONS", "EXPORT_RECORDS"],
            selectable: true,
        }
    }
}

pub(crate) fn definition_and_manifest(setup: &Setup) -> (Value, Value, Value, Value) {
    let base = fixture("models/kn.record-list.views.json");
    let mut catalog = base["catalog"].clone();
    catalog[0]["props"]["properties"]["selectable"] = json!({"type": "boolean", "default": false});
    let mut definition =
        base["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"].clone();
    definition["nodes"][0]["props"]["selectable"] = Value::Bool(setup.selectable);
    let mut manifest = base["manifest"].clone();
    let system: serde_json::Map<String, Value> = setup
        .system
        .iter()
        .map(|name| ((*name).to_owned(), Value::Bool(true)))
        .collect();
    manifest["principal"]["permissions"]["systemPermissions"] = Value::Object(system);
    if let Some(max) = setup.max {
        manifest["settings"] = json!({"list.selection.max": max});
    }
    manifest["recordActions"] = json!([
        {"name": "publish", "collection": "items", "kind": "update", "scope": "selection",
         "label": "Publish", "sortOrder": 1, "config": {"set": {"state": "closed"}}},
        {"name": "notify", "collection": "items", "kind": "flow", "scope": "selection",
         "label": "Notify", "sortOrder": 2, "config": {"flow": "notify-flow"}},
        {"name": "close-one", "collection": "items", "kind": "update",
         "label": "Close", "sortOrder": 3, "config": {"set": {"state": "closed"}}},
        {"name": "bad-when", "collection": "items", "kind": "update", "scope": "selection",
         "label": "Bad", "sortOrder": 4, "visibleWhen": "true", "config": {"set": {"state": "closed"}}}
    ]);
    (catalog, definition, manifest, base["context"].clone())
}

impl Harness {
    pub(crate) fn open(setup: Setup, handler: Option<Handler>) -> Self {
        let base = fixture("models/kn.record-list.views.json");
        let (catalog, definition, manifest, context) = definition_and_manifest(&setup);
        let mut answers = BTreeMap::new();
        answers.insert(
            "/api/collection-definitions/items".to_owned(),
            base["steps"][4]["input"]["result"].clone(),
        );
        answers.insert(
            "/api/field-types".to_owned(),
            base["steps"][3]["input"]["result"].clone(),
        );
        answers.insert(
            "/api/launchable-flows".to_owned(),
            ok(json!({"data": [{"id": "f1", "type": "launchable-flows",
                "attributes": {"name": "notify-flow", "displayName": "Notify"}}], "links": {}})),
        );
        let now = base["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut harness = Self {
            core: UiCore::new(&catalog, manifest.clone(), context.clone()),
            now,
            log: Vec::new(),
            requests: Vec::new(),
            saved: Vec::new(),
            effects: Vec::new(),
            handler,
            slow: BTreeMap::new(),
            answers,
        };
        let mut open = json!({"kind": "open", "sizeClass": "regular",
            "target": {"definition": definition, "params": {}, "query": {}}});
        if setup.read_only {
            open["readOnly"] = Value::Bool(true);
        }
        harness.send(open);
        harness
    }

    pub(crate) fn send(&mut self, input: Value) -> Vec<Value> {
        self.log.push(input.clone());
        let output = self.core.handle(&input, Some(&self.now));
        let effects = output.effects;
        self.settle(effects.clone());
        effects
    }

    pub(crate) fn event(&mut self, name: &str, payload: Value) -> Vec<Value> {
        let generation = self.core.tree("s1").expect("session")["generation"].clone();
        let mut input = json!({"kind": "event", "session": "s1", "generation": generation,
            "node": "list", "name": name});
        if !payload.is_null() {
            input["payload"] = payload;
        }
        self.send(input)
    }

    fn items(&self, query: &Value) -> Value {
        let pairs: Vec<(String, String)> = query
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pair| Some((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned())))
            .collect();
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, v)| v.clone())
        };
        let mut rows: Vec<(&str, &str)> = NAMES.to_vec();
        if let Some(text) = get("filter[name][icontains]") {
            rows.retain(|(_, name)| name.to_lowercase().contains(&text.to_lowercase()));
        }
        if let Some(ids) = get("filter[id][in]") {
            let ids: Vec<&str> = ids.split(',').collect();
            rows.retain(|(id, _)| ids.contains(id));
        }
        let total = rows.len();
        let size: usize = get("page[size]")
            .and_then(|n| n.parse().ok())
            .unwrap_or(2)
            .clamp(1, 2);
        let size = if get("filter[id][in]").is_some() {
            total.max(1)
        } else {
            size
        };
        let number: usize = get("page[number]")
            .and_then(|n| n.parse().ok())
            .unwrap_or(1);
        let page: Vec<Value> = rows
            .iter()
            .skip((number - 1) * size)
            .take(size)
            .map(|(id, name)| {
                json!({"id": id, "type": "items", "attributes": {"name": name, "amount": 1,
                    "state": "open", "due": "2026-03-04", "updatedAt": "2026-03-01T09:00:00Z"}})
            })
            .collect();
        ok(
            json!({"data": page, "links": {}, "meta": {"page": {"number": number, "size": size,
            "total": total, "totalPages": total.div_ceil(size)}}}),
        )
    }

    fn settle(&mut self, effects: Vec<Value>) {
        let mut queue: std::collections::VecDeque<Value> = effects.into();
        let mut rounds = 0;
        while let Some(effect) = queue.pop_front() {
            rounds += 1;
            assert!(rounds < 500, "never settles");
            let Some(id) = effect["id"].as_str().map(str::to_owned) else {
                self.effects.push(effect);
                continue;
            };
            let result = match effect["kind"].as_str() {
                Some("http") => {
                    self.requests.push(effect.clone());
                    let path = effect["path"].as_str().unwrap_or_default().to_owned();
                    let method = effect["method"].as_str().unwrap_or_default().to_owned();
                    let body = effect["body"].clone();
                    let handled = self
                        .handler
                        .as_mut()
                        .and_then(|handler| handler(&method, &path, &body));
                    match handled {
                        Some(result) => result,
                        None if path == "/api/items" => self.items(&effect["query"]),
                        None if path == "/api/list-views" => ok(json!({"data": [], "links": {}})),
                        None if path == "/api/me/list-views" => {
                            json!({"status": 404, "headers": {},
                            "body": {"errors": [{"code": "NOT_FOUND", "status": "404"}]}})
                        }
                        None => self.answers.get(&path).cloned().unwrap_or_else(|| {
                            ok(
                                json!({"data": [], "links": {}, "meta": {"page": {"number": 1,
                                "size": 25, "total": 0, "totalPages": 0}}}),
                            )
                        }),
                    }
                }
                Some("files.save") => {
                    self.saved.push(effect.clone());
                    json!({"status": 200, "headers": {}})
                }
                Some("timer") => {
                    let after = effect["afterMs"].as_u64().unwrap_or(0);
                    if after <= 1000 {
                        json!({"fired": true})
                    } else {
                        self.slow.insert(id, after);
                        continue;
                    }
                }
                _ => {
                    self.effects.push(effect);
                    continue;
                }
            };
            let answer = json!({"kind": "answer", "id": id, "result": result});
            self.log.push(answer.clone());
            queue.extend(self.core.handle(&answer, Some(&self.now)).effects);
        }
    }

    /// Fires every long timer waiting (the job's poll).
    pub(crate) fn tick(&mut self) {
        let waiting: Vec<String> = std::mem::take(&mut self.slow).into_keys().collect();
        for id in waiting {
            let answer = json!({"kind": "answer", "id": id, "result": {"fired": true}});
            self.log.push(answer.clone());
            let effects = self.core.handle(&answer, Some(&self.now)).effects;
            self.settle(effects);
        }
    }

    pub(crate) fn model(&self) -> Value {
        let tree = self.core.tree("s1").expect("the session");
        let mut found = Value::Null;
        find(&tree["root"], "list", &mut found);
        found["model"].clone()
    }

    pub(crate) fn rows(&self) -> Vec<Value> {
        self.model()["body"]["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn writes(&self) -> Vec<&Value> {
        self.requests
            .iter()
            .filter(|r| r["method"] != "GET")
            .collect()
    }
}

fn find(node: &Value, id: &str, out: &mut Value) {
    if node["id"] == id {
        *out = node.clone();
        return;
    }
    for children in node["slots"]
        .as_object()
        .into_iter()
        .flat_map(|s| s.values())
    {
        for child in children.as_array().into_iter().flatten() {
            find(child, id, out);
        }
    }
}

pub(crate) fn selected(h: &Harness) -> Vec<String> {
    h.rows()
        .iter()
        .filter(|row| row["selected"] == true)
        .filter_map(|row| row["key"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn the_list_draws_a_selection_column_and_a_bar() {
    let mut h = Harness::open(Setup::default(), None);
    let model = h.model();
    assert_eq!(model["selection"]["mode"], "none", "{model}");
    assert_eq!(model["selection"]["headerState"], "unchecked");
    assert!(model.get("bar").is_none());
    assert_eq!(model["export"]["items"][0]["key"], "view");
    h.event("select", json!({"key": "r1"}));
    let model = h.model();
    assert_eq!(model["selection"]["count"], 1);
    assert_eq!(model["selection"]["headerState"], "mixed");
    assert_eq!(model["bar"]["countText"], "blocks.selection.count");
    // Only the selection actions the caller may press: no record-scope row, no `visibleWhen` one.
    let keys: Vec<&Value> = model["bar"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["key"])
        .collect();
    assert_eq!(keys, ["publish", "notify"], "{model}");
    assert_eq!(h.rows()[0]["title"], "Alpha");
    // Without the permission there is no bar and no column.
    let plain = Harness::open(
        Setup {
            system: vec![],
            ..Setup::default()
        },
        None,
    );
    assert!(
        plain.model().get("selection").is_none(),
        "{}",
        plain.model()
    );
    let off = Harness::open(
        Setup {
            selectable: false,
            ..Setup::default()
        },
        None,
    );
    assert!(off.model().get("selection").is_none());
    assert!(off.rows()[0].get("selected").is_none());
}

#[test]
fn a_range_and_the_page_select_and_clear() {
    let mut h = Harness::open(Setup::default(), None);
    h.event("selectRange", json!({"from": "r1", "to": "r2"}));
    assert_eq!(selected(&h), ["r1", "r2"]);
    assert_eq!(h.model()["selection"]["allOnPage"], true);
    h.event("selectPage", Value::Null);
    assert!(selected(&h).is_empty());
    h.event("selectPage", json!({"on": true}));
    assert_eq!(selected(&h).len(), 2);
    h.event("clearSelection", Value::Null);
    assert!(h.model().get("bar").is_none());
}

/// The effects a run of the update action sends, with the job answering `jobs`.
pub(crate) fn job_handler(
    failed: u64,
    log: std::rc::Rc<std::cell::RefCell<Vec<Value>>>,
) -> Handler {
    Box::new(move |method, path, body| {
        if path == "/api/bulk-jobs" && method == "POST" {
            log.borrow_mut().push(body.clone());
            let total = body["data"]["attributes"]["source"]["ids"]
                .as_array()
                .map_or(5, Vec::len) as u64;
            return Some(
                json!({"status": 201, "headers": {}, "body": {"data": {"id": "j1",
                "type": "bulk-jobs", "attributes": {"status": "RUNNING", "rowsTotal": total,
                "rowsProcessed": 0, "rowsSucceeded": 0, "rowsFailed": 0}}}}),
            );
        }
        if path == "/api/bulk-jobs/j1" && method == "GET" {
            return Some(ok(
                json!({"data": {"id": "j1", "type": "bulk-jobs", "attributes": {
                "status": "COMPLETED", "rowsTotal": 2, "rowsProcessed": 2,
                "rowsSucceeded": 2 - failed, "rowsFailed": failed}}}),
            ));
        }
        if path == "/api/bulk-jobs/j1/results" {
            return Some(ok(
                json!({"data": [{"id": "x", "type": "bulk-job-results", "attributes": {
                "row": 2, "outcome": "FAILED", "recordId": "r2",
                "errors": [{"code": "RECORD_LOCKED", "pointer": "/data/attributes/state"}]}}],
                "meta": {"page": {"number": 1, "size": 100, "total": 1, "totalPages": 1}}}),
            ));
        }
        None
    })
}

#[test]
fn a_run_sends_one_job_and_keeps_the_failed_rows_selected() {
    let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut h = Harness::open(Setup::default(), Some(job_handler(1, sent.clone())));
    h.event("selectPage", Value::Null);
    h.event("barAction", json!({"key": "publish"}));
    let confirm = h.model()["bulkConfirm"].clone();
    assert_eq!(confirm["count"], 2, "{confirm}");
    assert_eq!(confirm["titles"], json!(["Alpha", "Beta"]));
    assert!(confirm["check"].is_null(), "two rows need no Check first");
    h.event("confirmBulk", Value::Null);
    // One POST, naming the action and the ids, with no value and no flow.
    let bodies = sent.borrow().clone();
    assert_eq!(bodies.len(), 1);
    assert_eq!(
        bodies[0],
        json!({"data": {"type": "bulk-jobs", "attributes": {"action": "publish",
            "source": {"ids": ["r1", "r2"]}}}})
    );
    assert_eq!(h.model()["bulkJob"]["status"], "running");
    h.tick();
    let job = h.model()["bulkJob"].clone();
    assert_eq!(job["status"], "completed", "{job}");
    assert_eq!(job["failures"]["rows"][0]["title"], "Beta", "{job}");
    assert_eq!(job["failures"]["rows"][0]["field"], "state");
    assert_eq!(job["retry"]["count"], 1);
    assert_eq!(selected(&h), ["r2"], "the failed row stays selected");
    // Download the results: the host saves the file, no byte enters the core.
    h.event("downloadResults", Value::Null);
    let save = h.saved.last().expect("a files.save");
    assert_eq!(save["path"], "/api/bulk-jobs/j1/results");
    assert_eq!(save["accept"], "text/csv");
    // Retry failed opens the confirmation for the failed rows.
    h.event("retryFailed", Value::Null);
    assert_eq!(h.model()["bulkConfirm"]["count"], 1);
}

/// R11: a row deleted before the run fails, and is listed by the title it had when it was chosen:
/// no read answers for it any more.
#[test]
fn a_failed_row_that_is_gone_keeps_its_title() {
    let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let ran = sent.clone();
    let mut job = job_handler(1, sent);
    let handler: Handler = Box::new(move |method, path, body| {
        if path == "/api/items" && !ran.borrow().is_empty() {
            return Some(ok(json!({"data": [
                {"id": "r1", "type": "items", "attributes": {"name": "Alpha", "state": "open"}}],
                "links": {}, "meta": {"page": {"number": 1, "size": 2, "total": 1, "totalPages": 1}}})));
        }
        job(method, path, body)
    });
    let mut h = Harness::open(Setup::default(), Some(handler));
    h.event("selectPage", Value::Null);
    h.event("barAction", json!({"key": "publish"}));
    h.event("confirmBulk", Value::Null);
    h.tick();
    let job = h.model()["bulkJob"].clone();
    assert_eq!(job["failures"]["rows"][0]["title"], "Beta", "{job}");
}

#[test]
fn check_first_is_offered_over_25_rows_for_an_update() {
    // Thirty rows match: two a page.
    let handler: Handler = Box::new(|_, path, _| {
        (path == "/api/items").then(|| {
            ok(json!({"data": [
                {"id": "r1", "type": "items", "attributes": {"name": "A", "state": "open"}},
                {"id": "r2", "type": "items", "attributes": {"name": "B", "state": "open"}}],
                "links": {}, "meta": {"page": {"number": 1, "size": 2, "total": 30, "totalPages": 15}}}))
        })
    });
    let mut h = Harness::open(Setup::default(), Some(handler));
    h.event("selectPage", Value::Null);
    h.event("selectAllMatching", Value::Null);
    h.event("barAction", json!({"key": "publish"}));
    let confirm = h.model()["bulkConfirm"].clone();
    assert_eq!(confirm["count"], 30, "{confirm}");
    assert!(confirm["check"].is_object(), "{confirm}");
    assert_eq!(confirm["more"], "blocks.bulk.confirm.more");
    h.event("cancelBulk", Value::Null);
    h.event("barAction", json!({"key": "notify"}));
    assert!(
        h.model()["bulkConfirm"]["check"].is_null(),
        "a flow has no dry run"
    );
}

#[test]
fn export_builds_the_lists_own_query() {
    let mut h = Harness::open(Setup::default(), None);
    h.event("search", json!({"text": "a"}));
    h.event("export", json!({"scope": "view", "format": "json"}));
    let save = h.saved.last().expect("files.save");
    assert_eq!(save["path"], "/api/items/_export");
    assert_eq!(save["accept"], "application/json");
    let query = save["query"].as_array().unwrap();
    assert!(
        query.contains(&json!(["filter[name][icontains]", "a"])),
        "{query:?}"
    );
    assert!(query.contains(&json!(["fileFormat", "json"])));
    assert!(query.iter().any(|pair| pair[0] == "exportColumns"));
    // Selected rows: the ids.
    h.event("select", json!({"key": "r1"}));
    h.event("export", json!({"scope": "selected", "format": "csv"}));
    let save = h.saved.last().unwrap();
    assert!(
        save["query"]
            .as_array()
            .unwrap()
            .contains(&json!(["filter[id][in]", "r1"]))
    );
    assert_eq!(save["accept"], "text/csv");
}

#[test]
fn write_selection_fixture() {
    if std::env::var("KN_WRITE_SELECTION_FIXTURE").as_deref() != Ok("1") {
        return;
    }
    let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut h = Harness::open(Setup::default(), Some(job_handler(1, sent)));
    h.event("selectPage", Value::Null);
    h.event("page", json!({"number": 2}));
    h.event("select", json!({"key": "r3"}));
    h.event("page", json!({"number": 1}));
    h.event("barAction", json!({"key": "publish"}));
    h.event("confirmBulk", Value::Null);
    h.tick();
    h.event("downloadResults", Value::Null);
    h.event("dismissJob", Value::Null);
    h.event("clearSelection", Value::Null);
    h.event("export", json!({"scope": "view", "format": "csv"}));
    let base = fixture("models/kn.record-list.views.json");
    let (catalog, _, manifest, context) = definition_and_manifest(&Setup::default());
    let steps: Vec<Value> = h
        .log
        .iter()
        .map(|input| json!({"input": input, "expect": {"patches": [], "effects": []}}))
        .collect();
    let doc = json!({
        "description": "kn.record-list `selectable` (kn-dev spec p8/26 R1–R7, R9–R11, R26): the page's rows chosen, the selection kept across a page, one bulk job over the ids with its progress, the failed row kept selected, the results saved by the host (`files.save`), and the list's Export.",
        "runners": ["core"], "catalog": catalog, "manifest": manifest, "context": context, "steps": steps});
    let _ = base;
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-list.selection.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::write(
        path,
        format!("{}\n", serde_json::to_string_pretty(&doc).unwrap()),
    )
    .unwrap();
}
