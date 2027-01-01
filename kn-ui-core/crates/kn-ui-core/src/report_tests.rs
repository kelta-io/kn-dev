use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::*;
use crate::models::report_harness as harness;

#[test]
fn block_form() {
    harness::with_env(|env| {
        let form = super::block_form(&harness::dataset(), env);
        let rows = form["rows"].as_array().expect("rows");
        // Three cities by two stages, less the pair the data never had; no subtotal, no total.
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows[0],
            json!({
                "id": "0-0",
                "region": {"value": "North", "label": "North"},
                "city": {"value": "Kiel", "label": "Kiel"},
                "stage": {"value": "open", "label": "Open"},
                "amount": 10,
                "previous": {"amount": 8},
            })
        );
        assert_eq!(
            form["total"],
            json!({"amount": 76, "previous": {"amount": 40}})
        );
    });
}

#[test]
fn block_form_of_a_list_a_withheld_key_and_money() {
    harness::with_env(|env| {
        let list = json!({"key": "deals", "kind": "records", "status": "ok",
            "fields": [{"key": "name", "label": "Name", "type": "text"},
                {"key": "amount", "label": "Amount", "type": "money"}],
            "rows": [{"id": "d1", "cells": [{"value": "One"},
                {"value": {"amount": "12.50", "currency": "EUR"}}]}],
            "more": false, "hidden": {"rows": 0, "columns": 0, "values": 0}, "notes": []});
        let form = super::block_form(&list, env);
        assert_eq!(form["rows"][0]["id"], "d1");
        assert_eq!(form["rows"][0]["amount"]["value"], "12.50");
        assert_eq!(
            form["rows"][0]["amount"]["label"],
            "⟦currency:12.5|currency=EUR⟧"
        );

        let mut table = harness::dataset();
        table["rows"][0]["keys"][0] = json!({"state": "noAccess"});
        let form = super::block_form(&table, env);
        assert_eq!(form["rows"][0]["region"]["state"], "noAccess");
        // Its value is no text of the record.
        assert_eq!(form["rows"][0]["region"]["value"], "$noAccess");
    });
}

/// Kn-dev spec p11/02 R41: a period reads by its unit, in the reader's words. Its key has the date
/// of the zone the run cut it in, whatever zone the page has.
#[test]
fn a_period_reads_by_its_unit() {
    harness::with_env(|env| {
        let label = |kind: &str, unit: &str, value: &str| {
            let column = json!({"key": "p", "label": "P", "type": kind, "bucket": unit});
            super::key_label(&column, &json!({"value": value}), env)
        };
        for (unit, day, text) in [
            ("day", "2026-01-05", "⟦date:2026-01-05⟧"),
            ("week", "2026-01-05", "⟦date:2026-01-05⟧"),
            ("month", "2026-01-01", "⟦date:2026-01-01|style=monthYear⟧"),
            ("quarter", "2026-04-01", "⟦date:2026-04-01|style=monthYear⟧"),
            ("year", "2026-01-01", "⟦date:2026-01-01|style=year⟧"),
        ] {
            assert_eq!(label("date", unit, day), text, "{unit}");
            // Midnight in Auckland and in Denver is another day in Berlin, where the page is.
            for offset in ["+13:00", "-07:00"] {
                let start = format!("{day}T00:00:00{offset}");
                assert_eq!(label("datetime", unit, &start), text, "{unit} {start}");
            }
        }
        assert_eq!(
            label("datetime", "hour", "2026-01-05T10:00:00+01:00"),
            "⟦datetime:2026-01-05T09:00:00Z|timeZone=Europe/Berlin⟧"
        );
        // A range of numbers has the server's words, and a date no unit cut is a date.
        let ranges =
            json!({"key": "p", "label": "P", "type": "number", "bucket": {"edges": ["10"]}});
        let range = json!({"value": null, "to": "10", "label": "< 10"});
        assert_eq!(super::key_label(&ranges, &range, env), "< 10");
        let day = json!({"key": "p", "label": "P", "type": "date"});
        assert_eq!(
            super::key_label(&day, &json!({"value": "2026-01-05"}), env),
            "⟦date:2026-01-05⟧"
        );
    });
}

/// A chart's groups and a cross table's read as the block form says them.
#[test]
fn a_month_in_the_block_form() {
    harness::with_env(|env| {
        let mut table = harness::dataset();
        table["rowKeys"][0] =
            json!({"key": "month", "label": "Month", "type": "date", "bucket": "month"});
        table["rows"][0]["keys"][0] = json!({"value": "2026-01-01"});
        let form = super::block_form(&table, env);
        assert_eq!(
            form["rows"][0]["month"],
            json!({"value": "2026-01-01", "label": "⟦date:2026-01-01|style=monthYear⟧"})
        );
    });
}

fn param(value: Value) -> Param {
    Param::of(&value, 0, "p", &Default::default()).expect("a parameter")
}

#[test]
fn an_address_takes_only_what_a_parameter_accepts() {
    let period =
        param(json!({"key": "period", "type": "dateRange", "label": "P", "required": true}));
    assert_eq!(
        period.addressed("last-month"),
        Ok(json!({"preset": "last-month"}))
    );
    assert_eq!(
        period.addressed("2026-01-01..2026-02-01"),
        Ok(json!({"from": "2026-01-01", "to": "2026-02-01"}))
    );
    for bad in [
        "",
        "sometime",
        "2026-02-01..2026-01-01",
        "2026-1-1..2026-02-01",
        "2026-02-30..2026-03-01",
    ] {
        assert_eq!(period.addressed(bad), Err(Unusable), "{bad}");
    }
    let names = param(json!({"key": "n", "type": "text", "label": "N", "multiple": true}));
    let value = json!(["a,b", "50%"]);
    assert_eq!(names.address(&value), "a%2Cb,50%25");
    assert_eq!(names.addressed("a%2Cb,50%25"), Ok(value));
    let stage = param(json!({"key": "s", "type": "choice", "label": "S",
        "options": [{"value": "open", "label": "Open"}]}));
    assert_eq!(stage.addressed("open"), Ok(json!("open")));
    assert_eq!(stage.addressed("lost"), Err(Unusable));
    assert_eq!(stage.addressed(""), Ok(Value::Null));
    let above = param(json!({"key": "a", "type": "number", "label": "A"}));
    assert!(above.addressed("007.50").is_ok());
    assert_eq!(above.addressed("many"), Err(Unusable));
}

#[test]
fn the_definition_is_the_layout_with_an_input_per_parameter() {
    harness::with_env(|env| {
        let catalog: BTreeMap<String, Value> = harness::catalog()
            .as_array()
            .expect("entries")
            .iter()
            .map(|entry| {
                (
                    entry["key"].as_str().unwrap_or_default().to_owned(),
                    entry.clone(),
                )
            })
            .collect();
        let resource = harness::resource(harness::ALL)["data"].clone();
        let (definition, state) = open(&resource, &catalog, env).expect("a page");
        let root = &definition["nodes"][0];
        assert_eq!(root["type"], KEY);
        let inputs: Vec<&str> = root["slots"]["parameters"]
            .as_array()
            .expect("inputs")
            .iter()
            .filter_map(|node| node["type"].as_str())
            .collect();
        assert_eq!(
            inputs,
            ["kn.date-range-input", "kn.choice-input", "kn.text-input"]
        );
        assert_eq!(root["slots"]["children"], harness::layout()["nodes"]);
        assert_eq!(state.params.len(), 3);
        assert_eq!(state.shown, Map::new());
    });
}
