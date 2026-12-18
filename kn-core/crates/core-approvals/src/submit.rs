//! `approval-requests` (kn-dev spec p3/11 C3, C4, C5, C8, C13).
//!
//! - **Submit** is the create: the access hook takes only `record`, `collection`, `process` and
//!   `comment`; the defaults hook runs C3's checks in order (the record's gate as the caller, a
//!   pending request, the process, the first step's approvers) and fills the request with its pin;
//!   the effect writes the first step's assignments and the `submit` field updates.
//! - **Recall and cancel** are the update: `status` (`RECALLED` or `CANCELLED`) and an optional
//!   `completionComment`. `RECALLED` is the submitter's when the pin allows it, or an approvals
//!   admin's; `CANCELLED` an approvals admin's alone. The effect cancels the pending assignments
//!   and, for a recall, applies the `recall` field updates.
//! - No delete (`405`): a request is the approval record.
//!
//! The pre-lock hook takes C7's order on an update: the record first, then the request.

use core_metadata::hooks::{
    Access, AccessHook, DefaultsHook, EffectHook, HookContext, NormalizeHook, PreLockHook, PreLocked, StoredRead,
    Trigger,
};
use core_metadata::rules;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

use crate::pinned::{Outcome, Pinned};
use crate::{
    APPROVAL_NOT_APPLICABLE, APPROVAL_NOT_PENDING, APPROVAL_PENDING, Approvals, PROCESSES, REQUESTS, acting_user,
    apply_transition, apply_updates, assign, caller, cancel_pending, conflict, ending, id_of, now, steps, system,
    tenant_tx, text, user_collection,
};

/// What a submit may send.
const SUBMITTED: [&str; 4] = ["record", "collection", "process", "comment"];
/// What a recall or a cancel may send.
const ENDED: [&str; 2] = ["status", "completionComment"];

/// The hooks of `approval-requests`.
pub struct RequestHooks(pub(crate) Arc<Approvals>);

/// `400 immutable` at each key of `body` outside `allowed`.
pub(crate) fn only(body: &Record, allowed: &[&str], why: &str) -> Result<(), WriteError> {
    let errors: Vec<FieldError> = body
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .map(|key| FieldError::new(key, "immutable", why))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(WriteError::Validation(errors))
    }
}

/// Locks the record of request `request` (a stored record) `FOR UPDATE`: C7's first lock.
pub(crate) async fn lock_record(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    request: &Record,
) -> Result<(), WriteError> {
    let (Some(name), Some(record)) = (text(request, "collection"), id_of(request, "record")) else {
        return Ok(());
    };
    if let Some(collection) = user_collection(context, tx, name).await? {
        store::find(tx, &collection, record, true).await?;
    }
    Ok(())
}

fn required(field: &str, why: &str) -> WriteError {
    WriteError::field(FieldError::new(field, "required", why))
}

impl RequestHooks {
    /// C3 (3): whether stored process `process` applies to record `record` submitted by `user`:
    /// active, its `condition` true (a condition that fails does not hold) and, with a
    /// `submitterField`, that field naming the user.
    fn applies(process: &Record, answer: Option<Option<bool>>, record: &Record, user: Uuid) -> bool {
        let active = process.get("active").and_then(Value::as_bool).unwrap_or(true);
        let condition = answer.is_none_or(|answer| answer == Some(true));
        let submitter = text(process, "submitterField")
            .filter(|f| !f.is_empty())
            .is_none_or(|field| id_of(record, field) == Some(user));
        active && condition && submitter
    }

