use std::collections::BTreeMap;

use core_formula::ValueType;
use serde_json::{Value, json};

use crate::{Area, Catalog, Descriptor, Input, Limits, Severity, validate};

const CORPUS: &str = include_str!("../../../schemas/ui/view-corpus.v1.json");

struct Fixture {
    components: BTreeMap<String, Descriptor>,
}

impl Catalog for Fixture {
    fn component(&self, key: &str) -> Option<&Descriptor> {
        self.components.get(key)
    }
    fn route(&self, name: &str) -> bool {
        name == "core.app.home"
    }
    fn adapter(&self, _adapter: &str, _operation: &str) -> bool {
        false
    }
    fn field_type(&self, collection: &str, field: &str) -> Option<ValueType> {
        (collection == "collections" && field == "name").then_some(ValueType::Text)
    }
}

fn fixture(corpus: &Value) -> Fixture {
    let mut components = BTreeMap::new();
    for record in corpus["catalog"].as_array().unwrap() {
        let descriptor = Descriptor::from_record(record).unwrap();
        components.insert(descriptor.key.clone(), descriptor);
    }
    Fixture { components }
}

fn run(definition: &Value, catalog: &Fixture, published: bool, area: Area, limits: Limits) -> crate::Report {
    validate(&Input {
        definition,
        published,
        area,
        catalog,
        limits,
    })
}

/// Required by spec p2/29 §6: `view_validate_budgets_and_pointer_corpus`, the corpus half.
#[test]
fn view_validate_budgets_and_pointer_corpus() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let report = run(&case["definition"], &catalog, true, Area::App, Limits::default());
        assert_eq!(
            report.valid(),
            case["valid"].as_bool().unwrap(),
            "{name}: {:?}",
            report.diagnostics
        );
        for expected in case["errors"].as_array().unwrap() {
            let found = report.diagnostics.iter().any(|item| {
                item.severity == Severity::Error
                    && item.code == expected["code"].as_str().unwrap()
                    && item.pointer == expected["pointer"].as_str().unwrap()
            });
            assert!(found, "{name}: wanted {expected}, got {:?}", report.diagnostics);
        }
    }
}

fn definition(nodes: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes})
}

fn heading(id: &str) -> Value {
    json!({"kind": "component", "id": id, "type": "kn.page-header", "componentVersion": "1.0.0",
           "props": {"title": "Queue"}, "slots": {}, "events": {}})
}

fn codes(report: &crate::Report) -> Vec<&'static str> {
    report.diagnostics.iter().map(|item| item.code).collect()
}

#[test]
fn every_limit_accepts_its_boundary_and_refuses_one_over() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let limits = Limits {
        max_nodes: 2,
        max_sources: 1,
        max_actions: 1,
        max_source_page_size: 5,
        max_binding_segments: 2,
        ..Limits::default()
    };

    let two = definition(json!([heading("a"), heading("b")]));
    assert!(run(&two, &catalog, true, Area::App, limits).valid());
    let three = definition(json!([heading("a"), heading("b"), heading("c")]));
    assert_eq!(
        codes(&run(&three, &catalog, true, Area::App, limits)),
        ["VIEW_LIMIT_EXCEEDED"]
    );

    let source =
        |size: u64| json!({"kind": "query", "collection": "collections", "select": ["name"], "pageSize": size});
    let mut one = definition(json!([]));
    one["sources"] = json!({"rows": source(5)});
    assert!(run(&one, &catalog, true, Area::App, limits).valid());
    one["sources"] = json!({"rows": source(6)});
    assert_eq!(
        codes(&run(&one, &catalog, true, Area::App, limits)),
        ["VIEW_LIMIT_EXCEEDED"]
    );
    one["sources"] = json!({"rows": source(5), "more": source(5)});
    assert_eq!(
        codes(&run(&one, &catalog, true, Area::App, limits)),
        ["VIEW_LIMIT_EXCEEDED"]
    );

    let deep = Limits {
        max_depth: 1,
        ..Limits::default()
    };
    let nested = definition(json!([{
        "kind": "component", "id": "outer", "type": "kn.section", "componentVersion": "1.0.0",
        "props": {"title": "Outer"}, "events": {},
        "slots": {"children": [{"kind": "text", "id": "inner", "value": "x"}]}
    }]));
    assert_eq!(
        codes(&run(&nested, &catalog, true, Area::App, deep)),
        ["VIEW_LIMIT_EXCEEDED"]
    );
}

