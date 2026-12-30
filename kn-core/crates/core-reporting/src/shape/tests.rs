#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{one, problems, sales, shown};

fn at(dataset: &Value) -> Vec<String> {
    shown(&sales(&json!({})), dataset)
}

fn range(from: &str, to: &str) -> Value {
    json!({"field": "closedOn", "op": "within", "value": {"from": from, "to": to}})
}

fn sum() -> Value {
    json!([{"key": "sum", "fn": "sum", "field": "amount.amount"}])
}

/// K5, R11: the i-th bucket of one range beside the i-th of the other, empty buckets included.
#[test]
fn buckets_pair_by_index() {
    let months = |compare: &str| {
        at(&json!({
            "filter": {"all": [range("2026-01-01", "2026-04-01")]}, "compare": compare,
            "rows": [{"key": "m", "field": "closedOn", "bucket": "month"}], "values": sum(),
        }))
    };
    assert_eq!(
        months("previous-year"),
        [
            "total",
            "2026-01-01: 350.50 USD/90.00 USD",
            "2026-02-01: 80.00 USD",
            "2026-03-01: 40.25 USD/30.00 USD"
        ]
    );
    // The three months before: only December has a record, so the third pair has one.
    assert_eq!(
        months("previous"),
        [
            "total",
            "2026-01-01: 350.50 USD",
            "2026-02-01: 80.00 USD",
            "2026-03-01: 40.25 USD/10.00 USD"
        ]
    );
    // A group with records only before is a row too.
    let stages = json!({
        "filter": {"all": [range("2026-02-01", "2026-03-01")]}, "compare": "previous",
        "rows": [{"key": "s", "field": "stage"}], "values": sum(),
    });
    assert_eq!(at(&stages), ["total", "won: -/350.50 USD", "lost: 80.00 USD"]);
}

/// R11: with two ranges, or none at the top, "previous" has no single meaning.
#[test]
fn two_ranges_cannot_compare() {
    let world = sales(&json!({}));
    let of = |filter: Value| problems(&world, &one(&json!({"filter": filter, "compare": "previous"})));
    let q1 = range("2026-01-01", "2026-04-01");
    assert!(of(json!({"all": [q1]})).is_empty());
    let seen = json!({"field": "seenAt", "op": "within", "value": {"preset": "this-year"}});
    for filter in [
        json!({"all": [q1, seen]}),
        json!({"any": [q1]}),
        json!({"all": [{"all": [q1]}]}),
    ] {
        assert_eq!(
            of(filter.clone()),
            ["REPORT_COMPARE_RANGE /datasets/0/compare"],
            "{filter}"
        );
    }
    assert_eq!(problems(&world, &one(&json!({"compare": "previous"}))).len(), 1);
    // A range the reader emptied: the report runs and says the comparison is left out.
    let mut definition = one(&json!({"compare": "previous", "filter": {"all": [
        {"field": "closedOn", "op": "within", "value": {"param": "p"}}]}}));
    definition["parameters"] = json!([{"key": "p", "type": "dateRange", "label": "Period"}]);
    let result = world.run(&definition, &json!({})).unwrap();
    assert_eq!(result["datasets"][0]["notes"], json!(["COMPARISON_LEFT_OUT"]));
}

/// K6: a number is text all the way, so no digit is lost.
#[test]
fn decimals_stay_text() {
    let digits = "0.1234567890123456789";
    let mut deals: Value = serde_json::from_str::<Value>(crate::testing::SALES).unwrap()["records"]["deals"].clone();
    for deal in deals.as_array_mut().unwrap() {
        deal["discount"] = json!(digits);
    }
    let world = sales(&json!({"records": {"deals": deals}}));
    let values = json!([
        {"key": "most", "fn": "max", "field": "discount"}, {"key": "all", "fn": "sum", "field": "discount"},
        {"key": "n", "fn": "count"}, {"key": "cash", "fn": "sum", "field": "amount.amount"},
    ]);
    let result = world.run(&one(&json!({"values": values})), &json!({})).unwrap();
    let cell = &result["datasets"][0]["cells"][0][0];
    assert_eq!(cell[0]["value"], json!(digits));
    assert_eq!(cell[1]["value"], json!("1.3580246791358024679"));
    assert_eq!(cell[2]["value"], json!("11"));
    assert_eq!(cell[3]["value"], json!({"amount": "1180.75", "currency": "USD"}));
}

