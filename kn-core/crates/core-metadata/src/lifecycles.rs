//! Lifecycles (kn-dev spec p10/01): the `lifecycles` collection's write hooks, the transition
//! engine and the stage trail.
//!
//! A lifecycle binds a collection's picklist field to a graph of states and named transitions.
//! It belongs to its collection's definition, as a seal rule does: [`core_storage::definition`]
//! loads the active ones with the definition, so they change with `ConfigChanged` deliveries only
//! (CLAUDE.md rule 3), and every write bumps the definition version. The compiled guards are held
//! by that version. A security path (`.github/security-paths.yaml`).
//!
//! While a lifecycle is active its field changes only through a transition: stage 4b of the write
//! pipeline ([`managed`]) refuses every other write, and the one writer is [`fire`], which writes
//! the record through the pipeline, the stage trail's row and the events in one transaction.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use core_formula::{CompiledFormula, Diagnostic, Environment};
use core_model::{Collection, Lifecycle, Need, Transition};
use core_outbox::Event;
use core_storage::definition;
use futures::{FutureExt as _, future::BoxFuture};
use kn_audit::Target;
use kn_db::TenantId;
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, PendingReceipt, Subject};
use kn_settings::Settings;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{tenant_tx, text};
use crate::error::{FieldError, VALIDATION_FAILED, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{
    DeleteEffect, DeleteGuard, EffectHook, GuardedWrite, HookContext, HooksBuilder, LifecycleHook, StoredRead, Trigger,
    ValidatorHook,
};
use crate::pipeline::{Pipeline, Request, Transitioning, Written};
use crate::rules::{compile_rule, invalid, stored_limits};
use crate::store::{self, Record, Tx};

pub use core_model::{LIFECYCLES, RECORD_TRANSITIONS};

/// The hook name in the binding snapshot.
pub const NAME: &str = "lifecycles";
/// The option check's name in the binding snapshot.
pub const OPTIONS_NAME: &str = "lifecycle-options";
/// The audit hook's name in the binding snapshot.
pub const AUDIT_NAME: &str = "lifecycle-audit";
/// `409`: the record is not in a state the transition leaves (R18).
pub const TRANSITION_NOT_ALLOWED: &str = "TRANSITION_NOT_ALLOWED";
/// `422`: the transition's guard is false (R15).
pub const TRANSITION_GUARD_FAILED: &str = "TRANSITION_GUARD_FAILED";
/// `409`: the guard could not be evaluated, so the transition is refused (R30).
pub const TRANSITION_GUARD_ERROR: &str = "TRANSITION_GUARD_ERROR";
/// `400` at the bound field: it changes only through a transition (R11).
pub const TRANSITION_MANAGED: &str = "transitionManaged";
/// `400` at `field`: it cannot be a lifecycle's field (R2).
pub const LIFECYCLE_FIELD: &str = "lifecycleField";
/// `400`: a state is not as the picklist and the graph need it (R3, R9).
pub const LIFECYCLE_STATE: &str = "lifecycleState";
/// `400`: a transition is not well formed (R4).
pub const LIFECYCLE_TRANSITION: &str = "lifecycleTransition";
/// `400`: a system collection takes no lifecycle (R1).
pub const SYSTEM_COLLECTION: &str = "systemCollection";
/// The audit event of a lifecycle's write (R32).
pub const CHANGED: &str = "lifecycle.changed";
/// The event type of a firing (R20).
pub const TRANSITIONED: &str = "record.transitioned";
/// The settings of the limits (C7) and their seeded defaults.
pub const MAX_PER_COLLECTION: &str = "lifecycles.max-per-collection";
/// See [`MAX_PER_COLLECTION`].
pub const MAX_STATES: &str = "lifecycles.max-states";
/// See [`MAX_PER_COLLECTION`].
pub const MAX_TRANSITIONS: &str = "lifecycles.max-transitions";
/// The bound of a state's in-use count (R10).
pub const IN_USE_COUNT_CAP: &str = "lifecycles.in-use-count-cap";
/// The rows of a list that may carry `meta.transitions` (R19).
pub const MAX_LIST_TRANSITIONS: &str = "lifecycles.max-list-transitions";
/// The age in days after which transition records go; `0` keeps them (R27).
pub const TRANSITION_RETENTION_DAYS: &str = "lifecycles.transition-retention-days";
const DEFAULT_MAX_PER_COLLECTION: u64 = 5;
const DEFAULT_MAX_STATES: u64 = 50;
const DEFAULT_MAX_TRANSITIONS: u64 = 200;
const DEFAULT_IN_USE_COUNT_CAP: u64 = 10_000;
/// The plans a process holds before it starts over: each is one collection version.
const MAX_PLANS: usize = 4096;

// ---- The bound field (stage 4b) ---------------------------------------------------------------

/// Whether `request` is the firing that writes `field` of `collection` (R16).
pub(crate) fn fires(request: &Request<'_>, collection: &Collection, field: &str) -> bool {
    request.transition().is_some_and(|fired| {
        collection
            .lifecycles
            .iter()
            .any(|lifecycle| lifecycle.name == fired.lifecycle && lifecycle.field == field)
    })
}

fn managed_error(lifecycle: &Lifecycle) -> FieldError {
    FieldError::new(
        &lifecycle.field,
        TRANSITION_MANAGED,
        format!(
            "Field '{}' is managed by lifecycle '{}' and changes only through a transition",
            lifecycle.field, lifecycle.name
        ),
    )
}

/// Stage 4b (R11, R12): `body` may not change a lifecycle's field but through the transition
/// `request` fires. A value equal to the stored one is no change and is dropped; a create may
/// name one of the lifecycle's `createStates`, and a blank value is the initial state's turn.
///
/// # Errors
/// `400 transitionManaged` at the field, for every lifecycle the write breaks.
pub(crate) fn managed(
    request: &Request<'_>,
    collection: &Collection,
    body: &mut Record,
    stored: Option<&Record>,
    normalized: &dyn Fn(&str, &Value) -> Value,
) -> Result<(), WriteError> {
    let mut refused = Vec::new();
    for lifecycle in &collection.lifecycles {
        let Some(sent) = body.get(&lifecycle.field) else {
            continue;
        };
        if fires(request, collection, &lifecycle.field)
            && request.transition().is_some_and(|t| t.lifecycle == lifecycle.name)
        {
            continue;
        }
        let value = normalized(&lifecycle.field, sent);
        let blank = value.is_null() || value.as_str() == Some("");
        match stored {
            Some(stored) => {
                if value == *stored.get(&lifecycle.field).unwrap_or(&Value::Null) {
                    body.remove(&lifecycle.field);
                } else {
                    refused.push(managed_error(lifecycle));
                }
            }
            None if blank => {
                body.remove(&lifecycle.field);
            }
            None => {
                let allowed = value
                    .as_str()
                    .is_some_and(|state| lifecycle.create_states.iter().any(|s| s == state));
                if !allowed {
                    refused.push(managed_error(lifecycle));
                }
            }
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        refused.sort_by(|a, b| a.field.cmp(&b.field));
        Err(WriteError::Validation(refused))
    }
}

/// R12: a create that names no state takes each lifecycle's initial one.
pub(crate) fn initial(collection: &Collection, body: &mut Record) {
    for lifecycle in &collection.lifecycles {
        body.entry(lifecycle.field.clone())
            .and_modify(|value| {
                if value.is_null() || value.as_str() == Some("") {
                    *value = Value::String(lifecycle.initial_state.clone());
                }
            })
            .or_insert_with(|| Value::String(lifecycle.initial_state.clone()));
    }
}

// ---- Firing -------------------------------------------------------------------------------------

/// What a firing asks (R14): the body of `POST /api/record-transitions`, parsed.
#[derive(Clone, Debug, Default)]
pub struct Firing {
    /// The lifecycle, when the transition's name is ambiguous.
    pub lifecycle: Option<String>,
    /// The transition's name.
    pub transition: String,
    /// The statement.
    pub reason: Option<String>,
    /// The date the move takes effect, `YYYY-MM-DD`.
    pub effective_date: Option<String>,
    /// The `inputs` it sets.
    pub fields: Record,
}

/// The lifecycle and transition `firing` names on `collection` (R14, R15 step 1).
///
/// # Errors
/// `400 reference` at `/data/attributes/transition`, or `400 required` at `lifecycle` when the
/// name is ambiguous.
pub fn resolve<'c>(collection: &'c Collection, firing: &Firing) -> Result<(&'c Lifecycle, &'c Transition), WriteError> {
    let mut found: Vec<(&Lifecycle, &Transition)> = collection
        .lifecycles
        .iter()
        .filter(|l| firing.lifecycle.as_deref().is_none_or(|name| l.name == name))
        .filter_map(|l| l.transition(&firing.transition).map(|t| (l, t)))
        .collect();
    match found.len() {
        0 => Err(WriteError::field(FieldError::new(
            "transition",
            "reference",
            format!(
                "Collection '{}' has no active transition '{}'",
                collection.name(),
                firing.transition
            ),
        ))),
        1 => Ok(found.remove(0)),
        _ => Err(WriteError::field(FieldError::new(
            "lifecycle",
            "required",
            "Several lifecycles of the collection have this transition: name the lifecycle",
        ))),
    }
}

/// The transitions of `lifecycle` a record in `state` may take whose permission `holds` (names).
pub fn allowed<'l>(
    lifecycle: &'l Lifecycle,
    state: &str,
    holds: &dyn Fn(&str) -> bool,
    approval: bool,
) -> Vec<&'l Transition> {
    lifecycle
        .transitions
        .iter()
        .filter(|t| t.from.iter().any(|from| from == state))
        .filter(|t| approval || !t.approval_only)
        .filter(|t| approval || t.permission.as_deref().is_none_or(holds))
        .collect()
}

