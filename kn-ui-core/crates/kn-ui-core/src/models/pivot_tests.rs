use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::*;
use crate::models::report_harness as harness;

fn model_of(dataset: &Value, props: Value, compact: bool, opened: &[&str]) -> Value {
    let mut out = Value::Null;
    let opened: BTreeSet<String> = opened.iter().map(|key| (*key).to_owned()).collect();
    harness::with_env(|env| {
        out = pivot_model(
            dataset,
            props.as_object().expect("props"),
            "Sales",
            compact,
            true,
            &opened,
            env,
        );
    });
    out
}

fn texts(items: &Value, name: &str) -> Vec<String> {
    items
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item[name].as_str().unwrap_or("-").to_owned())
        .collect()
}

#[test]
fn a_grid_has_its_headers_subtotals_and_totals() {
    let model = model_of(&harness::dataset(), json!({"source": "sales"}), false, &[]);
    assert_eq!(model["mode"], "grid");
    assert_eq!(model["rowHeads"], json!(["Region", "City"]));
    assert_eq!(
        texts(&model["columns"], "kind"),
        ["group", "group", "total"]
    );
    assert_eq!(
        texts(&model["rows"], "kind"),
        ["group", "group", "subtotal", "group", "subtotal", "total"]
    );
    // A pair the data never had is no figure, not a zero.
    assert_eq!(model["rows"][1]["cells"][1], Value::Null);
    let first = &model["rows"][0]["cells"][0];
    assert_eq!(first["change"]["trend"], "up");
    assert_eq!(first["drill"], true);
    assert!(first.get("shade").is_none_or(Value::is_null), "{first}");
}

#[test]
fn shading_repeats_the_figure_and_never_a_total() {
    for (shading, up, down) in [("size", "size", "size"), ("change", "up", "down")] {
        let model = model_of(
            &harness::dataset(),
            json!({"source": "sales", "shading": shading}),
            false,
            &[],
        );
        assert_eq!(model["rows"][0]["cells"][0]["shade"]["hue"], up);
        assert_eq!(model["rows"][1]["cells"][0]["shade"]["hue"], down);
        let total = &model["rows"][5]["cells"][0];
        assert!(total.get("shade").is_none_or(Value::is_null), "{total}");
        assert!(total["text"].is_string());
    }
}

#[test]
fn a_narrow_page_has_an_outline_whose_rows_open() {
    let closed = model_of(&harness::dataset(), json!({"source": "sales"}), true, &[]);
    assert_eq!(closed["mode"], "outline");
    let shown = texts(&closed["outline"], "label");
    assert_eq!(shown, ["North", "South", "Total"]);
    let key = canonical(&json!([{"value": "North"}]));
    let open = model_of(
        &harness::dataset(),
        json!({"source": "sales"}),
        true,
        &[key.as_str()],
    );
    assert_eq!(open["outline"][0]["open"], true);
    assert_eq!(
        texts(&open["outline"], "label")[..3],
        ["North", "Kiel", "Bremen"]
    );
}

/// What the fixture locale puts around a whole number.
const FORMATTED: [char; 12] = [
    '⟦', '⟧', ':', 'i', 'n', 't', 'e', 'g', 'r', ' ', '\u{a0}', '\u{202f}',
];

/// Each row's label with its figures as `name text @column`.
fn lines(model: &Value) -> Vec<String> {
    let figure = |it: &Value| {
        let name = it["label"].as_str().unwrap_or("-");
        format!(
            "{name} {} @{}",
            it["text"]
                .as_str()
                .unwrap_or_default()
                .trim_matches(FORMATTED),
            it["column"]
        )
    };
    let rows = model["outline"].as_array().expect("an outline").iter();
    rows.map(|row| {
        let figures = row["figures"].as_array().expect("figures");
        let figures: Vec<String> = figures.iter().map(figure).collect();
        format!(
            "{}: {}",
            row["label"].as_str().unwrap_or_default(),
            figures.join(", ")
        )
    })
    .collect()
}

#[test]
fn an_outline_shows_every_value() {
    let one = model_of(&harness::dataset(), json!({"source": "sales"}), true, &[]);
    assert_eq!(
        lines(&one),
        ["North: - 35 @2", "South: - 41 @2", "Total: - 76 @2"]
    );
    let two = model_of(
        &harness::two_values(),
        json!({"source": "sales"}),
        true,
        &[],
    );
    assert_eq!(
        lines(&two),
        [
            "North: Amount 35 @4, Number of records 70 @5",
            "South: Amount 41 @4, Number of records 82 @5",
            "Total: Amount 76 @4, Number of records 152 @5"
        ]
    );
}

#[test]
fn an_outlines_last_rows_open_their_columns() {
    let north = canonical(&json!([{"value": "North"}]));
    let member = |kind: &str, keys: Value| split_id(&json!({"kind": kind, "keys": keys}));
    let bremen = member("group", json!([{"value": "North"}, {"value": "Bremen"}]));
    let total = member("total", json!([]));
    let opened = [north.as_str(), bremen.as_str(), total.as_str()];
    let model = model_of(
        &harness::dataset(),
        json!({"source": "sales"}),
        true,
        &opened,
    );
    assert_eq!(
        lines(&model),
        [
            "North: - 35 @2",
            "Kiel: - 15 @2",
            "Bremen: - 20 @2",
            // A pair the data never had is left out.
            "Open: - 20 @0",
            "South: - 41 @2",
            "Total: - 76 @2",
            "Open: - 70 @0",
            "Won: - 6 @1"
        ]
    );
    let column = &model["outline"][3];
    assert_eq!(
        (&column["key"], &column["level"]),
        (&json!("r1.0"), &json!(2))
    );
    assert_eq!(column["expandable"], false);
    let (row, column, value, _) =
        figure_of(&harness::dataset(), &json!({"row": "r1.0", "column": 0})).expect("a figure");
    assert_eq!((row, column, value), (1, 0, 0));
}

#[test]
fn an_outline_without_a_total_hides_no_column() {
    let mut dataset = harness::dataset();
    dataset["columns"].as_array_mut().expect("columns").pop();
    for row in dataset["cells"].as_array_mut().expect("rows") {
        row.as_array_mut().expect("cells").pop();
    }
    let model = model_of(&dataset, json!({"source": "sales"}), true, &[]);
    assert_eq!(lines(&model), ["North: ", "South: ", "Total: "]);
    assert_eq!(model["outline"][2]["expandable"], true);
}

#[test]
fn no_group_says_so() {
    let mut empty = harness::dataset();
    empty["rows"] = json!([{"kind": "total", "keys": []}]);
    empty["columns"] = json!([{"kind": "total", "keys": []}]);
    empty["cells"] = json!([[[null]]]);
    let model = model_of(&empty, json!({"source": "sales"}), false, &[]);
    assert_eq!(model["empty"], "Nothing matches these choices.");
}