/// R5: one group below the first edge, one between each pair, one from the last up; an edge
/// belongs to the group it starts.
#[test]
fn number_edges() {
    let dataset = one(&json!({"rows": [{"key": "s", "field": "score", "bucket": {"edges": [0, 10, 25]}}]}));
    let result = sales(&json!({})).run(&dataset, &json!({})).unwrap();
    let dataset = &result["datasets"][0];
    let rows: Vec<&Value> = dataset["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["keys"][0])
        .collect();
    assert_eq!(
        json!(rows),
        json!([
            {"value": null, "to": "0", "label": "< 0"},
            {"value": "0", "to": "10", "label": "0 – 10"},
            {"value": "10", "to": "25", "label": "10 – 25"},
            {"value": "25", "to": null, "label": "≥ 25"},
            {"value": null, "label": "(empty)"},
        ])
    );
    let counts: Vec<&Value> = dataset["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r[0][0]["value"])
        .collect();
    assert_eq!(json!(counts), json!(["1", "1", "4", "4", "1"]));
}

/// R16: buckets by time, options in their order, anything else by the first value.
#[test]
fn default_order() {
    let of = |field: &str| {
        let shown = at(&json!({"rows": [{"key": "k", "field": field}], "values": sum()}));
        shown[1..]
            .iter()
            .map(|row| row.split(':').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(of("stage"), ["open", "won", "lost", "-"]);
    assert_eq!(of("account.grade"), ["b", "a", "c", "-"]);
    assert_eq!(of("renewal"), ["false", "true", "-"]);
    let years = at(&json!({"rows": [{"key": "y", "field": "closedOn", "bucket": "year"}], "values": sum()}));
    assert_eq!(
        years,
        ["total", "2025-01-01: 130.00 USD", "2026-01-01: 1050.75 USD", "-: -"]
    );
    // A given order, two terms; the second decides inside a tie, and empty stays last.
    let sorted = at(&json!({
        "rows": [{"key": "o", "field": "score"}], "values": [{"key": "n", "fn": "count"}],
        "sort": [{"by": "n", "dir": "desc"}, {"by": "o", "dir": "desc"}],
    }));
    assert_eq!(sorted[1..4], ["10: 2", "50: 1", "40: 1"]);
    assert_eq!(sorted.last().unwrap(), "-: 1");
}

/// R16, R28: values, then "No access", then empty, then "Other", then the total.
#[test]
fn other_is_last() {
    let world = sales(&json!({"scopes": {"accounts": {"rows": {"region": {"in": ["north", "south"]}}}}}));
    let of = |more: Value| {
        let mut dataset = json!({
            "rows": [{"key": "r", "field": "account.region"}], "values": sum(), "totals": ["rows"],
            "sort": [{"by": "sum", "dir": "asc"}],
        });
        crate::testing::merge(&mut dataset, &more);
        shown(&world, &dataset)
    };
    // Cedar (east) and Dune (no region) are both accounts this caller cannot open.
    assert_eq!(
        of(json!({})),
        [
            "total",
            "north: 270.00 USD",
            "south: 780.50 USD",
            "noAccess: 70.25 USD",
            "-: 60.00 USD",
            "total: 1180.75 USD"
        ]
    );
    assert_eq!(
        of(json!({"limit": {"rows": 1, "other": true}})),
        ["total", "north: 270.00 USD", "other: 910.75 USD", "total: 1180.75 USD"]
    );
    // Without "Other", the total still covers every group, and the result says so.
    let mut covers = one(&json!({"rows": [{"key": "s", "field": "stage"}], "limit": {"rows": 1}, "totals": ["rows"]}));
    let result = world.run(&covers, &json!({})).unwrap();
    assert_eq!(result["datasets"][0]["totalsCoverAll"], true);
    covers["datasets"][0]["limit"]["rows"] = json!(4);
    let result = world.run(&covers, &json!({})).unwrap();
    assert_eq!(result["datasets"][0].get("totalsCoverAll"), None);
}

/// R16: a limit keeps groups of the outermost row key, each whole.
#[test]
fn limit_is_on_the_outer_key() {
    let of = |sort: Value| {
        at(&json!({
            "rows": [{"key": "a", "field": "account.grade"}, {"key": "s", "field": "stage"}],
            "values": [{"key": "n", "fn": "count"}, {"key": "twice", "calc": {"expression": "n * 2"}}],
            "sort": sort, "limit": {"rows": 1, "other": true}, "totals": ["rows", "subtotals"],
        }))
    };
    let expected = [
        "total",
        "a,open: 0 0",
        "a,won: 3 6",
        "a,lost: 2 4",
        "a,-: 1 2",
        "subtotal a: 6 12",
        "other: 5 10",
        "total: 11 22",
    ];
    let of = |sort: Value| {
        let mut shown = of(sort);
        shown.retain(|row| !row.contains(",open"));
        shown
    };
    let expected: Vec<&str> = expected.into_iter().filter(|row| !row.contains(",open")).collect();
    let by_stage = json!([{"by": "n", "dir": "desc"}, {"by": "s"}]);
    let mut shown = of(by_stage);
    shown.sort();
    let mut sorted = expected.clone();
    sorted.sort_unstable();
    assert_eq!(shown, sorted);
    // By a calculation the groups are chosen here, not by the database: the same groups.
    let mut by_calc = of(json!([{"by": "twice", "dir": "desc"}, {"by": "s"}]));
    by_calc.sort();
    assert_eq!(by_calc, sorted);
}