/// The `meta.transitions` of a record read (R19): for each lifecycle, the state and the
/// transitions a caller may fire now. `may_edit` is the caller's `edit` on the record, `holds` the
/// held-permission fact, `guards` each guard on the stored record (a guard that errors is false).
/// An `approvalOnly` transition is listed with its flag, whatever the caller holds.
pub fn listing(
    collection: &Collection,
    record: &Record,
    may_edit: bool,
    holds: &dyn Fn(&str) -> bool,
    guards: &BTreeMap<(String, String), bool>,
) -> Vec<Value> {
    collection
        .lifecycles
        .iter()
        .map(|lifecycle| {
            let state = record.get(&lifecycle.field).and_then(Value::as_str).unwrap_or_default();
            let available: Vec<Value> = lifecycle
                .transitions
                .iter()
                .filter(|_| may_edit)
                .filter(|t| t.from.iter().any(|from| from == state))
                .filter(|t| t.approval_only || t.permission.as_deref().is_none_or(holds))
                .filter(|t| {
                    guards
                        .get(&(lifecycle.name.clone(), t.name.clone()))
                        .copied()
                        .unwrap_or(true)
                })
                .map(|t| {
                    json!({
                        "name": t.name,
                        "displayName": t.display_name,
                        "to": t.to,
                        "reason": t.reason.as_str(),
                        "effectiveDate": t.effective_date.as_str(),
                        "inputs": t.inputs,
                        "approvalOnly": t.approval_only,
                    })
                })
                .collect();
            json!({
                "lifecycle": lifecycle.name,
                "field": lifecycle.field,
                "state": state,
                "available": available,
            })
        })
        .collect()
}

fn conflict(code: &'static str, detail: String, meta: Map<String, Value>) -> WriteError {
    WriteError::Conflict { code, detail, meta }
}

