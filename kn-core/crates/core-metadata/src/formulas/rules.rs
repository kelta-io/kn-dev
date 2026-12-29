//! Prospective formula validation runs under the definition pipeline's existing tenant DDL
//! lock, before any metadata/history/outbox write; failed source changes roll back atomically.
use super::{CollectionFormulas, FormulaOptions};
use crate::definitions::{flag, tenant_tx, text, uuid};
use crate::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};
use crate::{FieldError, WriteError};
use core_formula::Diagnostic;
use core_model::{Collection, FormulaSpec};
use core_storage::definition::{self, FieldAttributes, UserField};
use futures::{FutureExt as _, future::BoxFuture};
use kn_settings::Settings;
use serde_json::{Value, json};
use std::sync::Arc;

const NAME: &str = "formulas";
/// Install after the ordinary field rules and before generic reference guards.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let rules = Arc::new(Rules(settings.clone()));
    builder
        .normalize("fields", NAME, rules.clone())
        .validator("fields", NAME, rules)
}
struct Rules(Settings);

fn invalid(diagnostics: Vec<Diagnostic>) -> FieldError {
    FieldError::new("formula", "FORMULA_INVALID", "Formula definition is invalid").with_meta(
        serde_json::Map::from_iter([("diagnostics".to_owned(), json!(diagnostics))]),
    )
}
fn structural(message: impl Into<String>) -> FieldError {
    invalid(vec![Diagnostic {
        code: "TYPE".to_owned(),
        message: message.into(),
        position: None,
    }])
}
fn formula(record: &Record) -> Result<Option<FormulaSpec>, Box<FieldError>> {
    record
        .get("formula")
        .filter(|value| !value.is_null())
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|_| Box::new(structural("Formula requires only an expression and a valid returnType")))
        .and_then(|formula: Option<FormulaSpec>| {
            if let Some(formula) = &formula {
                let diagnostic = if formula.expression.trim().is_empty() {
                    Some(("SYNTAX", "Formula expression must be nonblank"))
                } else if formula.expression.len() > 1_048_576 {
                    Some(("LIMIT", "Formula expression exceeds the engine hard byte limit"))
                } else {
                    None
                };
                if let Some((code, message)) = diagnostic {
                    return Err(Box::new(invalid(vec![Diagnostic {
                        code: code.to_owned(),
                        message: message.to_owned(),
                        position: None,
                    }])));
                }
            }
            Ok(formula)
        })
}

pub(crate) fn prospective(record: &Record, formula: Option<FormulaSpec>) -> Result<UserField, WriteError> {
    let string = |key| text(record, key).map(str::to_owned);
    Ok(UserField {
        // Creates receive their persisted identity after validation; this private placeholder
        // exists only in the prospective definition and is never stored or returned.
        id: uuid(record, "id").unwrap_or_else(uuid::Uuid::nil),
        name: string("name").unwrap_or_default(),
        column: string("columnName").unwrap_or_default(),
        type_key: string("fieldType").unwrap_or_default(),
        unique: flag(record, "uniqueConstraint"),
        active: record.get("active").and_then(Value::as_bool) != Some(false),
        required: flag(record, "required"),
        order: record
            .get("fieldOrder")
            .and_then(Value::as_i64)
            .and_then(|value| i32::try_from(value).ok()),
        reference_target: string("referenceTarget"),
        attributes: FieldAttributes {
            display_name: string("displayName"),
            description: string("description"),
            default: record.get("defaultValue").filter(|value| !value.is_null()).cloned(),
            constraints: record.get("constraints").and_then(Value::as_object).cloned(),
            picklist: record.get("picklist").filter(|value| !value.is_null()).cloned(),
            formula,
            rollup: crate::rollups::attribute(record),
            auto_number: crate::auto_number::attribute(record),
            type_config: record.get("fieldTypeConfig").and_then(Value::as_object).cloned(),
            immutable: flag(record, "immutable"),
            system_maintained: flag(record, "systemMaintained"),
            encrypted: flag(record, "encrypted"),
            classification: string("classification")
                .as_deref()
                .and_then(core_model::Classification::parse),
            searchable: flag(record, "searchable"),
            hierarchical: flag(record, "hierarchical"),
            applicable_when: string("applicableWhen").filter(|expression| !expression.trim().is_empty()),
            derive: crate::derive::attribute(record),
            money: crate::money::attribute(record).ok().flatten(),
            erasure_action: string("erasureAction")
                .as_deref()
                .and_then(core_model::ErasureAction::parse),
            erasure_replacement: string("erasureReplacement"),
            relationship_name: string("relationshipName"),
            inverse_name: string("inverseName"),
        },
    })
}
fn flag_active(record: &Record) -> bool {
    record.get("active").and_then(Value::as_bool) != Some(false)
}

