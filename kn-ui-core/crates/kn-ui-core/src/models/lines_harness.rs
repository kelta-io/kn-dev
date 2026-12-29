//! A create page of orders with their lines (kn-dev spec p8/32), opened as the component target
//! of `kn.record-form`, on the shared `entry_harness::Page`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server, list};

const NOW: &str = "2026-03-31T12:00:00Z";

/// Each block's props, of any type.
fn props(key: &str) -> Value {
    let names: &[&str] = match key {
        "kn.record-form" => &["collection", "id", "routes", "summaryFields"],
        "kn.alert" => &["title", "tone"],
        "kn.related-list" => &[
            "collection",
            "field",
            "columns",
            "title",
            "edit",
            "create",
            "delete",
            "orderField",
            "parentField",
            "maxDepth",
            "totals",
            "totalsOf",
            "minRows",
        ],
        "kn.wizard-step" => &["title", "key"],
        "kn.record-section" => &["title", "collapsed"],
        "kn.record-control" => &["field"],
        _ => &[],
    };
    names
        .iter()
        .map(|name| ((*name).to_owned(), json!({})))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn entry(key: &str, slots: &[&str]) -> Value {
    let slots: Vec<Value> = slots
        .iter()
        .map(|name| json!({"name": name, "multiple": true}))
        .collect();
    json!({"key": key, "version": "1.0.0", "bundle": null, "surface": "runtime",
        "renderers": ["web", "apple"], "slots": slots,
        "events": if key == "kn.wizard" { json!(["submit", "done"]) } else { json!([]) },
        "a11y": {"pattern": "none"},
        "props": {"type": "object", "additionalProperties": true, "properties": props(key)}})
}

pub(crate) fn catalog() -> Value {
    json!([
        entry("kn.record-form", &["sections", "lines", "rail"]),
        entry("kn.alert", &[]),
        entry("kn.related-list", &[]),
        entry("kn.wizard", &["steps"]),
        entry("kn.wizard-step", &["children"]),
    ])
}

/// The caller may create orders and, unless `lines` is false, their lines.
pub(crate) fn manifest(lines: bool) -> Value {
    json!({
        "messages": {
            "blocks.check.required": "{field} is required.",
            "blocks.form.lines.minRows": "{title}: add at least {count}",
            "blocks.form.lines.notAllowed": "You may not add the required {title}",
            "blocks.form.lines.limit": "At most {count} lines",
            "blocks.form.lines.notChecked": "Not checked",
            "blocks.form.lines.savedEarlier": "An earlier save went through",
            "blocks.form.summary.title": "Summary",
            "blocks.form.summary.onSave": "Set when saved",
            "blocks.detail.rail": "Related information",
            "blocks.related.count": "{count} rows"
        },
        "routes": [
            {"name": "records.detail", "area": "app", "path": "/r/:collection/:id", "permissions": [],
                "target": {"kind": "component", "ref": "kn.record-detail"}},
            {"name": "records.list", "area": "app", "path": "/r/:collection", "permissions": [],
                "target": {"kind": "component", "ref": "kn.record-list"}}
        ],
        "settings": {},
        "principal": {"id": "u1", "permissions": {"objectPermissions": {
            "orders": {"canRead": true, "canCreate": true},
            "lines": {"canRead": true, "canCreate": lines}
        }, "systemPermissions": {}}}
    })
}

pub(crate) fn edit() -> Value {
    json!({"create": true, "delete": true, "orderField": "position", "parentField": "parent",
        "minRows": 1, "totals": [{"measure": "sum", "field": "qty"}, {"measure": "count"}]})
}

pub(crate) fn orders(edit: &Value) -> Value {
    json!({"data": {"type": "collection-definitions", "id": "orders", "attributes": {
        "name": "orders", "displayName": "Orders", "displayField": "number",
        "fields": [{"name": "number", "type": "STRING", "required": true}],
        "relatedLists": [{"collection": "lines", "field": "order", "displayName": "Lines",
            "columns": ["product", "qty"], "onCreate": true, "edit": edit}]},
        "relationships": {"collection": {"data": {"type": "collections", "id": "c1"}}}}})
}

fn lines() -> Value {
    json!({"data": {"type": "collection-definitions", "id": "lines", "attributes": {
        "name": "lines", "displayName": "Lines", "displayField": "product",
        "fields": [
            {"name": "order", "type": "LOOKUP", "reference": {"target": "orders"}, "required": true},
            {"name": "parent", "type": "LOOKUP", "reference": {"target": "lines"}},
            {"name": "product", "type": "STRING", "required": true},
            {"name": "qty", "type": "INTEGER", "default": 1},
            {"name": "position", "type": "INTEGER"}
        ],
        "formulaTimeZone": "Europe/Berlin",
        "validationRules": [
            {"name": "positive", "evaluateOn": "CREATE_AND_UPDATE",
                "errorConditionFormula": "qty <= 0", "errorMessage": "Quantity must be positive",
                "severity": "ERROR"}
        ]},
        "relationships": {"collection": {"data": {"type": "collections", "id": "c2"}}}}})
}

pub(crate) fn server(edit: &Value) -> Server {
    BTreeMap::from([
        (
            "GET /api/collection-definitions/orders".to_owned(),
            (200, orders(edit)),
        ),
        (
            "GET /api/collection-definitions/lines".to_owned(),
            (200, lines()),
        ),
        (
            "GET /api/field-types".to_owned(),
            list(
                [
                    ("STRING", "text", "text"),
                    ("INTEGER", "number", "integer"),
                    ("LOOKUP", "reference", "uuid"),
                ]
                .iter()
                .map(|(key, renderer, storage)| {
                    json!({"type": "field-types", "id": key, "attributes":
                        {"key": key, "renderer": renderer, "storageType": storage, "companions": []}})
                })
                .collect(),
                None,
            ),
        ),
    ])
}

fn context() -> Value {
    json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1})
}

