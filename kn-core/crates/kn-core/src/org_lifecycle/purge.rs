//! Kn-dev spec p9/12 R40–R51: the purge of a confirmed offboarding's subtree S.
//!
//! The job `core.org-node.purge` (`NodeContext::system`, label [`LABEL`]) is enqueued by the
//! confirm (R39) to run at `notBefore`, and by a resume (R45). Each step is its own `TenantTx`
//! bound at the root under [`LABEL`]: it locks the offboarding row, does one batch of
//! `retention.batch-size` rows of the current phase, and commits the phase and cursor on the row
//! with the batch, so a crash resumes where it stopped (R40).
//!
//! - `PURGE_SCHEDULED`: only a confirmed export whose manifest still exists is purged; a job that
//!   runs before `notBefore` enqueues itself again for then. It takes `PURGE_SCHEDULED → PURGING`
//!   (R57) and runs R39's blocker queries in the same transaction: any found takes the row to
//!   `PURGE_BLOCKED` before anything is erased (R45).
//! - `PURGING`: the phases of [`core_org_tree::lifecycle::phase`] in order (R41–R51).
//! - Anything else (`CANCELLED`, `PURGE_BLOCKED`, `PURGED`, a row before its confirm): the job
//!   ends and writes nothing.
//!
//! Every statement names S through `org_node_closure` with the offboarding's node as ancestor, in
//! the job's tenant only (RLS and the `tenant_id` predicate both): nothing outside S, and nothing
//! of another tenant, is read or written.

use std::collections::BTreeSet;
use std::time::Duration;

use core_api::RecordsState;
use core_authz::RecordGate;
use core_identity_data::pats::{self, MarkerTx, RevokeReason};
use core_identity_data::users::principal_inval;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, PlatformWriter, Request};
use core_model::Collection;
use core_model::tree::TreeScope;
use core_org_tree::lifecycle::{self, phase, status};
use futures::future::BoxFuture;
use kn_audit::Target as AuditTarget;
use kn_audit::details::{OrgNodePurgeBlocked, OrgNodePurged, UserAnonymized};
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, NewJob, NodeContext, Outcome};
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, PendingReceipt, Subject};
use serde_json::{Value, json};
use uuid::Uuid;

use super::OFFBOARDINGS;
use super::end_work::{EndWork, Reason};

/// The queue kind.
pub const KIND: &str = "core.org-node.purge";
/// The job's system context label and its root binding's (`scans::ROOT_BINDINGS`).
pub const LABEL: &str = "org-node-purge";
/// R39's grace period (platform, tier and tenant scope).
pub const DELAY_KEY: &str = "org-tree.offboarding.purge-delay-hours";
/// R39's least grace period (platform and tier scope, protected).
pub const MIN_DELAY_KEY: &str = "org-tree.offboarding.min-purge-delay-hours";
/// R54: a batch of purged records.
pub const RECORDS_PURGED: &str = "records.purged";
const PURGED: &str = "org-node.purged";
const BLOCKED: &str = "org-node.purge-blocked";
const ANONYMIZED: &str = "user.anonymized";
/// At most this many cascading levels of `MASTER_DETAIL` are followed from a page (R43).
const MAX_DEPTH: usize = 16;
/// At most this many times R51's last probe sends the purge back to its first phase.
const MAX_RESTARTS: i64 = 3;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// One attempt runs steps for at most this long, then hands the rest to a fresh job (R40: each
/// step commits its phase and cursor, so the next job resumes there).
const ATTEMPT_BUDGET: Duration = Duration::from_secs(120);

/// A failed attempt is retried: a crash, a lock held by a running step, a lost connection. The
/// row keeps its phase and cursor; past the last attempt the hourly export expiry enqueues the
/// purge again (`erase::ExportExpiry`).
const POLICY: JobPolicy = JobPolicy {
    max_attempts: 10,
    backoff: Duration::from_secs(15),
    timeout: Duration::from_secs(600),
};

/// Test only: every attempt stops after one committed step and hands the rest to a fresh job,
/// as a process stopped right after a step's commit would (`resumes_after_a_crash_at_each_phase`).
#[cfg(test)]
pub(crate) static STOP_AFTER_EACH_STEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test only: while it names a phase, a purge that reaches that phase waits there, a fresh job
/// every 100 ms (`an_assignment_granted_elsewhere_meanwhile_keeps_the_account`).
#[cfg(test)]
pub(crate) static HOLD_AT: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn held(phase: Option<&str>) -> bool {
    let hold = *HOLD_AT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hold.is_some() && hold == phase
}

fn budget() -> Duration {
    #[cfg(test)]
    if STOP_AFTER_EACH_STEP.load(std::sync::atomic::Ordering::SeqCst) {
        return Duration::ZERO;
    }
    ATTEMPT_BUDGET
}

/// The purge job of offboarding `id`.
pub fn job(id: Uuid) -> NewJob {
    NewJob::new(KIND, json!({ "offboardingId": id })).with_policy(POLICY)
}

/// Enqueues the purge of `id` in `tx`, to run after `delay` (R39, R45).
///
/// # Errors
/// The queue's.
pub async fn enqueue(tx: &mut TenantTx<'_>, id: Uuid, delay: Duration) -> Result<(), BoxError> {
    let context = NodeContext::system(tx.tenant(), LABEL);
    core_jobs::engine::queue()
        .enqueue(tx, &context, job(id).after(delay))
        .await?;
    Ok(())
}

/// The subtree S under `$2` in tenant `$1`, the top included.
const SUBTREE: &str = "(SELECT descendant_id FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2)";