/// R15 steps 5 to 7 on the locked record `before`: the state, the permission, the statement, the
/// date and the inputs. The first failure answers.
///
/// # Errors
/// `409 TRANSITION_NOT_ALLOWED`, `403 FORBIDDEN`, or `400` at the pointer.
pub fn admit(
    request: &Request<'_>,
    collection: &Collection,
    lifecycle: &Lifecycle,
    transition: &Transition,
    before: &Record,
    firing: &Firing,
    approval: bool,
) -> Result<(), WriteError> {
    let state = before.get(&lifecycle.field).and_then(Value::as_str).unwrap_or_default();
    let holds = |permission: &str| request.holds(collection.name(), permission);
    if !transition.from.iter().any(|from| from == state) || (transition.approval_only && !approval) {
        let names: Vec<&str> = if transition.approval_only && !approval && transition.from.iter().any(|f| f == state) {
            Vec::new()
        } else {
            allowed(lifecycle, state, &holds, approval)
                .iter()
                .map(|t| t.name.as_str())
                .collect()
        };
        let mut meta = Map::new();
        meta.insert("state".into(), json!(state));
        meta.insert("transition".into(), json!(transition.name));
        meta.insert("allowedTransitions".into(), json!(names));
        let detail = if transition.approval_only && !approval {
            format!("Transition '{}' is fired by an approval only", transition.name)
        } else {
            format!("Transition '{}' does not leave state '{state}'", transition.name)
        };
        return Err(conflict(TRANSITION_NOT_ALLOWED, detail, meta));
    }
    if !approval
        && let Some(permission) = &transition.permission
        && !holds(permission)
    {
        // R16: never says which permission would pass.
        return Err(WriteError::Forbidden(format!(
            "You may not fire transition '{}'",
            transition.name
        )));
    }
    let mut errors = Vec::new();
    let need = |field: &str, need: Need, given: bool, errors: &mut Vec<FieldError>| match (need, given) {
        (Need::Required, false) => errors.push(FieldError::new(field, "required", format!("{field} is required"))),
        (Need::None, true) => errors.push(FieldError::new(
            field,
            "unknownAttribute",
            format!("Transition '{}' takes no {field}", transition.name),
        )),
        _ => {}
    };
    need("reason", transition.reason, firing.reason.is_some(), &mut errors);
    need(
        "effectiveDate",
        transition.effective_date,
        firing.effective_date.is_some(),
        &mut errors,
    );
    for name in firing.fields.keys() {
        if !transition.inputs.iter().any(|input| input == name) {
            errors.push(FieldError::new(
                &format!("fields/{name}"),
                "unknownAttribute",
                format!("Field '{name}' is not an input of transition '{}'", transition.name),
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(WriteError::Validation(errors))
    }
}

/// The body of the firing's write (R17): the bound field, the fixed `set` changes, then the inputs.
pub fn body(lifecycle: &Lifecycle, transition: &Transition, firing: &Firing) -> Record {
    let mut body = Record::new();
    for (field, value) in &transition.set {
        body.insert(field.clone(), value.clone());
    }
    for (field, value) in &firing.fields {
        body.insert(field.clone(), value.clone());
    }
    body.insert(lifecycle.field.clone(), Value::String(transition.to.clone()));
    body
}

/// A transition record's values, before the insert (R25).
struct Row<'a> {
    collection: &'a str,
    record: &'a Record,
    lifecycle: &'a str,
    transition: Option<&'a str>,
    from: Option<&'a str>,
    to: &'a str,
    reason: Option<&'a str>,
    effective_date: Option<&'a str>,
    version: Option<i64>,
}

/// The data of `record.transitioned` (R20): no free text.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransitionedData {
    collection: String,
    record_id: String,
    lifecycle: String,
    transition: String,
    from_state: String,
    to_state: String,
    transition_id: String,
    effective_date: Option<String>,
    actor: Option<String>,
    change_source: &'static str,
}

fn node_of(record: &Record) -> Option<Uuid> {
    record
        .get(core_model::tree::ORG_NODE_FIELD)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
}

/// Writes one transition record in the write's transaction (R17, R25). Its id.
async fn insert(tx: &mut Tx<'_, '_>, request: &Request<'_>, row: &Row<'_>) -> Result<(Uuid, Option<Uuid>), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a transition record needs a tenant".into()))?;
    let id = Uuid::now_v7();
    let record_id: Uuid = row
        .record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| WriteError::Internal("a transition's record has no id".into()))?;
    let node = node_of(row.record).unwrap_or_else(|| tenant.as_uuid());
    let actor = request.stamp(tenant);
    sqlx::query(
        "INSERT INTO record_transition (id, tenant_id, org_node_id, collection_name, record_id, lifecycle, \
         transition, from_state, to_state, reason, effective_date, record_version, change_source, actor_id, \
         flow_run_id, approval_request_id, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::date, $12, $13, $14, $15, $16, $14, $14)",
    )
    .bind(id)
    .bind(tenant.as_uuid())
    .bind(node)
    .bind(row.collection)
    .bind(record_id)
    .bind(row.lifecycle)
    .bind(row.transition)
    .bind(row.from)
    .bind(row.to)
    .bind(row.reason)
    .bind(row.effective_date)
    .bind(row.version.and_then(|v| i32::try_from(v).ok()))
    .bind(request.data_change_source().as_str())
    .bind(actor)
    .bind(request.flow_run())
    .bind(request.approval_request())
    .execute(tenant_tx(tx)?.conn())
    .await
    .map_err(kn_db::DbError::from)?;
    Ok((id, actor))
}

/// R12: the first row of each lifecycle of a record just created.
pub(crate) async fn created(
    _pipeline: &Pipeline,
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    collection: &Collection,
    stored: &Record,
) -> Result<(), WriteError> {
    for lifecycle in &collection.lifecycles {
        let Some(state) = stored.get(&lifecycle.field).and_then(Value::as_str) else {
            continue;
        };
        let row = Row {
            collection: collection.name(),
            record: stored,
            lifecycle: &lifecycle.name,
            transition: None,
            from: None,
            to: state,
            reason: None,
            effective_date: None,
            version: None,
        };
        insert(tx, request, &row).await?;
    }
    Ok(())
}

/// The transition record a firing wrote, as the answer serves it (R14, R25).
#[derive(Clone, Debug)]
pub struct FiredRow {
    /// The transition record's id.
    pub id: Uuid,
    /// The subject record's collection.
    pub collection: String,
    /// The subject record's id.
    pub record_id: String,
    /// The lifecycle's name.
    pub lifecycle: String,
    /// The transition's name.
    pub transition: String,
    /// The state left.
    pub from_state: String,
    /// The state entered.
    pub to_state: String,
    /// The statement.
    pub reason: Option<String>,
    /// The date the move takes effect.
    pub effective_date: Option<String>,
    /// The record version the write made.
    pub record_version: Option<i64>,
    /// How the write arrived.
    pub change_source: &'static str,
    /// The acting user.
    pub actor: Option<Uuid>,
    /// The flow run, when a flow fired it.
    pub flow_run: Option<Uuid>,
    /// The approval request, when its outcome fired it.
    pub approval_request: Option<Uuid>,
}

/// What a firing returns: the record's write and the transition record.
#[derive(Debug)]
pub struct Fired {
    /// The record's write.
    pub written: Written,
    /// The transition record.
    pub row: FiredRow,
}

