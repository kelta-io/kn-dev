//! Reports for the tests: a page and its result, as kn-core has them.

use serde_json::{Map, Value, json};

use crate::{Given, Page, Sheet};

const APP: &str = include_str!("../../../metadata/ui-messages.app.en.json");

/// The messages kn-core hands over: the blocks' and its own.
pub(crate) fn messages() -> Value {
    crate::messages(read(APP).as_object().unwrap().clone())
}

pub(crate) fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// A page with its result, its chosen values and its summary.
pub(crate) struct Sample {
    pub(crate) page: Value,
    pub(crate) result: Value,
    pub(crate) parameters: Value,
    pub(crate) summary: Option<Value>,
    pub(crate) chosen: Map<String, Value>,
    pub(crate) locale: &'static str,
    pub(crate) size: (f64, f64),
    pub(crate) left_out: Vec<String>,
    pub(crate) breaks: Vec<String>,
}

pub(crate) const A4: (f64, f64) = (595.28, 841.89);

impl Sample {
    pub(crate) fn new(title: &str, nodes: Vec<Value>, datasets: Vec<Value>) -> Self {
        let sources: Map<String, Value> = datasets
            .iter()
            .map(|d| d["key"].as_str().unwrap().to_owned())
            .map(|key| (key.clone(), json!({"kind": "report", "dataset": key})))
            .collect();
        let of = |d: &Value| json!({"key": d["key"], "title": d["title"], "kind": d["kind"], "status": d["status"]});
        Self {
            page: json!({"title": title, "parameters": [], "actions": [],
                "datasets": datasets.iter().map(of).collect::<Vec<_>>(),
                "layout": {"schemaVersion": 1, "state": {}, "actions": {}, "sources": sources, "nodes": nodes}}),
            result: json!({"ranAt": "2026-03-31T12:00:00Z", "timeZone": "Europe/Berlin", "parameters": {},
                "datasets": datasets}),
            parameters: json!({}),
            summary: None,
            chosen: Map::new(),
            locale: "en-US",
            size: A4,
            left_out: Vec::new(),
            breaks: Vec::new(),
        }
    }

    pub(crate) fn open(&self) -> Page {
        Page::open(&Given {
            catalog: crate::catalog(),
            messages: &messages(),
            page: &self.page,
            result: &self.result,
            parameters: &self.parameters,
            summary: self.summary.as_ref(),
            chosen: &self.chosen,
            locale: self.locale,
            time_zone: "Europe/Berlin",
            now: "2026-03-31T14:00:00+02:00",
        })
        .expect("the page opens")
    }

    pub(crate) fn document(&self) -> Value {
        self.open().document(&Sheet {
            size: self.size,
            brand: Some("Example"),
            foot: "March 31, 2026, 14:00 CEST · Data visible to Ada Example",
            pages: "Page {page} of {pages}",
            left_out: &self.left_out,
            break_before: &self.breaks,
        })
    }
}

/// A block at the catalog's version, its children in the slot `slot`.
pub(crate) fn holder(id: &str, key: &str, props: Value, slot: &str, children: Vec<Value>) -> Value {
    let catalog = crate::catalog();
    let entry = catalog.as_array().unwrap().iter().find(|e| e["key"] == key);
    let slots = if children.is_empty() {
        json!({})
    } else {
        json!({slot: children})
    };
    json!({"id": id, "kind": "component", "type": key, "componentVersion": entry.unwrap()["version"],
        "props": props, "slots": slots, "events": {}})
}

pub(crate) fn block(id: &str, key: &str, props: Value) -> Value {
    holder(id, key, props, "children", Vec::new())
}

pub(crate) fn stat(id: &str, source: &str, value: &str, label: &str, format: Value) -> Value {
    block(
        id,
        "kn.stat",
        json!({"label": label, "format": format,
        "value": {"$source": source, "path": ["total", value]},
        "compare": {"$source": source, "path": ["total", "previous", value]}}),
    )
}

