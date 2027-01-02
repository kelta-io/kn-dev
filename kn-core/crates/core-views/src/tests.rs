use std::collections::{BTreeMap, BTreeSet};

use core_formula::ValueType;
use serde_json::{Value, json};

use crate::{
    Area, Catalog, CollectionField, Descriptor, Diagnostic, Input, Limits, Metric, ModuleRoute, Reported, Severity,
    is_record_page, metric_sources, module_route_sources, record_collections, validate,
};

const CORPUS: &str = include_str!("../../../schemas/ui/view-corpus.v1.json");

struct Fixture {
    components: BTreeMap<String, Descriptor>,
    collections: BTreeMap<String, Vec<CollectionField>>,
    path_limits: crate::PathLimits,
}

impl Catalog for Fixture {
    fn path_limits(&self) -> crate::PathLimits {
        self.path_limits
    }
    fn component(&self, key: &str) -> Option<&Descriptor> {
        self.components.get(key)
    }
    fn route(&self, name: &str) -> bool {
        name == "core.app.home"
    }
    fn adapter(&self, adapter: &str, operation: &str) -> bool {
        adapter == "flow" && operation == "flow.launch"
    }
    fn flow(&self, name: &str) -> bool {
        name == "escalate"
    }
    /// The corpus's one module: `kn-sample` serves `items` (`GET` list), `item` (`GET` one) and
    /// `imports` (`POST` only).
    fn module_route(&self, module: &str, route: &str) -> Option<ModuleRoute> {
        match (module, route) {
            ("kn-sample", "items") => Some(ModuleRoute::of("/items", ["GET", "POST"], "required", None)),
            ("kn-sample", "item") => Some(ModuleRoute::of("/items/*", ["GET"], "required", Some("http"))),
            ("kn-sample", "imports") => Some(ModuleRoute::of("/imports", ["POST"], "required", None)),
            ("kn-sample", "hook") => Some(ModuleRoute::of("/hook", ["GET"], "public", None)),
            _ => None,
        }
    }
    /// The corpus's one metric: `open-tickets`, with the dimensions `status` and `team` (kn-dev
    /// spec p8/09 R18).
    fn metric(&self, name: &str) -> Option<Metric> {
        (name == "open-tickets").then(|| Metric {
            dimensions: Some(vec!["status".to_owned(), "team".to_owned()]),
        })
    }
    /// One report, `revenue`, with the parameter `region` (kn-dev spec p11/07 R2).
    fn report(&self, name: &str) -> Option<Reported> {
        let parameters: &[&str] = match name {
            "revenue" => &["region"],
            // The corpus's own.
            "sales" => &["period", "account"],
            _ => return None,
        };
        Some(Reported {
            parameters: Some(parameters.iter().map(|&each| each.to_owned()).collect()),
        })
    }
    /// `collections.name`, and the corpus's `tickets` (kn-dev spec p2/43 R11).
    fn field_type(&self, collection: &str, field: &str) -> Option<ValueType> {
        match (collection, field) {
            ("collections", "name") | ("tickets", "status") => Some(ValueType::Text),
            ("tickets", "amount") => Some(ValueType::Number),
            ("tickets", "openedAt") => Some(ValueType::Datetime),
            ("tickets", "dueOn") => Some(ValueType::Date),
            _ => None,
        }
    }
    fn collection_fields(&self, collection: &str) -> Option<&[CollectionField]> {
        self.collections.get(collection).map(Vec::as_slice)
    }
}

fn fixture(corpus: &Value) -> Fixture {
    let mut components = BTreeMap::new();
    for record in corpus["catalog"].as_array().unwrap() {
        let descriptor = Descriptor::from_record(record).unwrap();
        components.insert(descriptor.key.clone(), descriptor);
    }
    // The corpus's `tickets` (its description): the record and query source paths' fields
    // (kn-dev spec p8/11 R1), and `assignee`, a reference a query source includes (kn-dev spec
    // p8/15 R28).
    let ordered = |name: &str| CollectionField {
        name: name.to_owned(),
        ordered: true,
        stored: true,
        ..CollectionField::default()
    };
    let numeric = |name: &str| CollectionField {
        numeric: true,
        value_type: Some(ValueType::Number),
        ..ordered(name)
    };
    let reference = |name: &str, target: &str| CollectionField {
        name: name.to_owned(),
        references: Some(target.to_owned()),
        stored: true,
        ..CollectionField::default()
    };
    // The types `kn.interval-tree`'s `move` reads (kn-dev spec p8/31 R14).
    let typed = |type_key: &str, field: CollectionField| CollectionField {
        type_key: type_key.to_owned(),
        ..field
    };
    let tickets = vec![
        typed("STRING", ordered("status")),
        typed("INTEGER", numeric("amount")),
        typed("DATETIME", ordered("openedAt")),
        typed("DATE", ordered("dueOn")),
        typed("PICKLIST", ordered("team")),
        typed("LOOKUP", reference("assignee", "users")),
    ];
    // The corpus's `tasks`, a ticket's lines (kn-dev spec p8/15 R1, R2): `ticket` and `title` a
    // create must supply, `position` and `hours` stored numbers, `parent` its self lookup,
    // `total` a formula and `number` an auto-number.
    let tasks = vec![
        CollectionField {
            must_supply: true,
            ..reference("ticket", "tickets")
        },
        CollectionField {
            must_supply: true,
            ..ordered("title")
        },
        numeric("position"),
        reference("parent", "tasks"),
        numeric("hours"),
        CollectionField {
            name: "total".to_owned(),
            formula: true,
            ..CollectionField::default()
        },
        CollectionField {
            stored: false,
            ..ordered("number")
        },
        ordered("dueOn"),
    ];
    Fixture {
        components,
        collections: BTreeMap::from([("tickets".to_owned(), tickets), ("tasks".to_owned(), tasks)]),
        path_limits: crate::PathLimits::default(),
    }
}

fn run(definition: &Value, catalog: &Fixture, published: bool, area: Area, limits: Limits) -> crate::Report {
    run_requiring(definition, catalog, published, area, limits, &["web".to_owned()])
}

fn run_requiring(
    definition: &Value,
    catalog: &Fixture,
    published: bool,
    area: Area,
    limits: Limits,
    required_renderers: &[String],
) -> crate::Report {
    run_layout(definition, catalog, published, area, limits, required_renderers, false)
}

fn run_layout(
    definition: &Value,
    catalog: &Fixture,
    published: bool,
    area: Area,
    limits: Limits,
    required_renderers: &[String],
    report_layout: bool,
) -> crate::Report {
    validate(&Input {
        definition,
        published,
        area,
        catalog,
        limits,
        required_renderers,
        existing: false,
        report_layout,
    })
}

/// Required by spec p2/29 §6: `view_validate_budgets_and_pointer_corpus`, the corpus half.
#[test]
fn view_validate_budgets_and_pointer_corpus() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        // Kn-dev spec ops/ui-portability: a case's area and required renderers.
        let area = match case["area"].as_str() {
            None | Some("app") => Area::App,
            Some("portal") => Area::Portal,
            Some(_) => Area::Setup,
        };
        let required: Vec<String> = case["requiredRenderers"]
            .as_array()
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_else(|| vec!["web".to_owned()]);
        let layout = case["report"] == json!(true);
        let report = run_layout(
            &case["definition"],
            &catalog,
            true,
            area,
            Limits::default(),
            &required,
            layout,
        );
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
        if case["onlyErrors"] == json!(true) {
            let errors = report
                .diagnostics
                .iter()
                .filter(|item| item.severity == Severity::Error)
                .count();
            assert_eq!(
                errors,
                case["errors"].as_array().unwrap().len(),
                "{name}: {:?}",
                report.diagnostics
            );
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

/// Kn-dev spec p6/06 C17: a view input's `state` names a declared string entry; an undeclared
/// one is a draft's warning and a publish's error, another type always an error.
#[test]
fn a_view_input_names_a_declared_string_state_entry() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let input = |state: &str| {
        json!({"kind": "component", "id": "reply", "type": "kn.text-input", "componentVersion": "1.0.0",
               "props": {"state": state, "label": "Reply"}, "slots": {}, "events": {}})
    };
    let mut view = definition(json!([input("replyBody")]));
    view["state"] = json!({
        "replyBody": {"schema": {"type": ["string", "null"], "maxLength": 100}, "default": null},
        "open": {"schema": {"type": "boolean"}, "default": false},
    });
    assert!(run(&view, &catalog, true, Area::App, Limits::default()).valid());

    view["nodes"] = json!([input("missing")]);
    let draft = run(&view, &catalog, false, Area::App, Limits::default());
    assert!(draft.valid());
    assert_eq!(codes(&draft), ["VIEW_STATE_UNRESOLVED"]);
    assert_eq!(draft.diagnostics[0].pointer, "/nodes/0/props/state");
    assert!(!run(&view, &catalog, true, Area::App, Limits::default()).valid());

    view["nodes"] = json!([input("open")]);
    let wrong = run(&view, &catalog, false, Area::App, Limits::default());
    assert_eq!(codes(&wrong), ["VIEW_STATE_ASSIGNMENT"]);
    assert!(!wrong.valid());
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
    block.authoring = true;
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

/// Kn-dev spec p5/10 C16: a portal view holds no setup block, as an app view does not.
#[test]
fn a_portal_view_holds_no_setup_block() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let mut block = catalog.components["kn.page-header"].clone();
    block.key = "kn.setup-stats".into();
    block.bundle = Some("setup".into());
    block.authoring = true;
    catalog.components.insert(block.key.clone(), block);
    let mut node = heading("a");
    node["type"] = json!("kn.setup-stats");
    let view = definition(json!([node]));
    assert_eq!(
        codes(&run(&view, &catalog, true, Area::Portal, Limits::default())),
        ["VIEW_SETUP_CODE"]
    );
    assert!(
        run(
            &definition(json!([heading("a")])),
            &catalog,
            true,
            Area::Portal,
            Limits::default()
        )
        .valid()
    );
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

/// Kn-dev spec p6/06 C15: the catalog is asked about each `module` invoke's operation once, and
/// about nothing another adapter or action kind names.
#[test]
fn module_invokes_name_each_module_operation_once() {
    let view = json!({"actions": {
        "claim": {"kind": "invoke", "adapter": "module", "operation": "acc-assist.claim"},
        "again": {"kind": "invoke", "adapter": "module", "operation": "acc-assist.claim"},
        "reply": {"kind": "invoke", "adapter": "module", "operation": "acc-assist.reply"},
        "launch": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch"},
        "service": {"kind": "invoke", "adapter": "service", "operation": "acc-assist.other"},
        "toast": {"kind": "toast", "operation": "acc-assist.toast", "message": "x"},
    }});
    assert_eq!(crate::module_invokes(&view), ["acc-assist.claim", "acc-assist.reply"]);
    assert!(crate::module_invokes(&json!({})).is_empty());
}

fn field(name: &str, must_supply: bool, references: Option<&str>) -> CollectionField {
    CollectionField {
        name: name.to_owned(),
        must_supply,
        references: references.map(str::to_owned),
        ..CollectionField::default()
    }
}

fn node(id: &str, kind: &str, props: Value, slots: Value) -> Value {
    json!({"kind": "component", "id": id, "type": kind, "componentVersion": "1.0.0",
           "props": props, "slots": slots, "events": {}})
}

fn page(root: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [root]})
}

/// The record blocks over the corpus's own catalog, and a parent and child collection.
fn record_fixture() -> Fixture {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let any = json!({"x-kn-bindable": true});
    let names = [
        "collection",
        "id",
        "field",
        "span",
        "columns",
        "titleFields",
        "avatarField",
        "metaFields",
        "statusField",
        "highlightFields",
        "fields",
    ];
    let props: serde_json::Map<String, Value> = names.iter().map(|name| ((*name).to_owned(), any.clone())).collect();
    for key in [
        "kn.record-detail",
        "kn.record-form",
        "kn.record-section",
        "kn.record-field",
        "kn.record-control",
        "kn.record-header",
        "kn.related-list",
        "kn.related-record",
        "kn.record-list",
    ] {
        let slots = ["header", "body", "tabs", "rail", "sections", "children"]
            .map(|name| json!({"name": name, "multiple": true}));
        let record = json!({"key": key, "version": "1.0.0", "placements": ["view"], "events": [],
            "propsSchema": {"type": "object", "properties": props}, "slots": slots});
        catalog
            .components
            .insert(key.to_owned(), Descriptor::from_record(&record).unwrap());
    }
    catalog.collections.insert(
        "tickets".to_owned(),
        vec![field("subject", true, None), field("notes", false, None)],
    );
    catalog.collections.insert(
        "replies".to_owned(),
        vec![field("ticket", true, Some("tickets")), field("body", false, None)],
    );
    catalog
}

fn record_codes(definition: &Value, published: bool) -> Vec<(&'static str, String, Severity)> {
    run(definition, &record_fixture(), published, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| (item.code, item.pointer, item.severity))
        .collect()
}

fn detail(body: Value) -> Value {
    page(node(
        "page",
        "kn.record-detail",
        json!({"collection": "tickets", "id": {"$route": "id"}}),
        json!({"body": body}),
    ))
}

#[test]
fn a_field_is_placed_once_and_must_exist() {
    let subject = |id: &str| node(id, "kn.record-field", json!({"field": "subject"}), json!({}));
    assert_eq!(record_codes(&detail(json!([subject("a")])), true), vec![]);
    let twice = record_codes(&detail(json!([subject("a"), subject("b")])), false);
    assert_eq!(twice.len(), 1);
    assert_eq!(twice[0].0, "VIEW_FIELD_DUPLICATE");
    assert_eq!(twice[0].1, "/nodes/0/slots/body/1/props/field");
    assert_eq!(twice[0].2, Severity::Error, "a duplicate is an error on a draft too");

    let unknown = detail(json!([node(
        "a",
        "kn.record-field",
        json!({"field": "gone"}),
        json!({})
    )]));
    assert_eq!(record_codes(&unknown, false)[0].2, Severity::Warning);
    assert_eq!(record_codes(&unknown, true)[0].0, "VIEW_FIELD_UNKNOWN");
    assert_eq!(record_codes(&unknown, true)[0].2, Severity::Error);
}