/// Fires `firing` on record `id` (R14 to R17, R20): the record's write through every stage with the
/// guard at stage 8a, the transition record and `record.transitioned`, in `tx`.
///
/// `precondition` is the route's own stale-write check (`If-Match`, the row scope), judged on the
/// locked record after the seal and the lock and before the transition's own checks (R15 step 4).
/// `approval` is an approval outcome's firing (R22): its permission is not required and an
/// `approvalOnly` transition is admitted.
///
/// # Errors
/// The first refusal, as [`WriteError`].
#[allow(clippy::too_many_arguments)]
pub async fn fire(
    pipeline: &Pipeline,
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    collection: &Collection,
    id: Uuid,
    firing: &Firing,
    approval: bool,
    precondition: &(dyn Fn(&Record) -> Result<(), WriteError> + Send + Sync),
) -> Result<Fired, WriteError> {
    let (lifecycle, transition) = resolve(collection, firing)?;
    let from = Mutex::new(String::new());
    let check = |before: &Record| {
        precondition(before)?;
        admit(request, collection, lifecycle, transition, before, firing, approval)?;
        *from.lock().unwrap_or_else(PoisonError::into_inner) = before
            .get(&lifecycle.field)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(())
    };
    let firing_request = request.transitioning(Transitioning {
        lifecycle: &lifecycle.name,
        transition: &transition.name,
    });
    let mut written = pipeline
        .update_if(
            tx,
            &firing_request,
            collection,
            id,
            body(lifecycle, transition, firing),
            crate::protection::Protected::default(),
            &check,
        )
        .await?;
    let from = from.into_inner().unwrap_or_else(PoisonError::into_inner);
    let row = Row {
        collection: collection.name(),
        record: &written.record,
        lifecycle: &lifecycle.name,
        transition: Some(&transition.name),
        from: Some(&from),
        to: &transition.to,
        reason: firing.reason.as_deref(),
        effective_date: firing.effective_date.as_deref(),
        version: written.version,
    };
    let (row_id, actor) = insert(tx, &firing_request, &row).await?;
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a firing needs a tenant".into()))?;
    let record_id = written
        .record
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let event = Event {
        subject: Subject::new(format!("kelta.record.transitioned.{tenant}.{}", collection.name()))
            .map_err(|e| WriteError::Internal(e.to_string()))?,
        key: PartitionKey::new([tenant.to_string(), collection.name().to_owned(), record_id.clone()]),
        event_type: TRANSITIONED,
        org_node: node_of(&written.record),
        payload: TransitionedData {
            collection: collection.name().to_owned(),
            record_id,
            lifecycle: lifecycle.name.clone(),
            transition: transition.name.clone(),
            from_state: from.clone(),
            to_state: transition.to.clone(),
            transition_id: row_id.to_string(),
            effective_date: firing.effective_date.clone(),
            actor: actor.map(|a| a.to_string()),
            change_source: firing_request.data_change_source().as_str(),
        },
    };
    let context = EventContext {
        correlation_id: request.correlation_id.map(str::to_owned),
        user_id: actor,
        org_node: None,
    };
    let receipt = pipeline
        .emitter()
        .emit(tenant_tx(tx)?, &context, event)
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    written.pending.push(receipt);
    let row = FiredRow {
        id: row_id,
        collection: collection.name().to_owned(),
        record_id: written
            .record
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        lifecycle: lifecycle.name.clone(),
        transition: transition.name.clone(),
        from_state: from,
        to_state: transition.to.clone(),
        reason: firing.reason.clone(),
        effective_date: firing.effective_date.clone(),
        record_version: written.version,
        change_source: firing_request.data_change_source().as_str(),
        actor,
        flow_run: firing_request.flow_run(),
        approval_request: firing_request.approval_request(),
    };
    Ok(Fired { written, row })
}

// ---- Guards (stage 8a) ------------------------------------------------------------------------

/// One version of a collection's guards, compiled.
#[derive(Debug)]
struct Plan {
    /// The collection's formulas with each guard as a private root.
    formulas: CollectionFormulas,
    /// `(lifecycle, transition)` to the guard's root.
    roots: BTreeMap<(String, String), String>,
    /// The fields the guards read as prior values.
    priors: BTreeSet<String>,
}

impl Plan {
    fn compile(collection: &Collection) -> Result<Self, WriteError> {
        let limits = stored_limits();
        let defect = |cause: String| {
            WriteError::Internal(format!(
                "collection {}: a stored guard does not compile: {cause}",
                collection.name()
            ))
        };
        let formulas = CollectionFormulas::compile(collection, limits)
            .map_err(|problems| defect(format!("{} formula problem(s)", problems.len())))?;
        let mut programs: Vec<(String, CompiledFormula)> = Vec::new();
        let mut roots = BTreeMap::new();
        let mut priors = BTreeSet::new();
        for (l, lifecycle) in collection.lifecycles.iter().enumerate() {
            for (t, transition) in lifecycle.transitions.iter().enumerate() {
                let Some(guard) = &transition.guard else { continue };
                let program = compile_rule(&formulas, guard, limits).map_err(|e| defect(e.code))?;
                priors.extend(program.prior_refs().iter().cloned());
                let mut root = format!("_kn_guard_{l}_{t}");
                while formulas.schema().contains_key(&root) {
                    root.push('_');
                }
                programs.push((root.clone(), program));
                roots.insert((lifecycle.name.clone(), transition.name.clone()), root);
            }
        }
        Ok(Self {
            formulas: formulas.with_roots(programs),
            roots,
            priors,
        })
    }
}

/// What a guard's result decides (R15, R30): true passes, false or null is `422
/// TRANSITION_GUARD_FAILED` with the author's message, and an evaluation error or a missing
/// result fails closed as `409 TRANSITION_GUARD_ERROR`. Nothing here carries a field value.
fn judge(
    lifecycle: &str,
    transition: &Transition,
    result: Option<&Result<Value, Diagnostic>>,
) -> Result<(), WriteError> {
    let mut meta = Map::new();
    meta.insert("lifecycle".into(), json!(lifecycle));
    meta.insert("transition".into(), json!(transition.name));
    match result {
        Some(Ok(Value::Bool(true))) => Ok(()),
        Some(Ok(Value::Bool(false) | Value::Null)) => Err(WriteError::Rule(vec![FieldError {
            field: None,
            code: Some(TRANSITION_GUARD_FAILED.to_owned()),
            message: transition
                .guard_message
                .clone()
                .unwrap_or_else(|| format!("The guard of transition '{}' is not met", transition.name)),
            meta,
        }])),
        // R30: fail closed, naming the lifecycle and transition, never a value.
        _ => Err(conflict(
            TRANSITION_GUARD_ERROR,
            format!(
                "The guard of transition '{}' of lifecycle '{lifecycle}' could not be evaluated",
                transition.name
            ),
            meta,
        )),
    }
}

/// Stage 8a's guard (R5, R16, R30), bound to every collection.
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

    /// Each requested guard on `after`, with `before` as the prior value: the value, or the
    /// diagnostic of the failure.
    async fn evaluate(
        &self,
        collection: &Collection,
        tenant: Option<TenantId>,
        before: &Record,
        after: &Record,
        only: Option<(&str, &str)>,
    ) -> Result<BTreeMap<(String, String), Result<Value, Diagnostic>>, WriteError> {
        let plan = self.plan(collection)?;
        let running: Vec<(&(String, String), &String)> = plan
            .roots
            .iter()
            .filter(|(key, _)| only.is_none_or(|(l, t)| key.0 == l && key.1 == t))
            .collect();
        if running.is_empty() {
            return Ok(BTreeMap::new());
        }
        let options = FormulaOptions::resolve(&self.settings, tenant).await?;
        let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
            .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
        let requested: BTreeSet<String> = running.iter().map(|(_, root)| (*root).clone()).collect();
        let mut record = after.clone();
        for field in &plan.priors {
            let stored = before.get(field).cloned().unwrap_or(Value::Null);
            record.insert(format!("{}{field}", core_formula::PRIOR_PREFIX), stored);
        }
        let results = plan
            .formulas
            .evaluate(&record, Some(&requested), |_| true, &environment, options.limits);
        Ok(running
            .into_iter()
            .map(|(key, root)| {
                let result = match results.errors.get(root) {
                    Some(error) => Err(error.clone()),
                    None => Ok(results.values.get(root).cloned().unwrap_or(Value::Null)),
                };
                (key.clone(), result)
            })
            .collect())
    }
}