impl NormalizeHook for Rules {
    fn normalize(
        &self,
        _context: HookContext<'_>,
        _before: Option<&Record>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        if body.contains_key("formula") {
            formula(body).map_err(|error| WriteError::field(*error))?;
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Parses the sent formula only.
        Vec::new()
    }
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
            let Some(parent) = uuid(after, "collectionId") else {
                return Ok(Vec::new());
            };
            let Some(user) = definition::load_one(tenant_tx(tx)?, parent).await? else {
                return Ok(preliminary(before, after).err().unwrap_or_default());
            };
            let stored_rules = definition::stored_rules(tenant_tx(tx)?, parent).await?;
            let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
            let options = FormulaOptions::resolve(&self.0, tx.tenant()).await?;
            let host = match tx.tenant() {
                Some(tenant) => context.pipeline.host_data(tenant).await,
                None => None,
            };
            // Kn-dev spec p8/40 R43: a path's targets are this transaction's definitions.
            let mut prospective = user.clone();
            if let Ok(field) = formula(after)
                .map_err(|_| ())
                .and_then(|f| self::prospective(after, f).map_err(|_| ()))
            {
                prospective.fields.retain(|old| old.id != field.id);
                prospective.fields.push(field);
            }
            prospective.field_types = catalog.entries().cloned().collect();
            prospective.rules.clone_from(&stored_rules);
            let host = crate::related::for_save(tx, context.registry, host, &prospective, &[]).await?;
            let readable = |collection: &str, field: &str| {
                context
                    .admissions
                    .is_none_or(|admissions| admissions.can_read_fields(collection, &[field]))
            };
            Ok(judge(&Judged {
                user,
                rules: &stored_rules,
                catalog: &catalog,
                registry: context.registry,
                limits: options.limits,
                before,
                after,
                host: host.as_ref(),
                readable: &readable,
            }))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Every write of a field compiles the collection's prospective definition: its fields and
        // their formulas, whose diagnostics reach the caller. An update does so from the merged row.
        // Stored rules are checked too, but the answer carries only `rules::broken`'s fixed
        // diagnostics, no rule text, so a field writer needs no READ on `validation-rules`.
        let mut reads: Vec<StoredRead> = [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    "fields",
                    &[
                        "name",
                        "columnName",
                        "fieldType",
                        "fieldTypeConfig",
                        "active",
                        "required",
                        "formula",
                        "referenceTarget",
                    ],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    "field-types",
                    &["key", "computed", "storageType", "companions"],
                ));
                reads.push(StoredRead::new(trigger.clone(), "collections", "name"));
                reads
            })
            .collect();
        reads.push(StoredRead::new(Trigger::AnyUpdate, "fields", "collectionId"));
        reads
    }
}

/// The checks of the written row alone: the formula parses and keeps its return type.
fn preliminary(before: Option<&Record>, after: &Record) -> Result<Option<FormulaSpec>, Vec<FieldError>> {
    let parsed = formula(after).map_err(|error| vec![*error])?;
    if let Some(old) = before.and_then(|record| formula(record).ok()).flatten()
        && parsed.as_ref().is_some_and(|new| new.return_type != old.return_type)
    {
        return Err(vec![FieldError::new(
            "formula",
            "FORMULA_RETURN_TYPE_IMMUTABLE",
            "Formula returnType cannot change after creation",
        )]);
    }
    Ok(parsed)
}

/// What [`judge`] reads: the collection as it stands before the write (stored for a save, the
/// plan's end state for a plan, kn-dev spec p8/17 R10), its rules, and the field types.
pub(crate) struct Judged<'a> {
    /// The collection; the written field, if it holds it, is replaced by `after`.
    pub user: core_storage::definition::UserCollection,
    /// The collection's validation rules (spec p2/26 C4).
    pub rules: &'a [core_model::ValidationRule],
    /// The tenant's field types.
    pub catalog: &'a core_catalogs::FieldTypeCatalog,
    /// The system collections.
    pub registry: &'a core_model::SystemCollectionRegistry,
    /// The formula limits.
    pub limits: core_formula::Limits,
    /// The stored row on update.
    pub before: Option<&'a Record>,
    /// The merged row.
    pub after: &'a Record,
    /// The reference data the tenant's formulas may read (kn-dev spec p10/05 R8, R11 c).
    pub host: Option<&'a crate::lookups::HostData>,
    /// Whether the author may read a field of a collection (kn-dev spec p8/40 R43): a path through
    /// one they may not reads as unknown.
    pub readable: &'a dyn Fn(&str, &str) -> bool,
}

