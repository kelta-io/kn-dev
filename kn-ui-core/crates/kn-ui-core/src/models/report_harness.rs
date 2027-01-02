//! A saved report's page (kn-dev spec p11/02): one report with a date range, a choice and a
//! reference, a tile, a chart and a pivot of one dataset, on the compiled runtime catalog. Its
//! reads are answered by `METHOD path` on the shared `entry_harness::Page`.

use serde_json::{Value, json};

use crate::UiCore;
use crate::controller::Env;
use crate::format::FixtureLocale;
use crate::models::data_table::CellMemo;
use crate::models::entry_harness::{Page, Server};

const NOW: &str = "2026-03-31T12:00:00Z";
const COMPILED: &str =
    include_str!("../../../../../kn-sdk-web/packages/blocks/src/view-runtime/compiled.json");

/// The components' own English words.
const MESSAGES: &str =
    include_str!("../../../../../kn-sdk-web/packages/blocks/src/view-runtime/messages.json");

/// Runs `body` with an environment that has the real words.
pub(crate) fn with_env(body: impl FnOnce(&Env<'_>)) {
    let catalog = std::collections::BTreeMap::new();
    let manifest = manifest();
    let context = context();
    let cells = CellMemo::default();
    body(&Env {
        currencies: &[],
        read_only: false,
        compact: false,
        catalog: &catalog,
        manifest: &manifest,
        messages: None,
        now: NOW,
        time_zone: "Europe/Berlin",
        week_start: 1,
        slug: "acme",
        context: &context,
        locale: &FixtureLocale,
        cells: &cells,
    });
}

pub(crate) fn catalog() -> Value {
    serde_json::from_str(COMPILED).expect("the compiled catalog")
}

pub(crate) fn context() -> Value {
    json!({"capabilities": [], "locale": "x-fixture", "now": NOW, "renderer": "web",
        "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1})
}

pub(crate) fn manifest() -> Value {
    let route = |name: &str, path: &str, component: &str| {
        json!({"name": name, "area": "app", "path": path, "permissions": [],
            "target": {"kind": "component", "ref": component, "params": {
                "collection": {"$route": "collection"}, "id": {"$route": "id"}}}})
    };
    json!({
        "messages": serde_json::from_str::<Value>(MESSAGES).expect("the messages"),
        "routes": [
            route("core.app.report", "/app/reports/:id", "kn.report-page"),
            json!({"name": "core.app.report-draft", "area": "app", "path": "/app/report-drafts/:id",
                "permissions": [], "target": {"kind": "component", "ref": "kn.report-page",
                    "params": {"draft": {"$route": "id"}}}}),
            route("core.app.reports", "/app/reports", "x"),
            route("core.app.records", "/app/o/:collection", "kn.record-list"),
            route("core.app.record", "/app/o/:collection/:id", "kn.record-detail"),
        ],
        "settings": {},
        "principal": {"id": "u1", "permissions": {"objectPermissions": {}, "systemPermissions": {}}}
    })
}

fn node(id: &str, kind: &str, version: &str, props: Value) -> Value {
    json!({"id": id, "kind": "component", "type": kind, "componentVersion": version,
        "props": props, "slots": {}, "events": {}})
}

pub(crate) fn layout() -> Value {
    json!({"schemaVersion": 1, "state": {}, "actions": {},
    "sources": {"sales": {"kind": "report", "dataset": "sales"}},
    "nodes": [
        node("tile", "kn.stat", "1.0.0", json!({
            "label": "Amount",
            "value": {"$source": "sales", "path": ["total", "amount"]},
            "compare": {"$source": "sales", "path": ["total", "previous", "amount"]},
            "format": {"kind": "integer"}})),
        node("trend", "kn.chart", "1.0.0", json!({
            "title": "Amount by region", "source": "sales", "rows": ["rows"],
            "x": ["region", "value"], "xLabel": ["region", "label"],
            "measures": [{"value": ["amount"], "label": "Amount"}]})),
        node("cross", "kn.pivot", "1.0.0", json!({"source": "sales"})),
    ]})
}

pub(crate) fn parameters() -> Value {
    json!([
        {"key": "period", "type": "dateRange", "label": "Period", "required": true,
            "multiple": false, "default": {"preset": "this-month"}},
        {"key": "stage", "type": "choice", "label": "Stage", "required": false, "multiple": false,
            "options": [{"value": "open", "label": "Open"}, {"value": "won", "label": "Won"}],
            "default": null},
        {"key": "above", "type": "number", "label": "Above", "required": false,
            "multiple": false, "default": null},
    ])
}

pub(crate) fn resource(actions: &[&str]) -> Value {
    json!({"data": {"type": "reports", "id": "rpt1", "attributes": {
        "name": "sales", "displayName": "Sales by region", "description": "Every open deal.",
        "ownerId": "u1", "visibility": "private", "ownerName": "Ada", "definition": {"schemaVersion": 1},
        "page": {"title": "Sales by region", "parameters": parameters(),
            "datasets": [{"key": "sales", "title": "Sales", "kind": "groups", "status": "ok",
                "source": "deals", "drill": true}],
            "layout": layout(), "actions": actions}},
        "relationships": {"folder": {"data": null}}}})
}

pub(crate) const ALL: &[&str] = &[
    "edit", "rename", "move", "share", "publish", "copy", "delete",
];

fn key(value: &str) -> Value {
    json!({"value": value})
}

/// `sales`: regions and cities down, two stages across, one amount with what it was.
pub(crate) fn dataset() -> Value {
    let cell = |value: i64, previous: i64| json!([{"value": value, "previous": previous}]);
    json!({"key": "sales", "title": "Sales", "kind": "groups", "status": "ok",
        "rowKeys": [{"key": "region", "label": "Region", "type": "text"},
            {"key": "city", "label": "City", "type": "text"}],
        "columnKeys": [{"key": "stage", "label": "Stage", "type": "text"}],
        "values": [{"key": "amount", "label": "Amount", "type": "number",
            "format": {"kind": "integer"}}],
        "rows": [
            {"kind": "group", "keys": [key("North"), key("Kiel")]},
            {"kind": "group", "keys": [key("North"), key("Bremen")]},
            {"kind": "subtotal", "keys": [key("North")]},
            {"kind": "group", "keys": [key("South"), key("Ulm")]},
            {"kind": "subtotal", "keys": [key("South")]},
            {"kind": "total", "keys": []}],
        "columns": [{"kind": "group", "keys": [{"value": "open", "label": "Open"}]},
            {"kind": "group", "keys": [{"value": "won", "label": "Won"}]},
            {"kind": "total", "keys": []}],
        "cells": [
            [cell(10, 8), cell(5, 5), cell(15, 13)],
            [cell(20, 25), null, cell(20, 25)],
            [cell(30, 33), cell(5, 5), cell(35, 38)],
            [cell(40, 0), cell(1, 2), cell(41, 2)],
            [cell(40, 0), cell(1, 2), cell(41, 2)],
            [cell(70, 33), cell(6, 7), cell(76, 40)]],
        "hidden": {"rows": 0, "columns": 1, "values": 0}, "notes": ["COMPARISON_LEFT_OUT"]})
}

/// [`dataset`] with a second value, twice the first.
pub(crate) fn two_values() -> Value {
    let mut out = dataset();
    let count = json!({"key": "count", "label": "Number of records", "type": "number",
        "format": {"kind": "integer"}});
    out["values"].as_array_mut().expect("values").push(count);
    for row in out["cells"].as_array_mut().expect("rows") {
        for cell in row.as_array_mut().expect("cells") {
            if let Some(values) = cell.as_array_mut() {
                let twice = values[0]["value"].as_i64().expect("a figure") * 2;
                values.push(json!({"value": twice}));
            }
        }
    }
    out
}

pub(crate) fn result(datasets: Vec<Value>) -> Value {
    json!({"ranAt": NOW, "timeZone": "Europe/Berlin",
        "parameters": {"period": {"preset": "this-month"}, "stage": null, "above": null},
        "datasets": datasets})
}

/// The answer of a live run.
pub(crate) fn ran(datasets: Vec<Value>) -> (u16, Value) {
    (
        201,
        json!({"data": {"type": "report-runs", "id": "run1",
            "attributes": {"mode": "live", "status": "completed"},
            "relationships": {"result": {"data": {"type": "report-results", "id": "run1"}}}},
            "included": [{"type": "report-results", "id": "run1", "attributes": result(datasets)}]}),
    )
}

/// [`server`] with `report-options` that say nothing but whether their Home draws reports.
pub(crate) fn with_home(actions: &[&str], home: bool) -> Server {
    let options = json!({"data": {"type": "report-options", "id": "mine",
        "attributes": {"ask": false, "summaries": false, "home": home}}});
    let mut out = server(actions);
    out.insert("GET /api/report-options".to_owned(), (200, options));
    out
}

pub(crate) fn server(actions: &[&str]) -> Server {
    Server::from([
        ("GET /api/reports/rpt1".to_owned(), (200, resource(actions))),
        (
            "GET /api/report-runs".to_owned(),
            (200, json!({"data": []})),
        ),
        ("POST /api/report-runs".to_owned(), ran(vec![dataset()])),
    ])
}

pub(crate) fn open(server: Server, query: Value, size: &str) -> Page {
    open_as(
        server,
        json!({"kind": "open", "sizeClass": size,
            "target": {"reportPage": {"id": "rpt1"}, "query": query}}),
    )
}

/// Opens what `input` names.
pub(crate) fn open_as(server: Server, input: Value) -> Page {
    open_in(server, input, manifest(), context())
}

/// [`open_as`] as kn-core opens a page for paper (kn-dev spec p11/05 R3).
pub(crate) fn open_paper(server: Server, input: Value) -> Page {
    let mut context = context();
    context["paper"] = json!(true);
    open_in(server, input, manifest(), context)
}

/// [`open_as`] where the host can draw the report builder and the reader makes reports (kn-dev
/// spec p11/04 R1).
pub(crate) fn open_building(server: Server, input: Value) -> Page {
    let (mut manifest, mut context) = (manifest(), context());
    context["capabilities"] = json!(["report-builder"]);
    manifest["principal"]["permissions"]["systemPermissions"]["CREATE_REPORTS"] = json!(true);
    if let Some(routes) = manifest["routes"].as_array_mut() {
        for (name, path) in [
            ("core.app.report-new", "/app/reports/new"),
            ("core.app.report-edit", "/app/reports/:id/edit"),
        ] {
            routes.push(
                json!({"name": name, "area": "app", "path": path, "permissions": ["CREATE_REPORTS"],
                "target": {"kind": "view", "ref": "core.reports.edit"}}),
            );
        }
    }
    open_in(server, input, manifest, context)
}

/// The saved report's page with `query` on a host that offers `capabilities`, for a reader who
/// holds `permissions` (kn-dev spec p11/05 R27).
pub(crate) fn open_saving(
    server: Server,
    query: Value,
    capabilities: &[&str],
    permissions: &[&str],
) -> Page {
    let (manifest, context) = saving(capabilities, permissions);
    let input = json!({"kind": "open", "sizeClass": "regular",
        "target": {"reportPage": {"id": "rpt1"}, "query": query}});
    open_in(server, input, manifest, context)
}

/// The saved report's page where the host can draw the schedule page (kn-dev spec p11/06 R27).
pub(crate) fn open_scheduling(server: Server, query: Value) -> Page {
    let (mut manifest, context) = saving(&["report-schedules"], &[]);
    if let Some(routes) = manifest["routes"].as_array_mut() {
        routes.push(json!({"name": "core.app.report-schedule", "area": "app",
            "path": "/app/reports/:id/schedule", "permissions": [],
            "target": {"kind": "view", "ref": "core.reports.schedule"}}));
    }
    let input = json!({"kind": "open", "sizeClass": "regular",
        "target": {"reportPage": {"id": "rpt1"}, "query": query}});
    open_in(server, input, manifest, context)
}

/// The manifest and the context of [`open_saving`].
pub(crate) fn saving(capabilities: &[&str], permissions: &[&str]) -> (Value, Value) {
    let (mut manifest, mut context) = (manifest(), context());
    context["capabilities"] = json!(capabilities);
    for permission in permissions {
        manifest["principal"]["permissions"]["systemPermissions"][*permission] = json!(true);
    }
    (manifest, context)
}

fn open_in(server: Server, input: Value, manifest: Value, context: Value) -> Page {
    let mut page = Page {
        core: UiCore::new(&catalog(), manifest, context),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(input);
    page
}

/// Lets the timer whose delay is `ms` fire.
pub(crate) fn fire(page: &mut Page, ms: u64) -> Vec<Value> {
    let id = page
        .effects
        .iter()
        .rev()
        .find(|effect| effect["kind"] == "timer" && effect["afterMs"] == ms)
        .unwrap_or_else(|| panic!("no timer of {ms} ms"))["id"]
        .clone();
    page.send(json!({"kind": "answer", "id": id, "result": {"fired": true}}))
}
