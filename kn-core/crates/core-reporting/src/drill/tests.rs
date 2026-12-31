#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use core_query::grammar;
use core_query::report::{Filter, Records, Relation};
use serde_json::{Map, Value, json};

use crate::Reads as _;
use crate::drill::{Asked, Drilled, drill};
use crate::run::RunError;
use crate::testing::{World, merge, one, property, sales, table};

type Refused = RunError<String>;

fn behind(world: &World, definition: &Value, asked: Asked<'_>) -> Result<Drilled, Refused> {
    let (checked, facts) = world.check(definition);
    let sound = checked.sound.unwrap_or_else(|| panic!("{:?}", checked.problems));
    futures::executor::block_on(drill(&sound, &Map::new(), asked, &facts, &mut world.memory()))
}

fn asked<'a>(row: &'a Value, column: Option<&'a Value>, value: Option<&'a str>) -> Asked<'a> {
    Asked {
        dataset: "d",
        row,
        column,
        value,
    }
}

fn ids(records: &Value) -> Vec<String> {
    let rows = records["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("no rows: {records}"));
    rows.iter().map(|row| row["id"].as_str().unwrap().to_owned()).collect()
}

fn names(drilled: &Drilled) -> Vec<String> {
    let mut names = table(&drilled.records);
    names
        .iter_mut()
        .for_each(|row| *row = row.split_whitespace().take(2).collect::<Vec<_>>().join(" "));
    names.sort();
    names
}

/// The ids `GET /api/{collection}` lists for `query` to this reader.
fn list(world: &World, collection: &str, query: &Value) -> BTreeSet<String> {
    let params: Vec<(String, String)> = query
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, text)| (name.clone(), text.as_str().unwrap().to_owned()))
        .collect();
    let root = world.collections[collection].clone();
    let conditions = grammar::filters(&params, &root.collection, 100).unwrap_or_else(|e| panic!("{query}: {e:?}"));
    let records = Records {
        relation: Relation {
            root,
            joins: Vec::new(),
            filter: Some(Filter::All(
                conditions
                    .into_iter()
                    .map(|condition| Filter::Is { part: 0, condition })
                    .collect(),
            )),
            max_walk: 64,
        },
        within: Vec::new(),
        fields: Vec::new(),
        order: Vec::new(),
        limit: 1000,
    };
    let mut memory = world.memory();
    let rows = futures::executor::block_on(memory.records(&records)).unwrap();
    rows.into_iter().map(|row| row.id).collect()
}

/// R30, R31: behind every count of a random report are that many records, whatever the keys, the
/// "Other" line, the filters and the reader; and the list it opens holds the same ones.
#[test]
fn records_match_the_count() {
    // Four seeds side by side: each is its own world.
    std::thread::scope(|scope| {
        for seed in 11..15 {
            scope.spawn(move || match_the_count(seed));
        }
    });
}

