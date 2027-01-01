#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::config::{self, ConfigTypes, PlatformRows};
use crate::hooks::Hooks;
use crate::store::Record;
use crate::testing::registry_with;

fn node(kind: &str, key: &str) -> NodeId {
    NodeId::new(kind, key)
}

fn edge(from: &NodeId, to: &NodeId, path: &str, required: bool, on_delete: OnDelete) -> Edge {
    Edge {
        from: from.clone(),
        to: to.clone(),
        platform: false,
        path: path.into(),
        on_delete,
        required,
        missing: false,
        by_key: true,
        replace_on_change: false,
    }
}

fn record(value: Value) -> Record {
    value.as_object().cloned().unwrap()
}

struct Definitions;

impl PlatformRows for Definitions {
    fn row(&self, resource: &str, key: &str) -> Option<Value> {
        (resource == "setting-definitions" && key == "ui.theme.default")
            .then(|| json!({"key": key, "schema": {"type": "string", "enum": ["light", "dark"]}}))
    }
}

const C1: &str = "0190a0b0-0000-7000-8000-0000000000c1";
const C2: &str = "0190a0b0-0000-7000-8000-0000000000c2";
const F1: &str = "0190a0b0-0000-7000-8000-0000000000f1";
const F2: &str = "0190a0b0-0000-7000-8000-0000000000f2";
const P1: &str = "0190a0b0-0000-7000-8000-0000000000a1";

fn id(n: u32) -> String {
    format!("0190a0b0-0000-7000-8000-{n:012x}")
}

/// One item of each Phase 1 type with each of its references.
fn phase1_rows() -> BTreeMap<String, Vec<Record>> {
    let mut rows: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut add = |kind: &str, value: Value| rows.entry(kind.to_owned()).or_default().push(record(value));
    add("collections", json!({"id": C1, "name": "accounts", "active": true}));
    add(
        "collections",
        json!({"id": C2, "name": "orders", "active": true, "displayFieldId": F2,
               "uniqueConstraints": [{"fields": ["account"]}]}),
    );
    add(
        "fields",
        json!({"id": F1, "collectionId": C1, "name": "name", "fieldType": "STRING", "active": true}),
    );
    add(
        "fields",
        json!({"id": F2, "collectionId": C2, "name": "account", "fieldType": "LOOKUP",
               "referenceCollectionId": C1, "referenceTarget": "accounts", "active": true}),
    );
    // Component routes now reference the catalog, just as redirects reference routes.
    add("components", json!({"id": id(9), "key": "shell.app-home"}));
    add("field-types", json!({"id": id(1), "key": "STRING"}));
    add("field-types", json!({"id": id(2), "key": "LOOKUP"}));
    add("profiles", json!({"id": P1, "name": "Standard User"}));
    add(
        "permissions",
        json!({"id": id(8), "name": "VIEW_SETUP", "displayName": "View Setup", "category": "Setup"}),
    );
    add(
        "profile-system-permissions",
        json!({"id": id(3), "profileId": P1, "permissionName": "VIEW_SETUP"}),
    );
    add(
        "setting-values",
        json!({"id": id(4), "scope": "tenant", "key": "ui.theme.default", "value": "dark"}),
    );
    add(
        "ui-setup-categories",
        json!({"id": id(5), "name": "data", "displayName": "Data", "group": "model"}),
    );
    add(
        "ui-routes",
        json!({"id": id(6), "name": "core.app.home", "path": "/home", "area": "app", "chrome": "app",
               "target": {"kind": "component", "ref": "shell.app-home"}, "setupCategory": "data"}),
    );
    add(
        "ui-routes",
        json!({"id": id(7), "name": "core.app.root", "path": "/", "area": "app", "chrome": "app",
               "target": {"kind": "redirect", "ref": "core.app.home"}}),
    );
    rows
}

fn summary(e: &Edge) -> String {
    format!(
        "{} {}{} -> {}{} {} {}{}",
        e.from,
        e.path,
        if e.required { " (required)" } else { "" },
        if e.platform { "platform " } else { "" },
        e.to,
        e.on_delete.as_str(),
        if e.by_key { "by key" } else { "by id" },
        if e.missing { " MISSING" } else { "" },
    )
}