fn page(server: Server, manifest: Value) -> Page {
    Page {
        core: UiCore::new(&catalog(), manifest, context()),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    }
}

pub(crate) fn open_props(
    server: Server,
    manifest: Value,
    props: Value,
    read_only: bool,
    preview: bool,
) -> Page {
    let mut page = page(server, manifest);
    page.send(
        json!({"kind": "open", "sizeClass": "regular", "readOnly": read_only,
        "preview": preview,
        "target": {"component": {"key": "kn.record-form", "props": props}, "params": {}}}),
    );
    page
}

pub(crate) fn form_props() -> Value {
    json!({"collection": "orders",
        "routes": {"detail": "records.detail", "list": "records.list"}})
}

/// The create page with the default `edit`.
pub(crate) fn open(edit: &Value) -> Page {
    open_props(server(edit), manifest(true), form_props(), false, false)
}

/// The grid's model.
pub(crate) fn grid(page: &Page) -> Value {
    page.model("kn.related-list")
}

pub(crate) fn form(page: &Page) -> Value {
    page.model("kn.record-form")
}

pub(crate) fn line_event(page: &mut Page, name: &str, payload: Value) -> Vec<Value> {
    page.event("kn.related-list", name, payload)
}

/// Adds a line under `under` and fills its product and quantity; the new row's key.
pub(crate) fn add_line(page: &mut Page, under: Option<&str>, product: &str, qty: &str) -> String {
    let payload = under.map_or_else(|| json!({}), |under| json!({"under": under}));
    line_event(page, "addRow", payload);
    let rows = grid(page)["rows"].clone();
    let key = rows
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["editing"].is_object())
        .and_then(|row| row["key"].as_str())
        .expect("an open row")
        .to_owned();
    for (field, value) in [("product", product), ("qty", qty)] {
        line_event(
            page,
            "cellChange",
            json!({"key": key, "field": field, "value": value}),
        );
    }
    line_event(page, "saveRow", json!({"key": key}));
    key
}

pub(crate) fn number(page: &mut Page, value: &str) {
    page.event(
        "kn.record-form",
        "change",
        json!({"field": "number", "value": value}),
    );
}

pub(crate) fn submit(page: &mut Page) -> Vec<Value> {
    page.event("kn.record-form", "submit", json!({}))
}

