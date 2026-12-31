#![allow(clippy::unwrap_used)]

use serde_json::{Map, Value, json};

use super::{Asked, Refusal, compared, drivers, ready};
use crate::run::RunError;
use crate::testing::{World, merge, one, sales};

type Answer = Result<Value, Result<Refusal, RunError<String>>>;

/// What moved `asked` of `definition`, asked as a host does: again until nothing is needed.
fn ask(world: &World, definition: &Value, asked: Asked<'_>) -> Answer {
    let (checked, mut facts) = world.check(definition);
    let sound = checked.sound.unwrap_or_else(|| panic!("{:?}", checked.problems));
    let ready = loop {
        let (ready, needs) = ready(definition, &sound, asked, &facts);
        if needs.is_empty() {
            break ready.map_err(Ok)?;
        }
        world.facts(&needs, &mut facts);
    };
    let (given, mut memory) = (Map::new(), world.memory());
    let work = drivers(&sound, &ready, asked, &given, &facts, &mut memory);
    futures::executor::block_on(work).map(|(answer, _)| answer).map_err(Err)
}

fn of<'a>(value: &'a str, row: Option<&'a Value>, by: Option<&'a [String]>) -> Asked<'a> {
    Asked {
        dataset: "d",
        value,
        row,
        column: None,
        by,
        fields: 5,
        top: 5,
    }
}