/// Kn-dev spec p8/40 R43, R44, on a formula this write sets: what the author may not read, and
/// the depth of its paths. A formula the write leaves as it is keeps what it was admitted with.
fn draft_problem(judged: &Judged<'_>, user: &core_storage::definition::UserCollection) -> Option<Diagnostic> {
    let expression = judged.after.get("formula")?.get("expression")?.as_str()?;
    let before = judged
        .before
        .and_then(|b| b.get("formula")?.get("expression")?.as_str());
    if before == Some(expression) || !crate::related::reads_path(expression) {
        return None;
    }
    let host = judged.host?;
    let collection = user.resolve(judged.registry).ok()?;
    let paths = crate::related::Paths::of(
        &collection,
        Arc::new(CollectionFormulas::logical_schema(&collection)),
        host.related.as_ref().map(|related| related.over(&collection)),
    );
    paths.draft_problem(
        expression,
        host.related_limits.max_depth,
        judged.limits,
        judged.readable,
    )
}

/// R44 across the collection's formula fields, when this write sets a formula that reads a path.
fn too_many_paths(judged: &Judged<'_>, plan: &CollectionFormulas) -> Option<Diagnostic> {
    let after = judged.after.get("formula")?;
    if judged.before.and_then(|b| b.get("formula")) == Some(after)
        || !crate::related::reads_path(after.get("expression")?.as_str()?)
    {
        return None;
    }
    let max = judged.host?.related_limits.max_paths;
    (crate::related::count(plan.references()) > max).then(|| Diagnostic {
        code: crate::related::LIMIT.to_owned(),
        message: format!("The formula fields of one collection follow at most {max} relationship paths"),
        position: None,
    })
}

/// The formula check of one `fields` write (kn-dev spec p8/17 C3: the save's hook and the plan
/// share it): the formula parses, its return type is kept, and the collection's prospective
/// definition compiles and keeps every rule valid.
pub(crate) fn judge(judged: &Judged<'_>) -> Vec<FieldError> {
    let after = judged.after;
    let parsed = match preliminary(judged.before, after) {
        Ok(parsed) => parsed,
        Err(errors) => return errors,
    };
    let mut user = judged.user.clone();
    let assign_when = crate::auto_number::attribute(after).and_then(|spec| spec.assign_when);
    if parsed.is_none()
        && assign_when.is_none()
        && !user.fields.iter().any(|field| field.attributes.formula.is_some())
        && text(after, "fieldType") != Some("FORMULA")
        && judged.rules.is_empty()
    {
        return Vec::new();
    }
    let field = match prospective(after, parsed) {
        Ok(field) => field,
        Err(_) => return Vec::new(),
    };
    let check_inactive = field.attributes.formula.is_some() && !field.active;
    let edited = field.id;
    user.fields.retain(|old| old.id != field.id);
    user.fields.push(field);
    user.field_types = judged.catalog.entries().cloned().collect();
    let (registry, limits) = (judged.registry, judged.limits);
    if let Some(problem) = draft_problem(judged, &user) {
        return vec![invalid(vec![problem])];
    }
    // Validate the actual prospective active graph first: deactivating a computed
    // source must not leave an active dependant referring to an absent field.
    let checked = CollectionFormulas::compile_user_with(&user, registry, limits, judged.host).and_then(|plan| {
        // Spec p2/26 C4: the change must leave every rule of the collection valid.
        let diagnostics = crate::rules::broken(&plan, judged.rules, limits);
        if !diagnostics.is_empty() {
            return Ok(Err(diagnostics));
        }
        if check_inactive {
            // Also validate an inactive formula's submitted source without changing
            // the persisted active graph or making any other inactive source visible.
            if let Some(field) = user.fields.iter_mut().find(|field| field.id == edited) {
                field.active = true;
            }
            CollectionFormulas::compile_user_with(&user, registry, limits, judged.host).map(Ok)
        } else {
            Ok(Ok(plan))
        }
    });
    match checked {
        Ok(Ok(plan)) if too_many_paths(judged, &plan).is_some() => {
            vec![invalid(too_many_paths(judged, &plan).into_iter().collect())]
        }
        Ok(Ok(plan)) => assign_when
            .and_then(|expression| {
                // Kn-dev spec p10/04 R26: a BOOLEAN over the record; PRIORVALUE, LOOKUP and DECIDE
                // do not compile in the pure engine this runs on.
                crate::rules::compile(&plan, &expression, limits)
                    .err()
                    .map(|diagnostic| {
                        crate::rules::invalid(
                            "autoNumber/assignWhen",
                            "assignWhen is not a BOOLEAN formula over the collection",
                            &[diagnostic],
                        )
                    })
            })
            .into_iter()
            .collect(),
        Ok(Err(diagnostics)) => {
            let attribute = if flag_active(after) { "fieldType" } else { "active" };
            vec![crate::rules::invalid(
                attribute,
                "The change breaks a validation rule of the collection",
                &diagnostics,
            )]
        }
        Err(problems) => vec![invalid(
            problems.into_iter().map(|problem| problem.diagnostic).collect(),
        )],
    }
}
