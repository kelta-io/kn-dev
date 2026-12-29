//! Offboarding (kn-dev spec p9/12 R22–R28, R57, **security path**): the start, the freeze and the
//! cancel of an offboarding, and the one compare-and-set of its status.
//!
//! - [`start`] (R23): under the tenant's tree lock, in order: the node is not the root
//!   (`ORG_NODE_ROOT`); neither it, an ancestor nor a descendant is frozen (`ORG_NODE_OFFBOARDING`);
//!   its own status is `SUSPENDED` (`ORG_NODE_NOT_SUSPENDED`). Then the row (`EXPORTING`, the
//!   requester's user and assignment, the subtree's node count) and the node's `offboarding_id`.
//! - [`cancel`] (R28): under the tree lock, the row locked; from `EXPORTING`, `EXPORT_FAILED`,
//!   `EXPORTED` or `PURGE_SCHEDULED` only: the node's `offboarding_id` cleared, the export's parts
//!   deleted, the row `CANCELLED` by [`transition`].
//! - [`transition`] (R57): `UPDATE … WHERE id AND status = <from> RETURNING`, the only status write.
//! - [`FROZEN`] and [`UNFROZEN`] (R27): every table with an `org_node_id` column, those the trigger
//!   `kn_org_node_frozen` guards and the others with their reason.
//!
//! Every statement runs in the caller's `TenantTx`; the routes and the flow tool are kn-core's
//! `org_lifecycle`. The freeze itself is the trigger (migration `0161_org_node_freeze.sql`) and the
//! pipeline's prechecks (`core_metadata::placement::refuse_frozen`).

use std::time::Duration;

use kn_db::{DbError, TenantTx};
use uuid::Uuid;

/// `409 ORG_NODE_OFFBOARDING`.
pub const ORG_NODE_OFFBOARDING: &str = core_metadata::error::ORG_NODE_OFFBOARDING;
/// `409 ORG_NODE_NOT_SUSPENDED` (R23).
pub const ORG_NODE_NOT_SUSPENDED: &str = "ORG_NODE_NOT_SUSPENDED";
/// `409 ORG_NODE_ROOT` (R23).
pub const ORG_NODE_ROOT: &str = "ORG_NODE_ROOT";
/// `409 INVALID_STATUS_TRANSITION` (R28, R57).
pub const INVALID_STATUS_TRANSITION: &str = "INVALID_STATUS_TRANSITION";

/// An offboarding's statuses (R57).
pub mod status {
    /// The export runs.
    pub const EXPORTING: &str = "EXPORTING";
    /// The export failed; the requester may restart it.
    pub const EXPORT_FAILED: &str = "EXPORT_FAILED";
    /// The export is complete and waits for the requester's confirmation.
    pub const EXPORTED: &str = "EXPORTED";
    /// Confirmed: the purge runs at `notBefore`.
    pub const PURGE_SCHEDULED: &str = "PURGE_SCHEDULED";
    /// The purge runs.
    pub const PURGING: &str = "PURGING";
    /// A reference from outside stopped the purge.
    pub const PURGE_BLOCKED: &str = "PURGE_BLOCKED";
    /// Final: the subtree is erased.
    pub const PURGED: &str = "PURGED";
    /// Final: the offboarding was cancelled.
    pub const CANCELLED: &str = "CANCELLED";
}

/// The statuses a cancel moves from (R28, R57).
pub const CANCELLABLE: [&str; 4] = [
    status::EXPORTING,
    status::EXPORT_FAILED,
    status::EXPORTED,
    status::PURGE_SCHEDULED,
];

/// The tables the trigger `kn_org_node_frozen` guards (R27), besides every user collection's
/// table (core-storage gives each one `DdlOp::CreateFrozenTrigger`). `org_node_domain` takes it on
/// `INSERT` only: removing a domain from a frozen node stays allowed (R26, R39). So do slice 09's
/// node-bound sign-in rows (`org_node_email_domain`, `oidc_provider`, `auth_method`): none is
/// added at a frozen node, and each may be removed so the purge can start (R39).
pub const FROZEN: [&str; 10] = [
    "org_node",
    "org_assignment",
    "setting_value",
    "org_node_invitation",
    "document",
    "form_document",
    "org_node_domain",
    "org_node_email_domain",
    "oidc_provider",
    "auth_method",
];