/// R1: every Phase 1 reference is an edge, found by the walker: by id (translated to keys), by
/// key, inside JSON (`target.ref` of a redirect route) and to a platform row.
#[test]
fn edges_from_annotations() {
    let registry = Arc::new(registry_with(&[], Vec::new()));
    let types = ConfigTypes::new(registry);
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, phase1_rows(), &HashMap::new());
    let edges: Vec<String> = snapshot.graph.edges().iter().map(summary).collect();
    assert_eq!(
        edges,
        [
            "collections 'orders' /displayFieldId -> fields 'orders.account' restrict by id",
            "collections 'orders' /uniqueConstraints/0/fields/0 -> fields 'orders.account' restrict by key",
            "fields 'accounts.name' /collectionId (required) -> collections 'accounts' cascade by id",
            "fields 'accounts.name' /fieldType (required) -> field-types 'STRING' restrict by key",
            "fields 'orders.account' /collectionId (required) -> collections 'orders' cascade by id",
            "fields 'orders.account' /fieldType (required) -> field-types 'LOOKUP' restrict by key",
            "fields 'orders.account' /referenceCollectionId -> collections 'accounts' restrict by id",
            "profile-system-permissions 'Standard User:VIEW_SETUP' /permissionName (required) -> permissions 'VIEW_SETUP' restrict by key",
            "profile-system-permissions 'Standard User:VIEW_SETUP' /profileId (required) -> profiles 'Standard User' cascade by id",
            "setting-values 'tenant:ui.theme.default' /key (required) -> platform setting-definitions 'ui.theme.default' restrict by key",
            "ui-routes 'core.app.home' /setupCategory -> ui-setup-categories 'data' restrict by key",
            "ui-routes 'core.app.home' /target/ref (required) -> components 'shell.app-home' restrict by key",
            "ui-routes 'core.app.root' /target/ref (required) -> ui-routes 'core.app.home' restrict by key",
        ]
    );
    let form = &snapshot.items[&node("fields", "orders.account")].content;
    assert_eq!(
        form["collectionId"],
        json!("orders"),
        "F3: a by-id reference is its target's key"
    );
    assert_eq!(form["referenceCollectionId"], json!("accounts"));
    assert!(form.get("referenceTarget").is_none(), "F2: derived");
    assert!(form.get("id").is_none(), "F1");
    // A key that names nothing is missing; so is an undefined platform row.
    let mut rows = phase1_rows();
    rows.get_mut("setting-values").unwrap()[0].insert("key".into(), json!("nope"));
    rows.get_mut("ui-routes").unwrap()[0].insert("setupCategory".into(), json!("gone"));
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, rows, &HashMap::new());
    let missing: Vec<String> = snapshot
        .graph
        .edges()
        .iter()
        .filter(|e| e.missing)
        .map(|e| e.to.to_string())
        .collect();
    assert_eq!(missing, ["setting-definitions 'nope'", "ui-setup-categories 'gone'"]);
}

/// R4: the order is the smallest topological order, so one graph gives one list; a node comes
/// after everything it references.
#[test]
fn order_is_deterministic() {
    let (a, b, c, d) = (node("t", "a"), node("t", "b"), node("t", "c"), node("u", "a"));
    let edges = vec![
        edge(&a, &c, "/x", true, OnDelete::Restrict),
        edge(&b, &d, "/x", false, OnDelete::Restrict),
    ];
    let graph = Graph::new([d.clone(), c.clone(), b.clone(), a.clone()], edges.clone(), &|_| true);
    let order = graph.order();
    let at = |n: &NodeId| order.iter().position(|o| o == n).unwrap();
    assert!(at(&c) < at(&a) && at(&d) < at(&b));
    assert_eq!(order, [c.clone(), a.clone(), d.clone(), b.clone()]);
    // The same graph, built from another input order, answers the same.
    let mut reversed = edges;
    reversed.reverse();
    let again = Graph::new([a, b, c, d], reversed, &|_| true);
    assert_eq!(again.order(), order);
}