#[test]
fn a_field_inside_a_section_counts_and_spans_at_most_its_columns() {
    let inner = |id: &str, span: u64| {
        node(
            id,
            "kn.record-field",
            json!({"field": "notes", "span": span}),
            json!({}),
        )
    };
    let section = node(
        "s",
        "kn.record-section",
        json!({"columns": 2}),
        json!({"children": [inner("a", 3)]}),
    );
    let found = record_codes(&detail(json!([section])), true);
    assert_eq!(found[0].0, "VIEW_PROP_INVALID");
    assert_eq!(found[0].1, "/nodes/0/slots/body/0/slots/children/0/props/span");
    let split = detail(json!([
        node(
            "s",
            "kn.record-section",
            json!({}),
            json!({"children": [inner("a", 1)]})
        ),
        node(
            "t",
            "kn.record-section",
            json!({}),
            json!({"children": [inner("b", 1)]})
        ),
    ]));
    assert_eq!(
        record_codes(&split, true)[0].0,
        "VIEW_FIELD_DUPLICATE",
        "one view, not one section"
    );
}

#[test]
fn a_header_names_only_fields_of_the_collection() {
    let header = node(
        "h",
        "kn.record-header",
        json!({"titleFields": ["subject", "gone"], "avatarField": "missing"}),
        json!({}),
    );
    let found = record_codes(
        &page(node(
            "page",
            "kn.record-detail",
            json!({"collection": "tickets", "id": {"$route": "id"}}),
            json!({"header": [header]}),
        )),
        true,
    );
    let pointers: Vec<&str> = found.iter().map(|item| item.1.as_str()).collect();
    assert_eq!(
        pointers,
        [
            "/nodes/0/slots/header/0/props/avatarField",
            "/nodes/0/slots/header/0/props/titleFields/1"
        ]
    );
}

/// Kn-dev spec ops/ui-ledger R22: 1.2.0's `statusField` and `highlightFields` name fields of the
/// collection, at their own pointers.
#[test]
fn a_header_status_and_key_fields_are_fields_of_the_collection() {
    let header = node(
        "h",
        "kn.record-header",
        json!({"statusField": "gone", "highlightFields": ["subject", "missing"]}),
        json!({}),
    );
    let found = record_codes(
        &page(node(
            "page",
            "kn.record-detail",
            json!({"collection": "tickets", "id": {"$route": "id"}}),
            json!({"header": [header]}),
        )),
        true,
    );
    let pointers: Vec<&str> = found.iter().map(|item| item.1.as_str()).collect();
    assert_eq!(
        pointers,
        [
            "/nodes/0/slots/header/0/props/statusField",
            "/nodes/0/slots/header/0/props/highlightFields/1"
        ]
    );
}

#[test]
fn a_related_list_field_must_target_the_record() {
    let list = |field: &str| {
        node(
            "r",
            "kn.related-list",
            json!({"collection": "replies", "field": field}),
            json!({}),
        )
    };
    assert_eq!(record_codes(&detail(json!([list("ticket")])), true), vec![]);
    assert_eq!(
        record_codes(&detail(json!([list("body")])), true)[0].0,
        "VIEW_FIELD_UNKNOWN"
    );
}

#[test]
fn a_published_form_holds_every_required_field() {
    let form = |fields: &[&str]| {
        let controls: Vec<Value> = fields
            .iter()
            .map(|name| {
                node(
                    &format!("f-{name}"),
                    "kn.record-control",
                    json!({"field": name}),
                    json!({}),
                )
            })
            .collect();
        page(node(
            "form",
            "kn.record-form",
            json!({"collection": "tickets", "id": {"$route": "id"}}),
            json!({"sections": [node("s", "kn.record-section", json!({}), json!({"children": controls}))]}),
        ))
    };
    assert_eq!(record_codes(&form(&["subject"]), true), vec![]);
    // A block in the rail is no layout: the generated fields still hold the required one (p8/36 R42).
    let beside = page(node(
        "form",
        "kn.record-form",
        json!({"collection": "tickets"}),
        json!({"rail": [node("warning", "kn.text", json!({"text": "Check"}), json!({}))]}),
    ));
    assert!(
        !record_codes(&beside, true)
            .iter()
            .any(|item| item.0 == "VIEW_FORM_REQUIRED_FIELD_MISSING")
    );
    let left_off = form(&["notes"]);
    let found = record_codes(&left_off, true);
    assert_eq!(found[0].0, "VIEW_FORM_REQUIRED_FIELD_MISSING");
    assert_eq!(found[0].1, "/nodes/0");
    assert_eq!(found[0].2, Severity::Error);
    assert_eq!(
        record_codes(&left_off, false)[0].2,
        Severity::Warning,
        "a draft may keep it"
    );
    let generated = page(node(
        "form",
        "kn.record-form",
        json!({"collection": "tickets", "id": {"$route": "id"}}),
        json!({}),
    ));
    assert_eq!(record_codes(&generated, true), vec![], "no layout renders every field");
}

#[test]
fn a_bound_collection_has_no_fields_to_check() {
    let bound = page(node(
        "page",
        "kn.record-detail",
        json!({"collection": {"$route": "collection"}, "id": {"$route": "id"}}),
        json!({"body": [node("a", "kn.record-field", json!({"field": "gone"}), json!({}))]}),
    ));
    assert_eq!(record_codes(&bound, true), vec![]);
}

#[test]
fn a_record_page_has_the_collection_as_a_literal_and_the_id_bound() {
    let bare = detail(json!([]));
    assert!(is_record_page(&bare, "kn.record-detail", "tickets"));
    assert!(!is_record_page(&bare, "kn.record-detail", "replies"));
    assert!(!is_record_page(&bare, "kn.record-form", "tickets"));
    let wrapped = page(node(
        "wrap",
        "kn.stack",
        json!({}),
        json!({"children": [bare["nodes"][0].clone()]}),
    ));
    assert!(
        is_record_page(&wrapped, "kn.record-detail", "tickets"),
        "under a layout node"
    );
    let fixed = page(node(
        "page",
        "kn.record-detail",
        json!({"collection": "tickets", "id": "0190"}),
        json!({}),
    ));
    assert!(
        !is_record_page(&fixed, "kn.record-detail", "tickets"),
        "a fixed id is no record page"
    );
}

#[test]
fn record_collections_names_each_literal_once() {
    let definition = detail(json!([node(
        "r",
        "kn.related-list",
        json!({"collection": "replies", "field": "ticket"}),
        json!({})
    )]));
    let names: Vec<String> = record_collections(&definition).into_iter().collect();
    assert_eq!(names, ["replies", "tickets"]);
    // A record, query or aggregate source's collection too (kn-dev spec p8/11 R1, p2/43 R11);
    // a module route's is the module's.
    let mut sourced = definition.clone();
    sourced["sources"] = json!({
        "a": {"kind": "record", "collection": "accounts"},
        "b": {"kind": "query", "collection": "bills"},
        "c": {"kind": "aggregate", "collection": "calls"},
        "d": {"kind": "module-route", "collection": "docs"},
    });
    let names: Vec<String> = record_collections(&sourced).into_iter().collect();
    assert_eq!(names, ["accounts", "bills", "calls", "replies", "tickets"]);
}

/// The seeded views, and the views the seeded modules package, pass the validator against the
/// seeded catalog and routes (spec p2/35, p2/41). Kn-dev spec p8/18 R9: the props walk that
/// follows `additionalProperties` (R5) breaks none of them.
#[test]
fn seeded_and_packaged_views_pass() {
    struct Seeded {
        components: BTreeMap<String, Descriptor>,
        routes: Vec<String>,
    }
    impl Catalog for Seeded {
        fn component(&self, key: &str) -> Option<&Descriptor> {
            self.components.get(key)
        }
        fn route(&self, name: &str) -> bool {
            self.routes.iter().any(|route| route == name)
        }
        fn adapter(&self, adapter: &str, operation: &str) -> bool {
            adapter == "flow" && operation == "flow.launch"
        }
        fn flow(&self, _name: &str) -> bool {
            true
        }
        fn module_route(&self, _module: &str, _route: &str) -> Option<ModuleRoute> {
            // A packaged view reads its own module's routes: what a caller who may not learn
            // module facts is told ("readable, any params").
            Some(ModuleRoute {
                stars: None,
                readable: true,
            })
        }
        fn metric(&self, _name: &str) -> Option<Metric> {
            None
        }
        fn field_type(&self, _collection: &str, _field: &str) -> Option<ValueType> {
            None
        }
        fn collection_fields(&self, _collection: &str) -> Option<&[CollectionField]> {
            None
        }
    }
    let file = |text: &str| serde_json::from_str::<Value>(text).unwrap()["records"].clone();
    let components = file(include_str!("../../../metadata/system/records/components.json"));
    let routes = file(include_str!("../../../metadata/system/records/ui-routes.json"));
    let mut views = file(include_str!("../../../metadata/system/records/ui-views.json"));
    let mut routes = routes;
    // Kn-dev spec p8/18 R9: every module package of kn-protocol that ships views.
    for (module_views, module_routes) in [
        (
            include_str!("../../../../kn-protocol/modules/kn-files/package/records/ui-views.json"),
            None,
        ),
        (
            include_str!("../../../../kn-protocol/modules/kn-notify/package/records/ui-views.json"),
            Some(include_str!(
                "../../../../kn-protocol/modules/kn-notify/package/records/ui-routes.json"
            )),
        ),
        (
            include_str!("../../../../kn-protocol/modules/kn-observability/package/records/ui-views.json"),
            Some(include_str!(
                "../../../../kn-protocol/modules/kn-observability/package/records/ui-routes.json"
            )),
        ),
    ] {
        views
            .as_array_mut()
            .unwrap()
            .extend(file(module_views).as_array().unwrap().iter().cloned());
        if let Some(text) = module_routes {
            routes
                .as_array_mut()
                .unwrap()
                .extend(file(text).as_array().unwrap().iter().cloned());
        }
    }
    let catalog = Seeded {
        components: components
            .as_array()
            .unwrap()
            .iter()
            .map(|record| {
                let descriptor = Descriptor::from_record(record).unwrap();
                (descriptor.key.clone(), descriptor)
            })
            .collect(),
        routes: routes
            .as_array()
            .unwrap()
            .iter()
            .map(|route| route["name"].as_str().unwrap().to_owned())
            .collect(),
    };
    for view in views.as_array().unwrap() {
        let area = match view["area"].as_str() {
            Some("app") => Area::App,
            Some("portal") => Area::Portal,
            _ => Area::Setup,
        };
        let report = validate(&Input {
            definition: &view["definition"],
            published: true,
            area,
            catalog: &catalog,
            limits: Limits::default(),
            required_renderers: &["web".to_owned()],
            existing: false,
            report_layout: false,
        });
        // The record field rules need the tenant's collections, which this catalog lacks:
        // `authz_it::views::seeded_views_validate_on_a_tenant` checks them (spec p2/41 R2).
        let problems: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|item| item.code != "VIEW_FIELD_UNKNOWN")
            .collect();
        assert_eq!(problems, Vec::<&Diagnostic>::new(), "{}", view["name"]);
    }
}

/// Kn-dev spec p8/43 R21: every route a packaged view names exists in the packages it ships with,
/// and a list's `detail`, `new` and `edit` lead away from the list. A `$route` name is read from
/// the params of each route that opens the view (R16).
#[test]
fn packaged_lists_lead_somewhere() {
    fn walk(value: &Value, visit: &mut dyn FnMut(&Value)) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| walk(item, visit)),
            Value::Object(members) => {
                visit(value);
                members.values().for_each(|member| walk(member, visit));
            }
            _ => {}
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let records = |path: std::path::PathBuf| -> Vec<Value> {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let file: Value = serde_json::from_str(&text).unwrap();
        file["records"].as_array().unwrap().clone()
    };
    let core = root.join("kn-core/metadata/system/records");
    let mut packages = vec![core.clone()];
    for module in std::fs::read_dir(root.join("kn-protocol/modules")).unwrap() {
        packages.push(module.unwrap().path().join("package/records"));
    }
    let core_routes = records(core.join("ui-routes.json"));
    let mut lists = 0;
    let mut wrong = Vec::new();
    for package in packages {
        let mut routes = core_routes.clone();
        if package != core {
            routes.extend(records(package.join("ui-routes.json")));
        }
        let names: BTreeSet<&str> = routes.iter().filter_map(|route| route["name"].as_str()).collect();
        for view in records(package.join("ui-views.json")) {
            walk(&view["definition"], &mut |node| {
                let Some(named) = node["props"]["routes"].as_object() else {
                    return;
                };
                let is_list = node["type"] == "kn.record-list";
                lists += usize::from(is_list);
                for (role, route) in named {
                    // A route name is a literal: `seeded_and_packaged_views_pass` refuses a binding.
                    let Some(route) = route.as_str() else {
                        continue;
                    };
                    let at = format!("{}: {} {role} {route}", view["name"], node["type"]);
                    if !names.contains(route) {
                        wrong.push(format!("{at} does not exist"));
                    } else if is_list && role != "list" && named["list"] == route {
                        wrong.push(format!("{at} is the list"));
                    }
                }
            });
        }
    }
    assert!(lists > 40, "{lists} lists were read");
    assert_eq!(wrong, Vec::<String>::new());
}

