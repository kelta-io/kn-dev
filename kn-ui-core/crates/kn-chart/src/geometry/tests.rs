use serde_json::{Value, json};

use super::*;

fn vectors(name: &str) -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../kn-protocol/ui/conformance/chart/"
    );
    let text = std::fs::read_to_string(format!("{path}{name}")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Equal as JavaScript compares: `1` and `1.0` are one number.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, a)| b.get(k).is_some_and(|b| same(a, b)))
        }
        (a, b) => a == b,
    }
}

fn answer(model: &Value, width: f64, height: f64) -> Value {
    serde_json::from_str(&geometry(model, width, height).to_json()).unwrap()
}

/// Spec R32, K4: the numbers `layout.ts` and `HorizontalBars.tsx` gave before they were deleted.
#[test]
fn geometry_conformance() {
    let file = vectors("geometry.json");
    let mut cases = 0;
    for chart in file["charts"].as_array().unwrap() {
        let mut model = chart["model"].clone();
        for case in chart["cases"].as_array().unwrap() {
            model["kind"] = case["kind"].clone();
            model["stacked"] = case["stacked"].clone();
            let size = |name: &str| case["size"][name].as_f64().unwrap();
            let mut got = answer(&model, size("width"), size("height"));
            // Sideways bars were another function's.
            got.as_object_mut().unwrap().remove("rows");
            assert!(
                same(&got, &case["expected"]),
                "{} {} {}\n got: {got}\nwant: {}",
                chart["name"],
                case["kind"],
                case["stacked"],
                case["expected"]
            );
            cases += 1;
        }
        for case in chart
            .get("horizontal")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            model["kind"] = json!("bar");
            model["stacked"] = case["stacked"].clone();
            let got = &answer(&model, 640.0, 240.0)["rows"];
            assert!(
                same(got, &case["expected"]),
                "{}\n got: {got}\nwant: {}",
                chart["name"],
                case["expected"]
            );
        }
    }
    assert_eq!(cases, 225);
}

fn two(kind: &str, stacked: Value) -> Value {
    json!({
        "kind": kind, "stacked": stacked, "hidden": [],
        "xValues": [{"key": "a", "time": null}, {"key": "b", "time": null}],
        "series": [{"id": "s0", "values": [1, 3]}, {"id": "s1", "values": [3, null]}],
        "xAxis": {"labels": ["A", "B"], "steps": [[0, 1]]},
        "yScales": [{"count": 2, "min": 0, "max": 1, "ticks": [{"value": 0, "label": "0%"}, {"value": 1, "label": "100%"}]}],
        "domain": {"min": 0, "max": 1},
    })
}

/// Spec R26: each column of a percent chart is whole, and a part is its share of it.
#[test]
fn percent() {
    let out = geometry(&two("bar", json!("percent")), 160.0, 132.0);
    let bars: Vec<(f64, f64)> = out
        .series
        .iter()
        .flat_map(|s| s.bars.as_ref().unwrap())
        .map(|bar| (bar.y, bar.height))
        .collect();
    assert_eq!(bars, [(83.0, 25.0), (8.0, 100.0), (8.0, 75.0)]);
    let mut model = two("bar", json!("percent"));
    model["orientation"] = json!("horizontal");
    let rows = geometry(&model, 160.0, 132.0).rows.unwrap();
    assert_eq!((rows[0][1].start, rows[0][1].size), (0.25, 0.75));
    assert_eq!((rows[1][0].start, rows[1][0].size), (0.0, 1.0));
    // A value under zero is a part of its size, drawn below.
    model["series"][1]["values"] = json!([-3, 0]);
    model["domain"] = json!({"min": -1, "max": 1});
    let rows = geometry(&model, 160.0, 132.0).rows.unwrap();
    assert_eq!((rows[0][1].start, rows[0][1].size), (0.125, 0.375));
}

/// Spec R27: the parts go round once, clockwise from the top; a single one is the whole ring.
#[test]
fn share() {
    let parts = json!({"kind": "share", "share": {"parts": [{"share": 0.25}, {"share": 0}, {"share": 0.75}]}});
    let ring = geometry(&parts, 104.0, 104.0).ring.unwrap();
    assert_eq!(
        (ring.x, ring.y, ring.outer, ring.inner),
        (52.0, 52.0, 50.0, 31.0)
    );
    assert_eq!(ring.parts.len(), 2);
    assert_eq!(
        ring.parts[0].path,
        "M52,2A50,50 0 0 1 102,52L83,52A31,31 0 0 0 52,21Z"
    );
    assert_eq!(ring.parts[1].index, 2);
    assert!(ring.parts[1].path.starts_with("M102,52A50,50 0 1 1 52,2"));
    let whole = json!({"kind": "share", "share": {"parts": [{"share": 1}]}});
    let ring = geometry(&whole, 104.0, 104.0).ring.unwrap();
    assert_eq!(ring.parts[0].path.matches('M').count(), 2);
    assert_eq!(answer(&whole, 104.0, 104.0)["ring"]["parts"][0]["index"], 0);
}

/// Spec R28, R29: a dot stands at its two values, the ticks across are the core's, and the line
/// stands at its value.
#[test]
fn scatter_and_reference() {
    let scale = |max: u32| json!([{"count": 2, "min": 0, "max": max, "ticks": [{"value": 0, "label": "0"}, {"value": max, "label": "max"}]}]);
    let model = json!({
        "kind": "scatter", "hidden": ["s1"],
        "xValues": [{"key": "a"}, {"key": "b"}, {"key": "c"}],
        "across": {"values": [5, null, 10]},
        "series": [{"id": "s0", "values": [10, 10, 20]}, {"id": "s1", "values": [1, 1, 1]}],
        "xScales": scale(10), "yScales": scale(20), "reference": {"value": 15},
    });
    let out = answer(&model, 160.0, 132.0);
    assert_eq!(
        out["series"],
        json!([{"index": 0, "id": "s0", "points": [
        {"x": 98, "y": 58, "xIndex": 0}, {"x": 148, "y": 8, "xIndex": 2}]}])
    );
    assert_eq!(
        out["xTicks"][1],
        json!({"x": 148, "xIndex": 1, "label": "max"})
    );
    assert_eq!(
        out["targets"],
        json!([{"xIndex": 0, "x": 98}, {"xIndex": 2, "x": 148}])
    );
    assert_eq!(out["reference"]["y"], 33);
}

/// Nothing in a model makes it fail: a caller may hand it anything.
#[test]
fn odd_models_draw_nothing() {
    for model in [
        json!(null),
        json!({"kind": "share"}),
        json!({"kind": "scatter"}),
        json!({"xValues": [{}], "series": [{}]}),
    ] {
        for (width, height) in [(0.0, 0.0), (10.0, 10.0), (640.0, 240.0)] {
            let _ = answer(&model, width, height);
        }
    }
}
