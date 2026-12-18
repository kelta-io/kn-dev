//! `approval-processes` checks (kn-dev spec p3/11 C1, C2, C4, C12).
//!
//! - **The save check**, on every write path (create, update, revert, plan apply, bundle apply),
//!   as the current writer: `collection` is a user collection (`userCollectionRequired`); the
//!   limits (`maxItems`); unique step names; both kinds of condition compile against the
//!   collection (`FORMULA_INVALID`); a `field` approver and `submitterField` name a single-valued
//!   `LOOKUP` to `users` (`userFieldRequired`); and every field update names a field
//!   (`unknownAttribute`) that is not computed (`computed`) nor the owner field, an audit,
//!   server-only, encrypted, companion, credential or secret field (`fieldUpdateNotAllowed`),
//!   with a value its type accepts (the field's own codes at `…/value`), that the writer could
//!   write themselves (`fieldUpdateNotPermitted`). A platform writer is refused: a package
//!   ships no process, since no author bounds it.
//! - **The guards** (C4): a process, or a collection or field a pending request's pin names, is
//!   `409 IN_USE` until the request is final; so is moving a collection's `ownerField` onto a
//!   field a process writes (C12).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_metadata::formulas::FormulaOptions;
use core_metadata::hooks::{DeleteGuard, HookContext, StoredRead, Trigger, ValidatorHook};
use core_metadata::rules;
use core_metadata::store::{self, Record, Tx};
use core_metadata::theme;
use core_metadata::validate::check_value;
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, Field};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::pinned::{FieldUpdates, Outcome, OutcomeTransitions, Pinned, Step};
use crate::{
    Approvals, MAX_APPROVERS, MAX_FIELD_UPDATES, MAX_STEPS, PROCESSES, REQUESTS, id_of, store as approvals_store,
    system, text, user_collection,
};

/// `400`: a process's collection is not a user collection.
pub const USER_COLLECTION_REQUIRED: &str = "userCollectionRequired";
/// `400`: an approver field or `submitterField` is not a single-valued `LOOKUP` to `users`.
pub const USER_FIELD_REQUIRED: &str = "userFieldRequired";
/// `400`: a field update names a field no process may write.
pub const FIELD_UPDATE_NOT_ALLOWED: &str = "fieldUpdateNotAllowed";
/// `400`: a field update names a field the writer could not write.
pub const FIELD_UPDATE_NOT_PERMITTED: &str = "fieldUpdateNotPermitted";

const IN_USE: &str = "IN_USE";
const CREDENTIALS: &str = "credentials";

/// The hooks of `approval-processes`.
pub struct ProcessHooks(pub(crate) Arc<Approvals>);

/// Whether `field` is a single-valued `LOOKUP` to `users`.
pub(crate) fn is_user_field(field: Option<&Field>) -> bool {
    field.is_some_and(|f| f.spec.type_key == "LOOKUP" && f.target() == Some("users") && f.companion_of.is_none())
}

/// Whether `field` is computed: no write sets it.
pub(crate) fn is_computed(field: &Field) -> bool {
    field.entry.computed
        || field.spec.formula.is_some()
        || field.spec.rollup.is_some()
        || field.spec.auto_number.is_some()
}

/// Whether no process may write `field` of `collection` (C12).
pub(crate) fn not_allowed(collection: &Collection, field: &Field) -> bool {
    let owner = collection
        .spec
        .owner
        .as_ref()
        .is_some_and(|owner| owner.field == field.name());
    let credential = field.target() == Some(CREDENTIALS)
        || field
            .key_reference()
            .is_some_and(|reference| reference.collection.as_deref() == Some(CREDENTIALS));
    let secret = field.spec.classification == Some(core_model::Classification::Secret);
    collection.spec.read_only
        || owner
        || field.audit
        || field.spec.server_only
        || field.spec.encrypted
        || field.companion_of.is_some()
        || collection.companions_of(field.name()).any(|c| c.spec.encrypted)
        || credential
        || secret
}

/// Kn-protocol's process schema, which `steps` and `fieldUpdates` must meet (C1, C2, C9).
const PROCESS_SCHEMA: &str = "https://schemas.kelta.io/kn-protocol/schemas/approvals/approval-process.v1.schema.json";