fn by(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

/// The first half of 2026 beside that of 2025, with `changes`.
fn definition(changes: &Value) -> Value {
    let mut dataset = json!({
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-07-01"}}]},
        "compare": "previous-year",
    });
    merge(&mut dataset, changes);
    one(&dataset)
}

/// Per field, `key: value/previous delta share`.
fn told(answer: &Value) -> Vec<String> {
    let text = |value: &Value| match value {
        Value::Null => "-".to_owned(),
        Value::Object(money) => money["amount"].as_str().unwrap().to_owned(),
        value => value.as_str().map_or_else(|| value.to_string(), str::to_owned),
    };
    let mut out = Vec::new();
    for dimension in answer["dimensions"].as_array().unwrap() {
        for own in dimension["values"].as_array().unwrap() {
            let key = own["key"].get("state").unwrap_or(&own["key"]["value"]);
            out.push(format!(
                "{} {}: {}/{} {} {}",
                dimension["field"].as_str().unwrap(),
                text(key),
                text(&own["value"]),
                text(&own["previous"]),
                text(&own["delta"]),
                text(&own["share"]),
            ));
        }
    }
    out
}

fn total(answer: &Value) -> Vec<Value> {
    ["value", "previous", "delta"]
        .iter()
        .map(|name| answer["total"][*name].clone())
        .collect()
}

const AMOUNT: &str = r#"{"values": [{"key": "a", "fn": "sum", "field": "amount"}]}"#;

fn amounts(changes: &Value) -> Value {
    let mut dataset: Value = serde_json::from_str(AMOUNT).unwrap();
    merge(&mut dataset, changes);
    definition(&dataset)
}

/// A part's own change over the whole change, only where parts add up to a whole.
#[test]
fn share_only_when_it_adds() {
    let world = sales(&json!({}));
    let fields = by(&["stage", "renewal"]);
    let answer = ask(&world, &amounts(&json!({})), of("a", None, Some(&fields))).unwrap();
    let usd = |amount: &str| json!({"amount": amount, "currency": "USD"});
    assert_eq!(total(&answer), [usd("1050.75"), usd("120.00"), usd("930.75")]);
    assert_eq!(
        told(&answer),
        [
            "stage open: 500.00/- 500.00 0.537201",
            "stage won: 450.75/120.00 330.75 0.355359",
            "stage lost: 100.00/- 100.00 0.10744",
            "renewal -: 500.00/- 500.00 0.537201",
            "renewal false: 350.50/30.00 320.50 0.344346",
            "renewal true: 200.25/90.00 110.25 0.118453",
        ]
    );
    for value in [
        json!({"key": "a", "fn": "avg", "field": "amount"}),
        json!({"key": "a", "fn": "max", "field": "amount"}),
        json!({"key": "a", "fn": "countDistinct", "field": "account"}),
    ] {
        let answer = ask(
            &world,
            &definition(&json!({"values": [value]})),
            of("a", None, Some(&fields)),
        )
        .unwrap();
        let shares = answer["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|own| own["values"].as_array().unwrap());
        assert!(
            shares.clone().count() > 3 && shares.clone().all(|own| own["share"].is_null()),
            "{answer}"
        );
    }
    // Nothing moved in all, so nothing is a part of it.
    let same = json!({"filter": {"all": [{"field": "closedOn", "op": "within",
        "value": {"from": "2026-03-01", "to": "2026-04-01"}}]}});
    let answer = ask(&world, &definition(&same), of("n", None, Some(&fields))).unwrap();
    assert_eq!(answer["total"]["delta"], "0");
    assert!(answer["dimensions"][0]["values"][0]["share"].is_null());
}

#[test]
fn calc_is_refused() {
    let world = sales(&json!({}));
    let calc = definition(&json!({"values": [
        {"key": "n", "fn": "count"},
        {"key": "w", "fn": "count", "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}},
        {"key": "c", "calc": {"expression": "w / n"}},
        {"key": "r", "calc": {"fn": "rank", "value": "n"}}]}));
    let refused = |value: &str| ask(&world, &calc, of(value, None, None)).unwrap_err().unwrap();
    assert_eq!(refused("c"), Refusal::Calc(by(&["w", "n"])));
    assert_eq!(refused("r"), Refusal::Calc(by(&["n"])));
    assert_eq!(refused("x"), Refusal::Cell("value"));
    let mut other = of("n", None, None);
    other.dataset = "x";
    assert_eq!(
        ask(&world, &calc, other).unwrap_err().unwrap(),
        Refusal::Cell("dataset")
    );
}

/// A comparison comes from the data set or from the request.
#[test]
fn it_needs_a_period_beside_it() {
    let world = sales(&json!({}));
    let mut alone = amounts(&json!({}));
    alone["datasets"][0].as_object_mut().unwrap().remove("compare");
    let fields = by(&["stage"]);
    let asked = of("a", None, Some(&fields));
    assert_eq!(ask(&world, &alone, asked).unwrap_err().unwrap(), Refusal::NoComparison);
    let with = compared(&alone, "d", "previous-year");
    assert_eq!(with, amounts(&json!({})));
    assert_eq!(told(&ask(&world, &with, asked).unwrap()).len(), 3);
}

/// Every cell split by a field is the same cells of the table with that field as one more key.
#[test]
fn a_cell_is_the_finer_table() {
    let world = sales(&json!({}));
    let mut seen = 0;
    for value in [
        json!({"key": "v", "fn": "sum", "field": "amount"}),
        json!({"key": "v", "fn": "count"}),
        json!({"key": "v", "fn": "median", "field": "score"}),
    ] {
        for row in [
            json!({"key": "r", "field": "stage"}),
            json!({"key": "r", "field": "closedOn", "bucket": "quarter"}),
            json!({"key": "r", "field": "score", "bucket": {"edges": [0, 20]}}),
        ] {
            for split in ["account.region", "ownedBy", "account"] {
                let shape = |rows: Value| {
                    definition(&json!({"rows": rows, "values": [value],
                    "columns": [{"key": "c", "field": "renewal"}], "totals": []}))
                };
                let coarse = shape(json!([row]));
                let table = world.run(&coarse, &json!({})).unwrap()["datasets"][0].clone();
                let finer = world
                    .run(&shape(json!([row, {"key": "s", "field": split}])), &json!({}))
                    .unwrap();
                let finer = &finer["datasets"][0];
                let fields = by(&[split]);
                for (c, column) in table["columns"].as_array().unwrap().iter().enumerate() {
                    for line in table["rows"].as_array().unwrap() {
                        let mut asked = of("v", Some(line), Some(&fields));
                        (asked.column, asked.top) = (Some(column), 50);
                        let answer = ask(&world, &coarse, asked).unwrap();
                        let mut got: Vec<Value> = answer["dimensions"][0]["values"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|own| json!([own["key"], own["value"], own["previous"]]))
                            .collect();
                        let mut wanted = Vec::new();
                        for (r, own) in finer["rows"].as_array().unwrap().iter().enumerate() {
                            let cell = &finer["cells"][r][c][0];
                            let none = |value: &Value| value.is_null() || value == "0";
                            if own["keys"][0] == line["keys"][0] && !(none(&cell["value"]) && none(&cell["previous"])) {
                                wanted.push(json!([own["keys"][1], cell["value"], cell["previous"]]));
                            }
                        }
                        got.retain(|own| !own[1].is_null() || !own[2].is_null());
                        got.sort_by_key(Value::to_string);
                        wanted.sort_by_key(Value::to_string);
                        assert_eq!(got, wanted, "{line} {column} {split}");
                        seen += wanted.len();
                    }
                }
            }
        }
    }
    assert!(seen > 60, "{seen}");
}

/// The dataset's other keys, then what a metric declares, then fields with few values; never one
/// the reader cannot see, and never the one the figure is already a group of.
#[test]
fn the_fields_that_fit() {
    let rows = json!({"rows": [{"key": "s", "field": "stage"}, {"key": "g", "field": "account.region"}],
        "totals": ["rows", "subtotals"]});
    let fields = |world: &World, row: Option<&Value>| -> Vec<String> {
        let answer = ask(world, &definition(&rows), of("n", row, None)).unwrap();
        let dimensions = answer["dimensions"].as_array().unwrap();
        dimensions
            .iter()
            .map(|own| own["field"].as_str().unwrap().to_owned())
            .collect()
    };
    let world = sales(&json!({}));
    assert_eq!(
        fields(&world, None),
        ["stage", "account.region", "renewal", "account", "ownedBy"]
    );
    let won = json!({"kind": "subtotal", "keys": [{"value": "won"}]});
    assert_eq!(
        fields(&world, Some(&won)),
        ["account.region", "renewal", "account", "ownedBy"]
    );
    let hidden = sales(&json!({"scopes": {"deals": {"hidden": ["renewal"]}}}));
    assert_eq!(fields(&hidden, Some(&won)), ["account.region", "account", "ownedBy"]);
    let named = by(&["stage", "renewal"]);
    let refused = ask(&hidden, &definition(&json!({})), of("n", None, Some(&named)));
    assert_eq!(refused.unwrap_err().unwrap(), Refusal::By(1));
    let few = Asked {
        fields: 2,
        ..of("n", None, None)
    };
    let answer = ask(&world, &definition(&rows), few).unwrap();
    assert_eq!(answer["dimensions"].as_array().unwrap().len(), 2);
}

#[test]
fn the_largest_first_and_more() {
    let world = sales(&json!({}));
    let fields = by(&["account"]);
    let answer = ask(
        &world,
        &amounts(&json!({})),
        Asked {
            top: 2,
            ..of("a", None, Some(&fields))
        },
    )
    .unwrap();
    let own = &answer["dimensions"][0];
    assert_eq!(
        (own["more"].clone(), own["values"].as_array().unwrap().len()),
        (json!(true), 2)
    );
    assert_eq!(own["values"][0]["delta"]["amount"], "720.50");
}

/// A blend's figure is explained by the records of the data set it comes from.
#[test]
fn a_blend() {
    let world = sales(&json!({}));
    let mut whole = amounts(&json!({"rows": [{"key": "r", "field": "account.region"}]}));
    let datasets = whole["datasets"].as_array_mut().unwrap();
    datasets[0]["key"] = json!("one");
    datasets.push(
        json!({"key": "two", "collection": "budgets", "rows": [{"key": "r", "field": "region"}],
        "values": [{"key": "p", "fn": "sum", "field": "planned"}]}),
    );
    datasets.push(json!({"key": "d", "kind": "blend", "of": ["two", "one"], "on": [["r", "r"]], "values": [
        {"key": "p", "from": {"dataset": "two", "value": "p"}}, {"key": "a", "from": {"dataset": "one", "value": "a"}}]}));
    let south = json!({"kind": "group", "keys": [{"value": "south"}]});
    let fields = by(&["stage"]);
    let answer = ask(&world, &whole, of("a", Some(&south), Some(&fields))).unwrap();
    assert_eq!(
        told(&answer),
        [
            "stage open: 500.00/- 500.00 0.693963",
            "stage won: 250.50/30.00 220.50 0.306037",
        ]
    );
}
