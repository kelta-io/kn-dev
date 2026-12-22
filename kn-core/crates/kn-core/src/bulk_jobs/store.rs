//! The only Rust that names `bulk_job_row` and `bulk_job_result` (spec p6/09 C9): the parsed
//! rows a job has yet to apply, and each data row's result, plain statements in the caller's
//! `TenantTx` with no pipeline, history or event. Every statement carries the tenant predicate.
//! A row and a result sit at their job's node (kn-dev spec p9/06 R30), copied from the job.

use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

/// Rows per insert statement.
const CHUNK: usize = 1_000;

/// Inserts `rows` (each the cells of data row `index + 1`) for `job`.
pub(crate) async fn insert_rows(tx: &mut TenantTx<'_>, job: Uuid, rows: &[Value]) -> Result<(), sqlx::Error> {
    for (chunk_index, chunk) in rows.chunks(CHUNK).enumerate() {
        let first = chunk_index * CHUNK + 1;
        let ids: Vec<Uuid> = chunk.iter().map(|_| Uuid::now_v7()).collect();
        let numbers: Vec<i32> = (0..chunk.len())
            .map(|i| i32::try_from(first + i).unwrap_or(i32::MAX))
            .collect();
        let cells: Vec<Value> = chunk.to_vec();
        sqlx::query(
            "INSERT INTO bulk_job_row (id, tenant_id, job_id, \"row\", cells, org_node_id) \
             SELECT r.id, $1, $2, r.n, r.cells, j.org_node_id \
             FROM unnest($3::uuid[], $4::int[], $5::jsonb[]) AS r(id, n, cells) \
             JOIN bulk_job j ON j.tenant_id = $1 AND j.id = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(job)
        .bind(&ids)
        .bind(&numbers)
        .bind(&cells)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// The rows of `job` after `cursor`, in order, at most `limit`.
pub(crate) async fn rows_after(
    tx: &mut TenantTx<'_>,
    job: Uuid,
    cursor: i32,
    limit: i64,
) -> Result<Vec<(i32, Value)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT \"row\", cells FROM bulk_job_row WHERE tenant_id = $1 AND job_id = $2 AND \"row\" > $3 \
         ORDER BY \"row\" LIMIT $4",
    )
    .bind(tx.tenant().as_uuid())
    .bind(job)
    .bind(cursor)
    .bind(limit)
    .fetch_all(tx.conn())
    .await
}

/// Deletes the rows of `job` (the transaction that makes it final, C9).
pub(crate) async fn delete_rows(tx: &mut TenantTx<'_>, job: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM bulk_job_row WHERE tenant_id = $1 AND job_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(job)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// One data row's result.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowResult {
    pub(crate) row: i32,
    /// `created`, `updated`, `deleted` or `launched`; `None` for a failed row.
    pub(crate) action: Option<&'static str>,
    /// The record the row wrote or named; a selection row keeps it when it fails (R11).
    pub(crate) record_id: Option<Uuid>,
    /// The flow run a `launched` row started (R19).
    pub(crate) run_id: Option<Uuid>,
    /// `[{code, pointer, rule?}]` on failure.
    pub(crate) errors: Value,
}

/// The job a batch runs: what its rows' results copy.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResultOwner {
    pub(crate) job: Uuid,
    pub(crate) collection_ref: Uuid,
    pub(crate) owner: Uuid,
}

/// Inserts `result` of `owner`'s job.
pub(crate) async fn insert_result(
    tx: &mut TenantTx<'_>,
    owner: ResultOwner,
    result: &RowResult,
) -> Result<(), sqlx::Error> {
    let outcome = if result.action.is_some() { "SUCCEEDED" } else { "FAILED" };
    sqlx::query(
        "INSERT INTO bulk_job_result (id, tenant_id, job_id, collection_ref_id, owner_id, \"row\", outcome, action, \
         record_id, errors, run_id, created_by, updated_by, org_node_id) \
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $5, $5, j.org_node_id \
         FROM bulk_job j WHERE j.tenant_id = $2 AND j.id = $3",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(owner.job)
    .bind(owner.collection_ref)
    .bind(owner.owner)
    .bind(result.row)
    .bind(outcome)
    .bind(result.action)
    .bind(result.record_id)
    .bind(&result.errors)
    .bind(result.run_id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The job's row as the batch reads it, locked (C9).
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct JobRow {
    pub(crate) id: Uuid,
    pub(crate) operation: String,
    pub(crate) collection: String,
    pub(crate) collection_ref_id: Uuid,
    pub(crate) match_field: Option<String>,
    pub(crate) dry_run: bool,
    pub(crate) status: String,
    pub(crate) rows_total: i32,
    pub(crate) rows_processed: i32,
    pub(crate) rows_succeeded: i32,
    pub(crate) rows_failed: i32,
    pub(crate) created_by: Option<Uuid>,
    /// The `ui-record-actions` name of a selection job (R13).
    pub(crate) action: Option<String>,
    /// The action's `{kind, set | flow, confirm}` as frozen at create (R13).
    pub(crate) action_config: Option<Value>,
}

/// `job`'s owner, read without a lock (before the batch's transaction, C2).
pub(crate) async fn owner_of(tx: &mut TenantTx<'_>, job: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    let owner: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT created_by FROM bulk_job WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(job)
            .fetch_optional(tx.conn())
            .await?;
    Ok(owner.flatten())
}

/// Whether `job`'s creating credential is still live (spec p6/09 C2): a job with none (a browser
/// session) is; a PAT is while its row exists and is not revoked (an expiry alone does not stop
/// the job; a swept row counts as revoked); a connected app is while a row with its client id
/// exists and is `active`. An unknown `kind` is not live: fail closed.
pub(crate) async fn credential_live(tx: &mut TenantTx<'_>, job: Uuid) -> Result<bool, sqlx::Error> {
    let credential: Option<Value> =
        sqlx::query_scalar("SELECT credential FROM bulk_job WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(job)
            .fetch_optional(tx.conn())
            .await?
            .flatten();
    let Some(credential) = credential.filter(|c| !c.is_null()) else {
        return Ok(true);
    };
    let id = credential.get("id").and_then(Value::as_str);
    match (credential.get("kind").and_then(Value::as_str), id) {
        (Some("pat"), Some(id)) => {
            let Ok(id) = id.parse::<Uuid>() else { return Ok(false) };
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM personal_access_token \
                 WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL)",
            )
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_one(tx.conn())
            .await
        }
        (Some("app"), Some(client_id)) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM connected_app \
                 WHERE tenant_id = $1 AND client_id = $2 AND active)",
            )
            .bind(tx.tenant().as_uuid())
            .bind(client_id)
            .fetch_one(tx.conn())
            .await
        }
        _ => Ok(false),
    }
}

