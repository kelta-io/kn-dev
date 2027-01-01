//! The pure control models (kn-dev spec p2/46 R25, R48): what a key's widget derives from its
//! props and data, each checked on its shared vectors in kn-protocol `ui/conformance/<control>/`.

pub(crate) mod activity;
pub(crate) mod approval_strip;
pub(crate) mod blocks;
pub(crate) mod chart;
pub(crate) mod chart_axes;
pub(crate) mod chart_kinds;
pub(crate) mod dashboard;
pub(crate) mod data_table;
pub(crate) mod date_range;
pub(crate) mod defined_values;
pub(crate) mod draft_grid;
pub(crate) mod entry_form;
#[cfg(test)]
pub(crate) mod entry_harness;
pub(crate) mod favorites;
pub(crate) mod form_summary;
#[cfg(test)]
pub(crate) mod home_harness;
pub(crate) mod home_reports;
pub(crate) mod html_document;
pub(crate) mod image;
pub(crate) mod inbox;
pub(crate) mod interval_tree;
pub(crate) mod layout;
pub(crate) mod line_grid;
#[cfg(test)]
pub(crate) mod lines_harness;
pub(crate) mod list_selection;
pub(crate) mod map;
pub(crate) mod menu_tree;
pub(crate) mod module_call;
pub(crate) mod module_route_button;
#[cfg(test)]
mod money_tests;
pub(crate) mod org_node_usage;
pub(crate) mod own_setting;
pub(crate) mod pivot;
pub(crate) mod property_list;
pub(crate) mod record_actions;
pub(crate) mod record_composer;
pub(crate) mod record_detail;
pub(crate) mod record_form;
pub(crate) mod record_input;
pub(crate) mod record_links;
pub(crate) mod record_list;
pub(crate) mod record_list_views;
pub(crate) mod record_move;
pub(crate) mod record_page;
pub(crate) mod record_pager;
pub(crate) mod record_reports;
pub(crate) mod record_values;
pub(crate) mod record_when;
pub(crate) mod record_write;
pub(crate) mod related_record;
pub(crate) mod report_ask;
pub(crate) mod report_block;
pub(crate) mod report_changed;
pub(crate) mod report_draft;
pub(crate) mod report_drill;
pub(crate) mod report_files;
#[cfg(test)]
pub(crate) mod report_harness;
pub(crate) mod report_page;
pub(crate) mod report_sent;
pub(crate) mod report_share;
pub(crate) mod report_summary;
pub(crate) mod row_actions;
pub(crate) mod signature;
pub(crate) mod slider;
pub(crate) mod split_view;
pub(crate) mod stage_path;
pub(crate) mod stat;
pub(crate) mod tag_input;
pub(crate) mod timeline;
pub(crate) mod tree;
pub(crate) mod tree_block;
pub(crate) mod upload_button;
pub(crate) mod value_input;
pub(crate) mod wizard;

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;

    /// The `cases` of a kn-protocol `ui/conformance/` vector file.
    pub(crate) fn vectors(name: &str) -> Vec<Value> {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        let file: Value =
            serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"));
        file["cases"].as_array().cloned().unwrap_or_default()
    }

    /// Every event name a block model matches on, so the drive below reaches each handler.
    const EVENTS: &[&str] = &[
        "action",
        "activate",
        "add",
        "addPoint",
        "applyCustom",
        "ask",
        "back",
        "calendar",
        "calendarDay",
        "calendarStep",
        "calendarToday",
        "cancel",
        "toggleDone",
        "attach",
        "cancelAction",
        "cancelDelete",
        "cancelRemove",
        "cancelField",
        "change",
        "choose",
        "clear",
        "click",
        "commitField",
        "confirmAction",
        "confirmDelete",
        "confirmRemove",
        "delete",
        "dialogCancel",
        "dialogSubmit",
        "dismiss",
        "dismissMove",
        "divider",
        "download",
        "drag",
        "edit",
        "editField",
        "expand",
        "fieldChange",
        "groupTab",
        "keepEditing",
        "key",
        "loadMore",
        "locate",
        "menu",
        "more",
        "move",
        "next",
        "open",
        "page",
        "pan",
        "peek",
        "peekClose",
        "pick",
        "publish",
        "question",
        "relatedPage",
        "release",
        "reload",
        "reloadRecord",
        "remove",
        "rename",
        "resize",
        "retry",
        "rowAction",
        "save",
        "setType",
        "scanStart",
        "search",
        "select",
        "selectRow",
        "selected",
        "sign",
        "stroke",
        "submit",
        "toggle",
        "toggleSeries",
        "update",
        "viewport",
        "zoom",
        "access",
        "close",
        "copy",
        "drill",
        "input",
        "mode",
        "notice",
        "sheet",
        "$background",
    ];

    /// The second steps of a two-step handler: what follows an edit, a delete or a choice.
    const FOLLOW_UPS: &[&str] = &[
        "commitField",
        "confirmAction",
        "confirmDelete",
        "dialogSubmit",
        "move",
        "save",
        "sign",
        "submit",
    ];

    /// Effects that reach a host port (kn-dev spec p8/08 R9): the View offers none.
    const PORTS: &[&str] = &[
        "upload",
        "files.pick",
        "files.save",
        "files.capture",
        "files.share",
        "ink.render",
        "scanner.scan",
        "location.locate",
    ];

    fn components<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        if node["kind"] == "component" {
            out.push(node);
        }
        for children in node["slots"]
            .as_object()
            .into_iter()
            .flat_map(|slots| slots.values())
        {
            for child in children.as_array().into_iter().flatten() {
                components(child, out);
            }
        }
    }

    /// The first few `key` and `id` strings of a node's model: what a payload names.
    fn names(value: &Value, member: &str, out: &mut Vec<String>) {
        if out.len() >= 3 {
            return;
        }
        match value {
            Value::Object(map) => {
                if let Some(Value::String(name)) = map.get(member) {
                    out.push(name.clone());
                }
                for inner in map.values() {
                    names(inner, member, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| names(item, member, out)),
            _ => {}
        }
    }

    fn payloads(node: &Value) -> Vec<Value> {
        let mut keys = Vec::new();
        names(&node["model"], "key", &mut keys);
        let mut ids = Vec::new();
        names(&node["model"], "id", &mut ids);
        let mut out = vec![
            Value::Null,
            serde_json::json!({"value": "a"}),
            serde_json::json!({"value": true}),
            serde_json::json!({"text": "a"}),
            serde_json::json!({"percent": 30}),
            serde_json::json!({"index": 0, "key": "ArrowRight"}),
        ];
        out.extend(
            keys.into_iter()
                .map(|key| serde_json::json!({"key": key, "value": key})),
        );
        out.extend(
            ids.into_iter()
                .map(|id| serde_json::json!({"id": id, "row": 0, "action": 0})),
        );
        out
    }

    /// Answers what `effects` ask, as a generous host would (every read an empty page, every
    /// confirm a yes, every short timer fired), and names each write or port it sees.
    fn drive(core: &mut crate::UiCore, now: &str, effects: Vec<Value>, seen: &mut Vec<Value>) {
        let mut queue: std::collections::VecDeque<Value> = effects.into();
        let mut rounds = 0;
        while let Some(effect) = queue.pop_front() {
            rounds += 1;
            if rounds > 200 {
                break;
            }
            let kind = effect["kind"].as_str().unwrap_or_default();
            let result = match kind {
                "http" if effect["method"] == "GET" => serde_json::json!({
                    "status": 200,
                    "headers": {},
                    "body": {"data": [], "links": {}, "meta": {"page": {"total": 0}}},
                }),
                "http" => {
                    // A read-only session's guard answers every write itself (kn-dev spec p8/10
                    // R14): one reaching the host is the failure.
                    seen.push(effect.clone());
                    serde_json::json!({"status": 403, "headers": {}, "body": {"errors": [{"status": "403", "code": "VIEW_REQUEST_REFUSED"}]}})
                }
                kind if PORTS.contains(&kind) => {
                    seen.push(effect.clone());
                    continue;
                }
                "confirm" => serde_json::json!({"confirmed": true}),
                "timer" if effect["afterMs"].as_u64().is_some_and(|ms| ms <= 1000) => {
                    serde_json::json!({"fired": true})
                }
                _ => continue,
            };
            let Some(id) = effect["id"].as_str() else {
                continue;
            };
            let input = serde_json::json!({"kind": "answer", "id": id, "result": result});
            queue.extend(core.handle(&input, Some(now)).effects);
        }
    }

    /// Whether `effect` is a `POST` the relay admits (kn-dev spec p11/03 R8): one of the two exact
    /// paths, no query, a live run and no member the relay refuses (a summary, a kept run).
    fn computes(effect: &Value) -> bool {
        let members = |value: &Value, allowed: &[&str]| {
            value.as_object().is_none_or(|object| {
                object
                    .keys()
                    .all(|member| allowed.contains(&member.as_str()))
            })
        };
        let data = &effect["body"]["data"];
        effect["kind"] == "http"
            && effect["method"] == "POST"
            && effect["path"]
                .as_str()
                .is_some_and(|path| crate::read_only::COMPUTATIONS.contains(&path))
            && effect["query"].as_array().is_none_or(Vec::is_empty)
            && data.is_object()
            && members(&effect["body"], &["data"])
            && members(data, &["type", "attributes", "relationships"])
            && members(
                &data["attributes"],
                &["parameters", "timeZone", "datasets", "mode", "definition"],
            )
            && (data["attributes"]["mode"].is_null() || data["attributes"]["mode"] == "live")
            && members(&data["relationships"], &["report"])
    }

    /// kn-dev spec p8/08 R9, p8/10 R16: a block the view app draws (kn-protocol
    /// `ui/mcp-view/catalog.json`), in the read-only session the View opens, lets only `GET`s
    /// reach the host and asks for no host port. The one admitted case is a report's live
    /// computation (kn-dev spec p11/03 R8, [`computes`]); the caller's own preference is the
    /// guard's refusal now. Every render fixture is replayed with its opens
    /// read-only, then every event this core's models match on (other than those the definition
    /// wires to actions) is sent to each drawn node of a kept key with a few payloads, and every
    /// request that follows is answered.
    #[test]
    fn only_excluded_blocks_write_or_use_ports() {
        let root = format!("{}/../../../kn-protocol/ui", env!("CARGO_MANIFEST_DIR"));
        let catalog: Value = serde_json::from_str(
            &std::fs::read_to_string(format!("{root}/mcp-view/catalog.json"))
                .expect("the view app catalog"),
        )
        .expect("json");
        let kept: std::collections::BTreeSet<String> = catalog
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["key"].as_str().map(str::to_owned))
            .collect();
        assert!(
            kept.contains("kn.accordion")
                && kept.contains("kn.record-detail")
                && kept.contains("kn.record-list")
                && !kept.contains("kn.record-form"),
            "{kept:?}"
        );

        let mut files = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(format!(
            "{root}/conformance/render"
        ))];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("fixtures").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|ext| ext == "json") {
                    files.push(path);
                }
            }
        }
        files.sort();

        let mut driven = std::collections::BTreeSet::new();
        let mut writes = Vec::new();
        for path in files {
            let fixture: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture"))
                    .expect("json");
            let now = fixture["context"]["now"]
                .as_str()
                .unwrap_or("2026-01-01T00:00:00Z")
                .to_owned();
            let mut core = crate::UiCore::new(
                &fixture["catalog"],
                fixture["manifest"].clone(),
                fixture["context"].clone(),
            );
            let mut sessions = std::collections::BTreeSet::new();
            for step in fixture["steps"].as_array().into_iter().flatten() {
                let mut input = step["input"].clone();
                if input["kind"] == "open" {
                    input["readOnly"] = Value::Bool(true);
                }
                for patch in core.handle(&input, Some(&now)).patches {
                    if let Some(session) = patch["session"].as_str() {
                        sessions.insert(session.to_owned());
                    }
                }
            }
            for session in sessions {
                let Some(tree) = core.tree(&session).cloned() else {
                    continue;
                };
                let mut nodes = Vec::new();
                components(&tree["root"], &mut nodes);
                for node in nodes {
                    let key = node["key"].as_str().unwrap_or_default();
                    if !kept.contains(key) || node["status"] != "ready" {
                        continue;
                    }
                    driven.insert(key.to_owned());
                    let id = node["id"].as_str().unwrap_or_default();
                    // An event the definition wires runs the view's actions, which kn-mcp's check
                    // refuses when they write (R3: `navigate`, `submitForm`, `invoke`); the drive
                    // is of the blocks' own handlers.
                    let wired: Vec<&str> = node["events"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    for name in EVENTS.iter().filter(|name| !wired.contains(name)) {
                        for payload in payloads(node) {
                            let Some(generation) =
                                core.tree(&session).map(|tree| tree["generation"].clone())
                            else {
                                continue;
                            };
                            let mut input = serde_json::json!({
                                "kind": "event", "session": session, "generation": generation,
                                "node": id, "name": name,
                            });
                            if !payload.is_null() {
                                input["payload"] = payload;
                            }
                            let mut seen = Vec::new();
                            let output = core.handle(&input, Some(&now));
                            let changed = !output.patches.is_empty();
                            drive(&mut core, &now, output.effects, &mut seen);
                            // A step that changed the node may open a second one (a confirm, a
                            // commit, a move): each of those follows it once.
                            if changed {
                                for then in FOLLOW_UPS.iter().filter(|then| !wired.contains(then)) {
                                    let Some(generation) =
                                        core.tree(&session).map(|tree| tree["generation"].clone())
                                    else {
                                        continue;
                                    };
                                    let mut next = input.clone();
                                    next["name"] = Value::from(*then);
                                    next["generation"] = generation;
                                    let effects = core.handle(&next, Some(&now)).effects;
                                    drive(&mut core, &now, effects, &mut seen);
                                }
                            }
                            for effect in seen.into_iter().filter(|effect| !computes(effect)) {
                                writes.push(format!(
                                    "{}: {key} `{name}` sent {} {} {}",
                                    path.file_name().unwrap_or_default().to_string_lossy(),
                                    effect["kind"].as_str().unwrap_or_default(),
                                    effect["method"].as_str().unwrap_or_default(),
                                    effect["path"]
                                        .as_str()
                                        .or(effect["url"].as_str())
                                        .unwrap_or_default(),
                                ));
                            }
                        }
                    }
                }
            }
        }
        writes.sort();
        writes.dedup();
        assert!(
            writes.is_empty(),
            "a kept block wrote or used a port:\n{}",
            writes.join("\n")
        );
        // The drive reached the kept blocks that keep a model of their own.
        for key in [
            "kn.accordion",
            "kn.alert",
            "kn.tabs",
            "kn.data-table",
            "kn.chart",
            "kn.wizard",
            "kn.record-detail",
            "kn.record-list",
        ] {
            assert!(driven.contains(key), "no fixture drew {key}: {driven:?}");
        }
    }

    /// The slots fixture's page with `kn.record-header` 1.2.0's props on its header and a count on
    /// its first tab, driven to its first answers; answers the core and the session's tree.
    fn ledger_page() -> (crate::UiCore, Value, String) {
        ledger_page_with(|_| {})
    }

    /// [`ledger_page`] with `edit` applied to the fixture first.
    fn ledger_page_with(edit: impl FnOnce(&mut Value)) -> (crate::UiCore, Value, String) {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-detail.slots.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        for entry in fixture["catalog"].as_array_mut().into_iter().flatten() {
            let key = entry["key"].as_str().unwrap_or_default().to_owned();
            let properties = &mut entry["props"]["properties"];
            match key.as_str() {
                "kn.record-header" => {
                    properties["statusField"] = serde_json::json!({"type": "string"});
                    properties["highlightFields"] = serde_json::json!({"type": "array", "items": {"type": "string"}, "maxItems": 6});
                    properties["actions"] =
                        serde_json::json!({"type": "array", "items": {"type": "string"}});
                }
                "kn.record-section" => {
                    properties["count"] =
                        serde_json::json!({"type": ["integer", "null"], "x-kn-bindable": true});
                }
                _ => {}
            }
        }
        let definition = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]
            ["definition"]["nodes"][0];
        definition["props"]["actions"] = serde_json::json!(["items.approve"]);
        definition["slots"]["header"][0]["props"] = serde_json::json!({
            "titleFields": ["name"],
            "statusField": "code",
            "highlightFields": ["amount", "nope", "owner", "createdAt"],
            "actions": ["gone", "items.approve"],
        });
        definition["slots"]["tabs"][0]["props"]["count"] = Value::from(0);
        edit(&mut fixture);
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = crate::UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        for step in fixture["steps"].as_array().into_iter().flatten().take(9) {
            core.handle(&step["input"], Some(&now));
        }
        let tree = core.tree("s1").expect("the session").clone();
        (core, tree, now)
    }

    fn model_of<'a>(tree: &'a Value, key: &str) -> &'a Value {
        let mut nodes = Vec::new();
        components(&tree["root"], &mut nodes);
        nodes
            .into_iter()
            .find(|node| node["key"] == key)
            .map_or(&Value::Null, |node| &node["model"])
    }

    /// Kn-dev spec ops/ui-ledger R22: 1.2.0's header draws the status field's badge, the readable
    /// non-empty key fields (an unknown one drops) and the actions its detail lists.
    #[test]
    fn record_header_status_key_fields_and_actions() {
        let (_, tree, _) = ledger_page();
        let model = model_of(&tree, "kn.record-header");
        assert_eq!(model["status"], "ready", "{model}");
        assert_eq!(model["title"], "Alpha");
        assert_eq!(model["badge"]["field"], "code", "{model}");
        let fields: Vec<&str> = model["highlights"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["field"].as_str())
            .collect();
        assert_eq!(fields, ["amount", "owner", "createdAt"], "{model}");
        let actions: Vec<&str> = model["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["key"].as_str())
            .collect();
        assert_eq!(actions, ["items.approve"], "{model}");
        assert_eq!(model["meta"], serde_json::json!([]));
    }

    /// Kn-dev spec p8/14 R10: the header and the detail carry their collection's icon; a
    /// collection without one leaves the member out.
    #[test]
    fn header_carries_collection_icon() {
        let (_, tree, _) = ledger_page_with(|fixture| {
            fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"]["icon"] =
                Value::from("briefcase");
        });
        let header = model_of(&tree, "kn.record-header");
        assert_eq!(header["status"], "ready", "{header}");
        assert_eq!(header["icon"], "briefcase", "{header}");
        let detail = model_of(&tree, "kn.record-detail");
        assert_eq!(detail["icon"], "briefcase", "{detail}");
        let (_, tree, _) = ledger_page();
        assert!(model_of(&tree, "kn.record-header").get("icon").is_none());
        assert!(model_of(&tree, "kn.record-detail").get("icon").is_none());
    }

    /// Kn-dev spec ops/ui-ledger R13, R23: a section tab's resolved `count` reaches the detail's
    /// tabs, zero included; a tab without one has none.
    #[test]
    fn a_section_tab_carries_its_count() {
        let (_, tree, _) = ledger_page();
        let model = model_of(&tree, "kn.record-detail");
        let groups = model["groups"].as_array().expect("tabs");
        let more = groups
            .iter()
            .find(|group| group["name"] == "more")
            .expect("more");
        assert_eq!(more["count"], 0, "{model}");
        assert!(groups[0].get("count").is_none(), "{model}");
    }

    /// Kn-dev spec ops/ui-ledger R22: a header action is its detail's record action (the host's
    /// `recordAction` effect with the record), and only a listed one.
    #[test]
    fn a_header_action_runs_the_details_record_action() {
        let (mut core, tree, now) = ledger_page();
        let mut nodes = Vec::new();
        components(&tree["root"], &mut nodes);
        let header = nodes
            .iter()
            .find(|node| node["key"] == "kn.record-header")
            .and_then(|node| node["id"].as_str())
            .expect("the header")
            .to_owned();
        let send = |core: &mut crate::UiCore, key: &str| {
            let input = serde_json::json!({"kind": "event", "session": "s1", "generation": "2",
                "node": header, "name": "action", "payload": {"key": key}});
            core.handle(&input, Some(&now))
        };
        let output = send(&mut core, "items.approve").to_json();
        let effects = output["effects"].as_array().cloned().unwrap_or_default();
        let action = effects
            .iter()
            .find(|effect| effect["kind"] == "recordAction")
            .unwrap_or_else(|| panic!("{output}"));
        assert_eq!(action["key"], "items.approve");
        assert_eq!(action["record"]["id"], "r1");
        let output = send(&mut core, "gone").to_json();
        assert!(
            !output["effects"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|effect| effect["kind"] == "recordAction"),
            "{output}"
        );
    }

    fn editable_anywhere(value: &Value) -> bool {
        match value {
            Value::Object(map) => {
                map.get("editable") == Some(&Value::Bool(true))
                    || map.values().any(editable_anywhere)
            }
            Value::Array(items) => items.iter().any(editable_anywhere),
            _ => false,
        }
    }

    /// kn-dev spec p8/10 R16: `kn.record-detail` with a full page (every route, a record action,
    /// every permission granted) draws no write control in a read-only session.
    #[test]
    fn read_only_record_detail_has_no_write_controls() {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-detail.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        let props = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
            ["nodes"][0]["props"];
        props["routes"] = serde_json::json!({
            "detail": "records.detail", "edit": "items.edit", "list": "records.list", "new": "items.edit",
        });
        props["actions"] = serde_json::json!(["items.approve"]);
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = crate::UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        for step in fixture["steps"].as_array().into_iter().flatten().take(8) {
            let mut input = step["input"].clone();
            if input["kind"] == "open" {
                input["readOnly"] = Value::Bool(true);
            }
            core.handle(&input, Some(&now));
        }
        let tree = core.tree("s1").expect("the session").clone();
        let mut nodes = Vec::new();
        components(&tree["root"], &mut nodes);
        let detail = nodes
            .iter()
            .find(|node| node["key"] == "kn.record-detail")
            .expect("the record page");
        let model = &detail["model"];
        assert_eq!(model["status"], "ready", "{model}");
        assert!(model["edit"].is_null(), "no Edit: {model}");
        assert_eq!(model["menu"], serde_json::json!([]), "no menu: {model}");
        assert!(model["favorite"].is_null(), "no favourite: {model}");
        assert!(!editable_anywhere(model), "no editable field: {model}");
        for list in model["relatedLists"].as_array().into_iter().flatten() {
            assert!(list.get("new").is_none_or(Value::is_null), "no New: {list}");
        }
        for node in &nodes {
            assert!(!editable_anywhere(&node["model"]), "{node}");
        }
        read_only_line_grid_has_no_write_controls();
    }

    /// Kn-dev spec p8/10 R18: in the MCP view app, whose manifest lists routes as `{name, path}`
    /// with no target, a related row opens the record through the detail's own `routes.detail`;
    /// with targets (the app's) the row's link is the targets' answer, and with no detail route
    /// the untargeted manifest links nothing.
    #[test]
    fn related_rows_link_through_the_details_route_without_targets() {
        let rows = |targets: bool, detail: bool| -> Vec<Value> {
            let path = format!(
                "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-detail.json",
                env!("CARGO_MANIFEST_DIR")
            );
            let mut fixture: Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("fixture"))
                    .expect("json");
            let props = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
                ["nodes"][0]["props"];
            props["routes"] = if detail {
                serde_json::json!({"detail": "records.detail", "list": "records.list"})
            } else {
                serde_json::json!({"list": "records.list"})
            };
            if !targets {
                for route in fixture["manifest"]["routes"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    route.as_object_mut().map(|route| route.remove("target"));
                }
            }
            let now = fixture["context"]["now"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let mut core = crate::UiCore::new(
                &fixture["catalog"],
                fixture["manifest"].clone(),
                fixture["context"].clone(),
            );
            for step in fixture["steps"].as_array().into_iter().flatten().take(9) {
                let mut input = step["input"].clone();
                if input["kind"] == "open" {
                    input["readOnly"] = Value::Bool(true);
                }
                core.handle(&input, Some(&now));
            }
            let tree = core.tree("s1").expect("the session").clone();
            let mut nodes = Vec::new();
            components(&tree["root"], &mut nodes);
            let detail = nodes
                .iter()
                .find(|node| node["key"] == "kn.record-detail")
                .expect("the record page");
            let lists = detail["model"]["relatedLists"]
                .as_array()
                .expect("lists")
                .clone();
            assert_eq!(lists[0]["status"], "ready", "{lists:?}");
            lists[0]["rows"].as_array().expect("rows").clone()
        };
        let opens = serde_json::json!({"route": "records.detail", "params": {"collection": "tasks", "id": "t1"}});
        assert_eq!(
            rows(false, true)[0]["link"],
            opens,
            "untargeted, through routes.detail"
        );
        assert_eq!(
            rows(true, true)[0]["link"],
            opens,
            "targeted, by the targets"
        );
        assert!(
            rows(false, false)[0]["link"].is_null(),
            "untargeted with no detail route"
        );
    }

    /// Kn-dev spec p8/15 R23: an editable, creatable, deletable, ordered line grid draws no add,
    /// no editable column, no row action and no reorder in a read-only session; a nested,
    /// totalled one still reads its levels and its totals (all `GET`s).
    fn read_only_line_grid_has_no_write_controls() {
        let fixture = |file: &str| -> Value {
            let path = format!(
                "{}/../../../kn-protocol/ui/conformance/render/models/{file}",
                env!("CARGO_MANIFEST_DIR")
            );
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
        };
        let drive = |fixture: &Value, steps: usize| {
            let now = fixture["context"]["now"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let mut core = crate::UiCore::new(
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
                let mut input = step["input"].clone();
                if input["kind"] == "open" {
                    input["readOnly"] = Value::Bool(true);
                }
                let output = core.handle(&input, Some(&now)).to_json();
                effects.extend(output["effects"].as_array().cloned().unwrap_or_default());
            }
            (core, effects)
        };
        let model_of = |core: &crate::UiCore, key: &str| {
            let mut nodes = Vec::new();
            components(&core.tree("s1").expect("the session")["root"], &mut nodes);
            nodes
                .into_iter()
                .find(|node| node["key"] == key)
                .map(|node| node["model"].clone())
                .expect("the list")
        };

        let (core, _) = drive(&fixture("kn.related-list.edit.json"), 8);
        let model = model_of(&core, "kn.related-list");
        assert_eq!(model["status"], "ready", "{model}");
        assert!(model.get("add").is_none(), "no add: {model}");
        assert!(model.get("reorder").is_none(), "no reorder: {model}");
        assert!(!editable_anywhere(&model), "no editable column: {model}");
        for row in model["rows"].as_array().into_iter().flatten() {
            assert!(row.get("actions").is_none(), "no row action: {row}");
        }

        let (core, effects) = drive(&fixture("kn.related-list.totals.json"), 10);
        let reads: Vec<&Value> = effects
            .iter()
            .filter(|effect| effect["kind"] == "http")
            .collect();
        assert!(
            reads.iter().all(|effect| effect["method"] == "GET"),
            "{reads:?}"
        );
        assert!(
            reads
                .iter()
                .any(|effect| effect["path"] == "/api/order-items/_aggregate"),
            "{reads:?}"
        );
        assert!(
            reads
                .iter()
                .any(|effect| effect["query"].to_string().contains("[in]")),
            "{reads:?}"
        );
        let model = model_of(&core, "kn.related-list");
        assert!(model["totals"].is_object(), "{model}");
        assert!(
            model["rows"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["depth"] == 1)),
            "{model}"
        );
    }

    /// kn-dev spec p8/17 R18: `kn.record-list` with a full page (every route, every permission,
    /// `views: true`, `rowActions: ["edit", "delete"]`) draws no write control in a read-only
    /// session, reads no list view and sends nothing but `GET`s, through the fixture's own steps
    /// (a sort, filters, a delete and its confirmations, a row's link, a change).
    #[test]
    fn read_only_has_no_draft_grid() {
        use crate::models::lines_harness as lines;

        let mut page = lines::open_props(
            lines::server(&lines::edit()),
            lines::manifest(true),
            lines::form_props(),
            true,
            false,
        );
        let grid = page.node("kn.related-list");
        assert!(
            grid.is_null() || grid["model"]["status"] == "hidden",
            "{grid}"
        );
        let effects = lines::submit(&mut page);
        assert!(crate::models::entry_harness::http(&effects, "POST").is_empty());
    }

    #[test]
    fn read_only_record_list_has_no_write_controls() {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-list.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        let props = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
            ["nodes"][0]["props"];
        props["views"] = Value::Bool(true);
        props["rowActions"] = serde_json::json!(["edit", "delete"]);
        assert!(props["routes"]["new"].is_string() && props["routes"]["edit"].is_string());
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = crate::UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        let mut effects = Vec::new();
        let mut drawn = Value::Null;
        for step in fixture["steps"].as_array().into_iter().flatten() {
            let mut input = step["input"].clone();
            if input["kind"] == "open" {
                input["readOnly"] = Value::Bool(true);
            }
            effects.extend(core.handle(&input, Some(&now)).effects);
            let tree = core.tree("s1").cloned().unwrap_or(Value::Null);
            let mut nodes = Vec::new();
            components(&tree["root"], &mut nodes);
            if let Some(list) = nodes.iter().find(|node| node["key"] == "kn.record-list")
                && list["model"]["list"]["status"] == "ready"
                && drawn.is_null()
            {
                drawn = list["model"].clone();
            }
        }
        let model = &drawn;
        assert_eq!(model["status"], "ready", "{model}");
        assert!(model["create"].is_null(), "no New: {model}");
        assert!(model["favorite"].is_null(), "no favourite: {model}");
        assert!(
            model.get("actionsLabel").is_none(),
            "no row actions: {model}"
        );
        assert!(model.get("deleting").is_none(), "{model}");
        assert!(model.get("views").is_none(), "no list views: {model}");
        let rows = model["rows"].as_array().expect("rows");
        assert!(!rows.is_empty(), "{model}");
        for row in rows {
            assert!(
                row.get("edit").is_none() && row.get("delete").is_none(),
                "{row}"
            );
            // A row still links to the record's page the manifest lists.
            assert_eq!(row["link"]["route"], "items.detail", "{row}");
        }
        assert!(!editable_anywhere(model), "{model}");
        let tree = core.tree("s1").expect("the session").clone();
        let mut nodes = Vec::new();
        components(&tree["root"], &mut nodes);
        for node in &nodes {
            assert!(!editable_anywhere(&node["model"]), "{node}");
            assert!(node["model"].get("deleting").is_none(), "{node}");
        }
        for effect in &effects {
            if matches!(effect["kind"].as_str(), Some("http" | "upload")) {
                assert_eq!(effect["method"], "GET", "{effect}");
                let path = effect["path"].as_str().unwrap_or_default();
                assert!(
                    !path.starts_with("/api/list-views") && !path.starts_with("/api/me/"),
                    "{effect}"
                );
            }
        }
        // The fixture's row link still runs: `navigate` is not a write.
        assert!(
            effects.iter().any(|effect| effect["kind"] == "navigate"),
            "{effects:?}"
        );
    }

    /// Kn-dev spec p8/31 R20.
    #[test]
    fn read_only_has_nothing_movable() {
        use crate::models::record_move::harness::{LIST, TREE, fixture, replay};
        for (name, node) in [(LIST, "list"), (TREE, "board")] {
            let mut file = fixture(name);
            file["steps"][0]["input"]["readOnly"] = serde_json::Value::Bool(true);
            // A read-only session reads no list view (p8/17 R17): there is no board to draw.
            if name == LIST {
                let mut drawn = replay(&file, None);
                assert!(drawn.model(node).get("moveLabel").is_none());
                let to = serde_json::json!({"key": "r2", "to": {"lane": "closed"}});
                assert!(drawn.patches(node, to).is_empty());
                continue;
            }
            let mut drawn = replay(&file, None);
            let model = drawn.model(node);
            let rows = model["rows"].as_array().expect("rows");
            assert!(!rows.is_empty(), "{model}");
            assert!(rows.iter().all(|row| row["movable"] == false), "{model}");
            assert!(model.get("moveLabel").is_none() && model.get("undo").is_none());
            let to = serde_json::json!({"key": "v1", "to": {"at": 0.5}});
            assert!(drawn.patches(node, to).is_empty());
        }
    }
}
