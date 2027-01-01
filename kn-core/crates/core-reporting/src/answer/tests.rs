#![allow(clippy::unwrap_used)]

use serde_json::{Map, Value, json};

use super::*;
use crate::testing::{World, one, sales};

fn answered(world: &World, definition: &Value, asked: Option<&[String]>, most: usize) -> Result<Value, Halt> {
    let (checked, facts) = world.check(definition);
    let sound = checked.sound.unwrap();
    futures::executor::block_on(answer(
        &sound,
        &Map::new(),
        asked,
        &facts,
        &mut world.memory(),
        most,
        &|_| true,
    ))
    .unwrap()
}

fn by_region(more: &Value) -> Value {
    let mut dataset = json!({
        "rows": [{"key": "region", "field": "account.region"}],
        "values": [{"key": "n", "fn": "count"}, {"key": "sum", "fn": "sum", "field": "amount"}],
    });
    crate::testing::merge(&mut dataset, more);
    one(&dataset)
}

/// R15: numbers a Choice can order, and the total though the report prints none. Both say what the
/// report says.
#[test]
fn figures_are_those_of_the_report() {
    let world = sales(&json!({}));
    let answer = answered(&world, &by_region(&json!({})), None, 200).unwrap();
    let data = &answer["datasets"]["d"];
    assert_eq!(data["status"], "ok");
    assert!(data["total"]["n"].is_number(), "{data:#}");

    let printed = world.run(&by_region(&json!({"totals": ["rows"]})), &json!({})).unwrap();
    let printed = &printed["datasets"][0];
    let rows = printed["rows"].as_array().unwrap();
    let text = |value: &Value| match value {
        Value::Number(number) => number.to_string(),
        Value::Object(money) => money["amount"].as_str().unwrap().to_owned(),
        other => other.as_str().unwrap_or_default().to_owned(),
    };
    let mut groups = data["groups"].as_array().unwrap().iter();
    for (place, row) in rows.iter().enumerate() {
        let cells = &printed["cells"][place][0];
        let values = if row["kind"] == "total" {
            &data["total"]
        } else {
            let group = groups.next().unwrap();
            let key = &row["keys"][0];
            assert_eq!(&group["keys"]["region"], key.get("value").unwrap_or(key));
            &group["values"]
        };
        for (i, name) in ["n", "sum"].iter().enumerate() {
            assert_eq!(text(&values[name]), text(&cells[i]["value"]), "{name} of {row}");
        }
    }
    assert!(groups.next().is_none());
    assert_eq!(data["more"], false);
}

/// R15: what was left out is said, whether the answer or the report's own limit left it out; the
/// total is of everything either way.
#[test]
fn a_cut_is_said() {
    let world = sales(&json!({}));
    let whole = answered(&world, &by_region(&json!({})), None, 200).unwrap();
    let cut = answered(&world, &by_region(&json!({})), None, 1).unwrap();
    let limited = answered(&world, &by_region(&json!({"limit": {"rows": 1}})), None, 200).unwrap();
    for answer in [&cut, &limited] {
        let data = &answer["datasets"]["d"];
        assert_eq!(data["groups"].as_array().unwrap().len(), 1);
        assert_eq!(data["more"], true);
        assert_eq!(data["total"], whole["datasets"]["d"]["total"]);
    }
}

/// R15: a list of records is named and never read.
#[test]
fn records_are_not_returned() {
    let world = sales(&json!({}));
    let list = json!({"kind": "records", "fields": [{"key": "a", "field": "name"}]});
    let (checked, facts) = world.check(&one(&list));
    let mut reads = world.memory();
    let sound = checked.sound.unwrap();
    let answer =
        futures::executor::block_on(answer(&sound, &Map::new(), None, &facts, &mut reads, 200, &|_| true)).unwrap();
    assert_eq!(answer.unwrap()["datasets"], json!({"d": {"status": "notReturned"}}));
    assert!(reads.statements.is_empty());
}

/// R16: too many groups, or time that ended, is no answer.
#[test]
fn a_missing_figure_is_no_answer() {
    let small = sales(&json!({"limits": {"maxGroups": 1}}));
    assert_eq!(
        answered(&small, &by_region(&json!({})), None, 200),
        Err(Halt::TooLarge("d".into(), 1))
    );
    let world = sales(&json!({}));
    let (checked, facts) = world.check(&by_region(&json!({})));
    let mut reads = world.memory();
    reads.stop_after = Some(0);
    let sound = checked.sound.unwrap();
    let answer =
        futures::executor::block_on(answer(&sound, &Map::new(), None, &facts, &mut reads, 200, &|_| true)).unwrap();
    assert_eq!(answer, Err(Halt::TimedOut));
}

/// R16: a path through a reference reads that collection, one that ends at it does not; and a name
/// from a collection flows may not read is left out.
#[test]
fn a_reference_reads_its_record_only_through_a_path() {
    let world = sales(&json!({}));
    let of = |name: &str| world.all.get(name).map(std::convert::AsRef::as_ref);
    let read = |key: &str| {
        let dataset = json!({"rows": [{"key": "k", "field": key}]});
        collections(&one(&dataset), &of, &|_| None)
    };
    let named = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>();
    assert_eq!(read("stage"), named(&["deals"]));
    assert_eq!(read("account"), named(&["deals"]));
    assert_eq!(read("account.region"), named(&["accounts", "deals"]));
    let metric = one(&json!({"values": [{"key": "m", "metric": "won"}]}));
    assert_eq!(
        collections(&metric, &of, &|name| Some(format!("of-{name}"))),
        named(&["deals", "of-won"])
    );

    let (checked, facts) = world.check(&one(&json!({"rows": [{"key": "k", "field": "account"}]})));
    let sound = checked.sound.unwrap();
    let labels = |names: Names<'_>| {
        let mut reads = world.memory();
        let given = Map::new();
        let answer = answer(&sound, &given, None, &facts, &mut reads, 200, names);
        let answer = futures::executor::block_on(answer).unwrap().unwrap();
        let groups = answer["datasets"]["d"]["groups"].as_array().unwrap().clone();
        groups.iter().filter(|group| group["labels"]["k"].is_string()).count()
    };
    assert!(labels(&|_| true) > 0);
    assert_eq!(labels(&|name| name != "accounts"), 0);
}