/// R4: an optional edge inside a cycle is deferred and the order breaks there; nodes of a cycle
/// of required edges, and what depends on them, end the order in `(type, key)` order.
#[test]
fn required_cycle_nodes_go_last() {
    let (a, b, c, z) = (node("t", "a"), node("t", "b"), node("t", "c"), node("t", "z"));
    let graph = Graph::new(
        [a.clone(), b.clone(), c.clone(), z.clone()],
        vec![
            edge(&a, &b, "/next", true, OnDelete::Restrict),
            edge(&b, &a, "/next", true, OnDelete::Restrict),
            edge(&c, &a, "/x", true, OnDelete::Restrict),
        ],
        &|_| true,
    );
    assert_eq!(graph.order(), [z.clone(), a.clone(), b.clone(), c.clone()]);
    assert_eq!(graph.cycles(), [vec![a.clone(), b.clone()]]);
    assert!(graph.deferred().is_empty());
    // An optional edge closing the same cycle is deferred instead.
    let graph = Graph::new(
        [a.clone(), b.clone(), z.clone()],
        vec![
            edge(&a, &b, "/next", true, OnDelete::Restrict),
            edge(&b, &a, "/back", false, OnDelete::Restrict),
        ],
        &|_| true,
    );
    assert_eq!(graph.order(), [b.clone(), a.clone(), z]);
    assert!(graph.cycles().is_empty());
    let deferred: Vec<&str> = graph.deferred().iter().map(|e| e.path.as_str()).collect();
    assert_eq!(deferred, ["/back"]);
    // A self-reference is a component of its own.
    let graph = Graph::new(
        [a.clone()],
        vec![edge(&a, &a, "/me", true, OnDelete::Restrict)],
        &|_| true,
    );
    assert_eq!(graph.cycles(), [vec![a.clone()]]);
    assert_eq!(graph.order(), [a]);
}

/// `within: "self"`: the target's key is the referencing item's key, the target type's
/// separator, then the value.
#[test]
fn within_self_target_key_is_the_referencing_key_plus_the_value() {
    let reference = crate::schema::Ref {
        target: "fields".into(),
        by_id: false,
        platform: false,
        on_delete: OnDelete::Restrict,
        within_self: true,
        within_attribute: None,
        within_member: None,
        credential_types: None,
    };
    let found = vec![
        Found {
            path: "/uniqueConstraints/0/fields/1".into(),
            annotation: Annotation::Ref {
                reference: reference.clone(),
                value: "code".into(),
                required: false,
                replace_on_change: false,
                scope: None,
            },
        },
        Found {
            path: "/uniqueConstraints/0/fields/0".into(),
            annotation: Annotation::Ref {
                reference,
                value: "name".into(),
                required: false,
                replace_on_change: false,
                scope: None,
            },
        },
        Found {
            path: "/other".into(),
            annotation: Annotation::Env,
        },
    ];
    let from = node("collections", "orders");
    let edges = edges_of(&from, &found, &|t| if t == "fields" { ".".into() } else { ":".into() });
    let targets: Vec<(String, String)> = edges.iter().map(|e| (e.path.clone(), e.to.key.clone())).collect();
    assert_eq!(
        targets,
        [
            ("/uniqueConstraints/0/fields/0".to_owned(), "orders.name".to_owned()),
            ("/uniqueConstraints/0/fields/1".to_owned(), "orders.code".to_owned()),
        ]
    );
}

/// R2: impact both ways, with a depth limit; G2's cascade set and restricting edges.
#[test]
fn impact_and_cascade() {
    let registry = Arc::new(registry_with(&[], Vec::new()));
    let types = ConfigTypes::new(registry);
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, phase1_rows(), &HashMap::new());
    let graph = &snapshot.graph;
    let accounts = node("collections", "accounts");
    let names = |v: Vec<(NodeId, usize)>| v.into_iter().map(|(n, d)| format!("{n}@{d}")).collect::<Vec<_>>();
    assert_eq!(
        names(graph.impact(&accounts, Direction::Dependants, None)),
        [
            "collections 'orders'@2",
            "fields 'accounts.name'@1",
            "fields 'orders.account'@1"
        ]
    );
    assert_eq!(
        names(graph.impact(&accounts, Direction::Dependants, Some(1))),
        ["fields 'accounts.name'@1", "fields 'orders.account'@1"]
    );
    assert_eq!(
        names(graph.impact(&node("fields", "orders.account"), Direction::Dependencies, None)),
        [
            "collections 'accounts'@1",
            "collections 'orders'@1",
            "field-types 'LOOKUP'@1"
        ]
    );
    let set = graph.cascade_set(&accounts);
    assert_eq!(
        set.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["collections 'accounts'", "fields 'accounts.name'"]
    );
    let restricting: Vec<String> = graph
        .restricting(&set)
        .iter()
        .map(|e| format!("{} {}", e.from, e.path))
        .collect();
    assert_eq!(restricting, ["fields 'orders.account' /referenceCollectionId"]);
}

