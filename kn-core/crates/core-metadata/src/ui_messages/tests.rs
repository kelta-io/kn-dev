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
        set: false,
    }
}

fn set_row(key: &str, locale: &str, area: &str, text: Value) -> Row {
    Row {
        set: true,
        ..row(key, locale, area, text)
    }
}

/// Kn-dev spec p9/08 R11: per key, the set's row of the most specific locale that has one, else
/// the base catalog's.
#[test]
fn a_set_row_falls_back_to_the_base_per_key() {
    let chain = vec!["fr-ca".to_owned(), "fr".to_owned(), "en".to_owned()];
    let rows = vec![
        row("core.title", "fr-CA", "app", json!("Base CA")),
        set_row("core.title", "en", "app", json!("Set EN")),
        set_row("core.title", "fr", "app", json!("Set FR")),
        row("core.other", "fr", "app", json!("Base other")),
    ];
    let catalog = catalog(rows, &chain, false);
    assert_eq!(catalog.messages["core.title"], json!("Set FR"));
    assert_eq!(catalog.messages["core.other"], json!("Base other"));
    assert_eq!(catalog.locale, "fr-ca");
}

/// R11: a set row keeps the area rules: identity copy never reaches the shell, setup copy only
/// with setup access.
#[test]
fn set_rows_keep_the_area_rules() {
    let chain = vec!["en".to_owned()];
    let rows = vec![
        row("core.a", "en", "app", json!("base")),
        set_row("core.a", "en", "identity", json!("identity")),
        set_row("core.b", "en", "setup", json!("setup")),
    ];
    let member = catalog(rows.clone(), &chain, false);
    assert_eq!(member.messages["core.a"], json!("base"));
    assert!(!member.messages.contains_key("core.b"));
    assert_eq!(catalog(rows, &chain, true).messages["core.b"], json!("setup"));
}

/// R11: a set with no rows is no set: the catalog is the base's.
#[test]
fn an_empty_set_is_no_set() {
    let chain = vec!["en".to_owned()];
    let rows = vec![row("core.a", "en", "app", json!("base"))];
    let base = catalog(rows.clone(), &chain, false);
    assert_eq!(base.messages, catalog(rows, &chain, false).messages);
    assert_eq!(set_filter(3), "(message_set IS NULL OR message_set = $3)");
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
        assert!(rule_problems(&record(json!({"key": key, "text": "Hi"})), None, None, &packaged).is_empty());
    }
    let refused = rule_problems(
        &record(json!({"key": "core.mine", "text": "Hi"})),
        None,
        None,
        &packaged,
    );
    assert_eq!(codes(&refused), [KEY_RESERVED]);
    assert_eq!(refused[0].pointer(), "/data/attributes/key");
    // A locale variant of a packaged key is not a tenant key.
    assert!(
        rule_problems(
            &record(json!({"key": "core.title", "text": "Titel"})),
            None,
            None,
            &packaged
        )
        .is_empty()
    );
}

/// Kn-dev spec p4/08 C13: a key under `module.<id>.` only in module `<id>`'s own apply; another
/// module's apply and a tenant's own write keep `messageKeyReserved`.
#[test]
fn module_keys_only_in_their_own_apply() {
    let packaged = package();
    let row = record(json!({"key": "module.acc-plans.title", "text": "Plans"}));
    assert!(rule_problems(&row, None, Some("acc-plans"), &packaged).is_empty());
    for module in [Some("acc-other"), Some("acc"), None] {
        assert_eq!(
            codes(&rule_problems(&row, None, module, &packaged)),
            [KEY_RESERVED],
            "{module:?}"
        );
    }
    assert_eq!(key_module("module.acc-plans.title"), Some("acc-plans"));
    assert_eq!(key_module("module.acc-plans."), None);
    assert_eq!(key_module("module.acc-plans"), None);
    assert_eq!(key_module("modules.acc.title"), None);
}

/// Kn-dev spec p4/08 C13: a module key is a packaged key. Its placeholders are its package's: the
/// module's apply sets them, and any other write keeps the stored row's.
#[test]
fn module_key_placeholders_come_from_the_module_package() {
    let packaged = package();
    let key = "module.acc-plans.renewals";
    let shipped = record(json!({"key": key, "text": "{count} renewals"}));
    // The module's apply writes its package text, placeholders included.
    assert!(rule_problems(&shipped, None, Some("acc-plans"), &packaged).is_empty());
    let edit = |text: Value, module: Option<&str>| {
        rule_problems(
            &record(json!({"key": key, "text": text})),
            Some(&shipped),
            module,
            &packaged,
        )
    };
    assert!(edit(json!("{count} Verlängerungen"), None).is_empty());
    let dropped = edit(json!("Renewals"), None);
    assert_eq!(codes(&dropped), [PLACEHOLDERS]);
    assert_eq!(dropped[0].meta["placeholders"], json!(["count"]));
    assert_eq!(codes(&edit(json!("{count} for {user}"), None)), [PLACEHOLDERS]);
    assert_eq!(
        codes(&edit(json!("{count} for {user}"), Some("acc-other"))),
        [PLACEHOLDERS]
    );
    // An upgrade of the module's package may change them.
    assert!(edit(json!("{total} renewals"), Some("acc-plans")).is_empty());
}

