//! Validation rules (spec p2/26): the `validation-rules` collection's write hooks, and stage 8a of
//! the write pipeline, which runs a user collection's active rules on the record about to be
//! stored.
//!
//! A rule belongs to its collection's definition. [`core_storage::definition`] reads the active
//! rules with the definition, so they change with `ConfigChanged` deliveries only, and every rule
//! write bumps the definition version: a write on a pod that has not caught up retries (spec p1/08
//! C21). The compiled rules are held by that version, so a write compiles nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use core_formula::{CompiledFormula, Diagnostic, Engine, Environment, Limits, ValueType};
use core_model::{Collection, RuleSeverity, ValidationRule};
use core_storage::definition;
use futures::{FutureExt as _, future::BoxFuture};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{tenant_tx, text, uuid};
use crate::error::{FieldError, VALIDATION_FAILED, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{
    DeleteEffect, EffectHook, HookContext, HooksBuilder, RuleHook, RuleWarning, StoredRead, Trigger, ValidatorHook,
};
use crate::plan_checks::{EndState, FieldInputs};
use crate::store::{Record, Tx};

pub use core_model::VALIDATION_RULES;

/// The hook name in the binding snapshot.
pub const NAME: &str = "validation-rules";
/// `422`: a true `ERROR` rule refused the write.
pub const VALIDATION_RULE_FAILED: &str = "VALIDATION_RULE_FAILED";
/// `422`: a rule could not be evaluated, so the write is refused (spec p2/26 Q1).
pub const VALIDATION_RULE_ERROR: &str = "VALIDATION_RULE_ERROR";
/// `409`: the collection has its limit of rules (spec p2/26 C8).
pub const VALIDATION_RULE_LIMIT: &str = "VALIDATION_RULE_LIMIT";
/// The setting of that limit.
pub const MAX_PER_COLLECTION: &str = "metadata.validation-rules.max-per-collection";
/// The limit's default.
const DEFAULT_MAX_PER_COLLECTION: u64 = 100;
/// The plans a process holds before it starts over: each is one collection version, and an
/// entry of an old version is only ever a miss.
const MAX_PLANS: usize = 4096;
/// `FORMULA_INVALID`, as a formula field's (spec p2/16).
const FORMULA_INVALID: &str = "FORMULA_INVALID";
const EXPRESSION: &str = "errorConditionFormula";

/// The limits stored rules compile under: trusted metadata is bounded by the engine's portable
/// hard caps, as a stored formula is, so lowering a live limit breaks no rule's compile.
pub(crate) fn stored_limits() -> Limits {
    Limits {
        max_expression_bytes: 1_048_576,
        max_nesting: 512,
        ..Limits::default()
    }
}

fn diagnostic(code: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        message: message.to_owned(),
        position: None,
    }
}

/// `expression` compiled against `formulas`'s schema as a boolean, or why it does not check. The
/// prior-value functions are refused (kn-dev spec p2/47 R16): this is every boolean condition but
/// a validation rule's.
pub fn compile(formulas: &CollectionFormulas, expression: &str, limits: Limits) -> Result<CompiledFormula, Diagnostic> {
    boolean(formulas.compile_expression(expression, limits)?)
}

/// [`compile`] for a validation rule's `errorConditionFormula`, where `PRIORVALUE` and `ISCHANGED`
/// compile (kn-dev spec p2/47 R16).
pub fn compile_rule(
    formulas: &CollectionFormulas,
    expression: &str,
    limits: Limits,
) -> Result<CompiledFormula, Diagnostic> {
    boolean(formulas.compile_rule_expression(expression, limits)?)
}

/// [`compile_rule`] for a validation rule, which may read reference data (kn-dev spec p10/05 R8).
pub fn compile_validation_rule(
    formulas: &CollectionFormulas,
    expression: &str,
    limits: Limits,
) -> Result<CompiledFormula, Diagnostic> {
    boolean(formulas.compile_rule_expression_hosted(expression, limits)?)
}

/// [`compile`] for a seal rule's condition, which may call the calendar functions (kn-dev spec
/// p10/20 R26, R27).
pub fn compile_seal(
    formulas: &CollectionFormulas,
    expression: &str,
    limits: Limits,
) -> Result<CompiledFormula, Diagnostic> {
    boolean(formulas.compile_seal_expression(expression, limits)?)
}