    /// C3 (3): the process the submit takes, the named one or the first that applies.
    async fn choose(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        collection: &Collection,
        record: &Record,
        user: Uuid,
        named: Option<&str>,
    ) -> Result<Record, WriteError> {
        let processes = system(context, PROCESSES)?;
        let candidates = match named {
            Some(id) => {
                let found = match processes
                    .prefixes
                    .stored(PROCESSES, id)
                    .ok()
                    .or_else(|| Uuid::try_parse(id).ok())
                {
                    Some(id) => store::find(tx, processes, id, false).await?,
                    None => None,
                };
                match found.filter(|p| text(p, "collection") == Some(collection.name())) {
                    Some(process) => vec![process],
                    None => {
                        return Err(WriteError::field(FieldError::new(
                            "process",
                            "reference",
                            "no approval process of this collection has that id",
                        )));
                    }
                }
            }
            None => {
                let mut all = store::find_by(tx, processes, "collection", &json!(collection.name())).await?;
                all.retain(|p| p.get("active").and_then(Value::as_bool).unwrap_or(true));
                all.sort_by(|a, b| {
                    let order = |p: &Record| p.get("order").and_then(Value::as_i64).unwrap_or(0);
                    order(a)
                        .cmp(&order(b))
                        .then_with(|| text(a, "name").cmp(&text(b, "name")))
                });
                all
            }
        };
        let conditions: Vec<(usize, &str)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(i, p)| text(p, "condition").filter(|c| !c.trim().is_empty()).map(|c| (i, c)))
            .collect();
        let expressions: Vec<&str> = conditions.iter().map(|(_, c)| *c).collect();
        let answers = rules::evaluate_conditions(&self.0.settings, tx, collection, record, &expressions).await?;
        let answer_of = |index: usize| {
            conditions
                .iter()
                .zip(&answers)
                .find(|((at, _), _)| *at == index)
                .map(|(_, answer)| *answer)
        };
        candidates
            .iter()
            .enumerate()
            .find(|(index, process)| Self::applies(process, answer_of(*index), record, user))
            .map(|(_, process)| process.clone())
            .ok_or_else(|| conflict(APPROVAL_NOT_APPLICABLE, "No approval process applies to this record"))
    }

    /// Submit (C3, C4, C5): fills `body` with the request.
    async fn submit(&self, context: HookContext<'_>, tx: &mut Tx<'_, '_>, body: &mut Record) -> Result<(), WriteError> {
        let writer = caller(&self.0, &context, tx).await?;
        let user = writer.user();
        self.0.comment_length(tx.tenant(), body, "comment").await?;
        let record_id = text(body, "record").ok_or_else(|| required("record", "a submit names its record"))?;
        let Some(name) = text(body, "collection").map(str::to_owned) else {
            return Err(required("record", "a submit names its record's collection"));
        };
        // (1) The record's gate as the caller, which locks the record (C7: the record first).
        let collection = if matches!(name.as_str(), "calculation-runs" | "llm-calls") {
            user_collection(&context, tx, &name)
                .await?
                .ok_or(WriteError::NotFound)?
        } else {
            match self.0.authority.collection(&writer, &name)? {
                Some(collection) if collection.origin == core_model::Origin::User => collection,
                _ => return Err(WriteError::NotFound),
            }
        };
        let record_id = collection
            .prefixes
            .stored_or_bare(&name, record_id)
            .ok()
            .or_else(|| Uuid::try_parse(record_id).ok())
            .ok_or_else(|| required("record", "a submit names its record"))?;
        let record = if name == "calculation-runs" {
            self.0
                .calculations
                .as_ref()
                .ok_or(WriteError::NotFound)?
                .submit(tenant_tx(tx)?, &writer, record_id)
                .await?
        } else if name == "llm-calls" {
            let record = store::find(tx, &collection, record_id, true)
                .await?
                .ok_or(WriteError::NotFound)?;
            if text(&record, "status") != Some("PENDING_REVIEW")
                || id_of(&record, "actor") != Some(user)
                || id_of(&record, "review").is_some()
            {
                return Err(WriteError::NotFound);
            }
            record
        } else {
            self.0
                .authority
                .submittable(&writer, tx, &collection, record_id)
                .await?
        };
        // (2) One pending request per record (R5).
        if crate::store::pending_on(tx, &name, record_id).await?.is_some() {
            return Err(conflict(
                APPROVAL_PENDING,
                "The record already has a pending approval request",
            ));
        }
        // (3) The process, and its pin (C4).
        let process = self
            .choose(&context, tx, &collection, &record, user, text(body, "process"))
            .await?;
        let mut pinned = Pinned::of_process(&process)?;
        // (4) The first step that holds, staffed (C5).
        let started = steps::start(&self.0, &context, tx, &writer, &collection, &record, &pinned, 0, user).await?;
        let step = started
            .as_ref()
            .and_then(|current| pinned.steps.get(current.index))
            .map(|step| step.name.clone());
        pinned.current = started;
        let user_id = json!(user.to_string());
        // Kn-dev spec p9/06 R26: the request sits at its record's node at submit (a `root`
        // collection's record at the root), whatever the caller's binding placed.
        let node = id_of(&record, core_model::tree::ORG_NODE_FIELD).or_else(|| tx.tenant().map(|t| t.as_uuid()));
        body.insert(
            core_model::tree::ORG_NODE_FIELD.into(),
            node.map_or(Value::Null, |node| json!(node.to_string())),
        );
        body.insert("record".into(), json!(record_id.to_string()));
        body.insert("process".into(), process.get("id").cloned().unwrap_or(Value::Null));
        body.insert("submittedBy".into(), user_id.clone());
        body.insert("submittedAt".into(), now());
        body.insert("recordEditability".into(), json!(pinned.record_editability));
        match step {
            Some(step) => {
                body.insert("status".into(), json!("PENDING"));
                body.insert("currentStep".into(), json!(step));
            }
            // Every step skipped: approved at once (C5).
            None => {
                body.insert("status".into(), json!("APPROVED"));
                body.insert("completedAt".into(), now());
                body.insert("completedBy".into(), user_id);
            }
        }
        body.insert("pinned".into(), pinned.to_value());
        Ok(())
    }

    /// Recall or cancel (C8): the caller may end the request this way.
    async fn end(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
        body: &Record,
    ) -> Result<(), WriteError> {
        let writer = caller(&self.0, &context, tx).await?;
        let submitter = id_of(stored, "submittedBy") == Some(writer.user());
        if !writer.admin() && !submitter {
            return Err(WriteError::Forbidden(
                "Only the submitter or an approvals admin ends a request".into(),
            ));
        }
        only(
            body,
            &ENDED,
            "a recall or a cancel sends status and completionComment alone",
        )?;
        match text(body, "status") {
            None => return Err(required("status", "a recall or a cancel sets status")),
            Some("RECALLED") => {
                let pinned = Pinned::of_request(stored)?;
                if !crate::meta::may_recall(writer.admin(), submitter, pinned.allow_recall) {
                    return Err(WriteError::Forbidden("This process does not allow recall".into()));
                }
            }
            Some("CANCELLED") => {
                if !writer.admin() {
                    return Err(WriteError::Forbidden(
                        "Only an approvals admin cancels a request".into(),
                    ));
                }
            }
            Some(_) => {
                return Err(WriteError::field(FieldError::new(
                    "status",
                    "enum",
                    "a request is RECALLED or CANCELLED",
                )));
            }
        }
        self.0.comment_length(tx.tenant(), body, "completionComment").await?;
        if text(stored, "status") != Some("PENDING") {
            return Err(conflict(APPROVAL_NOT_PENDING, "The request has ended"));
        }
        Ok(())
    }
}

