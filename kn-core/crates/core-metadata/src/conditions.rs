//! Conditional fields (kn-dev spec p8/13): a field's `applicableWhen`, a BOOLEAN formula over its
//! record. While it is true the field applies (it is shown, and required if `required`); while it
//! is false or blank the field does not apply and must be empty.
//!
//! - The `fields` validator [`Rules`] compiles a condition at save as a validation rule's formula
//!   is compiled (R1), refuses one that reads an encrypted field or its own field (R2), conditions
//!   that form a cycle with formula sources (R3), and one on a system collection, a package
//!   field, a `systemMaintained` field or a computed field (R5). A change to another field must
//!   leave every condition of the collection valid.
//! - Write stage 8a′ ([`Stage`], bound to every collection after stage 8a) judges the record about
//!   to be stored: a field that does not apply must be empty (R7), a `required` field that applies
//!   must not be blank (R8). On an update it judges only the conditional fields the body touches,
//!   directly or through a field the condition reads (R9, Q2).
//!
//! A condition is part of its collection's definition: a `fields` write bumps the definition
//! version and emits `ConfigChanged`, so the registry changes only in its handler and a write on a
//! pod that has not caught up retries (R6). The compiled conditions are held by that version, as
//! validation rules are ([`crate::rules`]), so a write compiles nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use core_formula::{CompiledFormula, Diagnostic, Environment, Limits, ValueType};
use core_model::{Collection, Field};
use core_storage::definition::{self, UserCollection};
use futures::{FutureExt as _, future::BoxFuture};
use kn_db::TenantId;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{flag, tenant_tx, text, uuid};
use crate::error::{FieldError, VALIDATION_FAILED, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{Applicability, ApplicabilityHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::messages::render;
use crate::store::{Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "conditions";
/// The attribute of a `fields` row.
pub const ATTRIBUTE: &str = "applicableWhen";
/// `400`: a field that does not apply holds a value (R7).
pub const NOT_APPLICABLE: &str = "notApplicable";
/// R7's detail.
pub const NOT_APPLICABLE_DETAIL: &str = "Field does not apply to this record";
/// The diagnostic of a condition that reads its own field (R2).
pub const SELF_REFERENCE: &str = "SELF_REFERENCE";
/// The diagnostic of a condition that reads an encrypted field (R2).
pub const PROTECTED_FIELD: &str = "PROTECTED_FIELD";
/// The plans a process holds before it starts over (see [`crate::rules`]).
const MAX_PLANS: usize = 4096;

fn diagnostic(code: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        message: message.to_owned(),
        position: None,
    }
}

/// `expression` compiled against `formulas`'s schema as a boolean, or why it does not check.
fn compile(formulas: &CollectionFormulas, expression: &str, limits: Limits) -> Result<CompiledFormula, Diagnostic> {
    let program = formulas.compile_expression(expression, limits)?;
    if matches!(program.inferred_type(), ValueType::Boolean | ValueType::Null) {
        Ok(program)
    } else {
        Err(diagnostic("RETURN_TYPE", "A condition's result must be a boolean"))
    }
}

/// Whether `field` of `collection` may hold a condition at all (R5): a stored field of a user
/// collection that the platform does not write.
fn takes_condition(field: &Field) -> bool {
    !field.entry.computed && !field.spec.system_maintained && !field.audit && field.companion_of.is_none()
}

/// Every field the condition `program` of `field` reads, through formula sources; or the
/// diagnostic of R2.
fn checked_reads(
    collection: &Collection,
    formulas: &CollectionFormulas,
    field: &str,
    program: &CompiledFormula,
) -> Result<BTreeSet<String>, Diagnostic> {
    let reads = formulas.closure(program);
    if reads.contains(field) {
        return Err(diagnostic(SELF_REFERENCE, "A condition cannot read its own field"));
    }
    if reads
        .iter()
        .any(|name| collection.field(name).is_some_and(|f| f.spec.encrypted))
    {
        return Err(diagnostic(PROTECTED_FIELD, "A condition cannot read a protected field"));
    }
    Ok(reads)
}

/// The direct reads of each conditional field's condition and of each formula field: the edges
/// R3 looks for a cycle in. A condition that does not compile has no edges.
fn edges(collection: &Collection, formulas: &CollectionFormulas, limits: Limits) -> BTreeMap<String, Vec<String>> {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for field in &collection.fields {
        let name = field.name();
        if let Some(program) = formulas.get(name) {
            edges
                .entry(name.to_owned())
                .or_default()
                .extend(program.field_refs().iter().cloned());
        }
        if let Some(expression) = &field.applicable_when
            && let Ok(program) = formulas.compile_expression(expression, limits)
        {
            edges
                .entry(name.to_owned())
                .or_default()
                .extend(program.field_refs().iter().cloned());
        }
    }
    edges
}

/// A cycle through `start` in `edges`, as the path `start → … → start` (R3).
fn cycle_through(edges: &BTreeMap<String, Vec<String>>, start: &str) -> Option<Vec<String>> {
    fn walk(
        edges: &BTreeMap<String, Vec<String>>,
        start: &str,
        at: &str,
        path: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        for next in edges.get(at).into_iter().flatten() {
            if next == start {
                path.push(next.clone());
                return true;
            }
            if seen.insert(next.clone()) {
                path.push(next.clone());
                if walk(edges, start, next, path, seen) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = vec![start.to_owned()];
    let mut seen = BTreeSet::new();
    walk(edges, start, start, &mut path, &mut seen).then_some(path)
}

/// What is wrong with the condition of `field` in `collection` (R1–R3): the `FORMULA_INVALID`
/// diagnostic, or the cycle's path.
#[derive(Debug, PartialEq)]
pub(crate) enum Problem {
    /// R1, R2.
    Invalid(Diagnostic),
    /// R3.
    Cycle(Vec<String>),
}

/// The problem of the condition of `field`, if any: `collection` is the prospective definition.
pub(crate) fn problem(
    collection: &Collection,
    formulas: &CollectionFormulas,
    field: &Field,
    limits: Limits,
) -> Option<Problem> {
    let expression = field.applicable_when.as_deref()?;
    let program = match compile(formulas, expression, limits) {
        Ok(program) => program,
        Err(diagnostic) => return Some(Problem::Invalid(diagnostic)),
    };
    if let Err(diagnostic) = checked_reads(collection, formulas, field.name(), &program) {
        return Some(Problem::Invalid(diagnostic));
    }
    cycle_through(&edges(collection, formulas, limits), field.name()).map(Problem::Cycle)
}

/// The error object of `problem` at `attribute`.
fn refusal(problem: Problem, attribute: &str) -> FieldError {
    match problem {
        Problem::Invalid(diagnostic) => {
            crate::rules::invalid(attribute, "The field's condition is invalid", &[diagnostic])
        }
        Problem::Cycle(path) => FieldError::new(
            attribute,
            VALIDATION_FAILED,
            format!("Conditions form a cycle: {}", path.join(" → ")),
        ),
    }
}

/// The fields each conditional field's condition reads, through formula sources (spec p2/24 §1:
/// what the bundle compile closes a write on, R13). `None` when the collection's formulas or a
/// condition do not compile, which a caller treats as reading everything.
pub fn reads(collection: &Collection) -> Option<BTreeMap<String, BTreeSet<String>>> {
    let limits = crate::rules::stored_limits();
    let conditional: Vec<&Field> = collection
        .fields
        .iter()
        .filter(|f| f.applicable_when.is_some())
        .collect();
    if conditional.is_empty() {
        return Some(BTreeMap::new());
    }
    let formulas = CollectionFormulas::compile(collection, limits).ok()?;
    conditional
        .into_iter()
        .map(|field| {
            let program = formulas
                .compile_expression(field.applicable_when.as_deref()?, limits)
                .ok()?;
            Some((field.name().to_owned(), formulas.closure(&program)))
        })
        .collect()
}

/// The fields `expression`, a condition sent for a field of `collection`, reads directly. `None`
/// when it does not compile; core-authz then scans its words (R13).
pub fn expression_reads(collection: &Collection, expression: &str) -> Option<BTreeSet<String>> {
    let limits = crate::rules::stored_limits();
    let formulas = CollectionFormulas::compile(collection, limits).ok()?;
    let program = formulas.compile_expression(expression, limits).ok()?;
    Some(program.field_refs().iter().cloned().collect())
}

/// One conditional field, compiled.
#[derive(Debug)]
struct Condition {
    /// The field.
    field: String,
    /// Its condition's private root.
    root: String,
    /// What the condition reads, through formula sources (R9).
    reads: BTreeSet<String>,
    /// The field is encrypted: its blankness is its column's (R12).
    encrypted: bool,
    /// `required`: it must be given while it applies (R8).
    required: bool,
}

/// One version of a collection's conditions, compiled.
#[derive(Debug)]
struct Plan {
    formulas: CollectionFormulas,
    /// In field order (R10).
    conditions: Vec<Condition>,
}

impl Plan {
    fn compile(collection: &Collection) -> Result<Self, WriteError> {
        let limits = crate::rules::stored_limits();
        let defect = |cause: String| {
            WriteError::Internal(format!(
                "collection {}: a stored condition does not compile: {cause}",
                collection.name()
            ))
        };
        let formulas = CollectionFormulas::compile(collection, limits)
            .map_err(|problems| defect(format!("{} formula problem(s)", problems.len())))?;
        let mut roots = Vec::new();
        let mut conditions = Vec::new();
        for (index, field) in collection.fields.iter().enumerate() {
            let Some(expression) = &field.applicable_when else {
                continue;
            };
            let program = compile(&formulas, expression, limits).map_err(|e| defect(e.code))?;
            let reads = formulas.closure(&program);
            let mut root = format!("_kn_applies_{index}");
            while formulas.schema().contains_key(&root) {
                root.push('_');
            }
            roots.push((root.clone(), program));
            conditions.push(Condition {
                field: field.name().to_owned(),
                root,
                reads,
                encrypted: field.spec.encrypted,
                required: field.required,
            });
        }
        Ok(Self {
            formulas: formulas.with_roots(roots),
            conditions,
        })
    }
}

/// Whether `value` is blank: absent, `null`, an empty string or an empty array.
fn blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

/// What one condition answered.
#[derive(Debug, PartialEq)]
enum Verdict {
    Applies,
    DoesNotApply,
    /// R11: it could not be evaluated.
    Failed(Diagnostic),
}

/// The answer of stage 8a′ for the conditions that ran, in field order: R11's rule errors first
/// (the write cannot be judged), else R7's and R8's errors together (R10), else the defaulted
/// fields that do not apply, to leave out. Each condition comes with whether its field holds a
/// value and whether that value is only a create's default.
fn decide<'c>(
    found: impl Iterator<Item = (&'c Condition, Verdict, bool, bool)>,
) -> Result<BTreeSet<String>, WriteError> {
    let mut failed = Vec::new();
    let mut errors = Vec::new();
    let mut dropped = BTreeSet::new();
    for (condition, verdict, filled, defaulted) in found {
        match verdict {
            Verdict::Failed(diagnostic) => {
                let meta = Map::from_iter([
                    ("field".to_owned(), json!(condition.field)),
                    ("diagnostics".to_owned(), json!([diagnostic])),
                ]);
                failed.push(
                    FieldError::new(
                        &condition.field,
                        crate::rules::VALIDATION_RULE_ERROR,
                        format!("Condition of '{}' could not be evaluated", condition.field),
                    )
                    .with_meta(meta),
                );
            }
            // R7: the caller never sent it; its default does not apply.
            Verdict::DoesNotApply if filled && defaulted => {
                dropped.insert(condition.field.clone());
            }
            Verdict::DoesNotApply if filled => {
                errors.push(FieldError::new(&condition.field, NOT_APPLICABLE, NOT_APPLICABLE_DETAIL));
            }
            Verdict::Applies if condition.required && !filled => {
                errors.push(FieldError::new(&condition.field, "nullable", render("nullable", &[])));
            }
            Verdict::Applies | Verdict::DoesNotApply => {}
        }
    }
    if !failed.is_empty() {
        return Err(WriteError::Rule(failed));
    }
    if errors.is_empty() {
        Ok(dropped)
    } else {
        Err(WriteError::Validation(errors))
    }
}

/// Stage 8a′ (R7–R12), bound to every collection.
pub struct Stage {
    settings: Settings,
    plans: Mutex<HashMap<(Uuid, i32), Arc<Plan>>>,
}

impl Stage {
    fn new(settings: Settings) -> Self {
        Self {
            settings,
            plans: Mutex::new(HashMap::new()),
        }
    }

    /// The compiled conditions of `collection`, compiled once per definition version.
    fn plan(&self, collection: &Collection) -> Result<Arc<Plan>, WriteError> {
        let Some(stamp) = collection.definition_stamp else {
            return Plan::compile(collection).map(Arc::new);
        };
        if let Some(plan) = self.plans.lock().unwrap_or_else(PoisonError::into_inner).get(&stamp) {
            return Ok(plan.clone());
        }
        let plan = Arc::new(Plan::compile(collection)?);
        let mut plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
        if plans.len() >= MAX_PLANS {
            plans.clear();
        }
        plans.insert(stamp, plan.clone());
        Ok(plan)
    }
}

/// The conditions of `plan` a write runs (R9): every one on a create; on an update, those whose
/// field or any field they read the write supplies.
fn running<'p>(plan: &'p Plan, create: bool, supplied: &BTreeSet<&str>) -> Vec<&'p Condition> {
    plan.conditions
        .iter()
        .filter(|condition| {
            create
                || supplied.contains(condition.field.as_str())
                || condition.reads.iter().any(|read| supplied.contains(read.as_str()))
        })
        .collect()
}

/// Stage 8a′ on `write` (R7–R12): the conditions it runs, evaluated on the record about to be
/// stored, and the answer.
fn judge(
    plan: &Plan,
    write: &Applicability<'_>,
    environment: &Environment,
    limits: Limits,
) -> Result<BTreeSet<String>, WriteError> {
    let supplied: BTreeSet<&str> = write.body.keys().chain(write.protected).map(String::as_str).collect();
    let running = running(plan, write.before.is_none(), &supplied);
    if running.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut after = write.before.cloned().unwrap_or_default();
    after.extend(write.body.iter().map(|(k, v)| (k.clone(), v.clone())));
    let requested: BTreeSet<String> = running.iter().map(|c| c.root.clone()).collect();
    let results = plan
        .formulas
        .evaluate(&after, Some(&requested), |_| true, environment, limits);
    decide(running.into_iter().map(|condition| {
        let verdict = match results.errors.get(&condition.root) {
            Some(error) => Verdict::Failed(error.clone()),
            None => match results.values.get(&condition.root) {
                Some(Value::Bool(true)) => Verdict::Applies,
                // An empty result does not apply (§5).
                Some(Value::Bool(false) | Value::Null) | None => Verdict::DoesNotApply,
                Some(_) => Verdict::Failed(diagnostic("RETURN_TYPE", "A condition's result must be a boolean")),
            },
        };
        // R12: a protected value is never opened; its column's null-ness decides.
        let filled = if condition.encrypted {
            write.filled.get(&condition.field).copied().unwrap_or(false)
        } else {
            !blank(after.get(&condition.field))
        };
        let defaulted = !condition.encrypted && write.defaulted.contains(&condition.field);
        (condition, verdict, filled, defaulted)
    }))
}

impl ApplicabilityHook for Stage {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tenant: Option<TenantId>,
        write: Applicability<'a>,
    ) -> BoxFuture<'a, Result<BTreeSet<String>, WriteError>> {
        async move {
            let collection = context.collection;
            if !collection.fields.iter().any(|f| f.applicable_when.is_some()) {
                return Ok(BTreeSet::new());
            }
            let plan = self.plan(collection)?;
            let options = FormulaOptions::resolve(&self.settings, tenant).await?;
            let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
                .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
            judge(&plan, &write, &environment, options.limits)
        }
        .boxed()
    }
}

/// How many stored records break a condition now (Q2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Violations {
    /// The records that break it, among those read.
    pub count: u64,
    /// Every record was read: `false` when the read stopped at its limit.
    pub complete: bool,
}

