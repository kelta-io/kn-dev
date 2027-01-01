use serde_json::json;

use super::*;
use crate::format::FixtureLocale;
use crate::models::chart::{SourceData, chart_model};
use crate::models::chart_axes::with_axes;

fn drawn(props: Value, rows: Value, additive: Option<bool>, hidden: &[&str]) -> Value {
    let mut props = props;
    props["rows"] = json!(["rows"]);
    if props.get("x").is_none() {
        props["x"] = json!(["k"]);
    }
    if props.get("measures").is_none() {
        props["measures"] = json!([{"value": ["v"], "label": "Jobs"}]);
    }
    let props = props.as_object().unwrap();
    let result = json!({"rows": rows});
    let hidden: Vec<String> = hidden.iter().map(|id| (*id).to_owned()).collect();
    let data = SourceData::Ready(&result);
    let mut model = chart_model(props, data, None, additive, "UTC", &FixtureLocale);
    with_axes(&mut model, props, None, &hidden, "UTC", &FixtureLocale);
    model
}

fn regions(values: &[i64]) -> Value {
    let row = |(at, value): (usize, &i64)| json!({"k": format!("k{at}"), "v": value});
    Value::Array(values.iter().enumerate().map(row).collect())
}

/// Spec R26: a percent chart's axis goes to 100%, each part of a column has its share as words,
/// and a hidden series is no part of it.
#[test]
fn percent() {
    let rows = json!([
        {"k": "a", "s": "x", "v": 1}, {"k": "a", "s": "y", "v": 3}, {"k": "a", "s": "z", "v": 4},
        {"k": "b", "s": "x", "v": 5}
    ]);
    let props = json!({"kind": "bar", "stacked": "percent", "seriesBy": ["s"], "reference": 3});
    let model = drawn(props.clone(), rows.clone(), None, &["s2"]);
    assert_eq!(model["stacked"], "percent");
    assert_eq!(model["yScales"][0]["max"], 1);
    let share = |series: usize, x: usize| model["series"][series]["shares"][x].to_string();
    assert!(share(0, 0).contains("0.25"), "{}", share(0, 0));
    assert!(share(1, 0).contains("0.75") && share(0, 1).contains('1'));
    assert_eq!((share(2, 0), share(1, 1)), ("null".into(), "null".into()));
    // A line says nothing across shares, and only bars and areas stack.
    assert!(model.get("reference").is_none());
    let mut line = props;
    line["kind"] = json!("line");
    let line = drawn(line, rows, None, &[]);
    assert_eq!(
        (&line["stacked"], &line["yScales"][0]["max"]),
        (&json!(false), &json!(5))
    );
    assert_eq!(line["reference"]["value"], 3);
}

/// Spec R27: a ring needs one value that adds up, with nothing below zero and a whole; the bars
/// drawn instead say why.
#[test]
fn share_needs_additive() {
    let share = |rows: Value, additive| drawn(json!({"kind": "share"}), rows, additive, &[]);
    let model = share(regions(&[1, 3]), Some(true));
    assert_eq!(
        (&model["kind"], &model["summary"]["kind"]),
        (&json!("share"), &json!("share"))
    );
    assert_eq!(model["share"]["parts"][1]["share"], 0.75);
    // Over another source the author vouches for it.
    assert_eq!(share(regions(&[1, 3]), None)["kind"], "share");
    for (rows, additive, why) in [
        (regions(&[1, 3]), Some(false), "additive"),
        (regions(&[1, -3]), Some(true), "negative"),
        (regions(&[0, 0]), Some(true), "zero"),
    ] {
        let model = share(rows, additive);
        assert_eq!(
            (&model["kind"], &model["instead"]),
            (&json!("bar"), &json!(why))
        );
        assert!(model.get("share").is_none());
    }
    let two = json!([{"k": "a", "s": "x", "v": 1}, {"k": "a", "s": "y", "v": 3}]);
    assert_eq!(
        drawn(json!({"kind": "share", "seriesBy": ["s"]}), two, None, &[])["instead"],
        "series"
    );
    let cut = drawn(
        json!({"kind": "share", "maxPoints": 2}),
        regions(&[1, 2, 3]),
        None,
        &[],
    );
    assert_eq!(cut["instead"], "many");
}

