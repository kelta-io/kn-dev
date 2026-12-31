#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{one, problems, sales, shown};

fn at(dataset: &Value) -> Vec<String> {
    shown(&sales(&json!({})), dataset)
}

fn found(values: Value, more: Value) -> Vec<String> {
    let mut dataset = json!({"values": values});
    crate::testing::merge(&mut dataset, &more);
    problems(&sales(&json!({})), &one(&dataset))
}

fn count() -> Value {
    json!({"key": "n", "fn": "count"})
}

fn cash() -> Value {
    json!({"key": "cash", "fn": "sum", "field": "amount.amount"})
}

/// R12: an expression over the values before it, exact, in the table's lines and totals alike.
#[test]
fn expressions() {
    let values = json!([
        count(),
        {"key": "won", "fn": "count", "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}},
        {"key": "rate", "calc": {"expression": "won / n"}},
        {"key": "left", "calc": {"expression": "1 - rate"}},
        cash(),
        {"key": "each", "calc": {"expression": "DIVIDE(cash, n, \"HALF_EVEN\")"}},
    ]);
    assert_eq!(
        at(&json!({"rows": [{"key": "g", "field": "account.grade"}], "values": values, "totals": ["rows"]})),
        [
            "total",
            "a: 6 3 0.5 0.5 340.25 USD 56.71 USD",
            "b: 3 2 0.666667 0.333333 780.50 USD 260.17 USD",
            "c: 1 1 1 0 - -",
            "-: 1 1 1 0 60.00 USD 60.00 USD",
            "total: 11 7 0.636364 0.363636 1180.75 USD 107.34 USD",
        ]
    );
    // Only values before it, and only what the engine can work out.
    for (expression, starts) in [
        ("later + 1", "REPORT_KEY_UNKNOWN"),
        ("n +", "REPORT_CALC_INVALID"),
        ("TOTAL(n)", "REPORT_CALC_INVALID"),
    ] {
        let found = found(
            json!([count(), {"key": "c", "calc": {"expression": expression}}]),
            json!({}),
        );
        assert!(
            found.first().is_some_and(|p| p.starts_with(starts)),
            "{expression}: {found:?}"
        );
    }
}

/// R12: each function of a finished table.
#[test]
fn each_function() {
    let months = |calc: Value| {
        let mut calc = calc;
        calc["value"] = json!("n");
        let shown = at(&json!({
            "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-05-01"}}]},
            "compare": "previous-year", "totals": ["rows"],
            "rows": [{"key": "m", "field": "closedOn", "bucket": "month"}],
            "values": [count(), {"key": "c", "calc": calc}],
        }));
        shown[1..]
            .iter()
            .map(|row| row.rsplit(' ').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    // n is 2, 1, 1, 0 and was 1, 0, 1, 0.
    assert_eq!(months(json!({"fn": "runningTotal"})), ["2/1", "3/1", "4/2", "4/2", "-"]);
    assert_eq!(months(json!({"fn": "change"})), ["1", "1", "0", "0", "2"]);
    assert_eq!(months(json!({"fn": "changeRatio"})), ["1", "-", "0", "-", "1"]);
    assert_eq!(months(json!({"fn": "rank"})), ["1/1", "2/3", "2/1", "4/3", "-"]);
    assert_eq!(
        months(json!({"fn": "shareOf", "of": "column"})),
        ["0.5/0.5", "0.25/0", "0.25/0.5", "0/0", "1/1"]
    );
    assert_eq!(
        months(json!({"fn": "movingAverage", "window": 2})),
        ["2/1", "1.5/0.5", "1/0.5", "0.5/0.5", "-"]
    );

    // Shares of the row and of everything, over the records and not the cells shown.
    let share = |of: &str| {
        at(&json!({
            "rows": [{"key": "g", "field": "account.grade"}], "columns": [{"key": "s", "field": "renewal"}],
            "totals": ["rows", "columns"],
            "values": [{"key": "n", "fn": "count"}, {"key": "c", "calc": {"fn": "shareOf", "value": "n", "of": of}}],
        }))[1]
            .clone()
    };
    assert_eq!(share("row"), "a: 2 0.333333 | 3 0.5 | 1 0.166667 | 6 1");
    assert_eq!(share("total"), "a: 2 0.181818 | 3 0.272727 | 1 0.090909 | 6 0.545455");

    // A running total starts again in each outer group.
    let nested = at(&json!({
        "rows": [{"key": "g", "field": "account.region"}, {"key": "y", "field": "closedOn", "bucket": "year"}],
        "filter": {"all": [{"field": "account.region", "op": "in", "value": ["north", "south"]}]},
        "values": [count(), {"key": "c", "calc": {"fn": "runningTotal", "value": "n"}}],
    }));
    assert_eq!(
        nested,
        [
            "total",
            "north,2025-01-01: 1 1",
            "north,2026-01-01: 2 3",
            "south,2025-01-01: 1 1",
            "south,2026-01-01: 2 3"
        ]
    );
    for fn_ in ["change", "changeRatio"] {
        assert_eq!(
            found(
                json!([count(), {"key": "c", "calc": {"fn": fn_, "value": "n"}}]),
                json!({})
            ),
            ["REPORT_CALC_COMPARE /datasets/0/values/1/calc/fn"]
        );
    }
}

