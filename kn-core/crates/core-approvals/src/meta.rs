//! A record read's `meta.approval` (kn-dev spec p3/12 C1): what the caller may do about the
//! record's approval now, from the engine's own rules, so a page decides what to show without
//! reading processes (which need `MANAGE_APPROVALS`).
//!
//! [`ApprovalMeta::prepare`] is one indexed query in the read's `TenantTx`: whether the
//! collection has an active process (`approval_process_collection`) and the record's pending
//! request (`approval_request_pending`). Neither found, the member is absent and the read asks
//! nothing more. Otherwise [`ApprovalMeta::finish`] looks up the caller's own `PENDING`
//! assignment and builds [`state`] from the read's facts about the caller. Every member is a hint:
//! each write still runs its own checks (spec p3/11 C3, C6, C8, C11).
//!
//! Processes are read from the database, not from a registry: the pending-request probe is needed
//! on every read anyway, so a registry would save no round trip, and no cache means nothing to
//! refresh (rule 3).

use core_api::error::ApiError;
use core_api::record_meta::{MetaCaller, RecordMeta};
use core_metadata::lock::Editability;
use core_model::Prefixes;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::MANAGE_APPROVALS;

/// The member's name under the resource's `meta`.
pub const MEMBER: &str = "approval";
/// The collections the served ids name, for their prefixes (kn-dev spec p10/09 R14).
const REQUESTS: &str = "approval-requests";
const ASSIGNMENTS: &str = "approval-assignments";
const USERS: &str = "users";
/// The permission an approver needs to stay available (spec p3/11 C6).
const API_ACCESS: &str = "API_ACCESS";

/// The record's pending request, as the state needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// The request's id.
    pub request: Uuid,
    /// The submitter.
    pub submitted_by: Uuid,
    /// The current step's name.
    pub current_step: String,
    /// The pinned process's editability (C11).
    pub editability: Editability,
    /// Whether the pinned process lets its submitter recall (C8).
    pub allow_recall: bool,
}

/// What the read knows of its caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    /// The signed-in user.
    pub user: Uuid,
    /// Holds `MANAGE_APPROVALS`.
    pub admin: bool,
    /// Still available to decide (spec p3/11 C6): holds `API_ACCESS`. The read itself shows they
    /// are an active user who reads the record.
    pub available: bool,
    /// Passes the record's update gate (spec p3/11 C3 step 1).
    pub may_update: bool,
    /// Owner-exempt for `edit` on the collection.
    pub edit_exempt: bool,
    /// Owner-exempt for `delete` on the collection.
    pub delete_exempt: bool,
}

/// Spec p3/11 C8's `RECALLED` check: an approvals admin, or the submitter while the pinned process
/// allows recall. The write ([`crate::submit`]) and the state both ask it.
pub fn may_recall(admin: bool, submitter: bool, allow_recall: bool) -> bool {
    admin || (submitter && allow_recall)
}

/// Spec p3/11 C11: whether `editability` refuses the caller's update and delete of the record even
/// with the right to make them (`(update, delete)`), as the pipeline's record lock decides.
pub fn locked(editability: Editability, edit_exempt: bool, delete_exempt: bool) -> (bool, bool) {
    match editability {
        Editability::Locked => (true, true),
        Editability::AdminOnly => (!edit_exempt, !delete_exempt),
    }
}

/// The member's value, or `None` (absent) when the collection has no active process and the
/// record no pending request. `assignment` is the caller's own `PENDING` assignment, if any. Every
/// id is served in its wire form, as the approvals' own routes serve and take it.
pub fn state(
    prefixes: &Prefixes,
    active: bool,
    pending: Option<&Pending>,
    assignment: Option<Uuid>,
    caller: &Caller,
) -> Option<Value> {
    let Some(pending) = pending else {
        return active.then(|| json!({"submittable": caller.may_update, "pending": null}));
    };
    let (update, delete) = locked(pending.editability, caller.edit_exempt, caller.delete_exempt);
    let submitter = pending.submitted_by == caller.user;
    let mut value = json!({
        "request": prefixes.wire(REQUESTS, &pending.request.to_string()),
        "submittedBy": prefixes.wire(USERS, &pending.submitted_by.to_string()),
        "currentStep": pending.current_step,
        "recallable": may_recall(caller.admin, submitter, pending.allow_recall),
        "cancellable": caller.admin,
        "locked": {"update": update, "delete": delete},
    });
    if let Some(assignment) = assignment.filter(|_| caller.available) {
        value["assignment"] = json!(prefixes.wire(ASSIGNMENTS, &assignment.to_string()));
    }
    Some(json!({"submittable": false, "pending": value}))
}

