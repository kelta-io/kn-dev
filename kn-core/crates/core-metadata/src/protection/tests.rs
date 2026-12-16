use core_catalogs::{Companion, FieldTypeCatalog};
use serde_json::json;

use super::*;

fn record(value: Value) -> Record {
    value.as_object().cloned().unwrap_or_default()
}

fn catalog() -> FieldTypeCatalog {
    crate::testing::registry_of(&[], Vec::new()).catalog().clone()
}

fn pointers(errors: &[FieldError]) -> Vec<&str> {
    errors.iter().filter_map(|error| error.field.as_deref()).collect()
}

#[test]
fn the_type_matrix_of_the_core_catalog() {
    let catalog = catalog();
    for key in [
        "STRING",
        "TEXT",
        "RICH_TEXT",
        "PHONE",
        "EMAIL",
        "URL",
        "INTEGER",
        "LONG",
        "DOUBLE",
        "BOOLEAN",
        "DATE",
        "DATETIME",
        "PERCENT",
        "JSON",
        "ARRAY",
        "GEOLOCATION",
    ] {
        assert!(encryptable(catalog.get(key).expect(key)), "{key}");
    }
    for key in [
        "FORMULA",
        "LOOKUP",
        "MASTER_DETAIL",
        "EXTERNAL_ID",
        "PICKLIST",
        "MULTI_PICKLIST",
        // Spec p10/03 R38 is not built: sealing the pair together.
        "MONEY",
    ] {
        assert!(!encryptable(catalog.get(key).expect(key)), "{key}");
    }
}

#[test]
fn custom_type_of_a_refused_storage_is_refused() {
    let catalog = catalog();
    let string = catalog.get("STRING").expect("STRING").clone();
    let uuid = FieldTypeEntry {
        storage_type: Some(StorageType::Uuid),
        ..string.clone()
    };
    assert!(!encryptable(&uuid));
    let many = FieldTypeEntry {
        storage_config: Some(StorageConfig {
            many: true,
            ..Default::default()
        }),
        ..string.clone()
    };
    assert!(!encryptable(&many));
    let companion = FieldTypeEntry {
        companions: Some(vec![Companion {
            suffix: "ref".into(),
            display_name: "Ref".into(),
            storage_type: StorageType::Uuid,
            storage_config: None,
            validation: None,
        }]),
        ..string
    };
    assert!(!encryptable(&companion));
}

#[test]
fn a_secret_becomes_encrypted_unless_told_otherwise() {
    let mut secret = record(json!({"classification": "secret"}));
    fill(&mut secret);
    assert_eq!(secret.get(ENCRYPTED), Some(&json!(true)));
    let mut plain = record(json!({"encrypted": null}));
    fill(&mut plain);
    assert_eq!(plain.get(ENCRYPTED), None);
    let mut refused = record(json!({"classification": "secret", "encrypted": false}));
    fill(&mut refused);
    assert_eq!(pointers(&problems(None, None, &refused)), [ENCRYPTED]);
}

#[test]
fn the_pointer_follows_what_protects_the_field() {
    let encrypted = record(json!({"encrypted": true, "searchable": true}));
    assert_eq!(pointers(&problems(None, None, &encrypted)), [ENCRYPTED]);
    let secret = record(json!({"encrypted": true, "classification": "secret", "systemMaintained": true}));
    assert_eq!(pointers(&problems(None, None, &secret)), [CLASSIFICATION]);
    let sensitive = record(json!({"classification": "sensitive", "searchable": true}));
    assert_eq!(pointers(&problems(None, None, &sensitive)), [CLASSIFICATION]);
}

#[test]
fn a_default_is_refused_without_echoing_it() {
    let default = record(json!({"encrypted": true, "defaultValue": "kn-sentinel"}));
    let errors = problems(None, None, &default);
    assert_eq!(pointers(&errors), [ENCRYPTED]);
    assert!(!format!("{errors:?}").contains("kn-sentinel"));
}

#[test]
fn protection_is_fixed_at_creation_and_other_classes_are_not() {
    let plain = record(json!({"encrypted": false}));
    let sealed = record(json!({"encrypted": true}));
    let secret = record(json!({"encrypted": true, "classification": "secret"}));
    assert_eq!(pointers(&problems(None, Some(&plain), &sealed)), [ENCRYPTED]);
    assert_eq!(pointers(&problems(None, Some(&sealed), &plain)), [ENCRYPTED]);
    let null = record(json!({"encrypted": null}));
    assert_eq!(pointers(&problems(None, Some(&plain), &null)), [ENCRYPTED]);
    let promoted = record(json!({"encrypted": false, "classification": "secret"}));
    assert_eq!(pointers(&problems(None, Some(&plain), &promoted)), [CLASSIFICATION]);
    let lowered = record(json!({"encrypted": true, "classification": "sensitive"}));
    assert_eq!(pointers(&problems(None, Some(&secret), &lowered)), [CLASSIFICATION]);
    let pii = record(json!({"encrypted": false, "classification": "pii"}));
    let sensitive = record(json!({"encrypted": false, "classification": "sensitive"}));
    assert!(problems(None, Some(&pii), &sensitive).is_empty());
}
