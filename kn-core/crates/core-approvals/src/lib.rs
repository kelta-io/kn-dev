//! Approvals (kn-dev spec p3/11): a user record submitted for approval runs the steps of the
//! process that applies to it, one approver's decision at a time, while the record is locked.
//!
//! - `approval-processes` (config, `MANAGE_APPROVALS`): [`process`] checks every save as its
//!   writer (C12) and guards a process, field or collection a pending request still uses (C4).
//! - `approval-requests`: [`submit`] is the create's hooks (C3, C5) and the update's, recall and
//!   cancel (C8).
//! - `approval-assignments`: [`decide`] is the approver's update (C6, C7).
//! - [`lock::Lock`] is the write pipeline's record lock (C11).
//! - [`meta::ApprovalMeta`] is a record read's `meta.approval` (spec p3/12 C1).
//!
//! Every action runs in one `TenantTx` and locks rows in one order, the record first, then the
//! request (C7). Every row the engine writes goes through the pipeline as
//! `PlatformWriter::APPROVALS` with the acting user's attribution, built by
//! `Request::approval_outcome` (C9, C10, C18), so each change is history and a record event. The
//! caller's access is decided by `core_authz::approvals::Authority`, never here.

pub mod decide;
pub mod lock;
pub mod meta;
pub mod pinned;
pub mod process;
pub mod reach;
pub mod steps;
pub mod store;
pub mod submit;

use std::sync::Arc;

use core_authz::approvals::{Authority, Writer};
use core_metadata::hooks::{HookContext, HooksBuilder};
use core_metadata::pipeline::Request;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, PlatformWriter, WriteError};
use core_model::Collection;
use kn_db::TenantId;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

pub use core_authz::approvals::{ASSIGNMENTS, MANAGE_APPROVALS, REQUESTS};

use crate::pinned::{Current, Outcome, TransitionRef, Update};

/// The processes' config type.
pub const PROCESSES: &str = "approval-processes";
/// The users' collection.
const USERS: &str = "users";

/// `409`: the record already has a pending request (R5).
pub const APPROVAL_PENDING: &str = "APPROVAL_PENDING";
/// `409`: no process applies to the record, or the named one does not (C3).
pub const APPROVAL_NOT_APPLICABLE: &str = "APPROVAL_NOT_APPLICABLE";
/// `409`: a step's approvers do not resolve to available users (C5); `meta.step` names it.
pub const APPROVER_UNAVAILABLE: &str = "APPROVER_UNAVAILABLE";
/// `409`: the assignment or the request is no longer pending (C6, C8).
pub const APPROVAL_NOT_PENDING: &str = "APPROVAL_NOT_PENDING";
/// `409`: the record refused an outcome's field updates (C9); `meta.outcome`, `meta.code`.
pub const APPROVAL_OUTCOME_REFUSED: &str = "APPROVAL_OUTCOME_REFUSED";

/// `approvals.max-steps` (C1).
pub const MAX_STEPS: &str = "approvals.max-steps";
/// `approvals.max-approvers-per-step` (C1).
pub const MAX_APPROVERS: &str = "approvals.max-approvers-per-step";
/// `approvals.max-field-updates` (C1).
pub const MAX_FIELD_UPDATES: &str = "approvals.max-field-updates";
/// `approvals.comment-max-length` (C1).
pub const COMMENT_MAX_LENGTH: &str = "approvals.comment-max-length";

/// The host-owned calculation lifecycle. The approval engine owns the approval request and
/// assignment locks; the host owns authorizing and writing the calculation's stage.
pub trait CalculationStages: Send + Sync {
    /// Select and lock an owned run for submission. Host permission checks still apply.
    fn submit<'a>(
        &'a self,
        tx: &'a mut kn_db::TenantTx<'_>,
        writer: &'a core_authz::approvals::Writer,
        record: Uuid,
    ) -> futures::future::BoxFuture<'a, Result<Record, WriteError>>;

    /// The run's current attributes for the conditions of a subsequent approval step.
    fn read<'a>(
        &'a self,
        tx: &'a mut kn_db::TenantTx<'_>,
        record: Uuid,
    ) -> futures::future::BoxFuture<'a, Result<Record, WriteError>>;

    /// Fire the recorded outcome against the locked run.
    fn fire<'a>(
        &'a self,
        context: &'a HookContext<'_>,
        tx: &'a mut kn_db::TenantTx<'_>,
        target: &'a Collection,
        outcome: CalculationOutcome<'a>,
    ) -> futures::future::BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>>;
}

