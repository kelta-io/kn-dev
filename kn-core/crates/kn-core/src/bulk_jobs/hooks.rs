//! The write hooks of `bulk-jobs` and `bulk-job-results` (spec p6/09 C5, C6, C9, C14, C16).
//!
//! - `bulk-job-writes` (access): a create only with the create route's input-only values (C5),
//!   so no other write path (a record tool, a flow) makes a job; every API write of
//!   `bulk-job-results` is `403 READ_ONLY_COLLECTION` (the batch's store inserts them).
//! - `bulk-job-cancel-lock` (pre-lock): a cancel or delete waits for a running batch's row lock
//!   at most `bulk.cancel-lock-timeout-ms`, then `503 DATABASE_BUSY` (C14).
//! - `bulk-job-stamp` (pre-store): a create's system-maintained values from the route, `QUEUED`,
//!   and the active-job count under the tenant's bulk lock (C6); a cancel's `cancelledAt`,
//!   `cancelledBy` and `finishedAt` (C14).
//! - `bulk-job-cancel-only` (validator): a user's update sets `status` `CANCELLED` and nothing
//!   else; a final job is `409 BULK_JOB_FINAL` (C14).
//! - `bulk-job-start-or-cancel` (effect): a create writes its parsed rows, the per-reader columns
//!   (`file_name`, `columns`), its first queue job and `bulk-job.created`; a cancel deletes the
//!   rows and writes `bulk-job.cancelled`.
//! - `bulk-job-final-only` (delete guard): an active job is `409 BULK_JOB_ACTIVE`; a final one's
//!   results go with it (the foreign key's cascade, in the delete's transaction).

use std::sync::Arc;
use std::time::Duration;

use core_metadata::hooks::{
    Access, AccessHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, PreLockHook, PreLocked, PreStoreHook,
    StoredRead, Trigger, ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_audit::Target;
use kn_db::TenantTx;
use kn_jobs::{JobQueue, NewJob};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    BULK_JOB_ACTIVE, BULK_JOB_FINAL, BULK_JOB_LIMIT, BULK_JOB_RESULTS, BULK_JOBS, BulkSettings, CANCELLED, CREATED,
    input,
};

/// The advisory lock class of a tenant's bulk creates (`knbj`, C6).
pub(crate) const LOCK_CLASS: i32 = 0x6b6e_626a;

/// Binds the hooks above.
pub(crate) fn bind(builder: HooksBuilder, settings: &Settings, queue: JobQueue) -> HooksBuilder {
    builder
        .access(BULK_JOBS, "bulk-job-writes", Arc::new(JobWrites))
        .access(
            BULK_JOB_RESULTS,
            "bulk-job-results-read-only",
            Arc::new(ResultsReadOnly),
        )
        .pre_lock(
            BULK_JOBS,
            "bulk-job-cancel-lock",
            Arc::new(CancelLock {
                settings: settings.clone(),
            }),
        )
        .pre_store(
            BULK_JOBS,
            "bulk-job-stamp",
            Arc::new(Stamp {
                settings: settings.clone(),
            }),
        )
        .validator(BULK_JOBS, "bulk-job-cancel-only", Arc::new(CancelOnly))
        .effect(
            BULK_JOBS,
            "bulk-job-start-or-cancel",
            Arc::new(StartOrCancel {
                settings: settings.clone(),
                queue,
            }),
        )
        .delete_guard(BULK_JOBS, "bulk-job-final-only", Arc::new(FinalOnly))
}

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// Whether `status` is final (C14).
pub(crate) fn is_final(status: Option<&str>) -> bool {
    matches!(status, Some("COMPLETED" | "FAILED" | "CANCELLED"))
}

fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Result<&'t mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "bulk jobs are written in a tenant transaction".into(),
        )),
    }
}

fn internal(what: &'static str) -> impl Fn(sqlx::Error) -> WriteError {
    move |e| WriteError::Internal(format!("{what}: {e}"))
}

fn conflict(code: &'static str, detail: impl Into<String>, meta: serde_json::Map<String, Value>) -> WriteError {
    WriteError::Conflict {
        code,
        detail: detail.into(),
        meta,
    }
}

/// A user's cancel: an update by a user (not the batch's writer) that sets `CANCELLED`.
fn is_cancel(actor: &Actor, body: &Record) -> bool {
    !matches!(actor, Actor::Platform(_)) && text(body, "status") == Some(CANCELLED)
}

struct JobWrites;