/// Spec p2/08 D5, p2/41: a view's component nodes, at any slot depth, are its dependencies, so
/// "Used by" on a component lists the views that place it; text nodes and other types add none.
#[test]
fn a_view_depends_on_the_components_it_places() {
    let view = node("ui-views", "core.collections.new");
    let item = json!({
        "name": "core.collections.new",
        "definition": {"schemaVersion": 1, "nodes": [
            {"kind": "component", "id": "heading", "type": "kn.page-header", "slots": {}},
            {"kind": "text", "id": "note", "value": "kn.not-a-component"},
            {"kind": "component", "id": "wizard", "type": "kn.collection-wizard", "slots": {"steps": [
                {"kind": "component", "id": "basics", "type": "kn.collection-wizard-step", "slots": {"children/a": [
                    {"kind": "component", "id": "form", "type": "kn.collection-basics", "slots": {}}
                ]}}
            ]}}
        ]}
    });
    let edges = view_edges(&view, item.as_object().unwrap());
    let found: Vec<(String, String)> = edges.iter().map(|e| (e.path.clone(), e.to.key.clone())).collect();
    assert_eq!(
        found,
        [
            ("/definition/nodes/0/type".to_owned(), "kn.page-header".to_owned()),
            (
                "/definition/nodes/2/slots/steps/0/slots/children~1a/0/type".to_owned(),
                "kn.collection-basics".to_owned()
            ),
            (
                "/definition/nodes/2/slots/steps/0/type".to_owned(),
                "kn.collection-wizard-step".to_owned()
            ),
            ("/definition/nodes/2/type".to_owned(), "kn.collection-wizard".to_owned()),
        ]
    );
    assert!(edges.iter().all(|e| e.from == view
        && e.to.kind == "components"
        && e.on_delete == OnDelete::Restrict
        && !e.required
        && e.by_key));
    assert!(view_edges(&node("ui-routes", "core.collections.new"), item.as_object().unwrap()).is_empty());
}

/// Kn-dev spec p11/07 R2: a view's `kn.report` is an edge to its report at any depth, so the report
/// stays while the page names it.
#[test]
fn a_view_depends_on_the_reports_its_blocks_name() {
    let item = json!({"name": "tenant.home", "definition": {"schemaVersion": 1, "nodes": [
        {"kind": "component", "id": "a", "type": "kn.section", "slots": {"children": [
            {"kind": "component", "id": "b", "type": "kn.report", "props": {"report": "revenue"}, "slots": {}},
            {"kind": "component", "id": "c", "type": "kn.report", "props": {"report": {"$state": "x"}}, "slots": {}}
        ]}}
    ]}});
    let edges = view_edges(&node("ui-views", "tenant.home"), item.as_object().unwrap());
    let reports: Vec<&Edge> = edges.iter().filter(|edge| edge.to.kind == "reports").collect();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].to.key, "revenue");
    assert_eq!(reports[0].path, "/definition/nodes/0/slots/children/0/props/report");
    assert!(reports[0].by_key && reports[0].on_delete == OnDelete::Restrict);
}

/// Kn-dev spec p8/09 R18: a view's `metric` source is an edge to its metric beside a
/// `flow.launch`'s flow, so deleting the metric is `409 IN_USE`; other sources add none.
#[test]
fn a_view_depends_on_the_metrics_its_sources_name() {
    let view = node("ui-views", "tenant.dashboard");
    let item = json!({
        "name": "tenant.dashboard",
        "definition": {"schemaVersion": 1, "nodes": [],
            "sources": {
                "open/now": {"kind": "metric", "metric": "open-tickets", "compareTo": "previous"},
                "rows": {"kind": "aggregate", "collection": "tickets"},
                "bound": {"kind": "metric", "metric": {"$state": "name"}}
            },
            "actions": {"go": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch",
                "input": {"flow": "escalate"}}}
        }
    });
    let edges = view_edges(&view, item.as_object().unwrap());
    let found: Vec<(String, String, String)> = edges
        .iter()
        .map(|e| (e.path.clone(), e.to.kind.clone(), e.to.key.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (
                "/definition/actions/go/input/flow".to_owned(),
                "flows".to_owned(),
                "escalate".to_owned()
            ),
            (
                "/definition/sources/open~1now/metric".to_owned(),
                "metrics".to_owned(),
                "open-tickets".to_owned()
            ),
        ]
    );
    assert!(
        edges
            .iter()
            .all(|e| e.on_delete == OnDelete::Restrict && e.by_key && !e.required)
    );
}

