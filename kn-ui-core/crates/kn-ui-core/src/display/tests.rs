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
        currencies: &[],
        read_only: false,
        compact: false,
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
        None,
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
        currencies: &[],
        read_only: false,
        compact: false,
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
        None,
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
        None,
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
        currencies: &[],
        read_only: false,
        compact: false,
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
        None,
    );
    assert_eq!(out["numeric"], json!(true));
    let text = shown(json!({"name": "value", "type": "TEXT"}), json!("1250"));
    assert_eq!(text.get("numeric"), None);
}

/// `types()` with the number kinds kn-dev spec p8/14's displays format.
fn display_types() -> FieldTypes {
    let mut all = types();
    for (key, renderer, companions, storage) in [
        ("NUMBER", "number", vec![], "decimal"),
        ("MONEY", "money", vec![], "money"),
        ("PRICED", "number", vec!["currency".to_owned()], "decimal"),
        ("STRING", "text", vec![], "text"),
    ] {
        all.insert(
            key.to_owned(),
            FieldType {
                renderer: Some(renderer.to_owned()),
                formatter: None,
                companions,
                storage: Some(storage.to_owned()),
            },
        );
    }
    all
}

/// `field` of `attributes` through [`field_display`], with the manifest's client `settings`,
/// the collection `schema` and the session's `cells`.
fn displayed(
    field: &Value,
    attributes: Value,
    schema: Option<&Value>,
    settings: Value,
    cells: &CellMemo,
) -> Value {
    let catalog = BTreeMap::new();
    let manifest = json!({"settings": settings, "messages": {"blocks.value.empty": "—"}});
    let context = json!({});
    let env = Env {
        currencies: &[],
        read_only: false,
        compact: false,
        catalog: &catalog,
        manifest: &manifest,
        messages: None,
        now: "2026-12-04T12:00:00Z",
        time_zone: "UTC",
        week_start: 1,
        slug: "acme",
        context: &context,
        locale: &FixtureLocale,
        cells,
    };
    let record = json!({"type": "deals", "id": "1", "attributes": attributes});
    field_display(
        &env,
        "app",
        field,
        &record,
        &display_types(),
        &References::new(),
        false,
        true,
        schema,
    )
}

/// Kn-dev spec p8/14 R19: no `display`, an empty one or a null one is the built-in output, with
/// or without a schema.
#[test]
fn no_display_keeps_built_in_output() {
    let cells = CellMemo::default();
    let schema = json!({"name": "deals", "fields": [{"name": "amount", "type": "NUMBER"}]});
    for (field, value) in [
        (json!({"name": "amount", "type": "NUMBER"}), json!(1250.5)),
        (
            json!({"name": "amount", "type": "MONEY"}),
            json!({"amount": "10.00", "currency": "USD"}),
        ),
        (
            json!({"name": "amount", "type": "DATE"}),
            json!("2026-11-30"),
        ),
        (json!({"name": "amount", "type": "STRING"}), json!("de")),
        (
            json!({"name": "amount", "type": "PICKLIST", "picklist": {"values": [{"value": "a", "label": "A"}]}}),
            json!("a"),
        ),
    ] {
        let plain = displayed(&field, json!({"amount": value}), None, json!({}), &cells);
        for display in [json!({}), Value::Null] {
            let mut with = field.clone();
            with["display"] = display;
            assert_eq!(
                displayed(
                    &with,
                    json!({"amount": value}),
                    Some(&schema),
                    json!({}),
                    &cells
                ),
                plain
            );
        }
    }
    assert_eq!(cells.compiled_rules(), 0);
}

