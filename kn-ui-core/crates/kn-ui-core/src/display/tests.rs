//! What each type shows (kn-dev spec ops/ui-ledger R18, R19): decided here, so the web and the
//! Apple renderer draw the same thing.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::fields::FieldType;
use crate::format::FixtureLocale;
use crate::models::data_table::CellMemo;

fn types() -> FieldTypes {
    [
        "json",
        "picklist",
        "multi_picklist",
        "checkbox",
        "email",
        "url",
        "phone",
        "date",
        "datetime",
        "text",
    ]
    .into_iter()
    .map(|key| {
        (
            key.to_uppercase(),
            FieldType {
                renderer: Some(key.to_owned()),
                formatter: None,
                companions: Vec::new(),
                storage: None,
            },
        )
    })
    .collect()
}

fn shown(field: Value, value: Value) -> Value {
    let catalog = BTreeMap::new();
    let manifest = json!({"messages": {
        "blocks.value.empty": "—",
        "blocks.value.yes": "Yes",
        "blocks.value.no": "No",
        "blocks.value.ageToday": "today",
        "blocks.value.ageDays": {"one": "{count} day ago", "other": "{count} days ago"},
        "blocks.value.inDays": {"one": "in {count} day", "other": "in {count} days"},
        "blocks.value.ageMonths": {"one": "{count} month ago", "other": "{count} months ago"},
        "blocks.value.ageYears": {"one": "{count} year ago", "other": "{count} years ago"}
    }});
    let context = json!({});
    let cells = CellMemo::default();
    let env = Env {
        read_only: false,
        catalog: &catalog,
        manifest: &manifest,
        messages: None,
        now: "2026-12-04T12:00:00Z",
        time_zone: "UTC",
        week_start: 1,
        slug: "acme",
        context: &context,
        locale: &FixtureLocale,
        cells: &cells,
    };
    let record = json!({"type": "items", "id": "1", "attributes": {"value": value}});
    field_display(
        &env,
        "app",
        &field,
        &record,
        &types(),
        &References::new(),
        true,
        true,
    )
}

