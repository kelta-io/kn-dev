//! A step starts by assigning available approvers (kn-dev spec p3/11 C5). From a position, the
//! steps are taken in order: one whose condition is false is skipped, and the first that holds
//! starts. A condition that fails to evaluate holds: a step is never skipped by an error. Each
//! entry resolves to a user as the platform: `user` by email, `field` from the record,
//! `submitterManager` from the submitter's `managerId`. The submitter is excluded unless the
//! pin allows self-approval, and every approver must be available. Without `requireAll`, the
//! step needs one; with it, every entry must resolve to a distinct available approver, so a
//! two-person rule never silently becomes one. An approver without a live assignment that covers
//! the record's node (ancestor-or-self) is unavailable too (kn-dev spec p9/06 R28).

use core_authz::approvals::Writer;
use core_metadata::WriteError;
use core_metadata::hooks::HookContext;
use core_metadata::rules;
use core_metadata::store::{self, Record, Tx};
use core_model::Collection;
use serde_json::{Map, json};
use uuid::Uuid;

use crate::pinned::{Approver, Current, Pinned};
use crate::{APPROVER_UNAVAILABLE, Approvals, USERS, id_of, system, tenant_tx};

/// `409 APPROVER_UNAVAILABLE` naming step `step`.
fn unavailable(step: &str) -> WriteError {
    WriteError::Conflict {
        code: APPROVER_UNAVAILABLE,
        detail: format!("The step {step} has no available approver"),
        meta: Map::from_iter([("step".to_owned(), json!(step))]),
    }
}

/// Kn-dev spec p9/06 R28: the live assignment `user` holds at `node` or its nearest ancestor.
async fn covering(tx: &mut Tx<'_, '_>, user: Uuid, node: Uuid) -> Result<Option<Uuid>, WriteError> {
    Ok(core_org_tree::hop::covering(tenant_tx(tx)?, user, node)
        .await
        .map_err(WriteError::Database)?
        .map(|(assignment, _)| assignment))
}

/// The user entry `approver` names, read as the platform; `None` when it names nobody.
async fn resolve(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    approver: &Approver,
    record: &Record,
    submitter: Uuid,
) -> Result<Option<Uuid>, WriteError> {
    let users = system(context, USERS)?;
    if let Some(email) = &approver.user {
        let found = store::find_by(tx, users, "email", &json!(email.to_lowercase())).await?;
        return Ok(found.first().and_then(|user| id_of(user, "id")));
    }
    if let Some(field) = &approver.field {
        return Ok(id_of(record, field));
    }
    if approver.submitter_manager == Some(true) {
        let submitter = store::find(tx, users, submitter, false).await?;
        return Ok(submitter.as_ref().and_then(|user| id_of(user, "managerId")));
    }
    Ok(None)
}

/// The first step from position `from` of `pinned` that holds for record `record` of
/// `collection`, started: its index and approvers. `None` when no step remains, which approves
/// the request. A step that holds but cannot be staffed is `409 APPROVER_UNAVAILABLE`.
#[allow(clippy::too_many_arguments)]
pub async fn start(
    approvals: &Approvals,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    writer: &Writer,
    collection: &Collection,
    record: &Record,
    pinned: &Pinned,
    from: usize,
    submitter: Uuid,
) -> Result<Option<Current>, WriteError> {
    let remaining = pinned.steps.get(from..).unwrap_or_default();
    let conditions: Vec<(usize, &str)> = remaining
        .iter()
        .enumerate()
        .filter_map(|(offset, step)| {
            step.condition
                .as_deref()
                .filter(|c| !c.trim().is_empty())
                .map(|c| (from + offset, c))
        })
        .collect();
    let expressions: Vec<&str> = conditions.iter().map(|(_, c)| *c).collect();
    let answers =
        rules::evaluate_conditions(&approvals.settings, tx.tenant(), collection, record, &expressions).await?;
    // Kn-dev spec p9/06 R28: the node the request sits at, the record's (a `root` collection's
    // record sits at the root).
    let node = id_of(record, core_model::tree::ORG_NODE_FIELD)
        .or_else(|| tx.tenant().map(|t| t.as_uuid()))
        .ok_or_else(|| WriteError::Internal("approvals are written in a tenant transaction".into()))?;
    let skipped = |index: usize| {
        conditions
            .iter()
            .zip(&answers)
            .any(|((at, _), answer)| *at == index && *answer == Some(false))
    };
    for (offset, step) in remaining.iter().enumerate() {
        let index = from + offset;
        if skipped(index) {
            continue;
        }
        let mut approvers: Vec<Uuid> = Vec::new();
        for entry in &step.approvers {
            let user = resolve(context, tx, entry, record, submitter).await?;
            let usable = match user {
                Some(user) if user == submitter && !pinned.allow_self_approval => None,
                Some(user) => match covering(tx, user, node).await? {
                    Some(assignment)
                        if approvals
                            .authority
                            .available(writer, tx, user, collection, Some(assignment))
                            .await? =>
                    {
                        Some(user)
                    }
                    _ => None,
                },
                None => None,
            };
            match usable {
                Some(user) if !approvers.contains(&user) => approvers.push(user),
                // A collapsed duplicate counts as missing under requireAll.
                _ if step.require_all => return Err(unavailable(&step.name)),
                _ => {}
            }
        }
        if approvers.is_empty() {
            return Err(unavailable(&step.name));
        }
        return Ok(Some(Current { index, approvers }));
    }
    Ok(None)
}