/// R20: a currency's code (of a field with a companion code) is the record's companion, else the format's, else the tenant's
/// `formats.currency.default`, else none.
#[test]
fn currency_code_precedence() {
    let cells = CellMemo::default();
    let field = |code: Option<&str>| {
        let mut format = json!({"kind": "currency", "digits": 2});
        if let Some(code) = code {
            format["currency"] = json!(code);
        }
        json!({"name": "amount", "type": "PRICED", "display": {"format": format}})
    };
    let text = |field: Value, attributes: Value, settings: Value| {
        displayed(&field, attributes, None, settings, &cells)["text"].clone()
    };
    assert_eq!(
        text(
            field(Some("EUR")),
            json!({"amount": 10, "amount_currency": "USD"}),
            json!({"formats.currency.default": "GBP"})
        ),
        json!("⟦currency:10|currency=USD|digits=2⟧")
    );
    assert_eq!(
        text(
            field(Some("EUR")),
            json!({"amount": 10}),
            json!({"formats.currency.default": "GBP"})
        ),
        json!("⟦currency:10|currency=EUR|digits=2⟧")
    );
    assert_eq!(
        text(
            field(None),
            json!({"amount": 10}),
            json!({"formats.currency.default": "GBP"})
        ),
        json!("⟦currency:10|currency=GBP|digits=2⟧")
    );
    // No code anywhere: the amount alone, at the format's digits.
    assert_eq!(
        text(field(None), json!({"amount": 10}), json!({})),
        json!("⟦number:10|digits=2|style=fixed⟧")
    );
    // The built-in currency display takes the default too.
}

/// Spec p10/03 R34: a money value shows in its own currency, the digits those of the amount's
/// text (`1200` JPY, `1.234` KWD); a format's `currency` is not the field's, and its `digits`
/// never drop below the amount's.
#[test]
fn money_digits_from_the_value() {
    let cells = CellMemo::default();
    let show = |field: Value, amount: Value| {
        displayed(
            &field,
            json!({"price": amount}),
            None,
            json!({"formats.currency.default": "GBP"}),
            &cells,
        )
    };
    let plain = json!({"name": "price", "type": "MONEY"});
    for (amount, expected) in [
        (
            json!({"amount": "12.50", "currency": "USD"}),
            "⟦currency:12.5|currency=USD|digits=2⟧",
        ),
        (
            json!({"amount": "1200", "currency": "JPY"}),
            "⟦currency:1200|currency=JPY|digits=0⟧",
        ),
        (
            json!({"amount": "1.234", "currency": "KWD"}),
            "⟦currency:1.234|currency=KWD|digits=3⟧",
        ),
    ] {
        let out = show(plain.clone(), amount);
        assert_eq!(out["text"], json!(expected));
        assert_eq!(out["numeric"], json!(true));
    }
    // A null shows the placeholder.
    assert_eq!(show(plain.clone(), Value::Null)["text"], json!("—"));
    // A format's `currency` is ignored (the server answers formatMismatch); `digits` below the
    // exponent never round the amount.
    let formatted = json!({"name": "price", "type": "MONEY",
        "display": {"format": {"kind": "currency", "currency": "EUR", "digits": 0}}});
    assert_eq!(
        show(formatted, json!({"amount": "12.50", "currency": "USD"}))["text"],
        json!("⟦currency:12.5|currency=USD|digits=2⟧")
    );
    // Compact rounds as the host's compact form does (spec p8/14 R14): no digits are forced on it.
    let compact = json!({"name": "price", "type": "MONEY",
        "display": {"format": {"kind": "currency", "notation": "compact"}}});
    assert_eq!(
        show(compact, json!({"amount": "1234567.00", "currency": "EUR"}))["text"],
        json!("⟦currency:1234567|currency=EUR|notation=compact⟧")
    );
    // A number kind shows the amount alone, at its own digits.
    let number = json!({"name": "price", "type": "MONEY",
        "display": {"format": {"kind": "number", "currency": "EUR"}}});
    assert_eq!(
        show(number, json!({"amount": "1.234", "currency": "KWD"}))["text"],
        json!("⟦number:1.234|digits=3⟧")
    );
}

/// R21: `valueIcon: flag` draws the flag of a string value that is a country code, any case.
#[test]
fn flag_from_string_value() {
    let cells = CellMemo::default();
    let field = json!({"name": "country", "type": "STRING", "display": {"valueIcon": "flag", "icon": "globe"}});
    let out = displayed(&field, json!({"country": "DE"}), None, json!({}), &cells);
    assert_eq!(out, json!({"text": "DE", "icon": "flag:de"}));
    let out = displayed(&field, json!({"country": "de"}), None, json!({}), &cells);
    assert_eq!(out["icon"], json!("flag:de"));
}