/// The same form as a wizard's: the number and the lines on the first step, a second step that
/// submits the form.
pub(crate) fn open_wizard(edit: &Value) -> Page {
    let node = |id: &str, kind: &str, props: Value, slots: Value| {
        json!({"id": id, "kind": "component", "type": kind, "componentVersion": "1.0.0",
            "props": props, "slots": slots, "events": {}})
    };
    let mut list = edit.clone();
    for (name, value) in [
        ("collection", json!("lines")),
        ("field", json!("order")),
        ("columns", json!(["product", "qty"])),
    ] {
        list[name] = value;
    }
    let mut wizard = node(
        "wiz",
        "kn.wizard",
        json!({}),
        json!({"steps": [
            node("s1", "kn.wizard-step", json!({"key": "lines", "title": "Lines"}),
                json!({"children": [node("list", "kn.related-list", list, json!({}))]})),
            node("s2", "kn.wizard-step", json!({"key": "done", "title": "Done"}),
                json!({"children": []}))
        ]}),
    );
    wizard["events"] = json!({"submit": ["save"]});
    let form = node(
        "form",
        "kn.record-form",
        form_props(),
        json!({"sections": [wizard]}),
    );
    let mut page = page(server(edit), manifest(true));
    page.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"definition": {"schemaVersion": 1, "nodes": [form], "sources": {}, "state": {},
            "actions": {"save": {"kind": "submitForm", "nodeId": "form"}}},
            "name": "orders.new", "area": "app"}}));
    page
}

/// The form with its number in a section inside another, and an empty-handed neighbour, all
/// collapsed: by the view, or by the user's stored `ui.layout.collapsed`. With `wizard` they are
/// the first of two steps.
pub(crate) fn open_sections(stored: bool, wizard: bool) -> Page {
    let node = |id: &str, kind: &str, props: Value, children: Value| {
        json!({"id": id, "kind": "component", "type": kind, "componentVersion": "1.0.0",
            "props": props, "slots": {"children": children}, "events": {}})
    };
    let section = |id: &str, children: Value| {
        let props = if stored {
            json!({"title": id})
        } else {
            json!({"title": id, "collapsed": true})
        };
        node(id, "kn.record-section", props, children)
    };
    let mut control = node(
        "number",
        "kn.record-control",
        json!({"field": "number"}),
        json!([]),
    );
    control["slots"] = json!({});
    let mut sections = json!([
        section("outer", json!([section("inner", json!([control]))])),
        section("other", json!([])),
    ]);
    if wizard {
        let step = |id: &str, children: Value| {
            let props = json!({"key": id, "title": id});
            node(id, "kn.wizard-step", props, children)
        };
        let mut wizard = node("wiz", "kn.wizard", json!({}), json!([]));
        wizard["slots"] = json!({"steps": [step("s1", sections), step("s2", json!([]))]});
        wizard["events"] = json!({"submit": ["save"]});
        sections = json!([wizard]);
    }
    let mut form = node("form", "kn.record-form", form_props(), json!([]));
    form["slots"] = json!({"sections": sections});
    let mut manifest = manifest(true);
    if stored {
        manifest["settings"]["ui.layout.collapsed"] =
            json!({"orders.new/outer": true, "orders.new/inner": true, "orders.new/other": true});
    }
    let mut catalog = catalog();
    catalog.as_array_mut().expect("catalog").extend([
        entry("kn.record-section", &["children"]),
        entry("kn.record-control", &[]),
    ]);
    let mut edit = edit();
    edit.as_object_mut().expect("edit").remove("minRows");
    let mut page = page(server(&edit), manifest.clone());
    page.core = UiCore::new(&catalog, manifest, context());
    page.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"definition": {"schemaVersion": 1, "nodes": [form], "sources": {}, "state": {},
            "actions": {"save": {"kind": "submitForm", "nodeId": "form"}}}, "name": "orders.new", "area": "app"}}));
    page
}

