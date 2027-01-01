//! A list as a new report (kn-dev spec p11/07 R12, R13).

use serde_json::{Value, json};

use super::{Listed, report_from_list};
use crate::fields::FieldTypes;
use crate::models::entry_harness::{Page, Server};
use crate::models::report_harness::with_env;
use crate::models::report_page::tests::record_in;

fn schema(stage: bool) -> Value {
    json!({"name": "deals", "displayName": "Deals", "fields": [
        {"name": "title", "displayName": "Title", "type": "STRING"},
        {"name": "stage", "displayName": "Stage", "type": "PICKLIST", "picklist": {"values": [], "stage": stage}},
        {"name": "region", "displayName": "Region", "type": "PICKLIST", "picklist": {"values": []}},
        {"name": "seats", "displayName": "Seats", "type": "INTEGER"},
        {"name": "score", "displayName": "Score", "type": "DECIMAL"},
        {"name": "days", "displayName": "Days", "type": "INTEGER"},
        {"name": "visits", "displayName": "Visits", "type": "INTEGER"},
        {"name": "amount", "displayName": "Amount", "type": "MONEY",
            "money": {"currency": {"mode": "variable"}}},
        {"name": "fee", "displayName": "Fee", "type": "MONEY",
            "money": {"currency": {"mode": "fixed", "code": "EUR"}}},
        {"name": "open", "displayName": "Open", "type": "BOOLEAN"},
        {"name": "closedAt", "displayName": "Closed", "type": "DATETIME"},
        {"name": "owner", "displayName": "Owner", "type": "REFERENCE"},
        {"name": "margin", "displayName": "Margin", "type": "FORMULA", "computed": true},
    ]})
}

fn types() -> FieldTypes {
    let rows: Vec<Value> = [
        ("STRING", "text"),
        ("PICKLIST", "picklist"),
        ("INTEGER", "integer"),
        ("DECIMAL", "number"),
        ("MONEY", "money"),
        ("BOOLEAN", "checkbox"),
        ("DATETIME", "datetime"),
        ("REFERENCE", "reference"),
    ]
    .iter()
    .map(|(key, renderer)| json!({"attributes": {"key": key, "renderer": renderer}}))
    .collect();
    crate::fields::field_types_of(&rows)
}

fn listed(columns: &[&str]) -> Listed {
    let schema = schema(false);
    Listed {
        month: false,
        conditions: Vec::new(),
        columns: columns
            .iter()
            .map(|name| {
                let field = crate::fields::field_named(&schema, name).cloned();
                let field = field.unwrap_or_else(
                    || json!({"name": name, "displayName": name, "type": "STRING"}),
                );
                ((*name).to_owned(), field)
            })
            .collect(),
        group: None,
        sort: Vec::new(),
        search: String::new(),
        picked: false,
    }
}

fn made(list: &Listed, stage: bool) -> (Value, Vec<String>) {
    let mut made = None;
    with_env(|env| made = Some(report_from_list(list, &schema(stage), &types(), env)));
    made.expect("a report")
}

fn filtered(condition: Value) -> (Value, Vec<String>) {
    let mut list = listed(&["title"]);
    list.conditions = vec![condition];
    let (definition, left_out) = made(&list, false);
    (
        definition["datasets"][0]["filter"]["all"][0].clone(),
        left_out,
    )
}

#[test]
fn grouped() {
    let mut list = listed(&["title", "seats", "days", "score", "visits", "amount", "fee"]);
    list.group = Some("region".to_owned());
    list.sort = vec![("seats".to_owned(), true), ("closedAt".to_owned(), false)];
    list.conditions = vec![json!({"field": "region", "op": "in", "value": ["north", "south"]})];
    let filter = json!({"all": [{"field": "region", "op": "in", "value": ["north", "south"]}]});
    let (definition, left_out) = made(&list, true);
    assert_eq!(
        definition,
        json!({"schemaVersion": 1, "datasets": [
            {"key": "main", "title": "Deals by Region", "collection": "deals", "filter": filter,
                "rows": [{"key": "group", "field": "region"}],
                "values": [
                    {"key": "count", "fn": "count", "label": "Deals"},
                    {"key": "sum1", "fn": "sum", "field": "score"},
                    {"key": "sum2", "fn": "sum", "field": "fee"},
                ]},
            {"key": "records", "title": "Deals", "kind": "records", "collection": "deals", "filter": filter,
                "fields": [
                    {"key": "c1", "field": "title"},
                    {"key": "c2", "field": "seats"},
                    {"key": "c3", "field": "days"},
                    {"key": "c4", "field": "score"},
                    {"key": "c5", "field": "visits"},
                    {"key": "c6", "field": "amount"},
                    {"key": "c7", "field": "fee"},
                ],
                "sort": [{"by": "c2", "dir": "desc"}]},
        ]})
    );
    // An amount may be of several currencies: it is listed, and its sum is said to be missing.
    assert_eq!(
        left_out,
        ["The sum of Amount: amounts in different currencies cannot be added up"]
    );
}