/// Kn-dev spec p8/35 R4, R5, R6: the seeded app and portal pages and the shipped view templates
/// draw each title once and keep their content off the screen's edge. A block that titles itself
/// never sits in a titled `kn.section`, only blocks with a frame of their own stand outside a
/// `kn.page`, and a page's header never repeats the title a list or a form below it draws.
#[test]
fn the_home_and_the_templates_title_once_inside_a_page() {
    const SELF_TITLED: [&str; 4] = ["kn.inbox", "kn.recent-items", "kn.favorites", "kn.record-list"];
    fn walk(node: &Value, titled: bool, name: &str) {
        let kind = node["type"].as_str().unwrap_or_default();
        assert!(
            !(titled && SELF_TITLED.contains(&kind)),
            "{name}: {kind} is titled twice"
        );
        if kind == "kn.page" {
            let children = node["slots"]["children"].as_array().unwrap();
            let header = children.iter().find(|child| child["type"] == "kn.page-header");
            for child in children.iter().filter(|_| header.is_some()) {
                let title = &child["props"]["title"];
                match child["type"].as_str().unwrap() {
                    // Without a title it draws its collection's name, which the header may repeat.
                    "kn.record-list" => assert!(
                        !title.is_null() && *title != header.unwrap()["props"]["title"],
                        "{name}: the list repeats the page's title"
                    ),
                    "kn.record-form" => panic!("{name}: the form titles the page itself"),
                    _ => {}
                }
            }
        }
        let titled = kind == "kn.section" && !node["props"]["title"].is_null();
        for child in node["slots"].as_object().into_iter().flat_map(|slots| slots.values()) {
            for child in child.as_array().into_iter().flatten() {
                walk(child, titled, name);
            }
        }
    }
    let file = |text: &str| serde_json::from_str::<Value>(text).unwrap()["records"].clone();
    let views = file(include_str!("../../../metadata/system/records/ui-views.json"));
    let templates = file(include_str!("../../../metadata/system/records/ui-view-templates.json"));
    let pages = views
        .as_array()
        .unwrap()
        .iter()
        .filter(|view| view["area"] == "app" || view["area"] == "portal");
    // What frames itself is the descriptor's to say (R7); a drawer opens over the page.
    let catalog = file(include_str!("../../../metadata/system/records/components.json"));
    let framed: Vec<&str> = catalog
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["framesPage"] == true)
        .filter_map(|entry| entry["key"].as_str())
        .chain(["kn.drawer"])
        .collect();
    assert!(framed.contains(&"kn.page"));
    let rows: Vec<&Value> = pages.chain(templates.as_array().unwrap()).collect();
    for name in [
        "core.home",
        "core.portal.home",
        "core.approvals.inbox",
        "core.bulk-jobs.list",
        "core.bulk-jobs.new",
        "core.inbox",
        "core.templates.work-queue",
        "core.templates.record-summary",
    ] {
        assert!(rows.iter().any(|row| row["name"] == name), "{name}");
    }
    for row in rows {
        let name = row["name"].as_str().unwrap();
        for node in row["definition"]["nodes"].as_array().unwrap() {
            let kind = node["type"].as_str().unwrap();
            assert!(framed.contains(&kind), "{name}: {kind} touches the screen's edge");
            walk(node, false, name);
        }
    }
}

/// Spec p2/35 R16: the record page the builder starts from (`@kn/blocks`' `defaultRecordView`), and
/// the record form derived from it, publish as `app` views against the seeded catalog and are the
/// views a `detail.page` and a `form.page` assignment take (spec p2/34 R3, R11), so Publish and
/// then Assign work on a fresh collection.
#[test]
fn the_generated_record_page_and_form_publish_and_are_record_views() {
    let records =
        serde_json::from_str::<Value>(include_str!("../../../metadata/system/records/components.json")).unwrap();
    let components: BTreeMap<String, Descriptor> = records["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| {
            let descriptor = Descriptor::from_record(record).unwrap();
            (descriptor.key.clone(), descriptor)
        })
        .collect();
    let version = |key: &str| components[key].version.clone();
    let field = |name: &str, must_supply: bool| CollectionField {
        name: name.to_owned(),
        must_supply,
        ..CollectionField::default()
    };
    let catalog = Fixture {
        collections: BTreeMap::from([(
            "orders".to_owned(),
            vec![
                field("subject", true),
                field("createdAt", false),
                field("updatedAt", false),
            ],
        )]),
        components: components.clone(),
        path_limits: crate::PathLimits::default(),
    };
    let node = |id: &str, kind: &str, props: Value, slots: Value| {
        json!({"kind": "component", "id": id, "type": kind, "componentVersion": version(kind),
            "props": props, "slots": slots, "events": {}})
    };
    // As `defaultRecordView` writes it: the header, one section of every field, audit fields last.
    let fields: Vec<Value> = ["subject", "createdAt", "updatedAt"]
        .iter()
        .map(|name| {
            node(
                &format!("field-{name}"),
                "kn.record-field",
                json!({"field": name}),
                json!({}),
            )
        })
        .collect();
    let definition = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [node(
        "record",
        "kn.record-detail",
        json!({"collection": "orders", "id": {"$route": "id"}}),
        json!({
            "header": [node("header", "kn.record-header", json!({}), json!({}))],
            "body": [node("fields", "kn.record-section", json!({}), json!({"children": fields}))],
        }),
    )]});
    let report = run(&definition, &catalog, true, Area::App, Limits::default());
    assert_eq!(report.diagnostics, Vec::<Diagnostic>::new());
    assert!(is_record_page(&definition, "kn.record-detail", "orders"));

    // "Start from the detail page" (spec p2/34 Q1): kn-shell's `formFromDetail` keeps the sections,
    // turns each field a form can hold into a record control and leaves the audit fields out. The
    // form publishes and is the record form a `form.page` assignment takes (R11).
    let control = node(
        "field-subject",
        "kn.record-control",
        json!({"field": "subject"}),
        json!({}),
    );
    let section = node("fields", "kn.record-section", json!({}), json!({"children": [control]}));
    let form = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [node(
        "form",
        "kn.record-form",
        json!({"collection": "orders", "id": {"$route": "id"}}),
        json!({"sections": [section]}),
    )]});
    let report = run(&form, &catalog, true, Area::App, Limits::default());
    assert_eq!(report.diagnostics, Vec::<Diagnostic>::new());
    assert!(is_record_page(&form, "kn.record-form", "orders"));
    // A laid-out form without the field it must supply cannot publish, so the derivation adds it.
    let empty = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [node(
        "form",
        "kn.record-form",
        json!({"collection": "orders", "id": {"$route": "id"}}),
        json!({"sections": [node("fields", "kn.record-section", json!({}), json!({"children": []}))]}),
    )]});
    let report = run(&empty, &catalog, true, Area::App, Limits::default());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|item| item.code == "VIEW_FORM_REQUIRED_FIELD_MISSING"),
        "{:?}",
        report.diagnostics
    );
}

/// A test catalog of the chrome's blocks: a frame with plain slots, tabs whose panels mount
/// conditionally (the descriptor says so), and the outlet.
fn chrome_catalog() -> Fixture {
    let block = |key: &str, slots: Value| {
        Descriptor::from_record(&json!({"key": key, "version": "1.0.0", "placements": ["view"],
            "bundle": "setup", "propsSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "events": [], "slots": slots}))
        .unwrap()
    };
    let components = [
        block(
            "kn.setup-frame",
            json!([{"name": "header", "multiple": true}, {"name": "main", "multiple": true}]),
        ),
        block(
            "kn.tabs",
            json!([{"name": "children", "multiple": true, "conditional": true}]),
        ),
        block(crate::OUTLET, json!([])),
    ]
    .into_iter()
    .map(|d| (d.key.clone(), d))
    .collect();
    Fixture {
        components,
        collections: BTreeMap::new(),
        path_limits: crate::PathLimits::default(),
    }
}

fn outlet(extra: Value) -> Value {
    let mut node = json!({"kind": "component", "id": "outlet", "type": "kn.outlet", "componentVersion": "1.0.0",
        "props": {}, "slots": {}, "events": {}});
    node.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    node
}

fn chrome(main: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{
        "kind": "component", "id": "frame", "type": "kn.setup-frame", "componentVersion": "1.0.0",
        "props": {}, "events": {}, "slots": {"header": [], "main": main}}]})
}

/// Spec p2/41 R24: the published chrome keeps exactly one outlet, visible and in a slot its block
/// always mounts; an outlet is valid only in a setup view, once.
#[test]
fn the_chrome_must_keep_its_outlet() {
    let catalog = chrome_catalog();
    let check =
        |definition: &Value, area: Area, chrome: bool| crate::outlet_problem(definition, area, chrome, &catalog);
    assert_eq!(check(&chrome(json!([outlet(json!({}))])), Area::Setup, true), None);
    assert!(check(&chrome(json!([])), Area::Setup, true).is_some(), "no outlet");
    assert_eq!(
        check(&chrome(json!([])), Area::Setup, false),
        None,
        "only the chrome needs one"
    );
    let two = chrome(json!([outlet(json!({})), outlet(json!({"id": "again"}))]));
    assert!(check(&two, Area::Setup, false).is_some(), "at most one per view");
    assert!(
        check(&chrome(json!([outlet(json!({}))])), Area::App, false).is_some(),
        "setup only"
    );
    let hidden = chrome(json!([outlet(json!({"visible": {"$state": "show"}}))]));
    assert!(
        check(&hidden, Area::Setup, true).is_some(),
        "a hidden outlet is refused"
    );
    let mut hidden_parent = chrome(json!([outlet(json!({}))]));
    hidden_parent["nodes"][0]["visible"] = json!(false);
    assert!(
        check(&hidden_parent, Area::Setup, true).is_some(),
        "an ancestor's condition counts"
    );
    let shown = chrome(json!([outlet(json!({"visible": true}))]));
    assert_eq!(check(&shown, Area::Setup, true), None, "literal true is unconditional");
    let tabs = chrome(
        json!([{"kind": "component", "id": "tabs", "type": "kn.tabs", "componentVersion": "1.0.0",
        "props": {}, "events": {}, "slots": {"children": [outlet(json!({}))]}}]),
    );
    assert!(
        check(&tabs, Area::Setup, true).is_some(),
        "a conditional slot is refused"
    );
}

/// Spec p2/41 R29: `core.` and each embedded module's prefix are reserved; other names are not.
#[test]
fn reserved_view_names() {
    let modules = ["kn-notify", "kn-shell"];
    for name in [
        "core.setup",
        "core.chrome.setup",
        "kn-notify.log",
        "notify.log",
        "shell.home",
    ] {
        assert!(crate::is_reserved_view_name(name, &modules), "{name}");
    }
    for name in ["tenant.page", "corel.x", "kn.page", "notifyx.y", "my.core.x", "core"] {
        assert!(!crate::is_reserved_view_name(name, &modules), "{name}");
    }
}

/// Kn-dev spec p3/12 D4: `{"$user": "id"}` is a literal in a prop, judged by the prop's schema
/// (an untyped value admits it, a string prop refuses it); any other `$user` object is an unknown
/// binding.
#[test]
fn the_user_token_is_a_literal_its_prop_schema_judges() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let record = json!({"key": "kn.filtered", "version": "1.0.0", "placements": ["view"], "events": [], "slots": [],
        "propsSchema": {"type": "object", "additionalProperties": false, "properties": {
            "filters": {"type": "array", "items": {"type": "object", "properties": {"value": {}}}},
            "label": {"type": "string"}}}});
    catalog
        .components
        .insert("kn.filtered".to_owned(), Descriptor::from_record(&record).unwrap());
    let view = |props: Value| page(node("list", "kn.filtered", props, json!({})));
    let token = json!({"$user": "id"});
    let fine = view(json!({"filters": [{"value": token}]}));
    assert!(codes(&run(&fine, &catalog, true, Area::App, Limits::default())).is_empty());
    let text = view(json!({"label": token}));
    assert_eq!(
        codes(&run(&text, &catalog, true, Area::App, Limits::default())),
        ["VIEW_PROP_INVALID"]
    );
    let other = view(json!({"filters": [{"value": {"$user": "email"}}]}));
    assert_eq!(
        codes(&run(&other, &catalog, true, Area::App, Limits::default())),
        ["VIEW_BINDING_UNKNOWN"]
    );
}