/// The attribution and input of a calculation stage transition fired by an approval.
pub struct CalculationOutcome<'a> {
    /// The approval request's id.
    pub request: Uuid,
    /// The deciding user.
    pub user: Option<Uuid>,
    /// The target run.
    pub record: Uuid,
    /// The lifecycle transition pinned by the process.
    pub reference: &'a pinned::TransitionRef,
    /// The user's decision comment.
    pub comment: Option<&'a str>,
}

/// What every approvals hook holds: the authority that decides the caller's access and the
/// settings the limits and formula options come from.
#[derive(Clone)]
pub struct Approvals {
    pub(crate) authority: Authority,
    pub(crate) settings: Settings,
    calculations: Option<Arc<dyn CalculationStages>>,
}

impl Approvals {
    /// The engine over `authority`, with the limits of `settings`.
    pub fn new(authority: Authority, settings: Settings) -> Arc<Self> {
        Arc::new(Self {
            authority,
            settings,
            calculations: None,
        })
    }

    /// The engine with support for approval-driven calculation stages.
    pub fn with_calculations(
        authority: Authority,
        settings: Settings,
        calculations: Arc<dyn CalculationStages>,
    ) -> Arc<Self> {
        Arc::new(Self {
            authority,
            settings,
            calculations: Some(calculations),
        })
    }

    /// A limit setting of the write's tenant, else the platform's.
    pub(crate) async fn limit(&self, tenant: Option<TenantId>, key: &str, default: u64) -> u64 {
        let view = match tenant {
            Some(tenant) => match self.settings.tenant(tenant).await {
                Ok(view) => view,
                Err(_) => self.settings.platform(),
            },
            None => self.settings.platform(),
        };
        view.u64_or(key, default)
    }

    /// `400 maxLength` at `field` when the comment there is longer than the setting allows.
    pub(crate) async fn comment_length(
        &self,
        tenant: Option<TenantId>,
        body: &Record,
        field: &str,
    ) -> Result<(), WriteError> {
        let Some(comment) = text(body, field) else {
            return Ok(());
        };
        let max = self.limit(tenant, COMMENT_MAX_LENGTH, 2000).await;
        if u64::try_from(comment.chars().count()).unwrap_or(u64::MAX) > max {
            return Err(WriteError::field(FieldError::new(
                field,
                "maxLength",
                format!("at most {max} characters"),
            )));
        }
        Ok(())
    }
}

/// The record lock the pipeline runs (`Pipeline::with_record_lock`, C11).
pub fn record_lock() -> Arc<dyn core_metadata::lock::RecordLock> {
    Arc::new(lock::Lock)
}

/// Binds every approvals hook. Call it before the reference validator of every config type, so
/// the process check's codes come first at a pointer both report.
pub fn bind(builder: HooksBuilder, approvals: &Arc<Approvals>) -> HooksBuilder {
    let requests = Arc::new(submit::RequestHooks(approvals.clone()));
    let assignments = Arc::new(decide::AssignmentHooks(approvals.clone()));
    let processes = Arc::new(process::ProcessHooks(approvals.clone()));
    let pins = Arc::new(process::PinGuards);
    let relations = Arc::new(reach::RelationHooks(approvals.clone()));
    builder
        .validator(reach::RELATIONS, "reach-relation-check", relations)
        .pre_lock(REQUESTS, "approval-lock-order", requests.clone())
        .access(REQUESTS, "approval-request-writes", requests.clone())
        .normalize(REQUESTS, "approval-request-completion", requests.clone())
        .defaults(REQUESTS, "approval-submit", requests.clone())
        .effect(REQUESTS, "approval-request-outcome", requests)
        .pre_lock(ASSIGNMENTS, "approval-lock-order", assignments.clone())
        .access(ASSIGNMENTS, "approval-decision-writes", assignments.clone())
        .normalize(ASSIGNMENTS, "approval-decided-at", assignments.clone())
        .effect(ASSIGNMENTS, "approval-decision", assignments)
        .validator(PROCESSES, "approval-process-check", processes.clone())
        .delete_guard(PROCESSES, "approval-process-pending", processes)
        .delete_guard("fields", "approval-pinned-field", pins.clone())
        .delete_guard("collections", "approval-pinned-collection", pins.clone())
        .validator("collections", "approval-owner-field", pins)
}

pub(crate) fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

pub(crate) fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

pub(crate) fn conflict(code: &'static str, detail: impl Into<String>) -> WriteError {
    WriteError::Conflict {
        code,
        detail: detail.into(),
        meta: Map::new(),
    }
}

pub(crate) fn now() -> Value {
    json!(jiff::Timestamp::now().to_string())
}

pub(crate) fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Result<&'t mut kn_db::TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "approvals are written in a tenant transaction".into(),
        )),
    }
}