const ROW: &str = "SELECT o.status, o.phase, o.cursor, o.org_node_id, o.requested_by, \
     coalesce(o.not_before <= now(), false), \
     greatest(0, extract(epoch FROM (o.not_before - now())))::float8, \
     (o.confirmed_at IS NOT NULL AND o.export_ready_at IS NOT NULL AND o.export_erased_at IS NULL \
      AND EXISTS (SELECT 1 FROM org_node_export_part p WHERE p.tenant_id = o.tenant_id \
                  AND p.offboarding_id = o.id AND p.n = 0)) \
     FROM org_node_offboarding o WHERE o.tenant_id = $1 AND o.id = $2 FOR UPDATE OF o";
const SAVE: &str = "UPDATE org_node_offboarding SET phase = $3, cursor = $4, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND status = 'PURGING'";
const BUMP: &str = "UPDATE org_node_offboarding SET counts = counts || \
     jsonb_build_object($3::text, coalesce((counts ->> $3)::bigint, 0) + $4) \
     WHERE tenant_id = $1 AND id = $2";
const BLOCK: &str = "UPDATE org_node_offboarding SET status = 'PURGE_BLOCKED', blockers = $3, \
     updated_at = now() WHERE tenant_id = $1 AND id = $2 AND status = 'PURGING' RETURNING id";
const FINISH: &str = "UPDATE org_node_offboarding SET \
     export_expires_at = now() + make_interval(days => $3::int), phase = NULL, cursor = '{}'::jsonb \
     WHERE tenant_id = $1 AND id = $2";

/// The locked row a step reads.
struct Row {
    status: String,
    phase: Option<String>,
    cursor: Value,
    node: Uuid,
    requester: Uuid,
    due: bool,
    wait: f64,
    confirmed: bool,
}

type RowTuple = (String, Option<String>, Value, Uuid, Uuid, bool, f64, bool);

/// What a step leaves.
enum Step {
    /// Another step follows.
    More,
    /// The job is over.
    Done,
    /// Test only: held at a phase (`HOLD_AT`).
    #[cfg(test)]
    Hold,
}

/// The purge's handler.
pub struct Purge {
    records: RecordsState<RecordGate>,
    end_work: EndWork,
}

impl std::fmt::Debug for Purge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Purge").finish_non_exhaustive()
    }
}

impl Purge {
    /// The handler over the record routes' state and the flow engine (R41's ending).
    pub fn new(records: RecordsState<RecordGate>, engine: core_flow_runs::Engine) -> Self {
        let end_work = EndWork::new(records.clone(), engine);
        Self { records, end_work }
    }

    /// A step's transaction: the root binding under the purge's label, and the `users` write fence
    /// taken first (as every identity write takes it, before any row lock), since a step may
    /// delete assignments, revoke tokens or anonymize users.
    async fn begin<'a>(&'a self, tenant: &'a TenantScope) -> Result<TenantTx<'a>, BoxError> {
        let mut tx = self
            .records
            .db()
            .begin_tenant(tenant, NodeBinding::root("org-node-purge"))
            .await?;
        let users = self
            .records
            .engine()
            .pipeline()
            .registry()
            .get(core_model::kernel::USERS)
            .ok_or("the users collection is not registered")?
            .clone();
        Tx::Tenant(&mut tx).security_fence(&users).await?;
        Ok(tx)
    }