#[test]
fn grouped_by_an_instant_is_by_day() {
    let mut list = listed(&["title"]);
    list.group = Some("closedAt".to_owned());
    let (definition, _) = made(&list, false);
    assert_eq!(
        definition["datasets"][0]["rows"],
        json!([{"key": "group", "field": "closedAt", "bucket": "day"}])
    );
}

#[test]
fn by_its_stage() {
    let (definition, _) = made(&listed(&["title"]), true);
    assert_eq!(definition["datasets"][0]["title"], "Deals by Stage");
    assert_eq!(
        definition["datasets"][0]["rows"],
        json!([{"key": "group", "field": "stage"}])
    );
}

#[test]
fn plain() {
    let (definition, left_out) = made(&listed(&["title", "account.region"]), false);
    assert_eq!(
        definition["datasets"][0],
        json!({"key": "main", "title": "Deals", "collection": "deals",
            "values": [{"key": "count", "fn": "count", "label": "Deals"}]})
    );
    assert_eq!(
        definition["datasets"][1]["fields"],
        json!([{"key": "c1", "field": "title"}, {"key": "c2", "field": "account.region"}])
    );
    assert!(left_out.is_empty());
}

#[test]
fn each_filter_kind() {
    for (given, wanted) in [
        (
            json!({"field": "title", "op": "icontains", "value": "a"}),
            None,
        ),
        (json!({"field": "seats", "op": "gte", "value": "5"}), None),
        (json!({"field": "seats", "op": "gte", "value": 5}), None),
        (
            json!({"field": "id", "op": "in", "value": ["r1", "r2"]}),
            None,
        ),
        (
            json!({"field": "closedAt", "op": "gte", "value": {"$today": "-P30D"}}),
            None,
        ),
        (
            json!({"field": "owner", "op": "eq", "value": {"$user": "id"}}),
            None,
        ),
        (
            json!({"field": "open", "op": "eq", "value": "true"}),
            Some(json!(true)),
        ),
        (
            json!({"field": "owner", "op": "isnull", "value": "false"}),
            Some(json!(false)),
        ),
    ] {
        let mut expected = given.clone();
        if let Some(value) = wanted {
            expected["value"] = value;
        }
        assert_eq!(filtered(given), (expected, Vec::new()));
    }
}

#[test]
fn what_is_lost() {
    let mut list = listed(&["title", "margin", "lastRunAt"]);
    list.search = " acme ".to_owned();
    list.picked = true;
    list.month = true;
    list.conditions = vec![
        json!({"field": "owner", "op": "descendantOf", "value": "n1"}),
        json!({"field": "margin", "op": "gt", "value": 1}),
        json!({"field": "open", "op": "eq", "value": "maybe"}),
        json!({"field": "region", "op": "eq", "value": "north"}),
    ];
    let (definition, left_out) = made(&list, false);
    assert_eq!(
        left_out,
        [
            "The search for “acme”",
            "The rows you selected: the report counts the whole list",
            "The month shown: the report counts every month",
            "The filter on Owner",
            "The filter on Margin",
            "The filter on Open",
            "The column Margin",
            "The column lastRunAt",
        ]
    );
    assert_eq!(
        definition["datasets"][1],
        json!({"key": "records", "title": "Deals", "kind": "records", "collection": "deals",
            "filter": {"all": [{"field": "region", "op": "eq", "value": "north"}]},
            "fields": [{"key": "c1", "field": "title"}]})
    );
}

// ---- on a list ----

