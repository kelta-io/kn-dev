//! The rules of `field-types` rows (spec p2/05 → Tenant field types contract), bound by
//! [`crate::definitions::bind`]. Platform writes (the package loader) pass; an API caller:
//!
//! - **validator** (stage 8): a core or module row (one with a provenance row) is read-only
//!   (`403`, item 1); a created key starts with `CUSTOM_` (item 2); a tenant row holds only what a
//!   tenant entry may (item 3), passes the catalog's entry checks, and keeps its storage
//!   attributes (item 4).
//! - **delete guard**: a core or module row is read-only (item 1). A type that any field has
//!   answers `409` `IN_USE` from the reference guard (item 6, spec p2/08 G2): `fields.fieldType`
//!   names it by key.

use std::sync::Arc;

use core_catalogs::{FieldTypeEntry, StorageType};
use core_model::Collection;
use core_model::kernel::FIELD_TYPES;
use core_storage::definition::TENANT_TYPE_PREFIX;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::definitions::{invalid, text, uuid};
use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx, on_conn};

/// The hook name in the binding snapshot.
pub const NAME: &str = "tenant-field-types";

/// `409` `IN_USE` (spec p2/05 D8): a delete of something a definition still names.
pub const IN_USE: &str = "IN_USE";

/// The longest key (the kernel field's `maxLength`).
const MAX_KEY: usize = 50;

/// The attributes a tenant entry may not set (item 3).
const NOT_ON_TENANT: [&str; 3] = ["relationship", "aliases", "masking"];

/// The storage types a tenant entry may not have (item 3).
const SERVER_ONLY_STORAGE: [StorageType; 3] = [StorageType::Reference, StorageType::Bytes, StorageType::Vector];

/// Defined by their keys, columns and indexes: fixed after create (item 4).
const STORAGE_ATTRIBUTES: [&str; 7] = [
    "computed",
    "key",
    "storageType",
    "storageConfig",
    "companions",
    "unique",
    "codec",
];

/// The `field-types` rules.
#[derive(Clone, Copy, Debug, Default)]
pub struct FieldTypeRules;

impl FieldTypeRules {
    /// Binds the validator to `field-types`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder.validator(FIELD_TYPES, NAME, Arc::new(Self))
    }

    /// Binds the delete guard to `field-types`. Bind it before the reference guards
    /// ([`crate::guards::references::ReferenceGuard::bind_delete_guards`]): a packaged entry is
    /// read-only, so its delete answers `403` even while a field uses it, never `409 IN_USE`
    /// (spec p2/05).
    pub fn bind_delete_guard(builder: HooksBuilder) -> HooksBuilder {
        builder.delete_guard(FIELD_TYPES, NAME, Arc::new(Self))
    }
}

/// `^CUSTOM_[A-Z0-9_]+$`, at most 50 characters (item 2).
fn is_tenant_key(key: &str) -> bool {
    key.len() <= MAX_KEY
        && key.strip_prefix(TENANT_TYPE_PREFIX).is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// The package that owns row `id`, if one does: `core`, or a module's key.
async fn owner(tx: &mut Tx<'_, '_>, id: Uuid) -> Result<Option<String>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let query = sqlx::query_scalar::<_, String>(
        "SELECT package_key FROM package_resource WHERE tenant_id = $1 AND resource_type = $2 AND resource_id = $3 \
         ORDER BY package_key LIMIT 1",
    )
    .bind(tenant.as_uuid())
    .bind(FIELD_TYPES)
    .bind(id);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?)
}

/// Item 1's refusal of a packaged row.
fn read_only(key: &str, package: &str) -> WriteError {
    let from = if package == "core" {
        "core".to_owned()
    } else {
        format!("module '{}'", package.strip_prefix("module:").unwrap_or(package))
    };
    WriteError::Forbidden(format!("Field type '{key}' comes from {from} and cannot be changed"))
}

/// The value of attribute `name`, `Null` when absent.
fn value<'r>(record: &'r Record, name: &str) -> &'r Value {
    record.get(name).unwrap_or(&Value::Null)
}