/// The records read per statement by [`violations`].
const PAGE: usize = 500;

/// Q2: how many stored records of `collection` would break `condition` on `field` now, reading at
/// most `max` records: a field that does not apply and holds a value (R7), or one that applies, is
/// `required` and is blank (R8). `required` is the planned flag, or the stored field's when `None`;
/// a field the collection does not have yet is blank everywhere. `None` when the collection is not
/// a tenant's own or the condition does not compile against it (the plan's save check names why).
/// No value is opened (R12) and no record id leaves.
#[allow(clippy::too_many_arguments)]
pub async fn violations(
    tx: &mut Tx<'_, '_>,
    registry: &core_model::SystemCollectionRegistry,
    settings: &Settings,
    collection: &str,
    field: &str,
    condition: &str,
    required: Option<bool>,
    max: u64,
) -> Result<Option<Violations>, WriteError> {
    let Some(mut user) = definition::load_by_name(tenant_tx(tx)?, collection, false).await? else {
        return Ok(None);
    };
    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
    user.field_types = catalog.entries().cloned().collect();
    let Ok(resolved) = user.resolve(registry) else {
        return Ok(None);
    };
    let limits = crate::rules::stored_limits();
    let Ok(formulas) = CollectionFormulas::compile(&resolved, limits) else {
        return Ok(None);
    };
    let Ok(program) = compile(&formulas, condition, limits) else {
        return Ok(None);
    };
    let stored = resolved.field(field);
    let required = required.unwrap_or_else(|| stored.is_some_and(|f| f.required));
    let sealed = stored.filter(|f| f.spec.encrypted);
    let mut root = "_kn_applies".to_owned();
    while formulas.schema().contains_key(&root) {
        root.push('_');
    }
    let formulas = formulas.with_roots(vec![(root.clone(), program)]);
    let requested = BTreeSet::from([root.clone()]);
    let options = FormulaOptions::resolve(settings, tx.tenant()).await?;
    let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
        .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
    let (mut count, mut read, mut after) = (0_u64, 0_u64, None);
    loop {
        let left = usize::try_from(max.saturating_sub(read))
            .unwrap_or(usize::MAX)
            .min(PAGE);
        if left == 0 {
            // Stopped at the limit: complete only if nothing is left to read.
            let more = !crate::store::page_with_filled(tx, &resolved, after, 1, None)
                .await?
                .is_empty();
            return Ok(Some(Violations { count, complete: !more }));
        }
        let page = crate::store::page_with_filled(tx, &resolved, after, left, sealed).await?;
        for (record, sealed_filled) in &page {
            let results = formulas.evaluate(record, Some(&requested), |_| true, &environment, options.limits);
            let applies = match results.errors.get(&root) {
                // A record the condition cannot judge would refuse its next write (R11).
                Some(_) => None,
                None => Some(results.values.get(&root) == Some(&Value::Bool(true))),
            };
            let filled = match sealed_filled {
                Some(filled) => *filled,
                None => stored.is_some() && !blank(record.get(field)),
            };
            let broken = match applies {
                None => true,
                Some(true) => required && !filled,
                Some(false) => filled,
            };
            count += u64::from(broken);
        }
        read += page.len() as u64;
        let last = page.last().and_then(|(record, _)| uuid(record, "id"));
        if page.len() < left || last.is_none() {
            return Ok(Some(Violations { count, complete: true }));
        }
        after = last;
    }
}