/// [`compile`] for an approval condition, which may read reference data (kn-dev spec p10/05 R8).
pub fn compile_condition(
    formulas: &CollectionFormulas,
    expression: &str,
    limits: Limits,
) -> Result<CompiledFormula, Diagnostic> {
    boolean(formulas.compile_expression_hosted(expression, limits)?)
}

fn boolean(program: CompiledFormula) -> Result<CompiledFormula, Diagnostic> {
    if matches!(program.inferred_type(), ValueType::Boolean | ValueType::Null) {
        Ok(program)
    } else {
        Err(diagnostic("RETURN_TYPE", "A rule's result must be a boolean"))
    }
}

/// Kn-dev spec p3/11 C12: whether `expression` checks as a BOOLEAN condition over `collection`,
/// as a rule's does: it compiles under `options`'s limits, returns a boolean and reads no protected
/// field (a condition runs on the stored plain record). The diagnostic of the first problem.
pub fn check_condition(collection: &Collection, expression: &str, limits: Limits) -> Result<(), Diagnostic> {
    let formulas = CollectionFormulas::compile(collection, stored_limits())
        .map_err(|_| diagnostic("DEFINITION_INVALID", "The collection's formulas do not compile"))?;
    let program = compile_condition(&formulas, expression, limits)?;
    let protected = formulas
        .closure(&program)
        .iter()
        .any(|name| collection.field(name).is_some_and(|f| f.spec.encrypted));
    if protected {
        return Err(diagnostic(
            "PROTECTED_FIELD",
            "A condition cannot read a protected field",
        ));
    }
    Ok(())
}

/// Kn-dev spec p3/11 C3, C5: each of `expressions`, a BOOLEAN condition over `collection`, for
/// `record`: `Some(true)` when it is true, `Some(false)` when false or blank, `None` when it does
/// not compile or evaluate. The caller decides what a failed condition means.
pub async fn evaluate_conditions(
    settings: &Settings,
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record: &Record,
    expressions: &[&str],
) -> Result<Vec<Option<bool>>, WriteError> {
    let tenant = tx.tenant();
    if expressions.is_empty() {
        return Ok(Vec::new());
    }
    let limits = stored_limits();
    let formulas = CollectionFormulas::compile(collection, limits)
        .map_err(|problems| WriteError::Internal(format!("{} formula problem(s)", problems.len())))?;
    let mut roots = Vec::new();
    let mut named = Vec::new();
    for (index, expression) in expressions.iter().enumerate() {
        let Ok(program) = compile_condition(&formulas, expression, limits) else {
            named.push(None);
            continue;
        };
        let mut root = format!("_kn_condition_{index}");
        while formulas.schema().contains_key(&root) {
            root.push('_');
        }
        roots.push((root.clone(), program));
        named.push(Some(root));
    }
    let options = FormulaOptions::resolve(settings, tenant).await?;
    let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
        .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
    let requested: BTreeSet<String> = named.iter().flatten().cloned().collect();
    let formulas = formulas.with_roots(roots);
    // R8, R11 (b): a condition may read reference data, under the caller's transaction.
    let results = crate::lookups::run(tx, crate::lookups::HostData::of(collection), |host| {
        let mut environment = environment.clone();
        environment.host = host;
        formulas.evaluate(record, Some(&requested), |_| true, &environment, options.limits)
    })
    .await;
    Ok(named
        .into_iter()
        .map(|root| {
            let root = root?;
            if results.errors.contains_key(&root) {
                return None;
            }
            match results.values.get(&root) {
                Some(Value::Bool(value)) => Some(*value),
                Some(Value::Null) | None => Some(false),
                Some(_) => None,
            }
        })
        .collect())
}

/// The fields `expression` reads directly, from its syntax tree; `None` when it does not parse.
pub fn field_refs(expression: &str) -> Option<BTreeSet<String>> {
    Engine::default()
        .extract_field_refs(expression, stored_limits())
        .ok()
        .map(|refs| refs.into_iter().collect())
}

/// One version of a collection's rules, compiled.
#[derive(Debug)]
struct Plan {
    /// The collection's formulas with each rule as a private root.
    formulas: CollectionFormulas,
    /// Each rule and its root, in name order.
    rules: Vec<(String, ValidationRule)>,
    /// The fields the rules read as prior values: the stored record supplies them under
    /// [`core_formula::PRIOR_PREFIX`] (kn-dev spec p2/47 R16).
    priors: BTreeSet<String>,
}

