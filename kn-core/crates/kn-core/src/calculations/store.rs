//! The only Rust that names `calculation_kind`, `calculation_run`, `calculation_subject` and
//! `calculation_subject_input` (kn-dev spec p10/06 R6, R9, R16). Plain statements in the caller's
//! `TenantTx`; every one carries the tenant predicate. A subject and an input sit at their run's
//! node, copied from it.

use kn_db::TenantTx;
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

/// A `calculation_kind` row.
#[derive(Debug, Clone)]
pub(crate) struct Kind {
    pub(crate) engine: Value,
    pub(crate) subject_collection: String,
    pub(crate) params: Value,
    pub(crate) as_of_required: bool,
    pub(crate) inputs: Value,
    pub(crate) pins: Option<String>,
    pub(crate) outputs: Value,
    pub(crate) permission: String,
}

/// R34: result records publish events unless the output explicitly opts out.
pub(crate) fn output_events(output: &Value) -> bool {
    output.get("events").and_then(Value::as_bool).unwrap_or(true)
}

/// A `calculation_run` row.
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub(crate) id: Uuid,
    pub(crate) org_node_id: Uuid,
    pub(crate) kind: String,
    pub(crate) key: String,
    pub(crate) version: i32,
    pub(crate) mode: String,
    pub(crate) as_of: Option<String>,
    pub(crate) params: Value,
    pub(crate) subjects: Value,
    pub(crate) failure_policy: Value,
    pub(crate) status: String,
    pub(crate) review_stage: Option<String>,
    pub(crate) snapshot_id: Option<Uuid>,
    pub(crate) engine: Option<Value>,
    pub(crate) subjects_total: i32,
    pub(crate) subjects_skipped: i32,
    pub(crate) subjects_succeeded: i32,
    pub(crate) subjects_failed: i32,
    pub(crate) subjects_matched: i32,
    pub(crate) subjects_differ: i32,
    pub(crate) subjects_missing: i32,
    pub(crate) chunks_total: i32,
    pub(crate) chunks_done: i32,
    pub(crate) chunk_generation: i64,
    pub(crate) result_records: i32,
    pub(crate) error_code: Option<String>,
    pub(crate) reason: Option<String>,
    pub(crate) owner_id: Uuid,
    pub(crate) supersedes_id: Option<Uuid>,
    pub(crate) verifies_id: Option<Uuid>,
}

impl Run {
    pub(crate) fn stage(&self) -> &str {
        if self.status == "CALCULATED" {
            self.review_stage.as_deref().unwrap_or(&self.status)
        } else {
            &self.status
        }
    }
}

