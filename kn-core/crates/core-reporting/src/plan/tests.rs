#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{merge, one, sales, table};

fn ran(dataset: &Value) -> Vec<&'static str> {
    let world = sales(&json!({}));
    let mut reads = world.memory();
    let result = world.run_on(&one(dataset), &json!({}), &mut reads).unwrap();
    assert_eq!(result["datasets"][0]["status"], "ok", "{result:#}");
    reads.statements
}

/// R36: each statement at most once, and the same number however many groups there are.
#[test]
fn statement_count_is_bounded() {
    let of = |more: Value| {
        let mut dataset = json!({"rows": [{"key": "r", "field": "account.region"}], "totals": ["rows"]});
        merge(&mut dataset, &more);
        ran(&dataset)
    };
    let year =
        json!({"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2027-01-01"}}]});
    assert_eq!(of(json!({})), ["groups"]);
    assert_eq!(of(json!({"limit": {"rows": 1}})), ["top", "groups"]);
    assert_eq!(
        of(json!({"limit": {"rows": 1, "other": true}})),
        ["top", "groups", "groups"]
    );
    // Nothing is left out: no "Other" to read.
    assert_eq!(of(json!({"limit": {"rows": 10, "other": true}})), ["top", "groups"]);
    let months = json!([{"key": "m", "field": "closedOn", "bucket": "month"}, {"key": "s", "field": "seenAt", "bucket": "year"}]);
    assert_eq!(of(json!({"columns": months})), ["extent", "groups"]);
    let most = json!({
        "columns": months, "limit": {"rows": 1, "other": true}, "filter": year, "compare": "previous-year",
    });
    // The most there can be: the dates, the choice, the groups and "Other", twice.
    assert_eq!(of(most), ["extent", "top", "groups", "groups", "groups", "groups"]);
    // By a calculation the database cannot choose: every group is read instead (R37).
    let by_calc = json!({
        "values": [{"key": "n", "fn": "count"}, {"key": "c", "calc": {"expression": "n * 2"}}],
        "sort": [{"by": "c", "dir": "desc"}], "limit": {"rows": 1, "other": true},
    });
    assert_eq!(of(by_calc), ["groups", "groups"]);
    assert_eq!(
        ran(&json!({"kind": "records", "fields": [{"key": "a", "field": "name"}]})),
        ["records"]
    );
}

/// R35: how a date reads is its reader's, so its key has no label, cut into periods or not. A number
/// range has its own.
#[test]
fn a_date_has_no_label() {
    let world = sales(&json!({}));
    let keys = |key: Value| {
        let result = world.run(&one(&json!({"rows": [key]})), &json!({})).unwrap();
        let rows = result["datasets"][0]["rows"].as_array().unwrap().clone();
        let keys: Vec<Value> = rows.iter().filter_map(|row| row["keys"].get(0).cloned()).collect();
        assert!(!keys.is_empty());
        keys
    };
    for field in ["closedOn", "seenAt"] {
        for unit in [
            json!("week"),
            json!("month"),
            json!("quarter"),
            json!("year"),
            Value::Null,
        ] {
            let mut key = json!({"key": "d", "field": field});
            if !unit.is_null() {
                key["bucket"] = unit.clone();
            }
            for key in keys(key) {
                // An empty group is words, not a date.
                assert!(
                    key["value"].is_null() || key.get("label").is_none(),
                    "{field} {unit}: {key}"
                );
            }
        }
    }
    let ranges = keys(json!({"key": "a", "field": "score", "bucket": {"edges": ["10", "50"]}}));
    assert!(ranges.iter().any(|key| key["label"] == "10 – 50"), "{ranges:?}");
}

/// R38: past the setting nothing is served, not a part.
#[test]
fn too_many_groups_is_no_table() {
    let world = |most: u64| sales(&json!({"limits": {"maxGroups": most}}));
    let of = |most: u64, dataset: Value| {
        let result = world(most).run(&one(&dataset), &json!({})).unwrap();
        result["datasets"][0].clone()
    };
    let regions = json!({"rows": [{"key": "r", "field": "account.region"}]});
    assert_eq!(of(4, regions.clone())["status"], "ok");
    let refused = of(3, regions);
    assert_eq!(
        (&refused["status"], &refused["meta"]),
        (&json!("tooLarge"), &json!({"limit": 3}))
    );
    assert!(refused.get("rows").is_none() && refused["hint"].is_string());
    // Rows by columns, empty ones filled in: 3 months by 4 stages.
    let wide = json!({
        "rows": [{"key": "m", "field": "closedOn", "bucket": "month"}], "columns": [{"key": "s", "field": "stage"}],
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-07-01"}}]},
    });
    assert_eq!(of(18, wide.clone())["status"], "ok");
    assert_eq!(of(17, wide.clone())["status"], "tooLarge");
    // A century of days is refused before any day is read.
    let mut days = wide;
    days["rows"][0]["bucket"] = json!("day");
    days["filter"]["all"][0]["value"] = json!({"from": "1926-01-01", "to": "2026-07-01"});
    assert_eq!(of(5000, days)["status"], "tooLarge");
}