/// The tables with an `org_node_id` column the trigger does not guard, each with its reason
/// (R27). `freeze_trigger_covers_node_tables` fails on a table in neither list.
pub const UNFROZEN: [(&str, &str); 37] = [
    (
        "flow_run",
        "work: none starts in a suspended subtree (06 R2), and work there may still end (06 R4, R17)",
    ),
    ("flow_run_step", "work: a run's steps end with it"),
    ("flow_signal", "work: a run's signals are dropped with it"),
    ("bulk_job", "work: a bulk job may still end (R17)"),
    ("bulk_job_row", "work: a bulk job's rows"),
    ("bulk_job_result", "work: a bulk job's results"),
    (
        "approval_request",
        "work: a request above the node may still be decided (R18, 06 R29)",
    ),
    ("approval_assignment", "work: an approver's assignment of a request"),
    ("job_queue", "work: queued jobs end at their hop (06 R3)"),
    ("job_queue_dead", "work: dead jobs are the queue's"),
    (
        "defined_value_revalidation_job",
        "work: a revalidation may end during a freeze (p10/11)",
    ),
    (
        "defined_value_revalidation_page_record",
        "work: internal receipts follow their queued page (p10/11)",
    ),
    ("outbox", "events: a committed write's events must still go out"),
    ("outbox_dead", "events: the dead letters of the outbox"),
    (
        "personal_access_token",
        "credentials: revoking a token must not wait on a freeze (02 R30)",
    ),
    ("custom_host", "routing: a removed domain releases its host (R39)"),
    (
        "org_node_offboarding",
        "the offboarding itself: its status moves while the subtree is frozen",
    ),
    (
        "org_node_usage",
        "a meter (p9/11 R9): its counter triggers follow the counted rows, which the freeze already guards, and a purge's deletes",
    ),
    (
        "org_node_period_usage",
        "a meter (p9/11): counts a period's use at the node, written beside the tenant's total; a purge deletes its rows",
    ),
    (
        "analytics_key",
        "analytics (p10/17): a tenant-level row at the root, which never freezes",
    ),
    (
        "analytics_schema_applied",
        "analytics (p10/17): a tenant-level row at the root, which never freezes",
    ),
    (
        "analytics_schema_change",
        "analytics (p10/17): a tenant-level row at the root, which never freezes",
    ),
    (
        "audit_touch_window",
        "audit (p10/19): the touch coalescing windows, a log's bookkeeping",
    ),
    (
        "calculation_run",
        "work: a calculation run ends where it started (p10/06)",
    ),
    ("calculation_subject", "work: a run's subjects end with it (p10/06)"),
    (
        "calculation_subject_input",
        "work: a run's subject inputs end with it (p10/06)",
    ),
    (
        "data_snapshot",
        "derived: a frozen copy a run or a reader holds (p10/07)",
    ),
    ("data_snapshot_item", "derived: a snapshot's items (p10/07)"),
    (
        "defined_value_revalidation_result",
        "work: a revalidation's results end with its job (p10/11)",
    ),
    (
        "field_definition",
        "configuration of a dynamic field, written through its collection, which a freeze refuses (p10/11)",
    ),
    (
        "field_definition_set",
        "configuration of a dynamic field, written through its collection, which a freeze refuses (p10/11)",
    ),
    ("llm_call", "log: a call's record ends where the call ran (p10/12)"),
    (
        "org_assignment_node",
        "reach: an assignment's extra nodes follow its assignment, which the freeze guards (p10/10)",
    ),
    (
        "record_transition",
        "log: a transition's record, written with the record (p10/01)",
    ),
    (
        "record_entry",
        "log: a note or task is written with its record's update, which a freeze already refuses (p8/25 R5, R12)",
    ),
    ("audit_queue.outbox", "events: the audit queue's outbox, as the outbox"),
    (
        "audit_queue.outbox_dead",
        "events: the audit queue's dead letters, as the outbox's",
    ),
];

