//! The generic validator (R8–R16): one implementation for every collection, driven by the
//! resolved definition, the field's storage type and its entry's codec. Nothing switches on a
//! field-type key but the entitlements limits (kn-dev spec p4/13 C4).
//!
//! Per field, in this order: required → type (the storage type's form, then the entry's type
//! rules and `schema`, spec p2/05 C1) → the field's own rules (min/max value, min/max length,
//! pattern) → enum → unique → reference. A null value stops after the required check; a type error
//! stops the field. Every field's errors come back together, in field order. On update only the
//! fields in the body are checked. Values are coerced before (stage 6, R13).

use core_catalogs::StorageType;
use core_catalogs::storage::is_canonical_uuid;
use core_model::canonical::java_double;
use core_model::{Collection, Field};
use futures::future::BoxFuture;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::FieldError;
use crate::messages::render;

/// Create or update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every field is checked.
    Create,
    /// Only the fields in the body are checked.
    Update,
}

/// The two checks that need the database.
pub trait Lookups: Send {
    /// Whether another record of `collection` (not `except`) holds `value` in `field` (R15).
    fn unique_taken<'a>(
        &'a mut self,
        collection: &'a Collection,
        field: &'a Field,
        value: &'a Value,
        except: Option<Uuid>,
    ) -> BoxFuture<'a, Result<bool, sqlx::Error>>;

    /// Whether `target` has a record `id`: `None` when no collection `target` exists (R16).
    fn reference_exists<'a>(
        &'a mut self,
        target: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<bool>, sqlx::Error>>;
}

/// Validates `body` against `collection`. `except` is the updated record's id (R15).
pub async fn validate(
    collection: &Collection,
    body: &Map<String, Value>,
    mode: Mode,
    except: Option<Uuid>,
    lookups: &mut dyn Lookups,
) -> Result<Vec<FieldError>, sqlx::Error> {
    let mut errors = Vec::new();
    for field in &collection.fields {
        // Spec p2/21 Annex B: a protected value is judged in its map, never here.
        if field.spec.encrypted {
            continue;
        }
        let name = field.name();
        let present = body.contains_key(name);
        if field.entry.computed {
            if present {
                errors.push(FieldError::new(
                    name,
                    "computed",
                    "Computed formula attributes cannot be supplied",
                ));
            }
            continue;
        }
        if mode == Mode::Update && !present {
            continue;
        }
        // An absent attribute is missing; an explicit `null` is judged by `check_value`.
        let Some(value) = body.get(name) else {
            // Kn-dev spec p8/13 R8: a conditional field's `required` is stage 8a′'s.
            if field.required && field.applicable_when.is_none() {
                errors.push(FieldError::new(name, "nullable", render("nullable", &[])));
            }
            continue;
        };
        if !check_value(field, value, &mut errors) {
            continue;
        }
        if field.spec.unique && lookups.unique_taken(collection, field, value, except).await? {
            errors.push(FieldError::new(name, "unique", render("unique", &[])));
        }
        if let Some(target) = field.target() {
            check_reference(collection, field, target, value, lookups, &mut errors).await?;
        }
    }
    Ok(errors)
}

/// The checks that need no database: required, type, rules, enum. `false` when the field
/// stops here (null or a type error), so unique and reference are skipped.
pub fn check_value(field: &Field, value: &Value, errors: &mut Vec<FieldError>) -> bool {
    let name = field.name();
    if field.entry.computed {
        if !value.is_null() {
            errors.push(FieldError::new(
                name,
                "computed",
                "Computed formula attributes cannot be supplied",
            ));
        }
        return false;
    }
    if value.is_null() {
        if field.required && field.applicable_when.is_none() && !null_is_judged_by_schema(field) {
            errors.push(FieldError::new(name, "nullable", render("nullable", &[])));
        }
        return false;
    }
    if !field.storage().accepts(&field.config(), value) || !meets_type_rules(field, value) {
        errors.push(FieldError::new(
            name,
            "type",
            render("type", &[("type", &field.entry.key)]),
        ));
        return false;
    }
    // Kn-dev spec p10/03 R6, R7: the currency, the exponent and the bounds.
    if field.storage() == StorageType::Money && !crate::money::check(field, value, errors) {
        return false;
    }
    // Kn-dev spec ops/ui-portability R27: the entry's codec judges the form, at its pointer.
    if let Some(codec) = field.entry.codec
        && let Err(refusal) = codec.check(value)
    {
        errors.push(FieldError::new(
            &format!("{name}{}", refusal.path),
            "type",
            render("type", &[("type", &field.entry.key)]),
        ));
        return false;
    }
    // Kn-dev spec p4/13 C4: the limits the type's schema subset cannot carry.
    if field.entry.key == crate::entitlements::FIELD_TYPE {
        let problems = crate::entitlements::problems(value);
        if !problems.is_empty() {
            errors.extend(
                problems
                    .into_iter()
                    .map(|(code, message)| FieldError::new(name, code, message)),
            );
            return false;
        }
    }
    let rules = &field.rules;
    if let Some(n) = number_of(field, value) {
        if let Some(min) = rules.min_value.filter(|min| n < *min) {
            errors.push(FieldError::new(
                name,
                "minValue",
                render("minValue", &[("n", &java_double(min))]),
            ));
        }
        if let Some(max) = rules.max_value.filter(|max| n > *max) {
            errors.push(FieldError::new(
                name,
                "maxValue",
                render("maxValue", &[("n", &java_double(max))]),
            ));
        }
    }
    if let Value::String(s) = value
        && field.storage() != StorageType::Decimal
    {
        // Java's String.length(): UTF-16 code units.
        let length = s.encode_utf16().count();
        if let Some(min) = rules.min_length.filter(|min| length < *min as usize) {
            errors.push(FieldError::new(
                name,
                "minLength",
                render("minLength", &[("n", &min.to_string())]),
            ));
        }
        if let Some(max) = rules.max_length.filter(|max| length > *max as usize) {
            errors.push(FieldError::new(
                name,
                "maxLength",
                render("maxLength", &[("n", &max.to_string())]),
            ));
        }
        if let Some(pattern) = &field.pattern
            && !pattern.matches(s)
        {
            errors.push(FieldError::new(name, "pattern", render("pattern", &[])));
        }
    }
    if let Some(allowed) = field.spec.enum_values.as_ref().filter(|a| !a.is_empty()) {
        let text = match value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if !allowed.contains(&text) {
            errors.push(FieldError::new(
                name,
                "enum",
                render("enum", &[("values", &allowed.join(", "))]),
            ));
        }
    }
    true
}