fn launch(input: Value) -> Value {
    let mut view = definition(json!([]));
    view["actions"] = json!({"run": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch", "input": input}});
    view
}

fn diagnostics(view: &Value, published: bool) -> Vec<(&'static str, String, Severity)> {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    run(view, &catalog, published, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| (item.code, item.pointer, item.severity))
        .collect()
}

/// Kn-dev spec p3/12 C13: a literal `flow` that names no flow is `VIEW_ACTION_UNRESOLVED` at
/// `/actions/<id>/input/flow`, a draft's warning and a published view's error; a known flow and a
/// record by `$route` pass.
#[test]
fn flow_launch_unresolved_is_a_draft_warning_and_a_publish_error() {
    let known = launch(json!({"flow": "escalate", "collection": {"$route": "collection"}, "id": {"$route": "id"}}));
    assert_eq!(diagnostics(&known, true), vec![]);
    let unknown = launch(json!({"flow": "absent"}));
    let at = "/actions/run/input/flow".to_owned();
    assert_eq!(
        diagnostics(&unknown, false),
        vec![("VIEW_ACTION_UNRESOLVED", at.clone(), Severity::Warning)]
    );
    assert_eq!(
        diagnostics(&unknown, true),
        vec![("VIEW_ACTION_UNRESOLVED", at, Severity::Error)]
    );
}

/// C13: a bound `flow` is `VIEW_ACTION_INVALID`, on a draft too; so are a record named by half,
/// an unknown input member and a launch with no input.
#[test]
fn flow_launch_bound_flow_is_invalid() {
    let bound = launch(json!({"flow": {"$route": "flow"}}));
    let found = diagnostics(&bound, false);
    assert!(
        found.contains(&(
            "VIEW_ACTION_INVALID",
            "/actions/run/input/flow".to_owned(),
            Severity::Error
        )),
        "{found:?}"
    );
    let half = launch(json!({"flow": "escalate", "collection": "tasks"}));
    assert_eq!(
        diagnostics(&half, false),
        vec![("VIEW_ACTION_INVALID", "/actions/run/input".to_owned(), Severity::Error)]
    );
    let extra = launch(json!({"flow": "escalate", "other": 1}));
    assert_eq!(
        diagnostics(&extra, false),
        vec![(
            "VIEW_ACTION_INVALID",
            "/actions/run/input/other".to_owned(),
            Severity::Error
        )]
    );
    let mut bare = definition(json!([]));
    bare["actions"] = json!({"run": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch"}});
    assert_eq!(
        diagnostics(&bare, false),
        vec![("VIEW_ACTION_INVALID", "/actions/run/input".to_owned(), Severity::Error)]
    );
}

/// Kn-dev spec p4/16 G1: a `module-route` source's query key is `name` or `name[name]`; `page`
/// and `page[...]` are the runtime's, and a deeper bracket is refused.
#[test]
fn a_module_route_query_key_is_a_name_or_one_bracket() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let check = |key: &str| {
        let mut view = definition(json!([]));
        view["sources"] = json!({ "rows": {"kind": "module-route", "module": "kn-sample", "route": "items",
                                            "query": { key: "x" }} });
        run(&view, &catalog, true, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| (item.code, item.pointer))
            .collect::<Vec<_>>()
    };
    assert!(check("filter[from]").is_empty(), "{:?}", check("filter[from]"));
    assert!(check("status").is_empty());
    for key in ["page[size]", "page", "filter[a][b]", "filter[", "filter[]", "Filter[x]"] {
        assert_eq!(
            check(key),
            [("VIEW_SOURCE_INVALID", format!("/sources/rows/query/{key}"))],
            "{key}"
        );
    }
}

/// Kn-dev spec p4/16 G1: a `module-route` source names a readable route the tenant serves and
/// fills its `*` segments; anything else is refused at its pointer.
#[test]
fn a_module_route_source_names_a_served_get_route() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let with = |source: Value| {
        let mut view = definition(json!([]));
        view["sources"] = json!({ "rows": source });
        view
    };
    let check = |source: Value, published: bool| run(&with(source), &catalog, published, Area::App, Limits::default());
    let found = |report: &crate::Report| {
        report
            .diagnostics
            .iter()
            .map(|item| (item.severity, item.code, item.pointer.clone()))
            .collect::<Vec<_>>()
    };

    let list = json!({"kind": "module-route", "module": "kn-sample", "route": "items", "pageSize": 50,
                      "query": {"status": "open", "owner": {"$route": "owner"}}});
    assert!(
        check(list.clone(), true).diagnostics.is_empty(),
        "{:?}",
        check(list, true).diagnostics
    );
    let one = json!({"kind": "module-route", "module": "kn-sample", "route": "item", "params": [{"$route": "id"}]});
    assert!(check(one, true).diagnostics.is_empty());

    let unserved = json!({"kind": "module-route", "module": "kn-other", "route": "items"});
    assert_eq!(
        found(&check(unserved.clone(), false)),
        [(
            Severity::Warning,
            "VIEW_SOURCE_UNRESOLVED",
            "/sources/rows/route".to_owned()
        )]
    );
    assert_eq!(
        found(&check(unserved, true)),
        [(
            Severity::Error,
            "VIEW_SOURCE_UNRESOLVED",
            "/sources/rows/route".to_owned()
        )]
    );
    for route in ["imports", "hook"] {
        let source = json!({"kind": "module-route", "module": "kn-sample", "route": route});
        assert_eq!(codes(&check(source, true)), ["VIEW_SOURCE_UNRESOLVED"], "{route}");
    }
    let missing_param = json!({"kind": "module-route", "module": "kn-sample", "route": "item"});
    assert_eq!(
        found(&check(missing_param, false)),
        [(
            Severity::Error,
            "VIEW_SOURCE_INVALID",
            "/sources/rows/params".to_owned()
        )]
    );
    let bad = json!({"kind": "module-route", "module": "kn-sample", "route": "items", "url": "https://x",
                     "query": {"__proto__": "x", "deep": {"a": 1}}, "pageSize": 0});
    let pointers: Vec<String> = check(bad, false)
        .diagnostics
        .into_iter()
        .map(|item| item.pointer)
        .collect();
    for pointer in [
        "/sources/rows/url",
        "/sources/rows/query/__proto__",
        "/sources/rows/query/deep",
        "/sources/rows/pageSize",
    ] {
        assert!(pointers.iter().any(|found| found == pointer), "{pointer}: {pointers:?}");
    }
    let over = json!({"kind": "module-route", "module": "kn-sample", "route": "items", "pageSize": 900});
    assert_eq!(codes(&check(over, true)), ["VIEW_LIMIT_EXCEEDED"]);

    let both = with(json!({"kind": "module-route", "module": "kn-sample", "route": "items"}));
    let mut view = both.clone();
    view["sources"]["more"] = json!({"kind": "module-route", "module": "kn-sample", "route": "item", "params": ["1"]});
    view["sources"]["again"] = json!({"kind": "module-route", "module": "kn-sample", "route": "items"});
    assert_eq!(
        module_route_sources(&view),
        [("kn-sample", "item"), ("kn-sample", "items")]
    );
}

/// Kn-dev spec p4/16 G2: a prop marked `x-kn-source` names a declared source.
#[test]
fn an_x_kn_source_prop_names_a_declared_source() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let table = json!({"kind": "component", "id": "rows", "type": "kn.data-table", "componentVersion": "1.0.0",
                       "props": {"source": "items"}, "slots": {}, "events": {}});
    let mut view = definition(json!([table]));
    assert_eq!(
        run(&view, &catalog, false, Area::App, Limits::default())
            .diagnostics
            .iter()
            .map(|item| (item.severity, item.code, item.pointer.as_str()))
            .collect::<Vec<_>>(),
        [(Severity::Warning, "VIEW_SOURCE_UNRESOLVED", "/nodes/0/props/source")]
    );
    view["sources"] = json!({"items": {"kind": "module-route", "module": "kn-sample", "route": "items"}});
    let report = run(&view, &catalog, true, Area::App, Limits::default());
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

/// Kn-dev spec p2/43 R11: an aggregate source's fields resolve against a loaded collection, and a
/// literal `timeBucket` needs a date or date-time field first; `minute` and `hour` not on a `DATE`.
#[test]
fn aggregate_source_checks_fields_and_buckets() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let field = |name: &str| CollectionField {
        name: name.to_owned(),
        ..CollectionField::default()
    };
    catalog.collections.insert(
        "tickets".to_owned(),
        vec![field("status"), field("amount"), field("openedAt"), field("dueOn")],
    );
    let due_on_range = json!({"dueOn": {"gte": "2026-01-01", "lt": "2027-01-01"}});
    let check = |source: Value| {
        let definition = json!({"schemaVersion": 1, "state": {}, "actions": {}, "nodes": [], "sources": {"s": source}});
        run(&definition, &catalog, true, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| format!("{} {}", item.code, item.pointer))
            .collect::<Vec<_>>()
    };
    assert!(
        check(json!({"kind": "aggregate", "collection": "tickets", "groupBy": ["dueOn"], "timeBucket": "month", "filter": due_on_range.clone()}))
            .is_empty()
    );
    assert_eq!(
        check(
            json!({"kind": "aggregate", "collection": "tickets", "groupBy": ["dueOn"], "timeBucket": "hour", "filter": due_on_range.clone()})
        ),
        ["VIEW_SOURCE_INVALID /sources/s/timeBucket"]
    );
    assert_eq!(
        check(json!({"kind": "aggregate", "collection": "tickets", "timeBucket": "day"})),
        ["VIEW_SOURCE_INVALID /sources/s/timeBucket"]
    );
    assert_eq!(
        check(json!({"kind": "aggregate", "collection": "tickets", "groupBy": ["nope"], "maxOf": ["amount"]})),
        ["VIEW_SOURCE_UNRESOLVED /sources/s/groupBy/0"]
    );
    assert_eq!(
        check(json!({"kind": "aggregate", "collection": "tickets", "avgOf": ["status"], "minOf": ["openedAt"]})),
        ["VIEW_SOURCE_INVALID /sources/s/avgOf/0"]
    );
    // A bound unit is a run-time answer.
    assert!(check(json!({"kind": "aggregate", "collection": "tickets", "groupBy": ["status"], "timeBucket": {"$route": "unit"},
        "filter": {"status": {"gte": "a", "lt": "z"}}})).is_empty());
}

/// Kn-dev spec p8/09 R18: a `metric` source's checks. Its shape is an error; an unknown metric is
/// a reference (a draft's warning, a publish's error); an undeclared dimension is an error; a
/// catalog that may not tell the dimensions passes any field.
#[test]
fn metric_source_checks() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let view = |source: Value| {
        json!({"schemaVersion": 1, "state": {"preset": {"schema": {"type": "string", "maxLength": 40}, "default": "30d"}},
               "sources": {"m": source}, "actions": {}, "nodes": []})
    };
    let found = |definition: &Value, published: bool| -> Vec<(Severity, &'static str, String)> {
        run(definition, &catalog, published, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|d| (d.severity, d.code, d.pointer))
            .collect()
    };
    let ok = view(
        json!({"kind": "metric", "metric": "open-tickets", "rangePreset": {"$state": "preset"},
                         "timeBucket": "day", "groupBy": ["team"], "filter": {"status": {"eq": "open"}},
                         "compareTo": "previous-year"}),
    );
    assert_eq!(found(&ok, true), []);
    let unknown = view(json!({"kind": "metric", "metric": "closed-tickets"}));
    assert_eq!(
        found(&unknown, false),
        [(
            Severity::Warning,
            "VIEW_SOURCE_UNRESOLVED",
            "/sources/m/metric".to_owned()
        )]
    );
    assert_eq!(
        found(&unknown, true),
        [(
            Severity::Error,
            "VIEW_SOURCE_UNRESOLVED",
            "/sources/m/metric".to_owned()
        )]
    );
    let undeclared = view(
        json!({"kind": "metric", "metric": "open-tickets", "groupBy": ["amount"],
                                 "filter": {"owner": {"eq": "me"}}}),
    );
    assert_eq!(
        found(&undeclared, false),
        [
            (
                Severity::Error,
                "VIEW_SOURCE_INVALID",
                "/sources/m/groupBy/0".to_owned()
            ),
            (
                Severity::Error,
                "VIEW_SOURCE_INVALID",
                "/sources/m/filter/owner".to_owned()
            ),
        ]
    );
    let shape = view(
        json!({"kind": "metric", "metric": "Open Tickets", "compareTo": "last", "rangeFrom": 3,
                            "timeBucket": "fortnight", "sumOf": ["amount"], "groupBy": ["a", "a"]}),
    );
    let codes: Vec<String> = found(&shape, false)
        .into_iter()
        .map(|(_, code, at)| format!("{code} {at}"))
        .collect();
    for wanted in [
        "VIEW_SOURCE_INVALID /sources/m/metric",
        "VIEW_SOURCE_INVALID /sources/m/compareTo",
        "VIEW_SOURCE_INVALID /sources/m/rangeFrom",
        "VIEW_SOURCE_INVALID /sources/m/timeBucket",
        "VIEW_SOURCE_INVALID /sources/m/sumOf",
        "VIEW_SOURCE_INVALID /sources/m/groupBy",
    ] {
        assert!(codes.iter().any(|code| code == wanted), "{wanted}: {codes:?}");
    }
    // A caller who may not learn the dimensions: any field passes.
    struct Permissive(Fixture);
    impl Catalog for Permissive {
        fn component(&self, key: &str) -> Option<&Descriptor> {
            self.0.component(key)
        }
        fn route(&self, name: &str) -> bool {
            self.0.route(name)
        }
        fn adapter(&self, adapter: &str, operation: &str) -> bool {
            self.0.adapter(adapter, operation)
        }
        fn flow(&self, name: &str) -> bool {
            self.0.flow(name)
        }
        fn module_route(&self, module: &str, route: &str) -> Option<ModuleRoute> {
            self.0.module_route(module, route)
        }
        fn metric(&self, _name: &str) -> Option<Metric> {
            Some(Metric { dimensions: None })
        }
        fn field_type(&self, collection: &str, field: &str) -> Option<ValueType> {
            self.0.field_type(collection, field)
        }
        fn collection_fields(&self, collection: &str) -> Option<&[CollectionField]> {
            self.0.collection_fields(collection)
        }
    }
    let permissive = Permissive(fixture(&corpus));
    let report = validate(&Input {
        definition: &undeclared,
        published: true,
        area: Area::App,
        catalog: &permissive,
        limits: Limits::default(),
        required_renderers: &["web".to_owned()],
        existing: false,
        report_layout: false,
    });
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(metric_sources(&undeclared), ["open-tickets"]);
}

/// Kn-dev spec p8/11 R1: the source binding paths of `nodes` over `sources`, as `code pointer`
/// with the severity.
fn path_codes(sources: Value, paths: &[(&str, Value)], published: bool) -> Vec<(String, Severity)> {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let nodes: Vec<Value> = paths
        .iter()
        .enumerate()
        .map(|(index, (source, path))| {
            json!({"kind": "component", "id": format!("n{index}"), "type": "kn.page-header",
                "componentVersion": "1.0.0", "props": {"title": {"$source": source, "path": path}},
                "slots": {}, "events": {}})
        })
        .collect();
    let definition = json!({"schemaVersion": 1, "state": {}, "actions": {}, "sources": sources, "nodes": nodes});
    run(&definition, &catalog, published, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| (format!("{} {}", item.code, item.pointer), item.severity))
        .collect()
}