impl Plan {
    fn compile(collection: &Collection) -> Result<Self, WriteError> {
        let limits = stored_limits();
        let defect = |cause: String| {
            WriteError::Internal(format!(
                "collection {}: a stored rule does not compile: {cause}",
                collection.name()
            ))
        };
        let formulas = CollectionFormulas::compile(collection, limits)
            .map_err(|problems| defect(format!("{} formula problem(s)", problems.len())))?;
        let mut roots = Vec::new();
        let mut rules = Vec::new();
        let mut priors = BTreeSet::new();
        for (index, rule) in collection.rules.iter().enumerate() {
            let program = compile_validation_rule(&formulas, &rule.expression, limits).map_err(|e| defect(e.code))?;
            priors.extend(program.prior_refs().iter().cloned());
            let mut root = format!("_kn_rule_{index}");
            while formulas.schema().contains_key(&root) {
                root.push('_');
            }
            roots.push((root.clone(), program));
            rules.push((root, rule.clone()));
        }
        Ok(Self {
            formulas: formulas.with_roots(roots),
            rules,
            priors,
        })
    }
}

/// A plan's version: its collection's, and those of the targets its paths reach (kn-dev spec
/// p8/40 R51).
type PlanKey = ((Uuid, i32), crate::related::Stamps);

/// Stage 8a (spec p2/26 → Where it runs), bound to every collection.
pub struct Stage {
    settings: Settings,
    plans: Mutex<HashMap<PlanKey, Arc<Plan>>>,
}

impl Stage {
    fn new(settings: Settings) -> Self {
        Self {
            settings,
            plans: Mutex::new(HashMap::new()),
        }
    }