/// Serialize calculation lifecycle edits with run transitions.
pub async fn lock_calculation_stages(tx: &mut kn_db::TenantTx<'_>) -> Result<(), WriteError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || '/calculation-stages', 0))")
        .bind(tx.tenant().as_uuid().to_string())
        .execute(tx.conn())
        .await
        .map_err(kn_db::DbError::from)?;
    Ok(())
}

/// Enforce a lifecycle guard for a host-owned record whose writer has built its before and after images.
pub async fn host_guard(
    settings: &Settings,
    tenant: TenantId,
    collection: &Collection,
    lifecycle: &Lifecycle,
    transition: &Transition,
    before: &Record,
    after: &Record,
) -> Result<(), WriteError> {
    if transition.guard.is_none() {
        return Ok(());
    }
    let mut collection = collection.clone();
    collection.lifecycles = vec![lifecycle.clone()];
    let key = (lifecycle.name.clone(), transition.name.clone());
    let evaluated = Stage::new(settings.clone())
        .evaluate(&collection, Some(tenant), before, after, Some((&key.0, &key.1)))
        .await?;
    judge(&lifecycle.name, transition, evaluated.get(&key))
}

impl LifecycleHook for Stage {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tenant: Option<TenantId>,
        write: GuardedWrite<'a>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let collection = context.collection;
            let Some(transition) = collection
                .lifecycles
                .iter()
                .find(|l| l.name == write.lifecycle)
                .and_then(|l| l.transition(write.transition))
            else {
                return Ok(());
            };
            if transition.guard.is_none() {
                return Ok(());
            }
            let key = (write.lifecycle.to_owned(), write.transition.to_owned());
            let results = self
                .evaluate(
                    collection,
                    tenant,
                    write.before,
                    write.after,
                    Some((write.lifecycle, write.transition)),
                )
                .await?;
            judge(write.lifecycle, transition, results.get(&key))
        }
        .boxed()
    }

    fn guards<'a>(
        &'a self,
        collection: &'a Collection,
        tenant: Option<TenantId>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<BTreeMap<(String, String), bool>, WriteError>> {
        async move {
            let mut all = BTreeMap::new();
            if collection.lifecycles.is_empty() {
                return Ok(all);
            }
            // R19: a guard that errors counts false; a transition with no guard is true.
            let results = self.evaluate(collection, tenant, record, record, None).await?;
            for lifecycle in &collection.lifecycles {
                for transition in &lifecycle.transitions {
                    let key = (lifecycle.name.clone(), transition.name.clone());
                    let open = match results.get(&key) {
                        None => true,
                        Some(Ok(Value::Bool(true))) => true,
                        Some(_) => false,
                    };
                    all.insert(key, open);
                }
            }
            Ok(all)
        }
        .boxed()
    }
}

// ---- The `lifecycles` collection's write hooks --------------------------------------------------

/// The save hooks of `lifecycles`.
struct Rules {
    settings: Settings,
}

/// The option check of `fields` and `global-picklists` (R2): an option a state names is retired,
/// never removed.
struct Options;

/// The audit hook of `lifecycles` (R32).
#[derive(Debug, Default)]
struct Audit;

/// Binds the save hooks, the audit and the guard stage.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let rules = Arc::new(Rules {
        settings: settings.clone(),
    });
    let audit = Arc::new(Audit);
    let options = Arc::new(Options);
    builder
        .validator("fields", OPTIONS_NAME, options.clone())
        .validator("global-picklists", OPTIONS_NAME, options)
        .validator(LIFECYCLES, NAME, rules.clone())
        .effect(LIFECYCLES, NAME, rules.clone())
        .delete_effect(LIFECYCLES, NAME, rules.clone())
        .delete_guard(LIFECYCLES, NAME, rules)
        .effect(LIFECYCLES, AUDIT_NAME, audit.clone())
        .delete_guard(LIFECYCLES, AUDIT_NAME, audit)
        .lifecycle_every(NAME, Arc::new(Stage::new(settings.clone())))
}

fn objects(record: &Record, name: &str) -> Option<Vec<Map<String, Value>>> {
    match record.get(name) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(|i| i.as_object().cloned()).collect(),
        Some(_) => None,
    }
}

fn strings(record: &Record, name: &str) -> Option<Vec<String>> {
    match record.get(name) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(|item| item.as_str().map(str::to_owned)).collect(),
        Some(_) => None,
    }
}