/// A chart of `source` by its key `x`, with the props `more` over the usual ones.
pub(crate) fn chart(id: &str, source: &str, x: &str, more: Value) -> Value {
    let mut props = json!({"title": "Amount by region", "source": source, "rows": ["rows"],
        "x": [x, "value"], "xLabel": [x, "label"],
        "measures": [{"value": ["amount"], "label": "Amount", "format": MONEY()}]});
    for (name, value) in more.as_object().unwrap() {
        props[name] = value.clone();
    }
    block(id, "kn.chart", props)
}

#[allow(non_snake_case)]
pub(crate) fn MONEY() -> Value {
    json!({"kind": "currency", "currency": "EUR"})
}

pub(crate) const REGIONS: [&str; 5] = ["North", "South", "East", "West", "Overseas and other territories"];
const STAGES: [&str; 3] = ["Open", "Won", "Lost"];

/// Sales by region and stage with a total each way: an amount with its comparison, and a count.
pub(crate) fn sales(key: &str) -> Value {
    let column = |key: &str, label: &str| json!({"key": key, "label": label, "type": "text"});
    let group = |text: &str| json!({"kind": "group", "keys": [{"value": text, "label": text}]});
    let total = || json!({"kind": "total", "keys": []});
    let amount = |region: usize, stage: usize| (region as i64 + 1) * 12_345 + stage as i64 * 1_700;
    let one = |amount: i64| {
        json!([
            {"value": {"amount": format!("{amount}.50"), "currency": "EUR"},
                "previous": {"amount": format!("{}.00", amount * 9 / 10), "currency": "EUR"}},
            {"value": (amount / 1000).to_string()}])
    };
    let sum = |regions: std::ops::Range<usize>, stages: std::ops::Range<usize>| {
        regions
            .flat_map(|r| stages.clone().map(move |s| amount(r, s)))
            .sum::<i64>()
    };
    let row = |regions: std::ops::Range<usize>| -> Value {
        let mut cells: Vec<Value> = (0..3).map(|s| one(sum(regions.clone(), s..s + 1))).collect();
        cells.push(one(sum(regions, 0..3)));
        cells.into()
    };
    let mut rows: Vec<Value> = REGIONS.iter().map(|region| group(region)).collect();
    rows.push(total());
    let mut cells: Vec<Value> = (0..5).map(|r| row(r..r + 1)).collect();
    cells.push(row(0..5));
    let mut columns: Vec<Value> = STAGES.iter().map(|stage| group(stage)).collect();
    columns.push(total());
    json!({"key": key, "title": "Sales", "kind": "groups", "status": "ok",
        "rowKeys": [column("region", "Region")], "columnKeys": [column("stage", "Stage")],
        "values": [{"key": "amount", "label": "Amount", "type": "money", "format": MONEY(), "additive": true},
            {"key": "deals", "label": "Deals", "type": "number", "format": {"kind": "integer"}, "additive": true}],
        "rows": rows, "columns": columns, "cells": cells, "hidden": {"rows": 1, "columns": 0, "values": 0},
        "notes": ["RELATED_RECORDS_NOT_ALL_READABLE"]})
}

