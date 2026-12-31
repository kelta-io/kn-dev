#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::problem;
use crate::testing::{World, one, problems, sales, shown};

fn found(dataset: &Value) -> Vec<String> {
    problems(&sales(&json!({})), &one(dataset))
}

fn row(field: &str) -> Value {
    json!({"rows": [{"key": "r", "field": field}]})
}

/// K3: amounts in more than one currency are never added.
#[test]
fn open_currency_is_a_problem() {
    let fee = json!([{"key": "f", "fn": "sum", "field": "fee.amount"}]);
    assert_eq!(
        found(&json!({"values": fee})),
        ["REPORT_CURRENCY_OPEN /datasets/0/values/0/field"]
    );
    let one_currency = json!([{"field": "fee.currency", "op": "eq", "value": "EUR"}]);
    for closed in [
        json!({"values": fee, "filter": {"all": one_currency}}),
        json!({"values": fee, "rows": [{"key": "c", "field": "fee.currency"}]}),
        json!({"values": fee, "columns": [{"key": "c", "field": "fee.currency"}]}),
        json!({"values": [{"key": "f", "fn": "sum", "field": "fee.amount", "filter": {"all": one_currency}}]}),
        json!({"values": [{"key": "f", "fn": "sum", "field": "amount.amount"}]}),
    ] {
        assert!(found(&closed).is_empty(), "{closed}: {:?}", found(&closed));
    }
    // Either of two conditions pins nothing.
    let either =
        json!({"values": fee, "filter": {"any": [one_currency[0], {"field": "score", "op": "gt", "value": 1}]}});
    assert_eq!(found(&either).len(), 1);
    // Split by currency, a total over both is empty and says why.
    let world = sales(&json!({}));
    let split = one(&json!({"values": fee, "rows": [{"key": "c", "field": "fee.currency"}], "totals": ["rows"]}));
    let result = world.run(&split, &json!({})).unwrap();
    assert_eq!(result["datasets"][0]["notes"], json!(["CURRENCIES_MIXED"]));
    assert_eq!(
        crate::testing::table(&result["datasets"][0]),
        ["total", "EUR: 17.00 EUR", "USD: 11.50 USD", "-: -", "total: -"]
    );
}

/// R4: a path goes through at most the setting's number of records.
#[test]
fn path_depth() {
    assert!(found(&row("account.region")).is_empty());
    assert!(found(&row("account.parent.region")).is_empty());
    assert_eq!(
        found(&row("account.parent.parent.region")),
        ["REPORT_PATH_TOO_LONG /datasets/0/rows/0/field"]
    );
    assert_eq!(
        found(&row("stage.region")),
        ["REPORT_PATH_INVALID /datasets/0/rows/0/field"]
    );
    assert_eq!(
        found(&row("account.colour")),
        ["REPORT_FIELD_UNAVAILABLE /datasets/0/rows/0/field"]
    );
}

/// R4: a path to many records is refused, and the hint says where to start.
#[test]
fn child_path_hint() {
    let world = sales(&json!({}));
    let of_accounts = json!({"collection": "accounts", "rows": [{"key": "r", "field": "deals.stage"}]});
    let (checked, _) = world.check(&one(&of_accounts));
    let problem = checked.problems[0].json();
    assert_eq!(problem["code"], "REPORT_PATH_TO_MANY", "{problem}");
    assert!(
        problem["hint"]
            .as_str()
            .unwrap()
            .starts_with("Start the dataset from \"deals\""),
        "{problem}"
    );
}

/// R5: what records can be grouped by, and the bucket each type takes.
#[test]
fn key_types() {
    for good in [
        "stage",
        "name",
        "renewal",
        "account",
        "ownedBy",
        "discount",
        "closedOn",
        "fee.currency",
        "id",
    ] {
        assert!(found(&row(good)).is_empty(), "{good}: {:?}", found(&row(good)));
    }
    for (bad, code) in [
        ("fee", "REPORT_FIELD_NOT_GROUPABLE"),
        ("nothing", "REPORT_FIELD_UNAVAILABLE"),
    ] {
        assert_eq!(found(&row(bad)), [format!("{code} /datasets/0/rows/0/field")]);
    }
    let bucket = |field: &str, bucket: Value| found(&json!({"rows": [{"key": "r", "field": field, "bucket": bucket}]}));
    for unit in ["day", "week", "month", "quarter", "year", "auto"] {
        assert!(bucket("closedOn", json!(unit)).is_empty(), "{unit}");
        assert!(bucket("seenAt", json!(unit)).is_empty(), "{unit}");
    }
    assert!(bucket("seenAt", json!("hour")).is_empty());
    assert!(bucket("score", json!({"edges": [0, 10]})).is_empty());
    for (field, wrong) in [
        ("closedOn", json!("hour")),
        ("stage", json!("month")),
        ("score", json!("month")),
        ("closedOn", json!({"edges": [1]})),
    ] {
        assert_eq!(
            bucket(field, wrong.clone()),
            ["REPORT_BUCKET_INVALID /datasets/0/rows/0/bucket"],
            "{field} {wrong}"
        );
    }
    for edges in [json!([10, 10]), json!([10, 2])] {
        let found = bucket("score", json!({"edges": edges}));
        assert_eq!(found, ["REPORT_MEMBER_INVALID /datasets/0/rows/0/bucket/edges/1"]);
    }
}