/// Spec p3/02 C11: a flow that a subflow tool names cannot be deleted, and a flow depends on its
/// trigger type and on each tool its tasks name, at any depth of the definition.
#[test]
fn flow_named_by_a_tool_cannot_be_deleted() {
    let registry = Arc::new(registry_with(&[], Vec::new()));
    let types = ConfigTypes::new(registry);
    let mut rows: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut add = |kind: &str, value: Value| rows.entry(kind.to_owned()).or_default().push(record(value));
    add("trigger-types", json!({"id": id(1), "key": "manual"}));
    add(
        "flows",
        json!({"id": id(2), "name": "child", "trigger": {"type": "manual", "config": {}},
               "inputSchema": {"type": "object"},
               "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}}}),
    );
    add(
        "flows",
        json!({"id": id(3), "name": "parent", "trigger": {"type": "manual", "config": {}},
        "definition": {"startAt": "Fan", "states": {
            "Fan": {"type": "parallel", "end": true, "branches": [{"startAt": "Call", "states": {
                "Call": {"type": "task", "tool": "tenant.child", "end": true}
            }}]}
        }}}),
    );
    add(
        "flow-tools",
        json!({"id": id(4), "key": "tenant.child", "kind": "flow", "flow": "child"}),
    );
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, rows, &HashMap::new());
    let graph = &snapshot.graph;
    let dependencies: Vec<String> = graph
        .impact(&node("flows", "parent"), Direction::Dependencies, Some(1))
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    assert_eq!(dependencies, ["flow-tools 'tenant.child'", "trigger-types 'manual'"]);
    let child = node("flows", "child");
    let restricting: Vec<String> = graph
        .restricting(&graph.cascade_set(&child))
        .iter()
        .map(|e| format!("{} {}", e.from, e.path))
        .collect();
    assert_eq!(restricting, ["flow-tools 'tenant.child' /flow"]);
    let tool_paths: Vec<String> = graph
        .edges()
        .iter()
        .filter(|e| e.from == node("flows", "parent"))
        .map(|e| e.path.clone())
        .collect();
    assert!(tool_paths.contains(&"/definition/states/Fan/branches/0/states/Call/tool".to_owned()));
}

/// Spec p3/02 C3: a literal parameter that the tool's `inputSchema` marks `x-kn-ref` is a
/// reference of the flow, found through `x-kn-schema-from` at any depth of `parameters`; a query
/// in its place is not.
#[test]
fn literal_parameters_reference_what_the_tool_schema_names() {
    let registry = Arc::new(registry_with(&[], Vec::new()));
    let types = ConfigTypes::new(registry);
    let mut rows: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut add = |kind: &str, value: Value| rows.entry(kind.to_owned()).or_default().push(record(value));
    add("trigger-types", json!({"id": id(1), "key": "manual"}));
    add("permissions", json!({"id": id(2), "name": "APPROVE"}));
    add(
        "flow-tools",
        json!({"id": id(3), "key": "test.check", "kind": "core",
               "inputSchema": {"type": "object", "properties": {"rule": {"type": "object", "properties": {
                   "permission": {"type": "string",
                                  "x-kn-ref": {"type": "permissions", "by": "key", "onDelete": "restrict"}}
               }}}},
               "outputSchema": {"type": "object"}}),
    );
    let flow = |name: &str, parameters: Value, at: u32| {
        json!({"id": id(at), "name": name, "trigger": {"type": "manual", "config": {}},
        "definition": {"startAt": "T", "states": {
            "T": {"type": "task", "tool": "test.check", "parameters": parameters, "end": true}
        }}})
    };
    add("flows", flow("literal", json!({"rule": {"permission": "APPROVE"}}), 4));
    add(
        "flows",
        flow("query", json!({"rule": {"permission.$": "$.input.permission"}}), 5),
    );
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, rows, &HashMap::new());
    let graph = &snapshot.graph;
    let restricting: Vec<String> = graph
        .restricting(&graph.cascade_set(&node("permissions", "APPROVE")))
        .iter()
        .map(|e| format!("{} {}", e.from, e.path))
        .collect();
    assert_eq!(
        restricting,
        ["flows 'literal' /definition/states/T/parameters/rule/permission"]
    );
}

