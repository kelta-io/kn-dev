//! Where a money value is entered, its currencies and digits come from the served `currencies`
//! rows the core reads itself (kn-dev spec p10/03 R33, R35): no manifest here has any.

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{self as record, Page, Server, http, list};
use crate::models::lines_harness as lines;

const CURRENCIES: &str = "GET /api/currencies";

fn currency(code: &str, exponent: i64, active: bool) -> Value {
    json!({"type": "currencies", "id": code, "attributes": {"code": code, "exponent": exponent,
        "name": code, "symbol": code, "active": active}})
}

/// The orders and lines server, each collection with a variable-currency `price`, one stored
/// order and one stored line.
fn server() -> Server {
    let mut server = lines::server(&lines::edit());
    for name in ["orders", "lines"] {
        let route = format!("GET /api/collection-definitions/{name}");
        let schema = &mut server.get_mut(&route).expect("definition").1["data"]["attributes"];
        schema["fields"]
            .as_array_mut()
            .expect("fields")
            .push(json!({"name": "price", "type": "MONEY",
                "money": {"currency": {"mode": "variable"}}}));
        if name == "orders" {
            schema["relatedLists"][0]["columns"] = json!(["product", "price"]);
        }
    }
    let types = &mut server.get_mut("GET /api/field-types").expect("types").1["data"];
    types
        .as_array_mut()
        .expect("types")
        .push(json!({"type": "field-types", "id": "MONEY", "attributes":
        {"key": "MONEY", "renderer": "money", "storageType": "money", "companions": []}}));
    let stored = |kind: &str, id: &str, amount: &str, code: &str| {
        json!({"type": kind, "id": id, "attributes": {"number": "A-1", "product": "Bolt", "qty": 1,
            "position": 1024, "updatedAt": "2026-03-01T08:00:00Z",
            "price": {"amount": amount, "currency": code}}, "relationships": {}})
    };
    server.insert(
        "GET /api/orders/o1".to_owned(),
        (200, json!({"data": stored("orders", "o1", "5.00", "DEM")})),
    );
    server.insert(
        "GET /api/lines".to_owned(),
        list(vec![stored("lines", "l1", "1200", "JPY")], None),
    );
    server.insert(CURRENCIES.to_owned(), currencies());
    server
}

fn currencies() -> (u16, Value) {
    list(
        vec![
            currency("DEM", 2, false),
            currency("EUR", 2, true),
            currency("JPY", 0, true),
        ],
        None,
    )
}

fn manifest() -> Value {
    let mut manifest = lines::manifest(true);
    let all = json!({"canRead": true, "canCreate": true, "canEdit": true, "canDelete": true});
    manifest["principal"]["permissions"]["objectPermissions"] =
        json!({"orders": all, "lines": all});
    manifest
}

fn form(server: Server, read_only: bool) -> Page {
    lines::open_props(server, manifest(), lines::form_props(), read_only, false)
}

/// A stored order's saved page: its `price`, and its lines.
fn detail(server: Server) -> Page {
    let node = |id: &str, kind: &str, props: Value, slots: Value| {
        json!({"id": id, "kind": "component", "type": kind, "componentVersion": "1.0.0",
            "props": props, "slots": slots, "events": {}})
    };
    let mut grid = lines::edit();
    for (name, value) in [
        ("collection", json!("lines")),
        ("field", json!("order")),
        ("edit", json!(true)),
        ("columns", json!(["product", "price"])),
    ] {
        grid[name] = value;
    }
    for name in ["totals", "minRows"] {
        grid.as_object_mut().expect("props").remove(name);
    }
    let page = node(
        "detail",
        "kn.record-detail",
        json!({"collection": "orders", "id": "o1"}),
        json!({"body": [
            node("price", "kn.record-field", json!({"field": "price"}), json!({})),
            node("lines", "kn.related-list", grid, json!({}))
        ]}),
    );
    let context = json!({"capabilities": [], "locale": "x-fixture", "now": "2026-03-31T12:00:00Z",
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
    let mut opened = Page {
        core: UiCore::new(&record::catalog(), manifest(), context),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    opened.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"definition": {"schemaVersion": 1, "nodes": [page], "sources": {}, "state": {},
            "actions": {}}, "name": "orders.page", "area": "app"}}));
    opened
}

fn reads(page: &Page) -> usize {
    http(&page.effects, "GET")
        .iter()
        .filter(|effect| effect["path"] == "/api/currencies")
        .count()
}