/// A system collection of the registry the hook sees.
pub(crate) fn system<'r>(context: &HookContext<'r>, name: &str) -> Result<&'r Collection, WriteError> {
    context
        .registry
        .get(name)
        .ok_or_else(|| WriteError::Internal(format!("the collection {name} is not registered")))
}

/// User collection `name` as the write's transaction has it, resolved.
pub(crate) async fn user_collection(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<Collection>, WriteError> {
    if name == "llm-calls" {
        return system(context, name).map(|collection| Some(collection.clone()));
    }
    if name == "calculation-runs" {
        let mut collection = system(context, name)?.clone();
        collection.lifecycles = core_storage::definition::stored_lifecycles(tenant_tx(tx)?, name).await?;
        return Ok(Some(collection));
    }
    let Some(user) = core_storage::definition::load_by_name(tenant_tx(tx)?, name, false).await? else {
        return Ok(None);
    };
    user.resolve(context.pipeline.registry())
        .map(Some)
        .map_err(|problems| WriteError::Internal(problems.join("; ")))
}

/// The user an API write acts for.
pub(crate) fn acting_user(context: &HookContext<'_>) -> Option<Uuid> {
    match context.actor {
        Actor::User { user_id, .. } => Some(*user_id),
        _ => None,
    }
}

/// The caller of a write, which must be a tenant user's.
pub(crate) async fn caller(
    approvals: &Approvals,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
) -> Result<Writer, WriteError> {
    approvals
        .authority
        .writer(context, tx)
        .await?
        .ok_or_else(|| WriteError::Forbidden(format!("{} are written by a tenant's users", context.collection.name())))
}

/// The request the engine writes through for request `request`, acted by `user` (C9, C10, C18):
/// the acting user's attribution, or the bare writer when no user acts (a platform delete).
pub(crate) fn writes<'a>(
    context: &HookContext<'a>,
    tenant: Option<TenantId>,
    request: Uuid,
    user: Option<Uuid>,
) -> Request<'a> {
    match (user, tenant) {
        (Some(user), Some(tenant)) => {
            // Kn-dev spec p5/01 C21: an answer given through a module acting for `user` records
            // that module's principal beside the user.
            let via = match context.actor {
                Actor::User {
                    tenant_id,
                    user_id,
                    via,
                    ..
                } if *tenant_id == tenant && *user_id == user => *via,
                _ => None,
            };
            Request::approval_outcome(request, tenant, user, via, context.correlation_id)
        }
        _ => Request::platform(PlatformWriter::APPROVALS, context.correlation_id, None),
    }
}

/// Updates request `request` with `body`, as the engine.
pub(crate) async fn write_request(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    request: Uuid,
    user: Option<Uuid>,
    body: Record,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let requests = system(context, REQUESTS)?;
    let writes = writes(context, tx.tenant(), request, user);
    Ok(context
        .pipeline
        .update(tx, &writes, requests, request, body)
        .await?
        .pending)
}

/// The final body of a request ending `status`, by `user`.
pub(crate) fn ending(status: &str, user: Option<Uuid>) -> Record {
    Record::from_iter([
        ("status".to_owned(), json!(status)),
        ("completedAt".to_owned(), now()),
        (
            "completedBy".to_owned(),
            user.map_or(Value::Null, |u| json!(u.to_string())),
        ),
        ("currentStep".to_owned(), Value::Null),
    ])
}

/// Sets the pending assignments of request `request` `CANCELLED`.
pub(crate) async fn cancel_pending(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    request: Uuid,
    user: Option<Uuid>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let assignments = system(context, ASSIGNMENTS)?;
    let mut pending = Vec::new();
    for id in store::pending_assignments(tx, request).await? {
        let writes = writes(context, tx.tenant(), request, user);
        let body = Record::from_iter([("status".to_owned(), json!("CANCELLED"))]);
        pending.extend(
            context
                .pipeline
                .update(tx, &writes, assignments, id, body)
                .await?
                .pending,
        );
    }
    Ok(pending)
}