/// The save hooks of `fields` (R1–R5).
struct Rules {
    settings: Settings,
}

/// Binds the `fields` validator and stage 8a′.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    builder
        .validator(
            "fields",
            NAME,
            Arc::new(Rules {
                settings: settings.clone(),
            }),
        )
        .applicability_every(NAME, Arc::new(Stage::new(settings.clone())))
}

/// `VALIDATION_FAILED` at the attribute: R5's refusal.
fn not_here(detail: &str) -> FieldError {
    FieldError::new(ATTRIBUTE, VALIDATION_FAILED, detail)
}

/// R5 on the sent row: a field of a system collection, a computed or `systemMaintained` field and
/// a package field take no condition. `computed` is the field type's; `system` says the collection
/// is not the tenant's own; `package` that a package recorded the field.
fn standing(after: &Record, computed: bool, system: bool, package: bool) -> Option<FieldError> {
    if system {
        return Some(not_here("A system collection's field takes no condition"));
    }
    if computed || after.get("formula").is_some_and(|f| !f.is_null()) {
        return Some(not_here("A computed field takes no condition"));
    }
    if flag(after, "systemMaintained") {
        return Some(not_here("A system-maintained field takes no condition"));
    }
    // Its package owns its definition.
    package.then(|| not_here("A package field takes no condition"))
}

