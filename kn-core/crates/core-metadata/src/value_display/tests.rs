//! Unit tests of a field's display (kn-dev spec p8/14 R18, R21, R22).

#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn tools() -> Collection {
    crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new())
        .get("tools")
        .unwrap()
        .clone()
}

fn codes(errors: &[FieldError]) -> Vec<(String, String)> {
    errors
        .iter()
        .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
        .collect()
}

fn diagnostics(error: &FieldError) -> String {
    serde_json::to_string(&error.meta).unwrap()
}

/// R22: a rule that reads an encrypted field is refused at its pointer; one that reads its own
/// field or another plain field checks.
#[test]
fn rule_reads_no_encrypted_field() {
    let mut collection = tools();
    collection
        .fields
        .iter_mut()
        .find(|f| f.name() == "secret")
        .unwrap()
        .spec
        .encrypted = true;
    let limits = crate::rules::stored_limits();
    let rules = json!([
        {"when": "size > 2", "tone": "warning"},
        {"when": "ISBLANK(secret)", "icon": "lock"},
        {"when": "size", "tone": "danger"},
        {"when": "size <", "tone": "danger"},
    ]);
    let errors = rule_problems("display", &collection, &rules, limits);
    assert_eq!(
        codes(&errors),
        [
            ("display/rules/1/when".to_owned(), "FORMULA_INVALID".to_owned()),
            ("display/rules/2/when".to_owned(), "FORMULA_INVALID".to_owned()),
            ("display/rules/3/when".to_owned(), "FORMULA_INVALID".to_owned()),
        ]
    );
    assert!(diagnostics(&errors[0]).contains(PROTECTED_FIELD));
    assert!(diagnostics(&errors[1]).contains("RETURN_TYPE"));
    assert!(diagnostics(&errors[2]).contains("SYNTAX"));
}

/// R18: each type takes its kinds; a text field takes none.
#[test]
fn format_kind_fits_the_type() {
    let catalog = crate::testing::registry_of(&[], Vec::new()).catalog().clone();
    let kinds = |key: &str, returns: Option<&str>| format_kinds(catalog.get(key).unwrap(), returns);
    assert_eq!(kinds("INTEGER", None), ["integer", "number", "unit"]);
    assert!(kinds("DOUBLE", None).contains(&"bytes"));
    assert_eq!(kinds("CURRENCY", None), ["currency", "number"]);
    assert_eq!(kinds("PERCENT", None), ["percent", "number"]);
    assert_eq!(kinds("DATE", None), ["date"]);
    assert_eq!(kinds("DATETIME", None), ["datetime", "date"]);
    assert!(kinds("FORMULA", Some("NUMBER")).contains(&"currency"));
    assert!(kinds("FORMULA", Some("TEXT")).is_empty());
    assert!(kinds("STRING", None).is_empty());
    assert!(kinds("AUTO_NUMBER", None).is_empty());
    let errors = typed_format_problems(
        "display/format",
        &json!({"kind": "currency", "dateForm": "full"}),
        catalog.get("STRING").unwrap(),
        None,
    );
    assert_eq!(
        codes(&errors),
        [("display/format/kind".to_owned(), FORMAT_MISMATCH.to_owned())]
    );
    // R21: a flag on a text or picklist field only.
    assert!(takes_flag(catalog.get("STRING").unwrap()) && takes_flag(catalog.get("PICKLIST").unwrap()));
    assert!(!takes_flag(catalog.get("INTEGER").unwrap()));
}
