//! `approval-assignments` (kn-dev spec p3/11 C6, C7). An approver decides their own assignment
//! with `PATCH`: `status` `APPROVED` or `REJECTED` and an optional `comment`; any other
//! attribute is `400 immutable`. Only the assignment's approver decides, and only while still
//! available; a decided assignment or a final request is `409 APPROVAL_NOT_PENDING`. Only the
//! engine creates an assignment, and none is deleted (`405`).
//!
//! The effect moves the request: a rejection rejects it at once; an approval completes its step
//! when the step does not `requireAll` or every assignment of it is approved, cancels the step's
//! other pending assignments and starts the next step, or approves the request when none
//! remains. The pre-lock hook takes C7's order: the record, the request, then the assignment.

use std::sync::Arc;

use core_metadata::hooks::{
    Access, AccessHook, EffectHook, HookContext, NormalizeHook, PreLockHook, PreLocked, StoredRead, Trigger,
};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::pinned::{Outcome, Pinned};
use crate::submit::{lock_record, only};
use crate::{
    APPROVAL_NOT_PENDING, ASSIGNMENTS, Approvals, REQUESTS, acting_user, apply_transition, apply_updates, assign,
    caller, cancel_pending, conflict, ending, id_of, now, steps, system, tenant_tx, text, user_collection,
    write_request,
};

/// What a decision may send.
const DECIDED: [&str; 2] = ["status", "comment"];

/// The hooks of `approval-assignments`.
pub struct AssignmentHooks(pub(crate) Arc<Approvals>);

impl AssignmentHooks {
    /// C6: the caller may decide `stored` with `body`.
    async fn may_decide(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
        body: &Record,
    ) -> Result<(), WriteError> {
        let writer = caller(&self.0, &context, tx).await?;
        if id_of(stored, "approver") != Some(writer.user()) {
            return Err(WriteError::Forbidden("Only the assigned approver decides".into()));
        }
        only(body, &DECIDED, "a decision sends status and comment alone")?;
        match text(body, "status") {
            Some("APPROVED" | "REJECTED") => {}
            None => {
                return Err(WriteError::field(FieldError::new(
                    "status",
                    "required",
                    "a decision sets status",
                )));
            }
            Some(_) => {
                return Err(WriteError::field(FieldError::new(
                    "status",
                    "enum",
                    "a decision is APPROVED or REJECTED",
                )));
            }
        }
        self.0.comment_length(tx.tenant(), body, "comment").await?;
        let available = match text(stored, "collection") {
            Some(name) => match self.0.authority.collection(&writer, name)? {
                Some(collection) => {
                    self.0
                        .authority
                        .available(&writer, tx, writer.user(), &collection, None)
                        .await?
                }
                None => false,
            },
            None => false,
        };
        if !available {
            return Err(WriteError::Forbidden(
                "The approver may no longer decide on this record".into(),
            ));
        }
        let request = request_of(&context, tx, stored).await?;
        if text(stored, "status") != Some("PENDING") || text(&request, "status") != Some("PENDING") {
            return Err(conflict(APPROVAL_NOT_PENDING, "The assignment is no longer pending"));
        }
        Ok(())
    }