/// R6: what each function can be worked out from.
#[test]
fn function_types() {
    let value = |fn_: &str, field: &str| {
        let mut value = json!({"key": "v", "fn": fn_, "field": field});
        if fn_ == "percentile" {
            value["p"] = json!(90);
        }
        found(&json!({"values": [value]}))
    };
    let numbers = ["score", "discount", "amount.amount"];
    for fn_ in ["sum", "avg", "min", "max", "median", "percentile"] {
        for field in numbers {
            assert!(value(fn_, field).is_empty(), "{fn_} {field}: {:?}", value(fn_, field));
        }
        for field in ["renewal", "account"] {
            assert_eq!(
                value(fn_, field),
                ["REPORT_FUNCTION_TYPE /datasets/0/values/0/field"],
                "{fn_} {field}"
            );
        }
    }
    for fn_ in ["min", "max"] {
        assert!(value(fn_, "closedOn").is_empty() && value(fn_, "seenAt").is_empty());
    }
    for fn_ in ["sum", "avg", "median", "percentile"] {
        assert_eq!(value(fn_, "closedOn").len() + value(fn_, "name").len(), 2, "{fn_}");
    }
    for field in ["stage", "account", "closedOn", "account.region"] {
        assert!(value("countDistinct", field).is_empty(), "{field}");
    }
}

fn with_metrics() -> World {
    let metric = |name: &str, more: Value| {
        let mut metric = json!({
            "name": name, "displayName": name, "collection": "deals", "active": true,
            "measure": {"kind": "sum", "field": "amount.amount"}, "dimensions": [{"field": "stage"}],
            "filter": {"stage": {"eq": "won"}}, "timeField": "closedOn",
        });
        crate::testing::merge(&mut metric, &more);
        metric
    };
    sales(&json!({"metrics": [
        metric("bookings", json!({})),
        metric("win-rate", json!({
            "measure": {"kind": "ratio", "field": null, "numerator": {"kind": "count", "filter": {"stage": {"eq": "won"}}}, "denominator": {"kind": "count"}},
            "filter": null,
        })),
        metric("spend", json!({"collection": "budgets", "measure": {"kind": "count", "field": null}, "dimensions": [], "filter": null,
            "timeField": "month"})),
    ]}))
}