/// The shape errors of `steps` and `fieldUpdates`. A write through the API checks no `JSON`
/// field's `schema`, so the save check does, as a theme's does.
fn shapes(after: &Record) -> Vec<FieldError> {
    [
        ("steps", "#/properties/steps"),
        ("fieldUpdates", "#/$defs/fieldUpdates"),
        ("outcomeTransitions", "#/$defs/outcomeTransitions"),
    ]
    .into_iter()
    .filter_map(|(field, fragment)| after.get(field).filter(|v| !v.is_null()).map(|v| (field, fragment, v)))
    .flat_map(|(field, fragment, value)| theme::shape(field, &format!("{PROCESS_SCHEMA}{fragment}"), value))
    .collect()
}

fn max_items(field: &str, max: u64) -> FieldError {
    FieldError::new(field, "maxItems", format!("at most {max}"))
}

impl ProcessHooks {
    async fn check(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let Some(writer) = self.0.authority.writer(&context, tx).await? else {
            return Err(WriteError::Forbidden("A package ships no approval process".into()));
        };
        let mut errors = shapes(after);
        let Some(name) = text(after, "collection") else {
            return Ok(errors);
        };
        let Some(collection) = user_collection(&context, tx, name).await? else {
            errors.push(FieldError::new(
                "collection",
                USER_COLLECTION_REQUIRED,
                "an approval process is for a user collection",
            ));
            return Ok(errors);
        };
        if !errors.is_empty() {
            return Ok(errors);
        }
        let tenant = tx.tenant();
        // The shapes hold here; a missing `steps` is the field's `required`.
        let Ok(steps) = serde_json::from_value::<Vec<Step>>(after.get("steps").cloned().unwrap_or(Value::Null)) else {
            return Ok(errors);
        };
        let updates: FieldUpdates = match after.get("fieldUpdates") {
            None | Some(Value::Null) => FieldUpdates::default(),
            Some(value) => match serde_json::from_value(value.clone()) {
                Ok(updates) => updates,
                Err(_) => return Ok(errors),
            },
        };
        if name == "llm-calls"
            && after
                .get("fieldUpdates")
                .and_then(Value::as_object)
                .is_some_and(|updates| !updates.is_empty())
        {
            errors.push(FieldError::new(
                "fieldUpdates",
                "immutable",
                "An LLM review cannot edit the proposed answer",
            ));
        }
        let max_steps = self.0.limit(tenant, MAX_STEPS, 20).await;
        let max_approvers = self.0.limit(tenant, MAX_APPROVERS, 10).await;
        let max_updates = self.0.limit(tenant, MAX_FIELD_UPDATES, 50).await;
        let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        if count(steps.len()) > max_steps {
            errors.push(max_items("steps", max_steps));
        }
        let limits = FormulaOptions::resolve(&self.0.settings, tenant).await?.limits;
        let condition = |pointer: &str, expression: Option<&str>, errors: &mut Vec<FieldError>| {
            if let Some(expression) = expression.filter(|e| !e.trim().is_empty())
                && let Err(diagnostic) = rules::check_condition(&collection, expression, limits)
            {
                errors.push(rules::invalid(
                    pointer,
                    "The condition is not a BOOLEAN formula over the collection",
                    &[diagnostic],
                ));
            }
        };
        condition("condition", text(after, "condition"), &mut errors);
        let mut names = BTreeSet::new();
        for (i, step) in steps.iter().enumerate() {
            if !names.insert(step.name.as_str()) {
                errors.push(FieldError::new(
                    &format!("steps/{i}/name"),
                    "unique",
                    "step names are unique in a process",
                ));
            }
            if count(step.approvers.len()) > max_approvers {
                errors.push(max_items(&format!("steps/{i}/approvers"), max_approvers));
            }
            condition(&format!("steps/{i}/condition"), step.condition.as_deref(), &mut errors);
            for (j, approver) in step.approvers.iter().enumerate() {
                if let Some(field) = &approver.field
                    && !is_user_field(collection.field(field))
                {
                    errors.push(FieldError::new(
                        &format!("steps/{i}/approvers/{j}/field"),
                        USER_FIELD_REQUIRED,
                        "an approver field is a single-valued LOOKUP to users",
                    ));
                }
                // Kn-dev spec p10/10 R3: a reach entry names a relation and a subject field of
                // the right target.
                if let Some(relation) = &approver.reach
                    && let Some(error) = crate::reach::check_entry(
                        &context,
                        tx,
                        &collection,
                        &format!("steps/{i}/approvers/{j}"),
                        relation,
                        approver.subject.as_deref(),
                    )
                    .await?
                {
                    errors.push(error);
                }
            }
        }
        if let Some(field) = text(after, "submitterField").filter(|f| !f.is_empty())
            && !is_user_field(collection.field(field))
        {
            errors.push(FieldError::new(
                "submitterField",
                USER_FIELD_REQUIRED,
                "submitterField is a single-valued LOOKUP to users",
            ));
        }
        if count(updates.fields().count()) > max_updates {
            errors.push(max_items("fieldUpdates", max_updates));
        }
        let served = self.0.authority.collection(&writer, name)?;
        for outcome in Outcome::ALL {
            for (j, update) in updates.of(outcome).iter().enumerate() {
                let at = format!("fieldUpdates/{}/{j}", outcome.as_str());
                let Some(field) = collection.field(&update.field) else {
                    errors.push(FieldError::new(
                        &format!("{at}/field"),
                        "unknownAttribute",
                        "the collection has no such field",
                    ));
                    continue;
                };
                if collection.lifecycles.iter().any(|l| l.field == update.field) {
                    // Kn-dev spec p10/01 R13: a transition is the one writer of a bound field.
                    errors.push(FieldError::new(
                        &format!("{at}/field"),
                        core_metadata::lifecycles::TRANSITION_MANAGED,
                        "a lifecycle's field changes only through a transition: name it in outcomeTransitions",
                    ));
                    continue;
                }
                if is_computed(field) {
                    errors.push(FieldError::new(
                        &format!("{at}/field"),
                        "computed",
                        "a computed field is not written",
                    ));
                    continue;
                }
                if not_allowed(&collection, field) {
                    errors.push(FieldError::new(
                        &format!("{at}/field"),
                        FIELD_UPDATE_NOT_ALLOWED,
                        "an approval process does not write this field",
                    ));
                    continue;
                }
                let value = field.coerce(update.value.clone());
                let mut problems = Vec::new();
                check_value(field, &value, &mut problems);
                errors.extend(problems.into_iter().map(|mut problem| {
                    problem.field = Some(format!("{at}/value"));
                    problem
                }));
                let permitted = match &served {
                    Some(served) => self.0.authority.may_write(&writer, served, field.name())?,
                    None => false,
                };
                if !permitted {
                    errors.push(FieldError::new(
                        &format!("{at}/field"),
                        FIELD_UPDATE_NOT_PERMITTED,
                        "the writer could not write this field",
                    ));
                }
            }
        }
        // Kn-dev spec p10/01 R22: each named transition exists on the process's collection.
        let named: OutcomeTransitions = match after.get("outcomeTransitions") {
            None | Some(Value::Null) => OutcomeTransitions::default(),
            Some(value) => serde_json::from_value(value.clone()).unwrap_or_default(),
        };
        for outcome in Outcome::ALL {
            let Some(reference) = named.of(outcome) else { continue };
            let firing = core_metadata::lifecycles::Firing {
                lifecycle: Some(reference.lifecycle.clone()),
                transition: reference.transition.clone(),
                ..core_metadata::lifecycles::Firing::default()
            };
            let transition = core_metadata::lifecycles::resolve(&collection, &firing);
            if transition.is_err()
                || (name == "calculation-runs" && !transition.is_ok_and(|(_, transition)| transition.approval_only))
            {
                errors.push(FieldError::new(
                    &format!("outcomeTransitions/{}/transition", outcome.as_str()),
                    "reference",
                    format!(
                        "collection '{name}' has no active transition '{}' in lifecycle '{}'",
                        reference.transition, reference.lifecycle
                    ),
                ));
            }
        }
        Ok(errors)
    }
}