    /// C7: what `decided` (a stored assignment the approver `user` just decided) does to its
    /// request.
    async fn decided(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        decided: &Record,
        user: Uuid,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let request = request_of(&context, tx, decided).await?;
        let id = id_of(&request, "id").ok_or_else(|| WriteError::Internal("a request without an id".into()))?;
        let (Some(name), Some(record_id)) = (text(&request, "collection"), id_of(&request, "record")) else {
            return Err(WriteError::Internal("a request without its record".into()));
        };
        let mut pinned = Pinned::of_request(&request)?;
        let mut pending = Vec::new();
        // Kn-dev spec p10/19 R13: a decision by a person under a touch profile, or on a step marked
        // `touch`, is one `touch.flow-step`, naming that a comment was given and never its text.
        let index_now = decided.get("stepIndex").and_then(Value::as_u64).unwrap_or(0);
        let step_now = usize::try_from(index_now).ok().and_then(|i| pinned.steps.get(i));
        pending.extend(
            core_metadata::touch::flow_step(
                &context,
                tx,
                user,
                step_now.is_some_and(|step| step.touch),
                text(&request, "process").unwrap_or_default(),
                id,
                step_now.map_or("", |step| step.name.as_str()),
                text(decided, "status"),
                text(decided, "comment").is_some_and(|c| !c.is_empty()),
            )
            .await?,
        );
        if text(decided, "status") == Some("REJECTED") {
            pending.extend(cancel_pending(&context, tx, id, Some(user)).await?);
            pending.extend(write_request(&context, tx, id, Some(user), ending("REJECTED", Some(user))).await?);
            let updates = pinned.field_updates.of(Outcome::Reject);
            pending
                .extend(apply_updates(&context, tx, id, Some(user), name, record_id, Outcome::Reject, updates).await?);
            let reference = pinned.outcome_transitions.of(Outcome::Reject);
            pending.extend(
                apply_transition(
                    &self.0,
                    &context,
                    tx,
                    id,
                    Some(user),
                    name,
                    record_id,
                    reference,
                    text(decided, "comment"),
                )
                .await?,
            );
            return Ok(pending);
        }
        let index = decided.get("stepIndex").and_then(Value::as_u64).unwrap_or(0);
        let require_all = usize::try_from(index)
            .ok()
            .and_then(|i| pinned.steps.get(i))
            .is_some_and(|step| step.require_all);
        let statuses = crate::store::step_statuses(tx, id, i64::try_from(index).unwrap_or(i64::MAX)).await?;
        if require_all && statuses.iter().any(|status| status == "PENDING") {
            return Ok(pending);
        }
        // The step is complete: its other approvers are not needed.
        pending.extend(cancel_pending(&context, tx, id, Some(user)).await?);
        let writer = caller(&self.0, &context, tx).await?;
        let collection = user_collection(&context, tx, name)
            .await?
            .ok_or_else(|| WriteError::Internal(format!("the collection {name} is gone")))?;
        let record = if name == "calculation-runs" {
            self.0
                .calculations
                .as_ref()
                .ok_or(WriteError::NotFound)?
                .read(tenant_tx(tx)?, record_id)
                .await?
        } else {
            store::find(tx, &collection, record_id, false)
                .await?
                .ok_or(WriteError::NotFound)?
        };
        let submitter = id_of(&request, "submittedBy").unwrap_or(user);
        let next = usize::try_from(index).map_or(usize::MAX, |i| i.saturating_add(1));
        let started = steps::start(
            &self.0,
            &context,
            tx,
            &writer,
            &collection,
            &record,
            &pinned,
            next,
            submitter,
        )
        .await?;
        match started {
            Some(current) => {
                let step = pinned
                    .steps
                    .get(current.index)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                pinned.current = Some(current.clone());
                let body = Record::from_iter([
                    ("currentStep".to_owned(), json!(step)),
                    ("pinned".to_owned(), pinned.to_value()),
                ]);
                pending.extend(write_request(&context, tx, id, Some(user), body).await?);
                pending.extend(assign(&context, tx, &request, &current, &step, Some(user)).await?);
            }
            None => {
                pending.extend(write_request(&context, tx, id, Some(user), ending("APPROVED", Some(user))).await?);
                let updates = pinned.field_updates.of(Outcome::Approve);
                pending.extend(
                    apply_updates(&context, tx, id, Some(user), name, record_id, Outcome::Approve, updates).await?,
                );
                let reference = pinned.outcome_transitions.of(Outcome::Approve);
                pending.extend(
                    apply_transition(
                        &self.0,
                        &context,
                        tx,
                        id,
                        Some(user),
                        name,
                        record_id,
                        reference,
                        text(decided, "comment"),
                    )
                    .await?,
                );
            }
        }
        Ok(pending)
    }
}

/// The request of assignment `assignment`, as the transaction has it.
async fn request_of(context: &HookContext<'_>, tx: &mut Tx<'_, '_>, assignment: &Record) -> Result<Record, WriteError> {
    let requests = system(context, REQUESTS)?;
    let id =
        id_of(assignment, "request").ok_or_else(|| WriteError::Internal("an assignment without its request".into()))?;
    store::find(tx, requests, id, false)
        .await?
        .ok_or_else(|| WriteError::Internal("an assignment's request is gone".into()))
}

impl PreLockHook for AssignmentHooks {
    fn lock<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>> {
        async move {
            if matches!(context.actor, Actor::Platform(_)) {
                return Ok(None);
            }
            let assignments = system(&context, ASSIGNMENTS)?;
            let requests = system(&context, REQUESTS)?;
            let Some(assignment) = store::find(tx, assignments, id, false).await? else {
                return Ok(None);
            };
            let Some(request_id) = id_of(&assignment, "request") else {
                return Ok(None);
            };
            let Some(request) = store::find(tx, requests, request_id, false).await? else {
                return Ok(None);
            };
            lock_record(&context, tx, &request).await?;
            store::find(tx, requests, request_id, true).await?;
            Ok(None)
        }
        .boxed()
    }
}

impl AccessHook for AssignmentHooks {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if matches!(context.actor, Actor::Platform(_)) {
                return Ok(());
            }
            match access {
                Access::Create => Err(WriteError::MethodNotAllowed("POST")),
                Access::Delete => Err(WriteError::MethodNotAllowed("DELETE")),
                Access::Update => {
                    let stored = stored.ok_or(WriteError::NotFound)?;
                    let empty = Record::new();
                    self.may_decide(context, tx, stored, body.unwrap_or(&empty)).await
                }
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Whose assignment it is, whether it and its request still pend.
        let mut reads = StoredRead::each(
            &Trigger::AnyUpdate,
            ASSIGNMENTS,
            &["approver", "status", "collection", "request"],
        );
        reads.extend(StoredRead::each(&Trigger::AnyUpdate, REQUESTS, &["status"]));
        reads
    }
}

impl NormalizeHook for AssignmentHooks {
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if before.is_some() && acting_user(&context).is_some() {
            body.insert("decidedAt".into(), now());
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl EffectHook for AssignmentHooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let (Some(previous), Some(user)) = (previous, acting_user(&context)) else {
                return Ok(Vec::new());
            };
            if text(previous, "status") != Some("PENDING") {
                return Ok(Vec::new());
            }
            self.decided(context, tx, stored, user).await
        }
        .boxed()
    }
}
