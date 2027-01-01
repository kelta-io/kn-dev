use serde_json::json;

use super::*;
use crate::model;

fn condition(value: Value) -> Condition {
    serde_json::from_value(value).expect("a condition")
}

/// Two regions and their total, each with a comparison.
fn table() -> Value {
    let cell = |now: &str, before: &str| json!([[{"value": now, "previous": before}]]);
    json!({"datasets": [
        {
            "key": "won", "kind": "groups", "status": "ok",
            "rowKeys": [{"key": "region"}], "columnKeys": [], "values": [{"key": "deals"}],
            "rows": [
                {"kind": "group", "keys": [{"value": "north"}]},
                {"kind": "group", "keys": [{"value": "south"}]},
                {"kind": "total", "keys": []},
            ],
            "columns": [{"kind": "total", "keys": []}],
            "cells": [cell("90", "100"), cell("12", "10"), cell("102", "110")],
            "hidden": {"rows": 0, "columns": 0, "values": 0}, "notes": [],
        },
        {
            "key": "late", "kind": "records", "status": "ok", "fields": [], "rows": [{"id": "1", "cells": []}],
            "more": false, "hidden": {"rows": 0, "columns": 0, "values": 0}, "notes": [],
        },
    ]})
}

fn over(of: &str, is: &str, amount: &str) -> Condition {
    condition(json!({"dataset": "won", "value": "deals", "of": of, "is": is, "amount": amount}))
}

/// R7: each kind, on the line and past it.
#[test]
fn each_kind() {
    let result = table();
    for (is, amount, expected) in [
        ("above", "101.5", Judged::Holds),
        ("above", "102", Judged::DoesNot),
        ("below", "103", Judged::Holds),
        ("below", "102", Judged::DoesNot),
        ("fallsBy", "0.07", Judged::Holds),
        ("fallsBy", "0.08", Judged::DoesNot),
        ("risesBy", "0.01", Judged::DoesNot),
    ] {
        assert_eq!(over("total", is, amount).judge(&result), expected, "{is} {amount}");
    }
    let some = condition(json!({"dataset": "late", "is": "notEmpty"}));
    assert_eq!(some.judge(&result), Judged::Holds);
    let mut none = result;
    none["datasets"][1]["rows"] = json!([]);
    assert_eq!(some.judge(&none), Judged::DoesNot);
}

/// R7: one group is enough, and the total is not a group.
#[test]
fn any_group() {
    let result = table();
    assert_eq!(over("anyGroup", "risesBy", "0.2").judge(&result), Judged::Holds);
    assert_eq!(over("anyGroup", "above", "100").judge(&result), Judged::DoesNot);
    assert_eq!(over("anyGroup", "below", "13").judge(&result), Judged::Holds);
}

/// R7: once when it starts to hold, and again only after it has stopped.
#[test]
fn on_change_once() {
    let mut held = false;
    let mut sent = Vec::new();
    for judged in [
        Judged::Holds,
        Judged::Holds,
        Judged::Unknown,
        Judged::Holds,
        Judged::DoesNot,
        Judged::Holds,
    ] {
        let (send, now) = judged.sends(Repeat::OnChange, held);
        held = now;
        sent.push(send);
    }
    assert_eq!(sent, [true, false, false, false, false, true]);
    assert_eq!(Judged::Holds.sends(Repeat::Always, true), (true, true));
}

/// R7: what this person cannot see, or what did not finish, sends nothing in either direction.
#[test]
fn refused_sends_nothing() {
    for status in ["refused", "noAccess", "tooLarge", "timedOut"] {
        let stopped = json!({"datasets": [{"key": "won", "kind": "groups", "status": status}]});
        for is in ["above", "below"] {
            assert_eq!(over("total", is, "1").judge(&stopped), Judged::Unknown, "{status}");
        }
        let some = condition(json!({"dataset": "won", "is": "notEmpty"}));
        assert_eq!(some.judge(&stopped), Judged::Unknown, "{status}");
    }
    let mut hidden = table();
    hidden["datasets"][0]["values"] = json!([]);
    assert_eq!(over("total", "below", "1000").judge(&hidden), Judged::Unknown);
    let mut coarser = table();
    coarser["datasets"][0]["hidden"]["rows"] = json!(1);
    assert_eq!(over("anyGroup", "below", "1000").judge(&coarser), Judged::Unknown);
    assert_eq!(over("total", "below", "1000").judge(&coarser), Judged::Holds);
    let mut mixed = table();
    mixed["datasets"][0]["cells"][2] = json!([[{"value": null}]]);
    assert_eq!(over("total", "below", "1").judge(&mixed), Judged::DoesNot);
    mixed["datasets"][0]["notes"] = json!(["CURRENCIES_MIXED"]);
    assert_eq!(over("total", "below", "1").judge(&mixed), Judged::Unknown);
}

/// R7, R16: what a report can answer, and the member that it cannot.
#[test]
fn fits_its_report() {
    let count = json!([{"key": "deals", "fn": "count"}]);
    let region = json!([{"key": "region", "field": "region"}]);
    let (definition, problems) = model::read(&json!({"schemaVersion": 1, "datasets": [
        {"key": "won", "collection": "deals", "values": count, "rows": region, "totals": ["rows"]},
        {"key": "plain", "collection": "deals", "values": count, "rows": region},
        {"key": "late", "kind": "records", "collection": "deals", "fields": region},
    ]}));
    let keys: Vec<&str> = definition.datasets.iter().map(|dataset| dataset.key.as_str()).collect();
    assert_eq!(keys, ["won", "plain", "late"], "{problems:?}");
    let fits = |value: Value| condition(value).fits(&definition).err();
    let on = |dataset: &str, of: &str, is: &str, amount: &str| json!({"dataset": dataset, "value": "deals", "of": of, "is": is, "amount": amount});
    assert_eq!(fits(on("won", "total", "above", "5")), None);
    assert_eq!(fits(on("plain", "anyGroup", "below", "-5")), None);
    assert_eq!(fits(json!({"dataset": "late", "is": "notEmpty"})), None);
    assert_eq!(fits(on("gone", "total", "above", "5")), Some(Misfit::Dataset));
    assert_eq!(fits(on("plain", "total", "above", "5")), Some(Misfit::Of));
    assert_eq!(fits(on("won", "total", "risesBy", "0.1")), Some(Misfit::Is));
    assert_eq!(fits(on("won", "total", "above", "many")), Some(Misfit::Amount));
    assert_eq!(fits(on("late", "total", "above", "5")), Some(Misfit::Is));
    let mut other = on("won", "total", "above", "5");
    other["value"] = json!("amount");
    assert_eq!(fits(other), Some(Misfit::Value));
}