/// R21: a value that is no listed country code gets no flag; the fixed icon stands.
#[test]
fn unknown_code_no_icon() {
    let cells = CellMemo::default();
    let flag_only = json!({"name": "country", "type": "STRING", "display": {"valueIcon": "flag"}});
    for value in ["XX", "DEU", "", "d1"] {
        let out = displayed(
            &flag_only,
            json!({"country": value}),
            None,
            json!({}),
            &cells,
        );
        assert_eq!(out.get("icon"), None, "{value}");
    }
    let fixed = json!({"name": "country", "type": "STRING", "display": {"valueIcon": "flag", "icon": "globe"}});
    let out = displayed(&fixed, json!({"country": "XX"}), None, json!({}), &cells);
    assert_eq!(out["icon"], json!("globe"));
}

/// R21: a picklist value's badge takes the flag of its value when its option has no icon.
#[test]
fn flag_from_picklist_value() {
    let cells = CellMemo::default();
    let field = json!({"name": "country", "type": "MULTI_PICKLIST", "display": {"valueIcon": "flag"},
        "picklist": {"values": [{"value": "DE", "label": "Germany"}, {"value": "EU", "label": "Europe"}]}});
    // `EU` is no country of the icon set: no flag.
    let out = displayed(
        &field,
        json!({"country": ["DE", "EU"]}),
        None,
        json!({}),
        &cells,
    );
    assert_eq!(
        out["badges"],
        json!([
            {"text": "Germany", "tone": "neutral", "icon": "flag:de"},
            {"text": "Europe", "tone": "neutral"}
        ])
    );
    assert_eq!(out.get("icon"), None);
}

/// R22: a picklist option's own icon wins over the flag; a true rule's icon wins over both, and
/// its tone tints the badges.
#[test]
fn option_icon_wins() {
    let cells = CellMemo::default();
    let schema = json!({"name": "deals", "fields": [{"name": "country", "type": "PICKLIST"}, {"name": "amount", "type": "NUMBER"}]});
    let field = json!({"name": "country", "type": "PICKLIST", "display": {"valueIcon": "flag"},
        "picklist": {"values": [{"value": "DE", "label": "Germany", "icon": "star"}]}});
    let out = displayed(
        &field,
        json!({"country": "DE"}),
        Some(&schema),
        json!({}),
        &cells,
    );
    assert_eq!(
        out["badges"],
        json!([{"text": "Germany", "tone": "neutral", "icon": "star"}])
    );
    let mut ruled = field.clone();
    ruled["display"]["rules"] =
        json!([{"when": "amount > 100", "icon": "alert-triangle", "tone": "danger"}]);
    let out = displayed(
        &ruled,
        json!({"country": "DE", "amount": 500}),
        Some(&schema),
        json!({}),
        &cells,
    );
    assert_eq!(
        out["badges"],
        json!([{"text": "Germany", "tone": "danger", "icon": "star"}])
    );
    assert_eq!(out["icon"], json!("alert-triangle"));
    assert_eq!(out["tone"], json!("danger"));
    let out = displayed(
        &ruled,
        json!({"country": "DE", "amount": 5}),
        Some(&schema),
        json!({}),
        &cells,
    );
    assert_eq!(
        out["badges"],
        json!([{"text": "Germany", "tone": "neutral", "icon": "star"}])
    );
    assert_eq!(out.get("tone"), None);
}

/// R23: each rule compiles once per session however many rows it draws; the first true rule
/// wins; a rule that does not compile or is not BOOLEAN is false.
#[test]
fn rule_compiles_once_per_session() {
    let cells = CellMemo::default();
    let schema = json!({"name": "deals", "fields": [{"name": "amount", "type": "NUMBER"}]});
    let field = json!({"name": "amount", "type": "NUMBER", "display": {"icon": "coins", "align": "start", "rules": [
        {"when": "amount +", "tone": "info"},
        {"when": "amount", "tone": "info"},
        {"when": "amount > 1000", "icon": "trending-up", "tone": "success"},
        {"when": "amount < 0", "tone": "danger"}
    ]}});
    let rows = [json!(5000), json!(10), json!(-3), json!(2000), Value::Null];
    let shown: Vec<Value> = rows
        .iter()
        .map(|amount| {
            displayed(
                &field,
                json!({"amount": amount}),
                Some(&schema),
                json!({}),
                &cells,
            )
        })
        .collect();
    assert_eq!(cells.compiled_rules(), 4);
    assert_eq!(
        (shown[0]["icon"].clone(), shown[0]["tone"].clone()),
        (json!("trending-up"), json!("success"))
    );
    assert_eq!(
        (shown[1]["icon"].clone(), shown[1].get("tone")),
        (json!("coins"), None)
    );
    assert_eq!(
        (shown[2]["icon"].clone(), shown[2]["tone"].clone()),
        (json!("coins"), json!("danger"))
    );
    assert_eq!(shown[3]["tone"], json!("success"));
    // `align: start` takes the number's alignment away.
    assert_eq!(shown[0].get("numeric"), None);
}