    /// The compiled rules of `collection`, compiled once per definition version of it and of the
    /// `targets` its paths reach.
    fn plan(&self, collection: &Collection, targets: crate::related::Stamps) -> Result<Arc<Plan>, WriteError> {
        let Some(stamp) = collection.definition_stamp else {
            return Plan::compile(collection).map(Arc::new);
        };
        let stamp = (stamp, targets);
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

/// A failed rule's error object: at its field, or at the record.
fn failure(rule: &ValidationRule, code: &str, detail: String, mut meta: Map<String, Value>) -> FieldError {
    meta.insert("rule".to_owned(), json!(rule.name));
    FieldError {
        field: rule.field.clone(),
        code: Some(code.to_owned()),
        message: detail,
        meta,
    }
}

fn warning(rule: &ValidationRule, message: String) -> RuleWarning {
    RuleWarning {
        rule: rule.name.clone(),
        message,
        field: rule.field.clone(),
    }
}

/// The answer of the rules that ran: the `ERROR` failures, in name order, or the warnings. `found`
/// holds each rule's result: its value, or the diagnostic of an evaluation failure.
fn decide<'r>(
    found: impl Iterator<Item = (&'r ValidationRule, Result<&'r Value, &'r Diagnostic>)>,
) -> Result<Vec<RuleWarning>, WriteError> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for (rule, result) in found {
        let error = rule.severity == RuleSeverity::Error;
        match result {
            // A blank result is not an error condition.
            Ok(Value::Bool(false) | Value::Null) => {}
            Ok(Value::Bool(true)) if error => {
                errors.push(failure(rule, VALIDATION_RULE_FAILED, rule.message.clone(), Map::new()));
            }
            Ok(Value::Bool(true)) => warnings.push(warning(rule, rule.message.clone())),
            Ok(_) => {
                return Err(WriteError::Internal(format!("rule {} is not boolean", rule.name)));
            }
            // R8: a warning never blocks, whatever stopped it.
            Err(diagnostic) if !error => {
                warnings.push(warning(rule, format!("The rule could not run: {}", diagnostic.message)));
            }
            // Q1: a rule that cannot decide must not let the record through.
            Err(diagnostic) => {
                let meta = Map::from_iter([("diagnostics".to_owned(), json!([diagnostic]))]);
                let detail = format!("Rule '{}' could not be evaluated", rule.name);
                errors.push(failure(rule, VALIDATION_RULE_ERROR, detail, meta));
            }
        }
    }
    if errors.is_empty() {
        Ok(warnings)
    } else {
        Err(WriteError::Rule(errors))
    }
}

impl RuleHook for Stage {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        create: bool,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<RuleWarning>, WriteError>> {
        async move {
            let tenant = tx.tenant();
            let collection = context.collection;
            if !collection.rules.iter().any(|rule| rule.evaluate_on.runs_on(create)) {
                return Ok(Vec::new());
            }
            // Kn-dev spec p8/40 R48: a path's targets, as this transaction defines them.
            let targets = crate::related::targets(tx, context.registry, collection, &[]).await?;
            let plan = if targets.is_empty() {
                self.plan(collection, Vec::new())?
            } else {
                let stamps = crate::related::stamps(&targets);
                self.plan(&crate::related::with_targets(collection, targets), stamps)?
            };
            let options = FormulaOptions::resolve(&self.settings, tenant).await?;
            let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
                .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
            let running: Vec<&(String, ValidationRule)> = plan
                .rules
                .iter()
                .filter(|(_, rule)| rule.evaluate_on.runs_on(create))
                .collect();
            let requested: BTreeSet<String> = running.iter().map(|(root, _)| root.clone()).collect();
            // p10/11 R21: rules use the opaque object, projected for the writer on both sides.
            let visible_after;
            let visible_before;
            let (after, before) =
                if context.actor.is_api_caller() && crate::defined_write::fields(collection).next().is_some() {
                    let mut after_row = after.clone();
                    let mut before_row = before.cloned();
                    project_defined_values(
                        context,
                        tx,
                        std::iter::once(&mut after_row).chain(before_row.iter_mut()),
                    )
                    .await?;
                    visible_after = after_row;
                    visible_before = before_row;
                    (&visible_after, visible_before.as_ref())
                } else {
                    (after, before)
                };
            // Kn-dev spec p2/47 R16, R18: the stored values a rule reads with `PRIORVALUE` and
            // `ISCHANGED`; null on a create.
            let with_priors;
            let record = if plan.priors.is_empty() {
                after
            } else {
                let mut merged = after.clone();
                for field in &plan.priors {
                    let stored = before
                        .and_then(|before| before.get(field))
                        .cloned()
                        .unwrap_or(Value::Null);
                    merged.insert(format!("{}{field}", core_formula::PRIOR_PREFIX), stored);
                }
                with_priors = merged;
                &with_priors
            };
            // Kn-dev spec p8/40 R48: the related records, read as the writer, on the references the
            // record will hold. A rule that reads one the writer may not refuses the write.
            let paths: BTreeSet<String> = running
                .iter()
                .flat_map(|(root, _)| plan.formulas.paths_of(root))
                .collect();
            let mut late = false;
            let with_related;
            let record = if paths.is_empty() {
                record
            } else {
                let scoped = context.admissions.is_some() && !matches!(context.actor, crate::Actor::Platform(_));
                if scoped && context.lookups.is_none() {
                    return Err(WriteError::Internal(format!(
                        "a rule of {} reads a related record with no reader",
                        collection.name()
                    )));
                }
                let limits = crate::lookups::HostData::of(collection)
                    .map(|data| data.related_limits)
                    .unwrap_or_default();
                let mut reads = crate::related::WriteReads::new(context.lookups.filter(|_| scoped), limits.timeout);
                match reads.values(tx, plan.formulas.related(), &paths, record).await? {
                    Ok(values) => {
                        with_related = crate::related::with_values(record, values);
                        &with_related
                    }
                    Err(crate::related::Unread::Hidden) => return Err(source_hidden()),
                    Err(crate::related::Unread::Timeout) => {
                        late = true;
                        record
                    }
                }
            };
            let timed_out = diagnostic(crate::related::TIMEOUT, "The related records could not be read in time");
            // R8, R11 (b): a rule judges a write as the platform's engine, reading reference data
            // under the writer's own transaction.
            let results = crate::lookups::run(tx, crate::lookups::HostData::of(collection), |host| {
                let mut environment = environment.clone();
                environment.host = host;
                plan.formulas
                    .evaluate(record, Some(&requested), |_| true, &environment, options.limits)
            })
            .await;
            let null = Value::Null;
            decide(running.iter().map(|(root, rule)| {
                let result = match results.errors.get(root) {
                    _ if late && !plan.formulas.paths_of(root).is_empty() => Err(&timed_out),
                    Some(error) => Err(error),
                    None => Ok(results.values.get(root).unwrap_or(&null)),
                };
                (rule, result)
            }))
        }
        .boxed()
    }
}

/// `403`'s `meta.reason`: a rule reads a related record the writer may not (kn-dev spec p8/40 R48).
pub const SOURCE_HIDDEN: &str = "ruleSourceHidden";

/// R48's refusal: it names neither the rule nor the record.
fn source_hidden() -> WriteError {
    WriteError::Derived(Box::new(crate::error::DerivedError {
        status: 403,
        code: "FORBIDDEN",
        detail: "A validation rule reads a related record the caller cannot read".to_owned(),
        field: None,
        meta: Map::from_iter([("reason".to_owned(), json!(SOURCE_HIDDEN))]),
    }))
}

struct DefinedValueReader<'a>(Option<&'a crate::WriteAdmission>);