pub(crate) async fn set_review_stage(tx: &mut TenantTx<'_>, run: Uuid, stage: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE calculation_run SET review_stage = $3, updated_at = now() WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .bind(stage)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The columns of a run row; a macro so a statement is one literal.
macro_rules! run_columns {
    () => {
        "id, org_node_id, kind, key, version, mode, to_char(as_of, 'YYYY-MM-DD') AS as_of, params, subjects, \
         failure_policy, status, review_stage, snapshot_id, engine, subjects_total, subjects_skipped, subjects_succeeded, \
         subjects_failed, subjects_matched, subjects_differ, subjects_missing, chunks_total, chunks_done, chunk_generation, \
         result_records, error_code, reason, owner_id, supersedes_id, verifies_id"
    };
}

fn run(row: &sqlx::postgres::PgRow) -> Result<Run, sqlx::Error> {
    Ok(Run {
        id: row.try_get("id")?,
        org_node_id: row.try_get("org_node_id")?,
        kind: row.try_get("kind")?,
        key: row.try_get("key")?,
        version: row.try_get("version")?,
        mode: row.try_get("mode")?,
        as_of: row.try_get("as_of")?,
        params: row.try_get("params")?,
        subjects: row.try_get("subjects")?,
        failure_policy: row.try_get("failure_policy")?,
        status: row.try_get("status")?,
        review_stage: row.try_get("review_stage")?,
        snapshot_id: row.try_get("snapshot_id")?,
        engine: row.try_get("engine")?,
        subjects_total: row.try_get("subjects_total")?,
        subjects_skipped: row.try_get("subjects_skipped")?,
        subjects_succeeded: row.try_get("subjects_succeeded")?,
        subjects_failed: row.try_get("subjects_failed")?,
        subjects_matched: row.try_get("subjects_matched")?,
        subjects_differ: row.try_get("subjects_differ")?,
        subjects_missing: row.try_get("subjects_missing")?,
        chunks_total: row.try_get("chunks_total")?,
        chunks_done: row.try_get("chunks_done")?,
        chunk_generation: row.try_get("chunk_generation")?,
        result_records: row.try_get("result_records")?,
        error_code: row.try_get("error_code")?,
        reason: row.try_get("reason")?,
        owner_id: row.try_get("owner_id")?,
        supersedes_id: row.try_get("supersedes_id")?,
        verifies_id: row.try_get("verifies_id")?,
    })
}

/// The kind `key`.
pub(crate) async fn kind(tx: &mut TenantTx<'_>, key: &str) -> Result<Option<Kind>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT engine, owner, subject_collection, params, as_of_required, inputs, pins, outputs, permission \
         FROM calculation_kind WHERE tenant_id = $1 AND key = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|row| {
        Ok(Kind {
            // The owner joins the engine's value: it names the module that supplies the engine.
            engine: {
                let mut engine: Value = row.try_get("engine")?;
                if let Some(map) = engine.as_object_mut() {
                    map.insert("owner".to_owned(), Value::String(row.try_get("owner")?));
                }
                engine
            },
            subject_collection: row.try_get("subject_collection")?,
            params: row.try_get("params")?,
            as_of_required: row.try_get("as_of_required")?,
            inputs: row.try_get("inputs")?,
            pins: row.try_get("pins")?,
            outputs: row.try_get("outputs")?,
            permission: row.try_get("permission")?,
        })
    })
    .transpose()
}

