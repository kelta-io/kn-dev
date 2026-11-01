#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::*;
use crate::error::VALIDATION_FAILED;
use crate::testing::registry_of;

/// R11, R12: every catalog key and every alias resolves to its canonical key; a Phase 2 or
/// unknown type is refused.
#[test]
fn type_resolution() {
    let registry = registry_of(&[], Vec::new());
    let catalog = registry.catalog();
    let mut inputs = 0;
    for entry in catalog.entries() {
        assert_eq!(
            resolve_type(catalog, &entry.key).map(|e| e.key.as_str()),
            Some(entry.key.as_str())
        );
        inputs += 1;
        for alias in entry.aliases.iter().flatten() {
            assert_eq!(
                resolve_type(catalog, alias).map(|e| e.key.as_str()),
                Some(entry.key.as_str()),
                "{alias}"
            );
            inputs += 1;
        }
    }
    assert!(inputs >= 11, "the basic types and their aliases");
    for (alias, key) in [
        ("number", "DOUBLE"),
        ("object", "JSON"),
        ("array", "JSON"),
        ("reference", "MASTER_DETAIL"),
        ("lookup", "LOOKUP"),
        ("string", "STRING"),
    ] {
        assert_eq!(resolve_type(catalog, alias).unwrap().key, key, "{alias}");
    }
    for refused in ["PICKLIST", "CURRENCY", "AUTO_NUMBER", "Number", "", "varchar"] {
        assert!(resolve_type(catalog, refused).is_none(), "{refused}");
    }
    let error = type_error("PICKLIST", "type");
    assert_eq!(error.field.as_deref(), Some("type"));
    assert_eq!(error.code.as_deref(), Some(VALIDATION_FAILED));
    assert_eq!(error.message, "Invalid field type: 'PICKLIST'");
}

/// R8, R9, R10: required, not reserved for API callers, patterned.
#[test]
fn name_rules() {
    let problem =
        |value: Option<Value>, reserved: bool| name_error(value.as_ref(), "name", reserved).map(|e| e.message);
    assert_eq!(problem(None, true).as_deref(), Some("Field name is required"));
    assert_eq!(
        problem(Some(json!(" ")), true).as_deref(),
        Some("Field name is required")
    );
    let pattern = "Field name must start with a letter and contain only letters, numbers, and underscores";
    for bad in ["1st", "_x", "first-name", "first name", "naïve"] {
        assert_eq!(problem(Some(json!(bad)), true).as_deref(), Some(pattern), "{bad}");
    }
    for good in ["firstName", "x", "Field_1", "ALLCAPS"] {
        assert_eq!(problem(Some(json!(good)), true), None, "{good}");
    }
    for reserved in RESERVED_FIELD_NAMES {
        assert_eq!(
            problem(Some(json!(reserved)), true),
            Some(format!("Field name '{reserved}' is reserved and cannot be used"))
        );
        assert_eq!(
            problem(Some(json!(reserved)), false),
            None,
            "the platform writes {reserved}"
        );
    }
}

/// C6, C8: the column is the snake case of the name, bounded to an identifier.
#[test]
fn column_is_bounded_to_an_identifier() {
    assert_eq!(column_of("firstName", "name").unwrap(), "first_name");
    assert_eq!(column_of("userIDs", "name").unwrap(), "user_i_ds");
    let longest = format!("a{}", "b".repeat(MAX_IDENTIFIER_BYTES - 1));
    assert_eq!(column_of(&longest, "name").unwrap(), longest);
    // 32 humps: 64 bytes once snake-cased.
    let humps = "aB".repeat(21) + "c";
    let column = column_name(&humps);
    assert!(column.len() > MAX_IDENTIFIER_BYTES, "{column}");
    let error = column_of(&humps, "fields/2/name").unwrap_err();
    assert_eq!(error.field.as_deref(), Some("fields/2/name"));
    assert_eq!(
        error.message,
        format!("Field name '{humps}' is too long: its column '{column}' exceeds 63 bytes")
    );
}

/// C17: a derived attribute is stored as derived; another value is refused for an API caller.
#[test]
fn derived_attributes() {
    let mut errors = Vec::new();
    let mut body = Record::new();
    derived(&mut body, "indexed", json!(true), true, &mut errors);
    assert!(errors.is_empty());
    assert_eq!(body["indexed"], json!(true));

    body.insert("cascadeDelete".into(), json!(true));
    derived(&mut body, "cascadeDelete", json!(false), true, &mut errors);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code.as_deref(), Some("systemMaintained"));
    assert_eq!(body["cascadeDelete"], json!(false));

    let mut errors = Vec::new();
    body.insert("cascadeDelete".into(), json!(true));
    derived(&mut body, "cascadeDelete", json!(false), false, &mut errors);
    assert!(errors.is_empty());
    assert_eq!(body["cascadeDelete"], json!(false));
}

/// C16: an audit row is one of the four names on its system column.
#[test]
fn audit_rows() {
    let row = |name: &str, column: &str| {
        let mut row = Record::new();
        row.insert("name".into(), json!(name));
        row.insert("columnName".into(), json!(column));
        row
    };
    assert!(is_audit_row(&row("createdAt", "created_at")));
    assert!(is_audit_row(&row("updatedBy", "updated_by")));
    assert!(!is_audit_row(&row("createdAt", "created_at_2")));
    assert!(!is_audit_row(&row("title", "title")));
}