/// Kn-dev spec p8/09 R6: a metric's edges come from the `x-kn-ref` annotations alone: its
/// collection, `timeField`, each dimension, the base filter's field names (`propertyNames`) and
/// the field of each side of a ratio, with its side's filter; so deleting a field a ratio side
/// names is refused.
#[test]
fn metric_edges_from_x_kn_ref() {
    let registry = Arc::new(registry_with(&[], Vec::new()));
    let types = ConfigTypes::new(registry);
    let mut rows: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut add = |kind: &str, value: Value| rows.entry(kind.to_owned()).or_default().push(record(value));
    add("collections", json!({"id": C1, "name": "deals", "active": true}));
    for (n, name, kind) in [
        (11, "amount", "DECIMAL"),
        (12, "closedOn", "DATE"),
        (13, "region", "STRING"),
        (14, "stage", "STRING"),
        (15, "paid", "BOOLEAN"),
    ] {
        add(
            "fields",
            json!({"id": id(n), "collectionId": C1, "name": name, "fieldType": kind, "active": true}),
        );
    }
    add(
        "metrics",
        json!({"id": id(20), "name": "win-rate", "displayName": "Win rate", "collection": "deals",
               "measure": {"kind": "ratio",
                   "numerator": {"kind": "sum", "field": "amount", "filter": {"stage": {"eq": "won"}}},
                   "denominator": {"kind": "count", "filter": {"paid": {"eq": true}}}},
               "filter": {"region": {"neq": "test"}},
               "timeField": "closedOn",
               "dimensions": [{"field": "region"}],
               "goodDirection": "up", "defaultRange": "30d", "active": true}),
    );
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, rows, &HashMap::new());
    let edges: Vec<String> = snapshot
        .graph
        .edges()
        .iter()
        .filter(|e| e.from.kind == "metrics")
        .map(summary)
        .collect();
    assert_eq!(
        edges,
        [
            "metrics 'win-rate' /collection (required) -> collections 'deals' restrict by key",
            "metrics 'win-rate' /dimensions/0/field -> fields 'deals.region' restrict by key",
            "metrics 'win-rate' /filter/region -> fields 'deals.region' restrict by key",
            "metrics 'win-rate' /measure/denominator/filter/paid -> fields 'deals.paid' restrict by key",
            "metrics 'win-rate' /measure/numerator/field -> fields 'deals.amount' restrict by key",
            "metrics 'win-rate' /measure/numerator/filter/stage -> fields 'deals.stage' restrict by key",
            "metrics 'win-rate' /timeField -> fields 'deals.closedOn' restrict by key",
        ]
    );
    let graph = &snapshot.graph;
    for field in ["deals.amount", "deals.paid", "deals.closedOn"] {
        let restricting: Vec<String> = graph
            .restricting(&graph.cascade_set(&node("fields", field)))
            .iter()
            .map(|e| e.from.to_string())
            .collect();
        assert_eq!(restricting, ["metrics 'win-rate'"], "{field}");
    }
}

