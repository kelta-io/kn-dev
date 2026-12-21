//! `visibleWhen` over the record page and form fixtures (kn-dev spec p8/24 §6).

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::UiCore;

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/models/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
}

fn section(id: &str, when: &str, children: Value) -> Value {
    json!({"kind": "component", "id": id, "type": "kn.record-section", "componentVersion": "1.0.0",
           "props": {"title": id}, "slots": {"children": children}, "events": {},
           "visibleWhen": when})
}

fn field(id: &str, name: &str) -> Value {
    json!({"kind": "component", "id": id, "type": "kn.record-field", "componentVersion": "1.0.0",
           "props": {"field": name}, "slots": {}, "events": {}})
}

/// The record page fixture replayed up to step `steps`, with `slots` as the detail's and `edit`
/// applied to the fixture.
struct Page {
    core: UiCore,
}

impl Page {
    fn open(slots: Value, steps: usize, edit: impl FnOnce(&mut Value)) -> Self {
        let mut fixture = fixture("kn.record-detail.visible-when");
        fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]["nodes"]
            [0]["slots"] = slots;
        edit(&mut fixture);
        let mut core = UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        let now = fixture["context"]["now"].as_str().unwrap_or_default();
        for step in &fixture["steps"].as_array().expect("steps")[..steps] {
            core.handle(&step["input"], Some(now));
        }
        Self { core }
    }

    /// Every node id in the tree.
    fn ids(&self) -> BTreeSet<String> {
        fn walk(node: &Value, out: &mut BTreeSet<String>) {
            if let Some(id) = node["id"].as_str() {
                out.insert(id.to_owned());
            }
            for slot in node["slots"]
                .as_object()
                .into_iter()
                .flat_map(serde_json::Map::values)
            {
                for child in slot.as_array().into_iter().flatten() {
                    walk(child, out);
                }
            }
        }
        let mut out = BTreeSet::new();
        walk(
            &self.core.tree("s1").expect("the session")["root"],
            &mut out,
        );
        out
    }

    fn node(&self, id: &str) -> Option<Value> {
        fn find<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
            if node["id"] == id {
                return Some(node);
            }
            node["slots"]
                .as_object()?
                .values()
                .flat_map(|slot| slot.as_array().into_iter().flatten())
                .find_map(|child| find(child, id))
        }
        find(&self.core.tree("s1").expect("the session")["root"], id).cloned()
    }
}

/// The record has arrived: steps 0..=5.
const READ: usize = 6;

fn body(sections: Vec<Value>) -> Value {
    json!({"body": sections})
}

fn shown(page: &Page) -> Vec<String> {
    page.ids()
        .into_iter()
        .filter(|id| {
            id.starts_with("w-") && page.node(id).is_some_and(|node| node["status"] != "error")
        })
        .collect()
}

fn whens(cases: &[(&str, &str)]) -> Value {
    body(
        cases
            .iter()
            .map(|(id, when)| section(id, when, json!([])))
            .collect(),
    )
}

/// R7: the collection's `formulaTimeZone` decides the day, at `Env.now`.
#[test]
fn zone() {
    let cases = [
        ("w-today", "dueOn = TODAY()"),
        ("w-past", "dueOn < TODAY()"),
    ];
    let in_zone = |zone: &str| {
        shown(&Page::open(whens(&cases), READ, |fixture| {
            fixture["context"]["now"] = json!("2026-03-31T12:00:00Z");
            let definition =
                &mut fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"];
            definition["formulaTimeZone"] = json!(zone);
            definition["fields"]
                .as_array_mut()
                .expect("fields")
                .push(json!({"name": "dueOn", "type": "string", "returnType": "DATE"}));
            fixture["steps"][5]["input"]["result"]["body"]["data"]["attributes"]["dueOn"] =
                json!("2026-03-31");
        }))
    };
    assert_eq!(in_zone("UTC"), ["w-today"]);
    assert_eq!(in_zone("Pacific/Kiritimati"), ["w-past"]);
}

/// R7: `NOW()` is `Env.now`, the input's time.
#[test]
fn now() {
    let cases = [
        ("w-past", "createdAt < NOW()"),
        ("w-future", "createdAt > NOW()"),
    ];
    // The record was created in November; the fixture's clock reads March.
    assert_eq!(
        shown(&Page::open(whens(&cases), READ, |_| {})),
        ["w-future"]
    );
}

/// R7: a node and a record action read one formula the same way.
#[test]
fn shared_with_actions() {
    let cases = [
        ("tenant.yes", "code = 'A-1'"),
        ("tenant.no", "code = 'B-2'"),
        ("tenant.broken", "amount >"),
        ("tenant.text", "name"),
    ];
    let ids = ["w-yes", "w-no", "w-broken", "w-text"];
    let sections: Vec<(&str, &str)> = ids.into_iter().zip(cases.map(|(_, when)| when)).collect();
    let page = Page::open(whens(&sections), READ, |fixture| {
        let rows: Vec<Value> = cases
            .iter()
            .map(|(name, when)| {
                json!({"name": name, "collection": "items", "label": name, "kind": "route",
                       "config": {"route": "records.list", "params": {"collection": "items"}},
                       "visibleWhen": when, "placement": "menu", "sortOrder": 0})
            })
            .collect();
        fixture["manifest"]["recordActions"] = Value::Array(rows);
    });
    let actions: Vec<String> = page.node("detail").expect("the page")["model"]["menu"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["key"].as_str())
        .filter(|key| key.starts_with("tenant."))
        .map(str::to_owned)
        .collect();
    assert_eq!(actions, ["tenant.yes"]);
    assert_eq!(shown(&page), ["w-yes"]);
}