/// What [`ApprovalMeta::prepare`] found, carried to [`ApprovalMeta::finish`].
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Found {
    active: bool,
    request: Option<Uuid>,
    submitted_by: Option<Uuid>,
    current_step: Option<String>,
    editability: Option<String>,
    allow_recall: Option<bool>,
}

impl Found {
    fn pending(&self) -> Option<Pending> {
        Some(Pending {
            request: self.request?,
            submitted_by: self.submitted_by?,
            current_step: self.current_step.clone().unwrap_or_default(),
            editability: Editability::parse(self.editability.as_deref().unwrap_or_default()),
            allow_recall: self.allow_recall.unwrap_or(false),
        })
    }
}

/// The active-process probe and the pending-request probe, in one statement.
const FOUND: &str = "SELECT EXISTS (SELECT 1 FROM approval_process p \
                     WHERE p.tenant_id = $1 AND p.collection = $2 AND p.active) AS active, \
     r.id, r.submitted_by, r.current_step, r.record_editability, \
     (r.pinned ->> 'allowRecall')::boolean AS allow_recall \
     FROM (SELECT 1) AS one \
     LEFT JOIN approval_request r ON r.tenant_id = $1 AND r.collection_name = $2 \
     AND r.record_id = $3 AND r.status = 'PENDING'";

/// The caller's own pending assignment on the request.
const ASSIGNED: &str = "SELECT id FROM approval_assignment \
     WHERE tenant_id = $1 AND request_id = $2 AND approver_id = $3 AND status = 'PENDING' \
     ORDER BY step_index, created_at, id LIMIT 1";

fn failed(what: &'static str) -> impl Fn(sqlx::Error) -> ApiError {
    move |e| ApiError::internal(&format!("approval state {what}: {e}"))
}

/// The `meta.approval` member, registered in `main()` with `RecordsState::with_meta`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApprovalMeta;

type Row = (
    bool,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<bool>,
);