fn match_the_count(seed: u64) {
    let mut random = property::Random::new(seed);
    let (mut cells, mut lists, mut others, mut wrong) = (0, 0, 0, Vec::new());
    for round in 0..2 {
        let rows = property::rows(&mut random);
        for case in 0..25 {
            let mut changes = rows.clone();
            merge(&mut changes, &property::reader(&mut random));
            let mut world = sales(&changes);
            world.limits.max_records = 1000;
            let mut definition = property::definition(&mut random);
            let dataset = &mut definition["datasets"][0];
            if dataset["kind"] == "records" {
                continue;
            }
            let values = dataset["values"].as_array_mut().unwrap();
            values.push(json!({"key": "every", "fn": "count"}));
            values.push(json!({"key": "some", "fn": "count",
                "filter": {"any": [{"field": "score", "op": "gte", "value": 3}, {"field": "stage", "op": "eq", "value": "won"}]}}));
            let key = dataset["key"].as_str().unwrap().to_owned();
            let Ok(result) = world.run(&definition, &json!({})) else {
                continue;
            };
            let result = &result["datasets"][0];
            if result["status"] != "ok" {
                continue;
            }
            let (checked, facts) = world.check(&definition);
            let sound = checked.sound.unwrap();
            for value in ["every", "some"] {
                let Some(place) = result["values"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .position(|v| v["key"] == value)
                else {
                    continue;
                };
                for (r, row) in result["rows"].as_array().unwrap().iter().enumerate() {
                    for (c, column) in result["columns"].as_array().unwrap().iter().enumerate() {
                        // Every cell of a small table, some of a large one.
                        if (r * 7 + c) % 5 > 0 && row["kind"] == "group" {
                            continue;
                        }
                        let cell = &result["cells"][r][c][place];
                        let count = cell["value"].as_str().map_or(0, |n| n.parse::<usize>().unwrap());
                        let asked = Asked {
                            dataset: &key,
                            row,
                            column: Some(column),
                            value: Some(value),
                        };
                        let mut memory = world.memory();
                        let given = Map::new();
                        let found = drill(&sound, &given, asked, &facts, &mut memory);
                        let found = futures::executor::block_on(found).unwrap();
                        assert_eq!(found.figure["cell"], *cell, "{definition}");
                        let own = ids(&found.records);
                        cells += 1;
                        others += u32::from(row["kind"] == "other");
                        if own.len() != count {
                            wrong.push(format!(
                                "{round}.{case}: {count} counted, {} behind {value} {row} {column}\n  {definition}",
                                own.len()
                            ));
                        }
                        if !found.list.is_null() {
                            lists += 1;
                            let listed = list(&world, "deals", &found.list["query"]);
                            if listed != own.iter().cloned().collect() {
                                wrong.push(format!(
                                    "{round}.{case}: the list {} differs: {listed:?} {own:?}\n {definition}",
                                    found.list
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    let count = wrong.len();
    wrong.truncate(5);
    assert!(count == 0, "{count} of {cells} wrong:\n{}", wrong.join("\n"));
    assert!(
        cells > 200 && lists > 10 && others > 0,
        "{cells} cells, {lists} lists, {others} others"
    );
}

/// R30: the columns are the dataset's `drill.fields`; without one, the name, the keys and what is
/// measured. A hidden one is left out and counted, and one nobody asked for is not said.
#[test]
fn columns() {
    let dataset = json!({
        "rows": [{"key": "region", "field": "account.region"}],
        "values": [{"key": "sum", "fn": "sum", "field": "amount.amount"}],
    });
    let total = json!({"kind": "total", "keys": []});
    let labels = |world: &World, dataset: &Value| {
        let found = behind(world, &one(dataset), asked(&total, None, Some("sum"))).unwrap();
        let labels = found.records["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["label"].clone())
            .collect::<Value>();
        (labels, found.records["hidden"].clone())
    };
    let world = sales(&json!({}));
    assert_eq!(labels(&world, &dataset).0, json!(["name", "account: region", "amount"]));
    let mut own = dataset.clone();
    own["drill"] = json!({"fields": ["stage", "account.name", "closedOn"]});
    assert_eq!(labels(&world, &own).0, json!(["stage", "account: name", "closedOn"]));
    let hidden = sales(&json!({"scopes": {"deals": {"hidden": ["stage", "name"]}}}));
    let (own_labels, count) = labels(&hidden, &own);
    assert_eq!(
        (own_labels, &count["values"]),
        (json!(["account: name", "closedOn"]), &json!(1))
    );
    let (own_labels, count) = labels(&hidden, &dataset);
    assert_eq!(
        (own_labels, &count["values"]),
        (json!(["account: region", "amount"]), &json!(0))
    );
}

/// R30: a value that is a share or a rank of another shows that one's records; a formula shows the
/// cell's; a ratio those of either side.
#[test]
fn values_that_read_values() {
    let world = sales(&json!({}));
    let won = json!({"any": [{"field": "stage", "op": "eq", "value": "won"}]});
    let lost = json!({"any": [{"field": "stage", "op": "eq", "value": "lost"}]});
    let definition = one(&json!({
        "totals": ["rows"],
        "rows": [{"key": "account", "field": "account"}],
        "values": [
            {"key": "won", "fn": "count", "filter": won},
            {"key": "lost", "fn": "count", "filter": lost},
            {"key": "rank", "calc": {"fn": "rank", "value": "won"}},
            {"key": "both", "calc": {"expression": "won + lost"}},
        ],
    }));
    let total = json!({"kind": "total", "keys": []});
    let count = |value: Option<&str>| {
        let found = behind(&world, &definition, asked(&total, None, value)).unwrap();
        ids(&found.records).len()
    };
    let all = [
        count(Some("won")),
        count(Some("lost")),
        count(Some("rank")),
        count(Some("both")),
        count(None),
    ];
    assert_eq!(all, [7, 2, 7, 11, 11]);
}

/// R30: a blend's figure opens the records of the dataset it comes from, by that one's keys.
#[test]
fn blends() {
    let definition = json!({"schemaVersion": 1, "datasets": [
        {"key": "plan", "collection": "budgets", "totals": ["rows"],
         "rows": [{"key": "region", "field": "region"}, {"key": "month", "field": "month", "bucket": "month"}],
         "values": [{"key": "planned", "fn": "sum", "field": "planned.amount"}]},
        {"key": "real", "collection": "deals", "totals": ["rows"],
         "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-04-01"}}]},
         "rows": [{"key": "when", "field": "closedOn", "bucket": "month"}, {"key": "where", "field": "account.region"}],
         "values": [{"key": "booked", "fn": "sum", "field": "amount.amount"}]},
        {"key": "both", "kind": "blend", "of": ["plan", "real"], "on": [["region", "where"], ["month", "when"]],
         "values": [{"key": "planned", "from": {"dataset": "plan", "value": "planned"}},
            {"key": "booked", "from": {"dataset": "real", "value": "booked"}},
            {"key": "gap", "calc": {"expression": "booked - planned"}}]},
    ]});
    let world = sales(&json!({}));
    let result = world.run(&definition, &json!({})).unwrap();
    let both = &result["datasets"][2];
    let south = &both["rows"][3];
    assert_eq!(south["keys"][0]["value"], "south", "{south}");
    let at = |world: &World, row: &Value, value: Option<&str>| {
        let asked = Asked {
            dataset: "both",
            row,
            column: None,
            value,
        };
        behind(world, &definition, asked).unwrap()
    };
    let planned = at(&world, south, Some("planned"));
    assert_eq!(
        (names(&planned), &planned.list["collection"]),
        (vec!["B2 south".to_owned()], &json!("budgets"))
    );
    assert_eq!(planned.figure["cell"], both["cells"][3][0][0]);
    let booked = at(&world, south, Some("booked"));
    assert_eq!(names(&booked), ["Deal 2"]);
    // The months are in the deals' own keys, so a list of deals can say them; the region is not.
    assert_eq!(booked.list, Value::Null);
    let total = json!({"kind": "total", "keys": []});
    assert_eq!(
        names(&at(&world, &total, Some("booked"))),
        ["Deal 1", "Deal 2", "Deal 3", "Deal 4"]
    );
    // Nothing says which records a formula of two datasets is made of: the first one's.
    assert_eq!(names(&at(&world, &total, Some("gap"))).len(), 3);
    // A dataset the reader cannot open is nobody's.
    let closed = sales(&json!({"scopes": {"budgets": "none"}}));
    let gone = at(&closed, &total, None);
    assert_eq!(names(&gone), ["Deal 1", "Deal 2", "Deal 3", "Deal 4"]);
}

/// R30: what names no cell is the request's fault; a cell that is gone is an empty answer.
#[test]
fn cells_that_are_not_there() {
    let world = sales(&json!({}));
    let definition = one(&json!({"rows": [{"key": "stage", "field": "stage"}], "totals": ["rows"]}));
    let refused = |asked: Asked<'_>| match behind(&world, &definition, asked) {
        Err(RunError::Cell(member)) => member,
        other => panic!("{other:?}"),
    };
    let row = |kind: &str, keys: Value| json!({"kind": kind, "keys": keys});
    let total = row("total", json!([]));
    let won = row("group", json!([{"value": "won", "label": "whatever"}]));
    assert_eq!(refused(asked(&won, None, Some("nope"))), "value");
    assert_eq!(refused(asked(&row("group", json!([])), None, None)), "row");
    assert_eq!(refused(asked(&row("line", json!([])), None, None)), "row");
    assert_eq!(refused(asked(&won, Some(&won), None)), "column");
    assert_eq!(
        refused(Asked {
            dataset: "e",
            ..asked(&total, None, None)
        }),
        "dataset"
    );
    let found = behind(&world, &definition, asked(&won, None, Some("n"))).unwrap();
    assert_eq!(
        (found.figure["cell"]["value"].as_str(), ids(&found.records).len()),
        (Some("7"), 7)
    );
    assert_eq!(
        found.list,
        json!({"collection": "deals", "query": {"filter[stage][eq]": "won"}})
    );
    let gone = row("group", json!([{"value": "paused"}]));
    let found = behind(&world, &definition, asked(&gone, None, Some("n"))).unwrap();
    assert_eq!(
        (&found.figure, ids(&found.records).len(), &found.list),
        (&Value::Null, 0, &Value::Null)
    );
    assert_eq!(found.records["status"], "ok");
}

/// R30: a dataset that answers nothing answers nothing here, for its own reason.
#[test]
fn stopped() {
    let definition = one(&json!({}));
    let total = json!({"kind": "total", "keys": []});
    let world = sales(&json!({"scopes": {"deals": "none"}}));
    let found = behind(&world, &definition, asked(&total, None, None)).unwrap();
    assert_eq!(
        (&found.records["status"], &found.figure),
        (&json!("noAccess"), &Value::Null)
    );
    assert_eq!(found.records["kind"], "records");
}

/// R31: two bounds of one field are the tighter one; two values of one operator are no list.
#[test]
fn a_list_says_each_operator_once() {
    let pairs = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect::<Vec<_>>()
    };
    let mut out = BTreeMap::new();
    super::add(
        &mut out,
        pairs(&[("filter[score][gte]", "2"), ("filter[score][lt]", "10")]),
    )
    .unwrap();
    super::add(
        &mut out,
        pairs(&[("filter[score][gte]", "9"), ("filter[score][lt]", "20")]),
    )
    .unwrap();
    assert_eq!(
        out.into_iter().collect::<Vec<_>>(),
        pairs(&[("filter[score][gte]", "9"), ("filter[score][lt]", "10")])
    );
    let mut out = BTreeMap::new();
    super::add(&mut out, pairs(&[("filter[stage][eq]", "won")])).unwrap();
    super::add(&mut out, pairs(&[("filter[stage][eq]", "won")])).unwrap();
    assert!(super::add(&mut out, pairs(&[("filter[stage][eq]", "lost")])).is_none());
}