#[test]
fn a_draft_keeps_unresolved_references_as_warnings_and_cycles_as_errors() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let mut unresolved = definition(json!([heading("a")]));
    unresolved["nodes"][0]["visible"] = json!({"$state": "missing"});
    let draft = run(&unresolved, &catalog, false, Area::App, Limits::default());
    assert!(draft.valid());
    assert_eq!(draft.diagnostics[0].severity, Severity::Warning);
    assert_eq!(codes(&draft), ["VIEW_STATE_UNRESOLVED"]);
    assert!(!run(&unresolved, &catalog, true, Area::App, Limits::default()).valid());

    let edge = |to: &str| json!({"name": {"eq": {"$source": to, "path": ["data", 0, "id"]}}});
    let mut cycle = definition(json!([]));
    cycle["sources"] = json!({
        "a": {"kind": "query", "collection": "collections", "select": ["name"], "pageSize": 1, "filter": edge("b")},
        "b": {"kind": "query", "collection": "collections", "select": ["name"], "pageSize": 1, "filter": edge("a")},
    });
    assert!(!run(&cycle, &catalog, false, Area::App, Limits::default()).valid());
}

#[test]
fn setup_blocks_stay_out_of_app_views() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let mut block = catalog.components["kn.page-header"].clone();
    block.key = "kn.setup-stats".into();
    block.bundle = Some("setup".into());
    catalog.components.insert(block.key.clone(), block);
    let mut node = heading("a");
    node["type"] = json!("kn.setup-stats");
    let view = definition(json!([node]));
    assert_eq!(
        codes(&run(&view, &catalog, true, Area::App, Limits::default())),
        ["VIEW_SETUP_CODE"]
    );
    assert!(run(&view, &catalog, true, Area::Setup, Limits::default()).valid());
}

#[test]
fn a_message_binding_fits_text_only_and_a_formula_input_is_never_a_formula() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let mut view = definition(json!([heading("a")]));
    view["nodes"][0]["props"]["title"] =
        json!({"$message": "core.queue.title", "values": {"count": {"$route": "count"}}});
    assert!(run(&view, &catalog, true, Area::App, Limits::default()).valid());

    view["nodes"][0]["visible"] = json!({"$message": "core.queue.title"});
    assert_eq!(
        codes(&run(&view, &catalog, true, Area::App, Limits::default())),
        ["VIEW_BINDING_POSITION"]
    );

    view["nodes"][0]["visible"] = json!({"$formula": "a", "inputs": {"a": {"$formula": "true"}}});
    assert!(codes(&run(&view, &catalog, true, Area::App, Limits::default())).contains(&"VIEW_BINDING_UNKNOWN"));

    view["nodes"][0]["visible"] = json!({"$formula": "'text'"});
    assert_eq!(
        codes(&run(&view, &catalog, true, Area::App, Limits::default())),
        ["VIEW_FORMULA_INVALID"]
    );
}

#[test]
fn an_uninstalled_adapter_is_a_draft_warning_and_a_publish_error() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let mut view = definition(json!([]));
    view["actions"] = json!({"run": {"kind": "invoke", "adapter": "flow", "operation": "core.approve"}});
    assert!(run(&view, &catalog, false, Area::App, Limits::default()).valid());
    assert_eq!(
        codes(&run(&view, &catalog, true, Area::App, Limits::default())),
        ["VIEW_ADAPTER_UNAVAILABLE"]
    );
}