/// The purge's phases, in order (R40–R51). The row's `phase` names the one it is in.
pub mod phase {
    /// R41: unfinished work ended; the queues' rows at S deleted.
    pub const WORK: &str = "work";
    /// R42: the subtree's other rows.
    pub const OTHER: &str = "other";
    /// R43: the records, page by page.
    pub const RECORDS: &str = "records";
    /// R44: the history of records deleted before.
    pub const HISTORY: &str = "history";
    /// R48: assignments and their tokens.
    pub const ASSIGNMENTS: &str = "assignments";
    /// R49: the accounts only S held.
    pub const USERS: &str = "users";
    /// R51: the nodes, their closure and the tombstones.
    pub const NODES: &str = "nodes";
    /// Every phase, in order.
    pub const ALL: [&str; 7] = [WORK, OTHER, RECORDS, HISTORY, ASSIGNMENTS, USERS, NODES];
}

/// R46: each kn-core table with an `org_node_id` column whose rows at S the purge deletes, with
/// the phase that deletes them. R51's last probe reads every one.
pub const PURGED: [(&str, &str); 33] = [
    ("job_queue", phase::WORK),
    ("job_queue_dead", phase::WORK),
    ("outbox_dead", phase::WORK),
    ("flow_run", phase::OTHER),
    ("flow_run_step", phase::OTHER),
    ("flow_signal", phase::OTHER),
    ("bulk_job", phase::OTHER),
    ("bulk_job_row", phase::OTHER),
    ("bulk_job_result", phase::OTHER),
    ("approval_request", phase::OTHER),
    ("approval_assignment", phase::OTHER),
    ("form_document", phase::OTHER),
    ("document", phase::OTHER),
    ("org_node_invitation", phase::OTHER),
    ("setting_value", phase::OTHER),
    ("org_assignment", phase::ASSIGNMENTS),
    ("personal_access_token", phase::ASSIGNMENTS),
    ("calculation_subject_input", phase::OTHER),
    ("calculation_subject", phase::OTHER),
    ("calculation_run", phase::OTHER),
    ("data_snapshot_item", phase::OTHER),
    ("data_snapshot", phase::OTHER),
    ("defined_value_revalidation_result", phase::OTHER),
    ("defined_value_revalidation_job", phase::OTHER),
    ("field_definition", phase::OTHER),
    ("field_definition_set", phase::OTHER),
    ("llm_call", phase::OTHER),
    ("record_transition", phase::OTHER),
    ("record_entry", phase::OTHER),
    ("audit_touch_window", phase::OTHER),
    ("org_assignment_node", phase::OTHER),
    ("org_node_usage", phase::NODES),
    ("org_node_period_usage", phase::NODES),
];

/// R46: the tables with an `org_node_id` column whose rows at S block the purge instead (R39):
/// the provider removes them first.
pub const BLOCKING: [(&str, &str); 5] = [
    (
        "org_node_domain",
        "a custom domain at S (10 R7): the provider removes it (R39)",
    ),
    (
        "org_node_email_domain",
        "an email domain at S (09 R5): configuration, removed through its API so its audit and events go out (R39)",
    ),
    (
        "oidc_provider",
        "an OIDC provider bound to a node of S (09 R12): configuration, removed through its API (R39)",
    ),
    (
        "auth_method",
        "a sign-in method bound to a node of S (09 R12): configuration, removed through its API (R39)",
    ),
    (
        "custom_host",
        "a domain's host, held only while its domain exists (10 R12): it goes with the domain",
    ),
];

