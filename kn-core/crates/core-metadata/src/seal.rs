//! Seal rules (kn-dev spec p2/47): the `seal-rules` collection's write hooks, and the seal
//! admission of the write pipeline, which refuses an update or a delete of a record whose stored
//! state is sealed.
//!
//! A rule belongs to its collection's definition, as a validation rule does (spec p2/26): the
//! definition loads the active rules, so they change with `ConfigChanged` deliveries only, and
//! every rule write bumps the definition version. The compiled rules are held by that version.
//! A security path (`.github/security-paths.yaml`).
//!
//! The check runs where the row lock is held ([`SealHook`] is called by `update_admission` and
//! `delete_if`), judged on the stored record whatever the caller may read (R5, R14), so a sealed
//! record is refused before any field stage, and a racing write sees the winner's state.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use core_formula::{CompiledFormula, Diagnostic, Environment};
use core_model::{Collection, SealOperations, SealRule};
use core_storage::definition;
use futures::{FutureExt as _, future::BoxFuture};
use kn_audit::Target;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{tenant_tx, text, uuid};
use crate::error::{FieldError, VALIDATION_FAILED, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{
    DeleteEffect, DeleteGuard, EffectHook, HookContext, HooksBuilder, SealHook, SealedWrite, StoredRead, Trigger,
    ValidatorHook,
};
use crate::rules::{compile_seal, invalid, stored_limits};
use crate::store::{Record, Tx};

pub use core_model::SEAL_RULES;

/// The hook name in the binding snapshot.
pub const NAME: &str = "seal-rules";
/// The audit hook's name in the binding snapshot.
pub const AUDIT_NAME: &str = "seal-rule-audit";
/// `409`: the stored record is sealed against this write (R6).
pub const RECORD_SEALED: &str = "RECORD_SEALED";
/// `409`: a seal rule could not be evaluated, so the write is refused (R14).
pub const SEAL_RULE_ERROR: &str = "SEAL_RULE_ERROR";
/// `409`: the collection has its limit of seal rules (R2).
pub const SEAL_RULE_LIMIT: &str = "SEAL_RULE_LIMIT";
/// `400`: a system collection takes no seal rule (R2).
pub const SYSTEM_COLLECTION: &str = "systemCollection";
/// The setting of that limit.
pub const MAX_PER_COLLECTION: &str = "metadata.seal-rules.max-per-collection";
/// The limit's default.
const DEFAULT_MAX_PER_COLLECTION: u64 = 10;
/// The audit event of a used override (R10).
pub const OVERRIDDEN: &str = "record.seal-overridden";
/// The audit event of a seal rule's write (R15).
pub const CHANGED: &str = "seal-rule.changed";
/// The plans a process holds before it starts over: each is one collection version.
const MAX_PLANS: usize = 4096;
const CONDITION: &str = "condition";

/// One version of a collection's seal rules, compiled.
#[derive(Debug)]
struct Plan {
    /// The collection's formulas with each condition as a private root.
    formulas: CollectionFormulas,
    /// Each rule and its root, in name order.
    rules: Vec<(String, SealRule)>,
}

impl Plan {
    fn compile(collection: &Collection) -> Result<Self, WriteError> {
        let limits = stored_limits();
        let defect = |cause: String| {
            WriteError::Internal(format!(
                "collection {}: a stored seal rule does not compile: {cause}",
                collection.name()
            ))
        };
        let formulas = CollectionFormulas::compile(collection, limits)
            .map_err(|problems| defect(format!("{} formula problem(s)", problems.len())))?;
        let mut seals: Vec<&SealRule> = collection.seals.iter().collect();
        seals.sort_by(|a, b| a.name.cmp(&b.name));
        let mut roots = Vec::new();
        let mut rules = Vec::new();
        for (index, rule) in seals.into_iter().enumerate() {
            let program: CompiledFormula =
                compile_seal(&formulas, &rule.condition, limits).map_err(|e| defect(e.code))?;
            let mut root = format!("_kn_seal_{index}");
            while formulas.schema().contains_key(&root) {
                root.push('_');
            }
            roots.push((root.clone(), program));
            rules.push((root, rule.clone()));
        }
        Ok(Self {
            formulas: formulas.with_roots(roots),
            rules,
        })
    }
}

/// The seal admission, bound to every collection.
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

    /// The compiled rules of `collection`, compiled once per definition version.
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

/// What a decision needs of the write: its kind and the fields it sets to a new value (`None` when
/// the write has no body to compare, which counts as changing every field).
#[derive(Debug)]
pub(crate) struct Operation {
    pub erasure: bool,
    pub delete: bool,
    pub changed: Option<BTreeSet<String>>,
}

impl Operation {
    /// The operation `write` is.
    fn of(write: &SealedWrite<'_>) -> Self {
        let changed = write.body.map(|body| {
            body.iter()
                .filter(|(field, value)| write.before.get(*field) != Some(*value))
                .map(|(field, _)| field.clone())
                .collect()
        });
        Self {
            erasure: write.erasure,
            delete: write.delete,
            changed,
        }
    }

    fn name(&self) -> &'static str {
        if self.delete { "delete" } else { "update" }
    }

    /// Whether `operations` seal this write.
    fn sealed_by(&self, operations: SealOperations) -> bool {
        if self.delete {
            operations.delete
        } else {
            operations.update
        }
    }

    /// The fields of this update that `rule` does not let through, `None` for a delete.
    fn refused_fields(&self, rule: &SealRule) -> Option<BTreeSet<String>> {
        if self.delete {
            return None;
        }
        Some(match &self.changed {
            Some(changed) => changed
                .iter()
                .filter(|field| !rule.allowed_fields.contains(*field))
                .cloned()
                .collect(),
            // No body to compare: the write may set anything.
            None => BTreeSet::from(["*".to_owned()]),
        })
    }

    /// Whether `rule`, matched, refuses this write: a delete always, an update unless every field
    /// it changes is allowed.
    fn blocked_by(&self, rule: &SealRule) -> bool {
        // Kn-dev spec p10/08 R43: an anonymizing write passes a rule that allows erasure.
        if self.erasure && !self.delete && rule.allow_erasure {
            return false;
        }
        self.refused_fields(rule).is_none_or(|fields| !fields.is_empty())
    }
}

