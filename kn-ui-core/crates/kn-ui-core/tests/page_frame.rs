//! Kn-dev spec p8/35 R7: every seeded app and portal page, opened as a page on the seeded catalog,
//! draws its content inside exactly one frame, and loses it nowhere when its own frame is taken away.

use kn_ui_core::UiCore;
use serde_json::{Value, json};

fn records(text: &str) -> Vec<Value> {
    serde_json::from_str::<Value>(text)
        .unwrap_or_else(|error| panic!("{error}"))
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The seeded catalog in the compiled shape the core loads: every block a view may place.
fn catalog() -> Value {
    records(include_str!(
        "../../../../kn-core/metadata/system/records/components.json"
    ))
    .into_iter()
    .filter(|entry| {
        entry["placements"]
            .as_array()
            .is_some_and(|all| all.contains(&json!("view")))
    })
    .map(|mut entry| {
        entry["props"] = entry["propsSchema"].take();
        entry["events"] = entry["events"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|event| event["name"].clone())
            .collect();
        entry
    })
    .collect()
}

fn frames_page(catalog: &Value, key: &Value) -> bool {
    catalog
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| entry["key"] == *key && entry["framesPage"] == true)
}

/// The top-level nodes `definition` draws when it opens as a page.
fn top(catalog: &Value, name: &str, definition: &Value) -> Vec<Value> {
    let context = json!({"capabilities": [], "locale": "x-fixture", "now": "2026-03-31T12:00:00Z",
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
    let mut core = UiCore::new(catalog, json!({}), context);
    core.handle(
        &json!({"kind": "open", "page": true,
            "target": {"definition": definition, "name": name,
                "params": {"collection": "items", "id": "r1"}}}),
        None,
    );
    let tree = core
        .tree("s1")
        .cloned()
        .unwrap_or_else(|| panic!("{name}: no tree"));
    assert_ne!(tree["root"]["status"], "error", "{name}: {}", tree["root"]);
    tree["root"]["slots"]["children"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// No implicit frame holds a ready block that frames itself, and nothing stands outside a frame.
fn assert_framed_once(catalog: &Value, name: &str, nodes: &[Value]) {
    for node in nodes {
        if node.get("dialog").is_some() {
            continue;
        }
        assert!(
            frames_page(catalog, &node["key"]),
            "{name}: {} touches the screen's edge",
            node["id"]
        );
        if node["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("$page."))
        {
            for child in node["slots"]["children"].as_array().into_iter().flatten() {
                assert!(
                    child["status"] != "ready" || !frames_page(catalog, &child["key"]),
                    "{name}: {} is inset twice",
                    child["id"]
                );
            }
        }
    }
}

#[test]
fn every_seeded_page_is_inset_once() {
    let catalog = catalog();
    let mut pages = 0;
    for view in records(include_str!(
        "../../../../kn-core/metadata/system/records/ui-views.json"
    )) {
        if view["area"] == "setup" {
            continue;
        }
        pages += 1;
        let name = view["name"].as_str().unwrap_or_default().to_owned();
        let definition = &view["definition"];
        assert_framed_once(&catalog, &name, &top(&catalog, &name, definition));

        // The same page without its `kn.page`: what the rule is for.
        let mut bare = definition.clone();
        bare["nodes"] = definition["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|node| {
                if node["type"] == "kn.page" {
                    node["slots"]["children"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                } else {
                    vec![node.clone()]
                }
            })
            .collect();
        assert_framed_once(&catalog, &name, &top(&catalog, &name, &bare));
    }
    assert!(pages > 5, "{pages} seeded pages");
}
