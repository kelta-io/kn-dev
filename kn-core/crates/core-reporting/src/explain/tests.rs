#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::{Known, Reading, explain};
use crate::testing::{World, labels, merge, sales};

/// The seeded English texts, as a world's texts.
fn english() -> Value {
    let all: Value = serde_json::from_str(include_str!("../../../../metadata/ui-messages.app.en.json")).unwrap();
    let ours = all.as_object().unwrap().iter();
    let ours =
        ours.filter(|(key, _)| key.starts_with("core.reports.reading.") || key.starts_with("kn.date-range.preset."));
    ours.map(|(key, text)| (key.clone(), text.clone())).collect()
}

fn world(texts: Value) -> World {
    let metric = json!({"name": "won", "displayName": "Won deals", "collection": "deals",
        "measure": {"kind": "count"}, "timeField": "closedOn"});
    sales(&json!({"texts": texts, "metrics": [metric]}))
}

fn read(world: &World, definition: &Value) -> Reading {
    let mut facts = world.check(&json!({})).1;
    let mut known = Known::default();
    for _ in 0..20 {
        let reading = explain(definition, &facts, &known);
        if reading.needs.is_empty() && reading.labels.is_empty() {
            return reading;
        }
        world.facts(&reading.needs, &mut facts);
        let answers = labels(&reading.labels);
        known.take(reading.labels, answers);
    }
    panic!("it never ends");
}

/// The rows of one dataset, as `kind text`.
fn rows(world: &World, dataset: &Value) -> Vec<String> {
    let mut whole = json!({"key": "d", "collection": "deals", "values": [{"key": "n", "fn": "count"}]});
    merge(&mut whole, dataset);
    let parameters = json!([{"key": "stages", "type": "choice", "label": "Stage", "multiple": true,
        "field": {"collection": "deals", "field": "stage"}}, {"key": "when", "type": "dateRange", "label": "When"}]);
    texts(
        world,
        &json!({"schemaVersion": 1, "parameters": parameters, "datasets": [whole]}),
        0,
    )
}

fn texts(world: &World, definition: &Value, dataset: usize) -> Vec<String> {
    let reading = read(world, definition);
    let rows = reading.datasets[dataset]["rows"].as_array().unwrap();
    rows.iter()
        .map(|row| format!("{} {}", row["kind"].as_str().unwrap(), row["text"].as_str().unwrap()))
        .collect()
}

#[test]
fn values() {
    let world = world(english());
    let values = json!({"values": [
        {"key": "n", "fn": "count"},
        {"key": "a", "fn": "sum", "field": "amount", "label": "Sales"},
        {"key": "o", "fn": "countDistinct", "field": "account"},
        {"key": "p", "fn": "percentile", "p": 90, "field": "score"},
        {"key": "w", "fn": "count", "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}},
        {"key": "m", "metric": "won"},
        {"key": "r", "calc": {"expression": "w / n"}},
        {"key": "s", "calc": {"fn": "shareOf", "value": "a", "of": "total"}}
    ]});
    assert_eq!(
        rows(&world, &values),
        [
            "measure Number of records in Deals",
            "measure Sales: Sum of amount",
            "measure Number of different values of account",
            "measure Percentile 90 of score",
            "measure Number of records in Deals, only where stage is [won]",
            "measure Won deals, a metric of this workspace",
            "measure calculated as w / n",
            "measure Sales as a part of the whole",
        ]
    );
}

#[test]
fn keys_order_and_comparison() {
    let world = world(english());
    let dataset = json!({
        "rows": [{"key": "m", "field": "closedOn", "bucket": "month"}, {"key": "r", "field": "account.region"},
            {"key": "s", "field": "score", "bucket": {"edges": [0, 10]}}],
        "columns": [{"key": "c", "field": "closedOn", "bucket": "auto"}],
        "compare": "previous-year",
        "sort": [{"by": "n", "dir": "desc"}, {"by": "r"}],
        "limit": {"rows": 5, "other": true},
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"preset": "30d"}}]}
    });
    assert_eq!(
        rows(&world, &dataset),
        [
            "measure Number of records in Deals",
            "split closedOn, by month",
            "split account: region",
            "split score, in ranges",
            "split closedOn, in periods that fit, side by side",
            "period closedOn: Last 30 days",
            "comparison Next to the same period a year before",
            "order Number of records in Deals, largest first",
            "order account: region, smallest first",
            "order Only the first 5, the rest together",
        ]
    );
}

