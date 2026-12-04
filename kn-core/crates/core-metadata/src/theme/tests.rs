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
    assert_eq!(pairs.len(), 25, "x-kn-contrast-pairs is read from the schema");
    assert_eq!(
        pairs[0],
        Pair {
            fg: "fg".into(),
            bg: "bg".into(),
            min: 4.5,
            tint: None,
        }
    );
    assert!(
        pairs
            .iter()
            .any(|p| p.fg == "warning" && p.bg == "surface" && p.tint == Some(12.0)),
        "the tone-on-tint pairs (ui-ledger R4)"
    );
    assert!(pairs.iter().any(|p| p.fg == "ring" && p.min == 3.0));
    assert_eq!(check(&defaults()), Vec::new(), "the built-in theme passes every pair");
}

#[test]
fn a_pair_below_its_minimum_names_the_foreground_and_the_ratio() {
    let mut tokens = defaults();
    tokens["dark"]["muted-fg"] = json!("#303645");
    let errors = check(&tokens);
    assert_eq!(errors.len(), 3, "muted-fg fails on bg, surface and accent: {errors:?}");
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

/// Kn-dev spec ops/ui-portability R35, R36: kn-protocol's built-in scale, which every renderer
/// reads and a theme without `scale` uses.
fn scale_defaults() -> Value {
    let mut file: Value = serde_json::from_str(include_str!("../../../../../kn-protocol/ui/theme-scale-defaults.json"))
        .expect("theme-scale-defaults.json is JSON");
    // The file also holds the built-in chart palette (kn-dev spec p2/43 R34): not a scale member.
    file.as_object_mut().expect("an object").remove("chart");
    file
}

#[test]
fn the_built_in_scale_is_a_valid_scale() {
    let mut tokens = defaults();
    tokens["scale"] = scale_defaults();
    assert!(problems(&row(tokens, Value::Null)).is_empty());
}

#[test]
fn an_incomplete_or_out_of_range_scale_is_refused_at_its_pointer() {
    let at = |tokens: Value| -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = problems(&row(tokens, Value::Null))
            .iter()
            .map(|error| (error.pointer(), error.code().to_owned()))
            .collect();
        found.sort();
        found
    };
    let with = |edit: &dyn Fn(&mut Value)| {
        let mut tokens = defaults();
        tokens["scale"] = scale_defaults();
        edit(&mut tokens["scale"]);
        tokens
    };
    let pointer = |path: &str| format!("/data/attributes/tokens/scale{path}");
    assert_eq!(
        at(with(&|scale| {
            scale["radius"].as_object_mut().unwrap().remove("md");
        })),
        [(pointer("/radius"), "required".to_owned())]
    );
    assert_eq!(
        at(with(&|scale| scale["typography"]["size"]["base"] = json!(41))),
        [(pointer("/typography/size/base"), "maximum".to_owned())]
    );
    assert_eq!(
        at(with(&|scale| scale["typography"]["weight"]["bold"] = json!(650))),
        [(pointer("/typography/weight/bold"), "enum".to_owned())]
    );
    assert_eq!(
        at(with(&|scale| scale["spacing"]["unit"] = json!(1))),
        [(pointer("/spacing/unit"), "minimum".to_owned())]
    );
    // Fonts stay platform stacks: a family outside the enum is refused (no web font, p2/23).
    assert_eq!(
        at(with(
            &|scale| scale["typography"]["family"]["body"] = json!("Comic Sans")
        )),
        [(pointer("/typography/family/body"), "enum".to_owned())]
    );
    assert_eq!(
        at(with(&|scale| scale["radius"]["css"] = json!(4))),
        [(pointer("/radius/css"), "additionalProperties".to_owned())]
    );
}

/// kn-protocol `ui/theme-scale-defaults.json`'s `chart`, the built-in palette (`@kn/ui`'s
/// `chart.test.ts` checks the same 3:1 on the client).
const LIGHT_CHART: [&str; 8] = [
    "#4f46e5", "#0e7490", "#c2410c", "#15803d", "#be185d", "#7c3aed", "#a16207", "#475569",
];
const DARK_CHART: [&str; 8] = [
    "#818cf8", "#22d3ee", "#fb923c", "#4ade80", "#f472b6", "#c4b5fd", "#facc15", "#94a3b8",
];