/// R46, R52: the relations with an `org_node_id` column the purge leaves alone.
pub const KEPT: [(&str, &str); 9] = [
    (
        "defined_value_revalidation_page_record",
        "internal receipts end with their queue entry; a page still running outside S needs them to resume or finish",
    ),
    (
        "org_node_offboarding",
        "the offboarding itself, kept forever with its counts (R29, R53)",
    ),
    (
        "outbox",
        "the purge's own `records.purged` and `org-node.purged` events, published and removed by the relay (rule 8)",
    ),
    (
        "analytics_key",
        "the analytics layer's tenant-level row, held at the root, which a purge never removes (p10/17)",
    ),
    (
        "analytics_column_catalog",
        "a read-only projection of analytics_schema_applied with no rows of its own (p10/17 R43)",
    ),
    (
        "analytics_schema_applied",
        "the analytics layer's tenant-level row, held at the root, which a purge never removes (p10/17)",
    ),
    (
        "analytics_schema_change",
        "the analytics layer's tenant-level row, held at the root, which a purge never removes (p10/17)",
    ),
    (
        "audit_queue.outbox",
        "audit events, ids and counts only, kept by the audit log's retention (R52)",
    ),
    (
        "audit_queue.outbox_dead",
        "the audit queue's dead letters, kept by its retention (R52)",
    ),
];

/// R46: the tables with a typed record-id column (`record_id` beside a collection column), and
/// what the purge does with a row naming a record of S: the phase that deletes it, or why it stays.
pub const RECORD_IDS: [(&str, &str); 17] = [
    (
        "data_record_version",
        "deleted: R43 for a purged record, R44 for one deleted before",
    ),
    ("kn_data.search_document", "deleted with its record (R43)"),
    ("search_retry", "deleted with its record (R43)"),
    (
        "bulk_job_result",
        "deleted at S (R42), and outside S when it names a purged record (R42)",
    ),
    (
        "approval_request",
        "deleted at S (R42); a request bound outside S is work outside S, kept by its retention (R52)",
    ),
    (
        "approval_assignment",
        "deleted at S (R42); outside S, as its request (R52)",
    ),
    (
        "flow_run",
        "deleted at S (R42); a run bound outside S is kept by flow-run retention (R52)",
    ),
    (
        "record_version",
        "configuration history: config records are never at a node (05 R12), so it names none of S",
    ),
    (
        "audit_touch_window",
        "deleted at S (R42): the row sits at the node of the record it names",
    ),
    (
        "data_snapshot_item",
        "deleted at S (R42): the row sits at the node of the record it names",
    ),
    (
        "defined_value_revalidation_result",
        "deleted at S (R42): the row sits at the node of the record it names",
    ),
    (
        "defined_value_revalidation_page_record",
        "internal receipts end with their queue entry, including in the work phase (R41)",
    ),
    (
        "record_transition",
        "deleted at S (R42): the row sits at the node of the record it names",
    ),
    (
        "record_entry",
        "deleted at S (R42): the row sits at the node of the record it names (p8/25)",
    ),
    (
        "erasure_request_item",
        "kept: a request's plan names the ids of its records and no value, with the request (p10/08)",
    ),
    (
        "record_tombstone",
        "kept: ids and times only, no value, pruned by its own retention (p10/17 R16)",
    ),
    (
        "org_node_purged_record",
        "the purge's ledger (R36), deleted with the export (R37)",
    ),
];

/// A refusal of [`start`] or [`cancel`], with what its answer carries.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    /// `409 ORG_NODE_ROOT`.
    #[error("the root is never offboarded")]
    Root,
    /// `409 ORG_NODE_OFFBOARDING`: the node, an ancestor or a descendant is frozen.
    #[error("an offboarding already freezes the node, an ancestor or a descendant")]
    Frozen {
        /// That offboarding's id.
        offboarding: Uuid,
    },
    /// `409 ORG_NODE_NOT_SUSPENDED`.
    #[error("the node's own status is {status}, not SUSPENDED")]
    NotSuspended {
        /// The node's status.
        status: String,
    },
    /// `404`: no such node, or no such offboarding.
    #[error("not found")]
    NotFound,
    /// `409 INVALID_STATUS_TRANSITION`.
    #[error("an offboarding in {from} cannot become {to}")]
    Transition {
        /// The row's status.
        from: String,
        /// The status asked for.
        to: String,
    },
    /// The database failed (the tree lock past its timeout is [`DbError::LockTimeout`]).
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        Refusal::Db(error.into())
    }
}

