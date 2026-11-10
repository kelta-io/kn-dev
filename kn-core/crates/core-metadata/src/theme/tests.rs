use serde_json::{Value, json};

use super::*;
use crate::error::FieldError;
use crate::store::Record;

/// The catalog's built-in maps: the tokens schema's example, which kn-sdk-web's `tokens.test.ts`
/// keeps equal to `@kn/ui`'s `LIGHT` and `DARK`.
fn defaults() -> Value {
    core_model::protocol::schema(TOKENS_SCHEMA_ID)
        .expect("the tokens schema is embedded")
        .document["examples"][0]
        .clone()
}

#[test]
fn contrast_matches_the_catalog_defaults() {
    let pairs = pairs();
    assert_eq!(pairs.len(), 17, "x-kn-contrast-pairs is read from the schema");
    assert_eq!(
        pairs[0],
        Pair {
            fg: "fg".into(),
            bg: "bg".into(),
            min: 4.5
        }
    );
    assert!(pairs.iter().any(|p| p.fg == "ring" && p.min == 3.0));
    assert_eq!(check(&defaults()), Vec::new(), "the built-in theme passes every pair");
}

#[test]
fn a_pair_below_its_minimum_names_the_foreground_and_the_ratio() {
    let mut tokens = defaults();
    tokens["dark"]["muted-fg"] = json!("#303645");
    let errors = check(&tokens);
    assert_eq!(errors.len(), 2, "muted-fg fails on bg and on surface: {errors:?}");
    let first = &errors[0];
    assert_eq!(first.pointer(), "/data/attributes/tokens/dark/muted-fg");
    assert_eq!(first.code(), CONTRAST);
    assert_eq!(first.meta["mode"], json!("dark"));
    assert_eq!(first.meta["foreground"], json!("muted-fg"));
    assert_eq!(first.meta["background"], json!("bg"));
    assert_eq!(first.meta["minimum"], json!(4.5));
    let ratio = first.meta["ratio"].as_f64().unwrap();
    assert!(ratio < 4.5 && ratio > 1.0, "{ratio}");
}

#[test]
fn the_ratio_is_wcag_two() {
    assert_eq!(contrast_ratio("#000000", "#ffffff").map(reported), Some(21.0));
    assert_eq!(contrast_ratio("#ffffff", "#ffffff"), Some(1.0));
    // @kn/ui's contrastRatio('#767676', '#ffffff') is 4.54.
    assert_eq!(contrast_ratio("#767676", "#ffffff").map(reported), Some(4.54));
    assert_eq!(contrast_ratio("red", "#ffffff"), None);
}

#[test]
fn a_map_the_schema_refuses_is_left_to_the_schema() {
    assert_eq!(check(&json!({ "light": { "fg": "not a color" } })), Vec::new());
    assert_eq!(check(&json!(null)), Vec::new());
}

fn row(tokens: Value, logo: Value) -> Record {
    serde_json::from_value(json!({ "tokens": tokens, "logo": logo })).unwrap()
}

#[test]
fn the_shape_is_checked_with_one_pointer_per_problem() {
    // serde_json's key order differs between workspace and crate builds: compare sorted.
    let at = |record: &Record| -> Vec<String> {
        let mut found: Vec<String> = problems(record).iter().map(FieldError::pointer).collect();
        found.sort();
        found
    };
    let mut css = defaults();
    css["light"]["fg"] = json!("#111111;background:url(x)");
    css["dark"]["unknown"] = json!("#000000");
    assert_eq!(
        at(&row(css, Value::Null)),
        [
            "/data/attributes/tokens/dark/unknown",
            "/data/attributes/tokens/light/fg"
        ]
    );
    let mut incomplete = defaults();
    incomplete["light"].as_object_mut().unwrap().remove("muted-fg");
    assert_eq!(at(&row(incomplete, Value::Null)), ["/data/attributes/tokens/light"]);
    assert_eq!(
        at(&row(json!({ "light": defaults()["light"] }), Value::Null)),
        ["/data/attributes/tokens"]
    );
    assert_eq!(
        at(&row(
            defaults(),
            json!({ "light": "http://images.example.com/logo.png" })
        )),
        ["/data/attributes/logo/light"]
    );
    assert!(
        at(&row(
            defaults(),
            json!({ "light": "https://images.example.com/logo.png" })
        ))
        .is_empty()
    );
}

#[test]
fn a_fragment_is_checked_against_its_own_document() {
    // Kn-dev spec p3/11 C1: a process's `steps` is `#/properties/steps`, whose items `$ref` the
    // document's `$defs`.
    let id = "https://schemas.kelta.io/kn-protocol/schemas/approvals/approval-process.v1.schema.json";
    let codes = |value: Value| -> Vec<(Option<String>, String)> {
        shape("steps", &format!("{id}#/properties/steps"), &value)
            .into_iter()
            .map(|e| (e.field.clone(), e.code().to_owned()))
            .collect()
    };
    assert_eq!(codes(json!([])), [(Some("steps".to_owned()), "minItems".to_owned())]);
    assert_eq!(
        codes(json!([{"name": "Review", "approvers": []}])),
        [(Some("steps/0/approvers".to_owned()), "minItems".to_owned())]
    );
    assert!(codes(json!([{"name": "Review", "approvers": [{"user": "a@example.com"}]}])).is_empty());
    assert_eq!(
        shape("steps", &format!("{id}#/missing"), &json!([]))[0].code(),
        "schema"
    );
}
