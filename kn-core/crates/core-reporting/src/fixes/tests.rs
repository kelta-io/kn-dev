#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::{Builder, builder};
use crate::testing::{World, problems, sales};

fn of(world: &World, definition: &Value, currency: Option<&str>) -> Builder {
    builder(definition, &world.check(definition).0, currency)
}

fn over(dataset: Value) -> Value {
    let mut whole = json!({"key": "d", "collection": "deals", "values": [{"key": "n", "fn": "count"}]});
    crate::testing::merge(&mut whole, &dataset);
    json!({"schemaVersion": 1, "datasets": [whole]})
}

/// `definition` with the operations of `fix` done, the few a fix is made of.
fn done(definition: &Value, fix: &Value) -> Value {
    let mut out = definition.clone();
    for edit in fix["edits"].as_array().unwrap() {
        let (parent, last) = edit["path"].as_str().unwrap().rsplit_once('/').unwrap();
        match out.pointer_mut(parent).unwrap() {
            Value::Array(items) => {
                assert_eq!(last, "-");
                items.push(edit["value"].clone());
            }
            Value::Object(map) => {
                assert_eq!(edit["op"] == "replace", map.contains_key(last), "{edit}");
                map.insert(last.to_owned(), edit["value"].clone());
            }
            other => panic!("{other}"),
        }
    }
    out
}

fn labels(fixes: &Value) -> Vec<&str> {
    let fixes = fixes.as_array().into_iter().flatten();
    fixes.map(|fix| fix["label"].as_str().unwrap()).collect()
}

/// R19: every way out of a problem leaves a definition that no longer has it, whatever was there.
#[test]
fn a_fix_leads_to_a_valid_definition() {
    let world = sales(&json!({}));
    let fee = json!([{"key": "currency", "fn": "sum", "field": "fee"}]);
    let compared = json!({"compare": "previous"});
    let open = json!({"field": "stage", "op": "eq", "value": "open"});
    let (split, only) = ("Split by currency", "Only USD");
    for (dataset, code, wanted) in [
        (json!({"values": fee}), "REPORT_CURRENCY_OPEN", vec![split, only]),
        (
            json!({"values": fee, "rows": [{"key": "s", "field": "stage"}], "filter": {"all": [open]}}),
            "REPORT_CURRENCY_OPEN",
            vec![split, only],
        ),
        (
            json!({"values": fee, "filter": {"any": [open]}}),
            "REPORT_CURRENCY_OPEN",
            vec![split, only],
        ),
        (
            json!({"values": fee, "rows": [{"key": "a", "field": "stage"}, {"key": "b", "field": "name"},
                {"key": "c", "field": "score"}, {"key": "e", "field": "renewal"}]}),
            "REPORT_CURRENCY_OPEN",
            vec![only],
        ),
        (compared, "REPORT_COMPARE_RANGE", vec!["Add a date range"]),
    ] {
        let definition = over(dataset);
        let made = of(&world, &definition, Some("USD"));
        let problem = made
            .problems
            .iter()
            .find(|problem| problem["code"] == code)
            .unwrap_or_else(|| panic!("{definition}: {:?}", made.problems));
        assert_eq!(labels(&problem["fixes"]), wanted, "{problem}");
        for fix in problem["fixes"].as_array().unwrap() {
            let next = done(&definition, fix);
            assert!(problems(&world, &next).is_empty(), "{fix} {next}");
        }
    }
}

/// A fix that needs what is not known is not offered, and a problem with none says nothing of them.
#[test]
fn a_fix_with_a_gap_is_left_out() {
    let world = sales(&json!({}));
    let definition = over(json!({"values": [{"key": "f", "fn": "sum", "field": "fee"}]}));
    let made = of(&world, &definition, None);
    assert_eq!(labels(&made.problems[0]["fixes"]), ["Split by currency"]);
    let made = of(
        &world,
        &over(json!({"values": [{"key": "f", "fn": "sum", "field": "nothing"}]})),
        None,
    );
    assert!(made.problems[0].get("fixes").is_none(), "{:?}", made.problems);
}

/// R19: what a stopped data set offers.
#[test]
fn a_stop_has_its_fix() {
    let world = sales(&json!({}));
    let grouped = over(json!({"rows": [{"key": "s", "field": "stage"}], "limit": {"rows": 1000}}));
    let made = of(&world, &grouped, None);
    assert_eq!(made.stops.len(), 1, "{:?}", made.problems);
    assert_eq!(
        (&made.stops[0]["dataset"], &made.stops[0]["status"]),
        (&json!("d"), &json!("tooLarge"))
    );
    let fix = &made.stops[0]["fixes"][0];
    let next = done_over(&grouped, fix);
    assert_eq!(next["datasets"][0]["limit"], json!({"rows": 100, "other": true}));
    assert!(problems(&world, &next).is_empty());
    assert!(
        of(&world, &over(json!({})), None).stops.is_empty(),
        "one figure has nothing to cut"
    );
}

/// [`done`] for an `add` over a member that is there, as RFC 6902 allows.
fn done_over(definition: &Value, fix: &Value) -> Value {
    let mut bare = definition.clone();
    bare["datasets"][0].as_object_mut().unwrap().remove("limit");
    done(&bare, fix)
}

/// R21: a data set's automatic blocks are a layout its author could have written.
#[test]
fn automatic_blocks_pass_the_checker() {
    let world = sales(&json!({}));
    for dataset in [
        json!({}),
        json!({"rows": [{"key": "s", "field": "stage"}]}),
        json!({"rows": [{"key": "m", "field": "closedOn", "bucket": "month"}], "columns": [{"key": "s", "field": "stage"}]}),
    ] {
        let mut definition = over(dataset);
        let made = of(&world, &definition, None);
        let blocks = made.blocks["d"].as_array().unwrap();
        assert!(!blocks.is_empty());
        definition["layout"] = json!({"nodes": blocks});
        assert!(
            problems(&world, &definition).is_empty(),
            "{definition}: {:?}",
            problems(&world, &definition)
        );
    }
}