fn path_sources() -> Value {
    json!({
        "ticket": {"kind": "record", "collection": "tickets", "id": {"$route": "id"}, "select": ["status"]},
        "rows": {"kind": "query", "collection": "tickets", "select": ["status"], "pageSize": 10},
        "counts": {"kind": "aggregate", "collection": "tickets", "groupBy": ["status"]},
        "open": {"kind": "metric", "metric": "open-tickets"},
        "items": {"kind": "module-route", "module": "kn-sample", "route": "items", "pageSize": 10},
    })
}

#[test]
fn source_path_follows_the_result_shape() {
    let invalid = |at: usize, segment: usize| {
        (
            format!("VIEW_SOURCE_PATH_INVALID /nodes/{at}/props/title/path/{segment}"),
            Severity::Error,
        )
    };
    // Valid: each top-level member, each kind's resource members, a stop-early path, and a
    // module route's answer, which is the module's.
    let valid = [
        ("ticket", json!(["data"])),
        ("ticket", json!(["data", "attributes", "status"])),
        ("ticket", json!(["data", "id"])),
        ("ticket", json!(["meta"])),
        ("ticket", json!(["error", "code"])),
        ("rows", json!(["data", 0, "attributes", "status"])),
        ("rows", json!(["data", 3])),
        ("rows", json!(["included", 0, "id"])),
        ("counts", json!(["data", "attributes", "groups"])),
        ("open", json!(["data", "attributes", "total", "value"])),
        ("items", json!(["items", 0, "name"])),
        ("items", json!(["anything"])),
    ];
    assert_eq!(path_codes(path_sources(), &valid, true), []);
    // Segment 0 is a top-level member, for every fixed-shape kind.
    let starts = [
        ("ticket", json!(["attributes", "status"])),
        ("rows", json!([0, "attributes"])),
        ("counts", json!(["groups"])),
        ("open", json!(["total"])),
    ];
    assert_eq!(
        path_codes(path_sources(), &starts, true),
        (0..4).map(|at| invalid(at, 0)).collect::<Vec<_>>()
    );
    // After data: one resource's member, or a query's index then a member.
    let members = [
        ("ticket", json!(["data", "status"])),
        ("ticket", json!(["data", 0])),
        ("rows", json!(["data", "attributes", "status"])),
        ("rows", json!(["data", 0, "status"])),
        ("counts", json!(["data", "groups"])),
        ("open", json!(["data", "total"])),
    ];
    assert_eq!(
        path_codes(path_sources(), &members, true),
        [
            invalid(0, 1),
            invalid(1, 1),
            invalid(2, 1),
            invalid(3, 2),
            invalid(4, 1),
            invalid(5, 1)
        ]
    );
    // The detail names the fix.
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let definition = json!({"schemaVersion": 1, "state": {}, "actions": {}, "sources": path_sources(),
        "nodes": [{"kind": "text", "id": "t", "value": {"$source": "ticket", "path": ["attributes"]}}]});
    let report = run(&definition, &fixture(&corpus), true, Area::App, Limits::default());
    assert_eq!(
        report.diagnostics[0].message,
        "A record source's result starts with data, meta or error: use [\"data\", \"attributes\", …]"
    );
}

#[test]
fn source_path_unknown_attribute_is_unresolved() {
    let paths = [
        ("ticket", json!(["data", "attributes", "nope"])),
        ("rows", json!(["data", 0, "attributes", "nope"])),
        // An aggregate's attributes are its answer's, not the collection's fields.
        ("counts", json!(["data", "attributes", "groups"])),
    ];
    let at = |node: usize, segment: usize| format!("VIEW_SOURCE_UNRESOLVED /nodes/{node}/props/title/path/{segment}");
    assert_eq!(
        path_codes(path_sources(), &paths, true),
        [(at(0, 2), Severity::Error), (at(1, 3), Severity::Error)]
    );
    assert_eq!(
        path_codes(path_sources(), &paths, false),
        [(at(0, 2), Severity::Warning), (at(1, 3), Severity::Warning)]
    );
    // A collection the catalog did not load has no fields to check.
    let unloaded = json!({"other": {"kind": "record", "collection": "other", "id": "1", "select": []}});
    assert_eq!(
        path_codes(unloaded, &[("other", json!(["data", "attributes", "nope"]))], true),
        []
    );
}

fn placement_codes(nodes: Value) -> Vec<String> {
    let definition = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes});
    run(&definition, &record_fixture(), true, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| format!("{} {}", item.code, item.pointer))
        .collect()
}

#[test]
fn record_blocks_need_a_record_detail() {
    let field = || node("f", "kn.record-field", json!({"field": "subject"}), json!({}));
    let header = || node("h", "kn.record-header", json!({}), json!({}));
    let related = || {
        node(
            "r",
            "kn.related-list",
            json!({"collection": "replies", "field": "ticket"}),
            json!({}),
        )
    };
    // At the top level: each is refused at the node.
    for block in [field(), header(), related()] {
        assert_eq!(placement_codes(json!([block])), ["VIEW_COMPONENT_PLACEMENT /nodes/0"]);
    }
    // Inside a top-level section: the blocks are refused, the section is not.
    let section = node(
        "s",
        "kn.record-section",
        json!({}),
        json!({"children": [field(), header()]}),
    );
    assert_eq!(
        placement_codes(json!([section])),
        [
            "VIEW_COMPONENT_PLACEMENT /nodes/0/slots/children/0",
            "VIEW_COMPONENT_PLACEMENT /nodes/0/slots/children/1",
        ]
    );
    // Under any slot of a kn.record-detail, through a section: valid.
    for slot in ["body", "header", "rail", "tabs"] {
        let inner = node("s", "kn.record-section", json!({}), json!({"children": [field()]}));
        let detail = node(
            "d",
            "kn.record-detail",
            json!({"collection": "tickets", "id": {"$route": "id"}}),
            json!({slot: [inner]}),
        );
        assert_eq!(placement_codes(json!([detail])), Vec::<String>::new(), "{slot}");
    }
}

/// Kn-dev spec p8/29 R1-R3: `kn.related-record` needs a `kn.record-detail`, a `field` that is a
/// reference with one target, and `fields` that are names of that target.
#[test]
fn related_record_admission() {
    let mut catalog = record_fixture();
    catalog.collections.insert(
        "shifts".to_owned(),
        vec![field("person", false, Some("people")), field("note", false, None)],
    );
    catalog.collections.insert(
        "people".to_owned(),
        vec![field("name", false, None), field("phone", false, None)],
    );
    let peek = |props: Value| node("p", "kn.related-record", props, json!({}));
    let check = |body: Value| {
        let root = node(
            "page",
            "kn.record-detail",
            json!({"collection": "shifts", "id": {"$route": "id"}}),
            json!({"body": body}),
        );
        run(&page(root), &catalog, true, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| format!("{} {}", item.code, item.pointer))
            .collect::<Vec<_>>()
    };
    let at = "/nodes/0/slots/body/0/props";
    assert_eq!(
        check(json!([peek(json!({"field": "person", "fields": ["name"]}))])),
        Vec::<String>::new()
    );
    assert_eq!(
        check(json!([peek(json!({"field": "gone"}))])),
        [format!("VIEW_FIELD_UNKNOWN {at}/field")]
    );
    assert_eq!(
        check(json!([peek(json!({"field": "note"}))])),
        [format!("VIEW_PROP_INVALID {at}/field")]
    );
    assert_eq!(
        check(json!([peek(json!({"field": "person", "fields": ["name", "nope"]}))])),
        [format!("VIEW_FIELD_UNKNOWN {at}/fields/1")]
    );
    // No kn.record-detail ancestor.
    assert_eq!(
        placement_codes(json!([peek(json!({"field": "person"}))])),
        ["VIEW_COMPONENT_PLACEMENT /nodes/0"]
    );
}

#[test]
fn a_plain_section_stays_valid() {
    let stat = node("t", "kn.stat", json!({"label": "Open", "value": 3}), json!({}));
    let section = node("s", "kn.record-section", json!({}), json!({"children": [stat]}));
    assert_eq!(placement_codes(json!([section])), Vec::<String>::new());
}

#[test]
fn time_bucket_needs_both_bounds() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let check = |filter: Option<Value>| {
        let mut source =
            json!({"kind": "aggregate", "collection": "tickets", "groupBy": ["openedAt"], "timeBucket": "month"});
        if let Some(filter) = filter {
            source["filter"] = filter;
        }
        let definition = json!({"schemaVersion": 1, "actions": {}, "nodes": [], "sources": {"s": source},
            "state": {"from": {"schema": {"type": "string", "maxLength": 40}, "default": "2026-01-01"},
                      "to": {"schema": {"type": "string", "maxLength": 40}, "default": "2027-01-01"}}});
        run(&definition, &catalog, true, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| format!("{} {} {}", item.code, item.pointer, item.message))
            .collect::<Vec<_>>()
    };
    let refused = |at: &str| {
        vec![format!(
            "VIEW_SOURCE_INVALID {at} timeBucket needs filter[openedAt][gte] and filter[openedAt][lt]"
        )]
    };
    assert_eq!(check(None), refused("/sources/s"));
    assert_eq!(
        check(Some(json!({"openedAt": {"gte": "2026-01-01"}}))),
        refused("/sources/s/filter")
    );
    assert_eq!(
        check(Some(json!({"openedAt": {"lt": "2027-01-01"}}))),
        refused("/sources/s/filter")
    );
    // A bound on another field is not the bucketed field's.
    assert_eq!(
        check(Some(json!({"status": {"eq": "open"}, "amount": {"gte": 1, "lt": 2}}))),
        refused("/sources/s/filter")
    );
    assert_eq!(
        check(Some(json!({"openedAt": {"gte": "2026-01-01", "lt": "2027-01-01"}}))),
        Vec::<String>::new()
    );
    assert_eq!(
        check(Some(json!({"openedAt": {"gt": "2026-01-01", "lte": "2027-01-01"}}))),
        Vec::<String>::new()
    );
    assert_eq!(
        check(Some(
            json!({"openedAt": {"gte": {"$state": "from"}, "lt": {"$state": "to"}}})
        )),
        Vec::<String>::new()
    );
}

/// Kn-dev spec p8/18 R5: a map-typed prop's members are checked against its
/// `additionalProperties` schema: a binding needs `x-kn-bindable` there, an unknown tag is
/// `VIEW_BINDING_UNKNOWN`, a literal meets the member schema, and a relative value is a literal.
#[test]
fn additional_properties_are_walked() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let controls = json!({
        "type": "object",
        "additionalProperties": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "value": {"type": ["string", "number", "boolean"], "x-kn-bindable": true},
                "hidden": {"type": "boolean"}
            }
        }
    });
    let params = json!({"type": "object", "additionalProperties": {"type": "string", "maxLength": 10}});
    let fixed = json!({"type": "array", "items": {"type": "object", "properties": {"value": {}}}});
    let record = json!({"key": "kn.mapped", "version": "1.0.0", "placements": ["view"], "events": [],
        "propsSchema": {"type": "object", "properties": {"controls": controls, "params": params, "fixed": fixed}},
        "slots": []});
    catalog
        .components
        .insert("kn.mapped".to_owned(), Descriptor::from_record(&record).unwrap());
    let codes = |props: Value| -> Vec<(&'static str, String)> {
        run(
            &page(node("one", "kn.mapped", props, json!({}))),
            &catalog,
            true,
            Area::App,
            Limits::default(),
        )
        .diagnostics
        .into_iter()
        .filter(|item| item.severity == Severity::Error)
        .map(|item| (item.code, item.pointer))
        .collect()
    };
    // A bindable member takes a binding.
    assert_eq!(
        codes(json!({"controls": {"status": {"value": {"$route": "id"}}}})),
        vec![]
    );
    // A member that is not bindable refuses one, at its pointer.
    assert_eq!(
        codes(json!({"controls": {"status": {"hidden": {"$route": "id"}}}})),
        vec![(
            "VIEW_BINDING_POSITION",
            "/nodes/0/props/controls/status/hidden".to_owned()
        )]
    );
    assert_eq!(
        codes(json!({"params": {"parent": {"$route": "id"}}})),
        vec![("VIEW_BINDING_POSITION", "/nodes/0/props/params/parent".to_owned())]
    );
    assert_eq!(
        codes(json!({"params": {"parent": {"$nope": "id"}}})),
        vec![("VIEW_BINDING_UNKNOWN", "/nodes/0/props/params/parent".to_owned())]
    );
    // A literal meets the member schema.
    assert_eq!(
        codes(json!({"params": {"parent": "much too long"}})),
        vec![("VIEW_PROP_INVALID", "/nodes/0/props/params/parent".to_owned())]
    );
    assert_eq!(
        codes(json!({"controls": {"status": {"other": true}}})),
        vec![("VIEW_PROP_INVALID", "/nodes/0/props/controls/status/other".to_owned())]
    );
    // Kn-dev spec p8/18 R14: a relative value is a literal the prop's schema judges.
    assert_eq!(
        codes(
            json!({"fixed": [{"value": {"$today": "P14D"}}, {"value": {"$now": "-PT6H"}}, {"value": {"$user": "id"}}]})
        ),
        vec![]
    );
}

/// The member a "missing" diagnostic names (kn-dev spec p8/17 R3), if it is one.
fn named_missing(message: &str) -> Option<&str> {
    let named = |prefix: &str, suffix: &str| message.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(suffix));
    named("The action needs `", "`")
        .or_else(|| named("The prop `", "` is required"))
        .or_else(|| named("The member `", "` is required"))
}

