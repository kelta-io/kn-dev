//! The job's progress (spec p6/09 C9, C11, C16): the batch writes the job's own fields once per
//! batch through the pipeline as `PlatformWriter::BULK_JOBS`, so each batch publishes one record
//! event of the job; a final write also deletes the parsed rows and writes `bulk-job.finished`.

use core_api::RecordsState;
use core_authz::RecordGate;
use core_metadata::store::{Record, Tx};
use core_metadata::{PlatformWriter, Request, WriteError};
use jiff::Timestamp;
use kn_audit::Target;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

use super::store::JobRow;
use super::{BULK_JOBS, FINISHED};

/// The writer of the job's progress, as the audit names it.
const BULK_JOBS_ACTOR: core_metadata::Actor = core_metadata::Actor::Platform(PlatformWriter::BULK_JOBS);

/// How a batch leaves the job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// More rows to go: the counters only (and `RUNNING` on the first batch).
    Running,
    /// Every row has its result.
    Completed,
    /// `FAILED` with this `errorCode` (C2, C9, C11).
    Failed(&'static str),
}

/// Writes the job's counters and status in `tx`: `succeeded` and `failed` rows more than
/// `job` had. Answers the write's events, the audit event's included on a final write.
pub(crate) async fn write(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    job: &JobRow,
    succeeded: i32,
    failed: i32,
    end: &End,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let pipeline = records.engine().pipeline();
    let collection = pipeline
        .registry()
        .get(BULK_JOBS)
        .ok_or_else(|| WriteError::Internal("bulk-jobs is not in the registry".into()))?
        .clone();
    let now = json!(Timestamp::now().to_string());
    let (rows_succeeded, rows_failed) = (job.rows_succeeded + succeeded, job.rows_failed + failed);
    let mut body = Record::new();
    body.insert("rowsSucceeded".into(), json!(rows_succeeded));
    body.insert("rowsFailed".into(), json!(rows_failed));
    body.insert("rowsProcessed".into(), json!(rows_succeeded + rows_failed));
    if job.status == "QUEUED" {
        body.insert("startedAt".into(), now.clone());
        body.insert("status".into(), json!("RUNNING"));
    }
    let final_status = match end {
        End::Running => None,
        End::Completed => Some(("COMPLETED", Value::Null)),
        End::Failed(code) => Some(("FAILED", json!(code))),
    };
    if let Some((status, code)) = &final_status {
        body.insert("status".into(), json!(status));
        body.insert("finishedAt".into(), now);
        body.insert("errorCode".into(), code.clone());
    }
    let correlation = job.id.to_string();
    let request = Request::platform(PlatformWriter::BULK_JOBS, Some(&correlation), None);
    let mut written = pipeline
        .update(&mut Tx::Tenant(tx), &request, &collection, job.id, body)
        .await?;
    if let Some((status, code)) = final_status {
        super::store::delete_rows(tx, job.id)
            .await
            .map_err(|e| WriteError::Internal(format!("the job's rows: {e}")))?;
        written.pending.push(
            finished(
                records,
                tx,
                job.id,
                &json!({
                    "status": status,
                    "errorCode": code,
                    "rowsSucceeded": rows_succeeded,
                    "rowsFailed": rows_failed,
                    "dryRun": job.dry_run,
                }),
            )
            .await?,
        );
    }
    Ok(written.pending)
}

/// `bulk-job.finished` (C16), actor `system`.
async fn finished(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    job: Uuid,
    details: &Value,
) -> Result<PendingReceipt, WriteError> {
    let pipeline = records.engine().pipeline();
    let queue = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| WriteError::Internal("the bulk batch needs the audit queue".into()))?;
    let event = core_metadata::audit::builder(FINISHED, &BULK_JOBS_ACTOR, Some(&job.to_string()), None)
        .target(Some(Target::new("bulk-job", job.to_string(), None)))
        .details(details)
        .build()
        .map_err(core_metadata::audit::refused)?;
    core_metadata::audit::record(queue, &mut Tx::Tenant(tx), event).await
}
