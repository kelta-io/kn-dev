//! The package checks that need the validator or the database (spec p1/03 → Package checks).
//! Checks 1 to 6 and 9 run when the registry is built (`core_model`); this module adds:
//!
//! - check 7: every `default` passes its own field's validation, and so does every record of a
//!   record file and of a platform file (the build test and `migrate`);
//! - check 8: at migrate only, every table exists in `public` and every field's column exists
//!   with its storage type's column type.
//!
//! Both report every problem, one line each. [`platform_package_problems`] runs checks 9 and 7 on a
//! system module's package (spec p1/04 Q5), which carries platform content only.

use std::collections::BTreeMap;

use core_model::{Collection, Package, SystemCollectionRegistry};
use kn_db::PlatformTx;
use serde_json::{Map, Value};

use crate::error::FieldError;
use crate::validate::check_value;

/// Coerces, then checks `value` as `field` (no unique or reference check: a package record's
/// reference values are natural keys the registry checks, and unique is checked by natural key).
fn value_problems(collection: &Collection, field_name: &str, value: &Value) -> Vec<FieldError> {
    let Some(field) = collection.field(field_name) else {
        return Vec::new();
    };
    let coerced = field.storage().coerce(&field.config(), value.clone());
    let mut errors = Vec::new();
    check_value(field, &coerced, &mut errors);
    errors
}

/// Check 7 for one record: the record with its defaults, every field checked.
fn record_problems(collection: &Collection, record: &Map<String, Value>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    for field in collection.fields.iter().filter(|f| !f.audit) {
        if field.column == "tenant_id" && field.target().is_some() {
            // The declared tenant column is the transaction's tenant, never a package value.
            continue;
        }
        let value = record
            .get(field.name())
            .or(field.spec.default.as_ref())
            .unwrap_or(&Value::Null);
        if field.target().is_some() && !value.is_null() {
            // A reference value is a natural key, which the registry checks (spec p1/06 X1);
            // only its required check runs here, on the id the loader resolves it to.
            continue;
        }
        errors.extend(value_problems(collection, field.name(), value));
    }
    errors
}

fn describe(error: &FieldError) -> String {
    match &error.field {
        Some(field) => format!("{field}: {}", error.message),
        None => error.message.clone(),
    }
}

/// Check 7 over the whole package and its platform files.
pub fn package_problems(registry: &SystemCollectionRegistry) -> Vec<String> {
    let mut problems = Vec::new();
    let resources = registry.platform_resources().map(|(_, c)| c);
    for collection in registry.collections().iter().chain(resources) {
        for field in &collection.fields {
            if let Some(default) = &field.spec.default {
                for error in value_problems(collection, field.name(), default) {
                    problems.push(format!(
                        "collection {}: field {}: the default {default} fails its own validation: {}",
                        collection.name(),
                        field.name(),
                        error.message
                    ));
                }
            }
        }
    }
    let package = registry.package();
    for file in &package.records {
        let Some(collection) = registry.get(&file.collection) else {
            continue;
        };
        for (i, record) in file.records.iter().enumerate() {
            for error in record_problems(collection, record) {
                problems.push(format!(
                    "records/{}.json record {i}: {}",
                    file.collection,
                    describe(&error)
                ));
            }
        }
    }
    platform_record_problems(registry, package, &mut problems);
    problems
}

/// Check 7 of `package`'s platform files: every record passes its resource's field validation.
fn platform_record_problems(registry: &SystemCollectionRegistry, package: &Package, problems: &mut Vec<String>) {
    for file in &package.platform {
        let Some((_, collection)) = registry.platform_resource(&file.resource) else {
            continue;
        };
        for (i, record) in file.records.iter().enumerate() {
            for error in record_problems(collection, record) {
                problems.push(format!(
                    "platform/{}.json record {i}: {}",
                    file.resource,
                    describe(&error)
                ));
            }
        }
    }
}

/// Every problem of a system module's package (spec p1/04 Q5) before `migrate` applies it
/// against `registry`'s declared platform resources: it carries platform content only (no
/// collection, no record file), its key is not `core`, and checks 9 and 7 pass on its platform
/// files ([`SystemCollectionRegistry::platform_problems`]).
pub fn platform_package_problems(registry: &SystemCollectionRegistry, package: &Package) -> Vec<String> {
    let mut problems = Vec::new();
    if package.key() == core_model::package::CORE {
        problems.push("package.json: the id core is the core package's".to_owned());
    }
    if !package.collections.is_empty() || !package.records.is_empty() {
        problems
            .push("a system module's package carries platform content only (no collections/, no records/)".to_owned());
    }
    problems.extend(registry.platform_problems(package));
    platform_record_problems(registry, package, &mut problems);
    problems
}

/// Check 8: the tables and columns of every collection and platform resource, as the database
/// has them. A missing table is one line; a missing or mistyped column is one line each.
pub async fn schema_problems(
    tx: &mut PlatformTx<'_>,
    registry: &SystemCollectionRegistry,
) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod) \
         FROM pg_attribute a \
         JOIN pg_class c ON c.oid = a.attrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND a.attnum > 0 AND NOT a.attisdropped",
    )
    .fetch_all(tx.conn())
    .await?;
    let mut tables: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (table, column, column_type) in rows {
        tables.entry(table).or_default().insert(column, column_type);
    }
    let mut problems = Vec::new();
    let resources = registry.platform_resources().map(|(_, c)| c);
    for collection in registry.collections().iter().chain(resources) {
        let Some(columns) = tables.get(collection.table()) else {
            problems.push(format!(
                "collection {}: table {} does not exist in public",
                collection.name(),
                collection.table()
            ));
            continue;
        };
        for field in &collection.fields {
            let expected = field.column_type();
            match columns.get(&field.column) {
                None => problems.push(format!(
                    "collection {}: field {}: column {}.{} does not exist",
                    collection.name(),
                    field.name(),
                    collection.table(),
                    field.column
                )),
                Some(found) if *found != expected => problems.push(format!(
                    "collection {}: field {}: column {}.{} is {found}, the field type {} needs {expected}",
                    collection.name(),
                    field.name(),
                    collection.table(),
                    field.column,
                    field.entry.key
                )),
                Some(_) => {}
            }
        }
    }
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{package_with, registry_with};

    /// Check 7 on the core package: the build test (C10).
    #[test]
    fn core_package_passes_check_7() {
        let registry = registry_with(&[], Vec::new());
        assert_eq!(package_problems(&registry), Vec::<String>::new());
    }

    #[test]
    fn defaults_and_records_are_validated() {
        let bad = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget",
            "fields": [{"name": "name", "type": "STRING", "required": true},
                       {"name": "size", "type": "INTEGER", "default": 99, "validation": {"maxValue": 10}},
                       {"name": "colour", "type": "STRING", "default": "PINK", "enum": ["RED"]}]}"#;
        let records = r#"{"collection": "gadgets", "records": [{"name": "a"}, {"name": "b", "size": "x"}, {"name": "c", "size": 11}]}"#;
        let package = package_with(&[("collections/gadgets.json", bad), ("records/gadgets.json", records)]);
        let registry = match SystemCollectionRegistry::build(package, Vec::new(), &[], 1_000_000) {
            Ok(registry) => registry,
            Err(problems) => panic!("{problems:?}"),
        };
        insta::assert_snapshot!(package_problems(&registry).join("\n"));
    }
}