/// The run `id`, its row locked.
pub(crate) async fn lock_run(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Run>, sqlx::Error> {
    let row = sqlx::query(concat!(
        "SELECT ",
        run_columns!(),
        " FROM calculation_run WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(run).transpose()
}

/// The run `id`, not locked.
pub(crate) async fn get_run(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Run>, sqlx::Error> {
    let row = sqlx::query(concat!(
        "SELECT ",
        run_columns!(),
        " FROM calculation_run WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(run).transpose()
}

/// Takes the advisory lock of `(kind, key)` for the transaction (R13).
pub(crate) async fn lock_key(tx: &mut TenantTx<'_>, kind: &str, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || '/calculation-run/' || $2 || '/' || $3, 0))")
        .bind(tx.tenant().as_uuid().to_string())
        .bind(kind)
        .bind(key)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The highest version of `(kind, key)` and the id of the live (`QUEUED`, `PLANNING` or
/// `CALCULATING`) version, when there is one.
pub(crate) async fn versions(
    tx: &mut TenantTx<'_>,
    kind: &str,
    key: &str,
) -> Result<(i32, Option<Uuid>, Option<Uuid>), sqlx::Error> {
    let top: Option<(i32, Uuid)> = sqlx::query_as(
        "SELECT version, id FROM calculation_run WHERE tenant_id = $1 AND kind = $2 AND key = $3 \
         ORDER BY version DESC LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(kind)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    let live: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM calculation_run WHERE tenant_id = $1 AND kind = $2 AND key = $3 \
         AND status IN ('QUEUED', 'PLANNING', 'CALCULATING') LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(kind)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    Ok((top.map_or(0, |t| t.0), top.map(|t| t.1), live))
}

/// What a create writes.
pub(crate) struct New<'a> {
    pub(crate) id: Uuid,
    pub(crate) org_node: Uuid,
    pub(crate) kind: &'a str,
    pub(crate) key: &'a str,
    pub(crate) version: i32,
    pub(crate) mode: &'a str,
    pub(crate) as_of: Option<&'a str>,
    pub(crate) params: &'a Value,
    pub(crate) subjects: &'a Value,
    pub(crate) failure_policy: &'a Value,
    pub(crate) snapshot: Option<Uuid>,
    pub(crate) reason: Option<&'a str>,
    pub(crate) owner: Uuid,
    pub(crate) supersedes: Option<Uuid>,
    pub(crate) verifies: Option<Uuid>,
}

/// Inserts a `QUEUED` run.
pub(crate) async fn insert_run(tx: &mut TenantTx<'_>, new: &New<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO calculation_run (id, tenant_id, org_node_id, kind, key, version, mode, as_of, params, \
         subjects, failure_policy, status, snapshot_id, reason, owner_id, supersedes_id, verifies_id, created_by, \
         updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::date, $9, $10, $11, 'QUEUED', $12, $13, $14, $15, $16, $14, $14)",
    )
    .bind(new.id)
    .bind(tx.tenant().as_uuid())
    .bind(new.org_node)
    .bind(new.kind)
    .bind(new.key)
    .bind(new.version)
    .bind(new.mode)
    .bind(new.as_of)
    .bind(new.params)
    .bind(new.subjects)
    .bind(new.failure_policy)
    .bind(new.snapshot)
    .bind(new.reason)
    .bind(new.owner)
    .bind(new.supersedes)
    .bind(new.verifies)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The number of runs of the tenant that plan or calculate, other than `except`.
pub(crate) async fn active_runs(tx: &mut TenantTx<'_>, except: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM calculation_run WHERE tenant_id = $1 AND id <> $2 \
         AND status IN ('PLANNING', 'CALCULATING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(except)
    .fetch_one(tx.conn())
    .await
}

/// Serializes the tenant's `QUEUED` → `PLANNING` admission across plan workers and nodes.
pub(crate) async fn lock_admission(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || '/calculation-admission', 0))")
        .bind(tx.tenant().as_uuid().to_string())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Whole seconds until the queue deadline, rounded up so a deferred job cannot wake early.
pub(crate) async fn queue_seconds_left(tx: &mut TenantTx<'_>, id: Uuid, seconds: u64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT CEIL($3::bigint - EXTRACT(EPOCH FROM clock_timestamp() - queued_at))::bigint \
         FROM calculation_run WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(i64::try_from(seconds).unwrap_or(i64::MAX))
    .fetch_one(tx.conn())
    .await
}

/// `PLANNING`, started now (kept when the run has started).
pub(crate) async fn start_planning(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET status = 'PLANNING', started_at = COALESCE(started_at, now()), \
         updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Records the engine and the pin of a planning run.
pub(crate) async fn set_engine_and_pin(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    engine: &Value,
    snapshot: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET engine = $3, snapshot_id = COALESCE($4, snapshot_id), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(engine)
    .bind(snapshot)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Ends a run `FAILED` (or `CANCELLED`) with `code`; `finished_at` is now.
pub(crate) async fn end_run(tx: &mut TenantTx<'_>, id: Uuid, status: &str, code: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET status = $3, error_code = $4, finished_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(status)
    .bind(code)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A planned subject: `(ordinal, subject id, document)`.
pub(crate) struct Planned {
    pub(crate) ordinal: i32,
    pub(crate) subject: Uuid,
    pub(crate) document: Value,
    pub(crate) bytes: i32,
    pub(crate) input_hash: String,
}

/// Inserts the subject and input rows of `planned` for `run`.
pub(crate) async fn insert_subjects(tx: &mut TenantTx<'_>, run: &Run, planned: &[Planned]) -> Result<(), sqlx::Error> {
    if planned.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = planned.iter().map(|_| Uuid::now_v7()).collect();
    let ordinals: Vec<i32> = planned.iter().map(|p| p.ordinal).collect();
    let subjects: Vec<Uuid> = planned.iter().map(|p| p.subject).collect();
    let hashes: Vec<String> = planned.iter().map(|p| p.input_hash.clone()).collect();
    sqlx::query(
        "INSERT INTO calculation_subject (id, tenant_id, org_node_id, run_id, ordinal, subject_id, status, input_hash) \
         SELECT r.id, $1, $2, $3, r.ordinal, r.subject, 'PENDING', r.hash \
         FROM unnest($4::uuid[], $5::int[], $6::uuid[], $7::text[]) AS r(id, ordinal, subject, hash) \
         ON CONFLICT (tenant_id, run_id, ordinal) DO NOTHING",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run.org_node_id)
    .bind(run.id)
    .bind(&ids)
    .bind(&ordinals)
    .bind(&subjects)
    .bind(&hashes)
    .execute(tx.conn())
    .await?;
    let input_ids: Vec<Uuid> = planned.iter().map(|_| Uuid::now_v7()).collect();
    let documents: Vec<Value> = planned.iter().map(|p| p.document.clone()).collect();
    let bytes: Vec<i32> = planned.iter().map(|p| p.bytes).collect();
    sqlx::query(
        "INSERT INTO calculation_subject_input (id, tenant_id, org_node_id, run_id, ordinal, document, bytes) \
         SELECT r.id, $1, $2, $3, r.ordinal, r.document, r.bytes \
         FROM unnest($4::uuid[], $5::int[], $6::jsonb[], $7::int[]) AS r(id, ordinal, document, bytes) \
         ON CONFLICT (tenant_id, run_id, ordinal) DO NOTHING",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run.org_node_id)
    .bind(run.id)
    .bind(&input_ids)
    .bind(&ordinals)
    .bind(&documents)
    .bind(&bytes)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// How many subject rows and how many input bytes the run holds.
pub(crate) async fn planned_so_far(tx: &mut TenantTx<'_>, run: Uuid) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2), \
         (SELECT COALESCE(sum(bytes), 0)::bigint FROM calculation_subject_input WHERE tenant_id = $1 AND run_id = $2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .fetch_one(tx.conn())
    .await
}

/// Subjects whose frozen input already committed during planning.
pub(crate) async fn planned_subjects(tx: &mut TenantTx<'_>, run: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT subject_id FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2 ORDER BY ordinal",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .fetch_all(tx.conn())
    .await
}

/// `CALCULATING` (or `CALCULATED` when nothing is to compute) with the planned counts.
pub(crate) async fn finish_planning(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    total: i32,
    skipped: i32,
    chunks: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET subjects_total = $3, subjects_skipped = $4, chunks_total = $5, \
         planned_at = now(), status = CASE WHEN $3 = 0 THEN 'CALCULATED' ELSE 'CALCULATING' END, \
         calculated_at = CASE WHEN $3 = 0 THEN now() END, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(total)
    .bind(skipped)
    .bind(chunks)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A pending subject with its stored input.
pub(crate) struct Pending {
    pub(crate) ordinal: i32,
    pub(crate) subject: Uuid,
    pub(crate) document: Value,
}

/// The `PENDING` subjects of `run` with ordinals in `[from, to]`, with their stored inputs.
pub(crate) async fn pending(tx: &mut TenantTx<'_>, run: Uuid, from: i32, to: i32) -> Result<Vec<Pending>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT s.ordinal, s.subject_id, i.document FROM calculation_subject s \
         JOIN calculation_subject_input i ON i.tenant_id = s.tenant_id AND i.run_id = s.run_id AND i.ordinal = s.ordinal \
         WHERE s.tenant_id = $1 AND s.run_id = $2 AND s.status = 'PENDING' AND s.ordinal BETWEEN $3 AND $4 \
         ORDER BY s.ordinal",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(from)
    .bind(to)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok(Pending {
                ordinal: row.try_get("ordinal")?,
                subject: row.try_get("subject_id")?,
                document: row.try_get("document")?,
            })
        })
        .collect()
}

/// Marks the subject `ordinal` done if it is still `PENDING`; whether it was (R19: the status
/// committed with the outputs is the exactly-once key).
#[allow(clippy::too_many_arguments)] // one subject's settled columns
pub(crate) async fn settle_subject(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    ordinal: i32,
    status: &str,
    result_hash: Option<&str>,
    engine_digest: &str,
    error: Option<(&str, &str)>,
    duration_ms: i32,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE calculation_subject SET status = $4, result_hash = $5, engine_digest = $6, error_code = $7, \
         error_cause = $8, duration_ms = $9, attempts = attempts + 1, updated_at = now() \
         WHERE tenant_id = $1 AND run_id = $2 AND ordinal = $3 AND status = 'PENDING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(ordinal)
    .bind(status)
    .bind(result_hash)
    .bind(engine_digest)
    .bind(error.map(|e| e.0))
    .bind(error.map(|e| e.1))
    .bind(duration_ms)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(done == 1)
}

/// Adds to the run's counters and returns `(failed, pending)` after.
pub(crate) async fn bump(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    succeeded: i32,
    failed: i32,
    records: i32,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE calculation_run SET subjects_succeeded = subjects_succeeded + $3, \
         subjects_failed = subjects_failed + $4, result_records = result_records + $5, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 RETURNING subjects_failed",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(succeeded)
    .bind(failed)
    .bind(records)
    .fetch_one(tx.conn())
    .await
}

/// A finished chunk: counts it and says whether the run is calculated (no chunk left and no
/// subject pending); moves the run to `CALCULATED` when it is.
pub(crate) async fn chunk_done(tx: &mut TenantTx<'_>, run: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET chunks_done = chunks_done + 1, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .execute(tx.conn())
    .await?;
    let finished: bool = sqlx::query_scalar(
        "SELECT chunks_done >= chunks_total AND NOT EXISTS (SELECT 1 FROM calculation_subject \
         WHERE tenant_id = $1 AND run_id = $2 AND status = 'PENDING') \
         FROM calculation_run WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .fetch_one(tx.conn())
    .await?;
    if finished {
        sqlx::query(
            "UPDATE calculation_run SET status = 'CALCULATED', calculated_at = now(), updated_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND status = 'CALCULATING'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .execute(tx.conn())
        .await?;
    }
    Ok(finished)
}

/// The permission of each kind named in `kinds`.
pub(crate) async fn permissions(
    tx: &mut TenantTx<'_>,
    kinds: &[String],
) -> Result<std::collections::HashMap<String, String>, sqlx::Error> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, permission FROM calculation_kind WHERE tenant_id = $1 AND key = ANY($2)")
            .bind(tx.tenant().as_uuid())
            .bind(kinds)
            .fetch_all(tx.conn())
            .await?;
    Ok(rows.into_iter().collect())
}

/// A list filter (R6).
#[derive(Default)]
pub(crate) struct Filter {
    pub(crate) kind: Option<String>,
    pub(crate) key: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) mode: Option<String>,
    /// The run the page follows: `(queued_at micros, id)`.
    pub(crate) after: Option<(i64, Uuid)>,
}

/// A page of runs, newest first, with `queued_at` in microseconds.
pub(crate) async fn list_runs(
    tx: &mut TenantTx<'_>,
    filter: &Filter,
    limit: i64,
) -> Result<Vec<(Run, i64)>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        run_columns!(),
        ", (EXTRACT(EPOCH FROM queued_at) * 1000000)::bigint AS queued_micros FROM calculation_run \
         WHERE tenant_id = $1 AND ($2::text IS NULL OR kind = $2) AND ($3::text IS NULL OR key = $3) \
         AND ($4::text IS NULL OR (CASE WHEN status = 'CALCULATED' THEN COALESCE(review_stage, status) ELSE status END) = $4) AND ($5::text IS NULL OR mode = $5) \
         AND ($6::bigint IS NULL OR (queued_at, id) < (to_timestamp($6::double precision / 1000000), $7)) \
         ORDER BY queued_at DESC, id DESC LIMIT $8"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(&filter.kind)
    .bind(&filter.key)
    .bind(&filter.status)
    .bind(&filter.mode)
    .bind(filter.after.map(|a| a.0))
    .bind(filter.after.map_or(Uuid::nil(), |a| a.1))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| Ok((run(row)?, row.try_get("queued_micros")?)))
        .collect()
}

/// The version of `(kind, key)` that is `current`: the highest `CLOSED` one (R13).
pub(crate) async fn current(tx: &mut TenantTx<'_>, kind: &str, key: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM calculation_run WHERE tenant_id = $1 AND kind = $2 AND key = $3 AND status = 'CLOSED' \
         ORDER BY version DESC LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(kind)
    .bind(key)
    .fetch_optional(tx.conn())
    .await
}

/// A subject row as the subjects route serves it.
pub(crate) struct SubjectRow {
    pub(crate) id: Uuid,
    pub(crate) ordinal: i32,
    pub(crate) subject_id: Uuid,
    pub(crate) status: String,
    pub(crate) attempts: i32,
    pub(crate) input_hash: Option<String>,
    pub(crate) result_hash: Option<String>,
    pub(crate) engine_digest: Option<String>,
    pub(crate) error_code: Option<String>,
    pub(crate) error_cause: Option<String>,
    pub(crate) duration_ms: Option<i32>,
}

/// The subjects of `run` after ordinal `after`, optionally by status and error code.
pub(crate) async fn list_subjects(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    status: Option<&str>,
    error_code: Option<&str>,
    after: i32,
    limit: i64,
) -> Result<Vec<SubjectRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, ordinal, subject_id, status, attempts, input_hash, result_hash, engine_digest, error_code, \
         error_cause, duration_ms FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2 \
         AND ordinal > $3 AND ($4::text IS NULL OR status = $4) AND ($5::text IS NULL OR error_code = $5) \
         ORDER BY ordinal LIMIT $6",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(after)
    .bind(status)
    .bind(error_code)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok(SubjectRow {
                id: row.try_get("id")?,
                ordinal: row.try_get("ordinal")?,
                subject_id: row.try_get("subject_id")?,
                status: row.try_get("status")?,
                attempts: row.try_get("attempts")?,
                input_hash: row.try_get("input_hash")?,
                result_hash: row.try_get("result_hash")?,
                engine_digest: row.try_get("engine_digest")?,
                error_code: row.try_get("error_code")?,
                error_cause: row.try_get("error_cause")?,
                duration_ms: row.try_get("duration_ms")?,
            })
        })
        .collect()
}

/// How many subjects of `run` are `PENDING`.
pub(crate) async fn pending_count(tx: &mut TenantTx<'_>, run: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2 AND status = 'PENDING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .fetch_one(tx.conn())
    .await
}

/// Sets the `FAILED` subjects of `run` (those in `subjects` when given) back to `PENDING`, takes
/// them off the failed count and restarts the chunk walk (R20). The number reset.
pub(crate) async fn retry_failed(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    subjects: Option<&[Uuid]>,
) -> Result<i64, sqlx::Error> {
    let reset = sqlx::query(
        "UPDATE calculation_subject SET status = 'PENDING', error_code = NULL, error_cause = NULL, \
         updated_at = now() WHERE tenant_id = $1 AND run_id = $2 AND status = 'FAILED' \
         AND ($3::uuid[] IS NULL OR subject_id = ANY($3))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(subjects.map(<[Uuid]>::to_vec))
    .execute(tx.conn())
    .await?
    .rows_affected();
    let reset = i64::try_from(reset).unwrap_or(i64::MAX);
    if reset == 0 {
        return Ok(0);
    }
    sqlx::query(
        "UPDATE calculation_run SET subjects_failed = GREATEST(subjects_failed - $3, 0), chunks_done = 0, chunk_generation = chunk_generation + 1, \
         status = 'CALCULATING', calculated_at = NULL, error_code = NULL, finished_at = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(i32::try_from(reset).unwrap_or(i32::MAX))
    .execute(tx.conn())
    .await?;
    Ok(reset)
}

/// Sets the run's terminal status (`CLOSED` or `CANCELLED`) with its timestamp and `reason`.
pub(crate) async fn finish_run(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    status: &str,
    reason: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET status = $3, reason = COALESCE($4, reason), \
         closed_at = CASE WHEN $3 = 'CLOSED' THEN now() ELSE closed_at END, \
         finished_at = CASE WHEN $3 = 'CANCELLED' THEN now() ELSE finished_at END, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(status)
    .bind(reason)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// R30: copies the verified run's succeeded subjects and their stored inputs into `run`, numbered
/// from 1 again. The count copied.
pub(crate) async fn copy_verified(tx: &mut TenantTx<'_>, run: &Run, verified: Uuid) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query(
        "WITH src AS (SELECT s.subject_id, s.input_hash, i.document, i.bytes, \
         row_number() OVER (ORDER BY s.ordinal) AS n FROM calculation_subject s \
         JOIN calculation_subject_input i ON i.tenant_id = s.tenant_id AND i.run_id = s.run_id AND i.ordinal = s.ordinal \
         WHERE s.tenant_id = $1 AND s.run_id = $2 AND s.status = 'SUCCEEDED' AND s.result_hash IS NOT NULL), \
         subjects AS (INSERT INTO calculation_subject (id, tenant_id, org_node_id, run_id, ordinal, subject_id, status, input_hash) \
         SELECT gen_random_uuid(), $1, $3, $4, n::int, subject_id, 'PENDING', input_hash FROM src RETURNING 1) \
         INSERT INTO calculation_subject_input (id, tenant_id, org_node_id, run_id, ordinal, document, bytes) \
         SELECT gen_random_uuid(), $1, $3, $4, n::int, document, bytes FROM src",
    )
    .bind(tx.tenant().as_uuid())
    .bind(verified)
    .bind(run.org_node_id)
    .bind(run.id)
    .execute(tx.conn())
    .await?;
    let copied: i64 =
        sqlx::query_scalar("SELECT count(*) FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(run.id)
            .fetch_one(tx.conn())
            .await?;
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2 \
         AND NOT (status = 'SUCCEEDED' AND result_hash IS NOT NULL)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(verified)
    .fetch_one(tx.conn())
    .await?;
    sqlx::query("UPDATE calculation_run SET subjects_missing = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run.id)
        .bind(i32::try_from(missing).unwrap_or(i32::MAX))
        .execute(tx.conn())
        .await?;
    Ok((copied, missing))
}

/// Whether the verified run still holds stored inputs (R29, R30).
pub(crate) async fn has_inputs(tx: &mut TenantTx<'_>, run: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM calculation_subject_input WHERE tenant_id = $1 AND run_id = $2)")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .fetch_one(tx.conn())
        .await
}

/// The stored result hash of each of `subjects` in `run`.
pub(crate) async fn result_hashes(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    subjects: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, String>, sqlx::Error> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT subject_id, result_hash FROM calculation_subject WHERE tenant_id = $1 AND run_id = $2 \
         AND subject_id = ANY($3) AND result_hash IS NOT NULL",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(subjects)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().collect())
}

/// R30: adds to a `VERIFY` run's counters.
pub(crate) async fn bump_verify(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    matched: i32,
    differ: i32,
    missing: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calculation_run SET subjects_matched = subjects_matched + $3, subjects_succeeded = subjects_succeeded + $3, \
         subjects_differ = subjects_differ + $4, subjects_missing = subjects_missing + $5, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(matched)
    .bind(differ)
    .bind(missing)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Deletes `run` after pointing the rows that name it elsewhere (supersedes, verifies); its
/// subject and input rows go with it.
pub(crate) async fn delete_run(tx: &mut TenantTx<'_>, run: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE calculation_run SET supersedes_id = NULL WHERE tenant_id = $1 AND supersedes_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .execute(tx.conn())
        .await?;
    sqlx::query("UPDATE calculation_run SET verifies_id = NULL WHERE tenant_id = $1 AND verifies_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .execute(tx.conn())
        .await?;
    sqlx::query("DELETE FROM calculation_run WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// R29: the retention sweep of one tenant: `(runs deleted, runs left alone, inputs deleted)`.
/// `runs_older_days` and `inputs_older_days` of 0 skip that part.
pub(crate) async fn sweep(
    tx: &mut TenantTx<'_>,
    runs_older_days: i64,
    inputs_older_days: i64,
    batch: i64,
) -> Result<(i64, i64, i64), sqlx::Error> {
    let mut deleted = 0;
    let mut left = 0;
    if runs_older_days > 0 {
        let due: Vec<(Uuid, i32, String)> = sqlx::query_as(
            "SELECT id, result_records, mode FROM calculation_run WHERE tenant_id = $1 \
             AND status IN ('CANCELLED', 'FAILED') AND finished_at < now() - make_interval(days => $2::int) \
             ORDER BY finished_at LIMIT $3",
        )
        .bind(tx.tenant().as_uuid())
        .bind(i32::try_from(runs_older_days).unwrap_or(i32::MAX))
        .bind(batch)
        .fetch_all(tx.conn())
        .await?;
        for (id, records, mode) in due {
            if records == 0 || mode == "VERIFY" {
                delete_run(tx, id).await?;
                deleted += 1;
            } else {
                left += 1;
            }
        }
    }
    let mut inputs = 0;
    if inputs_older_days > 0 {
        let removed = sqlx::query(
            "DELETE FROM calculation_subject_input WHERE tenant_id = $1 AND run_id IN (SELECT id FROM calculation_run \
             WHERE tenant_id = $1 AND status = 'CLOSED' AND closed_at < now() - make_interval(days => $2::int))",
        )
        .bind(tx.tenant().as_uuid())
        .bind(i32::try_from(inputs_older_days).unwrap_or(i32::MAX))
        .execute(tx.conn())
        .await?
        .rows_affected();
        inputs = i64::try_from(removed).unwrap_or(i64::MAX);
    }
    Ok((deleted, left, inputs))
}

/// Whether a kind of this tenant names `collection` as an output (R5).
pub(crate) async fn is_output(tx: &mut TenantTx<'_>, collection: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM calculation_kind WHERE tenant_id = $1 \
         AND outputs @> jsonb_build_array(jsonb_build_object('collection', $2::text)))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .fetch_one(tx.conn())
    .await
}

/// The keys of the kinds that name `collection` as their subject or an output, and, with
/// `field`, name that field as an output's `runField`, `subjectField` or `lineField` (R4's
/// restricting references).
pub(crate) async fn kinds_naming(
    tx: &mut TenantTx<'_>,
    collection: &str,
    field: Option<&str>,
) -> Result<Vec<String>, sqlx::Error> {
    let rows = match field {
        None => {
            sqlx::query_scalar(
                "SELECT key FROM calculation_kind WHERE tenant_id = $1 AND (subject_collection = $2 \
                 OR EXISTS (SELECT 1 FROM jsonb_array_elements(outputs) o WHERE o->>'collection' = $2)) \
                 ORDER BY key",
            )
            .bind(tx.tenant().as_uuid())
            .bind(collection)
            .fetch_all(tx.conn())
            .await?
        }
        Some(field) => {
            sqlx::query_scalar(
                "SELECT key FROM calculation_kind WHERE tenant_id = $1 AND EXISTS (SELECT 1 \
                 FROM jsonb_array_elements(outputs) o WHERE o->>'collection' = $2 \
                 AND $3 IN (o->>'runField', o->>'subjectField', o->>'lineField')) ORDER BY key",
            )
            .bind(tx.tenant().as_uuid())
            .bind(collection)
            .bind(field)
            .fetch_all(tx.conn())
            .await?
        }
    };
    Ok(rows)
}