/// Spec R27: six parts stand in the data's order; more are the five largest and the rest, which
/// also takes the report's own group for the rest. The total is exact.
#[test]
fn a_ring_has_six_parts() {
    let six = drawn(
        json!({"kind": "share"}),
        regions(&[1, 2, 3, 4, 5, 6]),
        None,
        &[],
    );
    let at = |model: &Value| -> Vec<Value> {
        list(&model["share"], "parts")
            .iter()
            .map(|part| part["xIndex"].clone())
            .collect()
    };
    assert_eq!(at(&six), [0, 1, 2, 3, 4, 5]);
    let seven = drawn(
        json!({"kind": "share"}),
        regions(&[1, 2, 3, 4, 5, 6, 7]),
        None,
        &[],
    );
    assert_eq!(
        at(&seven),
        [
            json!(6),
            json!(5),
            json!(4),
            json!(3),
            json!(2),
            Value::Null
        ]
    );
    let rest = &seven["share"]["parts"][5];
    assert_eq!(
        (&rest["other"], &rest["label"]),
        (&json!(true), &Value::Null)
    );
    assert!(rest["text"].as_str().unwrap().contains('3'), "{rest}");
    let decimals = json!([{"k": "a", "v": "0.1"}, {"k": "$other", "v": "0.2"}]);
    let model = drawn(json!({"kind": "share"}), decimals, None, &[]);
    assert!(
        model["share"]["total"]
            .as_str()
            .unwrap()
            .contains("number:0.3|"),
        "{}",
        model["share"]["total"]
    );
    assert_eq!(model["share"]["parts"][1]["other"], true);
    assert_eq!(model["share"]["parts"][1]["xIndex"], 1);
}

/// Spec R28: one point per row, the first measure across and the second up, each axis with its own
/// ticks; past 500 points the table still has them all.
#[test]
fn scatter_scales() {
    let props = json!({"kind": "scatter", "seriesBy": ["s"], "measures": [
        {"value": ["w"], "label": "Hours"}, {"value": ["v"], "label": "Jobs"}]});
    let rows = json!([
        {"k": "a", "s": "x", "w": 10, "v": 1}, {"k": "a", "s": "y", "w": 40, "v": 3},
        {"k": "b", "s": "x", "w": null, "v": 5}
    ]);
    let model = drawn(props.clone(), rows, None, &[]);
    assert_eq!(model["across"]["values"], json!([10, 40, null]));
    assert_eq!(model["series"][0]["values"], json!([1, null, 5]));
    assert_eq!(model["series"][1]["values"], json!([null, 3, null]));
    assert_eq!(
        (&model["xScales"][0]["max"], &model["yScales"][0]["max"]),
        (&json!(40), &json!(5))
    );
    let many: Vec<Value> = (0..620)
        .map(|n| json!({"k": n, "s": "x", "w": n, "v": n}))
        .collect();
    let model = drawn(props.clone(), Value::Array(many), None, &[]);
    assert_eq!(
        model["truncated"]["points"],
        json!({"shown": 500, "total": 620})
    );
    assert_eq!(list(&model["across"], "values").len(), 500);
    assert_eq!(list(&model, "xValues").len(), 620);
    // One value is no scatter.
    let one = drawn(json!({"kind": "scatter"}), regions(&[1]), None, &[]);
    assert_eq!(
        (&one["kind"], &one["instead"]),
        (&json!("bar"), &json!("measures"))
    );
}

/// Spec R29: a number stands where it was put and is in the domain; the average is of the values
/// drawn, of the columns when they stack, and of nothing there is none.
#[test]
fn reference() {
    let fixed = json!({"reference": 90, "referenceLabel": "Goal"});
    let model = drawn(fixed, regions(&[1, 2]), None, &[]);
    assert_eq!(
        (&model["reference"]["value"], &model["reference"]["label"]),
        (&json!(90), &json!("Goal"))
    );
    assert_eq!(model["yScales"][0]["max"], 100);
    let average = |more: Value, rows: Value, hidden: &[&str]| {
        let mut props = json!({"reference": "average"});
        props
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        drawn(props, rows, None, hidden)["reference"].clone()
    };
    let rows = json!([{"k": "a", "s": "x", "v": 1}, {"k": "a", "s": "y", "v": 3}, {"k": "b", "s": "x", "v": 6}]);
    let by = json!({"seriesBy": ["s"]});
    assert_eq!(
        average(by.clone(), rows.clone(), &[])["value"],
        3.33333333333
    );
    assert_eq!(average(by, rows.clone(), &["s0"])["value"], 3);
    let stacked = average(json!({"seriesBy": ["s"], "stacked": true}), rows, &[]);
    assert_eq!(
        (&stacked["value"], &stacked["kind"]),
        (&json!(5), &json!("average"))
    );
    assert!(average(json!({}), json!([{"k": "a", "v": null}]), &[]).is_null());
}
