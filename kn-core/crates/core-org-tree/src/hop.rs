//! Kn-dev spec p9/06 R3: the check every hop of node work runs before its first statement, in the
//! hop's own transaction (bound at the work's node), and the caller's assignment at a binding.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{ContextCheck, EndReason, NodeContext};
use uuid::Uuid;

/// R3's check as one statement: (a) the node exists; (b) neither it nor an ancestor is suspended,
/// and `boundAt` is after each one's cutoff; (c) the assignment is live, the actor's, and
/// `boundAt` is after its own cutoff; (d) its node is an ancestor-or-self of the work's node.
/// Cutoffs compare in whole seconds, a context bound in the cutoff's second ending (kn-dev spec
/// p9/02 C17). `$1` tenant, `$2` node, `$3` assignment (null: system work, (a) only), `$4`
/// `boundAt` in microseconds, `$5` the actor (null: not checked).
const CHECK: &str = "SELECT \
       NOT EXISTS (SELECT 1 FROM org_node n WHERE n.tenant_id = $1 AND n.id = $2), \
       EXISTS (SELECT 1 FROM org_node_closure c \
               JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
               WHERE c.tenant_id = $1 AND c.descendant_id = $2 \
                 AND (s.status = 'SUSPENDED' \
                      OR floor(extract(epoch FROM s.access_cutoff_at)) >= floor($4::bigint / 1000000.0))), \
       $3::uuid IS NOT NULL AND NOT EXISTS ( \
           SELECT 1 FROM org_assignment a \
           JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
           WHERE a.tenant_id = $1 AND a.id = $3 AND a.status = 'ACTIVE' AND u.status = 'ACTIVE' \
             AND ($5::uuid IS NULL OR a.user_id = $5) \
             AND NOT (a.access_cutoff_at IS NOT NULL \
                      AND floor(extract(epoch FROM a.access_cutoff_at)) >= floor($4::bigint / 1000000.0)) \
             AND NOT EXISTS (SELECT 1 FROM org_node_closure c \
                             JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
                             WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id \
                               AND s.status = 'SUSPENDED')), \
       $3::uuid IS NOT NULL AND NOT EXISTS ( \
           SELECT 1 FROM org_assignment a JOIN org_node_closure c \
             ON c.tenant_id = a.tenant_id AND c.ancestor_id = a.org_node_id AND c.descendant_id = $2 \
           WHERE a.tenant_id = $1 AND a.id = $3)";

/// R3 in `tx` (bound at the context's node): `None` when the context is alive, else the first
/// failure. `actor`, when known, must hold the assignment.
pub async fn check(
    tx: &mut TenantTx<'_>,
    context: &NodeContext,
    actor: Option<Uuid>,
) -> Result<Option<EndReason>, sqlx::Error> {
    let (deleted, node_ended, assignment_ended, out_of_reach): (bool, bool, bool, bool) = sqlx::query_as(CHECK)
        .bind(tx.tenant().as_uuid())
        .bind(context.node())
        .bind(context.assignment())
        .bind(context.bound_at_micros())
        .bind(actor)
        .fetch_one(tx.conn())
        .await?;
    Ok(if deleted {
        Some(EndReason::NodeDeleted)
    } else if context.is_system() {
        None
    } else if node_ended {
        Some(EndReason::NodeSuspended)
    } else if assignment_ended {
        Some(EndReason::AssignmentEnded)
    } else if out_of_reach {
        Some(EndReason::OutOfReach)
    } else {
        None
    })
}

/// [`check`] as kn-jobs' worker asks it (kn-dev spec p9/06 R7).
#[derive(Clone, Copy, Debug, Default)]
pub struct HopCheck;

impl ContextCheck for HopCheck {
    fn check<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        context: &'a NodeContext,
        actor: Option<Uuid>,
    ) -> BoxFuture<'a, Result<Option<EndReason>, sqlx::Error>> {
        check(tx, context, actor).boxed()
    }
}