/// The active option values of a picklist spec (R3).
fn options(picklist: Option<&Value>) -> Vec<(String, bool)> {
    picklist
        .and_then(|p| p.get("values"))
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|v| {
                    Some((
                        v.get("value")?.as_str()?.to_owned(),
                        v.get("active").and_then(Value::as_bool).unwrap_or(true),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// R9: the states no path from `initial` or a create state reaches.
pub fn unreachable(
    states: &[String],
    initial: &str,
    create: &[String],
    transitions: &[(Vec<String>, String)],
) -> Vec<String> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = std::iter::once(initial)
        .chain(create.iter().map(String::as_str))
        .collect();
    while let Some(state) = stack.pop() {
        if !seen.insert(state) {
            continue;
        }
        for (from, to) in transitions {
            if from.iter().any(|f| f == state) {
                stack.push(to);
            }
        }
    }
    states.iter().filter(|s| !seen.contains(s.as_str())).cloned().collect()
}

/// R10: `409 IN_USE` naming the state and a bounded count of the records that hold it.
fn in_use(state: &str, held: usize, cap: i64) -> WriteError {
    let capped = i64::try_from(held).unwrap_or(i64::MAX) > cap;
    let count = if capped {
        cap
    } else {
        i64::try_from(held).unwrap_or(cap)
    };
    let mut meta = Map::new();
    meta.insert("state".into(), json!(state));
    meta.insert("count".into(), json!(count));
    meta.insert("countCapped".into(), json!(capped));
    conflict(
        crate::guards::references::IN_USE,
        format!("{count} record(s) hold the state '{state}'"),
        meta,
    )
}

fn at(pointer: &str, code: &str, detail: impl Into<String>) -> FieldError {
    FieldError::new(pointer, code, detail)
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
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(Vec::new());
            }
            let name = text(after, "collection").unwrap_or_default().to_owned();
            let calculation = name == "calculation-runs";
            if before.and_then(|record| text(record, "collection")) == Some("calculation-runs") && !calculation {
                return Ok(vec![at("collection", "lifecycleEngineStage", "The calculation lifecycle cannot be moved")]);
            }
            if calculation {
                lock_calculation_stages(tenant_tx(tx)?).await?;
            }
            if !calculation && context.registry.get(&name).is_some() {
                return Ok(vec![at(
                    "collection",
                    SYSTEM_COLLECTION,
                    "Lifecycles apply to user collections only",
                )]);
            }
            let host = match tx.tenant() {
                Some(tenant) => context.pipeline.host_data(tenant).await,
                None => None,
            };
            let (resolved, formulas, lifecycles) = if calculation {
                let collection = context.registry.get(&name)
                    .ok_or_else(|| WriteError::Internal("calculation runs are not registered".to_owned()))?;
                let formulas = CollectionFormulas::compile(collection, stored_limits())
                    .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
                let lifecycles = definition::stored_lifecycles(tenant_tx(tx)?, &name).await?;
                (Some(collection.clone()), formulas, lifecycles)
            } else {
                let Some(mut user) = definition::load_by_name(tenant_tx(tx)?, &name, false).await? else {
                    return Ok(vec![at("collection", "reference", format!("Collection '{name}' does not exist"))]);
                };
                let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                user.field_types = catalog.entries().cloned().collect();
                let formulas = CollectionFormulas::compile_user_with(&user, context.registry, stored_limits(), host.as_ref())
                    .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
                (user.resolve(context.registry).ok(), formulas, user.lifecycles)
            };
            let view = self
                .settings
                .tenant(
                    tx.tenant()
                        .ok_or_else(|| WriteError::Internal("a lifecycle needs a tenant".into()))?,
                )
                .await
                .map_err(|_| WriteError::Internal("lifecycle settings unavailable".to_owned()))?;
            let (max_per, max_states, max_transitions) = (
                view.u64_or(MAX_PER_COLLECTION, DEFAULT_MAX_PER_COLLECTION),
                view.u64_or(MAX_STATES, DEFAULT_MAX_STATES),
                view.u64_or(MAX_TRANSITIONS, DEFAULT_MAX_TRANSITIONS),
            );
            let field_name = text(after, "field").unwrap_or_default().to_owned();
            let active = after.get("active").and_then(Value::as_bool).unwrap_or(true);
            if active {
                let own = text(after, "name");
                let others: Vec<&Lifecycle> = lifecycles
                    .iter()
                    .filter(|l| Some(l.name.as_str()) != own)
                    .collect();
                if others.iter().any(|l| l.field == field_name) {
                    return Err(conflict(
                        "UNIQUE_VIOLATION",
                        format!("Field '{field_name}' is already bound by an active lifecycle"),
                        Map::new(),
                    ));
                }
                if u64::try_from(others.len()).unwrap_or(u64::MAX) >= max_per
                    && before.is_none_or(|b| b.get("active") != Some(&Value::Bool(true)))
                {
                    return Err(conflict(
                        "LIFECYCLE_LIMIT",
                        format!("A collection can hold at most {max_per} active lifecycles"),
                        Map::from_iter([("limit".to_owned(), json!(max_per))]),
                    ));
                }
            }
            let options_limits = FormulaOptions::resolve(&self.settings, tx.tenant()).await?.limits;
            let mut errors = Vec::new();
            // R2.
            let picklist = (!calculation).then(|| resolved.as_ref().and_then(|c| c.field(&field_name))).flatten();
            match picklist {
                None if calculation && field_name == "status" => {}
                Some(field)
                    if field.entry.key == "PICKLIST"
                        && !field.spec.system_maintained
                        && !field.entry.computed
                        && !field.spec.encrypted
                        && !field.spec.immutable
                        && field
                            .spec
                            .picklist
                            .as_ref()
                            .and_then(|p| p.get("restricted"))
                            .and_then(Value::as_bool)
                            .unwrap_or(true) => {}
                _ => errors.push(at(
                    "field",
                    LIFECYCLE_FIELD,
                    "A lifecycle binds a single-valued, restricted PICKLIST field that is writable and not computed",
                )),
            }
            // R3.
            let states = objects(after, "states");
            let mut state_names: Vec<String> = Vec::new();
            match &states {
                None => errors.push(at("states", LIFECYCLE_STATE, "states must be a list of states")),
                Some(states) => {
                    if u64::try_from(states.len()).unwrap_or(u64::MAX) > max_states {
                        errors.push(at("states", LIFECYCLE_STATE, format!("At most {max_states} states")));
                    }
                    for (i, state) in states.iter().enumerate() {
                        match state.get("name").and_then(Value::as_str) {
                            Some(n) => state_names.push(n.to_owned()),
                            None => {
                                errors.push(at(&format!("states/{i}/name"), LIFECYCLE_STATE, "A state needs a name"))
                            }
                        }
                    }
                }
            }
            let known = options(picklist.and_then(|f| f.spec.picklist.as_ref()));
            for (i, state) in state_names.iter().enumerate() {
                if picklist.is_some() && !known.iter().any(|(v, _)| v == state) {
                    errors.push(at(
                        &format!("states/{i}/name"),
                        LIFECYCLE_STATE,
                        format!("'{state}' is not an option of the field's picklist"),
                    ));
                }
            }
            if picklist.is_some() {
                for (value, active) in &known {
                    if *active && !state_names.contains(value) {
                        errors.push(at(
                            "states",
                            LIFECYCLE_STATE,
                            format!("Active option '{value}' of the picklist is not a state"),
                        ));
                    }
                }
            }
            let initial = text(after, "initialState").unwrap_or_default().to_owned();
            if !state_names.contains(&initial) {
                errors.push(at("initialState", LIFECYCLE_STATE, "initialState must be a state"));
            }
            let create = match strings(after, "createStates") {
                Some(create) if !create.is_empty() => create,
                _ => vec![initial.clone()],
            };
            if create.iter().any(|c| !state_names.contains(c)) {
                errors.push(at(
                    "createStates",
                    LIFECYCLE_STATE,
                    "Every create state must be a state",
                ));
            }
            let finals: BTreeSet<String> = states
                .iter()
                .flatten()
                .filter(|s| s.get("final").and_then(Value::as_bool).unwrap_or(false))
                .filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_owned))
                .collect();
            // R4 to R7.
            let transitions = objects(after, "transitions");
            let mut edges: Vec<(Vec<String>, String)> = Vec::new();
            let mut seen_names = BTreeSet::new();
            match &transitions {
                None => errors.push(at("transitions", LIFECYCLE_TRANSITION, "transitions must be a list")),
                Some(transitions) => {
                    if u64::try_from(transitions.len()).unwrap_or(u64::MAX) > max_transitions {
                        errors.push(at(
                            "transitions",
                            LIFECYCLE_TRANSITION,
                            format!("At most {max_transitions} transitions"),
                        ));
                    }
                    for (i, t) in transitions.iter().enumerate() {
                        let pointer = |member: &str| format!("transitions/{i}/{member}");
                        if calculation && (
                            t.get("effectiveDate").and_then(Value::as_str).is_some_and(|need| need != "NONE" && need != "none")
                        ) {
                            errors.push(at(&pointer("name"), "lifecycleEngineStage",
                                "Calculation review transitions do not take an effective date"));
                        }
                        let tname = t.get("name").and_then(Value::as_str).unwrap_or_default();
                        if !seen_names.insert(tname.to_owned()) {
                            return Err(conflict(
                                "UNIQUE_VIOLATION",
                                format!("Transition '{tname}' appears twice"),
                                Map::new(),
                            ));
                        }
                        let from: Vec<String> = t
                            .get("from")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                            .unwrap_or_default();
                        let to = t.get("to").and_then(Value::as_str).unwrap_or_default().to_owned();
                        if calculation && t.get("approvalOnly").and_then(Value::as_bool) == Some(true)
                            && ((core_calculations::stages::engine_owned(&to) && to != "CLOSED")
                                || from.iter().any(|stage| stage != "CALCULATED" && core_calculations::stages::engine_owned(stage)))
                        {
                            errors.push(at(&pointer("approvalOnly"), "lifecycleEngineStage",
                                "Only transitions from CALCULATED or a tenant review stage can require approval"));
                        }
                        if from.is_empty()
                            || from.iter().any(|f| !state_names.contains(f))
                            || !state_names.contains(&to)
                        {
                            errors.push(at(
                                &pointer("from"),
                                LIFECYCLE_STATE,
                                "from and to must name states, and from must not be empty",
                            ));
                        }
                        let mut unique = BTreeSet::new();
                        if from.iter().any(|f| !unique.insert(f.as_str())) {
                            errors.push(at(&pointer("from"), LIFECYCLE_STATE, "from lists a state twice"));
                        }
                        if from.contains(&to) {
                            errors.push(at(
                                &pointer("to"),
                                LIFECYCLE_TRANSITION,
                                "A transition that enters a state it leaves is not a stage change",
                            ));
                        }
                        if from.iter().any(|f| finals.contains(f)) {
                            errors.push(at(
                                &pointer("from"),
                                LIFECYCLE_TRANSITION,
                                "No transition leaves a final state",
                            ));
                        }
                        // R5.
                        if let Some(guard) = t.get("guard").and_then(Value::as_str).filter(|g| !g.trim().is_empty()) {
                            match compile_rule(&formulas, guard, options_limits) {
                                Err(error) => errors.push(invalid(
                                    &pointer("guard"),
                                    "The transition's guard is invalid",
                                    &[error],
                                )),
                                Ok(program) => {
                                    let protected = resolved.as_ref().is_some_and(|c| {
                                        formulas
                                            .closure(&program)
                                            .iter()
                                            .any(|n| c.field(n).is_some_and(|f| f.spec.encrypted))
                                    });
                                    if protected {
                                        let error = Diagnostic {
                                            code: "PROTECTED_FIELD".to_owned(),
                                            message: "A guard cannot read a protected field".to_owned(),
                                            position: None,
                                        };
                                        errors.push(invalid(
                                            &pointer("guard"),
                                            "The transition's guard is invalid",
                                            &[error],
                                        ));
                                    }
                                }
                            }
                            let message = t.get("guardMessage").and_then(Value::as_str).unwrap_or_default();
                            if message.is_empty() || message.chars().count() > 1000 {
                                errors.push(at(
                                    &pointer("guardMessage"),
                                    VALIDATION_FAILED,
                                    "A guard needs a guardMessage of 1 to 1000 characters",
                                ));
                            }
                        }
                        // R6.
                        if let Some(permission) = t.get("permission").and_then(Value::as_str)
                            && !permission_name(permission)
                        {
                            errors.push(at(
                                &pointer("permission"),
                                "reference",
                                "permission must name a permission",
                            ));
                        }
                        // R7.
                        let forbidden = |n: &str| {
                            n == field_name
                                || resolved.as_ref().is_none_or(|c| {
                                    c.field(n).is_none_or(|f| {
                                        f.audit
                                            || f.spec.system_maintained
                                            || f.entry.computed
                                            || f.spec.encrypted
                                            || f.spec.server_only
                                    })
                                })
                        };
                        for (i2, input) in t
                            .get("inputs")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .enumerate()
                        {
                            let n = input.as_str().unwrap_or_default();
                            if forbidden(n) {
                                errors.push(at(
                                    &pointer(&format!("inputs/{i2}")),
                                    "unknownAttribute",
                                    format!("'{n}' cannot be an input of a transition"),
                                ));
                            }
                        }
                        for (i2, set) in t.get("set").and_then(Value::as_array).into_iter().flatten().enumerate() {
                            let n = set.get("field").and_then(Value::as_str).unwrap_or_default();
                            let known = resolved.as_ref().is_some_and(|c| c.field(n).is_some());
                            if !known {
                                errors.push(at(
                                    &pointer(&format!("set/{i2}/field")),
                                    "unknownAttribute",
                                    format!("'{n}' is not a field of the collection"),
                                ));
                            } else if forbidden(n) {
                                errors.push(at(
                                    &pointer(&format!("set/{i2}/field")),
                                    "fieldUpdateNotAllowed",
                                    format!("'{n}' cannot be set by a transition"),
                                ));
                            }
                        }
                        edges.push((from, to));
                    }
                }
            }
            // R9.
            if calculation {
                let names: Vec<&str> = state_names.iter().map(String::as_str).collect();
                let pairs: Vec<(&str, &str)> = edges.iter()
                    .flat_map(|(from, to)| from.iter().map(|source| (source.as_str(), to.as_str())))
                    .collect();
                errors.extend(core_calculations::stages::review_problems(&names, &pairs).into_iter()
                    .map(|detail| at("states", "lifecycleEngineStage", detail)));
                if initial != "QUEUED" || create != ["QUEUED"] {
                    errors.push(at("initialState", "lifecycleEngineStage", "Calculation runs start in QUEUED"));
                }
                let held: Vec<String> = sqlx::query_scalar(
                    "SELECT DISTINCT review_stage FROM calculation_run WHERE tenant_id = $1 AND status = 'CALCULATED' AND review_stage IS NOT NULL",
                )
                .bind(tx.tenant().ok_or_else(|| WriteError::Internal("a lifecycle needs a tenant".to_owned()))?.as_uuid())
                .fetch_all(tenant_tx(tx)?.conn()).await.map_err(kn_db::DbError::from)?;
                if state_names.iter().any(|stage| stage.len() > 50) {
                    errors.push(at("states", "lifecycleEngineStage", "Calculation stage names must fit in 50 characters"));
                }
                if held.iter().any(|stage| !active || !state_names.contains(stage)) {
                    return Err(conflict("IN_USE", "A calculation run is in a review stage".to_owned(), Map::new()));
                }
            }
            if errors.is_empty() {
                let lost = unreachable(&state_names, &initial, &create, &edges);
                if !lost.is_empty() {
                    errors.push(
                        at("states", LIFECYCLE_STATE, "Some states cannot be reached")
                            .with_meta(Map::from_iter([("unreachable".to_owned(), json!(lost))])),
                    );
                }
            }
            // R10: records that already use the lifecycle's states.
            if errors.is_empty()
                && active
                && let (Some(field), Some(resolved)) = (picklist, resolved.as_ref())
            {
                let cap =
                    i64::try_from(view.u64_or(IN_USE_COUNT_CAP, DEFAULT_IN_USE_COUNT_CAP)).unwrap_or(i64::MAX - 1);
                let was_bound = before.is_some_and(|b| b.get("active") != Some(&Value::Bool(false)));
                let (states, within, used): (Vec<String>, bool, Vec<String>) = if was_bound {
                    let kept = state_names.clone();
                    let removed = before
                        .and_then(|b| objects(b, "states"))
                        .into_iter()
                        .flatten()
                        .filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_owned))
                        .filter(|name| !kept.contains(name))
                        .collect::<Vec<_>>();
                    (removed.clone(), true, removed)
                } else {
                    (state_names.clone(), false, Vec::new())
                };
                if within {
                    for state in used {
                        let held = store::held_values(
                            tx,
                            resolved,
                            field,
                            std::slice::from_ref(&state),
                            true,
                            cap.saturating_add(1),
                        )
                        .await?;
                        if !held.is_empty() {
                            return Err(in_use(&state, held.len(), cap));
                        }
                    }
                } else {
                    let held = store::held_values(tx, resolved, field, &states, false, cap.saturating_add(1)).await?;
                    if let Some(first) = held.first() {
                        return Err(in_use(first.as_deref().unwrap_or_default(), held.len(), cap));
                    }
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        // A save compiles the guards against the collection's definition, whose diagnostics reach
        // the caller, and checks the field's picklist.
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
                        "picklist",
                    ],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    LIFECYCLES,
                    &["name", "collection", "field", "active"],
                ));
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