/// R40: what finished is served; what did not says so, and nothing after it runs.
#[test]
fn a_timeout_keeps_what_finished() {
    let world = sales(&json!({}));
    let count = json!([{"key": "n", "fn": "count"}]);
    let rows = json!([{"key": "s", "field": "stage"}]);
    let of = |key: &str| json!({"key": key, "collection": "deals", "rows": rows, "values": count});
    let blend = |key: &str, members: [&str; 2]| {
        json!({"key": key, "kind": "blend", "of": members, "on": [["s", "s"]],
            "values": [{"key": "v", "from": {"dataset": members[1], "value": "n"}}]})
    };
    let definition = json!({"schemaVersion": 1, "datasets":
        [of("a"), of("b"), of("c"), blend("whole", ["a", "b"]), blend("half", ["b", "c"])]});
    let mut reads = world.memory();
    reads.stop_after = Some(2);
    let result = world.run_on(&definition, &json!({}), &mut reads).unwrap();
    let statuses: Vec<&Value> = result["datasets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["status"])
        .collect();
    assert_eq!(json!(statuses), json!(["ok", "ok", "timedOut", "ok", "timedOut"]));
    assert_eq!(reads.statements.len(), 3);
}

/// R17: subtotals and totals are worked out from the records, so an average stays right.
#[test]
fn totals_are_no_sums() {
    let world = sales(&json!({}));
    let dataset = one(&json!({
        "rows": [{"key": "g", "field": "account.grade"}, {"key": "s", "field": "stage"}],
        "values": [{"key": "avg", "fn": "avg", "field": "score"}, {"key": "who", "fn": "countDistinct", "field": "account"}],
        "sort": [{"by": "g"}, {"by": "s"}], "totals": ["rows", "subtotals"],
    }));
    let result = world.run(&dataset, &json!({})).unwrap();
    let shown = table(&result["datasets"][0]);
    assert!(shown.contains(&"subtotal a: 10 2".to_owned()), "{shown:#?}");
    assert_eq!(shown.last().unwrap(), "total: 19.5 4");
}

/// R30, R31, R32: what a hidden field takes away.
#[test]
fn hidden_fields() {
    let world = sales(&json!({"scopes": {"deals": {"hidden": ["discount", "stage"]}}}));
    let of = |dataset: Value| {
        let result = world.run(&one(&dataset), &json!({})).unwrap();
        result["datasets"][0].clone()
    };
    let values = json!([
        {"key": "n", "fn": "count"}, {"key": "d", "fn": "sum", "field": "discount"},
        {"key": "c", "calc": {"expression": "d / n"}},
        {"key": "won", "fn": "count", "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}},
    ]);
    let removed = of(
        json!({"rows": [{"key": "s", "field": "stage"}], "columns": [{"key": "r", "field": "renewal"}], "values": values}),
    );
    assert_eq!(removed["hidden"], json!({"rows": 1, "columns": 0, "values": 3}));
    assert_eq!(table(&removed), ["false | true | -", "total: 5 | 4 | 2"]);
    let by_stage = json!([{"field": "stage", "op": "eq", "value": "won"}]);
    for decided in [
        json!({"filter": {"all": by_stage}}),
        json!({"filter": {"any": [by_stage[0], {"field": "score", "op": "gt", "value": 1}]}}),
        json!({"rows": [{"key": "s", "field": "stage"}, {"key": "r", "field": "renewal"}], "sort": [{"by": "s"}]}),
        json!({"rows": [{"key": "r", "field": "renewal"}], "values": values, "sort": [{"by": "d"}]}),
        json!({"rows": [{"key": "r", "field": "renewal"}], "values": values, "sort": [{"by": "c"}]}),
        json!({"rows": [{"key": "s", "field": "stage"}], "limit": {"rows": 1}}),
    ] {
        let refused = of(decided.clone());
        assert_eq!(refused["status"], "refused", "{decided}: {refused:#}");
        assert_eq!(refused["reason"], "HIDDEN_FIELD_DECIDES");
    }
    let closed = sales(&json!({"scopes": {"deals": "none"}}));
    let result = closed.run(&one(&json!({})), &json!({})).unwrap();
    assert_eq!(
        result["datasets"][0],
        json!({"key": "d", "kind": "groups", "status": "noAccess"})
    );
}
