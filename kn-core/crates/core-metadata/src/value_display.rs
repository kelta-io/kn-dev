//! A field's `display` (kn-dev spec p8/14 R16–R18, R21, R22): kn-protocol
//! `metadata/field-display.v1`, checked by the `fields` validator [`Rules`] and by a config plan
//! (`plan_checks::field_problems`) through the one judge [`problems`].
//!
//! - `format`: its kind fits the field's type (R18, [`format_kinds`]), and each member fits the
//!   kind (R16, [`value_format`]); else `400 formatMismatch` at the member's pointer.
//! - `valueIcon: "flag"`: only on a text, picklist or multi-picklist field (R21).
//! - `rules[i].when`: a BOOLEAN formula over the record in p8/13's language. One that does not
//!   compile, does not return BOOLEAN or reads an encrypted field (directly or through a formula
//!   field) is `400 FORMULA_INVALID` at `display/rules/<i>/when` (R22). A rule may read its own
//!   field: a display is not a stored value, so it takes part in no cycle.
//!
//! The icon members are `icons::IconCheck`'s (R4); the shape is the schema's. A write that leaves
//! the display, the field type and the formula as stored judges nothing.

use std::sync::Arc;

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry};
use core_formula::{Diagnostic, Limits, ValueType};
use core_model::spec::FormulaReturnType;
use core_model::{Collection, Field, SystemCollectionRegistry};
use core_storage::definition::{self, UserCollection};
use futures::{FutureExt as _, future::BoxFuture};
use kn_settings::Settings;
use serde_json::Value;

pub use core_views::value_format::{self, FORMAT_MISMATCH};

use crate::definitions::{tenant_tx, text, uuid};
use crate::error::{FieldError, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "value-display";
/// The attribute of a `fields` row.
pub const ATTRIBUTE: &str = "display";
/// The diagnostic of a rule that reads an encrypted field (R22).
pub const PROTECTED_FIELD: &str = "PROTECTED_FIELD";

/// The number kinds (R18: DOUBLE, a number formula, a rollup).
const NUMBER_KINDS: &[&str] = &["number", "integer", "percent", "currency", "unit", "duration", "bytes"];

/// The format kinds a field of type `entry` takes (R18), by its renderer: a tenant's own type
/// takes what its renderer draws. `formula_returns` is a formula field's `returnType`. Empty: the
/// type takes no format.
pub fn format_kinds(entry: &FieldTypeEntry, formula_returns: Option<&str>) -> &'static [&'static str] {
    match entry.formatter.as_deref().or(entry.renderer.as_deref()) {
        Some("integer") => &["integer", "number", "unit"],
        Some("number") => NUMBER_KINDS,
        Some("money") => &["currency", "number"],
        Some("percent") => &["percent", "number"],
        Some("date") => &["date"],
        Some("datetime") => &["datetime", "date"],
        Some("formula") if formula_returns == Some("NUMBER") => NUMBER_KINDS,
        _ => &[],
    }
}

/// Whether a field of type `entry` takes `valueIcon: "flag"` (R21): its value is text or a
/// picklist value.
pub fn takes_flag(entry: &FieldTypeEntry) -> bool {
    matches!(entry.renderer.as_deref(), Some("text" | "picklist" | "multi_picklist"))
}

/// `formatMismatch` at `field` (relative to `/data/attributes/`).
pub fn mismatch(field: &str, detail: &str) -> FieldError {
    FieldError::new(field, FORMAT_MISMATCH, detail)
}

/// R16's problems of the value format `format` stored at `at` (`display/format`,
/// `columnDisplay/amount/format`), each at its member's pointer.
pub fn format_problems(at: &str, format: &Value) -> Vec<FieldError> {
    value_format::problems(format)
        .into_iter()
        .map(|problem| mismatch(&format!("{at}{}", problem.pointer), problem.detail))
        .collect()
}

/// R16 and R18 for the format `format` at `at` of a field of type `entry`: the kind first (a kind
/// the type refuses says nothing of the members), then the members.
pub fn typed_format_problems(
    at: &str,
    format: &Value,
    entry: &FieldTypeEntry,
    formula_returns: Option<&str>,
) -> Vec<FieldError> {
    let Some(kind) = format.get("kind").and_then(Value::as_str) else {
        return Vec::new();
    };
    if !format_kinds(entry, formula_returns).contains(&kind) {
        return vec![mismatch(
            &format!("{at}/kind"),
            "The field's type does not take this format",
        )];
    }
    format_problems(at, format)
}

fn diagnostic(code: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        message: message.to_owned(),
        position: None,
    }
}

/// The diagnostic of one rule's `when` against `collection`'s formulas, or `None` when it checks.
pub fn rule_diagnostic(
    collection: &Collection,
    formulas: &CollectionFormulas,
    when: &str,
    limits: Limits,
) -> Option<Diagnostic> {
    let program = match formulas.compile_expression(when, limits) {
        Ok(program) => program,
        Err(found) => return Some(found),
    };
    if !matches!(program.inferred_type(), ValueType::Boolean | ValueType::Null) {
        return Some(diagnostic("RETURN_TYPE", "A display rule's result must be a boolean"));
    }
    formulas
        .closure(&program)
        .iter()
        .any(|name| collection.field(name).is_some_and(|f| f.spec.encrypted))
        .then(|| diagnostic(PROTECTED_FIELD, "A display rule cannot read a protected field"))
}