/// Writes one `PENDING` assignment per approver of started step `current` of request `request`
/// (a stored record), named `step` (C5).
pub(crate) async fn assign(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    request: &Record,
    current: &Current,
    step: &str,
    user: Option<Uuid>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let assignments = system(context, ASSIGNMENTS)?;
    let id = id_of(request, "id").ok_or_else(|| WriteError::Internal("a request without an id".into()))?;
    let copied = |name: &str| request.get(name).cloned().unwrap_or(Value::Null);
    let mut pending = Vec::new();
    for approver in &current.approvers {
        let body = Record::from_iter([
            ("request".to_owned(), json!(id.to_string())),
            ("approver".to_owned(), json!(approver.to_string())),
            ("status".to_owned(), json!("PENDING")),
            ("step".to_owned(), json!(step)),
            ("stepIndex".to_owned(), json!(current.index)),
            ("collection".to_owned(), copied("collection")),
            ("record".to_owned(), copied("record")),
            ("submittedBy".to_owned(), copied("submittedBy")),
            // Kn-dev spec p9/06 R26: an assignment sits at its request's node.
            (
                core_model::tree::ORG_NODE_FIELD.to_owned(),
                copied(core_model::tree::ORG_NODE_FIELD),
            ),
        ]);
        let writes = writes(context, tx.tenant(), id, user);
        pending.extend(context.pipeline.create(tx, &writes, assignments, body).await?.pending);
    }
    Ok(pending)
}

/// `outcome`'s field updates on record `record` of `collection`, through the pipeline (C9): one
/// update, in the action's transaction. A refusal is `409 APPROVAL_OUTCOME_REFUSED` naming the
/// outcome and the pipeline's code, with no pointer and no value.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_updates(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    request: Uuid,
    user: Option<Uuid>,
    collection: &str,
    record: Uuid,
    outcome: Outcome,
    updates: &[Update],
) -> Result<Vec<PendingReceipt>, WriteError> {
    if updates.is_empty() {
        return Ok(Vec::new());
    }
    let refused = |code: String| WriteError::Conflict {
        code: APPROVAL_OUTCOME_REFUSED,
        detail: format!("The record refused the {} outcome's field updates", outcome.as_str()),
        meta: Map::from_iter([
            ("outcome".to_owned(), json!(outcome.as_str())),
            ("code".to_owned(), json!(code)),
        ]),
    };
    let Some(target) = user_collection(context, tx, collection).await? else {
        return Err(refused("NOT_FOUND".to_owned()));
    };
    let body: Record = updates
        .iter()
        .map(|update| (update.field.clone(), update.value.clone()))
        .collect();
    let writes = writes(context, tx.tenant(), request, user);
    match context.pipeline.update(tx, &writes, &target, record, body).await {
        Ok(written) => Ok(written.pending),
        Err(error) if error.is_busy() || matches!(error, WriteError::Unavailable { .. } | WriteError::Internal(_)) => {
            Err(error)
        }
        Err(error) => Err(refused(refusal_code(&error))),
    }
}

/// `outcome`'s lifecycle transition on record `record` of `collection` (kn-dev spec p10/01 R22,
/// R23): fired as the approval's own write in the action's transaction. The transition's
/// permission is not required, its `from` state and guard are, and `comment` is the statement
/// when the transition takes one. A refusal answers as the transition's own (`409
/// TRANSITION_NOT_ALLOWED`, `422 TRANSITION_GUARD_FAILED`, ...) and the action writes nothing.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_transition(
    approvals: &Approvals,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    request: Uuid,
    user: Option<Uuid>,
    collection: &str,
    record: Uuid,
    reference: Option<&TransitionRef>,
    comment: Option<&str>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let Some(reference) = reference else {
        return Ok(Vec::new());
    };
    let Some(target) = user_collection(context, tx, collection).await? else {
        return Err(WriteError::Internal(format!("the collection {collection} is gone")));
    };
    if collection == "calculation-runs" {
        let adapter = approvals.calculations.as_ref().ok_or(WriteError::NotFound)?;
        return adapter
            .fire(
                context,
                tenant_tx(tx)?,
                &target,
                CalculationOutcome {
                    request,
                    user,
                    record,
                    reference,
                    comment,
                },
            )
            .await;
    }
    let mut firing = core_metadata::lifecycles::Firing {
        lifecycle: Some(reference.lifecycle.clone()),
        transition: reference.transition.clone(),
        ..core_metadata::lifecycles::Firing::default()
    };
    let (_, transition) = core_metadata::lifecycles::resolve(&target, &firing)?;
    if transition.reason != core_model::Need::None {
        firing.reason = comment.filter(|c| !c.is_empty()).map(str::to_owned);
    }
    let writes = writes(context, tx.tenant(), request, user);
    let fired = core_metadata::lifecycles::fire(context.pipeline, tx, &writes, &target, record, &firing, true, &|_| {
        Ok(())
    })
    .await?;
    Ok(fired.written.pending)
}

/// The code a refused write names: its first field error's, else its own (a refusing rule's is
/// `VALIDATION_RULE_FAILED`).
fn refusal_code(error: &WriteError) -> String {
    match error {
        WriteError::Validation(fields) => fields
            .first()
            .and_then(|field| field.code.clone())
            .unwrap_or_else(|| error.code().to_owned()),
        other => other.code().to_owned(),
    }
}
