use serde_json::{Map, Value, json};

use super::*;

fn item(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn the_built_in_light_map_is_kn_uis() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../kn-sdk-web/packages/ui/src/tokens.ts"
    ))
    .unwrap();
    let light = source
        .split("export const LIGHT")
        .nth(1)
        .unwrap()
        .split("};")
        .next()
        .unwrap();
    let mut entries = Vec::new();
    for line in light.lines().map(str::trim).filter(|l| l.contains(": '#")) {
        let (key, value) = line.split_once(':').unwrap();
        entries.push((
            key.trim().trim_matches('\'').to_owned(),
            value.trim().trim_end_matches(',').trim_matches('\'').to_owned(),
        ));
    }
    let ours: Vec<(String, String)> = LIGHT.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    assert_eq!(entries, ours);
}

#[test]
fn colour_tokens_resolve_to_the_light_map_and_text_defaults_to_fg() {
    let light = built_in_light();
    let out = render_template(
        &item(
            json!({"label": "Invoice", "body": [{"type": "heading", "color": "primary"}, {"type": "x", "color": "#123456"}]}),
        ),
        &light,
        Some("number"),
    );
    assert_eq!(out["body"][0]["color"], "#3554d1");
    assert_eq!(out["body"][1]["color"], "#123456");
    assert_eq!(out["style"]["color"], "#161a21");
    assert_eq!(
        out["fileName"],
        json!([{"type": "text", "text": "Invoice"}, {"type": "text", "text": " "}, {"type": "field", "path": "number"}])
    );
}

/// A stored item carries its id, its audit fields and `null` members; the renderer refuses every
/// member `document-template.v1` does not list, so the render template has only the schema's.
#[test]
fn a_stored_item_renders_only_its_template_members() {
    let out = render_template(
        &item(json!({
            "id": "0194f0c2-0000-7000-8000-000000000000",
            "key": "invoice", "label": "Invoice", "collection": "invoices", "active": true,
            "description": null, "page": null, "header": null, "fileName": null,
            "createdAt": "2026-11-24T10:00:00Z", "createdBy": null,
            "updatedAt": "2026-11-24T10:00:00Z", "updatedBy": null,
            "body": [{"type": "paragraph", "content": []}]
        })),
        &built_in_light(),
        None,
    );
    let mut names: Vec<&str> = out.as_object().unwrap().keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["active", "body", "collection", "fileName", "key", "label", "style"]
    );
    assert!(!template_members().is_empty());
}

#[test]
fn names_are_cleaned_and_end_in_pdf() {
    assert_eq!(
        document_name(&["Factuur ".into(), "a/b\u{202E}".into()], "x"),
        "Factuur a-b.pdf"
    );
    assert_eq!(document_name(&["\u{7}".into()], "Invoice"), "Invoice.pdf");
    assert_eq!(document_name(&["y".repeat(300)], "x").chars().count(), 204);
}

#[test]
fn locale_and_zone_fall_back_to_the_tenants() {
    let fixed = Source::Fixed("nl_NL".into());
    assert_eq!(choose(&fixed, "en_US", None, None, is_locale).value, "nl_NL");
    let bad = Source::Fixed("dutch".into());
    let chosen = choose(&bad, "en_US", None, None, is_locale);
    assert!(chosen.fell_back);
    assert_eq!(chosen.value, "en_US");
    assert!(choose(&Source::Generator, "en_US", None, None, is_locale).fell_back);
    assert_eq!(
        source(
            &item(json!({"timeZone": {"source": "field", "field": "zone"}})),
            "timeZone"
        ),
        Source::Field("zone".into())
    );
    assert_eq!(source(&item(json!({})), "locale"), Source::Tenant);
}

/// Spec p6/18 R4: a cell's `fill` and borders hold their colours under `color`, so their tokens
/// resolve like every other.
#[test]
fn a_fill_token_resolves() {
    let cell = json!({"blocks": [], "fill": {"color": "primary"}, "borders": {"top": {"width": 1, "color": "fg"}}});
    let out = render_template(
        &item(
            json!({"label": "Ruled", "body": [{"type": "grid", "columns": [{"fr": 1}], "rows": [{"cells": [cell]}]}]}),
        ),
        &built_in_light(),
        None,
    );
    let cell = &out["body"][0]["rows"][0]["cells"][0];
    assert_eq!(cell["fill"]["color"], "#3554d1");
    assert_eq!(cell["borders"]["top"]["color"], "#161a21");
}