/// R16 and R18 for the format `format` at `at` shown for `field` (a list view column's).
pub fn field_format_problems(at: &str, format: &Value, field: &Field) -> Vec<FieldError> {
    let returns = field.spec.formula.as_ref().map(|formula| match formula.return_type {
        FormulaReturnType::Number => "NUMBER",
        FormulaReturnType::Text => "TEXT",
        FormulaReturnType::Boolean => "BOOLEAN",
        FormulaReturnType::Money => "MONEY",
    });
    typed_format_problems(at, format, &field.entry, returns)
}

/// R22's problems of `rules` (a display's list, at `at`: `display`, `columnDisplay/amount`)
/// against the prospective `collection`.
pub fn rule_problems(at: &str, collection: &Collection, rules: &Value, limits: Limits) -> Vec<FieldError> {
    let Some(rules) = rules.as_array().filter(|rules| !rules.is_empty()) else {
        return Vec::new();
    };
    let Ok(formulas) = CollectionFormulas::compile(collection, crate::rules::stored_limits()) else {
        // The formula validator reports a formula field that does not compile.
        return Vec::new();
    };
    rules
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            let when = rule.get("when").and_then(Value::as_str)?;
            let found = rule_diagnostic(collection, &formulas, when, limits)?;
            Some(crate::rules::invalid(
                &format!("{at}/rules/{index}/when"),
                "The display rule's formula is invalid",
                &[found],
            ))
        })
        .collect()
}

/// What [`problems`] reads: the save's hook from its transaction, a plan from its end state.
pub(crate) struct Judged<'a> {
    /// The field's collection before the write (stored, or the plan's end state); `None` when it
    /// is not a user collection.
    pub user: Option<&'a UserCollection>,
    /// The tenant's field types.
    pub catalog: &'a FieldTypeCatalog,
    /// The system collections.
    pub registry: &'a SystemCollectionRegistry,
    /// The formula limits.
    pub limits: Limits,
    /// The stored row on an update.
    pub before: Option<&'a Record>,
    /// The merged row.
    pub after: &'a Record,
}

/// Whether the write changes what a display is judged on.
fn touches(before: Option<&Record>, after: &Record) -> bool {
    let Some(before) = before else { return true };
    [ATTRIBUTE, "fieldType", "formula"]
        .iter()
        .any(|key| before.get(*key) != after.get(*key))
}

/// R16–R18, R21 and R22 for one `fields` write.
pub(crate) fn problems(judged: &Judged<'_>) -> Result<Vec<FieldError>, WriteError> {
    let after = judged.after;
    let Some(display) = after.get(ATTRIBUTE).filter(|d| d.is_object()) else {
        return Ok(Vec::new());
    };
    if !touches(judged.before, after) {
        return Ok(Vec::new());
    }
    // An unknown type is the field's own rules' to refuse.
    let Some(entry) = text(after, "fieldType").and_then(|key| judged.catalog.get(key)) else {
        return Ok(Vec::new());
    };
    let returns = after
        .get("formula")
        .and_then(|formula| formula.get("returnType"))
        .and_then(Value::as_str);
    let mut errors = Vec::new();
    if let Some(format) = display.get("format").filter(|f| f.is_object()) {
        errors.extend(typed_format_problems(
            &format!("{ATTRIBUTE}/format"),
            format,
            entry,
            returns,
        ));
    }
    if display.get("valueIcon").is_some_and(|v| !v.is_null()) && !takes_flag(entry) {
        errors.push(mismatch(
            &format!("{ATTRIBUTE}/valueIcon"),
            "Only a text or picklist field takes a flag",
        ));
    }
    if let (Some(rules), Some(user)) = (display.get("rules"), judged.user) {
        let mut prospective = prospective(user, after)?;
        prospective.field_types = judged.catalog.entries().cloned().collect();
        // A definition that does not resolve is the field's own rules' to refuse.
        if let Ok(collection) = prospective.resolve(judged.registry) {
            errors.extend(rule_problems(ATTRIBUTE, &collection, rules, judged.limits));
        }
    }
    Ok(errors)
}

/// `user` with `after` in place of its stored row.
fn prospective(user: &UserCollection, after: &Record) -> Result<UserCollection, WriteError> {
    let mut user = user.clone();
    let formula = after
        .get("formula")
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    let field = crate::formulas::rules_prospective(after, formula)?;
    user.fields.retain(|old| old.id != field.id);
    user.fields.push(field);
    Ok(user)
}

/// The save hook of `fields` (R16–R18, R21, R22).
struct Rules {
    settings: Settings,
}

/// Binds the `fields` validator.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    builder.validator(
        "fields",
        NAME,
        Arc::new(Rules {
            settings: settings.clone(),
        }),
    )
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if !after.get(ATTRIBUTE).is_some_and(Value::is_object) || !touches(before, after) {
                return Ok(Vec::new());
            }
            let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
            let user = match uuid(after, "collectionId").filter(|_| matches!(tx, Tx::Tenant(_))) {
                Some(parent) => definition::load_one(tenant_tx(tx)?, parent).await?,
                None => None,
            };
            let limits = FormulaOptions::resolve(&self.settings, tx.tenant()).await?.limits;
            problems(&Judged {
                user: user.as_ref(),
                catalog: &catalog,
                registry: context.registry,
                limits,
                before,
                after,
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A save reads the field's type and compiles its rules against the collection's definition.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    "fields",
                    &[
                        "name",
                        "columnName",
                        "fieldType",
                        "active",
                        "formula",
                        "referenceTarget",
                        "encrypted",
                        ATTRIBUTE,
                    ],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    "field-types",
                    &["key", "computed", "storageType", "renderer", "formatter", "companions"],
                ));
                reads
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