fn page(props: Value, change: impl FnOnce(&mut Value, &mut Value, &mut Value, &mut Value)) -> Page {
    let mut definition = json!({"data": {"type": "collection-definitions", "id": "deals",
        "attributes": schema(true)}});
    for field in definition["data"]["attributes"]["fields"]
        .as_array_mut()
        .expect("fields")
    {
        field["operators"] = json!([{"name": "eq", "operand": "value"}, {"name": "icontains", "operand": "value"},
            {"name": "gte", "operand": "value"}]);
    }
    let mut manifest = crate::models::report_harness::manifest();
    manifest["principal"]["permissions"] = json!({
        "objectPermissions": {"deals": {"canRead": true}},
        "systemPermissions": {"CREATE_REPORTS": true}});
    let mut context = crate::models::report_harness::context();
    context["capabilities"] = json!(["report-builder"]);
    let mut given = json!({"collection": "deals", "routes": {"list": "core.app.records", "detail": "core.app.record"}});
    for (name, value) in props.as_object().expect("props") {
        given[name] = value.clone();
    }
    let mut open = json!({"kind": "open", "sizeClass": "regular", "target": {
        "definition": {"schemaVersion": 1, "sources": {}, "state": {}, "actions": {}, "nodes": [
            {"id": "list", "kind": "component", "type": "kn.record-list", "componentVersion": "1.16.0",
                "props": given, "slots": {}, "events": {}}]},
        "name": "x.list", "area": "app"}});
    change(&mut definition, &mut manifest, &mut context, &mut open);
    let field_types: Vec<Value> = [("STRING", "text"), ("INTEGER", "integer"), ("PICKLIST", "picklist")]
        .iter()
        .map(|(key, renderer)| {
            json!({"type": "field-types", "id": key, "attributes": {"key": key, "renderer": renderer}})
        })
        .collect();
    let list = |rows: Value| {
        (
            200,
            json!({"data": rows, "meta": {"page": {"number": 1, "size": 25, "total": 0}}}),
        )
    };
    let mut page = Page {
        core: crate::UiCore::new(&crate::models::report_harness::catalog(), manifest, context),
        server: Server::from([
            (
                "GET /api/collection-definitions/deals".to_owned(),
                (200, definition),
            ),
            ("GET /api/field-types".to_owned(), list(json!(field_types))),
            (
                "GET /api/deals".to_owned(),
                list(
                    json!([{"type": "deals", "id": "d1", "attributes": {"title": "A", "seats": 2}}]),
                ),
            ),
            ("GET /api/list-views".to_owned(), list(json!([]))),
            ("GET /api/me/list-views".to_owned(), list(json!([]))),
            ("GET /api/me/setting-values".to_owned(), list(json!([]))),
        ]),
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(open);
    page
}

fn built(page: &mut Page) -> Option<Value> {
    let effects = page.event("kn.record-list", "report", json!({}));
    effects
        .into_iter()
        .find(|effect| effect["kind"] == "report.build")
}

#[test]
fn a_list_hands_it_to_the_host() {
    for views in [false, true] {
        let mut page = page(
            json!({"views": views, "columns": ["title", "seats"], "selectable": true,
                "fixedFilters": [{"field": "title", "op": "icontains", "value": "a"}]}),
            |_, _, _, _| {},
        );
        assert_eq!(
            page.model("kn.record-list")["report"],
            json!({"label": "Report on this list"})
        );
        page.event("kn.record-list", "search", json!({"value": "acme"}));
        let effect = built(&mut page).expect("the effect");
        assert_eq!(
            effect["definition"]["datasets"][0]["filter"],
            json!({"all": [{"field": "title", "op": "icontains", "value": "a"}]}),
            "views {views}"
        );
        // A whole number is listed, and not added up.
        assert_eq!(
            effect["definition"]["datasets"][0]["values"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            effect["definition"]["datasets"][1]["fields"]
                .as_array()
                .map(Vec::len),
            Some(2)
        );
    }
}

#[test]
fn not_for_everyone_nor_on_every_list() {
    let none = |mut page: Page| {
        assert_eq!(page.model("kn.record-list")["status"], "ready");
        assert_eq!(page.model("kn.record-list")["report"], Value::Null);
        assert_eq!(built(&mut page), None);
    };
    none(page(json!({"limit": 5}), |_, _, _, _| {}));
    none(page(json!({}), |definition, _, _, _| {
        definition["data"]["attributes"]["systemCollection"] = json!(true);
    }));
    none(page(json!({}), |_, manifest, _, _| {
        manifest["principal"]["permissions"]["systemPermissions"] = json!({});
    }));
    none(page(json!({}), |_, _, context, _| {
        context["capabilities"] = json!([])
    }));
    none(page(json!({}), |_, _, _, open| {
        open["readOnly"] = json!(true)
    }));
    none(page(json!({}), |_, _, _, open| {
        open["preview"] = json!(true)
    }));
    none(page(json!({}), |_, _, _, open| {
        open["sizeClass"] = json!("compact")
    }));
}

/// Writes the fixture's inputs; see `report_page_tests.rs`.
#[test]
fn list_report_fixtures() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut host = (Value::Null, Value::Null);
    let mut page = page(
        json!({"columns": ["title", "seats", "margin"]}),
        |_, manifest, context, _| host = (manifest.clone(), context.clone()),
    );
    page.event("kn.record-list", "search", json!({"value": "acme"}));
    page.event("kn.record-list", "report", json!({}));
    record_in(
        "kn.record-list.report",
        "Report on this list (kn-dev spec p11/07 R12, R13): the effect `report.build` with the new report, and what of the list it leaves out.",
        &page,
        host,
    );
}
