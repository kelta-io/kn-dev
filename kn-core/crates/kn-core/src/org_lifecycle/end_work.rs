//! Kn-dev spec p9/12 R17–R19: a suspension ends the subtree's unfinished work at once, and R41's
//! purge ends what is left of it.
//!
//! A node write that makes a node effectively suspended enqueues one
//! [`core_org_tree::node_events::END_WORK_KIND`] job (`NodeContext::system`, label
//! `org-node-end-work`) in its transaction. [`EndWork`] runs it: it pages the subtree's unfinished
//! root flow runs and its `QUEUED` or `RUNNING` bulk jobs in id order, in batches of
//! `retention.batch-size`, each batch in its own transaction, and ends each one through p9/06 R4's
//! ending ([`core_flow_runs::Engine::end_context`] for a run, a bulk job `FAILED` with
//! `ORG_CONTEXT_ENDED`), audited `work.org-context-ended`. A row another transaction holds is
//! skipped (`SKIP LOCKED`): its own next hop ends it (p9/06 R3).
//!
//! [`Reason::Suspended`] ends only work bound at or before the effective cutoff at its node (the
//! latest `access_cutoff_at` of the node and its ancestors, compared in whole seconds as p9/06 R3
//! (b) compares it), never by the current status (R19), so a job that runs after a resume ends
//! exactly what was bound before the suspension, and a second job ends nothing more.
//! [`Reason::Purged`] ends every unfinished piece of the subtree (R41).

use core_api::RecordsState;
use core_authz::RecordGate;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_outbox::PendingReceipt;
use uuid::Uuid;

use crate::bulk_jobs::progress::{self, End};
use crate::bulk_jobs::store as bulk_store;

/// The work R17 ends, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// R17: work bound at or before the effective cutoff at its node.
    Suspended,
    /// R41: every unfinished piece of the subtree.
    Purged,
}

impl Reason {
    /// The ending's reason (p9/06 R4's `reason`).
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Suspended => kn_jobs::EndReason::NodeSuspended.as_str(),
            Reason::Purged => "node-purged",
        }
    }
}

/// What one run of [`EndWork::end_at`] ended and skipped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// Root flow runs ended (the runs below each are cancelled with it).
    pub runs: u64,
    /// Bulk jobs ended.
    pub bulk_jobs: u64,
    /// Rows another transaction held.
    pub skipped: u64,
}

/// `$1` tenant, `$2` the subtree's top, `$3` the last id of the previous page (nil: none), `$4`
/// the page size, `$5` whether the cutoff decides (R17) or not (R41).
const RUNS: &str = "SELECT r.id FROM flow_run r \
     JOIN org_node_closure c ON c.tenant_id = r.tenant_id AND c.descendant_id = r.org_node_id \
       AND c.ancestor_id = $2 \
     WHERE r.tenant_id = $1 AND r.parent_run_id IS NULL \
       AND r.status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED') AND r.id > $3 \
       AND (NOT $5 OR EXISTS (SELECT 1 FROM org_node_closure k \
             JOIN org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id \
             WHERE k.tenant_id = r.tenant_id AND k.descendant_id = r.org_node_id \
               AND s.access_cutoff_at IS NOT NULL \
               AND floor(extract(epoch FROM s.access_cutoff_at)) >= floor(extract(epoch FROM r.bound_at)))) \
     ORDER BY r.id LIMIT $4";
const BULK_JOBS: &str = "SELECT j.id FROM bulk_job j \
     JOIN org_node_closure c ON c.tenant_id = j.tenant_id AND c.descendant_id = j.org_node_id \
       AND c.ancestor_id = $2 \
     WHERE j.tenant_id = $1 AND j.status IN ('QUEUED', 'RUNNING') AND j.id > $3 \
       AND (NOT $5 OR EXISTS (SELECT 1 FROM org_node_closure k \
             JOIN org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id \
             WHERE k.tenant_id = j.tenant_id AND k.descendant_id = j.org_node_id \
               AND s.access_cutoff_at IS NOT NULL \
               AND floor(extract(epoch FROM s.access_cutoff_at)) >= floor(extract(epoch FROM j.bound_at)))) \
     ORDER BY j.id LIMIT $4";
const LOCK_RUNS: &str = "SELECT id FROM flow_run WHERE tenant_id = $1 AND id = ANY($2) FOR UPDATE SKIP LOCKED";
const LOCK_BULK_JOBS: &str = "SELECT id FROM bulk_job WHERE tenant_id = $1 AND id = ANY($2) FOR UPDATE SKIP LOCKED";
const CONTEXT_RUN: &str = "SELECT org_node_id, org_assignment_id FROM flow_run WHERE tenant_id = $1 AND id = $2";
const CONTEXT_BULK_JOB: &str = "SELECT org_node_id, org_assignment_id FROM bulk_job WHERE tenant_id = $1 AND id = $2";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Which kind of work a page holds.
#[derive(Clone, Copy)]
enum Kind {
    Run,
    BulkJob,
}

impl Kind {
    fn page(self) -> &'static str {
        match self {
            Kind::Run => RUNS,
            Kind::BulkJob => BULK_JOBS,
        }
    }
    fn lock(self) -> &'static str {
        match self {
            Kind::Run => LOCK_RUNS,
            Kind::BulkJob => LOCK_BULK_JOBS,
        }
    }
    fn context(self) -> &'static str {
        match self {
            Kind::Run => CONTEXT_RUN,
            Kind::BulkJob => CONTEXT_BULK_JOB,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Run => "flow-run",
            Kind::BulkJob => "bulk-job",
        }
    }
}