/// Whether each of `open_sections`' sections is collapsed: outer, inner, other.
pub(crate) fn collapsed(page: &Page) -> Vec<bool> {
    fn walk(node: &Value, out: &mut Vec<bool>) {
        if node["key"] == "kn.record-section" {
            out.push(node["model"]["collapsed"] == true);
        }
        for child in node["slots"]
            .as_object()
            .into_iter()
            .flat_map(|slots| slots.values())
            .filter_map(Value::as_array)
            .flatten()
        {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(
        &page.core.tree("s1").expect("the session")["root"],
        &mut out,
    );
    out
}

/// The caller may not read an order's `secret`.
fn summary_manifest() -> Value {
    let mut manifest = manifest(true);
    manifest["principal"]["permissions"]["fieldPermissions"] =
        json!({"orders": {"secret": "HIDDEN"}});
    manifest
}

/// A form with a summary, an alert in its rail and one grid (kn-dev spec p8/36 R42–R44).
pub(crate) fn open_summary() -> Page {
    let mut server = server(&edit());
    let schema = &mut server
        .get_mut("GET /api/collection-definitions/orders")
        .expect("orders")
        .1["data"]["attributes"];
    schema["fields"] = json!([
        {"name": "number", "type": "STRING", "displayName": "Number", "required": true},
        {"name": "discount", "type": "INTEGER", "displayName": "Discount"},
        {"name": "net", "type": "INTEGER", "displayName": "Net", "computed": true,
            "readOnly": true},
        {"name": "secret", "type": "STRING", "displayName": "Secret"}
    ]);
    let mut form = json!({"id": "form", "kind": "component", "type": "kn.record-form",
    "componentVersion": "1.0.0", "props": form_props(), "events": {}, "slots": {
        "rail": [{"id": "alert", "kind": "component", "type": "kn.alert",
            "componentVersion": "1.0.0", "props": {"title": "Needs a second look",
            "tone": "warning"}, "slots": {}, "events": {}, "visibleWhen": "discount > 10"}],
        "lines": [{"id": "list", "kind": "component", "type": "kn.related-list",
            "componentVersion": "1.0.0", "slots": {}, "events": {}, "props": {
            "collection": "lines", "field": "order", "title": "Lines",
            "columns": ["product", "qty"]}}]
    }});
    form["props"]["summaryFields"] = json!(["number", "discount", "net", "secret"]);
    let grid = edit();
    for (name, value) in grid.as_object().expect("edit") {
        form["slots"]["lines"][0]["props"][name] = value.clone();
    }
    let mut page = page(server, summary_manifest());
    page.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"definition": {"schemaVersion": 1, "nodes": [form], "sources": {}, "state": {},
            "actions": {}}, "name": "orders.new", "area": "app"}}));
    page
}