/// Kn-dev spec p2/27 §3: a rollup's child collection, relationship field and aggregated field are
/// edges, found by the walker from `rollup.v1`'s `x-kn-ref`s (the two fields `within` the
/// `childCollection` member). Each restricts its delete, and the order puts them before the
/// rollup though the rollup's key sorts first. The filter's field names are not edges: their
/// sibling is the condition, not `childCollection`, so the rollup's own guard keeps them.
#[test]
fn rollup_edges_from_x_kn_ref() {
    let registry = Arc::new(registry_with(&[], Vec::new()));
    let types = ConfigTypes::new(registry);
    let mut rows: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut add = |kind: &str, value: Value| rows.entry(kind.to_owned()).or_default().push(record(value));
    add("collections", json!({"id": C1, "name": "invoices", "active": true}));
    add("collections", json!({"id": C2, "name": "lines", "active": true}));
    add(
        "fields",
        json!({"id": id(11), "collectionId": C2, "name": "invoice", "fieldType": "MASTER_DETAIL",
               "referenceCollectionId": C1, "referenceTarget": "invoices", "active": true}),
    );
    add(
        "fields",
        json!({"id": id(12), "collectionId": C2, "name": "amount", "fieldType": "DECIMAL", "active": true}),
    );
    add(
        "fields",
        json!({"id": id(13), "collectionId": C2, "name": "status", "fieldType": "STRING", "active": true}),
    );
    add(
        "fields",
        json!({"id": id(10), "collectionId": C1, "name": "total", "fieldType": "ROLLUP_SUMMARY", "active": true,
               "rollup": {"childCollection": "lines", "relationshipField": "invoice", "function": "SUM",
                          "field": "amount", "filter": [{"field": "status", "op": "eq", "value": "open"}]}}),
    );
    let snapshot = config::build(&types, &Hooks::default(), &Definitions, rows, &HashMap::new());
    let graph = &snapshot.graph;
    let rollup = node("fields", "invoices.total");
    let edges: Vec<String> = graph
        .edges()
        .iter()
        .filter(|e| e.from == rollup && e.path.starts_with("/rollup"))
        .map(summary)
        .collect();
    assert_eq!(
        edges,
        [
            "fields 'invoices.total' /rollup/childCollection -> collections 'lines' restrict by key",
            "fields 'invoices.total' /rollup/field -> fields 'lines.amount' restrict by key",
            "fields 'invoices.total' /rollup/relationshipField -> fields 'lines.invoice' restrict by key",
        ]
    );
    for target in [
        node("collections", "lines"),
        node("fields", "lines.invoice"),
        node("fields", "lines.amount"),
    ] {
        // The child collection's cascade set holds its fields too: every edge restricts it.
        let restricting: std::collections::BTreeSet<String> = graph
            .restricting(&graph.cascade_set(&target))
            .iter()
            .map(|e| e.from.to_string())
            .collect();
        assert_eq!(
            restricting.into_iter().collect::<Vec<_>>(),
            ["fields 'invoices.total'"],
            "{target}"
        );
    }
    let order = graph.order();
    let at = |n: &NodeId| order.iter().position(|o| o == n).unwrap();
    for source in [
        node("collections", "lines"),
        node("fields", "lines.invoice"),
        node("fields", "lines.amount"),
    ] {
        assert!(at(&source) < at(&rollup), "{source} before the rollup: {order:?}");
    }
    // Deleting the parent takes the rollup with it (its own field, by cascade).
    assert!(graph.cascade_set(&node("collections", "invoices")).contains(&rollup));
}

/// Kn-dev spec p8/17 R1: embedding `view.v1` adds no `x-kn-ref`, so the references a `ui-views`
/// item may hold are those of its other members, and none sits under `definition` (a view's
/// edges are `view_edges`, read from the item).
#[test]
fn ui_views_references_unchanged() {
    let registry = registry_with(&[], Vec::new());
    let collection = registry.get("ui-views").unwrap();
    let schema = crate::schema::config_type_schema(collection, "core");
    let declared = crate::schema::declared_references(&schema);
    let attributes: std::collections::BTreeSet<&str> =
        declared.iter().map(|(attribute, _)| attribute.as_str()).collect();
    assert!(!attributes.contains("definition"), "{attributes:?}");
    assert!(!include_str!("../../../../schemas/ui/view.v1.schema.json").contains("x-kn-ref"));
}

/// Spec p2/31 R17: `applyAfter` puts a type after the types it names, without an edge, and gives
/// way where a reference needs the opposite order.
#[test]
fn a_type_comes_after_the_types_it_names() {
    let app = node("connected-apps", "portal");
    let flow = node("flows", "digest");
    let profile = node("profiles", "Visitor");
    let prompt = node("llm-prompts", "greet:1");
    let nodes = [&app, &flow, &profile, &prompt].map(Clone::clone);
    let after = BTreeMap::from([
        ("connected-apps".to_owned(), vec!["profiles".to_owned()]),
        ("flows".to_owned(), vec!["llm-prompts".to_owned()]),
    ]);
    let plain = Graph::new(nodes.clone(), [], &|_| true);
    assert_eq!(plain.order()[0], app);
    let ordered = plain.with_type_order(after.clone());
    assert_eq!(ordered.order(), [&prompt, &flow, &profile, &app].map(Clone::clone));
    assert!(ordered.edges().is_empty() && ordered.deferred().is_empty() && ordered.cycles().is_empty());
    assert_eq!(ordered.retain(&|_| true).order(), ordered.order());
    assert_eq!(ordered.without_edges(&|_| false).order(), ordered.order());

    // The prompt references the flow, so the flow goes first; the app still waits for its profile.
    let edges = [edge(&prompt, &flow, "/flow", true, OnDelete::Restrict)];
    let opposed = Graph::new(nodes, edges, &|_| true).with_type_order(after);
    assert_eq!(opposed.order(), [&profile, &app, &flow, &prompt].map(Clone::clone));
}