/// The answer of the rules that ran, in name order: `Ok` with the rules that refuse the write, or
/// the first rule that could not be evaluated. `found` holds each applicable rule's result.
pub(crate) fn decide<'r>(
    collection: &str,
    operation: &Operation,
    found: impl Iterator<Item = (&'r SealRule, Result<&'r Value, &'r Diagnostic>)>,
) -> Result<Vec<&'r SealRule>, WriteError> {
    let mut blocking = Vec::new();
    for (rule, result) in found {
        match result {
            // A blank result is not a seal.
            Ok(Value::Bool(false) | Value::Null) => {}
            Ok(Value::Bool(true)) => {
                if operation.blocked_by(rule) {
                    blocking.push(rule);
                }
            }
            Ok(_) => return Err(WriteError::Internal(format!("seal rule {} is not boolean", rule.name))),
            // R14: a rule that cannot decide must not let the write through, and no override
            // reaches it.
            Err(diagnostic) => {
                return Err(WriteError::Conflict {
                    code: SEAL_RULE_ERROR,
                    detail: format!("Seal rule '{}' could not be evaluated", rule.name),
                    meta: Map::from_iter([
                        ("rule".to_owned(), json!(rule.name)),
                        ("collection".to_owned(), json!(collection)),
                        ("diagnostics".to_owned(), json!([diagnostic])),
                    ]),
                });
            }
        }
    }
    Ok(blocking)
}