/// Kn-dev spec p8/17 R3: each action kind with its required members left out reports one
/// `VIEW_ACTION_INVALID` per member, at the member's own pointer, naming it, and nothing else.
#[test]
fn a_missing_member_is_named_at_its_pointer() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let kinds: [(&str, &[&str]); 7] = [
        ("navigate", &["routeId"]),
        ("setState", &["name", "value"]),
        ("openDialog", &["nodeId"]),
        ("closeDialog", &["nodeId"]),
        ("submitForm", &["nodeId"]),
        ("toast", &["message", "severity"]),
        ("invoke", &["adapter", "operation"]),
    ];
    for (kind, members) in kinds {
        let mut view = definition(json!([]));
        view["actions"] = json!({"go": {"kind": kind}});
        let report = run(&view, &catalog, true, Area::App, Limits::default());
        let found: Vec<(&str, &str, &str)> = report
            .diagnostics
            .iter()
            .map(|item| (item.code, item.pointer.as_str(), item.message.as_str()))
            .collect();
        let wanted: Vec<(String, String)> = members
            .iter()
            .map(|member| (format!("/actions/go/{member}"), format!("The action needs `{member}`")))
            .collect();
        let wanted: Vec<(&str, &str, &str)> = wanted
            .iter()
            .map(|(pointer, message)| ("VIEW_ACTION_INVALID", pointer.as_str(), message.as_str()))
            .collect();
        assert_eq!(found, wanted, "{kind}");
    }
}

/// Kn-dev spec p8/17 R3: every corpus diagnostic about a missing member points at the member
/// and names it; the corpus holds one such case per action kind.
#[test]
fn corpus_missing_members_point_at_the_member() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let mut kinds = std::collections::BTreeSet::new();
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let report = run(&case["definition"], &catalog, true, Area::App, Limits::default());
        for item in &report.diagnostics {
            let Some(member) = named_missing(&item.message) else {
                assert!(
                    !item.message.contains("missing"),
                    "{name}: {} at {} names no member: {}",
                    item.code,
                    item.pointer,
                    item.message
                );
                continue;
            };
            assert_eq!(
                item.pointer.rsplit('/').next(),
                Some(member),
                "{name}: {} at {}",
                item.code,
                item.pointer
            );
            if item.code == "VIEW_ACTION_INVALID" {
                let action = item.pointer.split('/').nth(2).unwrap();
                if let Some(kind) = case["definition"]["actions"][action]["kind"].as_str() {
                    kinds.insert(kind.to_owned());
                }
            }
        }
    }
    let every = [
        "closeDialog",
        "invoke",
        "navigate",
        "openDialog",
        "setState",
        "submitForm",
        "toast",
    ];
    assert_eq!(kinds.into_iter().collect::<Vec<_>>(), every);
}

/// The corpus's `tickets` and `tasks` with the seeded `kn.record-detail`, `kn.related-list` (1.2.0)
/// and `kn.data-table` (1.3.0): kn-dev spec p8/15's props as authors save them.
fn grid_fixture() -> Fixture {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    for record in crate::catalog::tests::seeded() {
        if matches!(
            record["key"].as_str(),
            Some("kn.record-detail" | "kn.related-list" | "kn.data-table")
        ) {
            let descriptor = Descriptor::from_record(&record).unwrap();
            catalog.components.insert(descriptor.key.clone(), descriptor);
        }
    }
    catalog
}

/// A ticket's page holding one `kn.related-list` of its tasks with `props` added.
fn grid(props: Value) -> Value {
    let mut all = json!({"collection": "tasks", "field": "ticket"});
    all.as_object_mut().unwrap().extend(props.as_object().unwrap().clone());
    let mut list = node("lines", "kn.related-list", all, json!({}));
    list["componentVersion"] = json!("1.2.0");
    let mut root = node(
        "page",
        "kn.record-detail",
        json!({"collection": "tickets", "id": {"$route": "id"}}),
        json!({"body": [list]}),
    );
    root["componentVersion"] = json!("1.5.0");
    page(root)
}

fn grid_codes(definition: &Value, published: bool) -> Vec<(&'static str, String, Severity)> {
    run(definition, &grid_fixture(), published, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| (item.code, item.pointer, item.severity))
        .collect()
}

const LINES: &str = "/nodes/0/slots/body/0";

/// Kn-dev spec p8/15 R1: each refusal of the grid's props, at its pointer.
#[test]
fn related_list_edit_props_are_checked() {
    let found = |props: Value| -> Vec<(&'static str, String)> {
        grid_codes(&grid(props), true)
            .into_iter()
            .map(|(code, pointer, _)| (code, pointer))
            .collect()
    };
    let at = |code: &'static str, member: &str| (code, format!("{LINES}/props/{member}"));
    let valid = json!({
        "edit": true, "create": true, "delete": true, "orderField": "position", "sortField": "position",
        "parentField": "parent", "maxDepth": 4, "totalsOf": "roots", "columns": ["title", "hours"],
        "totals": [{"measure": "count"}, {"measure": "sum", "field": "hours"},
                   {"measure": "max", "field": "dueOn"}, {"measure": "min", "field": "title"}],
    });
    assert_eq!(found(valid), []);
    let invalid = "VIEW_PROP_INVALID";
    let unknown = "VIEW_FIELD_UNKNOWN";
    // The order field: a stored number, not the reference or the parent field.
    for name in ["title", "total", "number", "ticket"] {
        assert_eq!(
            found(json!({"orderField": name})),
            [at(invalid, "orderField")],
            "{name}"
        );
    }
    assert_eq!(
        found(json!({"orderField": "position", "parentField": "position"})),
        [at(invalid, "parentField"), at(invalid, "orderField")]
    );
    assert_eq!(found(json!({"orderField": "gone"})), [at(unknown, "orderField")]);
    // With an order field, the rows sort by it.
    assert_eq!(
        found(json!({"orderField": "position", "sortField": "hours"})),
        [at(invalid, "sortField")]
    );
    assert_eq!(found(json!({"sortField": "hours"})), []);
    // The parent field: the collection's lookup to itself.
    assert_eq!(found(json!({"parentField": "ticket"})), [at(invalid, "parentField")]);
    assert_eq!(found(json!({"parentField": "hours"})), [at(invalid, "parentField")]);
    assert_eq!(found(json!({"parentField": "gone"})), [at(unknown, "parentField")]);
    // Levels and the totals' scope need a parent field.
    assert_eq!(
        found(json!({"maxDepth": 2, "totalsOf": "all"})),
        [at(invalid, "maxDepth"), at(invalid, "totalsOf")]
    );
    // Totals: what `_aggregate` takes, never a formula, count with no field, one per pair.
    let totals = |entries: Value| found(json!({"totals": entries}));
    assert_eq!(
        totals(json!([{"measure": "sum", "field": "title"}])),
        [at(invalid, "totals/0/field")]
    );
    assert_eq!(
        totals(json!([{"measure": "avg", "field": "total"}])),
        [at(invalid, "totals/0/field")]
    );
    assert_eq!(
        totals(json!([{"measure": "min", "field": "parent"}])),
        [at(invalid, "totals/0/field")]
    );
    assert_eq!(
        totals(json!([{"measure": "count", "field": "hours"}])),
        [at(invalid, "totals/0/field")]
    );
    assert_eq!(totals(json!([{"measure": "sum"}])), [at(invalid, "totals/0")]);
    assert_eq!(
        totals(json!([{"measure": "sum", "field": "hours"}, {"measure": "sum", "field": "hours"}])),
        [at(invalid, "totals/1")]
    );
    assert_eq!(
        totals(json!([{"measure": "count"}, {"measure": "count"}])),
        [at(invalid, "totals/1")]
    );
    assert_eq!(
        totals(json!([{"measure": "max", "field": "gone"}])),
        [at(unknown, "totals/0/field")]
    );
    // An unknown name is a reference: a draft's warning.
    let draft = grid_codes(&grid(json!({"orderField": "gone"})), false);
    assert_eq!(draft[0].2, Severity::Warning);
    // An order field that is not a number is an error on a draft too.
    let draft = grid_codes(&grid(json!({"orderField": "title"})), false);
    assert_eq!(draft[0].2, Severity::Error);
}

/// Kn-dev spec p8/15 R2: with `create`, each field a write must supply has a column, but the
/// reference, the parent and the order field, which the grid fills. An error on a published view,
/// a warning on a draft, as a form's. A required field with a condition (p8/13 R21) is
/// `must_supply` in the catalog (core-authz `required_conditional_field_must_be_placed`), so it
/// counts here exactly as on a form.
#[test]
fn grid_create_needs_required_columns() {
    let missing = |props: Value, published: bool| -> Vec<(String, Severity)> {
        grid_codes(&grid(props), published)
            .into_iter()
            .filter(|item| item.0 == "VIEW_FORM_REQUIRED_FIELD_MISSING")
            .map(|item| (item.1, item.2))
            .collect()
    };
    let lacking = json!({"create": true, "columns": ["hours"]});
    assert_eq!(missing(lacking.clone(), true), [(LINES.to_owned(), Severity::Error)]);
    assert_eq!(missing(lacking, false), [(LINES.to_owned(), Severity::Warning)]);
    assert_eq!(missing(json!({"create": true, "columns": ["title"]}), true), []);
    // No `columns`: the runtime adds the required fields to the default columns.
    assert_eq!(missing(json!({"create": true}), true), []);
    // Without `create` nothing is added, so nothing is missing.
    assert_eq!(missing(json!({"edit": true, "columns": ["hours"]}), true), []);
    // The grid fills the reference, the parent and the order field.
    let mut catalog = grid_fixture();
    for item in catalog.collections.get_mut("tasks").unwrap() {
        if matches!(item.name.as_str(), "parent" | "position") {
            item.must_supply = true;
        }
    }
    let filled = grid(json!({"create": true, "columns": ["title"], "parentField": "parent", "orderField": "position"}));
    let report = run(&filled, &catalog, true, Area::App, Limits::default());
    assert_eq!(codes(&report), Vec::<&str>::new());
    let report = run(
        &grid(json!({"create": true, "columns": ["title"]})),
        &catalog,
        true,
        Area::App,
        Limits::default(),
    );
    assert_eq!(
        codes(&report),
        ["VIEW_FORM_REQUIRED_FIELD_MISSING", "VIEW_FORM_REQUIRED_FIELD_MISSING"]
    );
}

/// Kn-dev spec p8/15 R3: the grid's props are literals; the generic walk refuses a binding in
/// any of them, and the grid's own checks read nothing from it.
#[test]
fn grid_props_take_no_binding() {
    for (name, value) in [
        ("edit", json!({"$state": "editing"})),
        ("create", json!({"$route": "create"})),
        ("delete", json!({"$state": "editing"})),
        ("orderField", json!({"$route": "order"})),
        ("parentField", json!({"$route": "parent"})),
        ("maxDepth", json!({"$route": "depth"})),
        ("totals", json!({"$route": "totals"})),
        ("totalsOf", json!({"$route": "scope"})),
    ] {
        // `maxDepth` and `totalsOf` need a parent field, which is not the finding here.
        let mut props = json!({ name: value });
        if name != "parentField" {
            props["parentField"] = json!("parent");
        }
        let mut view = grid(props);
        view["state"] = json!({"editing": {"schema": {"type": "boolean"}, "default": false}});
        let found = grid_codes(&view, true);
        assert_eq!(
            found,
            [(
                "VIEW_BINDING_POSITION",
                format!("{LINES}/props/{name}"),
                Severity::Error
            )],
            "{name}"
        );
    }
}

/// A query source over the corpus's `tickets` with `include` and `select`.
fn included(include: Value, select: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "actions": {}, "nodes": [],
        "sources": {"rows": {"kind": "query", "collection": "tickets", "select": select,
            "pageSize": 20, "include": include}}})
}

/// Kn-dev spec p8/15 R28: `include` is 1 to 5 distinct reference fields of the collection, each
/// selected when `select` names any.
#[test]
fn query_source_include_is_checked() {
    let catalog = grid_fixture();
    let found = |view: &Value, published: bool| -> Vec<(&'static str, String, Severity)> {
        run(view, &catalog, published, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| (item.code, item.pointer, item.severity))
            .collect()
    };
    let error = |code: &'static str, pointer: &str| (code, pointer.to_owned(), Severity::Error);
    assert_eq!(found(&included(json!(["assignee"]), json!([])), true), []);
    assert_eq!(
        found(&included(json!(["assignee"]), json!(["status", "assignee"])), true),
        []
    );
    // Not selected, though `select` names fields.
    assert_eq!(
        found(&included(json!(["assignee"]), json!(["status"])), true),
        [error("VIEW_SOURCE_INVALID", "/sources/rows/include/0")]
    );
    // Not a reference.
    assert_eq!(
        found(&included(json!(["assignee", "status"]), json!([])), true),
        [error("VIEW_SOURCE_INVALID", "/sources/rows/include/1")]
    );
    // Not a field: a reference finding, a draft's warning.
    assert_eq!(
        found(&included(json!(["owner"]), json!([])), true),
        [error("VIEW_SOURCE_UNRESOLVED", "/sources/rows/include/0")]
    );
    assert_eq!(
        found(&included(json!(["owner"]), json!([])), false),
        [(
            "VIEW_SOURCE_UNRESOLVED",
            "/sources/rows/include/0".to_owned(),
            Severity::Warning
        )]
    );
    // The list itself: 1 to 5 distinct names of one level.
    for bad in [
        json!([]),
        json!(["assignee", "assignee"]),
        json!(["a", "b", "c", "d", "e", "f"]),
        json!(["assignee.team"]),
        json!(["relationships"]),
        json!("assignee"),
    ] {
        assert_eq!(
            found(&included(bad.clone(), json!([])), true),
            [error("VIEW_SOURCE_INVALID", "/sources/rows/include")],
            "{bad}"
        );
    }
    // A record source takes none.
    let record = json!({"schemaVersion": 1, "state": {}, "actions": {}, "nodes": [],
        "sources": {"one": {"kind": "record", "collection": "tickets", "id": "x", "select": [],
            "include": ["assignee"]}}});
    assert_eq!(
        found(&record, true),
        [error("VIEW_SOURCE_INVALID", "/sources/one/include")]
    );
}