    async fn lock(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Row>, BoxError> {
        let row: Option<RowTuple> = sqlx::query_as(ROW)
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
        Ok(
            row.map(|(status, phase, cursor, node, requester, due, wait, confirmed)| Row {
                status,
                phase,
                cursor,
                node,
                requester,
                due,
                wait,
                confirmed,
            }),
        )
    }

    async fn batch_size(&self, tenant: &TenantScope) -> i64 {
        let view = match self.records.settings().tenant(tenant.id()).await {
            Ok(view) => view,
            Err(_) => self.records.settings().platform(),
        };
        i64::try_from(view.u64_or(core_jobs::retention::BATCH_SIZE_KEY, 1000).clamp(1, 10_000)).unwrap_or(1000)
    }

    async fn outbox_commit(&self, tx: TenantTx<'_>, pending: Vec<PendingReceipt>) -> Result<(), BoxError> {
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        Ok(())
    }

    /// One step of offboarding `id`'s purge.
    async fn step(&self, job: &Job, id: Uuid, size: i64) -> Result<Step, BoxError> {
        let mut tx = self.begin(&job.tenant).await?;
        let Some(row) = Self::lock(&mut tx, id).await? else {
            tx.commit().await?;
            return Ok(Step::Done);
        };
        match row.status.as_str() {
            status::PURGE_SCHEDULED => self.start(tx, id, &row).await,
            #[cfg(test)]
            status::PURGING if held(row.phase.as_deref()) => {
                tx.commit().await?;
                Ok(Step::Hold)
            }
            status::PURGING => self.phase(tx, job, id, row, size).await,
            // Cancelled, blocked, purged, or not yet confirmed: nothing to do (R40, R57).
            _ => {
                tx.commit().await?;
                Ok(Step::Done)
            }
        }
    }

    /// R40: the purge's start, in the job's first transaction.
    async fn start(&self, mut tx: TenantTx<'_>, id: Uuid, row: &Row) -> Result<Step, BoxError> {
        if !row.confirmed {
            // Never without a confirmed export whose manifest exists (R39): a defect.
            tracing::error!(offboarding = %id, "org-node purge: the export is not confirmed; nothing purged");
            tx.commit().await?;
            return Ok(Step::Done);
        }
        if !row.due {
            // Early: run again at `notBefore`.
            let wait = Duration::from_secs_f64(row.wait.max(1.0));
            enqueue(&mut tx, id, wait).await?;
            tx.commit().await?;
            return Ok(Step::Done);
        }
        if !lifecycle::transition(&mut tx, id, status::PURGE_SCHEDULED, status::PURGING).await? {
            tx.commit().await?;
            return Ok(Step::Done);
        }
        let found = super::blockers::find(
            &mut tx,
            self.records.engine().pipeline().registry(),
            self.records.settings(),
            row.node,
        )
        .await?;
        if !found.is_empty() {
            let pending = self.block(&mut tx, id, row.node, phase::WORK, found).await?;
            self.outbox_commit(tx, pending).await?;
            return Ok(Step::Done);
        }
        save(&mut tx, id, phase::WORK, &json!({"checked": true})).await?;
        tx.commit().await?;
        Ok(Step::More)
    }

    /// R45: `PURGING → PURGE_BLOCKED` with `blockers`, audited.
    async fn block(
        &self,
        tx: &mut TenantTx<'_>,
        id: Uuid,
        node: Uuid,
        at: &str,
        found: Vec<Value>,
    ) -> Result<Vec<PendingReceipt>, BoxError> {
        let references = found.iter().filter(|b| b["kind"] == json!("reference")).count() as u64;
        let domains = found.iter().filter(|b| b["kind"] == json!("domain")).count() as u64;
        let configs = found.iter().filter(|b| b["kind"] == json!("config")).count() as u64;
        let moved: Option<Uuid> = sqlx::query_scalar(BLOCK)
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .bind(Value::Array(found))
            .fetch_optional(tx.conn())
            .await?;
        if moved.is_none() {
            return Ok(Vec::new());
        }
        save_phase_only(tx, id, at).await?;
        let event = kn_audit::AuditEvent::builder(BLOCKED)
            .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
            .details(&OrgNodePurgeBlocked {
                org_node: node,
                phase: at.to_owned(),
                references,
                domains,
                configs,
            })
            .build()?;
        Ok(vec![kn_audit::enqueue(self.audit()?, tx, event).await?])
    }

    fn audit(&self) -> Result<&kn_audit::AuditQueue, BoxError> {
        Ok(self
            .records
            .engine()
            .pipeline()
            .emitter()
            .audit()
            .ok_or("the purge needs the audit queue")?)
    }

    /// One batch of the row's phase (R41–R51).
    async fn phase(&self, mut tx: TenantTx<'_>, job: &Job, id: Uuid, row: Row, size: i64) -> Result<Step, BoxError> {
        let at = row.phase.clone().unwrap_or_else(|| phase::WORK.to_owned());
        let mut cursor = if row.cursor.is_object() {
            row.cursor.clone()
        } else {
            json!({})
        };
        // R45: a resumed purge checks R40's blockers again before it erases more records.
        if cursor["checked"] != json!(true) && matches!(at.as_str(), phase::WORK | phase::OTHER | phase::RECORDS) {
            let found = super::blockers::find(
                &mut tx,
                self.records.engine().pipeline().registry(),
                self.records.settings(),
                row.node,
            )
            .await?;
            if !found.is_empty() {
                let pending = self.block(&mut tx, id, row.node, &at, found).await?;
                self.outbox_commit(tx, pending).await?;
                return Ok(Step::Done);
            }
            cursor["checked"] = json!(true);
            save(&mut tx, id, &at, &cursor).await?;
        }
        match at.as_str() {
            phase::WORK => {
                // R41: the subtree's unfinished work ends first, each batch its own transaction.
                tx.commit().await?;
                let ended = self
                    .end_work
                    .end_at(
                        &job.tenant,
                        NodeBinding::root("org-node-purge"),
                        row.node,
                        Reason::Purged,
                    )
                    .await?;
                if ended.skipped > 0 {
                    return Err(format!("{} pieces of work are held by a running step", ended.skipped).into());
                }
                let mut tx = self.begin(&job.tenant).await?;
                let Some(row) = Self::lock(&mut tx, id).await? else {
                    return Ok(Step::Done);
                };
                if row.status != status::PURGING {
                    tx.commit().await?;
                    return Ok(Step::Done);
                }
                let mut deleted = 0;
                for table in ["job_queue", "job_queue_dead", "outbox_dead"] {
                    deleted += delete_at(&mut tx, table, row.node, size).await?;
                }
                if deleted == 0 {
                    save(&mut tx, id, phase::OTHER, &json!({"checked": true, "table": 0})).await?;
                }
                tx.commit().await?;
                Ok(Step::More)
            }
            phase::OTHER => {
                let pending = self.other(&mut tx, id, &row, &mut cursor, size).await?;
                self.outbox_commit(tx, pending).await?;
                Ok(Step::More)
            }
            phase::RECORDS => self.records_page(tx, id, &row, cursor, size).await,
            phase::HISTORY => {
                self.history(&mut tx, id, &row, &mut cursor, size).await?;
                tx.commit().await?;
                Ok(Step::More)
            }
            phase::ASSIGNMENTS => {
                let pending = self.assignments(&mut tx, id, &row, &mut cursor, size).await?;
                self.outbox_commit(tx, pending).await?;
                Ok(Step::More)
            }
            phase::USERS => {
                let pending = self.users(&mut tx, id, &row, &mut cursor, size).await?;
                self.outbox_commit(tx, pending).await?;
                Ok(Step::More)
            }
            phase::NODES => self.nodes(tx, job, id, &row, cursor).await,
            other => Err(format!("unknown purge phase {other}").into()),
        }
    }

    /// R42: the subtree's other rows, one table's batch a step.
    async fn other(
        &self,
        tx: &mut TenantTx<'_>,
        id: Uuid,
        row: &Row,
        cursor: &mut Value,
        size: i64,
    ) -> Result<Vec<PendingReceipt>, BoxError> {
        // Children before parents where a foreign key would cascade anyway.
        const TABLES: [&str; 26] = [
            "record_entry",
            // Calculation runs, snapshots and the p10 logs (R46): leaves first, a run before the
            // snapshot it read.
            "calculation_subject_input",
            "calculation_subject",
            "calculation_run",
            "data_snapshot_item",
            "data_snapshot",
            "defined_value_revalidation_result",
            "field_definition",
            "field_definition_set",
            "llm_call",
            "record_transition",
            "audit_touch_window",
            "org_assignment_node",
            "flow_signal",
            "flow_run_step",
            "flow_run",
            "bulk_job_result",
            "bulk_job_row",
            "bulk_job",
            "approval_assignment",
            "approval_request",
            "org_node_invitation",
            "setting_value",
            "form_document",
            "document",
            "defined_value_revalidation_job",
        ];
        let index = cursor["table"].as_u64().unwrap_or(0) as usize;
        let tenant = tx.tenant().as_uuid();
        let deleted = match index {
            i if i < TABLES.len() && TABLES[i] == "document" => {
                let bytes: Vec<i64> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "DELETE FROM document WHERE ctid IN (SELECT ctid FROM document WHERE tenant_id = $1 \
                     AND org_node_id IN {SUBTREE} LIMIT $3) RETURNING stored_bytes::bigint"
                ))
                .build_query_scalar()
                .bind(tenant)
                .bind(row.node)
                .bind(size)
                .fetch_all(tx.conn())
                .await?;
                let total: i64 = bytes.iter().sum();
                if total > 0 {
                    sqlx::query(
                        "UPDATE document_usage SET bytes = greatest(bytes - $2, 0), updated_at = now() \
                         WHERE tenant_id = $1",
                    )
                    .bind(tenant)
                    .bind(total)
                    .execute(tx.conn())
                    .await?;
                }
                bump(tx, id, "purgedDocuments", bytes.len() as i64).await?;
                bytes.len() as u64
            }
            // A run another run supersedes or verifies goes after it (`ON DELETE RESTRICT`).
            i if i < TABLES.len() && TABLES[i] == "calculation_run" => {
                sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "DELETE FROM calculation_run WHERE ctid IN (SELECT r.ctid FROM calculation_run r \
                 WHERE r.tenant_id = $1 AND r.org_node_id IN {SUBTREE} \
                 AND NOT EXISTS (SELECT 1 FROM calculation_run c WHERE c.tenant_id = r.tenant_id \
                     AND (c.supersedes_id = r.id OR c.verifies_id = r.id)) LIMIT $3)"
                ))
                .build()
                .bind(tenant)
                .bind(row.node)
                .bind(size)
                .execute(tx.conn())
                .await?
                .rows_affected()
            }
            // The reach of an assignment held outside S that names a node of S blocks the node's
            // deletion (`ON DELETE RESTRICT`), so those rows go too (p10/10).
            i if i < TABLES.len() && TABLES[i] == "org_assignment_node" => {
                sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "DELETE FROM org_assignment_node WHERE ctid IN (SELECT ctid FROM org_assignment_node \
                 WHERE tenant_id = $1 AND (org_node_id IN {SUBTREE} OR node_id IN {SUBTREE}) LIMIT $3)"
                ))
                .build()
                .bind(tenant)
                .bind(row.node)
                .bind(size)
                .execute(tx.conn())
                .await?
                .rows_affected()
            }
            i if i < TABLES.len() => delete_at(tx, TABLES[i], row.node, size).await?,
            // Plans of an assignment at S (06 R33).
            i if i == TABLES.len() => sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "DELETE FROM operation_plan WHERE ctid IN (SELECT p.ctid FROM operation_plan p \
                 JOIN org_assignment a ON a.tenant_id = p.tenant_id AND a.id = p.org_assignment_id \
                 WHERE p.tenant_id = $1 AND a.org_node_id IN {SUBTREE} LIMIT $3)"
            ))
            .build()
            .bind(tenant)
            .bind(row.node)
            .bind(size)
            .execute(tx.conn())
            .await?
            .rows_affected(),
            // Results of a job bound outside S naming a record of S (R42).
            i if i == TABLES.len() + 1 => self.outside_results(tx, row.node, size).await?,
            _ => {
                save(tx, id, phase::RECORDS, &json!({"checked": true, "collection": 0})).await?;
                return Ok(Vec::new());
            }
        };
        if deleted == 0 {
            cursor["table"] = json!(index + 1);
            save(tx, id, phase::OTHER, cursor).await?;
        }
        Ok(Vec::new())
    }

    /// R42: `bulk_job_result` rows of a job outside S whose `record_id` is a record of S.
    async fn outside_results(&self, tx: &mut TenantTx<'_>, node: Uuid, size: i64) -> Result<u64, BoxError> {
        let mut deleted = 0;
        for collection in node_collections(tx, self.records.engine().pipeline().registry()).await? {
            let table = tx.user_table(collection.table())?.quoted();
            deleted += sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "DELETE FROM bulk_job_result WHERE ctid IN (SELECT r.ctid FROM bulk_job_result r \
                 JOIN bulk_job j ON j.tenant_id = r.tenant_id AND j.id = r.job_id \
                 JOIN {table} d ON d.tenant_id = r.tenant_id AND d.id = r.record_id \
                 WHERE r.tenant_id = $1 AND j.collection = $4 AND d.{col} IN {SUBTREE} LIMIT $3)",
                col = kn_db::ORG_NODE_COLUMN
            ))
            .build()
            .bind(tx.tenant().as_uuid())
            .bind(node)
            .bind(size)
            .bind(collection.name())
            .execute(tx.conn())
            .await?
            .rows_affected();
        }
        Ok(deleted)
    }

    /// R43: one page of S's records of the cursor's collection.
    async fn records_page(
        &self,
        mut tx: TenantTx<'_>,
        id: Uuid,
        row: &Row,
        mut cursor: Value,
        size: i64,
    ) -> Result<Step, BoxError> {
        let registry = self.records.engine().pipeline().registry();
        let collections = node_collections(&mut tx, registry).await?;
        let index = cursor["collection"].as_u64().unwrap_or(0) as usize;
        let Some(collection) = collections.get(index) else {
            save(&mut tx, id, phase::HISTORY, &json!({"checked": true, "collection": 0})).await?;
            tx.commit().await?;
            return Ok(Step::More);
        };
        let tenant = tx.tenant().as_uuid();
        let table = tx.user_table(collection.table())?.quoted();
        let page: Vec<Uuid> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "SELECT id FROM {table} WHERE tenant_id = $1 AND {col} IN {SUBTREE} ORDER BY id LIMIT $3 FOR UPDATE",
            col = kn_db::ORG_NODE_COLUMN
        ))
        .build_query_scalar()
        .bind(tenant)
        .bind(row.node)
        .bind(size)
        .fetch_all(tx.conn())
        .await?;
        if page.is_empty() {
            cursor["collection"] = json!(index + 1);
            save(&mut tx, id, phase::RECORDS, &cursor).await?;
            tx.commit().await?;
            return Ok(Step::More);
        }
        // The defect guard (R43): R25 and R27 make a reference from outside impossible.
        let found = super::blockers::into(&mut tx, registry, row.node, collection.name(), &page).await?;
        if !found.is_empty() {
            tracing::error!(offboarding = %id, collection = collection.name(),
                "org-node purge: a reference from outside reached the subtree past the freeze");
            let pending = self.block(&mut tx, id, row.node, phase::RECORDS, found).await?;
            self.outbox_commit(tx, pending).await?;
            return Ok(Step::Done);
        }
        // The page and the MASTER_DETAIL descendants its delete cascades to.
        let mut erased: Vec<(&Collection, Vec<Uuid>)> = vec![(collection, page.clone())];
        let mut frontier: Vec<(&Collection, Vec<Uuid>)> = vec![(collection, page.clone())];
        for _ in 0..MAX_DEPTH {
            let mut next = Vec::new();
            for (parent, ids) in &frontier {
                for child in &collections {
                    for field in child.master_detail_fields() {
                        if field.target() != Some(parent.name()) {
                            continue;
                        }
                        let child_table = tx.user_table(child.table())?.quoted();
                        let found: Vec<Uuid> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                            "SELECT id FROM {child_table} WHERE tenant_id = $1 AND {} = ANY($2) FOR UPDATE",
                            field.column
                        ))
                        .build_query_scalar()
                        .bind(tenant)
                        .bind(ids)
                        .fetch_all(tx.conn())
                        .await?;
                        if !found.is_empty() {
                            next.push((child, found));
                        }
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            erased.extend(next.iter().map(|(c, ids)| (*c, ids.clone())));
            frontier = next;
        }
        let mut purged = Vec::new();
        let mut total = 0_i64;
        for (c, ids) in &erased {
            if let Some(identity) = &c.identity {
                sqlx::query(
                    "DELETE FROM data_record_version WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)",
                )
                .bind(tenant)
                .bind(identity.id)
                .bind(ids)
                .execute(tx.conn())
                .await?;
                sqlx::query(
                    "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)",
                )
                .bind(tenant)
                .bind(identity.id)
                .bind(ids)
                .execute(tx.conn())
                .await?;
                sqlx::query(
                    "DELETE FROM search_retry WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)",
                )
                .bind(tenant)
                .bind(identity.id)
                .bind(ids)
                .execute(tx.conn())
                .await?;
            }
            sqlx::query(
                "INSERT INTO org_node_purged_record (tenant_id, offboarding_id, collection, record_id) \
                 SELECT $1, $2, $3, unnest($4::uuid[]) ON CONFLICT DO NOTHING",
            )
            .bind(tenant)
            .bind(id)
            .bind(c.name())
            .bind(ids)
            .execute(tx.conn())
            .await?;
            total += ids.len() as i64;
            purged.extend(ids.iter().map(|i| (c.name().to_owned(), *i)));
        }
        // The page's rows; its descendants go with them (`ON DELETE CASCADE`). R27's trigger lets a
        // delete pass while the offboarding is PURGING, and (migration 0162) the `ON DELETE SET
        // NULL` of a reference from another record of S, in this transaction only (`purge_xid`).
        sqlx::query(
            "UPDATE org_node_offboarding SET purge_xid = pg_current_xact_id() WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
        sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("DELETE FROM {table} WHERE tenant_id = $1 AND id = ANY($2)"))
            .build()
            .bind(tenant)
            .bind(&page)
            .execute(tx.conn())
            .await?;
        bump(&mut tx, id, "purgedRecords", total).await?;
        // R54: `records.purged` per collection, at most 500 ids each; no record event.
        let emitter = self.records.engine().pipeline().emitter();
        let mut pending = Vec::new();
        for (name, ids) in super::erase::batches(purged) {
            let event = core_outbox::Event {
                subject: Subject::new(format!("kelta.record.purged.{}.{name}", tx.tenant()))?,
                key: PartitionKey::new([tx.tenant().to_string(), name.clone(), id.to_string()]),
                event_type: RECORDS_PURGED,
                org_node: Some(row.node),
                payload: json!({"collection": name, "ids": ids, "offboarding": id}),
            };
            pending.push(emitter.emit(&mut tx, &EventContext::default(), event).await?);
        }
        self.outbox_commit(tx, pending).await?;
        Ok(Step::More)
    }

    /// R44: the versions of records deleted at S before the offboarding.
    async fn history(
        &self,
        tx: &mut TenantTx<'_>,
        id: Uuid,
        row: &Row,
        cursor: &mut Value,
        size: i64,
    ) -> Result<(), BoxError> {
        let collections = node_collections(tx, self.records.engine().pipeline().registry()).await?;
        let index = cursor["collection"].as_u64().unwrap_or(0) as usize;
        let Some(collection) = collections.get(index) else {
            save(tx, id, phase::ASSIGNMENTS, &json!({"checked": true})).await?;
            return Ok(());
        };
        let key = collection
            .identity
            .as_ref()
            .map(|i| (i.id, core_metadata::history::data::ORG_NODE_KEY.to_owned()));
        let deleted = match key {
            None => 0,
            Some((collection_id, key)) => {
                let table = tx.user_table(collection.table())?.quoted();
                sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "DELETE FROM data_record_version WHERE tenant_id = $1 AND collection_id = $4 AND record_id IN ( \
                       SELECT n.record_id FROM ( \
                         SELECT DISTINCT ON (record_id) record_id, snapshot FROM data_record_version \
                          WHERE tenant_id = $1 AND collection_id = $4 ORDER BY record_id, version_number DESC) n \
                        WHERE n.snapshot ->> $5 IN (SELECT descendant_id::text FROM org_node_closure \
                                                    WHERE tenant_id = $1 AND ancestor_id = $2) \
                          AND NOT EXISTS (SELECT 1 FROM {table} r WHERE r.tenant_id = $1 AND r.id = n.record_id) \
                        LIMIT $3)"
                ))
                .build()
                .bind(tx.tenant().as_uuid())
                .bind(row.node)
                .bind(size)
                .bind(collection_id)
                .bind(key)
                .execute(tx.conn())
                .await?
                .rows_affected()
            }
        };
        if deleted == 0 {
            cursor["collection"] = json!(index + 1);
            save(tx, id, phase::HISTORY, cursor).await?;
        }
        Ok(())
    }

    /// R48: S's assignments, their tokens revoked; R49's users stored first.
    async fn assignments(
        &self,
        tx: &mut TenantTx<'_>,
        id: Uuid,
        row: &Row,
        cursor: &mut Value,
        size: i64,
    ) -> Result<Vec<PendingReceipt>, BoxError> {
        let tenant = tx.tenant().as_uuid();
        if !cursor["users"].is_array() {
            let users: Vec<Uuid> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT DISTINCT user_id FROM org_assignment WHERE tenant_id = $1 AND org_node_id IN {SUBTREE} ORDER BY user_id"
            )).build_query_scalar()
            .bind(tenant)
            .bind(row.node)
            .fetch_all(tx.conn())
            .await?;
            cursor["users"] = json!(users);
            save(tx, id, phase::ASSIGNMENTS, cursor).await?;
        }
        let page: Vec<(Uuid, Uuid)> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "SELECT id, user_id FROM org_assignment WHERE tenant_id = $1 AND org_node_id IN {SUBTREE} \
             ORDER BY id LIMIT $3 FOR UPDATE"
        ))
        .build_query_as()
        .bind(tenant)
        .bind(row.node)
        .bind(size)
        .fetch_all(tx.conn())
        .await?;
        let mut pending = Vec::new();
        if page.is_empty() {
            // The tokens bound at S, all revoked by now, and one invalidation per user (R48).
            sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "DELETE FROM personal_access_token WHERE tenant_id = $1 AND org_node_id IN {SUBTREE}"
            ))
            .build()
            .bind(tenant)
            .bind(row.node)
            .execute(tx.conn())
            .await?;
            let emitter = self.records.engine().pipeline().emitter();
            for user in users_of(cursor) {
                let event = principal_inval(user).map_err(|e| e.to_string())?;
                pending.push(emitter.emit(tx, &EventContext::default(), event).await?);
            }
            let next = json!({"checked": true, "users": cursor["users"].clone(), "user": 0});
            save(tx, id, phase::USERS, &next).await?;
            return Ok(pending);
        }
        let actor = Actor::Platform(PlatformWriter::ORG_NODE_PURGE);
        let queue = self.audit()?;
        let outbox = self.records.engine().pipeline().emitter().outbox();
        for (assignment, user) in &page {
            let audit = pats::Audit {
                queue,
                correlation_id: None,
                client: None,
            };
            let mut marker = MarkerTx::Tenant(tx);
            pending.extend(
                pats::revoke_bound(
                    &mut marker,
                    outbox,
                    &audit,
                    *user,
                    *assignment,
                    &actor,
                    RevokeReason::AssignmentRemoved,
                )
                .await
                .map_err(|e| e.to_string())?,
            );
        }
        let ids: Vec<Uuid> = page.iter().map(|(a, _)| *a).collect();
        sqlx::query("DELETE FROM org_assignment WHERE tenant_id = $1 AND id = ANY($2)")
            .bind(tenant)
            .bind(&ids)
            .execute(tx.conn())
            .await?;
        bump(tx, id, "purgedAssignments", ids.len() as i64).await?;
        Ok(pending)
    }

    /// R49: each stored user left with no assignment, not `SERVICE`, no platform admin and not the
    /// requester is anonymized under its row lock.
    async fn users(
        &self,
        tx: &mut TenantTx<'_>,
        id: Uuid,
        row: &Row,
        cursor: &mut Value,
        size: i64,
    ) -> Result<Vec<PendingReceipt>, BoxError> {
        let users = users_of(cursor);
        let start = cursor["user"].as_u64().unwrap_or(0) as usize;
        let end = (start + usize::try_from(size).unwrap_or(1000)).min(users.len());
        let pipeline = self.records.engine().pipeline();
        let collection = pipeline
            .registry()
            .get(core_model::kernel::USERS)
            .ok_or("users is not in the registry")?;
        let request = Request::platform(PlatformWriter::ORG_NODE_PURGE, None, None);
        let tenant = tx.tenant().as_uuid();
        let mut pending = Vec::new();
        let mut anonymized = 0_i64;
        for user in &users[start..end] {
            let left: Option<(String, String, bool, bool)> = sqlx::query_as(
                "SELECT u.user_type, u.status, \
                   EXISTS (SELECT 1 FROM org_assignment a WHERE a.tenant_id = u.tenant_id AND a.user_id = u.id), \
                   EXISTS (SELECT 1 FROM platform_admin p WHERE p.grantee_tenant_id = u.tenant_id \
                           AND p.grantee_user_id = u.id AND p.revoked_at IS NULL) \
                 FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2 FOR UPDATE OF u",
            )
            .bind(tenant)
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
            let Some((user_type, user_status, assigned, admin)) = left else {
                continue;
            };
            if assigned || admin || user_type == "SERVICE" || *user == row.requester || user_status == "ANONYMIZED" {
                continue;
            }
            let mut changes = Record::new();
            changes.insert("status".into(), json!("ANONYMIZED"));
            for field in PERSONAL {
                if collection.own_field(field).is_some() {
                    changes.insert((*field).into(), Value::Null);
                }
            }
            let written = pipeline
                .update(&mut Tx::Tenant(tx), &request, collection, *user, changes)
                .await
                .map_err(|e| format!("anonymizing a user: {e:?}"))?;
            pending.extend(written.pending);
            let event = kn_audit::AuditEvent::builder(ANONYMIZED)
                .user(Some(*user))
                .target(Some(AuditTarget::new(
                    core_model::kernel::USERS,
                    user.to_string(),
                    None,
                )))
                .details(&UserAnonymized { offboarding: id })
                .build()?;
            pending.push(kn_audit::enqueue(self.audit()?, tx, event).await?);
            let inval = principal_inval(*user).map_err(|e| e.to_string())?;
            pending.push(pipeline.emitter().emit(tx, &EventContext::default(), inval).await?);
            anonymized += 1;
        }
        bump(tx, id, "anonymizedUsers", anonymized).await?;
        if end >= users.len() {
            save(tx, id, phase::NODES, &json!({"checked": true})).await?;
        } else {
            cursor["user"] = json!(end);
            save(tx, id, phase::USERS, cursor).await?;
        }
        Ok(pending)
    }

    /// R51: the last probe, the tombstones, the closure and the nodes, `PURGED`.
    async fn nodes(
        &self,
        mut tx: TenantTx<'_>,
        job: &Job,
        id: Uuid,
        row: &Row,
        cursor: Value,
    ) -> Result<Step, BoxError> {
        let timeout = self
            .records
            .settings()
            .platform()
            .millis_or(core_org_tree::LOCK_TIMEOUT_KEY, core_org_tree::LOCK_TIMEOUT_DEFAULT);
        tx.lock_org_tree(timeout).await?;
        let tenant = tx.tenant().as_uuid();
        let mut left = Vec::new();
        for (table, _) in lifecycle::PURGED {
            if matches!(table, "org_node_usage" | "org_node_period_usage") {
                continue;
            }
            let n: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = $1 AND org_node_id IN {SUBTREE}"
            ))
            .build_query_scalar()
            .bind(tenant)
            .bind(row.node)
            .fetch_one(tx.conn())
            .await?;
            if n > 0 {
                left.push(format!("{table}: {n}"));
            }
        }
        for collection in node_collections(&mut tx, self.records.engine().pipeline().registry()).await? {
            let table = tx.user_table(collection.table())?.quoted();
            let n: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = $1 AND {} IN {SUBTREE}",
                kn_db::ORG_NODE_COLUMN
            ))
            .build_query_scalar()
            .bind(tenant)
            .bind(row.node)
            .fetch_one(tx.conn())
            .await?;
            if n > 0 {
                left.push(format!("{}: {n}", collection.name()));
            }
        }
        if !left.is_empty() {
            // R25–R27 make this impossible: a defect. Back to the first phase.
            let restarts = cursor["restarts"].as_i64().unwrap_or(0) + 1;
            tracing::error!(offboarding = %id, left = ?left, restarts,
                "org-node purge: rows left at the subtree at its last probe");
            if restarts > MAX_RESTARTS {
                tx.commit().await?;
                return Err(format!("rows left at the subtree after {MAX_RESTARTS} restarts: {left:?}").into());
            }
            save(
                &mut tx,
                id,
                phase::WORK,
                &json!({"checked": true, "restarts": restarts}),
            )
            .await?;
            tx.commit().await?;
            return Ok(Step::More);
        }
        let nodes: Vec<Uuid> =
            sqlx::query_scalar("SELECT descendant_id FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2")
                .bind(tenant)
                .bind(row.node)
                .fetch_all(tx.conn())
                .await?;
        // R53: a tombstone per node: its id, parent, type, externalKey and depth; never its name.
        sqlx::query(
            "INSERT INTO org_node_tombstone (id, tenant_id, parent_id, node_type, external_key, depth, \
                                             offboarding_id, purged_at) \
             SELECT n.id, n.tenant_id, n.parent_id::text, n.node_type, n.external_key, c.depth, $3, now() \
               FROM org_node n JOIN org_node_closure c ON c.tenant_id = n.tenant_id AND c.descendant_id = n.id \
                    AND c.ancestor_id = $1 \
              WHERE n.tenant_id = $1 AND n.id = ANY($2)",
        )
        .bind(tenant)
        .bind(&nodes)
        .bind(id)
        .execute(tx.conn())
        .await?;
        for table in ["org_node_usage", "org_node_period_usage"] {
            sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "DELETE FROM {table} WHERE tenant_id = $1 AND org_node_id = ANY($2)"
            ))
            .build()
            .bind(tenant)
            .bind(&nodes)
            .execute(tx.conn())
            .await?;
        }
        sqlx::query("DELETE FROM node_entitlement WHERE tenant_id = $1 AND node_id = ANY($2)")
            .bind(tenant)
            .bind(&nodes)
            .execute(tx.conn())
            .await?;
        sqlx::query("DELETE FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = ANY($2)")
            .bind(tenant)
            .bind(&nodes)
            .execute(tx.conn())
            .await?;
        sqlx::query("DELETE FROM org_node WHERE tenant_id = $1 AND id = ANY($2)")
            .bind(tenant)
            .bind(&nodes)
            .execute(tx.conn())
            .await?;
        bump(&mut tx, id, "purgedNodes", nodes.len() as i64).await?;
        if !lifecycle::transition(&mut tx, id, status::PURGING, status::PURGED).await? {
            return Err("the purge's row left PURGING under its lock".into());
        }
        let view = match self.records.settings().tenant(job.tenant.id()).await {
            Ok(view) => view,
            Err(_) => self.records.settings().platform(),
        };
        let days = i32::try_from(view.u64_or(super::erase::RETENTION_DAYS_KEY, 30).clamp(1, 90)).unwrap_or(30);
        sqlx::query(FINISH)
            .bind(tenant)
            .bind(id)
            .bind(days)
            .execute(tx.conn())
            .await?;
        // R51, R54: the audit, whose outbox copy is the `org-node.purged` event.
        let event = kn_audit::AuditEvent::builder(PURGED)
            .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
            .details(&OrgNodePurged {
                offboarding: id,
                nodes: nodes.len() as u64,
            })
            .build()?;
        let pending = vec![kn_audit::enqueue(self.audit()?, &mut tx, event).await?];
        self.outbox_commit(tx, pending).await?;
        Ok(Step::Done)
    }

    /// Every step until the job is over, then its completion.
    async fn attempt(&self, job: &Job) -> Result<(), BoxError> {
        let id = job
            .payload
            .get("offboardingId")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or("the purge job names no offboarding")?;
        let size = self.batch_size(&job.tenant).await;
        let started = std::time::Instant::now();
        let (more, wait) = loop {
            let more = match self.step(job, id, size).await? {
                Step::More => true,
                Step::Done => false,
                #[cfg(test)]
                Step::Hold => break (true, Duration::from_millis(100)),
            };
            if !more || started.elapsed() >= budget() {
                break (more, Duration::ZERO);
            }
        };
        let mut tx = self.begin(&job.tenant).await?;
        if more {
            // The budget is spent: a fresh job goes on from the row's phase and cursor.
            enqueue(&mut tx, id, wait).await?;
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// R49's personal attributes of `users`.
const PERSONAL: &[&str] = &["email", "username", "firstName", "lastName", "phone"];

fn users_of(cursor: &Value) -> Vec<Uuid> {
    cursor["users"]
        .as_array()
        .map(|users| {
            users
                .iter()
                .filter_map(|u| u.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default()
}

/// The tenant's active user collections with `treeScope: node`, by name.
async fn node_collections(
    tx: &mut TenantTx<'_>,
    registry: &core_model::SystemCollectionRegistry,
) -> Result<Vec<Collection>, BoxError> {
    let mut found = Vec::new();
    for user in core_storage::definition::load_all(tx).await? {
        if !user.active {
            continue;
        }
        if let Ok(collection) = user.resolve(registry)
            && collection.tree.scope == TreeScope::Node
        {
            found.push(collection);
        }
    }
    found.sort_by(|a, b| a.name().cmp(b.name()));
    Ok(found)
}

/// One batch of `table`'s rows at S deleted: how many.
async fn delete_at(tx: &mut TenantTx<'_>, table: &str, node: Uuid, size: i64) -> Result<u64, BoxError> {
    Ok(sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "DELETE FROM {table} WHERE ctid IN (SELECT ctid FROM {table} WHERE tenant_id = $1 \
         AND org_node_id IN {SUBTREE} LIMIT $3)"
    ))
    .build()
    .bind(tx.tenant().as_uuid())
    .bind(node)
    .bind(size)
    .execute(tx.conn())
    .await?
    .rows_affected())
}

async fn save(tx: &mut TenantTx<'_>, id: Uuid, at: &str, cursor: &Value) -> Result<(), BoxError> {
    sqlx::query(SAVE)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(at)
        .bind(cursor)
        .execute(tx.conn())
        .await?;
    Ok(())
}

async fn save_phase_only(tx: &mut TenantTx<'_>, id: Uuid, at: &str) -> Result<(), BoxError> {
    sqlx::query("UPDATE org_node_offboarding SET phase = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(at)
        .execute(tx.conn())
        .await?;
    Ok(())
}

async fn bump(tx: &mut TenantTx<'_>, id: Uuid, key: &str, n: i64) -> Result<(), BoxError> {
    if n == 0 {
        return Ok(());
    }
    sqlx::query(BUMP)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(key)
        .bind(n)
        .execute(tx.conn())
        .await?;
    Ok(())
}

impl Handler for Purge {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "org-node purge: a step failed; it resumes at its cursor");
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
        // The row keeps its phase and cursor: a resume (R45) or the next job goes on from there.
        Box::pin(async move {
            tracing::error!(job = %job.id, why = ?why, "org-node purge: the queue gave up");
            Ok(())
        })
    }
}