/// One figure by month, without columns.
pub(crate) fn months(key: &str, rows: usize, columns: usize) -> Value {
    let values: Vec<Value> = (0..columns)
        .map(|c| {
            json!({"key": if c == 0 { "amount".to_owned() } else { format!("v{c}") },
            "label": if c == 0 { "Amount".to_owned() } else { format!("Figure {c}") }, "type": "number",
            "format": {"kind": "number", "digits": 2}, "additive": true})
        })
        .collect();
    let mut all: Vec<Value> = (0..rows)
        .map(|r| {
            json!({"kind": "group", "keys": [
            {"value": format!("Region {}", r / 10 + 1)}, {"value": format!("City {}", r + 1)}]})
        })
        .collect();
    all.push(json!({"kind": "total", "keys": []}));
    let cell = |r: usize, c: usize| json!({"value": format!("{}.{:02}", (r * 137 + c * 31) % 90_000 + 10, c)});
    let cells: Vec<Value> = (0..all.len())
        .map(|r| json!([(0..columns).map(|c| cell(r, c)).collect::<Vec<_>>()]))
        .collect();
    json!({"key": key, "title": "By city", "kind": "groups", "status": "ok",
        "rowKeys": [{"key": "region", "label": "Region", "type": "text"}, {"key": "city", "label": "City", "type": "text"}],
        "columnKeys": [], "values": values, "rows": all, "columns": [{"kind": "total", "keys": []}], "cells": cells,
        "hidden": {"rows": 0, "columns": 0, "values": 0}, "notes": []})
}

/// One figure for each of two periods of `unit`, as the engine writes their keys.
pub(crate) fn periods(unit: &str, starts: [&str; 2]) -> Value {
    let kind = if starts[0].contains('T') { "datetime" } else { "date" };
    let mut rows: Vec<Value> = starts
        .iter()
        .map(|start| json!({"kind": "group", "keys": [{"value": start}]}))
        .collect();
    rows.push(json!({"kind": "total", "keys": []}));
    json!({"key": unit, "title": unit, "kind": "groups", "status": "ok",
        "rowKeys": [{"key": "closed", "label": "Closed", "type": kind, "bucket": unit}], "columnKeys": [],
        "values": [{"key": "amount", "label": "Amount", "type": "number", "additive": true}],
        "rows": rows, "columns": [{"kind": "total", "keys": []}],
        "cells": [[[{"value": "1"}]], [[{"value": "2"}]], [[{"value": "3"}]]],
        "hidden": {"rows": 0, "columns": 0, "values": 0}, "notes": []})
}

/// A unit, two starts, and how they read in English and in German.
type Cut = (&'static str, [&'static str; 2], [&'static str; 2], [&'static str; 2]);

/// The units a report's dates are cut by.
pub(crate) const PERIODS: [Cut; 5] = [
    (
        "week",
        ["2026-01-05", "2026-01-12"],
        ["Jan 5, 2026", "Jan 12, 2026"],
        ["05.01.2026", "12.01.2026"],
    ),
    (
        "month",
        ["2026-01-01", "2026-03-01"],
        ["January 2026", "March 2026"],
        ["Januar 2026", "März 2026"],
    ),
    (
        "quarter",
        ["2026-01-01", "2026-04-01"],
        ["January 2026", "April 2026"],
        ["Januar 2026", "April 2026"],
    ),
    // Cut in a zone that is not the page's.
    (
        "month",
        ["2026-05-01T00:00:00+13:00", "2026-07-01T00:00:00+13:00"],
        ["May 2026", "July 2026"],
        ["Mai 2026", "Juli 2026"],
    ),
    ("year", ["2025-01-01", "2026-01-01"], ["2025", "2026"], ["2025", "2026"]),
];

/// A list of records with one of each kind of cell.
pub(crate) fn invoices(key: &str, rows: usize) -> Value {
    let column = |key: &str, label: &str, kind: &str| json!({"key": key, "label": label, "type": kind});
    let all: Vec<Value> = (0..rows)
        .map(|r| {
            let customer = if r % 7 == 3 {
                json!({"state": "noAccess"})
            } else {
                json!({"value": format!("c{r}"), "label": format!("Customer {} of the long-established trading houses", r + 1)})
            };
            json!({"id": format!("r{r}"), "cells": [
                {"value": format!("INV-{:05}", r + 1)}, customer,
                {"value": format!("2026-03-{:02}", r % 28 + 1)},
                {"value": {"amount": format!("{}.25", r * 311 % 9_000), "currency": if r % 5 == 0 { "USD" } else { "EUR" }}},
                {"value": r % 3 == 0}]})
        })
        .collect();
    json!({"key": key, "title": "Invoices", "kind": "records", "status": "ok",
        "fields": [column("number", "Number", "text"), {"key": "customer", "label": "Customer", "type": "reference",
                "collection": "customers"}, column("due", "Due", "date"), column("amount", "Amount", "money"),
            column("paid", "Paid", "boolean")],
        "rows": all, "more": true, "hidden": {"rows": 0, "columns": 1, "values": 0}, "notes": []})
}