/// R12: a calculation may use another, in any order written; not itself.
#[test]
fn cycle() {
    let calc = |key: &str, of: &str| json!({"key": key, "calc": {"fn": "runningTotal", "value": of}});
    let rows = json!({"rows": [{"key": "s", "field": "stage"}]});
    assert!(found(json!([count(), calc("a", "n"), calc("b", "a")]), rows.clone()).is_empty());
    for values in [json!([calc("a", "a")]), json!([calc("a", "b"), calc("b", "a")])] {
        let found = found(values.clone(), rows.clone());
        assert!(
            !found.is_empty() && found.iter().all(|p| p.starts_with("REPORT_CALC_CYCLE")),
            "{values}: {found:?}"
        );
    }
    let unknown = found(json!([count(), calc("a", "zz")]), rows);
    assert_eq!(unknown, ["REPORT_KEY_UNKNOWN /datasets/0/values/1/calc/value"]);
}

/// R13: nothing to divide by is an empty cell; the lines beside it stay.
#[test]
fn division_by_zero_is_empty() {
    let won = json!({"key": "won", "fn": "count", "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}});
    let values = json!([count(), won, {"key": "r", "calc": {"expression": "n / won"}}]);
    assert_eq!(
        at(&json!({"rows": [{"key": "s", "field": "stage"}], "values": values, "totals": ["rows"]})),
        [
            "total",
            "open: 1 0 -",
            "won: 7 7 1",
            "lost: 2 0 -",
            "-: 1 0 -",
            "total: 11 7 1.571429"
        ]
    );
    // A missing operand: Dune's deal has no amount.
    let values = json!([cash(), {"key": "more", "calc": {"expression": "MULTIPLY(cash, 2, \"HALF_EVEN\")"}}]);
    let shown = at(&json!({"rows": [{"key": "g", "field": "account.grade"}], "values": values}));
    assert!(shown.contains(&"c: - -".to_owned()), "{shown:?}");
}

/// R13: a calculation never adds one currency to another.
#[test]
fn mixed_currency_is_empty() {
    let fee = json!({"key": "fee", "fn": "sum", "field": "fee.amount"});
    let values = json!([cash(), fee, {"key": "c", "calc": {"expression": "cash + fee"}},
        {"key": "run", "calc": {"fn": "runningTotal", "value": "fee"}}]);
    assert_eq!(
        at(&json!({"rows": [{"key": "c1", "field": "fee.currency"}], "values": values, "sort": [{"by": "c1"}]})),
        [
            "total",
            "EUR: 410.50 USD 17.00 EUR - 17.00 EUR",
            "USD: 600.00 USD 11.50 USD 611.50 USD -",
            "-: 170.25 USD - - -"
        ]
    );
}