/// An offboarding [`start`] wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Started {
    /// The row's id.
    pub id: Uuid,
    /// The subtree's node count.
    pub node_count: i32,
}

/// The requester of R23: the user and its root assignment, the export's reader (R30, R35).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requester {
    /// The user.
    pub user: Uuid,
    /// Its assignment at the root.
    pub assignment: Uuid,
}

const NODE: &str = "SELECT parent_id, status FROM org_node WHERE tenant_id = $1 AND id = $2";
const FROZEN_AROUND: &str = "SELECT n.offboarding_id FROM org_node_closure c \
     JOIN org_node n ON n.tenant_id = c.tenant_id AND n.offboarding_id IS NOT NULL \
      AND (n.id = c.ancestor_id OR n.id = c.descendant_id) \
     WHERE c.tenant_id = $1 AND (c.descendant_id = $2 OR c.ancestor_id = $2) \
     ORDER BY n.offboarding_id LIMIT 1";
const NODE_COUNT: &str = "SELECT count(*) FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2";
const INSERT: &str = "INSERT INTO org_node_offboarding \
     (id, tenant_id, org_node_id, status, node_count, requested_by, requested_assignment_id, created_by, updated_by) \
     VALUES ($1, $2, $3, 'EXPORTING', $4, $5, $6, $5, $5)";
const FREEZE: &str =
    "UPDATE org_node SET offboarding_id = $3 WHERE tenant_id = $1 AND id = $2 AND offboarding_id IS NULL";
const LOCK_ROW: &str =
    "SELECT org_node_id, status FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2 FOR UPDATE";
const UNFREEZE: &str =
    "UPDATE org_node SET offboarding_id = NULL WHERE tenant_id = $1 AND id = $2 AND offboarding_id = $3";
const DELETE_PARTS: &str = "DELETE FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2";

/// R23: starts an offboarding of `node` for `requester` in `tx`, under the tree lock (at most
/// `lock_timeout`). The caller audits `org-node.offboarding-started` and enqueues the export in
/// the same transaction.
///
/// # Errors
/// [`Refusal::Root`], [`Refusal::Frozen`], [`Refusal::NotSuspended`] in that order; `NotFound`
/// for no such node; a database error.
pub async fn start(
    tx: &mut TenantTx<'_>,
    node: Uuid,
    requester: Requester,
    lock_timeout: Duration,
) -> Result<Started, Refusal> {
    tx.lock_org_tree(lock_timeout).await?;
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Option<Uuid>, String)> = sqlx::query_as(NODE)
        .bind(tenant)
        .bind(node)
        .fetch_optional(tx.conn())
        .await?;
    let Some((parent, status)) = row else {
        return Err(Refusal::NotFound);
    };
    if parent.is_none() {
        return Err(Refusal::Root);
    }
    let frozen: Option<Uuid> = sqlx::query_scalar(FROZEN_AROUND)
        .bind(tenant)
        .bind(node)
        .fetch_optional(tx.conn())
        .await?;
    if let Some(offboarding) = frozen {
        return Err(Refusal::Frozen { offboarding });
    }
    if status != "SUSPENDED" {
        return Err(Refusal::NotSuspended { status });
    }
    let count: i64 = sqlx::query_scalar(NODE_COUNT)
        .bind(tenant)
        .bind(node)
        .fetch_one(tx.conn())
        .await?;
    let node_count = i32::try_from(count).unwrap_or(i32::MAX);
    let id = Uuid::now_v7();
    sqlx::query(INSERT)
        .bind(id)
        .bind(tenant)
        .bind(node)
        .bind(node_count)
        .bind(requester.user)
        .bind(requester.assignment)
        .execute(tx.conn())
        .await?;
    sqlx::query(FREEZE)
        .bind(tenant)
        .bind(node)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(Started { id, node_count })
}