/// `409 RECORD_SEALED` for `rule`, the first that refuses, with the fields it refuses.
fn sealed(collection: &str, operation: &Operation, rule: &SealRule) -> WriteError {
    let mut meta = Map::from_iter([
        ("rule".to_owned(), json!(rule.name)),
        ("collection".to_owned(), json!(collection)),
    ]);
    if let Some(fields) = operation.refused_fields(rule) {
        meta.insert("fields".to_owned(), json!(fields));
    }
    WriteError::Conflict {
        code: RECORD_SEALED,
        detail: rule.message.clone(),
        meta,
    }
}

/// `409 RECORD_SEALED` for an admission with no body, where an override cannot be audited: the
/// route that asked is not available on a sealed record (kn-dev spec p2/47 R5).
pub(crate) fn refuse_unbodied(collection: &Collection, _before: &Record) -> WriteError {
    WriteError::Conflict {
        code: RECORD_SEALED,
        detail: "The record is sealed".to_owned(),
        meta: Map::from_iter([("collection".to_owned(), json!(collection.name()))]),
    }
}

impl SealHook for Stage {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        write: SealedWrite<'a>,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let collection = context.collection;
            let operation = Operation::of(&write);
            if !collection.seals.iter().any(|rule| operation.sealed_by(rule.operations)) {
                return Ok(Vec::new());
            }
            let plan = self.plan(collection)?;
            let options = FormulaOptions::resolve(&self.settings, tx.tenant()).await?;
            let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
                .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
            let running: Vec<&(String, SealRule)> = plan
                .rules
                .iter()
                .filter(|(_, rule)| operation.sealed_by(rule.operations))
                .collect();
            let requested: BTreeSet<String> = running.iter().map(|(root, _)| root.clone()).collect();
            // R5, R14: the stored record, whatever the caller may read.
            // R27: a condition may call the calendar functions, read under the write's own
            // transaction at the write's instant.
            let results = crate::lookups::run(tx, crate::lookups::HostData::of(collection), |host| {
                let mut environment = environment.clone();
                environment.host = host;
                plan.formulas
                    .evaluate(write.before, Some(&requested), |_| true, &environment, options.limits)
            })
            .await;
            let null = Value::Null;
            let blocking = decide(
                collection.name(),
                &operation,
                running.iter().map(|(root, rule)| {
                    let result = match results.errors.get(root) {
                        Some(error) => Err(error),
                        None => Ok(results.values.get(root).unwrap_or(&null)),
                    };
                    (rule, result)
                }),
            )?;
            let Some(first) = blocking.first() else {
                return Ok(Vec::new());
            };
            // R9: every refusing rule must name a permission the caller holds.
            let held = |permission: &str| {
                context
                    .admissions
                    .and_then(|admissions| admissions.entry(collection.name()))
                    .is_some_and(|entry| entry.holds(permission))
                    || write.overrides.is_some_and(|held| held.contains(permission))
            };
            let overridden = blocking
                .iter()
                .all(|rule| rule.override_by.as_deref().is_some_and(held));
            if !overridden {
                return Err(sealed(collection.name(), &operation, first));
            }
            // R10: the override is audited in the write's own transaction.
            let id = write
                .before
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let mut fields = BTreeSet::new();
            for rule in &blocking {
                fields.extend(operation.refused_fields(rule).unwrap_or_default());
            }
            let queue = crate::audit::queue(&context)?;
            let event = crate::audit::builder(OVERRIDDEN, context.actor, context.correlation_id, context.client)
                .target(Some(Target::new("record", id, None)))
                .details(&json!({
                    "collection": collection.name(),
                    "rules": blocking.iter().map(|rule| rule.name.as_str()).collect::<Vec<_>>(),
                    "operation": operation.name(),
                    "fields": fields,
                }))
                .build()
                .map_err(crate::audit::refused)?;
            Ok(vec![crate::audit::record(queue, tx, event).await?])
        }
        .boxed()
    }
}

/// The save hooks of `seal-rules`.
struct Rules {
    settings: Settings,
}

/// The audit hook of `seal-rules` (R15).
#[derive(Debug, Default)]
struct Audit;

