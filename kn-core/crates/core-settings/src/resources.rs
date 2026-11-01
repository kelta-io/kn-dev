//! The platform resources of settings (spec p1/04 → Storage; spec p1/03 → Terms):
//! `setting-definitions` and `tiers` are platform content of the packages; `setting-platform-values`
//! is written only by the settings write path, so no package file may carry it.

use core_model::{FieldSpec, Package, PlatformResource};
use kn_settings::{DEFAULT_WRITE_PERMISSION, SETTING_DEFINITIONS, SETTING_PLATFORM_VALUES, TIERS};
use serde_json::{Map, Value, json};

fn field(name: &str, type_key: &str) -> FieldSpec {
    FieldSpec::new(name, type_key)
}

/// A field the loader fills with `default` when a file leaves it out (the column's own default).
fn defaulted(name: &str, type_key: &str, default: Value) -> FieldSpec {
    FieldSpec {
        default: Some(default),
        ..FieldSpec::new(name, type_key)
    }
}

fn column(name: &str, type_key: &str, column: &str) -> FieldSpec {
    FieldSpec {
        column: Some(column.to_owned()),
        ..FieldSpec::new(name, type_key)
    }
}

/// The three settings resources, for `kn_core::wiring::platform_resources`.
pub fn platform_resources() -> Vec<PlatformResource> {
    vec![
        PlatformResource {
            name: SETTING_DEFINITIONS.into(),
            table: "setting_definition".into(),
            natural_key: vec!["key".into()],
            fields: vec![
                field("key", "STRING"),
                field("label", "STRING"),
                defaulted("description", "STRING", json!("")),
                field("category", "STRING"),
                field("schema", "JSON"),
                column("default", "JSON", "default_value"),
                field("allowedScopes", "JSON"),
                field("exposure", "STRING"),
                defaulted("writePermission", "STRING", json!(DEFAULT_WRITE_PERMISSION)),
                defaulted("userEditable", "BOOLEAN", json!(false)),
                defaulted("protected", "BOOLEAN", json!(false)),
                defaulted("secret", "BOOLEAN", json!(false)),
                defaulted("restartRequired", "BOOLEAN", json!(false)),
                // System-maintained: the loader sets it from the package (owner_field).
                field("owner", "STRING"),
            ],
            check: Some(crate::definitions::check),
            owner_field: Some("owner".into()),
        },
        PlatformResource {
            name: TIERS.into(),
            table: "tier".into(),
            natural_key: vec!["code".into()],
            fields: vec![field("code", "STRING"), field("label", "STRING")],
            check: Some(check_tiers),
            owner_field: None,
        },
        PlatformResource {
            name: SETTING_PLATFORM_VALUES.into(),
            table: "setting_platform_value".into(),
            natural_key: vec!["scope".into(), "key".into()],
            fields: vec![field("scope", "STRING"), field("key", "STRING"), field("value", "JSON")],
            check: Some(refuse_platform_values),
            owner_field: None,
        },
    ]
}

/// A tier code is upper case: `^[A-Z][A-Z0-9_]{0,63}$`; a label 1 to 200 characters.
fn check_tiers(_package: &Package, records: &[Map<String, Value>]) -> Vec<String> {
    let mut problems = Vec::new();
    for (i, record) in records.iter().enumerate() {
        let code = record.get("code").and_then(Value::as_str).unwrap_or_default();
        let mut chars = code.chars();
        let ok = code.len() <= 64
            && chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !ok {
            problems.push(format!(
                "tier {code:?} (record {i}): the code must match ^[A-Z][A-Z0-9_]{{0,63}}$"
            ));
        }
        let label = record.get("label").and_then(Value::as_str).unwrap_or_default();
        if label.is_empty() || label.chars().count() > 200 {
            problems.push(format!(
                "tier {code} (record {i}): the label must be 1 to 200 characters"
            ));
        }
    }
    problems
}

/// Platform and tier values are platform data written only through the settings API (C20).
fn refuse_platform_values(_package: &Package, records: &[Map<String, Value>]) -> Vec<String> {
    if records.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "{SETTING_PLATFORM_VALUES} is written only through /api/admin/settings, never by a package"
        )]
    }
}