/// [`HopCheck`] that also records each ended job as the audit event `work.org-context-ended`
/// (kn-dev spec p9/06 R4). A queue kind listed with [`HopAudit::work`] names its work (a flow run,
/// a bulk job) by the id its payload holds; every other job is named `job` by its queue id.
#[derive(Clone)]
pub struct HopAudit {
    queue: kn_audit::AuditQueue,
    work: Vec<(&'static str, &'static str, &'static str)>,
}

impl HopAudit {
    /// Records into `queue`.
    pub fn new(queue: kn_audit::AuditQueue) -> Self {
        Self {
            queue,
            work: Vec::new(),
        }
    }

    /// A job of queue kind `kind` is work `name` (`flow-run`, `bulk-job`) whose id is the
    /// payload's `key`.
    #[must_use]
    pub fn work(mut self, kind: &'static str, name: &'static str, key: &'static str) -> Self {
        self.work.push((kind, name, key));
        self
    }

    /// The work `job` is: its kind and id.
    fn named(&self, job: &kn_jobs::Job) -> (&'static str, Uuid) {
        self.work
            .iter()
            .find(|(kind, _, _)| *kind == job.kind)
            .and_then(|(_, name, key)| {
                let id = job.payload.get(*key)?.as_str()?.parse().ok()?;
                Some((*name, id))
            })
            .unwrap_or(("job", job.id))
    }
}

impl std::fmt::Debug for HopAudit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HopAudit")
            .field("work", &self.work)
            .finish_non_exhaustive()
    }
}

impl ContextCheck for HopAudit {
    fn check<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        context: &'a NodeContext,
        actor: Option<Uuid>,
    ) -> BoxFuture<'a, Result<Option<EndReason>, sqlx::Error>> {
        check(tx, context, actor).boxed()
    }

    fn ended<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        job: &'a kn_jobs::Job,
        reason: EndReason,
    ) -> BoxFuture<'a, Result<(), sqlx::Error>> {
        async move {
            let (kind, id) = self.named(job);
            let context = job.context();
            let event = kn_audit::AuditEvent::builder("work.org-context-ended")
                .details(&kn_audit::details::WorkOrgContextEnded {
                    kind: kind.to_owned(),
                    id,
                    node: context.node(),
                    assignment: context.assignment(),
                    reason: reason.as_str().to_owned(),
                })
                .build()
                .map_err(|e| sqlx::Error::Protocol(format!("work.org-context-ended: {e}")))?;
            // The worker commits this transaction itself: the audit relay's next pass takes the
            // row, so the receipt has no one to wake.
            let _receipt = kn_audit::enqueue(&self.queue, tx, event)
                .await
                .map_err(|e| sqlx::Error::Protocol(format!("work.org-context-ended: {e}")))?;
            Ok(())
        }
        .boxed()
    }
}

/// `user`'s assignment at `tx`'s node (a user holds at most one per node, kn-dev spec p9/02 R1):
/// the assignment a request bound there acts through. `None` when the user holds none there.
pub async fn assignment_at(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3")
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(tx.node())
        .fetch_optional(tx.conn())
        .await
}

/// `user`'s live assignment whose node is the nearest ancestor-or-self of `node` (kn-dev spec
/// p9/06 R14): the assignment a `runAs` run at `node` acts through, with its profile. `None` when
/// the user holds no live assignment that covers `node`.
pub async fn covering(tx: &mut TenantTx<'_>, user: Uuid, node: Uuid) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.profile_id FROM org_assignment a \
         JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
         JOIN org_node_closure c ON c.tenant_id = a.tenant_id AND c.ancestor_id = a.org_node_id \
              AND c.descendant_id = $3 \
         WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ACTIVE' AND u.status = 'ACTIVE' \
           AND NOT EXISTS (SELECT 1 FROM org_node_closure k \
                           JOIN org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id \
                           WHERE k.tenant_id = a.tenant_id AND k.descendant_id = a.org_node_id \
                             AND s.status = 'SUSPENDED') \
         ORDER BY c.depth ASC LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .bind(node)
    .fetch_optional(tx.conn())
    .await
}