/// `job`, locked for the batch; `None` when it does not exist.
pub(crate) async fn lock_job(tx: &mut TenantTx<'_>, job: Uuid) -> Result<Option<JobRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, operation, collection, collection_ref_id, match_field, dry_run, status, rows_total, \
         rows_processed, rows_succeeded, rows_failed, created_by, action, action_config \
         FROM bulk_job WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tx.tenant().as_uuid())
    .bind(job)
    .fetch_optional(tx.conn())
    .await
}

/// The per-reader attributes' stored values of `jobs` (C22): owner, file name and columns.
pub(crate) async fn file_columns(
    tx: &mut TenantTx<'_>,
    jobs: &[Uuid],
) -> Result<Vec<(Uuid, Option<Uuid>, String, Value, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, created_by, file_name, columns, collection FROM bulk_job WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(jobs)
    .fetch_all(tx.conn())
    .await
}

/// The per-reader attributes' stored values of `results` (C22): owner, record id, errors, the
/// job's collection and the run a flow row launched (kn-dev spec p8/26 R19).
pub(crate) async fn result_values(
    tx: &mut TenantTx<'_>,
    results: &[Uuid],
) -> Result<Vec<(Uuid, Option<Uuid>, Option<Uuid>, Value, String, Option<Uuid>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, r.owner_id, r.record_id, r.errors, j.collection, r.run_id FROM bulk_job_result r \
         JOIN bulk_job j ON j.tenant_id = r.tenant_id AND j.id = r.job_id \
         WHERE r.tenant_id = $1 AND r.id = ANY($2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(results)
    .fetch_all(tx.conn())
    .await
}

/// The orphans C11 and C15 end: `QUEUED` or `RUNNING` jobs with no live queue job, last
/// changed before `older_than_secs` ago, locked (a job another transaction holds is skipped).
pub(crate) async fn orphans(tx: &mut TenantTx<'_>, older_than_secs: i64, kind: &str) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT j.id FROM bulk_job j WHERE j.tenant_id = $1 AND j.status IN ('QUEUED', 'RUNNING') \
         AND j.updated_at < now() - make_interval(secs => $2) \
         AND NOT EXISTS (SELECT 1 FROM job_queue q WHERE q.tenant_id = j.tenant_id AND q.kind = $3 \
                         AND q.payload->>'jobId' = j.id::text) \
         FOR UPDATE OF j SKIP LOCKED",
    )
    .bind(tx.tenant().as_uuid())
    .bind(older_than_secs as f64)
    .bind(kind)
    .fetch_all(tx.conn())
    .await
}

/// Marks `run` (a flow run) as launched by `job`: the member launch cap leaves it out (kn-dev
/// spec p8/26 R19).
pub(crate) async fn mark_run(tx: &mut TenantTx<'_>, job: Uuid, run: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE flow_run SET bulk_job_id = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .bind(job)
        .execute(tx.conn())
        .await?;
    Ok(())
}