/// The option values of a picklist spec, retired or not.
fn option_values(picklist: Option<&Value>) -> BTreeSet<String> {
    options(picklist).into_iter().map(|(value, _)| value).collect()
}

impl ValidatorHook for Options {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(before) = before else {
                return Ok(Vec::new());
            };
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(Vec::new());
            }
            let global = context.collection.name() == "global-picklists";
            let attribute = if global { "values" } else { "picklist" };
            let holder = |record: &Record| -> Option<Value> {
                let value = record.get(attribute).cloned()?;
                Some(if global { json!({ "values": value }) } else { value })
            };
            let (old, new) = (
                option_values(holder(before).as_ref()),
                option_values(holder(after).as_ref()),
            );
            let removed: Vec<&String> = old.iter().filter(|value| !new.contains(*value)).collect();
            let inline = |record: &Record| record.get("picklist").and_then(|p| p.get("values")).is_some();
            if removed.is_empty() || (!global && !(inline(before) && inline(after))) {
                return Ok(Vec::new());
            }
            let (Some(lifecycles), Some(collections), Some(fields)) = (
                context.registry.get(LIFECYCLES),
                context.registry.get("collections"),
                context.registry.get("fields"),
            ) else {
                return Ok(Vec::new());
            };
            let active: Vec<Record> = store::list(tx, lifecycles)
                .await?
                .into_iter()
                .filter(|l| l.get("active") != Some(&Value::Bool(false)))
                .collect();
            for lifecycle in active {
                let (Some(collection), Some(field)) = (text(&lifecycle, "collection"), text(&lifecycle, "field"))
                else {
                    continue;
                };
                let bound = if global {
                    let Some(parent) = store::find_by(tx, collections, "name", &json!(collection)).await?.pop() else {
                        continue;
                    };
                    let parent = parent.get("id").cloned().unwrap_or(Value::Null);
                    store::find_by(tx, fields, "collectionId", &parent)
                        .await?
                        .iter()
                        .any(|f| {
                            text(f, "name") == Some(field)
                                && f.get("picklist").and_then(|p| p.get("global")).and_then(Value::as_str)
                                    == text(after, "name")
                        })
                } else {
                    let parent = store::find_by(tx, collections, "name", &json!(collection)).await?.pop();
                    text(after, "name") == Some(field)
                        && parent.is_some_and(|p| p.get("id") == after.get("collectionId"))
                };
                if !bound {
                    continue;
                }
                let states: BTreeSet<String> = objects(&lifecycle, "states")
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_owned))
                    .collect();
                if let Some(state) = removed.iter().find(|value| states.contains(**value)) {
                    return Err(conflict(
                        crate::guards::references::IN_USE,
                        format!(
                            "Option '{state}' is a state of lifecycle '{}': retire it instead",
                            text(&lifecycle, "name").unwrap_or_default()
                        ),
                        Map::from_iter([
                            ("lifecycle".to_owned(), json!(text(&lifecycle, "name"))),
                            ("state".to_owned(), json!(state)),
                        ]),
                    ));
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        [Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    LIFECYCLES,
                    &["name", "collection", "field", "active", "states"],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    "fields",
                    &["name", "collectionId", "picklist"],
                ));
                reads.push(StoredRead::new(trigger.clone(), "collections", "name"));
                reads
            })
            .collect()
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