impl Rules {
    /// The prospective definition: `user` with `after` in place of its stored row.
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
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(parent) = uuid(after, "collectionId").filter(|_| matches!(tx, Tx::Tenant(_))) else {
                return Ok(Vec::new());
            };
            let condition = text(after, ATTRIBUTE).filter(|expression| !expression.trim().is_empty());
            let user = definition::load_one(tenant_tx(tx)?, parent).await?;
            // Only a collection with a condition, or a write that sets one, has anything to check.
            let conditional = user
                .as_ref()
                .is_some_and(|user| user.fields.iter().any(|f| f.attributes.applicable_when.is_some()));
            if condition.is_none() && !conditional {
                return Ok(Vec::new());
            }
            let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
            let name = text(after, "name").unwrap_or_default().to_owned();
            let package = match (&user, condition.is_some()) {
                (Some(user), true) => {
                    crate::provenance::is_recorded(tx, "fields", &format!("{}.{name}", user.name)).await?
                }
                _ => false,
            };
            let limits = FormulaOptions::resolve(&self.settings, tx.tenant()).await?.limits;
            save_problems(&Judged {
                user: user.as_ref(),
                package,
                catalog: &catalog,
                registry: context.registry,
                limits,
                after,
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A save compiles the condition against its collection's definition and the package's
        // provenance of the field; its diagnostics reach the caller.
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
                        ATTRIBUTE,
                        "encrypted",
                        "systemMaintained",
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
            .collect()
    }
}

#[cfg(test)]
mod tests;

/// What [`save_problems`] reads (kn-dev spec p8/17 C3: the save's hook and the plan share it).
pub(crate) struct Judged<'a> {
    /// The field's collection as it stands before the write: stored for a save, the plan's end
    /// state for a plan (kn-dev spec p8/17 R10). `None` for a collection being created.
    pub user: Option<&'a UserCollection>,
    /// The field is a package's row.
    pub package: bool,
    /// The tenant's field types.
    pub catalog: &'a core_catalogs::FieldTypeCatalog,
    /// The system collections.
    pub registry: &'a core_model::SystemCollectionRegistry,
    /// The formula limits.
    pub limits: Limits,
    /// The merged row.
    pub after: &'a Record,
}