/// Kn-dev spec p8/15 R31, R32: a `kn.data-table` column reads a relationship's label, as a
/// `reference` column or by the path `["relationships", <f>, "meta", "label"]`, only when `<f>` is
/// in its query source's `include`.
#[test]
fn label_path_needs_include() {
    let catalog = grid_fixture();
    let table = |include: Option<Value>, columns: Value| {
        let mut source = json!({"kind": "query", "collection": "tickets", "select": [], "pageSize": 20});
        if let Some(include) = include {
            source["include"] = include;
        }
        let mut node = node(
            "table",
            "kn.data-table",
            json!({"source": "rows", "columns": columns}),
            json!({}),
        );
        node["componentVersion"] = json!("1.3.0");
        json!({"schemaVersion": 1, "state": {}, "actions": {}, "sources": {"rows": source}, "nodes": [node]})
    };
    let found = |view: &Value| -> Vec<(&'static str, String)> {
        run(view, &catalog, true, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| (item.code, item.pointer))
            .collect()
    };
    let path = |at: &str| ("VIEW_SOURCE_PATH_INVALID", format!("/nodes/0/props/columns/0/path{at}"));
    let reference = json!([{"label": "Assignee", "path": ["relationships", "assignee"], "format": "reference"}]);
    let label = json!([{"label": "Assignee", "path": ["relationships", "assignee", "meta", "label"]}]);
    let id = json!([{"label": "Assignee", "path": ["relationships", "assignee", "data", "id"]}]);
    assert_eq!(found(&table(Some(json!(["assignee"])), reference.clone())), []);
    assert_eq!(found(&table(Some(json!(["assignee"])), label.clone())), []);
    assert_eq!(found(&table(None, reference)), [path("/1")]);
    assert_eq!(found(&table(None, label)), [path("/1")]);
    // The id needs no include.
    assert_eq!(found(&table(None, id)), []);
    // A reference column names a relationship, and nothing below it.
    for wrong in [
        json!(["attributes", "status"]),
        json!(["relationships", "assignee", "meta", "label"]),
    ] {
        let columns = json!([{"label": "Assignee", "path": wrong, "format": "reference"}]);
        assert_eq!(found(&table(Some(json!(["assignee"])), columns)), [path("")], "{wrong}");
    }
    // A `$source` binding reaches a reference's id, never its label (kn-dev spec p8/20 R3).
    let mut bound = table(
        Some(json!(["assignee"])),
        json!([{"label": "Status", "path": ["attributes", "status"]}]),
    );
    bound["nodes"] = json!([{"kind": "text", "id": "who",
        "value": {"$source": "rows", "path": ["data", 0, "relationships", "assignee", "meta", "label"]}}]);
    assert_eq!(
        found(&bound),
        [("VIEW_SOURCE_PATH_INVALID", "/nodes/0/value/path/4".to_owned())]
    );
}

/// The findings of one text node bound to `path` of `source` over the corpus's `tickets`.
fn bound_path(source: Value, path: Value, published: bool) -> Vec<(&'static str, String, Severity)> {
    let view = json!({"schemaVersion": 1, "state": {}, "actions": {}, "sources": {"one": source},
        "nodes": [{"kind": "text", "id": "t", "value": {"$source": "one", "path": path}}]});
    run(&view, &grid_fixture(), published, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| (item.code, item.pointer, item.severity))
        .collect()
}

/// Kn-dev spec p8/20 R2: a path's reference is a reference field of the source's collection (a
/// draft's warning, a publish's error) that a `select` naming fields names too.
#[test]
fn a_reference_id_needs_a_selected_reference_field() {
    let ticket = |select: Value| json!({"kind": "record", "collection": "tickets", "id": "x", "select": select});
    let id = |field: &str| json!(["data", "relationships", field, "data", "id"]);
    let at = "/nodes/0/value/path/2".to_owned();
    assert_eq!(bound_path(ticket(json!([])), id("assignee"), true), []);
    for field in ["status", "nowhere"] {
        assert_eq!(
            bound_path(ticket(json!([])), id(field), true),
            [("VIEW_SOURCE_UNRESOLVED", at.clone(), Severity::Error)]
        );
        assert_eq!(
            bound_path(ticket(json!([])), id(field), false),
            [("VIEW_SOURCE_UNRESOLVED", at.clone(), Severity::Warning)]
        );
    }
    assert_eq!(
        bound_path(ticket(json!(["status"])), id("assignee"), true),
        [("VIEW_SOURCE_PATH_INVALID", at, Severity::Error)]
    );
    // A prototype name is no field, whatever stands before it.
    assert_eq!(
        bound_path(ticket(json!([])), id("__proto__"), true),
        [(
            "VIEW_BINDING_UNKNOWN",
            "/nodes/0/value/path/2".to_owned(),
            Severity::Error
        )]
    );
}

/// Kn-dev spec p8/20 R4: only a path may name `relationships`; a source, a state entry and a
/// formula input may not.
#[test]
fn names_still_refuse_reserved_words() {
    for name in ["relationships", "links", "constructor"] {
        assert!(!crate::is_name(name), "{name}");
        assert!(crate::forbidden(name), "{name}");
    }
}

/// Kn-dev spec p8/20 R5: a reference's id is text to a formula over it.
#[test]
fn a_formula_input_over_a_reference_id_is_text() {
    let guard = |expression: &str| {
        let mut node = heading("who");
        node["visible"] = json!({"$formula": expression, "inputs":
            {"who": {"$source": "one", "path": ["data", "relationships", "assignee", "data", "id"]}}});
        let view = json!({"schemaVersion": 1, "state": {}, "actions": {}, "nodes": [node],
            "sources": {"one": {"kind": "record", "collection": "tickets", "id": "x", "select": [],
                "activation": "control"}}});
        codes(&run(&view, &grid_fixture(), true, Area::App, Limits::default()))
    };
    assert_eq!(guard("who == 'u1'"), Vec::<&str>::new());
    // Known to be text, so it is no boolean; an untyped input would pass.
    assert_eq!(guard("who"), ["VIEW_FORMULA_INVALID"]);
}

/// Kn-dev spec p8/24 R1, R3: where a `visibleWhen` may stand, and that only a component node has
/// one.
#[test]
fn visible_when_scope_and_text_node() {
    let catalog = record_fixture();
    let found = |definition: &Value| -> Vec<(&'static str, String)> {
        record_codes(definition, true)
            .into_iter()
            .map(|(code, pointer, _)| (code, pointer))
            .collect()
    };
    let section = json!({"kind": "component", "id": "s", "type": "kn.record-section",
        "componentVersion": "1.0.0", "props": {}, "slots": {}, "events": {}, "visibleWhen": "true"});
    assert_eq!(
        found(&page(section.clone())),
        [("VIEW_WHEN_SCOPE", "/nodes/0/visibleWhen".to_owned())]
    );
    let text = page(json!({"kind": "text", "id": "t", "value": "x", "visibleWhen": "true"}));
    let report = run(&text, &catalog, true, Area::App, Limits::default());
    assert_eq!(codes(&report), ["VIEW_INVALID"]);
    assert_eq!(report.diagnostics[0].pointer, "/nodes/0/visibleWhen");
}

/// R23: a core that does not know a node member refuses the view.
#[test]
fn unknown_node_member_is_refused() {
    let definition = page(json!({"kind": "component", "id": "s", "type": "kn.record-section",
        "componentVersion": "1.0.0", "props": {}, "slots": {}, "events": {}, "shownWhen": "true"}));
    let report = run(&definition, &record_fixture(), true, Area::App, Limits::default());
    assert_eq!(codes(&report), ["VIEW_INVALID"]);
    assert_eq!(report.diagnostics[0].pointer, "/nodes/0/shownWhen");
}

/// Kn-dev spec p8/28 R1, R3, R5 (the corpus holds the same cases for the clients' mirrors).
#[test]
fn drawer_admission() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let drawer = |id: &str, props: Value, children: Vec<Value>| {
        json!({"kind": "component", "id": id, "type": "kn.drawer", "componentVersion": "1.0.0",
               "props": props, "slots": {"children": children}, "events": {}})
    };
    let state = json!({"picked": {"schema": {"type": ["string", "null"], "maxLength": 64}, "default": null}});
    let with = |nodes: Value, actions: Value| json!({"schemaVersion": 1, "state": state, "sources": {}, "actions": actions, "nodes": nodes});
    let check = |definition: &Value| {
        let report = run(definition, &catalog, true, Area::App, Limits::default());
        codes(&report)
    };
    // State and action both: refused, whichever action names it.
    for kind in ["openDialog", "closeDialog"] {
        let definition = with(
            json!([drawer("side", json!({"title": "T", "openState": "picked"}), vec![])]),
            json!({"go": {"kind": kind, "nodeId": "side"}}),
        );
        assert!(check(&definition).contains(&"VIEW_DRAWER_STATE_AND_ACTION"), "{kind}");
    }
    // Without openState the actions are how it opens.
    let definition = with(
        json!([drawer("side", json!({"title": "T"}), vec![])]),
        json!({"go": {"kind": "openDialog", "nodeId": "side"}}),
    );
    assert_eq!(check(&definition), Vec::<&str>::new());
    // Nested.
    let inner = drawer("inner", json!({"title": "I"}), vec![]);
    let definition = with(json!([drawer("outer", json!({"title": "O"}), vec![inner])]), json!({}));
    assert_eq!(check(&definition), vec!["VIEW_DRAWER_NESTED"]);
    // The title is required.
    let definition = with(json!([drawer("side", json!({}), vec![])]), json!({}));
    assert!(check(&definition).contains(&"VIEW_PROP_REQUIRED"));
}

/// Kn-dev spec p8/30 R2: a pager needs exactly one record list whose `selectState` is its entry;
/// a warning on a draft, an error on publish.
#[test]
fn pager_needs_one_list_with_its_state() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let catalog = fixture(&corpus);
    let cases = corpus["cases"].as_array().unwrap();
    let definition_of = |name: &str| cases.iter().find(|case| case["name"] == name).unwrap()["definition"].clone();
    let codes = |definition: &Value, published: bool| {
        run(definition, &catalog, published, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| (item.code, item.severity))
            .collect::<Vec<_>>()
    };
    let one = definition_of("a pager over the one list that writes its entry");
    assert_eq!(codes(&one, true), vec![]);
    for name in [
        "a pager with no list for its entry",
        "a pager with two lists for its entry",
        "a pager in a view with no list",
    ] {
        let definition = definition_of(name);
        assert_eq!(
            codes(&definition, true),
            [("VIEW_PAGER_LIST", Severity::Error)],
            "{name}"
        );
        assert_eq!(
            codes(&definition, false),
            [("VIEW_PAGER_LIST", Severity::Warning)],
            "{name}"
        );
    }
}