impl crate::defined::Holds for DefinedValueReader<'_> {
    fn holds(&self, permission: &str) -> bool {
        self.0.is_some_and(|admission| admission.holds(permission))
    }
}

async fn project_defined_values<'a>(
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    rows: impl Iterator<Item = &'a mut Record>,
) -> Result<(), WriteError> {
    let collection = context.collection;
    let admission = context
        .admissions
        .and_then(|admissions| admissions.entry(collection.name()));
    let reader = DefinedValueReader(admission.as_deref());
    let mut items = HashMap::new();
    for row in rows {
        for field in crate::defined_write::fields(collection) {
            if reader.0.is_none_or(|admission| admission.hides(field.name())) {
                row.remove(field.name());
                continue;
            }
            let Some(value) = row.get_mut(field.name()) else {
                continue;
            };
            let Some((Some(pin), values)) = crate::defined::split(value) else {
                continue;
            };
            let Ok(id) = Uuid::try_parse(pin) else {
                *value = Value::Null;
                continue;
            };
            let definitions = match items.entry(id) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(crate::defined_write::load_items(tx, id).await?)
                }
            };
            let visible = if definitions.is_empty() {
                Map::new()
            } else {
                crate::defined::readable(definitions, values, &reader)
            };
            *value = crate::defined::join(Some(pin), visible);
        }
    }
    Ok(())
}

/// The save hooks of `validation-rules`.
struct Rules {
    settings: Settings,
}

/// Binds the save hooks and stage 8a.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let rules = Arc::new(Rules {
        settings: settings.clone(),
    });
    builder
        .validator(VALIDATION_RULES, NAME, rules.clone())
        .effect(VALIDATION_RULES, NAME, rules.clone())
        .delete_effect(VALIDATION_RULES, NAME, rules)
        .rules_every(NAME, Arc::new(Stage::new(settings.clone())))
}

/// `FORMULA_INVALID` at `field`, with its diagnostics (spec p2/16).
pub fn invalid(field: &str, detail: &str, diagnostics: &[Diagnostic]) -> FieldError {
    FieldError::new(field, FORMULA_INVALID, detail)
        .with_meta(Map::from_iter([("diagnostics".to_owned(), json!(diagnostics))]))
}

/// What a change to `collection`'s fields would break among `rules`: compiled against the
/// prospective definition, a rule that no longer checks, or an `errorField` that went (spec
/// p2/26 C4). The field writer may not read rules, so each diagnostic is fixed: its code alone,
/// with no message or position from the rule's text.
pub(crate) fn broken(formulas: &CollectionFormulas, rules: &[ValidationRule], limits: Limits) -> Vec<Diagnostic> {
    rules
        .iter()
        .filter_map(|rule| {
            if let Err(error) = compile_validation_rule(formulas, &rule.expression, limits) {
                return Some(diagnostic(&error.code, "A validation rule depends on this field"));
            }
            let gone = rule
                .field
                .as_ref()
                .is_some_and(|field| !formulas.schema().contains_key(field));
            gone.then(|| diagnostic("UNKNOWN_FIELD", "A rule points at this field"))
        })
        .collect()
}

