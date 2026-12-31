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

#[test]
fn no_group_says_so() {
    let mut empty = harness::dataset();
    empty["rows"] = json!([{"kind": "total", "keys": []}]);
    empty["columns"] = json!([{"kind": "total", "keys": []}]);
    empty["cells"] = json!([[[null]]]);
    let model = model_of(&empty, json!({"source": "sales"}), false, &[]);
    assert_eq!(model["empty"], "Nothing matches these choices.");
}