/// Kn-dev spec p8/31 R13, R14: each refusal of `kn.interval-tree`'s `move`, at its pointer. The
/// structural ones are the corpus's too; those that need the fields are here and in its
/// `serverOnly` cases.
#[test]
fn interval_tree_move_is_checked() {
    let corpus: Value = serde_json::from_str(CORPUS).unwrap();
    let mut catalog = fixture(&corpus);
    let field = |name: &str, type_key: &str| CollectionField {
        name: name.to_owned(),
        type_key: type_key.to_owned(),
        stored: true,
        ..CollectionField::default()
    };
    let lookup = |name: &str, target: &str| CollectionField {
        references: Some(target.to_owned()),
        ..field(name, "LOOKUP")
    };
    catalog.collections.insert(
        "shifts".to_owned(),
        vec![
            field("startsAt", "DATETIME"),
            field("endsAt", "DATETIME"),
            field("day", "DATE"),
            CollectionField {
                stored: false,
                ..field("createdAt", "DATETIME")
            },
            field("title", "STRING"),
            field("state", "PICKLIST"),
            lookup("assignee", "people"),
            CollectionField {
                type_key: "MASTER_DETAIL".to_owned(),
                ..lookup("team", "teams")
            },
        ],
    );
    catalog
        .collections
        .insert("people".to_owned(), vec![field("name", "STRING")]);
    let query = |collection: &str, include: Value| {
        let mut source = json!({"kind": "query", "collection": collection, "select": [], "pageSize": 50});
        if !include.is_null() {
            source["include"] = include;
        }
        source
    };
    let run_with = |props: Value, include: Value, published: bool| {
        let definition = json!({"schemaVersion": 1, "state": {}, "actions": {},
            "sources": {"shifts": query("shifts", include), "people": query("people", Value::Null),
                "one": {"kind": "record", "collection": "shifts", "id": "x", "select": []}},
            "nodes": [{"kind": "component", "id": "t", "type": "kn.interval-tree", "componentVersion": "1.0.0",
                "props": props, "slots": {}, "events": {}}]});
        run(&definition, &catalog, published, Area::App, Limits::default())
            .diagnostics
            .into_iter()
            .map(|item| (item.code, item.pointer.replace("/nodes/0/props/", ""), item.severity))
            .collect::<Vec<_>>()
    };
    let errors = |props: Value| {
        run_with(props, Value::Null, true)
            .into_iter()
            .map(|(code, pointer, _)| (code, pointer))
            .collect::<Vec<_>>()
    };
    let props = |moving: Value| json!({"source": "shifts", "from": "2026-12-21T00:00:00Z", "to": "2026-12-28T00:00:00Z", "move": moving});
    let full = json!({"startField": "startsAt", "endField": "endsAt", "laneField": "assignee", "snapMinutes": 30,
        "lanes": {"source": "people", "label": "name"}});
    assert_eq!(errors(props(full.clone())), vec![]);
    for moving in [
        json!({"startField": "day"}),
        json!({"startField": "startsAt", "laneField": "state"}),
        json!({"startField": "startsAt", "laneField": "team"}),
    ] {
        assert_eq!(errors(props(moving.clone())), vec![], "{moving}");
    }
    let invalid = |pointer: &str| vec![("VIEW_PROP_INVALID", pointer.to_owned())];
    let unknown = |pointer: &str| vec![("VIEW_FIELD_UNKNOWN", pointer.to_owned())];
    for (moving, expected) in [
        (json!({"startField": "nope"}), unknown("move/startField")),
        (json!({"startField": "title"}), invalid("move/startField")),
        (json!({"startField": "createdAt"}), invalid("move/startField")),
        (
            json!({"startField": "startsAt", "endField": "nope"}),
            unknown("move/endField"),
        ),
        (
            json!({"startField": "startsAt", "endField": "day"}),
            invalid("move/endField"),
        ),
        (
            json!({"startField": "startsAt", "endField": "startsAt"}),
            invalid("move/endField"),
        ),
        (
            json!({"startField": "startsAt", "endField": "createdAt"}),
            invalid("move/endField"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "nope"}),
            unknown("move/laneField"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "title"}),
            invalid("move/laneField"),
        ),
        (
            json!({"startField": "startsAt", "lanes": {"source": "people"}}),
            invalid("move/lanes"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "state", "lanes": {"source": "people"}}),
            invalid("move/lanes"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "assignee", "lanes": {"source": "nope"}}),
            invalid("move/lanes/source"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "assignee", "lanes": {"source": "one"}}),
            invalid("move/lanes/source"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "assignee", "lanes": {"source": "shifts"}}),
            invalid("move/lanes/source"),
        ),
        (
            json!({"startField": "startsAt", "laneField": "assignee", "lanes": {"source": "people", "label": "nope"}}),
            unknown("move/lanes/label"),
        ),
        // The shape is the descriptor's schema.
        (
            json!({"startField": "startsAt", "snapMinutes": 0}),
            invalid("move/snapMinutes"),
        ),
        (
            json!({"startField": "startsAt", "snapMinutes": 1441}),
            invalid("move/snapMinutes"),
        ),
    ] {
        assert_eq!(errors(props(moving.clone())), expected, "{moving}");
    }
    // The axis and the source.
    let start = json!({"startField": "startsAt"});
    assert_eq!(
        errors(json!({"source": "shifts", "move": start})),
        [invalid("from"), invalid("to")].concat()
    );
    let mut record = props(start.clone());
    record["source"] = json!("one");
    assert_eq!(errors(record), invalid("source"));
    for name in ["start", "end", "duration", "group", "parent"] {
        let mut derived = props(start.clone());
        derived[name] = json!(["x"]);
        assert_eq!(errors(derived), invalid(name), "{name}");
    }
    // A full `include` has no room for the lane field, unless it already holds it.
    let five = json!(["a", "b", "c", "d", "e"]);
    let lanes = props(json!({"startField": "startsAt", "laneField": "assignee"}));
    let found = run_with(lanes.clone(), five, true);
    assert!(
        found
            .iter()
            .any(|(code, pointer, _)| *code == "VIEW_PROP_INVALID" && pointer == "move/laneField"),
        "{found:?}"
    );
    let found = run_with(lanes, json!(["a", "b", "c", "d", "assignee"]), true);
    assert!(
        !found.iter().any(|(_, pointer, _)| pointer == "move/laneField"),
        "{found:?}"
    );
    // An unknown field is a warning on a draft.
    let found = run_with(props(json!({"startField": "nope"})), Value::Null, false);
    assert_eq!(found[0].2, Severity::Warning);
    // Without `move` nothing here applies.
    assert_eq!(errors(json!({"source": "shifts", "start": ["startsAt"]})), vec![]);
}

/// `deals` → `accounts` → `users`, for paths (kn-dev spec p8/40 §2 C).
fn paths_fixture() -> Fixture {
    let mut catalog = record_fixture();
    catalog.collections.insert(
        "deals".to_owned(),
        vec![
            field("name", false, None),
            field("account", false, Some("accounts")),
            field("owner", false, Some("users")),
            field("related", false, None),
            CollectionField {
                value_type: Some(ValueType::Number),
                ..field("amount", false, None)
            },
        ],
    );
    catalog.collections.insert(
        "accounts".to_owned(),
        vec![
            field("region", false, None),
            field("owner", false, Some("users")),
            CollectionField {
                protected: true,
                ..field("taxId", false, None)
            },
            CollectionField {
                formula: true,
                ..field("score", false, None)
            },
        ],
    );
    catalog.collections.insert(
        "users".to_owned(),
        vec![
            field("name", false, None),
            field("manager", false, Some("users")),
            field("team", false, Some("teams")),
        ],
    );
    catalog
}

fn deal_page(body: Value) -> Value {
    page(node(
        "page",
        "kn.record-detail",
        json!({"collection": "deals", "id": {"$route": "id"}}),
        json!({"body": body}),
    ))
}

fn found(definition: &Value, catalog: &Fixture, published: bool) -> Vec<String> {
    run(definition, catalog, published, Area::App, Limits::default())
        .diagnostics
        .into_iter()
        .map(|item| {
            let inner: Vec<_> = item.formula.iter().map(|d| d.code.as_str()).collect();
            let inner = if inner.is_empty() {
                String::new()
            } else {
                format!(" {}", inner.join(","))
            };
            format!("{} {}{inner}", item.code, item.pointer)
        })
        .collect()
}

/// Kn-dev spec p8/40 R16, R23–R25: a header takes names, paths of two relationships and formulas;
/// a related record's values follow one more; each fault stands at its entry.
#[test]
fn value_objects_and_paths_are_checked() {
    let catalog = paths_fixture();
    let header = |entry: Value| {
        found(
            &deal_page(json!([node(
                "h",
                "kn.record-header",
                json!({"metaFields": [entry]}),
                json!({})
            )])),
            &catalog,
            true,
        )
    };
    let at = "/nodes/0/slots/body/0/props/metaFields/0";
    for entry in [
        json!("name"),
        json!("account"),
        json!("account.region"),
        json!("account.owner.name"),
        json!({"path": "account.owner.name", "label": "Account owner"}),
        json!({"formula": "UPPER(account.region) + name", "label": "Where"}),
        json!({"formula": "amount * 2", "label": "Double"}),
    ] {
        assert_eq!(header(entry.clone()), Vec::<String>::new(), "{entry}");
    }
    for (entry, expected) in [
        (json!("account.gone"), format!("VIEW_FIELD_UNKNOWN {at}")),
        (json!("gone.region"), format!("VIEW_FIELD_UNKNOWN {at}")),
        (json!("name.region"), format!("VIEW_PROP_INVALID {at}")),
        (json!("account.owner"), format!("VIEW_PROP_INVALID {at}")),
        (json!("account.owner.manager.name"), format!("VIEW_PROP_INVALID {at}")),
        (json!({"path": "account.gone"}), format!("VIEW_FIELD_UNKNOWN {at}/path")),
        (
            json!({"label": "x", "formula": "account.gone"}),
            format!("VIEW_FORMULA_INVALID {at}/formula UNKNOWN_FIELD"),
        ),
        (
            json!({"label": "x", "formula": "name.region"}),
            format!("VIEW_FORMULA_INVALID {at}/formula RELATED_REFERENCE"),
        ),
        (
            json!({"label": "x", "formula": "account.taxId"}),
            format!("VIEW_FORMULA_INVALID {at}/formula PROTECTED_FIELD"),
        ),
        (
            json!({"label": "x", "formula": "account.score"}),
            format!("VIEW_FORMULA_INVALID {at}/formula RELATED_FIELD"),
        ),
        (
            json!({"label": "x", "formula": "account.owner.manager.name"}),
            format!("VIEW_FORMULA_INVALID {at}/formula RELATED_LIMIT"),
        ),
    ] {
        assert_eq!(header(entry.clone()), [expected], "{entry}");
    }

    let peek = |entry: Value| {
        found(
            &deal_page(json!([node(
                "p",
                "kn.related-record",
                json!({"field": "account", "fields": [entry]}),
                json!({})
            )])),
            &catalog,
            true,
        )
    };
    let at = "/nodes/0/slots/body/0/props/fields/0";
    for entry in [
        json!("region"),
        json!("owner.name"),
        json!({"label": "x", "formula": "LEN(owner.name)"}),
    ] {
        assert_eq!(peek(entry.clone()), Vec::<String>::new(), "{entry}");
    }
    assert_eq!(peek(json!("owner.manager.name")), [format!("VIEW_PROP_INVALID {at}")]);
    assert_eq!(peek(json!("owner.gone")), [format!("VIEW_FIELD_UNKNOWN {at}")]);

    // R41: a page's condition reads related records, a form's reads none.
    let when = |kind: &str, props: Value| {
        let mut section = node("s", "kn.record-section", json!({}), json!({"children": []}));
        section["visibleWhen"] = json!("account.region == 'EMEA'");
        let slot = if kind == "kn.record-form" { "sections" } else { "body" };
        found(&page(node("d", kind, props, json!({slot: [section]}))), &catalog, true)
    };
    assert_eq!(
        when(
            "kn.record-detail",
            json!({"collection": "deals", "id": {"$route": "id"}})
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        when("kn.record-form", json!({"collection": "deals"})),
        ["VIEW_WHEN_INVALID /nodes/0/slots/sections/0/visibleWhen RELATED_UNAVAILABLE"]
    );
}

/// Kn-dev spec p8/40 R26: a page's blocks together name at most `query.include.max-paths`
/// relationship paths, prefixes counted, and the entry that passes it is refused.
#[test]
fn too_many_paths_are_refused() {
    let mut catalog = paths_fixture();
    catalog.path_limits.paths = 3;
    let blocks = |fields: Value| {
        found(
            &deal_page(json!([
                node(
                    "h",
                    "kn.record-header",
                    json!({"titleFields": ["account.owner.name", "account.region"]}),
                    json!({})
                ),
                node("p", "kn.record-header", json!({"metaFields": fields}), json!({})),
            ])),
            &catalog,
            true,
        )
    };
    // `account`, `account.owner`, `owner`.
    assert_eq!(blocks(json!(["owner.name"])), Vec::<String>::new());
    assert_eq!(
        blocks(json!(["owner.name", {"label": "x", "formula": "owner.manager.name"}, "account.region"])),
        ["VIEW_PROP_INVALID /nodes/0/slots/body/1/props/metaFields/1"]
    );
}

/// Kn-dev spec p8/40 R36: a list column follows one relationship. A path that no longer holds is
/// an error on a new view and a warning on one that is stored.
#[test]
fn list_paths_are_checked() {
    let catalog = paths_fixture();
    let check = |columns: Value, existing: bool| {
        let definition = page(node(
            "l",
            "kn.record-list",
            json!({"collection": "deals", "columns": columns}),
            json!({}),
        ));
        validate(&Input {
            definition: &definition,
            published: true,
            area: Area::App,
            catalog: &catalog,
            limits: Limits::default(),
            required_renderers: &[],
            existing,
            report_layout: false,
        })
        .diagnostics
        .into_iter()
        .map(|item| (item.severity, item.code, item.pointer))
        .collect::<Vec<_>>()
    };
    assert_eq!(check(json!(["name", "account.region", "account"]), false), []);
    let at = "/nodes/0/props/columns/1".to_owned();
    for (column, code) in [
        ("account.gone", "VIEW_FIELD_UNKNOWN"),
        ("name.region", "VIEW_PROP_INVALID"),
        ("account.owner", "VIEW_PROP_INVALID"),
        ("account.owner.name", "VIEW_PROP_INVALID"),
    ] {
        for (existing, severity) in [(false, Severity::Error), (true, Severity::Warning)] {
            assert_eq!(
                check(json!(["name", column]), existing),
                [(severity, code, at.clone())],
                "{column}"
            );
        }
    }
}

/// Kn-dev spec p11/07 R1, R2: a page names a report of the workspace and parameters it has, and no
/// report puts one on its own page.
#[test]
fn a_report_on_a_page_is_checked() {
    let mut catalog = paths_fixture();
    let descriptor = json!({
        "key": "kn.report", "version": "1.0.0", "category": "data", "placements": ["view"],
        "renderers": ["web"], "surface": "runtime", "slots": [], "events": [],
        "propsSchema": {"type": "object", "required": ["report"], "additionalProperties": false, "properties": {
            "report": {"type": "string", "minLength": 1, "maxLength": 100},
            "parameters": {"type": "object", "additionalProperties": {"x-kn-bindable": true}}
        }}
    });
    catalog
        .components
        .insert("kn.report".to_owned(), Descriptor::from_record(&descriptor).unwrap());
    let said = |props: Value, published: bool, own: bool| {
        let definition = page(node("r", "kn.report", props, json!({})));
        let report = run_layout(&definition, &catalog, published, Area::App, Limits::default(), &[], own);
        let found = report.diagnostics.into_iter();
        found
            .map(|item| format!("{:?} {} {}", item.severity, item.code, item.pointer))
            .collect::<Vec<_>>()
    };
    let none = Vec::<String>::new();
    assert_eq!(
        said(
            json!({"report": "revenue", "parameters": {"region": "north"}}),
            true,
            false
        ),
        none
    );
    let gone = "VIEW_SOURCE_UNRESOLVED /nodes/0/props/report";
    assert_eq!(
        said(json!({"report": "mine"}), false, false),
        [format!("Warning {gone}")]
    );
    assert_eq!(said(json!({"report": "mine"}), true, false), [format!("Error {gone}")]);
    assert_eq!(
        said(json!({"report": "revenue", "parameters": {"a/b": 1}}), false, false),
        ["Error VIEW_PROP_INVALID /nodes/0/props/parameters/a~1b"]
    );
    assert!(
        said(json!({"report": {"$route": "x"}}), true, false)
            .contains(&"Error VIEW_PROP_INVALID /nodes/0/props/report".to_owned())
    );
    assert_eq!(
        said(json!({"report": "revenue"}), true, true),
        ["Error VIEW_COMPONENT_PLACEMENT /nodes/0/type"]
    );
}
