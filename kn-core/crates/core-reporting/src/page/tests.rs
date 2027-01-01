#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{World, labels, sales};
use crate::{Paged, page};

fn paged(world: &World, definition: &Value) -> Paged {
    let mut facts = world.check(definition).1;
    loop {
        let (mut paged, checked) = page(definition, &facts);
        if checked.needs.is_empty() {
            let asked: Vec<_> = paged.options.iter().map(|(_, asked)| asked.clone()).collect();
            paged.label(labels(&asked));
            return paged;
        }
        world.facts(&checked.needs, &mut facts);
    }
}

fn definition() -> Value {
    json!({"schemaVersion": 1,
    "parameters": [
        {"key": "when", "type": "dateRange", "label": "When", "default": {"preset": "this-year"}},
        {"key": "stage", "type": "choice", "label": {"$message": "sales.stage"}, "multiple": true,
         "field": {"collection": "deals", "field": "stage"}},
        {"key": "size", "type": "choice", "label": "Size", "default": "s",
         "options": [{"value": "s", "label": "Small"}, {"value": "l", "label": {"$message": "sales.large"}}]},
        {"key": "who", "type": "reference", "label": "Account", "collection": "accounts"},
    ],
    "datasets": [
        {"key": "deals", "title": "Deals", "collection": "deals", "values": [{"key": "n", "fn": "count"}]},
        {"key": "plans", "collection": "budgets", "values": [{"key": "n", "fn": "count"}]},
        {"key": "rows", "kind": "records", "collection": "deals", "fields": [{"key": "name", "field": "name"}]},
    ]})
}

/// R25: what the parameter form needs, in the caller's words; what a run would answer; and no name
/// of what they cannot open.
#[test]
fn for_a_caller() {
    let texts = json!({"texts": {"sales.stage": "Stage", "sales.large": "Large"}});
    let page = paged(&sales(&texts), &definition());
    let [when, stage, size, who] = page.parameters.as_slice() else {
        panic!("{:?}", page.parameters)
    };
    assert_eq!(
        (&when["type"], &when["default"]["preset"]),
        (&json!("dateRange"), &json!("this-year"))
    );
    assert_eq!(
        (&stage["label"], &stage["multiple"], &stage["default"]),
        (&json!("Stage"), &json!(true), &Value::Null)
    );
    assert_eq!(
        stage["options"],
        json!([
        {"value": "open", "label": "[open]"}, {"value": "won", "label": "[won]"}, {"value": "lost", "label": "[lost]"}])
    );
    assert_eq!(
        size["options"],
        json!([{"value": "s", "label": "Small"}, {"value": "l", "label": "Large"}])
    );
    assert_eq!(
        (&who["collection"], &who["displayField"]),
        (&json!("accounts"), &json!("name"))
    );
    assert_eq!(
        page.datasets,
        json!([
            {"key": "deals", "title": "Deals", "kind": "groups", "status": "ok", "source": "d0", "drill": true},
            {"key": "plans", "title": "plans", "kind": "groups", "status": "ok", "source": "d1", "drill": true},
            {"key": "rows", "title": "rows", "kind": "records", "status": "ok", "source": "d2", "drill": false},
        ])
        .as_array()
        .unwrap()
        .clone()
    );

    let closed = sales(&json!({"scopes": {"accounts": "none", "budgets": "none", "deals": {"hidden": ["stage"]}}}));
    let page = paged(&closed, &definition());
    assert_eq!(page.parameters[1]["options"], json!([]));
    assert!(page.parameters[3].get("collection").is_none(), "{}", page.parameters[3]);
    assert_eq!(page.datasets[1]["status"], "noAccess");
    assert_eq!(page.datasets[1]["drill"], false);
}

/// A definition its collections outgrew still has a page: every dataset says it is refused.
#[test]
fn of_a_broken_definition() {
    let mut broken = definition();
    broken["datasets"][0]["values"][0] = json!({"key": "n", "fn": "sum", "field": "name"});
    let page = paged(&sales(&json!({})), &broken);
    let states: Vec<&Value> = page.datasets.iter().map(|dataset| &dataset["status"]).collect();
    assert_eq!(states, ["refused"; 3], "{:?}", page.datasets);
}