/// Binds the save hooks, the audit and the seal admission.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let rules = Arc::new(Rules {
        settings: settings.clone(),
    });
    let audit = Arc::new(Audit);
    builder
        .validator(SEAL_RULES, NAME, rules.clone())
        .effect(SEAL_RULES, NAME, rules.clone())
        .delete_effect(SEAL_RULES, NAME, rules)
        .effect(SEAL_RULES, AUDIT_NAME, audit.clone())
        .delete_guard(SEAL_RULES, AUDIT_NAME, audit)
        .seal_every(NAME, Arc::new(Stage::new(settings.clone())))
}

async fn check_limit(settings: &Settings, tx: &mut Tx<'_, '_>, parent: Uuid) -> Result<(), WriteError> {
    let view = settings
        .tenant(
            tx.tenant()
                .ok_or_else(|| WriteError::Internal("a seal rule needs a tenant".to_owned()))?,
        )
        .await
        .map_err(|_| WriteError::Internal("seal rule settings unavailable".to_owned()))?;
    let limit = view.u64_or(MAX_PER_COLLECTION, DEFAULT_MAX_PER_COLLECTION);
    let held = definition::stored_seals(tenant_tx(tx)?, parent).await?.len();
    if u64::try_from(held).unwrap_or(u64::MAX) < limit {
        return Ok(());
    }
    Err(WriteError::Conflict {
        code: SEAL_RULE_LIMIT,
        detail: format!("A collection can hold at most {limit} seal rules"),
        meta: Map::from_iter([("limit".to_owned(), json!(limit))]),
    })
}

/// The strings of the array attribute `name`: `None` when it is present and not an array of
/// strings.
fn strings(record: &Record, name: &str) -> Option<Vec<String>> {
    match record.get(name) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(|item| item.as_str().map(str::to_owned)).collect(),
        Some(_) => None,
    }
}