/// The list as the page makes it without a layout: each cell its words, a number its format.
pub(crate) fn list(id: &str, source: &str) -> Value {
    let columns = [
        ("number", "Number"),
        ("customer", "Customer"),
        ("due", "Due"),
        ("amount", "Amount"),
        ("paid", "Paid"),
    ];
    let columns = columns.map(|(key, label)| json!({"label": label, "path": [key, "label"]}));
    block(
        id,
        "kn.data-table",
        json!({"label": "Invoices", "source": source, "columns": columns}),
    )
}

/// Figures, two charts beside one another, the author's words and a cross table.
pub(crate) fn overview() -> Sample {
    let words = json!({"type": "doc", "version": 1, "children": [
        {"type": "paragraph", "children": [{"type": "text", "text": "Amounts are in "},
            {"type": "text", "text": "euros", "marks": ["bold"]}, {"type": "text", "text": ". "},
            {"type": "link", "href": "https://example.com/terms", "children": [{"type": "text", "text": "Terms"}]}]},
        {"type": "list", "ordered": false, "items": [
            {"children": [{"type": "paragraph", "children": [{"type": "text", "text": "Won deals count once."}]}]},
            {"children": [{"type": "paragraph", "children": [{"type": "text", "text": "Lost deals stay in the total.", "marks": ["italic"]}]}]}]}]});
    let by_stage = json!({"seriesBy": ["stage", "value"], "seriesLabel": ["stage", "label"]});
    let with = |more: Value| {
        let mut all = by_stage.clone();
        all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        all
    };
    let mut sample = Sample::new(
        "Sales by region",
        vec![
            holder(
                "figures",
                "kn.grid",
                json!({}),
                "children",
                vec![
                    stat("f1", "sales", "amount", "Amount", MONEY()),
                    stat("f2", "sales", "deals", "Deals", json!({"kind": "integer"})),
                ],
            ),
            holder(
                "charts",
                "kn.grid",
                json!({}),
                "children",
                vec![
                    chart("c1", "sales", "region", with(json!({"stacked": true}))),
                    chart(
                        "c2",
                        "sales",
                        "region",
                        with(json!({"kind": "line", "title": "Amount by region, as lines",
                "reference": "average"})),
                    ),
                ],
            ),
            block("words", "kn.text", json!({"content": words})),
            block("cross", "kn.pivot", json!({"source": "sales"})),
        ],
        vec![sales("sales")],
    );
    let options = ["Open", "Won", "Lost", "Paused", "Dropped"].map(|s| json!({"value": s, "label": s}));
    sample.page["parameters"] = json!([
        {"key": "period", "type": "dateRange", "label": "Period", "required": true, "multiple": false,
            "default": {"preset": "this-month"}},
        {"key": "stage", "type": "choice", "label": "Stage", "required": false, "multiple": true, "default": null,
            "options": options},
        {"key": "owner", "type": "reference", "label": "Owner", "required": false, "multiple": false,
            "collection": "users", "displayField": "name", "default": null}]);
    sample.parameters =
        json!({"period": {"preset": "this-month"}, "stage": ["Open", "Won", "Lost", "Paused"], "owner": "u1"});
    sample.chosen.insert("owner".into(), json!("Ada Example"));
    sample
}