#[test]
fn json_value_is_key_value_rows() {
    let field = json!({"name": "value", "type": "JSON"});
    let small = shown(
        field.clone(),
        json!({"plan": "pro", "seats": 12, "tags": ["a", "b"], "trial": null}),
    );
    assert_eq!(small["code"], json!(true));
    assert!(
        small["text"]
            .as_str()
            .unwrap()
            .contains("\"plan\": \"pro\""),
        "the raw value stays the text"
    );
    let keys: Vec<&str> = small["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), 4);
    assert!(keys.contains(&"plan") && keys.contains(&"tags"));
    let tags = small["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == "tags")
        .unwrap();
    assert_eq!(
        tags["text"],
        json!(r#"["a","b"]"#),
        "a nested value is compact JSON"
    );
    assert_eq!(small.get("more"), None);

    // At most eight rows, then the count left over.
    let wide: serde_json::Map<String, Value> =
        (0..11).map(|i| (format!("k{i:02}"), json!(i))).collect();
    let wide = shown(field.clone(), Value::Object(wide));
    assert_eq!(wide["rows"].as_array().unwrap().len(), JSON_ROWS);
    assert_eq!(wide["more"], json!(3));

    // A list or a scalar has no rows: only the raw text.
    assert_eq!(shown(field.clone(), json!([1, 2])).get("rows"), None);
    assert_eq!(shown(field, json!({})).get("rows"), None);
}

#[test]
fn empty_value_is_empty_node() {
    for (kind, value) in [
        ("TEXT", Value::Null),
        ("TEXT", json!("")),
        ("JSON", Value::Null),
        ("PICKLIST", Value::Null),
    ] {
        let out = shown(json!({"name": "value", "type": kind}), value);
        assert_eq!(out, json!({"text": "—", "empty": true}), "{kind}");
    }
}

#[test]
fn a_picklist_value_is_a_tone_badge_and_its_color_a_dot() {
    // Kn-dev spec ops/ui-ledger C5: `tone` draws the tint; a free `color` only the dot.
    let field = json!({"name": "value", "type": "MULTI_PICKLIST", "picklist": {"values": [
        {"value": "won", "label": "Won", "tone": "success", "color": "#1c6b45"},
        {"value": "open", "label": "Open", "tone": "info"},
        {"value": "odd", "tone": "sparkly", "color": "red"}
    ]}});
    let out = shown(field, json!(["won", "open", "odd", "gone"]));
    assert_eq!(out["text"], json!("Won, Open, odd, gone"));
    assert_eq!(
        out["badges"],
        json!([
            {"text": "Won", "tone": "success", "color": "#1c6b45"},
            {"text": "Open", "tone": "info"},
            {"text": "odd", "tone": "neutral"},
            {"text": "gone", "tone": "neutral"}
        ])
    );
}

/// Kn-dev spec p8/14 R11: a picklist value's icon draws before its label in place of the dot;
/// its free color stays as it was (the renderer draws the dot only without an icon).
#[test]
fn picklist_icon_replaces_dot() {
    let field = json!({"name": "value", "type": "MULTI_PICKLIST", "picklist": {"values": [
        {"value": "DE", "label": "Germany", "icon": "flag:de", "color": "#1c6b45"},
        {"value": "FR", "label": "France"},
        {"value": "XX", "label": "Blank", "icon": ""}
    ]}});
    let out = shown(field, json!(["DE", "FR", "XX"]));
    assert_eq!(
        out["badges"],
        json!([
            {"text": "Germany", "tone": "neutral", "color": "#1c6b45", "icon": "flag:de"},
            {"text": "France", "tone": "neutral"},
            {"text": "Blank", "tone": "neutral"}
        ])
    );
}

/// Kn-dev spec p8/14 R10: a reference shows its target collection's icon when the target's
/// definition is loaded; a projected label alone has none.
#[test]
fn reference_carries_target_icon() {
    let catalog = BTreeMap::new();
    let manifest = json!({"messages": {"blocks.value.empty": "—"}});
    let context = json!({});
    let cells = CellMemo::default();
    let env = Env {
        read_only: false,
        catalog: &catalog,
        manifest: &manifest,
        messages: None,
        now: "2026-12-04T12:00:00Z",
        time_zone: "UTC",
        week_start: 1,
        slug: "acme",
        context: &context,
        locale: &FixtureLocale,
        cells: &cells,
    };
    let types: FieldTypes = [(
        "LOOKUP".to_owned(),
        FieldType {
            renderer: Some("reference".to_owned()),
            formatter: None,
            companions: Vec::new(),
            storage: None,
        },
    )]
    .into_iter()
    .collect();
    let field = json!({"name": "account", "type": "LOOKUP", "reference": {"target": "accounts"}});
    let record = json!({"type": "deals", "id": "1", "attributes": {"account": "a1"},
        "relationships": {"account": {"data": {"type": "accounts", "id": "a1"}}}});
    let schema = json!({"name": "accounts", "icon": "briefcase"});
    let mut references = References::new();
    references.entry("accounts".to_owned()).or_default().insert(
        "a1".to_owned(),
        Reference {
            label: "Acme".to_owned(),
            collection: "accounts".to_owned(),
            id: "a1".to_owned(),
            label_only: false,
            icon: collection_icon(Some(&schema)),
            refused: false,
        },
    );
    let out = field_display(
        &env,
        "app",
        &field,
        &record,
        &types,
        &references,
        false,
        true,
    );
    assert_eq!(out, json!({"text": "Acme", "icon": "briefcase"}));
    // No definition, or one without an icon: no icon.
    assert_eq!(collection_icon(None), None);
    assert_eq!(collection_icon(Some(&json!({"icon": null}))), None);
    let projected = json!({"type": "deals", "id": "1", "attributes": {"account": "a1"},
        "relationships": {"account": {"data": {"type": "accounts", "id": "a1"}, "meta": {"label": "Acme"}}}});
    let out = field_display(
        &env,
        "app",
        &field,
        &projected,
        &types,
        &References::new(),
        false,
        true,
    );
    assert_eq!(out, json!({"text": "Acme"}));
}

#[test]
fn a_boolean_is_a_check_or_a_dash() {
    let field = json!({"name": "value", "type": "CHECKBOX"});
    assert_eq!(
        shown(field.clone(), json!(true)),
        json!({"text": "Yes", "check": true})
    );
    assert_eq!(
        shown(field, json!(false)),
        json!({"text": "No", "check": false})
    );
}

#[test]
fn an_email_or_url_link_has_a_copy_button() {
    let email = shown(
        json!({"name": "value", "type": "EMAIL"}),
        json!("sam@example.com"),
    );
    assert_eq!(email["href"], json!("mailto:sam@example.com"));
    assert_eq!(email["copy"], json!(true));
    let url = shown(
        json!({"name": "value", "type": "URL"}),
        json!("https://example.com/a"),
    );
    assert_eq!(url["copy"], json!(true));
    let phone = shown(
        json!({"name": "value", "type": "PHONE"}),
        json!("+1 555 0100"),
    );
    assert_eq!(
        phone.get("copy"),
        None,
        "a phone number is a call link only"
    );
}

#[test]
fn a_date_adds_its_age() {
    let field = json!({"name": "value", "type": "DATE"});
    assert_eq!(
        shown(field.clone(), json!("2026-12-04"))["age"],
        json!("today")
    );
    assert_eq!(
        shown(field.clone(), json!("2026-12-03"))["age"],
        json!("1 day ago")
    );
    assert_eq!(
        shown(field.clone(), json!("2026-11-20"))["age"],
        json!("14 days ago")
    );
    assert_eq!(
        shown(field.clone(), json!("2026-12-10"))["age"],
        json!("in 6 days")
    );
    assert_eq!(
        shown(field.clone(), json!("2026-06-04"))["age"],
        json!("6 months ago")
    );
    assert_eq!(
        shown(field, json!("2024-01-01"))["age"],
        json!("2 years ago")
    );
    let at = shown(
        json!({"name": "value", "type": "DATETIME"}),
        json!("2026-12-02T09:30:00Z"),
    );
    assert_eq!(at["age"], json!("2 days ago"));
}

#[test]
fn a_number_is_numeric() {
    // Kn-dev spec ops/ui-ledger R9: tabular and right-aligned in a table.
    let types: FieldTypes = [(
        "NUMBER".to_owned(),
        FieldType {
            renderer: Some("number".to_owned()),
            formatter: None,
            companions: Vec::new(),
            storage: None,
        },
    )]
    .into_iter()
    .collect();
    let catalog = BTreeMap::new();
    let manifest = json!({});
    let context = json!({});
    let cells = CellMemo::default();
    let env = Env {
        read_only: false,
        catalog: &catalog,
        manifest: &manifest,
        messages: None,
        now: "2026-12-04T12:00:00Z",
        time_zone: "UTC",
        week_start: 1,
        slug: "acme",
        context: &context,
        locale: &FixtureLocale,
        cells: &cells,
    };
    let record = json!({"type": "items", "id": "1", "attributes": {"value": 1250}});
    let field = json!({"name": "value", "type": "NUMBER"});
    let out = field_display(
        &env,
        "app",
        &field,
        &record,
        &types,
        &References::new(),
        false,
        true,
    );
    assert_eq!(out["numeric"], json!(true));
    let text = shown(json!({"name": "value", "type": "TEXT"}), json!("1250"));
    assert_eq!(text.get("numeric"), None);
}