/// Whether `name` has the shape of a permission name.
fn permission_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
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
            let Some(parent) = uuid(after, "collectionId").filter(|_| matches!(tx, Tx::Tenant(_))) else {
                return Ok(Vec::new());
            };
            let Some(mut user) = definition::load_one(tenant_tx(tx)?, parent).await? else {
                // R2: a system collection has no definition version and guards of its own.
                return Ok(vec![FieldError::new(
                    "collectionId",
                    SYSTEM_COLLECTION,
                    "Seal rules apply to user collections only",
                )]);
            };
            // Kn-dev spec p10/04 R23: a ledger is sealed by its append-only guarantee, never by a rule.
            if user.ledger.is_some() {
                return Ok(vec![FieldError::new(
                    "collectionId",
                    crate::ledger::SEAL_RULE,
                    "A ledger collection takes no seal rule: its entries are never changed",
                )]);
            }
            if before.is_none() {
                check_limit(&self.settings, tx, parent).await?;
            }
            let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
            user.field_types = catalog.entries().cloned().collect();
            let options = FormulaOptions::resolve(&self.settings, tx.tenant()).await?;
            let host = match tx.tenant() {
                Some(tenant) => context.pipeline.host_data(tenant).await,
                None => None,
            };
            let formulas =
                CollectionFormulas::compile_user_with(&user, context.registry, stored_limits(), host.as_ref())
                    .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
            let resolved = user.resolve(context.registry).ok();
            let mut errors = Vec::new();
            // R16: the prior-value functions do not compile here.
            let condition = text(after, CONDITION).unwrap_or_default();
            let unknown = crate::lookups::unknown_calendars(tx, host.as_ref(), condition, options.limits).await;
            if !unknown.is_empty() {
                errors.push(invalid(CONDITION, "The seal rule's condition is invalid", &unknown));
            }
            match compile_seal(&formulas, condition, options.limits) {
                Err(error) => errors.push(invalid(CONDITION, "The seal rule's condition is invalid", &[error])),
                // A condition runs on the stored plain record, which holds no protected value.
                Ok(program) => {
                    let protected = resolved.as_ref().is_some_and(|c| {
                        formulas
                            .closure(&program)
                            .iter()
                            .any(|name| c.field(name).is_some_and(|f| f.spec.encrypted))
                    });
                    if protected {
                        let error = Diagnostic {
                            code: "PROTECTED_FIELD".to_owned(),
                            message: "A condition cannot read a protected field".to_owned(),
                            position: None,
                        };
                        errors.push(invalid(CONDITION, "The seal rule's condition is invalid", &[error]));
                    }
                }
            }
            match strings(after, "operations") {
                Some(operations)
                    if !operations.is_empty() && operations.iter().all(|o| o == "update" || o == "delete") => {}
                _ => errors.push(FieldError::new(
                    "operations",
                    VALIDATION_FAILED,
                    "operations must be a non-empty list of 'update' and 'delete'",
                )),
            }
            match strings(after, "allowedFields") {
                None => errors.push(FieldError::new(
                    "allowedFields",
                    VALIDATION_FAILED,
                    "allowedFields must be a list of field names",
                )),
                Some(names) => {
                    for name in names {
                        let served = resolved
                            .as_ref()
                            .is_some_and(|c| c.field(&name).is_some_and(|f| !f.spec.server_only));
                        if !served {
                            errors.push(FieldError::new(
                                "allowedFields",
                                VALIDATION_FAILED,
                                format!("Field '{name}' is not an active field of the collection"),
                            ));
                        }
                    }
                }
            }
            if let Some(permission) = text(after, "overrideBy").filter(|p| !p.is_empty())
                && !permission_name(permission)
            {
                errors.push(FieldError::new(
                    "overrideBy",
                    VALIDATION_FAILED,
                    "overrideBy must name a permission",
                ));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A save compiles the condition against its collection's definition, whose diagnostics
        // and field checks reach the caller, and answers from the count of the collection's rules.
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
                    ],
                );
                reads.extend(StoredRead::each(trigger, SEAL_RULES, &["collectionId"]));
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

/// The rule's collection is at a new version, so a stale write finds it after its operation.
async fn bump(tx: &mut Tx<'_, '_>, record: &Record) -> Result<(), WriteError> {
    let (Tx::Tenant(tenant), Some(parent)) = (tx, uuid(record, "collectionId")) else {
        return Ok(());
    };
    definition::bump_version(tenant, parent).await?;
    Ok(())
}

impl EffectHook for Rules {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            bump(tx, stored).await?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

impl DeleteEffect for Rules {
    fn after_delete<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        bump(tx, deleted).boxed()
    }
}

/// The attributes whose change is a change of what the rule seals.
const ATTRIBUTES: [&str; 6] = [
    "active",
    CONDITION,
    "operations",
    "allowedFields",
    "overrideBy",
    "errorMessage",
];

/// Enqueues `seal-rule.changed` for `record`, with how it changed.
async fn audit(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    record: &Record,
    change: &str,
) -> Result<PendingReceipt, WriteError> {
    let id = text(record, "id").unwrap_or_default().to_owned();
    let name = text(record, "name").map(str::to_owned);
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder(CHANGED, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new("seal-rule", id, name.clone())))
        .details(&json!({
            "collectionId": text(record, "collectionId").unwrap_or_default(),
            "rule": name.unwrap_or_default(),
            "change": change,
        }))
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

impl EffectHook for Audit {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let change = match previous {
                None => "created",
                Some(previous) if ATTRIBUTES.iter().any(|a| previous.get(*a) != stored.get(*a)) => "updated",
                Some(_) => return Ok(Vec::new()),
            };
            Ok(vec![audit(&context, tx, stored, change).await?])
        }
        .boxed()
    }
}

impl DeleteGuard for Audit {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move { Ok(vec![audit(&context, tx, record, "deleted").await?]) }.boxed()
    }
}

#[cfg(test)]
mod tests;