/// The handler of [`core_org_tree::node_events::END_WORK_KIND`], and R41's ending.
#[derive(Clone)]
pub struct EndWork {
    records: RecordsState<RecordGate>,
    engine: core_flow_runs::Engine,
}

impl std::fmt::Debug for EndWork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndWork").finish_non_exhaustive()
    }
}

impl EndWork {
    /// The handler over the record routes' state (the bulk job's writer, the settings) and the
    /// flow engine.
    pub fn new(records: RecordsState<RecordGate>, engine: core_flow_runs::Engine) -> Self {
        Self { records, engine }
    }

    /// `retention.batch-size` (p3/04 C4), read at the run's start.
    fn batch_size(&self) -> i64 {
        let size = self
            .records
            .settings()
            .platform()
            .u64_or(core_jobs::retention::BATCH_SIZE_KEY, 1000)
            .max(1);
        i64::try_from(size).unwrap_or(i64::MAX)
    }

    /// Ends the unfinished work of `node`'s subtree in `tenant` for `reason`, each batch in its own
    /// transaction bound with `binding` (a system context's: the root).
    ///
    /// # Errors
    /// A statement or a write of the ending.
    pub async fn end_at(
        &self,
        tenant: &TenantScope,
        binding: NodeBinding,
        node: Uuid,
        reason: Reason,
    ) -> Result<Ended, BoxError> {
        let size = self.batch_size();
        let mut ended = Ended::default();
        for kind in [Kind::Run, Kind::BulkJob] {
            let mut after = Uuid::nil();
            loop {
                let mut tx = self.records.db().begin_tenant(tenant, binding).await?;
                let page: Vec<Uuid> = sqlx::query_scalar(kind.page())
                    .bind(tenant.id().as_uuid())
                    .bind(node)
                    .bind(after)
                    .bind(size)
                    .bind(reason == Reason::Suspended)
                    .fetch_all(tx.conn())
                    .await?;
                let Some(last) = page.last().copied() else {
                    tx.commit().await?;
                    break;
                };
                after = last;
                let held: Vec<Uuid> = sqlx::query_scalar(kind.lock())
                    .bind(tenant.id().as_uuid())
                    .bind(&page)
                    .fetch_all(tx.conn())
                    .await?;
                ended.skipped += (page.len() - held.len()) as u64;
                let mut pending = Vec::new();
                for id in held {
                    if self.end_one(&mut tx, kind, id, reason, &mut pending).await? {
                        match kind {
                            Kind::Run => ended.runs += 1,
                            Kind::BulkJob => ended.bulk_jobs += 1,
                        }
                    }
                }
                self.records
                    .engine()
                    .pipeline()
                    .emitter()
                    .outbox()
                    .commit(tx, pending)
                    .await?;
                if i64::try_from(page.len()).unwrap_or(i64::MAX) < size {
                    break;
                }
            }
        }
        Ok(ended)
    }

    /// Ends one piece of work it holds: `true` when it ended it.
    async fn end_one(
        &self,
        tx: &mut TenantTx<'_>,
        kind: Kind,
        id: Uuid,
        reason: Reason,
        pending: &mut Vec<PendingReceipt>,
    ) -> Result<bool, BoxError> {
        let context: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(kind.context())
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
        let Some((at, assignment)) = context else {
            return Ok(false);
        };
        let done = match kind {
            Kind::Run => self.engine.end_context(tx, id, reason.as_str()).await?,
            Kind::BulkJob => {
                let Some(row) = bulk_store::lock_job(tx, id).await? else {
                    return Ok(false);
                };
                if crate::bulk_jobs::hooks::is_final(Some(&row.status)) {
                    return Ok(false);
                }
                pending.extend(progress::write(&self.records, tx, &row, 0, 0, &End::Failed(ORG_CONTEXT_ENDED)).await?);
                true
            }
        };
        if done {
            let queue = self
                .records
                .engine()
                .pipeline()
                .emitter()
                .audit()
                .ok_or("ending work needs the audit queue")?;
            let event = kn_audit::AuditEvent::builder("work.org-context-ended")
                .details(&kn_audit::details::WorkOrgContextEnded {
                    kind: kind.name().to_owned(),
                    id,
                    node: at,
                    assignment,
                    reason: reason.as_str().to_owned(),
                })
                .build()?;
            pending.push(kn_audit::enqueue(queue, tx, event).await?);
        }
        Ok(done)
    }

    /// One attempt of the job: every batch, then the job's completion.
    async fn attempt(&self, job: &Job) -> Result<Ended, BoxError> {
        let node = job
            .payload
            .get("nodeId")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        let ended = match node {
            Some(node) => self.end_at(&job.tenant, job.binding(), node, Reason::Suspended).await?,
            None => Ended::default(),
        };
        let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(ended)
    }
}

/// A bulk job's `errorCode` when its context ends (p9/06 R4).
const ORG_CONTEXT_ENDED: &str = "ORG_CONTEXT_ENDED";

impl Handler for EndWork {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(ended) => {
                    // R17: the job's output counts what it ended and skipped.
                    kn_telemetry::tenant_event!(
                        tracing::Level::INFO,
                        "org node work ended",
                        job.id = job.id,
                        runs = ended.runs,
                        bulk_jobs = ended.bulk_jobs,
                        skipped = ended.skipped,
                    );
                    Outcome::Done
                }
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "org-node end-work: an attempt failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The batches that ran stay ended; what is left ends at its own next hop (p9/06 R3).
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "org-node end-work: the queue gave up");
            Ok(())
        })
    }
}
