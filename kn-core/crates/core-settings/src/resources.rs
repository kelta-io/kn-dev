//! The platform resources of settings (spec p1/04 → Storage; spec p1/03 → Terms):
//! `setting-definitions` and `tiers` are platform content of the packages; `setting-platform-values`
//! is written only by the settings write path, so no package file may carry it.

use core_model::{FieldSpec, Package, PlatformLookup, PlatformResource, ReferenceSpec};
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
                defaulted("guard", "BOOLEAN", json!(false)),
                // Spec p3/15 C2: the values stay in their environment.
                defaulted("local", "BOOLEAN", json!(false)),
                // Spec p6/03 C4: a sandbox's tenant value follows its parent's.
                defaulted("sandboxInherit", "BOOLEAN", json!(false)),
                // Kn-dev spec p9/09 R24: how node values combine along a path; absent on most.
                field("combine", "STRING"),
                // Kn-dev spec p9/07 R28, R30: a node admin writes its org-node values, and picks
                // from the list setting `nodeAdminChoices` names.
                defaulted("nodeAdminEditable", "BOOLEAN", json!(false)),
                field("nodeAdminChoices", "STRING"),
                defaulted("secret", "BOOLEAN", json!(false)),
                defaulted("restartRequired", "BOOLEAN", json!(false)),
                // Spec p2/06: how a quota's usage is counted; absent on every other setting.
                field("quota", "JSON"),
                // System-maintained: the loader sets it from the package (owner_field).
                field("owner", "STRING"),
            ],
            check: Some(crate::definitions::check),
            owner_field: Some("owner".into()),
            lookups: Vec::new(),
        },
        PlatformResource {
            name: TIERS.into(),
            table: "tier".into(),
            natural_key: vec!["code".into()],
            fields: vec![field("code", "STRING"), field("label", "STRING")],
            check: Some(check_tiers),
            owner_field: None,
            lookups: Vec::new(),
        },
        PlatformResource {
            name: SETTING_PLATFORM_VALUES.into(),
            table: "setting_platform_value".into(),
            // A tier value names its tier by code in a package file (spec p2/06 → Seed content);
            // a platform value has no tier.
            natural_key: vec!["scope".into(), "tier".into(), "key".into()],
            fields: vec![
                field("scope", "STRING"),
                FieldSpec {
                    column: Some("tier_id".to_owned()),
                    reference: Some(ReferenceSpec::to_collection(TIERS)),
                    ..FieldSpec::new("tierId", "LOOKUP")
                },
                field("key", "STRING"),
                // A `null` value ("no limit") is stored as JSON `null` (the column is NOT NULL).
                defaulted("value", "JSON", Value::Null),
            ],
            check: Some(check_platform_values),
            owner_field: None,
            lookups: vec![PlatformLookup {
                field: "tier".into(),
                id_field: "tierId".into(),
                target: TIERS.into(),
            }],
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

/// Platform and tier values are platform data written through the settings API (C20); a package
/// may only seed tier values (spec p2/06 → Seed content): a file with `"apply": "seed"` whose
/// records each name a tier by code, a key and a value.
fn check_platform_values(package: &Package, records: &[Map<String, Value>]) -> Vec<String> {
    if records.is_empty() {
        return Vec::new();
    }
    let seeded = package
        .platform
        .iter()
        .any(|file| file.resource == SETTING_PLATFORM_VALUES && file.is_seed());
    if !seeded {
        return vec![format!(
            "{SETTING_PLATFORM_VALUES} is written through the settings API; a package only seeds tier values (\"apply\": \"seed\")"
        )];
    }
    let mut problems = Vec::new();
    for (i, record) in records.iter().enumerate() {
        let key = record.get("key").and_then(Value::as_str).unwrap_or("?");
        if record.get("scope").and_then(Value::as_str) != Some("tier") {
            problems.push(format!(
                "{SETTING_PLATFORM_VALUES} {key} (record {i}): a seeded value has scope tier"
            ));
        }
        if record.get("tier").and_then(Value::as_str).is_none_or(str::is_empty) {
            problems.push(format!(
                "{SETTING_PLATFORM_VALUES} {key} (record {i}): tier names a tier code"
            ));
        }
        if !record.contains_key("value") {
            problems.push(format!(
                "{SETTING_PLATFORM_VALUES} {key} (record {i}): value is required"
            ));
        }
        let unknown: Vec<&String> = record
            .keys()
            .filter(|k| !matches!(k.as_str(), "scope" | "tier" | "key" | "value"))
            .collect();
        if !unknown.is_empty() {
            problems.push(format!(
                "{SETTING_PLATFORM_VALUES} {key} (record {i}): unknown fields {unknown:?}"
            ));
        }
    }
    problems
}