/// The problems of a tenant row (items 2–4). `before` on update.
fn tenant_row_errors(before: Option<&Record>, after: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let key = text(after, "key").unwrap_or_default();
    if before.is_none() && !is_tenant_key(key) {
        errors.push(invalid("key", "A tenant field type's key starts with CUSTOM_"));
    }
    if after.get("computed").and_then(Value::as_bool) == Some(true) {
        errors.push(invalid("computed", "Computed field types are supplied by the platform"));
    }
    for attribute in NOT_ON_TENANT {
        if !value(after, attribute).is_null() {
            errors.push(invalid(
                attribute,
                format!("'{attribute}' cannot be set on a tenant field type"),
            ));
        }
    }
    if let Some(storage) = text(after, "storageType")
        && SERVER_ONLY_STORAGE.iter().any(|s| s.as_str() == storage)
    {
        errors.push(invalid(
            "storageType",
            "'storageType' cannot be set on a tenant field type",
        ));
    }
    if let Some(before) = before {
        for attribute in STORAGE_ATTRIBUTES {
            if value(before, attribute) != value(after, attribute) {
                errors.push(FieldError::new(
                    attribute,
                    "immutable",
                    format!("Field type {attribute} cannot be changed after creation"),
                ));
            }
        }
    }
    if !errors.is_empty() {
        return errors;
    }
    // The catalog's own entry checks (spec p2/05 → Catalog entry contract).
    let entry: Map<String, Value> = after
        .iter()
        .filter(|(k, v)| !v.is_null() && ENTRY_ATTRIBUTES.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    match serde_json::from_value::<FieldTypeEntry>(Value::Object(entry)) {
        Err(e) => errors.push(invalid("_record", format!("Not a field type: {e}"))),
        Ok(entry) => {
            for problem in entry.problems() {
                let attribute = ENTRY_ATTRIBUTES
                    .iter()
                    .find(|a| problem.starts_with(&format!("{a}:")))
                    .or_else(|| problem.starts_with("companion ").then_some(&"companions"))
                    .or_else(|| problem.starts_with("schema").then_some(&"schema"))
                    .copied()
                    .unwrap_or("schema");
                errors.push(invalid(attribute, problem));
            }
        }
    }
    errors
}

/// The attributes of a `field-types` row that are entry attributes (not the audit fields).
const ENTRY_ATTRIBUTES: [&str; 19] = [
    "key",
    "platformDerived",
    "displayName",
    "description",
    "computed",
    "storageType",
    "storageConfig",
    "validation",
    "companions",
    "unique",
    "schema",
    "codec",
    "aliases",
    "relationship",
    "renderer",
    "formatter",
    "masking",
    "search",
    "active",
];

impl ValidatorHook for FieldTypeRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if !context.actor.is_api_caller() {
                return Ok(Vec::new());
            }
            if let Some(before) = before
                && let Some(id) = uuid(before, "id")
                && let Some(package) = owner(tx, id).await?
            {
                return Err(read_only(text(before, "key").unwrap_or_default(), &package));
            }
            Ok(tenant_row_errors(before, after))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row, and the refusal of a packaged row echoes its key. The
        // owning package comes from provenance, no field of a collection.
        StoredRead::each(&Trigger::AnyUpdate, FIELD_TYPES, &ENTRY_ATTRIBUTES)
    }
}

impl DeleteGuard for FieldTypeRules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !context.actor.is_api_caller() {
                return Ok(());
            }
            let key = text(record, "key").unwrap_or_default().to_owned();
            if let Some(id) = uuid(record, "id")
                && let Some(package) = owner(tx, id).await?
            {
                return Err(read_only(&key, &package));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The refusal of a packaged row echoes its key.
        vec![StoredRead::new(Trigger::Delete, FIELD_TYPES, "key")]
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn tenant_keys_start_with_custom() {
        assert!(is_tenant_key("CUSTOM_RATING"));
        assert!(is_tenant_key("CUSTOM_A1_B"));
        for key in [
            "CUSTOM_",
            "RATING",
            "custom_rating",
            "CUSTOM_rating",
            &format!("CUSTOM_{}", "A".repeat(44)),
        ] {
            assert!(!is_tenant_key(key), "{key}");
        }
    }

    fn row(value: Value) -> Record {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn tenant_rows_are_checked() {
        let ok = row(
            json!({"key": "CUSTOM_KG", "displayName": "Weight", "storageType": "decimal",
            "storageConfig": {"precision": 10, "scale": 3}, "active": true}),
        );
        assert!(tenant_row_errors(None, &ok).is_empty());
        let bad = row(json!({"key": "KG", "displayName": "Weight", "storageType": "vector", "aliases": ["kg"]}));
        let fields: Vec<String> = tenant_row_errors(None, &bad)
            .iter()
            .map(|e| e.field.clone().unwrap_or_default())
            .collect();
        assert_eq!(fields, ["key", "aliases", "storageType"]);
        let mut changed = ok.clone();
        changed.insert("storageConfig".into(), json!({"precision": 12, "scale": 3}));
        changed.insert("renderer".into(), json!("number"));
        let errors = tenant_row_errors(Some(&ok), &changed);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code.as_deref(), Some("immutable"));
        let wrong =
            row(json!({"key": "CUSTOM_X", "displayName": "X", "storageType": "string", "schema": {"type": "string"}}));
        assert_eq!(tenant_row_errors(None, &wrong)[0].field.as_deref(), Some("schema"));
    }
}