/// R22, R23 and spec p10/03 R16: a rule reads a money field as money, whose amount is `AMOUNT()`.
#[test]
fn a_rule_reads_a_money_amount() {
    let schema = json!({"name": "deals", "fields": [{"name": "amount", "type": "MONEY"}]});
    let field = json!({"name": "amount", "type": "MONEY", "display": {
        "format": {"kind": "currency", "accounting": true},
        "rules": [{"when": "AMOUNT(amount) < 0", "icon": "arrow-down", "tone": "danger"}]
    }});
    let cells = CellMemo::default();
    let ruled = |amount: Value| {
        let shown = displayed(
            &field,
            json!({"amount": amount}),
            Some(&schema),
            json!({}),
            &cells,
        );
        (shown.get("icon").cloned(), shown.get("tone").cloned())
    };
    assert_eq!(
        ruled(json!({"amount": "-10.00", "currency": "EUR"})),
        (Some(json!("arrow-down")), Some(json!("danger")))
    );
    assert_eq!(
        ruled(json!({"amount": "10.00", "currency": "EUR"})),
        (None, None)
    );
    assert_eq!(ruled(Value::Null), (None, None));
}

/// R24: a narrower display replaces the field's member by member, `rules` whole.
#[test]
fn narrower_member_replaces() {
    let field = json!({"name": "amount", "type": "NUMBER", "display": {
        "format": {"kind": "number", "digits": 2},
        "icon": "coins",
        "rules": [{"when": "amount > 1", "tone": "info"}, {"when": "amount > 2", "tone": "danger"}]
    }});
    let merged = with_display(
        &field,
        Some(
            &json!({"format": {"kind": "percent"}, "rules": [{"when": "amount < 0", "tone": "warning"}]}),
        ),
    );
    assert_eq!(
        merged["display"],
        json!({"format": {"kind": "percent"}, "icon": "coins", "rules": [{"when": "amount < 0", "tone": "warning"}]})
    );
    assert_eq!(with_display(&field, None), Cow::Borrowed(&field));
    assert_eq!(
        with_display(&field, Some(&json!({}))),
        Cow::Borrowed(&field)
    );
    let bare = json!({"name": "amount", "type": "NUMBER"});
    assert_eq!(
        with_display(&bare, Some(&json!({"align": "end"})))["display"],
        json!({"align": "end"})
    );
}

/// Kn-dev spec p8/14 R30: `kn.stat`'s and `kn.chart`'s currency formats with no code take
/// `formats.currency.default`; a format with a code, another kind, or no setting is left as given.
#[test]
fn stat_and_chart_take_currency_default() {
    let cells = CellMemo::default();
    let catalog = BTreeMap::new();
    let context = json!({});
    let with = |settings: Value, props: Value| {
        let manifest = json!({"settings": settings});
        let env = Env {
            currencies: &[],
            read_only: false,
            compact: false,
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
        let Value::Object(props) = props else {
            unreachable!()
        };
        crate::display::with_currency_default(&props, &env).map(Value::Object)
    };
    let gbp = json!({"formats.currency.default": "GBP"});
    assert_eq!(
        with(
            gbp.clone(),
            json!({"format": {"kind": "currency", "digits": 0}})
        ),
        Some(json!({"format": {"kind": "currency", "digits": 0, "currency": "GBP"}}))
    );
    assert_eq!(
        with(
            gbp.clone(),
            json!({"measures": [{"format": {"kind": "currency"}}, {"format": {"kind": "currency", "currency": "EUR"}}]})
        ),
        Some(json!({"measures": [
            {"format": {"kind": "currency", "currency": "GBP"}},
            {"format": {"kind": "currency", "currency": "EUR"}}
        ]}))
    );
    assert_eq!(
        with(
            gbp.clone(),
            json!({"format": {"kind": "currency", "currency": "EUR"}})
        ),
        None
    );
    assert_eq!(with(gbp, json!({"format": {"kind": "number"}})), None);
    assert_eq!(
        with(json!({}), json!({"format": {"kind": "currency"}})),
        None
    );
}