async fn check_limit(settings: &Settings, tx: &mut Tx<'_, '_>, parent: Uuid) -> Result<(), WriteError> {
    let view = settings
        .tenant(
            tx.tenant()
                .ok_or_else(|| WriteError::Internal("a rule needs a tenant".to_owned()))?,
        )
        .await
        .map_err(|_| WriteError::Internal("validation rule settings unavailable".to_owned()))?;
    let limit = view.u64_or(MAX_PER_COLLECTION, DEFAULT_MAX_PER_COLLECTION);
    let held = definition::stored_rules(tenant_tx(tx)?, parent).await?.len();
    if u64::try_from(held).unwrap_or(u64::MAX) < limit {
        return Ok(());
    }
    Err(WriteError::Conflict {
        code: VALIDATION_RULE_LIMIT,
        detail: format!("A collection can hold at most {limit} validation rules"),
        meta: Map::from_iter([("limit".to_owned(), json!(limit))]),
    })
}

/// What a rule's save judges, read by the hook from its transaction and by a config plan from its
/// end state (kn-dev spec p8/17 C3).
struct Judged<'a> {
    /// The rule's collection, with its field types.
    user: &'a definition::UserCollection,
    registry: &'a core_model::SystemCollectionRegistry,
    /// `user`'s formulas.
    formulas: &'a CollectionFormulas,
    limits: Limits,
    /// The rule's row.
    after: &'a Record,
    /// The calendars its formula names that do not exist.
    unknown: &'a [Diagnostic],
    /// The stored rule on an update.
    before: Option<&'a Record>,
    /// Whether the author may read a field of a collection (kn-dev spec p8/40 R43).
    readable: &'a dyn Fn(&str, &str) -> bool,
    /// The bounds of its paths (R44).
    related: crate::related::RelatedLimits,
}

/// Kn-dev spec p8/40 R43, R44: the paths of a rule this write sets or changes.
fn path_problem(judged: &Judged<'_>, expression: &str) -> Option<Diagnostic> {
    if judged.before.and_then(|before| text(before, EXPRESSION)) == Some(expression)
        || !crate::related::reads_path(expression)
    {
        return None;
    }
    let paths = judged.formulas.related();
    if let Some(problem) = paths.draft_problem(expression, judged.related.max_depth, judged.limits, judged.readable) {
        return Some(problem);
    }
    let own = text(judged.after, "name");
    let mut names: BTreeSet<String> = field_refs(expression).unwrap_or_default();
    for rule in judged.user.rules.iter().filter(|rule| Some(rule.name.as_str()) != own) {
        names.extend(field_refs(&rule.expression).unwrap_or_default());
    }
    let max = judged.related.max_paths;
    (crate::related::count(&names) > max).then(|| Diagnostic {
        code: crate::related::LIMIT.to_owned(),
        message: format!("The validation rules of one collection follow at most {max} relationship paths"),
        position: None,
    })
}

/// Q2: a system collection has no definition version and guards of its own.
fn not_a_user_collection() -> FieldError {
    FieldError::new(
        "collectionId",
        VALIDATION_FAILED,
        "Validation rules apply to user collections only",
    )
}

/// The rule's problems: its formula, the protected fields it reads and its `errorField`.
fn judge(judged: &Judged<'_>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let resolved = judged.user.resolve(judged.registry).ok();
    if !judged.unknown.is_empty() {
        errors.push(invalid(EXPRESSION, "The rule's formula is invalid", judged.unknown));
    }
    let expression = text(judged.after, EXPRESSION).unwrap_or_default();
    let compiled = match path_problem(judged, expression) {
        Some(problem) => Err(problem),
        None => compile_validation_rule(judged.formulas, expression, judged.limits),
    };
    match compiled {
        Err(error) => errors.push(invalid(EXPRESSION, "The rule's formula is invalid", &[error])),
        // Spec p2/21 R7: a rule runs on the write's plain record, which holds no protected value.
        Ok(program) => {
            let protected = resolved.as_ref().is_some_and(|c| {
                judged
                    .formulas
                    .closure(&program)
                    .iter()
                    .any(|name| c.field(name).is_some_and(|f| f.spec.encrypted))
            });
            if protected {
                let error = diagnostic("PROTECTED_FIELD", "A rule cannot read a protected field");
                errors.push(invalid(EXPRESSION, "The rule's formula is invalid", &[error]));
            }
        }
    }
    let served = |name: &str| {
        resolved
            .as_ref()
            .is_some_and(|c| c.field(name).is_some_and(|f| !f.spec.server_only))
    };
    if let Some(field) = text(judged.after, "errorField").filter(|field| !field.is_empty())
        && !served(field)
    {
        errors.push(FieldError::new(
            "errorField",
            VALIDATION_FAILED,
            format!("Field '{field}' is not an active field of the collection"),
        ));
    }
    errors
}