/// [`covering`] for an approval (kn-dev spec p10/10 R9): `user`'s live assignment that covers
/// `node` as [`covering`] finds it, else one of the user's live assignments with an extra node
/// (`org_assignment_node`, `read` or `write`, not expired, not under a suspended node) whose
/// subtree holds `node`. An extra node lets a person see and decide on a request, so only
/// approvals take this form; [`covering`] (a `runAs` run acting as the user) never counts one.
pub async fn covering_with_extras(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    node: Uuid,
) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    if let Some(found) = covering(tx, user, node).await? {
        return Ok(Some(found));
    }
    sqlx::query_as(
        "SELECT a.id, a.profile_id FROM org_assignment a \
         JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
         JOIN org_assignment_node x ON x.tenant_id = a.tenant_id AND x.assignment_id = a.id \
         JOIN org_node_closure c ON c.tenant_id = x.tenant_id AND c.ancestor_id = x.node_id \
              AND c.descendant_id = $3 \
         WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ACTIVE' AND u.status = 'ACTIVE' \
           AND (x.expires_at IS NULL OR x.expires_at > now()) \
           AND NOT EXISTS (SELECT 1 FROM org_node_closure k \
                           JOIN org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id \
                           WHERE k.tenant_id = a.tenant_id AND k.descendant_id IN (a.org_node_id, x.node_id) \
                             AND s.status = 'SUSPENDED') \
         ORDER BY c.depth ASC, a.id LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .bind(node)
    .fetch_optional(tx.conn())
    .await
}

/// The context of work a caller starts now in `tx` (kn-dev spec p9/06 R7, R26): `tx`'s node, the
/// caller's assignment there (none for system work at the root), checked with R3's check and
/// stamped with the database clock.
///
/// # Errors
/// [`kn_jobs::ContextError::Ended`] when the caller holds no live assignment at a non-root
/// binding, or the check fails; a database error.
pub async fn caller_context(tx: &mut TenantTx<'_>, user: Option<Uuid>) -> Result<NodeContext, kn_jobs::ContextError> {
    let assignment = match user {
        Some(user) => assignment_at(tx, user).await?,
        None => None,
    };
    NodeContext::bound(tx, assignment, user, &HopCheck).await
}

/// The record event's writer binding (kn-dev spec p9/06 R11): the user's live assignment nearest
/// above the write transaction's node (a request's bound assignment sits at its node; a run's or
/// a job's may sit above it), checked alive with R3's check in that transaction and stamped with
/// the database clock. `None` when no live assignment covers the node: the event then names no
/// assignment, and a record-triggered run acts as the flow's `runAs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Writers;

impl core_outbox::WriterBindings for Writers {
    fn binding<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        user: Uuid,
    ) -> BoxFuture<'a, Result<Option<core_outbox::WriterBinding>, sqlx::Error>> {
        async move {
            let node = tx.node();
            let Some((assignment, _)) = covering(tx, user, node).await? else {
                return Ok(None);
            };
            match NodeContext::bound(tx, Some(assignment), Some(user), &HopCheck).await {
                Ok(context) => Ok(Some(core_outbox::WriterBinding {
                    assignment,
                    bound_at: context.bound_at(),
                })),
                Err(kn_jobs::ContextError::Db(error)) => Err(error),
                Err(_) => Ok(None),
            }
        }
        .boxed()
    }
}

/// Whether `node` is a node of `tx`'s tenant (kn-dev spec p9/06 R39): an event naming one that no
/// longer exists starts no work.
pub async fn node_exists(tx: &mut TenantTx<'_>, node: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2)")
        .bind(tx.tenant().as_uuid())
        .bind(node)
        .fetch_one(tx.conn())
        .await
}