#[test]
fn filters() {
    let world = world(english());
    let told = |condition: Value| {
        let rows = rows(&world, &json!({"filter": {"all": [condition]}}));
        rows.get(1).cloned().unwrap_or_default()
    };
    let one = |field: &str, op: &str, value: Value| told(json!({"field": field, "op": op, "value": value}));
    for (told, wanted) in [
        (
            one("stage", "in", json!(["won", "lost"])),
            "filter stage is one of [won], [lost]",
        ),
        (one("stage", "neq", json!("won")), "filter stage is not [won]"),
        (one("score", "gte", json!(3)), "filter score is 3 or more"),
        (one("score", "lt", json!(3)), "filter score is under 3"),
        (
            one("closedOn", "gte", json!("2026-01-01")),
            "filter closedOn is 2026-01-01 or later",
        ),
        (
            one("closedOn", "gte", json!({"$today": "-P1M"})),
            "filter closedOn is 2026-05-15 (moves with today) or later",
        ),
        (one("notes", "icontains", json!("x")), "filter notes contains x"),
        (one("notes", "isnull", json!(true)), "filter notes is empty"),
        (one("notes", "isnull", json!(false)), "filter notes is not empty"),
        (one("renewal", "eq", json!(true)), "filter renewal is yes"),
        (
            one("ownedBy", "eq", json!({"$user": "id"})),
            "filter ownedBy is the reader",
        ),
        (
            one("stage", "in", json!({"param": "stages"})),
            "filter stage is one of what the reader chooses in Stage",
        ),
        (
            one("closedOn", "within", json!({"param": "when"})),
            "period closedOn: what the reader chooses in When",
        ),
        (
            one("closedOn", "within", json!({"from": "2026-01-01", "to": "2026-02-01"})),
            "period closedOn: 2026-01-01 up to, not including, 2026-02-01",
        ),
        (
            told(json!({"any": [{"field": "score", "op": "gt", "value": 1},
            {"all": [{"field": "score", "op": "lt", "value": 0}, {"field": "stage", "op": "eq", "value": "won"}]}]})),
            "filter score is over 1 or (score is under 0 and stage is [won])",
        ),
    ] {
        assert_eq!(told, wanted);
    }
}

#[test]
fn records_and_blends() {
    let world = world(english());
    let list = json!({"schemaVersion": 1, "datasets": [{"key": "d", "kind": "records", "collection": "deals",
        "fields": [{"key": "n", "field": "name"}, {"key": "r", "field": "account.region", "label": "Where"}],
        "sort": [{"by": "r"}], "limit": {"rows": 10}}]});
    assert_eq!(
        texts(&world, &list, 0),
        [
            "columns The records of Deals, with name, Where",
            "order Where, smallest first",
            "order Only the first 10",
        ]
    );
    let blend = json!({"schemaVersion": 1, "datasets": [
        {"key": "a", "title": "Deals", "collection": "deals", "rows": [{"key": "r", "field": "account.region"}],
            "values": [{"key": "n", "fn": "count"}]},
        {"key": "b", "title": "Budgets", "collection": "budgets", "rows": [{"key": "r", "field": "region"}],
            "values": [{"key": "p", "fn": "sum", "field": "planned"}]},
        {"key": "c", "kind": "blend", "of": ["a", "b"], "on": [["r", "r"]],
            "values": [{"key": "n", "from": {"dataset": "a", "value": "n"}}, {"key": "p", "from": {"dataset": "b", "value": "p"}}]}
    ]});
    assert_eq!(
        texts(&world, &blend, 2),
        [
            "measure Number of records in Deals, from Deals",
            "measure Sum of planned, from Budgets",
            "join Deals, Budgets, matched by account: region",
        ]
    );
}

#[test]
fn another_language() {
    let mut texts = english();
    merge(
        &mut texts,
        &json!({
            "core.reports.reading.fn.sum": "Summe von {field}",
            "core.reports.reading.unit": "{field} nach {unit}",
            "core.reports.reading.unit.month": "Monat",
        }),
    );
    let dataset = json!({"rows": [{"key": "m", "field": "closedOn", "bucket": "month"}],
        "values": [{"key": "n", "fn": "sum", "field": "amount"}]});
    assert_eq!(
        rows(&world(texts), &dataset),
        ["measure Summe von amount", "split closedOn nach Monat"]
    );
}

/// What the reader cannot see is in no row, and a name is never read as a text of ours.
#[test]
fn hidden_and_hostile() {
    let hidden = sales(&json!({"texts": english(), "scopes": {"deals": {"hidden": ["stage"]}}}));
    let by_stage = json!({"rows": [{"key": "s", "field": "stage"}],
        "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}});
    assert_eq!(rows(&hidden, &by_stage), ["measure Number of records in Deals"]);
    let named = json!({"values": [{"key": "n", "fn": "sum", "field": "amount", "label": "{field} {measure}"}]});
    assert_eq!(
        rows(&world(english()), &named),
        ["measure {field} {measure}: Sum of amount"]
    );
}

/// Kn-dev spec p11/04 R12: each row says which part of the definition it reads.
#[test]
fn every_row_points_at_its_part() {
    let world = world(english());
    let definition = json!({"schemaVersion": 1, "datasets": [{"key": "d", "collection": "deals",
        "rows": [{"key": "m", "field": "closedOn", "bucket": "month"}], "columns": [{"key": "s", "field": "stage"}],
        "values": [{"key": "n", "fn": "count"}, {"key": "w", "metric": "won"}],
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"preset": "this-year"}},
            {"field": "stage", "op": "eq", "value": "won"}]},
        "compare": "previous", "limit": {"rows": 10}}]});
    let reading = read(&world, &definition);
    let rows = reading.datasets[0]["rows"].as_array().unwrap();
    assert!(rows.len() >= 8, "{rows:?}");
    for row in rows {
        let pointer = row["pointer"].as_str().unwrap();
        assert!(definition.pointer(pointer).is_some(), "{row}");
    }
}