/// The save checks a config plan runs for the `validation-rules` item `content` it writes (kn-dev
/// spec p8/17 R9, R10): [`judge`] over the rule's collection at the plan's end state. The limit of
/// rules per collection counts stored rows and runs at apply only. A rule of a collection whose
/// other formulas do not compile, or that has a field of a type the plan itself writes, is judged
/// at apply: those are the fields' problems, or not known yet.
pub async fn plan_problems(
    tx: &mut Tx<'_, '_>,
    end: &EndState<'_>,
    inputs: &FieldInputs<'_>,
    content: &Record,
) -> Vec<FieldError> {
    let name = text(content, "collectionId").unwrap_or_default();
    let Some(mut user) = end.collection(name, inputs.stored) else {
        // A collection the plan removes or does not know is the plan's own graph's to refuse.
        return if end.content("collections", name).is_some() {
            vec![not_a_user_collection()]
        } else {
            Vec::new()
        };
    };
    if user
        .fields
        .iter()
        .any(|field| end.writes("field-types", &field.type_key))
    {
        return Vec::new();
    }
    user.field_types = inputs.catalog.entries().cloned().collect();
    let Ok(formulas) = CollectionFormulas::compile_user_with(&user, inputs.registry, stored_limits(), inputs.host)
    else {
        return Vec::new();
    };
    let expression = text(content, EXPRESSION).unwrap_or_default();
    let unknown = crate::lookups::unknown_calendars(tx, inputs.host, expression, inputs.limits).await;
    judge(&Judged {
        user: &user,
        registry: inputs.registry,
        formulas: &formulas,
        limits: inputs.limits,
        after: content,
        unknown: &unknown,
        before: None,
        // A planner reads every definition as configuration; the apply asks the author's reads.
        readable: &|_, _| true,
        related: inputs.host.map(|host| host.related_limits).unwrap_or_default(),
    })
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
                // Q2: a system collection has no definition version and guards of its own.
                return Ok(vec![not_a_user_collection()]);
            };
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
            let expression = text(after, EXPRESSION).unwrap_or_default();
            let host = crate::related::for_save(tx, context.registry, host, &user, &[expression]).await?;
            let formulas =
                CollectionFormulas::compile_user_with(&user, context.registry, stored_limits(), host.as_ref())
                    .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
            let readable = |collection: &str, field: &str| {
                context
                    .admissions
                    .is_none_or(|admissions| admissions.can_read_fields(collection, &[field]))
            };
            // Kn-dev spec p10/20 R25: a calendar a function names as a literal must exist.
            let unknown = crate::lookups::unknown_calendars(tx, host.as_ref(), expression, options.limits).await;
            Ok(judge(&Judged {
                user: &user,
                registry: context.registry,
                formulas: &formulas,
                limits: options.limits,
                after,
                unknown: &unknown,
                before,
                readable: &readable,
                related: host.as_ref().map(|host| host.related_limits).unwrap_or_default(),
            }))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A save compiles the rule against its collection's definition, whose diagnostics and
        // `errorField` check reach the caller, and answers from the count of the collection's rules.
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
                reads.extend(StoredRead::each(trigger, VALIDATION_RULES, &["collectionId"]));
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

/// C21: the rule's collection is at a new version, so a stale write finds it after its operation.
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
    ) -> BoxFuture<'a, Result<Vec<kn_outbox::PendingReceipt>, WriteError>> {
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

/// The fields each of `collection`'s rules reads, through formula sources: what the bundle compile
/// closes a write on, by the rule's `evaluateOn` (spec p2/24 §1). `None` when a rule does not
/// compile, which a caller treats as reading everything.
pub fn reads(collection: &Collection) -> Option<BTreeMap<String, BTreeSet<String>>> {
    let limits = stored_limits();
    let formulas = CollectionFormulas::compile(collection, limits).ok()?;
    collection
        .rules
        .iter()
        .map(|rule| {
            let program = compile_validation_rule(&formulas, &rule.expression, limits).ok()?;
            Some((rule.name.clone(), formulas.closure(&program)))
        })
        .collect()
}

#[cfg(test)]
mod tests;