/// Whether an explicit `null` of `field` is a value its schema judges, not a missing one: a
/// `JSON` field with `schemaFrom` takes its schema from a referenced row, which the owning
/// validator hook reads and applies to the value (`null` included). The store keeps such a
/// `null` as JSON `null`, never SQL `NULL`.
pub fn null_is_judged_by_schema(field: &Field) -> bool {
    field.storage() == StorageType::Json && field.spec.schema_from.is_some()
}

/// A value as a number for the min and max rules: a JSON number, or a `decimal` kept as its exact
/// text because a double cannot hold it (spec p2/05 D9).
fn number_of(field: &Field, value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if field.storage() == StorageType::Decimal => s.parse().ok(),
        _ => None,
    }
}

/// Whether `value` meets the entry's type rules and `schema` (spec p2/05 C1, D16): every value of
/// the type does, whatever the field's own rules say.
fn meets_type_rules(field: &Field, value: &Value) -> bool {
    let rules = &field.type_rules;
    if let Some(n) = number_of(field, value)
        && (rules.min_value.is_some_and(|min| n < min) || rules.max_value.is_some_and(|max| n > max))
    {
        return false;
    }
    if let Value::String(s) = value
        && field.storage() != StorageType::Decimal
    {
        let length = s.encode_utf16().count();
        if rules.min_length.is_some_and(|min| length < min as usize)
            || rules.max_length.is_some_and(|max| length > max as usize)
            || field.type_pattern.as_ref().is_some_and(|p| !p.matches(s))
        {
            return false;
        }
    }
    field
        .type_schema
        .as_ref()
        .is_none_or(|schema| core_catalogs::json_schema::validate(schema, value, field.backtrack_limit()).is_empty())
}

/// The same R16 error for a missing reference or a target outside the writer's edit scope
/// (spec p2/25 C24). Writes decode ids to their stored form, so echo the caller's wire id.
pub fn missing_reference_error(collection: &Collection, field: &str, target: &str, value: &str) -> FieldError {
    let value = collection.prefixes.wire(target, value);
    let mut meta = Map::new();
    meta.insert("field".into(), Value::from(field));
    meta.insert("value".into(), Value::from(value.as_str()));
    meta.insert("targetCollection".into(), Value::from(target));
    FieldError::new(
        field,
        "reference",
        render(
            "reference",
            &[("value", &value), ("collection", target), ("field", field)],
        ),
    )
    .with_meta(meta)
}

async fn check_reference(
    collection: &Collection,
    field: &Field,
    target: &str,
    value: &Value,
    lookups: &mut dyn Lookups,
    errors: &mut Vec<FieldError>,
) -> Result<(), sqlx::Error> {
    let name = field.name();
    let text = match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let missing_target = || {
        let mut meta = Map::new();
        meta.insert("field".into(), Value::from(name));
        meta.insert("targetCollection".into(), Value::from(target));
        FieldError::new(
            name,
            "reference",
            render("referenceTargetMissing", &[("collection", target)]),
        )
        .with_meta(meta)
    };
    let missing_record = || missing_reference_error(collection, name, target, &text);
    // A string that is not a canonical UUID names no record (R16).
    let id = match value {
        Value::String(s) if is_canonical_uuid(s) => Uuid::parse_str(s).ok(),
        _ => None,
    };
    match id {
        None => match lookups.reference_exists(target, Uuid::nil()).await? {
            None => errors.push(missing_target()),
            Some(_) => errors.push(missing_record()),
        },
        Some(id) => match lookups.reference_exists(target, id).await? {
            None => errors.push(missing_target()),
            Some(false) => errors.push(missing_record()),
            Some(true) => {}
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests;