fn codes(control: &Value) -> Vec<&str> {
    control["money"]["currencies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["code"].as_str())
        .collect()
}

fn price(model: &Value) -> Value {
    fn walk(value: &Value) -> Option<&Value> {
        match value {
            Value::Object(map)
                if map.get("field") == Some(&json!("price")) && map.contains_key("renderer") =>
            {
                Some(value)
            }
            Value::Object(map) => map.values().find_map(walk),
            Value::Array(items) => items.iter().find_map(walk),
            _ => None,
        }
    }
    walk(model).cloned().unwrap_or(Value::Null)
}

fn change(page: &mut Page, amount: &str, code: &str) {
    page.event(
        "kn.record-form",
        "change",
        json!({"field": "price", "value": {"amount": amount, "currency": code}}),
    );
}

/// A form offers the active currencies, keeps an amount to the picked one's digits, and saves it.
#[test]
fn a_form_offers_the_served_currencies() {
    let mut server = server();
    let edit = {
        let mut edit = lines::edit();
        edit.as_object_mut().expect("edit").remove("minRows");
        edit
    };
    server
        .get_mut("GET /api/collection-definitions/orders")
        .expect("orders")
        .1["data"]["attributes"]["relatedLists"][0]["edit"] = edit;
    let mut page = form(server, false);
    assert_eq!(reads(&page), 1);
    assert_eq!(codes(&price(&lines::form(&page))), ["EUR", "JPY"]);
    lines::number(&mut page, "A-1");
    change(&mut page, "12", "JPY");
    change(&mut page, "12.5", "JPY");
    assert_eq!(price(&lines::form(&page))["value"]["amount"], "12");
    change(&mut page, "12.5", "EUR");
    let effects = lines::submit(&mut page);
    let post = http(&effects, "POST")[0].clone();
    assert!(
        post["body"]
            .to_string()
            .contains(r#""price":{"amount":"12.50","currency":"EUR"}"#),
        "{post}"
    );
    assert_eq!(reads(&page), 1, "once per session");
}

/// The rows are read to the last page.
#[test]
fn currencies_are_paged() {
    let mut server = server();
    server.insert(
        CURRENCIES.to_owned(),
        list(
            vec![currency("EUR", 2, true)],
            Some("/api/currencies?page=2"),
        ),
    );
    let mut page = form(server, false);
    // The harness answers by path, so each page is the same until the last one is served here.
    page.server.insert(CURRENCIES.to_owned(), currencies());
    assert!(reads(&page) > 1);
    let last = http(&page.effects, "GET")
        .iter()
        .rfind(|effect| effect["path"] == "/api/currencies")
        .map(|effect| effect["query"].to_string())
        .expect("a read");
    assert!(last.contains("EUR"), "{last}");
}

/// A failed read leaves the form usable and is asked again when the value changes.
#[test]
fn a_failed_read_is_asked_again() {
    let mut server = server();
    server.insert(
        CURRENCIES.to_owned(),
        (403, json!({"errors": [{"status": "403"}]})),
    );
    let mut page = form(server, false);
    let before = reads(&page);
    assert!(codes(&price(&lines::form(&page))).is_empty());
    page.server.insert(CURRENCIES.to_owned(), currencies());
    change(&mut page, "1", "");
    assert_eq!(reads(&page), before + 1);
    assert_eq!(codes(&price(&lines::form(&page))), ["EUR", "JPY"]);
}

/// Nothing is read for a form with no money field, or in a read-only session.
#[test]
fn currencies_are_read_only_for_a_money_field() {
    let mut plain = lines::server(&lines::edit());
    plain.insert(CURRENCIES.to_owned(), currencies());
    assert_eq!(reads(&form(plain, false)), 0);
    assert_eq!(reads(&form(server(), true)), 0);
}

/// A new line on a create form.
#[test]
fn a_draft_line_offers_the_served_currencies() {
    let mut page = form(server(), false);
    lines::line_event(&mut page, "addRow", json!({}));
    assert_eq!(
        codes(&price(&lines::grid(&page)["rows"][0]["editing"])),
        ["EUR", "JPY"]
    );
}

/// A record page reads nothing until an edit opens; then the inline field offers the currencies,
/// a stored inactive one keeps its digits, and one more digit is refused.
#[test]
fn an_inline_edit_offers_the_served_currencies() {
    let mut page = detail(server());
    assert_eq!(reads(&page), 0);
    page.event("kn.record-field", "editField", json!({"field": "price"}));
    let editing = |page: &Page| page.model("kn.record-field")["editing"].clone();
    assert_eq!(codes(&editing(&page)), ["EUR", "JPY"]);
    assert_eq!(editing(&page)["money"]["code"], "DEM");
    assert_eq!(editing(&page)["money"]["amount"]["digits"], 2);
    page.event(
        "kn.record-field",
        "fieldChange",
        json!({"field": "price", "value": {"amount": "5.001", "currency": "DEM"}}),
    );
    assert_eq!(editing(&page)["value"]["amount"], "5.00");
}

/// A stored line's cell and a new line in a record page's grid.
#[test]
fn a_stored_line_offers_the_served_currencies() {
    let mut page = detail(server());
    lines::line_event(
        &mut page,
        "editCell",
        json!({"key": "l1", "field": "price"}),
    );
    let cell = |page: &Page| price(&lines::grid(page)["rows"]);
    assert_eq!(
        codes(&cell(&page)),
        ["EUR", "JPY"],
        "{}",
        lines::grid(&page)
    );
    lines::line_event(
        &mut page,
        "cellChange",
        json!({"key": "l1", "field": "price", "value": {"amount": "1200.5", "currency": "JPY"}}),
    );
    assert_eq!(cell(&page)["value"]["amount"], "1200");

    let mut page = detail(server());
    lines::line_event(&mut page, "addRow", json!({}));
    assert_eq!(
        codes(&cell(&page)),
        ["EUR", "JPY"],
        "{}",
        lines::grid(&page)
    );
}