/// R43, R44: live values, the server's own field, the grid's totals; a field the caller may not
/// read is left out; the rail's alert follows a live value.
#[test]
fn summary_follows_the_form() {
    let mut page = open_summary();
    let card = |page: &Page| form(page)["summaryCard"].clone();
    let labels: Vec<Value> = card(&page)["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|field| field["label"].clone())
        .collect();
    assert_eq!(labels, ["Number", "Discount", "Net"]);
    assert_eq!(card(&page)["fields"][2]["value"]["text"], "Set when saved");
    assert_ne!(form(&page)["rail"], json!(true));
    number(&mut page, "A-1");
    page.event(
        "kn.record-form",
        "change",
        json!({"field": "discount", "value": "12"}),
    );
    add_line(&mut page, None, "Bolt", "2");
    add_line(&mut page, None, "Nut", "3");
    let shown = card(&page);
    assert_eq!(shown["fields"][0]["value"]["text"], "A-1");
    assert!(
        shown["fields"][1]["value"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("12"))
    );
    assert_eq!(shown["totals"][0]["title"], "Lines");
    assert_eq!(shown["totals"][0]["count"], "2 rows");
    assert_eq!(form(&page)["rail"], json!(true));
}

/// `KN_WRITE_LINES_FIXTURES=1` writes the inputs of `render/models/kn.record-form.lines*.json`
/// from these runs; `KN_WRITE_CORE_FIXTURES=1 KN_FIXTURE=record-form.lines` then records what
/// the core does.
#[test]
fn write_fixtures() {
    if std::env::var("KN_WRITE_LINES_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut optional = edit();
    optional.as_object_mut().expect("edit").remove("minRows");

    let mut page = open_summary();
    number(&mut page, "A-1");
    page.event(
        "kn.record-form",
        "change",
        json!({"field": "discount", "value": "12"}),
    );
    add_line(&mut page, None, "Bolt", "2");
    page.event(
        "kn.record-form",
        "change",
        json!({"field": "discount", "value": "5"}),
    );
    write(
        "summary",
        "A form's side column (kn-dev spec p8/36 R42-R44): the summary fields with their live values, a server-only one as set when saved, then the draft grid's totals; an alert in the rail follows a live value.",
        &page,
    );

    let mut page = open(&edit());
    number(&mut page, "A-1");
    submit(&mut page);
    let first = add_line(&mut page, None, "Bolt", "2");
    let second = add_line(&mut page, None, "Nut", "0");
    add_line(&mut page, Some(&first), "Washer", "4");
    line_event(&mut page, "moveUp", json!({"key": second}));
    line_event(&mut page, "addRow", json!({}));
    submit(&mut page);
    line_event(&mut page, "delete", json!({"key": first}));
    write(
        "lines",
        "A create form with a draft grid (kn-dev spec p8/32 R5-R10): the grid reads definitions only; minRows holds the save back; rows are added, nested, moved and deleted with no write; a blank row is left alone; totals are over the rows typed in; a line's rule shows at its cell before any request.",
        &page,
    );

    let mut page = open(&optional);
    number(&mut page, "A-1");
    let effects = submit(&mut page);
    let post = crate::models::entry_harness::http(&effects, "POST")[0].clone();
    page.answer(
        &post["id"].clone(),
        422,
        json!({"errors": [{"status": "422",
        "code": "VALIDATION_FAILED", "detail": "Taken",
        "source": {"pointer": "/data/attributes/number"}}]}),
    );
    let first = add_line(&mut page, None, "Bolt", "2");
    add_line(&mut page, Some(&first), "Washer", "4");
    let effects = submit(&mut page);
    let post = crate::models::entry_harness::http(&effects, "POST")[0].clone();
    let warned = json!([{"rule": "w", "message": "Check this"}]);
    page.answer(
        &post["id"].clone(),
        200,
        json!({"atomic:results": [
            {"data": {"type": "orders", "id": "o1"}},
            {"data": {"type": "lines", "id": "l1"}, "meta": {"validationWarnings": warned}},
            {"data": {"type": "lines", "id": "l2"}, "meta": {"validationWarnings": warned}}
        ]}),
    );
    write(
        "lines.save",
        "Saving a create form's lines (kn-dev spec p8/32 R11-R13): with no line the form posts as before; with lines it sends one atomic request, the parent as lid p and each line after its parent line, with an Idempotency-Key; each distinct server warning is toasted once and the form goes to the record.",
        &page,
    );

    let mut page = open(&edit());
    number(&mut page, "A-1");
    let first = add_line(&mut page, None, "Bolt", "2");
    add_line(&mut page, Some(&first), "Washer", "4");
    let effects = submit(&mut page);
    let post = crate::models::entry_harness::http(&effects, "POST")[0].clone();
    page.answer(
        &post["id"].clone(),
        422,
        json!({"errors": [
            {"status": "422", "code": "VALIDATION_FAILED", "detail": "Taken",
                "source": {"pointer": "/atomic:operations/0/data/attributes/number"}},
            {"status": "422", "code": "VALIDATION_FAILED", "detail": "Too long",
                "source": {"pointer": "/atomic:operations/1/data/attributes/product"}},
            {"status": "422", "code": "VALIDATION_FAILED", "detail": "Not here",
                "source": {"pointer": "/atomic:operations/1"}}
        ]}),
    );
    write(
        "lines.refused",
        "A refused atomic save (kn-dev spec p8/32 R14, R15): the parent's error shows at its field, a line's at its cell or its row, the lines under a refused one say they were not checked, and the drafts stay.",
        &page,
    );

    let mut page = open(&edit());
    number(&mut page, "A-1");
    add_line(&mut page, None, "Bolt", "2");
    for (status, body) in [
        (503, json!({})),
        (
            409,
            json!({"errors": [{"status": "409", "code": "IDEMPOTENCY_KEY_REUSED",
            "source": {"header": "Idempotency-Key"}}]}),
        ),
        (429, json!({})),
    ] {
        let effects = submit(&mut page);
        let post = crate::models::entry_harness::http(&effects, "POST")[0].clone();
        page.answer(&post["id"].clone(), status, body);
    }
    submit(&mut page);
    write(
        "lines.retry",
        "The idempotency key of an atomic save (kn-dev spec p8/32 R16): kept after a 503 and a 429 and sent again, dropped after a 409 for a reused key, which says an earlier save went through.",
        &page,
    );
}

fn write(name: &str, description: &str, page: &Page) {
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-form.{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let steps: Vec<Value> = page
        .inputs
        .iter()
        .map(|input| json!({"input": input, "expect": {}}))
        .collect();
    let manifest = if name == "summary" {
        summary_manifest()
    } else {
        manifest(true)
    };
    let file = json!({"description": description, "runners": ["core"], "context": context(),
        "manifest": manifest, "catalog": catalog(), "steps": steps});
    let text = serde_json::to_string_pretty(&file).expect("json");
    std::fs::write(path, format!("{text}\n")).expect("written");
}
