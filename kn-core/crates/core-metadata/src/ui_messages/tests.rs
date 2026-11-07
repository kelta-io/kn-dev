#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn record(value: Value) -> Record {
    value.as_object().unwrap().clone()
}

fn codes(errors: &[FieldError]) -> Vec<&str> {
    errors.iter().map(FieldError::code).collect()
}

fn package() -> BTreeMap<String, BTreeSet<String>> {
    BTreeMap::from([
        ("core.days".to_owned(), BTreeSet::from(["count".to_owned()])),
        ("core.title".to_owned(), BTreeSet::new()),
    ])
}

fn row(key: &str, locale: &str, area: &str, text: Value) -> Row {
    Row {
        key: key.into(),
        locale: locale.into(),
        area: area.into(),
        text,
    }
}

#[test]
fn placeholders_are_word_names_in_braces() {
    assert_eq!(
        placeholders("{count} of {total}, {not a name} {} {x"),
        BTreeSet::from(["count".to_owned(), "total".to_owned()])
    );
}

#[test]
fn text_is_a_string_or_a_plural_map_with_other() {
    assert!(text_problems(&json!("Save")).is_empty());
    assert!(text_problems(&json!({"one": "a", "other": "b"})).is_empty());
    assert_eq!(codes(&text_problems(&json!({"one": "a"}))), ["required"]);
    assert_eq!(codes(&text_problems(&json!({"other": "b", "lots": "c"}))), ["enum"]);
    assert_eq!(codes(&text_problems(&json!({"other": 3}))), ["type"]);
    assert_eq!(codes(&text_problems(&json!(["a"]))), ["type"]);
    assert_eq!(codes(&text_problems(&json!("x".repeat(MAX_TEXT + 1)))), ["maxLength"]);
    assert!(text_problems(&json!("é".repeat(MAX_TEXT))).is_empty());
    // Plain text, never HTML: markup is kept as written.
    assert!(text_problems(&json!("<b>bold</b>")).is_empty());
}

#[test]
fn a_tenant_key_starts_tenant_or_label() {
    let packaged = package();
    for key in ["tenant.welcome", "label.ui-routes.core.setup.title"] {
        assert!(rule_problems(&record(json!({"key": key, "text": "Hi"})), true, &packaged).is_empty());
    }
    let refused = rule_problems(&record(json!({"key": "core.mine", "text": "Hi"})), true, &packaged);
    assert_eq!(codes(&refused), [KEY_RESERVED]);
    assert_eq!(refused[0].pointer(), "/data/attributes/key");
    // A locale variant of a packaged key is not a tenant key.
    assert!(rule_problems(&record(json!({"key": "core.title", "text": "Titel"})), true, &packaged).is_empty());
}

#[test]
fn a_packaged_key_keeps_exactly_its_placeholders() {
    let packaged = package();
    let ok = |text: Value| rule_problems(&record(json!({"key": "core.days", "text": text})), false, &packaged);
    assert!(ok(json!({"one": "one day", "other": "{count} days"})).is_empty());
    assert!(ok(json!("{count} Tage")).is_empty());
    let dropped = ok(json!("No placeholders"));
    assert_eq!(codes(&dropped), [PLACEHOLDERS]);
    assert_eq!(dropped[0].pointer(), "/data/attributes/text");
    assert_eq!(dropped[0].meta["placeholders"], json!(["count"]));
    assert_eq!(codes(&ok(json!("{count} days for {user}"))), [PLACEHOLDERS]);
    assert_eq!(
        codes(&rule_problems(
            &record(json!({"key": "core.title", "text": "{x}"})),
            false,
            &packaged
        )),
        [PLACEHOLDERS]
    );
}

#[test]
fn the_packaged_seed_is_read_from_the_package() {
    let mut package = core_model::package::core().unwrap();
    package.platform.clear();
    let registry = core_model::SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let packaged = packaged(&registry);
    assert!(packaged.len() > 500, "{}", packaged.len());
    assert_eq!(
        packaged.get("core.apiTokens.days"),
        Some(&BTreeSet::from(["count".to_owned()]))
    );
    for key in packaged.keys() {
        assert!(!TENANT_PREFIXES.iter().any(|p| key.starts_with(p)), "{key}");
    }
}

#[test]
fn the_chain_is_locale_then_language_then_en() {
    assert_eq!(locale_chain(Some("de_CH")), ["de-ch", "de", "en"]);
    assert_eq!(locale_chain(Some("en-GB")), ["en-gb", "en"]);
    assert_eq!(locale_chain(Some("EN")), ["en"]);
    assert_eq!(locale_chain(None), ["en"]);
}

#[test]
fn the_most_specific_locale_wins_per_key() {
    let rows = vec![
        row("core.a", "en", "app", json!("A")),
        row("core.a", "de", "app", json!("A de")),
        row("core.b", "en", "app", json!("B")),
        row("core.b", "de-CH", "app", json!("B ch")),
        row("core.c", "en", "app", json!("C")),
        row("core.d", "fr", "app", json!("D fr")),
    ];
    let catalog = catalog(rows, &locale_chain(Some("de-ch")), false);
    assert_eq!(catalog.locale, "de-ch");
    assert_eq!(
        Value::Object(catalog.messages),
        json!({"core.a": "A de", "core.b": "B ch", "core.c": "C"})
    );
}

#[test]
fn setup_rows_come_only_with_setup_access() {
    let rows = || {
        vec![
            row("core.app", "en", "app", json!("App")),
            row("core.setup", "en", "setup", json!("Setup")),
            row("core.odd", "en", "APP", json!("Odd")),
        ]
    };
    let member = catalog(rows(), &locale_chain(None), false);
    assert_eq!(Value::Object(member.messages.clone()), json!({"core.app": "App"}));
    let admin = catalog(rows(), &locale_chain(None), true);
    assert_eq!(admin.messages.len(), 3);
    assert_ne!(version(&member), version(&admin));
}

#[test]
fn a_malformed_row_is_dropped_by_name() {
    let rows = vec![
        row("core.ok", "en", "app", json!("Fine")),
        row("core.bad", "en", "app", json!({"one": "no other"})),
        row("core.num", "en", "app", json!(7)),
    ];
    let catalog = catalog(rows, &locale_chain(None), true);
    assert_eq!(Value::Object(catalog.messages.clone()), json!({"core.ok": "Fine"}));
    assert_eq!(
        catalog.dropped,
        [
            ("core.bad".to_owned(), "en".to_owned()),
            ("core.num".to_owned(), "en".to_owned())
        ]
    );
}

#[test]
fn the_version_moves_with_any_text() {
    let one = catalog(vec![row("core.a", "en", "app", json!("A"))], &locale_chain(None), false);
    let two = catalog(vec![row("core.a", "en", "app", json!("B"))], &locale_chain(None), false);
    assert_ne!(version(&one), version(&two));
    assert_eq!(version(&one).len(), 64);
}