/// Each other kind of chart in a tab of its own, and a list.
pub(crate) fn tabs() -> Sample {
    let tab = |id: &str, label: &str, children| {
        holder(id, "kn.tab", json!({"key": id, "label": label}), "children", children)
    };
    let mut sample = Sample::new(
        "Every kind of chart",
        vec![holder(
            "tabs",
            "kn.tabs",
            json!({"label": "Parts"}),
            "tabs",
            vec![
                tab(
                    "one",
                    "Shares and ranks",
                    vec![
                        chart(
                            "share",
                            "city",
                            "city",
                            json!({"kind": "share", "title": "Share by city"}),
                        ),
                        chart(
                            "rank",
                            "city",
                            "city",
                            json!({"orientation": "horizontal", "title": "Ranked",
                "reference": "average"}),
                        ),
                    ],
                ),
                tab(
                    "two",
                    "Areas and dots",
                    vec![holder(
                        "pair",
                        "kn.grid",
                        json!({}),
                        "children",
                        vec![
                            chart(
                                "area",
                                "sales",
                                "region",
                                json!({"kind": "area", "stacked": true, "title": "Stacked",
                "seriesBy": ["stage", "value"], "seriesLabel": ["stage", "label"]}),
                            ),
                            chart(
                                "dots",
                                "city",
                                "city",
                                json!({"kind": "scatter", "title": "Amount against figure 1",
                "measures": [{"value": ["amount"], "label": "Amount"}, {"value": ["v1"], "label": "Figure 1"}]}),
                            ),
                        ],
                    )],
                ),
                tab("three", "The list", vec![list("invoices", "invoices")]),
            ],
        )],
        vec![months("city", 9, 2), sales("sales"), invoices("invoices", 60)],
    );
    sample.breaks = vec!["three".into()];
    sample
}

/// A cross table too wide for the page, on its side.
pub(crate) fn wide() -> Sample {
    let mut sample = Sample::new(
        "Everything by city",
        vec![block("cross", "kn.pivot", json!({"source": "city"}))],
        vec![months("city", 45, 16)],
    );
    sample.size = (A4.1, A4.0);
    sample
}

/// What a person may not see, a summary, and a second language.
pub(crate) fn partly() -> Sample {
    let mut sample = Sample::new(
        "Umsatz",
        vec![
            stat("f1", "sales", "amount", "Umsatz", MONEY()),
            stat("f2", "gone", "amount", "Kosten", MONEY()),
            chart("c1", "gone", "region", json!({"title": "Kosten"})),
            block("cross", "kn.pivot", json!({"source": "sales"})),
        ],
        vec![
            sales("sales"),
            json!({"key": "gone", "title": "Costs", "kind": "groups", "status": "noAccess"}),
        ],
    );
    sample.locale = "de_DE";
    sample.left_out = vec!["A list of records was left out. You need permission to export records.".into()];
    sample.summary = Some(
        json!({"status": "completed", "language": "en", "partial": true, "parts": [
        {"text": "The south grew by "}, {"text": "10%"}, {"text": "."}]}),
    );
    sample
}

/// A report before there is anything in it: a cross table with no group, a chart, a figure and a
/// list with no record.
pub(crate) fn empty() -> Sample {
    let mut regions = months("city", 0, 1);
    regions["cells"] = json!([[[{"value": null}]]]);
    let mut none = regions.clone();
    none["key"] = json!("none");
    none["rows"] = json!([]);
    none["cells"] = json!([]);
    Sample::new(
        "Nothing yet",
        vec![
            stat("f1", "city", "amount", "Amount", json!({"kind": "integer"})),
            chart("c1", "city", "city", json!({"title": "Amount by city"})),
            block("cross", "kn.pivot", json!({"source": "city", "title": "By city"})),
            block("bare", "kn.pivot", json!({"source": "none"})),
            list("invoices", "invoices"),
        ],
        vec![regions, none, invoices("invoices", 0)],
    )
}