/// The row an offboarding [`cancel`] ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cancelled {
    /// The offboarded node.
    pub node: Uuid,
    /// The status it was cancelled from.
    pub from: String,
}

/// R28: cancels offboarding `id` in `tx`, under the tree lock, the row locked `FOR UPDATE` (an
/// export page in flight holds it, so the cancel waits for it, R57). The caller audits
/// `org-node.offboarding-cancelled`.
///
/// # Errors
/// [`Refusal::NotFound`], [`Refusal::Transition`] from `PURGING`, `PURGE_BLOCKED`, `PURGED` or
/// `CANCELLED`; a database error.
pub async fn cancel(tx: &mut TenantTx<'_>, id: Uuid, lock_timeout: Duration) -> Result<Cancelled, Refusal> {
    tx.lock_org_tree(lock_timeout).await?;
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Uuid, String)> = sqlx::query_as(LOCK_ROW)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    let Some((node, from)) = row else {
        return Err(Refusal::NotFound);
    };
    if !CANCELLABLE.contains(&from.as_str()) {
        return Err(Refusal::Transition {
            from,
            to: status::CANCELLED.to_owned(),
        });
    }
    sqlx::query(UNFREEZE)
        .bind(tenant)
        .bind(node)
        .bind(id)
        .execute(tx.conn())
        .await?;
    sqlx::query(DELETE_PARTS)
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    if !transition(tx, id, &from, status::CANCELLED).await? {
        return Err(Refusal::Transition {
            from,
            to: status::CANCELLED.to_owned(),
        });
    }
    Ok(Cancelled { node, from })
}

/// R57: the one status write: `from` → `to`, only while the row is still `from`; `false`:
/// another transaction moved it. It stamps the time of the step `to` names (`cancelledAt`,
/// `exportReadyAt`, the first `purgeStartedAt`, `purgedAt`); a confirm writes its own columns.
///
/// # Errors
/// A database error.
pub async fn transition(tx: &mut TenantTx<'_>, id: Uuid, from: &str, to: &str) -> Result<bool, DbError> {
    let moved: Option<Uuid> = sqlx::query_scalar(TRANSITION)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(from)
        .bind(to)
        .fetch_optional(tx.conn())
        .await?;
    Ok(moved.is_some())
}

const TRANSITION: &str = "UPDATE org_node_offboarding SET status = $4, updated_at = now(), \
     cancelled_at = CASE WHEN $4 = 'CANCELLED' THEN now() ELSE cancelled_at END, \
     export_ready_at = CASE WHEN $4 = 'EXPORTED' THEN now() ELSE export_ready_at END, \
     purge_started_at = CASE WHEN $4 = 'PURGING' AND purge_started_at IS NULL THEN now() ELSE purge_started_at END, \
     purged_at = CASE WHEN $4 = 'PURGED' THEN now() ELSE purged_at END \
     WHERE tenant_id = $1 AND id = $2 AND status = $3 RETURNING id";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_disjoint() {
        for table in FROZEN {
            assert!(UNFROZEN.iter().all(|(t, _)| *t != table), "{table} is in both lists");
        }
    }

    #[test]
    fn purge_lists_are_disjoint() {
        let mut seen = std::collections::BTreeSet::new();
        for table in PURGED
            .iter()
            .map(|(t, _)| *t)
            .chain(BLOCKING.iter().map(|(t, _)| *t))
            .chain(KEPT.iter().map(|(t, _)| *t))
        {
            assert!(seen.insert(table), "{table} is in two purge lists");
        }
        for (_, phase) in PURGED {
            assert!(phase::ALL.contains(&phase), "{phase}");
        }
    }

    #[test]
    fn cancel_moves_only_before_the_purge() {
        for from in [
            status::PURGING,
            status::PURGE_BLOCKED,
            status::PURGED,
            status::CANCELLED,
        ] {
            assert!(!CANCELLABLE.contains(&from));
        }
    }
}