/// R1–R3 and R5 of kn-dev spec p8/13 for one `fields` write.
pub(crate) fn save_problems(judged: &Judged<'_>) -> Result<Vec<FieldError>, WriteError> {
    let (after, catalog, limits) = (judged.after, judged.catalog, judged.limits);
    let condition = text(after, ATTRIBUTE).filter(|expression| !expression.trim().is_empty());
    let name = text(after, "name").unwrap_or_default().to_owned();
    // Only a collection with a condition, or a write that sets one, has anything to check.
    let conditional = judged
        .user
        .is_some_and(|user| user.fields.iter().any(|f| f.attributes.applicable_when.is_some()));
    if condition.is_none() && !conditional {
        return Ok(Vec::new());
    }
    if condition.is_some() {
        let computed = text(after, "fieldType")
            .and_then(|key| catalog.get(key))
            .is_some_and(|entry| entry.computed);
        if let Some(error) = standing(after, computed, judged.user.is_none(), judged.package) {
            return Ok(vec![error]);
        }
    }
    let Some(user) = judged.user else {
        return Ok(Vec::new());
    };
    let mut prospective = Rules::prospective(user, after)?;
    prospective.field_types = catalog.entries().cloned().collect();
    let Ok(collection) = prospective.resolve(judged.registry) else {
        // The field's own rules report a definition that does not resolve.
        return Ok(Vec::new());
    };
    let Ok(formulas) = CollectionFormulas::compile(&collection, crate::rules::stored_limits()) else {
        // The formula validator reports a formula that does not compile.
        return Ok(Vec::new());
    };
    // The written field's own condition first: a cycle through it is reported once, there.
    let own_cycle = collection
        .field(&name)
        .filter(|field| field.applicable_when.is_some())
        .is_some_and(|field| matches!(problem(&collection, &formulas, field, limits), Some(Problem::Cycle(_))));
    let mut errors = Vec::new();
    let mut others = Vec::new();
    for field in collection.fields.iter().filter(|f| f.applicable_when.is_some()) {
        let own = field.name() == name;
        if own && !takes_condition(field) {
            errors.push(not_here("This field takes no condition"));
            continue;
        }
        let Some(problem) = problem(&collection, &formulas, field, limits) else {
            continue;
        };
        if own {
            errors.push(refusal(problem, ATTRIBUTE));
        } else {
            if own_cycle && matches!(&problem, Problem::Cycle(path) if path.contains(&name)) {
                continue;
            }
            // A change to another field must leave every condition valid (as p2/26 C4).
            let attribute = if condition.is_some() {
                ATTRIBUTE
            } else if after.get("active").and_then(Value::as_bool) == Some(false) {
                "active"
            } else if after.get("formula").is_some_and(|f| !f.is_null()) {
                "formula"
            } else {
                "fieldType"
            };
            let error = match problem {
                Problem::Invalid(found) => crate::rules::invalid(
                    attribute,
                    "The change breaks a field condition of the collection",
                    &[diagnostic(&found.code, "A field condition depends on this field")],
                ),
                Problem::Cycle(path) => FieldError::new(
                    attribute,
                    VALIDATION_FAILED,
                    format!("Conditions form a cycle: {}", path.join(" → ")),
                ),
            };
            others.push(error);
        }
    }
    errors.extend(others);
    errors.dedup_by(|a, b| a.field == b.field && a.code() == b.code());
    Ok(errors)
}