/// Kn-dev spec p4/08 C24: no key the distribution ships is in a module's namespace, so a module
/// never takes a shipped key.
#[test]
fn no_shipped_key_is_in_a_module_namespace() {
    let mut package = core_model::package::core().unwrap();
    package.platform.clear();
    let registry = core_model::SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let shipped: Vec<String> = packaged(&registry)
        .into_keys()
        .filter(|key| key_module(key).is_some())
        .collect();
    assert_eq!(shipped, Vec::<String>::new());
    let copy: BTreeMap<String, Value> =
        serde_json::from_str(include_str!("../../../../metadata/ui-messages.en.json")).unwrap();
    assert!(copy.keys().all(|key| key_module(key).is_none()));
    // `module.actor` (spec p4/05's copy) is one segment below `module.`, not a namespace.
    assert_eq!(key_module("module.actor"), None);
}

#[test]
fn a_packaged_key_keeps_exactly_its_placeholders() {
    let packaged = package();
    let stored = record(json!({"key": "core.days", "text": "{count} days"}));
    let ok = |text: Value| {
        rule_problems(
            &record(json!({"key": "core.days", "text": text})),
            Some(&stored),
            None,
            &packaged,
        )
    };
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
            Some(&stored),
            None,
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

/// Kn-dev spec p5/02 C9: `area: identity` is refused at `/data/attributes/area` on a key with no
/// packaged `module.kn-identity.*` row; a packaged identity key and its locale variants take it.
#[test]
fn area_identity_needs_a_packaged_key() {
    let packaged = BTreeMap::from([
        (
            "module.kn-identity.sign-in.heading".to_owned(),
            IDENTITY_AREA.to_owned(),
        ),
        ("core.title".to_owned(), "setup".to_owned()),
    ]);
    let problems = |key: &str| {
        area_problems(
            &record(json!({"key": key, "locale": "de", "area": "identity", "text": "x"})),
            &packaged,
        )
    };
    assert!(problems("module.kn-identity.sign-in.heading").is_empty());
    for key in [
        "tenant.welcome",
        "label.auth-methods.password.label",
        "core.title",
        "module.kn-identity.unknown",
    ] {
        let found = problems(key);
        assert_eq!(codes(&found), [AREA_RESERVED], "{key}");
        assert_eq!(found[0].pointer(), "/data/attributes/area");
    }
    let setup = record(json!({"key": "tenant.welcome", "area": "setup", "text": "x"}));
    assert!(area_problems(&setup, &packaged).is_empty());
    // Who may write it: identity area, a packaged identity key, or an auth-methods label row.
    assert!(is_identity_copy(
        "module.kn-identity.sign-in.heading",
        &[None],
        &packaged
    ));
    assert!(is_identity_copy(
        "label.auth-methods.password.label",
        &[Some("setup")],
        &packaged
    ));
    assert!(is_identity_copy(
        "tenant.x",
        &[Some("app"), Some("identity")],
        &packaged
    ));
    assert!(!is_identity_copy("core.title", &[Some("setup")], &packaged));
    assert!(!is_identity_copy(
        "label.ui-routes.core.home.label",
        &[Some("setup")],
        &packaged
    ));
}

/// Kn-dev spec p5/02 C9: rows of area `identity` reach only kn-identity's sign-in data, never the
/// catalog `GET /api/ui/messages` serves, setup access or not.
#[test]
fn area_identity_is_never_delivered_to_the_shell() {
    let chain = locale_chain(Some("en"));
    let rows = || {
        vec![
            row(
                "module.kn-identity.sign-in.heading",
                "en",
                IDENTITY_AREA,
                json!("Sign In"),
            ),
            row("core.title", "en", "setup", json!("Title")),
            row("app.title", "en", APP_AREA, json!("App")),
        ]
    };
    for setup in [true, false] {
        let catalog = catalog(rows(), &chain, setup);
        assert!(
            !catalog.messages.contains_key("module.kn-identity.sign-in.heading"),
            "setup {setup}"
        );
        assert!(catalog.messages.contains_key("app.title"));
        assert_eq!(catalog.messages.contains_key("core.title"), setup);
    }
}