/// R2, R14: the context is the record's fields; no route, state, source or principal.
#[test]
fn context_has_only_the_record_fields() {
    let cases = [
        ("w-field", "code = 'A-1'"),
        ("w-user", "ISBLANK($user)"),
        ("w-profile", "profile = 'admin'"),
        ("w-route", "ISBLANK($route)"),
    ];
    let page = Page::open(whens(&cases), READ, |_| {});
    for id in ["w-user", "w-profile", "w-route"] {
        // A name that is no field does not compile: hidden, with the local diagnostic.
        let node = page.node(id).expect("the diagnostic node");
        assert_eq!(node["error"]["code"], "VIEW_VISIBILITY_FAILED", "{id}");
    }
    assert_eq!(page.node("w-field").expect("shown")["status"], "ready");
}

/// R13: a field the caller's profile hides fails closed, whatever the formula says of a blank.
#[test]
fn a_field_the_caller_may_not_read_fails_closed() {
    let cases = [("w-blank", "ISBLANK(code)"), ("w-name", "name = 'Alpha'")];
    let page = Page::open(whens(&cases), READ, |fixture| {
        fixture["manifest"]["principal"]["permissions"]["fieldPermissions"]["items"] =
            json!({"code": "HIDDEN"});
    });
    assert_eq!(shown(&page), ["w-name"]);
}

/// R10: nothing with a condition draws until the record is read.
#[test]
fn visible_when_waits_for_the_record() {
    let slots = whens(&[("w-always", "true")]);
    assert!(shown(&Page::open(slots.clone(), READ - 1, |_| {})).is_empty());
    assert_eq!(shown(&Page::open(slots, READ, |_| {})), ["w-always"]);
}

/// R5: `visible` and `visibleWhen` are both strict.
#[test]
fn visible_when_and_visible_both_strict() {
    let mut off = section("w-off", "true", json!([]));
    off["visible"] = json!(false);
    let mut on = section("w-on", "true", json!([]));
    on["visible"] = json!(true);
    let mut never = section("w-never", "false", json!([]));
    never["visible"] = json!(true);
    let page = Page::open(body(vec![off, on, never]), READ, |_| {});
    assert_eq!(shown(&page), ["w-on"]);
}

/// R9: false, null and a non-BOOLEAN hide; an error hides and leaves its diagnostic.
#[test]
fn visible_when_fails_closed() {
    let cases = [
        ("w-false", "code = 'B-2'"),
        ("w-null", "amount > 0 && ISBLANK(code) && code = 'x'"),
        ("w-text", "code"),
        ("w-error", "1 / (amount - amount) > 0"),
    ];
    let page = Page::open(whens(&cases), READ, |_| {});
    assert!(shown(&page).is_empty());
    let node = page.node("w-error").expect("the diagnostic node");
    assert_eq!(node["status"], "error");
    assert_eq!(node["error"]["code"], "VIEW_VISIBILITY_FAILED");
    assert!(node["slots"].as_object().expect("slots").is_empty());
}

/// R15: a section whose children are all hidden is no tab.
#[test]
fn hidden_section_is_no_tab() {
    let hidden_child = {
        let mut child = field("f-code", "code");
        child["visibleWhen"] = json!("code = 'B-2'");
        child
    };
    let mut open = section("w-open", "true", json!([field("f-name", "name")]));
    open.as_object_mut().expect("node").remove("visibleWhen");
    let slots = json!({"tabs": [
        section("w-gone", "code = 'B-2'", json!([field("f-amount", "amount")])),
        {"kind": "component", "id": "w-empty", "type": "kn.record-section", "componentVersion": "1.0.0",
         "props": {"title": "Empty"}, "slots": {"children": [hidden_child]}, "events": {}},
        open,
    ]});
    let page = Page::open(slots, READ, |_| {});
    let groups: Vec<Value> = page.node("detail").expect("the page")["model"]["groups"]
        .as_array()
        .expect("tabs")
        .iter()
        .map(|group| group["name"].clone())
        .collect();
    assert_eq!(groups, [json!("details"), json!("w-open")]);
}

/// R19: a `kn.record-detail` with no body draws no default list its entry's condition hides.
#[test]
fn a_default_list_follows_its_condition() {
    let lists = |when: &str| {
        let page = Page::open(json!({}), READ, |fixture| {
            fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"]["relatedLists"] =
                json!([{"collection": "tasks", "field": "item", "visibleWhen": when}]);
        });
        page.node("detail").expect("the page")["model"]["relatedLists"]
            .as_array()
            .map_or(0, Vec::len)
    };
    assert_eq!(lists("code = 'A-1'"), 1);
    assert_eq!(lists("code = 'B-2'"), 0);
}