impl PreLockHook for RequestHooks {
    fn lock<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>> {
        async move {
            // The engine's own writes hold every lock already.
            if matches!(context.actor, Actor::Platform(_)) {
                return Ok(None);
            }
            let requests = system(&context, REQUESTS)?;
            if let Some(request) = store::find(tx, requests, id, false).await? {
                lock_record(&context, tx, &request).await?;
            }
            Ok(None)
        }
        .boxed()
    }
}

impl AccessHook for RequestHooks {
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
            let empty = Record::new();
            let body = body.unwrap_or(&empty);
            match access {
                Access::Delete => Err(WriteError::MethodNotAllowed("DELETE")),
                Access::Create => only(body, &SUBMITTED, "a submit sends its record, process and comment alone"),
                Access::Update => {
                    let stored = stored.ok_or(WriteError::NotFound)?;
                    self.end(context, tx, stored, body).await
                }
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Who may end a request, and whether it still may be.
        StoredRead::each(&Trigger::AnyUpdate, REQUESTS, &["status", "submittedBy", "pinned"])
    }
}

impl NormalizeHook for RequestHooks {
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        // A user's recall or cancel ends the request now, by them.
        if let (Some(_), Some(user)) = (before, acting_user(&context)) {
            body.extend(ending(text(body, "status").unwrap_or_default(), Some(user)));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl DefaultsHook for RequestHooks {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move { self.submit(context, tx, record).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The record's pending request (R5). A process's condition may read record fields the
        // submitter cannot see, and the processes themselves need MANAGE_APPROVALS: D5 accepts
        // what a choice among them tells the submitter, as C5 does for the approvers it resolves
        // as the platform, so neither closes the submit.
        StoredRead::each(&Trigger::AnyCreate, REQUESTS, &["status"])
    }
}

impl EffectHook for RequestHooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            // The engine's own writes of a request carry their consequences already.
            let Some(user) = acting_user(&context) else {
                return Ok(Vec::new());
            };
            let id = id_of(stored, "id").ok_or_else(|| WriteError::Internal("a request without an id".into()))?;
            let (Some(collection), Some(record)) = (text(stored, "collection"), id_of(stored, "record")) else {
                return Err(WriteError::Internal("a request without its record".into()));
            };
            let pinned = Pinned::of_request(stored)?;
            let updates = |outcome| pinned.field_updates.of(outcome);
            let reference = |outcome| pinned.outcome_transitions.of(outcome);
            let mut pending = Vec::new();
            match previous {
                None => {
                    if let Some(current) = &pinned.current {
                        let step = pinned.steps.get(current.index).map_or("", |s| s.name.as_str());
                        pending.extend(assign(&context, tx, stored, current, step, Some(user)).await?);
                    }
                    pending.extend(
                        apply_updates(
                            &context,
                            tx,
                            id,
                            Some(user),
                            collection,
                            record,
                            Outcome::Submit,
                            updates(Outcome::Submit),
                        )
                        .await?,
                    );
                    pending.extend(
                        apply_transition(
                            &self.0,
                            &context,
                            tx,
                            id,
                            Some(user),
                            collection,
                            record,
                            reference(Outcome::Submit),
                            text(stored, "comment"),
                        )
                        .await?,
                    );
                    if text(stored, "status") == Some("APPROVED") {
                        pending.extend(
                            apply_updates(
                                &context,
                                tx,
                                id,
                                Some(user),
                                collection,
                                record,
                                Outcome::Approve,
                                updates(Outcome::Approve),
                            )
                            .await?,
                        );
                        pending.extend(
                            apply_transition(
                                &self.0,
                                &context,
                                tx,
                                id,
                                Some(user),
                                collection,
                                record,
                                reference(Outcome::Approve),
                                text(stored, "comment"),
                            )
                            .await?,
                        );
                    }
                }
                Some(previous) if text(previous, "status") == Some("PENDING") => {
                    pending.extend(cancel_pending(&context, tx, id, Some(user)).await?);
                    if text(stored, "status") == Some("RECALLED") {
                        pending.extend(
                            apply_updates(
                                &context,
                                tx,
                                id,
                                Some(user),
                                collection,
                                record,
                                Outcome::Recall,
                                updates(Outcome::Recall),
                            )
                            .await?,
                        );
                        pending.extend(
                            apply_transition(
                                &self.0,
                                &context,
                                tx,
                                id,
                                Some(user),
                                collection,
                                record,
                                reference(Outcome::Recall),
                                text(stored, "completionComment"),
                            )
                            .await?,
                        );
                    }
                }
                Some(_) => {}
            }
            Ok(pending)
        }
        .boxed()
    }
}