impl ValidatorHook for ProcessHooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { self.check(context, tx, after).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The save is checked on its own values against the collection's definition.
        Vec::new()
    }
}

impl DeleteGuard for ProcessHooks {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(id) = id_of(record, "id") else { return Ok(()) };
            let pending = approvals_store::pending_of_process(tx, id).await?;
            if pending == 0 {
                return Ok(());
            }
            Err(WriteError::Conflict {
                code: IN_USE,
                detail: format!(
                    "approval-processes '{}' has {pending} pending request(s)",
                    text(record, "name").unwrap_or_default()
                ),
                meta: Map::from_iter([("pendingRequests".to_owned(), json!(pending))]),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, REQUESTS, &["status", "process"])
    }
}

/// C4 and C12's guards on the definitions a pending request's pin names.
pub struct PinGuards;

fn pinned_in_use(what: String) -> WriteError {
    WriteError::Conflict {
        code: IN_USE,
        detail: format!("{what} is used by a pending approval request; end the request first"),
        meta: Map::new(),
    }
}

/// Whether a pin among `pins` names field `field`.
fn pins_name(pins: &[Value], field: &str) -> bool {
    pins.iter()
        .filter_map(|pin| serde_json::from_value::<Pinned>(pin.clone()).ok())
        .any(|pin| pin.fields().any(|f| f == field))
}