/// R25: a parameter that only a condition on a hidden field uses says what that condition asks, so
/// it is on no page, and no answer repeats it; one that something they see uses too stays.
#[test]
fn a_hidden_conditions_parameter_is_withheld() {
    let definition = json!({"schemaVersion": 1,
    "parameters": [
        {"key": "over", "type": "number", "label": "Amount over", "default": 200_000, "required": true},
        {"key": "both", "type": "text", "label": "Named", "default": "a"},
        {"key": "free", "type": "text", "label": "Unused"},
    ],
    "datasets": [
        {"key": "large", "collection": "deals", "values": [{"key": "n", "fn": "count"}],
         "filter": {"all": [{"field": "stage", "op": "eq", "value": {"param": "both"}},
            {"field": "amount", "op": "gt", "value": {"param": "over"}}]}},
        {"key": "named", "collection": "deals", "values": [{"key": "n", "fn": "count"}],
         "filter": {"all": [{"field": "name", "op": "eq", "value": {"param": "both"}}]}},
    ]});
    let keys = |world: &World| -> Vec<Value> {
        let page = paged(world, &definition);
        page.parameters
            .iter()
            .map(|parameter| parameter["key"].clone())
            .collect()
    };
    assert_eq!(keys(&sales(&json!({}))), ["over", "both", "free"]);
    let hidden = sales(&json!({"scopes": {"deals": {"hidden": ["amount", "stage"]}}}));
    assert_eq!(keys(&hidden), ["both", "free"]);
    let checked = hidden.check(&definition).0;
    assert!(checked.valid(), "{:?}", checked.problems);
    let kept: Vec<&str> = checked
        .sound
        .as_ref()
        .unwrap()
        .parameters
        .iter()
        .map(|parameter| parameter.key.as_str())
        .collect();
    assert_eq!(kept, ["both", "free"], "a required one cannot stop the rest of the run");
}

/// Kn-dev spec p11/05 R17, R18: which datasets are lists of records, and a page without them, which
/// does not name them either.
#[test]
fn without_the_records() {
    let count = json!([{"key": "n", "fn": "count"}]);
    let mut definition = json!({"schemaVersion": 1, "datasets": [
        {"key": "totals", "title": "Totals", "collection": "deals",
         "rows": [{"key": "stage", "field": "stage"}], "values": count},
        {"key": "each", "title": "Each deal", "collection": "deals",
         "rows": [{"key": "name", "field": "name"}], "values": count},
        {"key": "rows", "title": "All deals", "kind": "records", "collection": "deals",
         "fields": [{"key": "name", "field": "name"}]},
    ]});
    let (checked, facts) = sales(&json!({})).check(&definition);
    let records = checked.sound.unwrap().records();
    assert_eq!(records, ["each", "rows"]);

    let text = |key: &str, title: &str| {
        json!({"kind": "component", "id": key, "type": "kn.pivot", "componentVersion": "1.0.0",
               "props": {"source": key, "title": title}})
    };
    for own in [false, true] {
        if own {
            definition["layout"] = json!({"nodes": [
                text("totals", "Totals"),
                {"kind": "component", "id": "box", "type": "kn.card", "componentVersion": "2.2.0",
                 "props": {"title": "Every deal"}, "slots": {"default": [text("each", "Each deal"), text("rows", "All deals")]}},
            ]});
        }
        let whole = crate::page::page(&definition, &facts).0.json("", None, &[]).to_string();
        assert!(whole.contains("Each deal") && whole.contains("All deals"), "{whole}");
        let page = crate::page::without(&definition, &facts, &records).0;
        let keys: Vec<&Value> = page.datasets.iter().map(|dataset| &dataset["key"]).collect();
        assert_eq!(keys, [&json!("totals")]);
        let left = page.json("", None, &[]).to_string();
        for gone in ["Each deal", "All deals", "Every deal", "\"d1\"", "\"d2\""] {
            assert!(!left.contains(gone), "{gone}: {left}");
        }
        assert!(left.contains("Totals"), "{left}");
    }
}