/// Kn-dev spec p2/43 R34: a palette is complete or absent, and a colour under 3:1 against its
/// mode's surface is refused at its pointer.
#[test]
fn chart_palette_contrast() {
    assert_eq!(
        chart_contrast(),
        Some(("surface", 3.0)),
        "read from x-kn-chart-contrast"
    );
    let mut tokens = defaults();
    assert!(problems_of(&tokens).is_empty(), "no palette: the built-in one");
    tokens["chart"] = json!({ "light": LIGHT_CHART, "dark": DARK_CHART });
    assert!(problems_of(&tokens).is_empty(), "the built-in palette passes");

    tokens["chart"]["dark"][5] = json!("#2b3040");
    let errors = problems_of(&tokens);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].pointer(), "/data/attributes/tokens/chart/dark/5");
    assert_eq!(errors[0].code(), CONTRAST);
    assert_eq!(errors[0].meta["background"], json!("surface"));

    // Incomplete: the schema refuses it, before any contrast.
    tokens["chart"] = json!({ "light": LIGHT_CHART });
    let errors = problems_of(&tokens);
    assert!(
        !errors.is_empty() && errors.iter().all(|e| e.code() != CONTRAST),
        "{errors:?}"
    );
    tokens["chart"] = json!({ "light": &LIGHT_CHART[..7], "dark": DARK_CHART });
    assert!(!problems_of(&tokens).is_empty());
}

fn problems_of(tokens: &Value) -> Vec<FieldError> {
    problems(&row(tokens.clone(), Value::Null))
}

/// Kn-dev spec ops/ui-ledger R3, C2: `info` came after the first catalog, so a theme without it is
/// valid (it draws the built-in value); a theme with it has its pairs checked.
#[test]
fn info_is_optional_and_checked_when_present() {
    let mut tokens = defaults();
    for mode in MODES {
        tokens[mode].as_object_mut().unwrap().remove("info");
    }
    assert!(problems_of(&tokens).is_empty(), "a theme without info is valid");

    tokens["light"]["info"] = json!("#9ec5e8");
    let errors = problems_of(&tokens);
    let mut found: Vec<String> = errors.iter().map(FieldError::pointer).collect();
    found.dedup();
    assert_eq!(found, ["/data/attributes/tokens/light/info"], "{errors:?}");
    assert_eq!(errors.len(), 3, "info on bg, on surface and on its tint: {errors:?}");

    tokens["light"]["info"] = json!("Blue");
    assert_eq!(
        problems_of(&tokens).iter().map(FieldError::pointer).collect::<Vec<_>>(),
        ["/data/attributes/tokens/light/info"],
        "the shape is the schema's"
    );
}

/// Kn-dev spec ops/ui-ledger R4: a tone's background is its 12% tint over `surface`, and a tone
/// that passes on `bg` but not on its tint is refused at the tone's pointer.
#[test]
fn a_tone_failing_on_its_tint_is_refused_at_its_pointer() {
    assert_eq!(mix("#000000", "#ffffff", 12.0).as_deref(), Some("#e0e0e0"));
    assert_eq!(mix("#1c6b45", "#ffffff", 12.0).as_deref(), Some("#e4ede9"));
    assert_eq!(mix("red", "#ffffff", 12.0), None);

    let mut tokens = defaults();
    // 4.93 on white (passes on bg and surface), but 4.21 on its own 12% tint.
    tokens["light"]["bg"] = json!("#ffffff");
    tokens["light"]["success"] = json!("#3a7d5a");
    let errors = problems_of(&tokens);
    assert_eq!(errors.len(), 1, "{errors:?}");
    let error = &errors[0];
    assert_eq!(error.pointer(), "/data/attributes/tokens/light/success");
    assert_eq!(error.code(), CONTRAST);
    assert_eq!(error.meta["background"], json!("surface"));
    assert_eq!(error.meta["tint"], json!(12.0));
    assert!(error.meta["ratio"].as_f64().unwrap() < 4.5);
}