/// R8: a metric keeps its measure and filter; its collection must be the dataset's.
#[test]
fn metric_values() {
    let world = with_metrics();
    let of = |name: &str, more: Value| {
        let mut dataset = json!({"values": [{"key": "m", "metric": name}]});
        crate::testing::merge(&mut dataset, &more);
        dataset
    };
    let codes = |dataset: Value| problems(&world, &one(&dataset));
    let year = json!([{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2027-01-01"}}]);
    assert!(
        codes(of(
            "bookings",
            json!({"filter": {"all": year}, "rows": [{"key": "s", "field": "stage"}]})
        ))
        .is_empty()
    );
    assert_eq!(
        codes(of("spend", json!({}))),
        ["REPORT_METRIC_COLLECTION /datasets/0/values/0/metric"]
    );
    assert_eq!(
        codes(of("nothing", json!({}))),
        ["REPORT_METRIC_UNAVAILABLE /datasets/0/values/0/metric"]
    );
    // The range is on another date than the metric's own.
    let seen = json!([{"field": "seenAt", "op": "within", "value": {"from": "2026-01-01", "to": "2027-01-01"}}]);
    assert_eq!(
        codes(of("bookings", json!({"filter": {"all": seen}}))),
        ["METRIC_TIME_FIELD_DIFFERS /datasets/0/values/0/metric"]
    );
    // §5 Q1: an undeclared split is a notice, and the report runs.
    let by_region = of("bookings", json!({"rows": [{"key": "r", "field": "account.region"}]}));
    let (checked, _) = world.check(&one(&by_region));
    let problem = checked.problems[0].json();
    assert_eq!(
        (&problem["code"], &problem["severity"]),
        (&json!("METRIC_DIMENSION_NOT_DECLARED"), &json!("notice"))
    );
    assert_eq!(
        shown(&world, &by_region),
        [
            "total",
            "north: 190.00 USD",
            "south: 280.50 USD",
            "east: 40.25 USD",
            "-: 60.00 USD"
        ]
    );
    assert_eq!(shown(&world, &of("win-rate", json!({}))), ["total", "total: 0.636364"]);
}

/// R9: how deep and how many conditions, and the operators each type takes.
#[test]
fn filter_limits() {
    let filter = |filter: Value| found(&json!({"filter": filter}));
    let is = |field: &str, op: &str, value: Value| json!({"field": field, "op": op, "value": value});
    let won = is("stage", "eq", json!("won"));
    assert!(filter(json!({"all": [{"any": [{"all": [won]}]}]})).is_empty());
    let deep = filter(json!({"all": [{"any": [{"all": [{"any": [won]}]}]}]}));
    assert_eq!(deep.len(), 1, "{deep:?}");
    assert!(deep[0].starts_with("REPORT_LIMIT_EXCEEDED"), "{deep:?}");
    let fifty: Vec<Value> = (0..50).map(|_| won.clone()).collect();
    assert!(filter(json!({"all": fifty})).is_empty());
    let two = filter(json!({"all": [{"all": fifty}, won]}));
    assert!(two[0].starts_with("REPORT_LIMIT_EXCEEDED"), "{two:?}");
    for good in [
        is("score", "gte", json!(3)),
        is("discount", "lt", json!("0.25")),
        is("account.region", "in", json!(["north", "south"])),
        is("name", "icontains", json!("deal")),
        is("account", "isnull", json!(true)),
        is("ownedBy", "eq", json!({"$user": "id"})),
        is("closedOn", "gte", json!({"$today": "-P30D"})),
        is("account", "eq", json!("acc_000000001VgEh72lXvTXmr")),
    ] {
        let found = filter(json!({"all": [good]}));
        assert!(found.is_empty(), "{good}: {found:?}");
    }
    for (bad, problem) in [
        (
            is("score", "contains", json!("3")),
            "REPORT_OPERATOR_INVALID /datasets/0/filter/all/0/op",
        ),
        (
            is("score", "eq", json!("many")),
            "REPORT_VALUE_INVALID /datasets/0/filter/all/0/value",
        ),
        (
            is("score", "within", json!({"preset": "this-year"})),
            "REPORT_OPERATOR_INVALID /datasets/0/filter/all/0/op",
        ),
        (
            is("closedOn", "within", json!({"preset": "someday"})),
            "REPORT_MEMBER_INVALID /datasets/0/filter/all/0/value",
        ),
        (
            is("account.parent", "ancestorsOf", json!("x")),
            "REPORT_OPERATOR_PATH /datasets/0/filter/all/0/op",
        ),
        (
            is("colour", "eq", json!("x")),
            "REPORT_FIELD_UNAVAILABLE /datasets/0/filter/all/0/field",
        ),
    ] {
        assert_eq!(filter(json!({"all": [bad]})), [problem], "{bad}");
    }
}

/// R21: a hidden name and a missing one read the same.
#[test]
fn hidden_reads_like_missing() {
    let hidden = sales(&json!({"scopes": {"deals": {"hidden": ["discount"]}, "accounts": "none"}}));
    let said = |field: &str| {
        let (checked, _) = hidden.check(&one(&row(field)));
        assert_eq!(checked.problems.len(), 1, "{field}");
        let mut problem = checked.problems[0].json();
        problem["detail"] = json!(problem["detail"].as_str().unwrap().replace(field, "NAME"));
        problem
    };
    assert_eq!(said("discount"), said("nothing"));
    // A collection closed to the caller hides the fields of its records.
    assert_eq!(said("account.region")["code"], "REPORT_FIELD_UNAVAILABLE");
    let from = |name: &str| problems(&hidden, &one(&json!({"collection": name})));
    assert_eq!(from("accounts"), from("nowhere"));
}

/// R23: every code the crate can answer is one the catalog lists.
#[test]
fn every_code_is_listed() {
    let listed: BTreeSet<String> = problem::codes().into_iter().collect();
    let sources = [
        include_str!("../check.rs"),
        include_str!("../model.rs"),
        include_str!("../access.rs"),
        include_str!("../filter.rs"),
        include_str!("../calc.rs"),
        include_str!("../problem.rs"),
        include_str!("../layout.rs"),
    ];
    let mut used = BTreeSet::new();
    for source in sources {
        for word in source.split(|c: char| !(c.is_ascii_uppercase() || c == '_')) {
            if (word.starts_with("REPORT_") || word.starts_with("METRIC_")) && word.len() > 10 {
                used.insert(word.to_owned());
            }
        }
    }
    let never: Vec<&String> = listed.difference(&used).collect();
    let unlisted: Vec<&String> = used.difference(&listed).collect();
    assert!(
        unlisted.is_empty() && never.is_empty(),
        "unlisted {unlisted:?}, never answered {never:?}"
    );
}