impl RecordMeta for ApprovalMeta {
    fn member(&self) -> &'static str {
        MEMBER
    }

    fn prepare<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<Value>, ApiError>> {
        async move {
            let tenant = tx.tenant().as_uuid();
            let (active, request, submitted_by, current_step, editability, allow_recall): Row = sqlx::query_as(FOUND)
                .bind(tenant)
                .bind(collection)
                .bind(id)
                .fetch_one(tx.conn())
                .await
                .map_err(failed("lookup"))?;
            if !active && request.is_none() {
                return Ok(None);
            }
            let found = Found {
                active,
                request,
                submitted_by,
                current_step,
                editability,
                allow_recall,
            };
            serde_json::to_value(found)
                .map(Some)
                .map_err(|e| ApiError::internal(&e))
        }
        .boxed()
    }

    fn finish<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        prepared: Value,
        caller: &'a MetaCaller<'a>,
    ) -> BoxFuture<'a, Result<Value, ApiError>> {
        async move {
            let found: Found = serde_json::from_value(prepared).map_err(|e| ApiError::internal(&e))?;
            let pending = found.pending();
            let facts = Caller {
                user: caller.user,
                admin: (caller.holds)(MANAGE_APPROVALS),
                available: (caller.holds)(API_ACCESS),
                may_update: caller.may_update,
                edit_exempt: caller.edit_exempt,
                delete_exempt: caller.delete_exempt,
            };
            let assignment = match &pending {
                Some(pending) if facts.available => sqlx::query_scalar(ASSIGNED)
                    .bind(tx.tenant().as_uuid())
                    .bind(pending.request)
                    .bind(caller.user)
                    .fetch_optional(tx.conn())
                    .await
                    .map_err(failed("assignment"))?,
                _ => None,
            };
            Ok(state(caller.prefixes, found.active, pending.as_ref(), assignment, &facts).unwrap_or(Value::Null))
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn user(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn prefixes() -> Prefixes {
        Prefixes::of([(REQUESTS, "apr"), (ASSIGNMENTS, "aas"), (USERS, "usr")])
    }

    fn pending(editability: Editability, allow_recall: bool) -> Pending {
        Pending {
            request: user(10),
            submitted_by: user(1),
            current_step: "Review".into(),
            editability,
            allow_recall,
        }
    }

    fn caller(n: u128) -> Caller {
        Caller {
            user: user(n),
            available: true,
            may_update: true,
            ..Caller::default()
        }
    }

    /// No active process and nothing pending: the member is absent.
    #[test]
    fn absent_without_process_or_request() {
        assert_eq!(state(&prefixes(), false, None, None, &caller(1)), None);
        let found = Found {
            active: false,
            request: None,
            submitted_by: None,
            current_step: None,
            editability: None,
            allow_recall: None,
        };
        assert_eq!(found.pending(), None);
        assert!(state(&prefixes(), true, None, None, &caller(1)).is_some());
        assert!(
            state(
                &prefixes(),
                false,
                Some(&pending(Editability::Locked, false)),
                None,
                &caller(1)
            )
            .is_some()
        );
    }

    /// Submittable needs an active process, nothing pending and the record's update gate.
    #[test]
    fn submittable_needs_update_and_nothing_pending() {
        let state_of = |active, pending: Option<&Pending>, may_update| {
            let caller = Caller {
                may_update,
                ..caller(1)
            };
            state(&prefixes(), active, pending, None, &caller).unwrap()["submittable"].clone()
        };
        assert_eq!(state_of(true, None, true), json!(true));
        assert_eq!(state_of(true, None, false), json!(false));
        let pending = pending(Editability::Locked, false);
        assert_eq!(state_of(true, Some(&pending), true), json!(false));
        assert_eq!(
            state(&prefixes(), true, None, None, &caller(1)),
            Some(json!({"submittable": true, "pending": null}))
        );
    }

    /// The pending request's ids and step; the assignment only when one is the caller's.
    #[test]
    fn pending_serves_only_the_callers_assignment() {
        let pending = pending(Editability::Locked, false);
        let served = state(&prefixes(), true, Some(&pending), Some(user(20)), &caller(2)).unwrap();
        assert_eq!(
            served["pending"],
            json!({
                "request": "apr_000000000000000000000A", "submittedBy": "usr_0000000000000000000001", "currentStep": "Review",
                "assignment": "aas_000000000000000000000K", "recallable": false, "cancellable": false,
                "locked": {"update": true, "delete": true},
            })
        );
        let reader = state(&prefixes(), true, Some(&pending), None, &caller(3)).unwrap();
        assert!(reader["pending"].get("assignment").is_none(), "{reader}");
    }

    /// Recall: the submitter while the pin allows it, or an approvals admin; cancel: the admin.
    #[test]
    fn recallable_follows_the_pinned_process_and_admins() {
        let flags = |allow, who: Caller| {
            let served = state(
                &prefixes(),
                true,
                Some(&pending(Editability::Locked, allow)),
                None,
                &who,
            )
            .unwrap();
            (
                served["pending"]["recallable"].clone(),
                served["pending"]["cancellable"].clone(),
            )
        };
        let admin = Caller {
            admin: true,
            ..caller(5)
        };
        assert_eq!(flags(true, caller(1)), (json!(true), json!(false)));
        assert_eq!(flags(false, caller(1)), (json!(false), json!(false)));
        assert_eq!(flags(true, caller(2)), (json!(false), json!(false)));
        assert_eq!(flags(false, admin), (json!(true), json!(true)));
        assert!(may_recall(true, false, false));
        assert!(!may_recall(false, true, false));
    }

    /// `LOCKED` refuses both; `ADMIN_ONLY` refuses what the profile is not owner-exempt for.
    #[test]
    fn locked_follows_admin_only_exemptions() {
        assert_eq!(locked(Editability::Locked, true, true), (true, true));
        assert_eq!(locked(Editability::AdminOnly, true, false), (false, true));
        assert_eq!(locked(Editability::AdminOnly, false, true), (true, false));
        assert_eq!(locked(Editability::AdminOnly, false, false), (true, true));
        let exempt = Caller {
            edit_exempt: true,
            delete_exempt: true,
            ..caller(2)
        };
        let served = state(
            &prefixes(),
            true,
            Some(&pending(Editability::AdminOnly, false)),
            None,
            &exempt,
        )
        .unwrap();
        assert_eq!(served["pending"]["locked"], json!({"update": false, "delete": false}));
    }

    /// A reader who may not update still sees what the lock would refuse.
    #[test]
    fn locked_is_true_for_a_reader_who_cannot_update() {
        let reader = Caller {
            may_update: false,
            ..caller(3)
        };
        let served = state(
            &prefixes(),
            true,
            Some(&pending(Editability::AdminOnly, false)),
            None,
            &reader,
        )
        .unwrap();
        assert_eq!(served["pending"]["locked"], json!({"update": true, "delete": true}));
    }

    /// An approver who is no longer available is served no assignment.
    #[test]
    fn unavailable_approver_has_no_assignment() {
        let gone = Caller {
            available: false,
            ..caller(2)
        };
        let served = state(
            &prefixes(),
            true,
            Some(&pending(Editability::Locked, false)),
            Some(user(20)),
            &gone,
        )
        .unwrap();
        assert!(served["pending"].get("assignment").is_none(), "{served}");
    }
}