impl DeleteGuard for PinGuards {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if tx.tenant().is_none() {
                return Ok(());
            }
            match context.collection.name() {
                "collections" => {
                    let Some(name) = text(record, "name") else {
                        return Ok(());
                    };
                    if !approvals_store::pending_pins(tx, name).await?.is_empty() {
                        return Err(pinned_in_use(format!("collections '{name}'")));
                    }
                }
                _ => {
                    let (Some(field), Some(owner)) = (text(record, "name"), id_of(record, "collectionId")) else {
                        return Ok(());
                    };
                    let collections = system(&context, "collections")?;
                    let Some(collection) = store::find(tx, collections, owner, false).await? else {
                        return Ok(());
                    };
                    let Some(name) = text(&collection, "name") else {
                        return Ok(());
                    };
                    if pins_name(&approvals_store::pending_pins(tx, name).await?, field) {
                        return Err(pinned_in_use(format!("fields '{name}.{field}'")));
                    }
                }
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reviewed empty (kn-dev spec p3/11 B14): the guard reads pending requests as the
        // platform. Declaring them would close every field delete to each profile that cannot
        // read approval requests. Its `IN_USE` names only the caller's own field and a count.
        Vec::new()
    }
}

impl ValidatorHook for PinGuards {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(before) = before else { return Ok(Vec::new()) };
            let Some(owner) = text(after, "ownerField").filter(|f| !f.is_empty()) else {
                return Ok(Vec::new());
            };
            if text(before, "ownerField") == Some(owner) || tx.tenant().is_none() {
                return Ok(Vec::new());
            }
            let Some(name) = text(after, "name") else {
                return Ok(Vec::new());
            };
            let processes = system(&context, PROCESSES)?;
            let written = store::find_by(tx, processes, "collection", &json!(name))
                .await?
                .iter()
                .filter_map(|process| Pinned::of_process(process).ok())
                .any(|pin| pin.field_updates.fields().any(|f| f == owner));
            if written || pins_name(&approvals_store::pending_pins(tx, name).await?, owner) {
                return Err(WriteError::Conflict {
                    code: IN_USE,
                    detail: format!("an approval process writes {name}.{owner}; it cannot become the owner field"),
                    meta: Map::new(),
                });
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Every writer of `collections` reads processes (kn-dev spec p3/11 B15). The pending
        // requests are read as the platform and not declared (B14): declaring them would make
        // `ownerField` read-only to each definer. Its `IN_USE` names only the caller's own field.
        StoredRead::each(
            &Trigger::Field("ownerField".into()),
            PROCESSES,
            &["collection", "fieldUpdates"],
        )
    }
}