/// The lifecycle's collection is at a new version, so a stale write finds it after its operation.
async fn bump(tx: &mut Tx<'_, '_>, record: &Record) -> Result<(), WriteError> {
    let (Tx::Tenant(tenant), Some(name)) = (tx, text(record, "collection")) else {
        return Ok(());
    };
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = $2")
        .bind(tenant.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tenant.conn())
        .await
        .map_err(kn_db::DbError::from)?;
    if let Some(id) = id {
        definition::bump_version(tenant, id).await?;
    }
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

impl DeleteGuard for Rules {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if text(record, "collection") != Some("calculation-runs") || record.get("active") != Some(&Value::Bool(true)) {
                return Ok(());
            }
            let tx = tenant_tx(tx)?;
            lock_calculation_stages(tx).await?;
            let held: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM calculation_run WHERE tenant_id = $1 AND status = 'CALCULATED' AND review_stage IS NOT NULL)",
            ).bind(tx.tenant().as_uuid()).fetch_one(tx.conn()).await.map_err(kn_db::DbError::from)?;
            if held {
                return Err(conflict("IN_USE", "A calculation run is in a review stage".to_owned(), Map::new()));
            }
            Ok(())
        }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, LIFECYCLES, &["collection", "active"])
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

/// The attributes whose change is a change of who may move a record where.
const ATTRIBUTES: [&str; 6] = [
    "active",
    "initialState",
    "createStates",
    "states",
    "transitions",
    "field",
];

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
        .target(Some(Target::new("lifecycle", id, name.clone())))
        .details(&json!({
            "collection": text(record, "collection").unwrap_or_default(),
            "lifecycle": name.unwrap_or_default(),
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

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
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