impl AccessHook for JobWrites {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            match access {
                Access::Create
                    if context
                        .pipeline
                        .input_only(BULK_JOBS)
                        .and_then(|input_only| input_only.get(input::ROWS))
                        .is_none() =>
                {
                    Err(WriteError::Forbidden(
                        "a bulk job is created only by POST /api/bulk-jobs with its file".to_owned(),
                    ))
                }
                _ => Ok(()),
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct ResultsReadOnly;

impl AccessHook for ResultsReadOnly {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move { Err(WriteError::ReadOnly(BULK_JOB_RESULTS.to_owned())) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// C14: the job's row lock, waited for at most `bulk.cancel-lock-timeout-ms`. The batch's own
/// progress write holds the lock already and passes at once.
struct CancelLock {
    settings: Settings,
}

impl PreLockHook for CancelLock {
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
            let tx = tenant_tx(tx)?;
            let limits = BulkSettings::of(&self.settings, tx.tenant()).await;
            let deadline = tokio::time::Instant::now() + limits.cancel_lock_timeout;
            loop {
                let locked: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM bulk_job WHERE tenant_id = $1 AND id = $2 FOR UPDATE SKIP LOCKED",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_optional(tx.conn())
                .await
                .map_err(internal("lock the bulk job"))?;
                if locked.is_some() {
                    return Ok(None);
                }
                let exists: Option<Uuid> =
                    sqlx::query_scalar("SELECT id FROM bulk_job WHERE tenant_id = $1 AND id = $2")
                        .bind(tx.tenant().as_uuid())
                        .bind(id)
                        .fetch_optional(tx.conn())
                        .await
                        .map_err(internal("find the bulk job"))?;
                if exists.is_none() {
                    // The pipeline's own read answers `404`.
                    return Ok(None);
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(WriteError::Unavailable {
                        code: "DATABASE_BUSY",
                        detail: "a batch of this job is running; try again".to_owned(),
                        retry_after_secs: 1,
                    });
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        .boxed()
    }
}

/// The active jobs of the tenant and of `owner` (C6).
pub(crate) async fn active_counts(tx: &mut TenantTx<'_>, owner: Uuid) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE created_by = $2) FROM bulk_job \
         WHERE tenant_id = $1 AND status IN ('QUEUED', 'RUNNING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(owner)
    .fetch_one(tx.conn())
    .await
}

/// `409 BULK_JOB_LIMIT` when a new job of `owner` would pass a limit (C6).
pub(crate) fn limit_reached(limits: &BulkSettings, (tenant, user): (i64, i64)) -> Option<WriteError> {
    let refuse = |limit: u64, scope: &str| {
        let mut meta = serde_json::Map::new();
        meta.insert("limit".to_owned(), json!(limit));
        meta.insert("scope".to_owned(), json!(scope));
        conflict(
            BULK_JOB_LIMIT,
            format!("at most {limit} bulk jobs may be queued or running ({scope})"),
            meta,
        )
    };
    let reached = |count: i64, limit: u64| u64::try_from(count).unwrap_or(0) >= limit;
    if reached(tenant, limits.max_active_jobs) {
        return Some(refuse(limits.max_active_jobs, "tenant"));
    }
    reached(user, limits.max_active_jobs_per_user).then(|| refuse(limits.max_active_jobs_per_user, "user"))
}

struct Stamp {
    settings: Settings,
}

impl Stamp {
    async fn create(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        let input = context
            .pipeline
            .input_only(BULK_JOBS)
            .ok_or_else(|| WriteError::Forbidden("a bulk job needs its file".to_owned()))?;
        let value = |name: &str| input.get(name).map(|v| v.expose().clone()).unwrap_or(Value::Null);
        for name in [
            input::FORMAT,
            input::FILE_BYTES,
            input::ROWS_TOTAL,
            input::COLLECTION_REF,
            input::CREDENTIAL,
        ] {
            body.insert(name.to_owned(), value(name));
        }
        // Kn-dev spec p8/26 R13: a selection job's action and where its rows came from.
        for (name, field) in [(input::ACTION, "action"), (input::SOURCE_KIND, "sourceKind")] {
            if input.get(name).is_some() {
                body.insert(field.to_owned(), value(name));
            }
        }
        body.insert("status".to_owned(), json!("QUEUED"));
        for counter in ["rowsProcessed", "rowsSucceeded", "rowsFailed"] {
            body.insert(counter.to_owned(), json!(0));
        }
        let owner = match context.actor {
            Actor::User { user_id, .. } => *user_id,
            _ => return Err(WriteError::Forbidden("a bulk job is a user's".to_owned())),
        };
        let tx = tenant_tx(tx)?;
        let limits = BulkSettings::of(&self.settings, tx.tenant()).await;
        // C6's last step: the tenant's bulk lock, then the count again.
        // The key is bound as text, as `flow_launch` binds the same statement: sqlx caches a
        // prepared statement by its SQL, so a `Uuid` here and a `String` there would answer the
        // second caller on a pooled connection `incorrect binary data format` (kn-dev spec p8/26).
        sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
            .bind(LOCK_CLASS)
            .bind(tx.tenant().as_uuid().to_string())
            .execute(tx.conn())
            .await
            .map_err(internal("the bulk lock"))?;
        let counts = active_counts(tx, owner).await.map_err(internal("count active jobs"))?;
        if let Some(refusal) = limit_reached(&limits, counts) {
            return Err(refusal);
        }
        // Kn-dev spec p9/06 R30, R2: the job sits at the creator's bound node and acts through
        // their assignment there, checked alive now; nobody chooses another node.
        let work = context_error(core_org_tree::hop::caller_context(tx, Some(owner)).await)?;
        body.insert(
            core_model::tree::ORG_NODE_FIELD.to_owned(),
            json!(work.node().to_string()),
        );
        body.insert(
            ORG_ASSIGNMENT.to_owned(),
            work.assignment().map_or(Value::Null, |a| json!(a.to_string())),
        );
        body.insert(BOUND_AT.to_owned(), json!(work.bound_at().to_string()));
        Ok(())
    }
}

/// The served `orgAssignment` and `boundAt` of a job (server-only fields, kn-dev spec p9/06 R30).
const ORG_ASSIGNMENT: &str = "orgAssignment";
const BOUND_AT: &str = "boundAt";

/// A node context, or the write's answer: an ended context is `403 ORG_CONTEXT_ENDED` (kn-dev spec
/// p9/06 R2).
fn context_error(
    context: Result<kn_jobs::NodeContext, kn_jobs::ContextError>,
) -> Result<kn_jobs::NodeContext, WriteError> {
    match context {
        Ok(context) => Ok(context),
        Err(kn_jobs::ContextError::Ended(reason)) => Err(WriteError::Refused {
            code: ORG_CONTEXT_ENDED,
            detail: format!("the org node context of this request has ended: {reason}"),
        }),
        Err(e) => Err(WriteError::Internal(format!("the bulk job's node context: {e}"))),
    }
}

/// `403`: the request's node context ended before its work was queued (kn-dev spec p9/06 R2).
pub(crate) const ORG_CONTEXT_ENDED: &str = "ORG_CONTEXT_ENDED";

/// The stored context of job `job` (kn-dev spec p9/06 R30): its node, assignment and `boundAt`,
/// narrowed in `tx` (the creating transaction, bound at that node).
pub(crate) async fn stored_context(tx: &mut TenantTx<'_>, job: Uuid) -> Result<kn_jobs::NodeContext, WriteError> {
    let (node, assignment, bound_us): (Uuid, Option<Uuid>, i64) = sqlx::query_as(
        "SELECT org_node_id, org_assignment_id, (extract(epoch FROM bound_at) * 1000000)::bigint \
         FROM bulk_job WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(job)
    .fetch_one(tx.conn())
    .await
    .map_err(internal("the job's node context"))?;
    let bound_at = Timestamp::from_microsecond(bound_us).unwrap_or(Timestamp::UNIX_EPOCH);
    context_error(kn_jobs::NodeContext::narrowed(tx, node, assignment, bound_at).await)
}

impl PreStoreHook for Stamp {
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if before.is_none() {
                self.create(&context, tx, body).await?;
            } else if is_cancel(context.actor, body) {
                let now = json!(Timestamp::now().to_string());
                body.insert("cancelledAt".to_owned(), now.clone());
                body.insert("finishedAt".to_owned(), now);
                if let Actor::User { user_id, .. } = context.actor {
                    body.insert("cancelledBy".to_owned(), json!(user_id.to_string()));
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct CancelOnly;

impl ValidatorHook for CancelOnly {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(before) = before else { return Ok(Vec::new()) };
            if matches!(context.actor, Actor::Platform(_)) {
                return Ok(Vec::new());
            }
            let (was, is) = (text(before, "status"), text(after, "status"));
            if was != is && is != Some(CANCELLED) {
                return Ok(vec![FieldError::new(
                    "status",
                    "enum",
                    "an update sets status CANCELLED and nothing else",
                )]);
            }
            if is_final(was) {
                return Err(conflict(
                    BULK_JOB_FINAL,
                    "the job has ended; it cannot be cancelled",
                    serde_json::Map::new(),
                ));
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, BULK_JOBS, &["status"])
    }
}

struct StartOrCancel {
    settings: Settings,
    queue: JobQueue,
}

/// Enqueues `name` (target `bulk-job`) with `details` (C16): never a file name, a cell or a
/// match value.
pub(crate) async fn audit(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    job: &str,
    details: &Value,
) -> Result<PendingReceipt, WriteError> {
    let queue = core_metadata::audit::queue(context)?;
    let event = core_metadata::audit::builder(name, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new("bulk-job", job.to_owned(), None)))
        .details(details)
        .build()
        .map_err(core_metadata::audit::refused)?;
    core_metadata::audit::record(queue, tx, event).await
}

impl StartOrCancel {
    async fn start(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
    ) -> Result<PendingReceipt, WriteError> {
        let input = context
            .pipeline
            .input_only(BULK_JOBS)
            .ok_or_else(|| WriteError::Internal("a created bulk job without its file".into()))?;
        let job = text(stored, "id")
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| WriteError::Internal("a bulk job without an id".into()))?;
        let value = |name: &str| input.get(name).map(|v| v.expose().clone()).unwrap_or(Value::Null);
        let rows = value(input::ROWS);
        let columns = value(input::COLUMNS);
        let file_name = value(input::FILE_NAME);
        let t = tenant_tx(tx)?;
        sqlx::query("UPDATE bulk_job SET file_name = $3, columns = $4 WHERE tenant_id = $1 AND id = $2")
            .bind(t.tenant().as_uuid())
            .bind(job)
            .bind(file_name.as_str().unwrap_or_default())
            .bind(&columns)
            .execute(t.conn())
            .await
            .map_err(internal("the job's file columns"))?;
        if let Some(config) = input.get(input::ACTION_CONFIG) {
            sqlx::query("UPDATE bulk_job SET action_config = $3 WHERE tenant_id = $1 AND id = $2")
                .bind(t.tenant().as_uuid())
                .bind(job)
                .bind(config.expose())
                .execute(t.conn())
                .await
                .map_err(internal("the job's action"))?;
        }
        super::store::insert_rows(t, job, rows.as_array().map_or(&[][..], Vec::as_slice))
            .await
            .map_err(internal("the job's rows"))?;
        let limits = BulkSettings::of(&self.settings, t.tenant()).await;
        // Kn-dev spec p9/06 R30, R31: the batches run at the job's stored context, the one its
        // create checked.
        let work = stored_context(t, job).await?;
        self.queue
            .enqueue(
                t,
                &work,
                NewJob::new(super::BATCH_KIND, json!({"jobId": job, "cursor": 0})).with_policy(limits.policy()),
            )
            .await
            .map_err(|e| WriteError::Internal(format!("enqueue the first batch: {e}")))?;
        let details = json!({
            "collection": stored.get("collection"),
            "operation": stored.get("operation"),
            "format": stored.get("format"),
            "rowsTotal": stored.get("rowsTotal"),
            "fileBytes": stored.get("fileBytes"),
            "dryRun": stored.get("dryRun").cloned().unwrap_or(json!(false)),
            // Kn-dev spec p8/26 R20: the action's name and the source's kind, never an id.
            "action": stored.get("action"),
            "source": stored.get("sourceKind"),
        });
        audit(context, tx, CREATED, &job.to_string(), &details).await
    }

    async fn cancel(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
    ) -> Result<PendingReceipt, WriteError> {
        let job = text(stored, "id")
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| WriteError::Internal("a bulk job without an id".into()))?;
        super::store::delete_rows(tenant_tx(tx)?, job)
            .await
            .map_err(internal("the job's rows"))?;
        let details = json!({
            "collection": stored.get("collection"),
            "operation": stored.get("operation"),
            "rowsProcessed": stored.get("rowsProcessed"),
            "dryRun": stored.get("dryRun").cloned().unwrap_or(json!(false)),
        });
        audit(context, tx, super::CANCELLED_EVENT, &job.to_string(), &details).await
    }
}

impl EffectHook for StartOrCancel {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            match previous {
                None => Ok(vec![self.start(&context, tx, stored).await?]),
                Some(previous)
                    if !matches!(context.actor, Actor::Platform(_))
                        && text(stored, "status") == Some(CANCELLED)
                        && text(previous, "status") != Some(CANCELLED) =>
                {
                    Ok(vec![self.cancel(&context, tx, stored).await?])
                }
                Some(_) => Ok(Vec::new()),
            }
        }
        .boxed()
    }
}

struct FinalOnly;

impl DeleteGuard for FinalOnly {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if is_final(text(record, "status")) {
                Ok(())
            } else {
                Err(conflict(
                    BULK_JOB_ACTIVE,
                    "the job is queued or running; cancel it first",
                    serde_json::Map::new(),
                ))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, BULK_JOBS, &["status"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_statuses() {
        for status in ["COMPLETED", "FAILED", "CANCELLED"] {
            assert!(is_final(Some(status)));
        }
        for status in ["QUEUED", "RUNNING"] {
            assert!(!is_final(Some(status)));
        }
        assert!(!is_final(None));
    }
}
