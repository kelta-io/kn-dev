//! The queue kind `core.records.bulk` (spec p6/09 C2, C3, C7, C9–C11, C21, C23): one batch of a
//! job per queue job.
//!
//! Before the batch's transaction: the job's owner as a run identity (core-authz's one
//! constructor, `RecordGate::run_identity`, bound to the job's stored assignment and node, kn-dev
//! spec p9/06 R31) and `tool_ready` (authorization converged now). Every transaction binds the
//! job's node (`Job::binding`).
//! In one `TenantTx`: the job's row lock; nothing (and the queue job completed) when the job is
//! final or the payload's cursor is stale; the owner's check (an `ACTIVE` user holding
//! `API_ACCESS` and `BULK_RECORD_JOBS`, else `FAILED ACTOR_UNAVAILABLE`), the creating credential's
//! (a PAT not revoked, a connected app present and active, else `FAILED CREDENTIAL_REVOKED`) and
//! the collection's
//! (the stored id under the same name, else `FAILED COLLECTION_GONE`); then rows after the cursor
//! until `bulk.batch-size` rows or `bulk.batch-max-seconds`, each through the record entry
//! (`bulk_call`, `Origin::Bulk`) in its own savepoint, its result inserted; the progress write;
//! the next queue job or the final write; this queue job's completion; one commit.

use std::sync::Arc;
use std::time::Instant;

use core_api::error::ApiError;
use core_api::records::{BulkCall, ToolOperation, ToolReady};
use core_api::{Gate, RecordsState};
use core_authz::RecordGate;
use core_model::Collection;
use core_query::Fresh;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, JobQueue, NewJob, Outcome};
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::create::Op;
use super::progress::{self, End};
use super::store::{self, JobRow, ResultOwner, RowResult};
use super::{BATCH_KIND, BulkSettings};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

use super::{BULK_RECORD_JOBS, RUN_BULK_ACTIONS};

/// The retry error of a batch past `bulk.batch-timeout-seconds` (C11): the job ends `TIMEOUT`, not
/// `EXHAUSTED`, when it was the last attempt.
const BATCH_TIMED_OUT: &str = "BATCH_TIMED_OUT";

/// The batch handler.
pub(crate) struct BatchHandler {
    records: RecordsState<RecordGate>,
    queue: JobQueue,
}

impl BatchHandler {
    /// The handler over the record routes' state and the job queue.
    pub(crate) fn new(records: RecordsState<RecordGate>, queue: JobQueue) -> Arc<Self> {
        Arc::new(Self { records, queue })
    }
}

/// The payload `{jobId, cursor}` (C9).
fn payload(job: &Job) -> Option<(Uuid, i32)> {
    let id = job.payload.get("jobId")?.as_str()?.parse().ok()?;
    let cursor = i32::try_from(job.payload.get("cursor")?.as_i64()?).ok()?;
    Some((id, cursor))
}

/// The empty cell: absent, `null` or empty text.
fn is_empty(cell: Option<&Value>) -> bool {
    match cell {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(_) => false,
    }
}

/// A cell's value for `field`: a CSV string by its storage type's text rule (C8), else as is.
fn converted(collection: &Collection, field: &str, cell: &Value, csv: bool) -> Value {
    match (cell, collection.field(field)) {
        (Value::String(text), Some(f)) if csv => f.storage().from_text(&f.config(), text),
        _ => cell.clone(),
    }
}

/// What a selection job does to each row (kn-dev spec p8/26 R13), from its frozen config.
enum Action {
    /// `PATCH` each record with these values and the version the selection saw.
    Update(Map<String, Value>),
    /// Launch the flow with this id about each record as the owner.
    Flow(String),
}

impl Action {
    fn of(config: &Value) -> Option<Self> {
        match config.get("kind").and_then(Value::as_str)? {
            "update" => Some(Self::Update(config.get("set")?.as_object()?.clone())),
            "flow" => Some(Self::Flow(config.get("flowId")?.as_str()?.to_owned())),
            _ => None,
        }
    }
}

/// The stored uuid of a wire id as the record routes serve it.
fn stored_id(id: &str) -> Option<Uuid> {
    kn_wire_id::decode(id)
        .ok()
        .map(|(_, uuid)| uuid)
        .or_else(|| Uuid::parse_str(id).ok())
}

/// The record API document of a row's write (C23): every column but `skip` and `id`; a
/// reference's id under `relationships`.
pub(crate) fn document(
    collection: &Collection,
    cells: &Map<String, Value>,
    id: Option<&str>,
    skip: Option<&str>,
    csv: bool,
) -> Value {
    let mut attributes = Map::new();
    let mut relationships = Map::new();
    for (column, cell) in cells {
        if column == "id" || Some(column.as_str()) == skip {
            continue;
        }
        match collection.field(column).and_then(core_model::Field::target) {
            Some(target) => {
                let data = match cell {
                    Value::Null => Value::Null,
                    Value::String(text) if text.is_empty() => Value::Null,
                    other => {
                        json!({"type": target, "id": other.as_str().map_or_else(|| other.to_string(), str::to_owned)})
                    }
                };
                relationships.insert(column.clone(), json!({"data": data}));
            }
            None => {
                attributes.insert(column.clone(), converted(collection, column, cell, csv));
            }
        }
    }
    let mut data = Map::new();
    data.insert("type".into(), json!(collection.name()));
    if let Some(id) = id {
        data.insert("id".into(), json!(id));
    }
    data.insert("attributes".into(), Value::Object(attributes));
    if !relationships.is_empty() {
        data.insert("relationships".into(), Value::Object(relationships));
    }
    json!({ "data": data })
}

/// A row's failure as stored (C6's result shape): codes and pointers, never a value. The
/// record API's `/data/attributes/<f>` and `/data/relationships/<f>` become `/<f>`.
pub(crate) fn failure(errors: &[Value]) -> Value {
    let entries: Vec<Value> = errors
        .iter()
        .map(|error| {
            let mut entry = Map::new();
            entry.insert("code".into(), error.get("code").cloned().unwrap_or(json!("UNKNOWN")));
            let pointer = error.pointer("/source/pointer").and_then(Value::as_str).map(|p| {
                p.strip_prefix("/data/attributes")
                    .or_else(|| p.strip_prefix("/data/relationships"))
                    .unwrap_or(p)
                    .to_owned()
            });
            entry.insert("pointer".into(), pointer.map_or(Value::Null, Value::String));
            if let Some(rule) = error.pointer("/meta/rule") {
                entry.insert("rule".into(), rule.clone());
            }
            Value::Object(entry)
        })
        .collect();
    Value::Array(entries)
}

fn code(code: &str) -> Value {
    json!([{ "code": code, "pointer": Value::Null }])
}

/// Whether the whole batch is to be retried: a busy answer (C11), not a row's failure.
fn busy(error: &ApiError) -> bool {
    error.status().as_u16() == 503
}

enum RowOutcome {
    Done(RowResult, Vec<PendingReceipt>),
    Busy(String),
}

struct Run<'a> {
    records: &'a RecordsState<RecordGate>,
    identity: &'a <RecordGate as Gate>::Identity,
    ready: &'a ToolReady,
    slug: &'a str,
    job: &'a JobRow,
    op: Op,
    collection: &'a Collection,
    csv: bool,
    /// A selection job's action (kn-dev spec p8/26); `None` for a file job.
    action: Option<Action>,
}

impl Run<'_> {
    async fn call(
        &self,
        tx: &mut TenantTx<'_>,
        operation: ToolOperation,
    ) -> Result<core_api::records::ToolAnswer, ApiError> {
        self.call_if(tx, operation, None).await
    }

    async fn call_if(
        &self,
        tx: &mut TenantTx<'_>,
        operation: ToolOperation,
        if_match: Option<&str>,
    ) -> Result<core_api::records::ToolAnswer, ApiError> {
        let call = BulkCall {
            slug: self.slug,
            collection: self.collection.name(),
            operation,
            job: self.job.id,
            if_match,
        };
        core_api::records::bulk_call(self.records, self.identity, self.ready, tx, &call).await
    }

    /// The match's id (C7): `Ok(None)` no match; `Err` the row's failure code or a busy batch.
    async fn find(
        &self,
        tx: &mut TenantTx<'_>,
        field: &str,
        value: &Value,
    ) -> Result<Option<String>, Result<Value, ApiError>> {
        let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
        if field == "id" {
            return Ok(Some(text));
        }
        let params = vec![
            (format!("filter[{field}][eq]"), text),
            ("page[size]".to_owned(), "2".to_owned()),
            ("fields[".to_owned() + self.collection.name() + "]", field.to_owned()),
        ];
        let answer = match self.call(tx, ToolOperation::List(params)).await {
            Ok(answer) => answer,
            Err(e) if busy(&e) => return Err(Err(e)),
            Err(e) => return Err(Ok(failure(&e.errors()))),
        };
        let found = answer
            .document
            .as_ref()
            .and_then(|d| d.get("data"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        match found.as_slice() {
            [] => Ok(None),
            [one] => Ok(one.get("id").and_then(Value::as_str).map(str::to_owned)),
            _ => Err(Ok(code("MATCH_AMBIGUOUS"))),
        }
    }

    /// One selection row (kn-dev spec p8/26 R16–R19): the record `cells.id` named, written or
    /// launched as the owner through the record entry; a failed row keeps its record's id (R11).
    async fn selection_row(
        &self,
        tx: &mut TenantTx<'_>,
        row: i32,
        cells: &Map<String, Value>,
        action: &Action,
    ) -> RowOutcome {
        let id = cells.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        let record_id = stored_id(&id);
        let failed = |errors: Value| {
            RowOutcome::Done(
                RowResult {
                    row,
                    action: None,
                    record_id,
                    run_id: None,
                    errors,
                },
                Vec::new(),
            )
        };
        if id.is_empty() {
            return failed(code("MATCH_EMPTY"));
        }
        match action {
            Action::Update(set) => {
                let body = document(self.collection, set, Some(&id), None, false);
                let version = cells.get("version").and_then(Value::as_str);
                match self
                    .call_if(tx, ToolOperation::Update(id.clone(), bytes(&body)), version)
                    .await
                {
                    Ok(answer) => RowOutcome::Done(
                        RowResult {
                            row,
                            action: Some("updated"),
                            record_id,
                            run_id: None,
                            errors: json!([]),
                        },
                        answer.pending,
                    ),
                    Err(e) if busy(&e) => RowOutcome::Busy(e.code().to_owned()),
                    Err(e) => failed(failure(&e.errors())),
                }
            }
            Action::Flow(flow) => {
                // The record as the owner reads it, and whether they may edit it: what the member
                // launch route hands the launch (kn-dev spec p8/19 R10, R11).
                let record = match self.call(tx, ToolOperation::Get(id.clone())).await {
                    Ok(answer) => answer
                        .document
                        .as_ref()
                        .and_then(|d| d.get("data"))
                        .map_or(Value::Null, core_api::records::tool_resource),
                    Err(e) if busy(&e) => return RowOutcome::Busy(e.code().to_owned()),
                    Err(_) => Value::Null,
                };
                let editable = if record.is_null() {
                    None
                } else {
                    match crate::flow_runs::record_editable(self.records, self.identity, self.collection.name(), &id)
                        .await
                    {
                        Ok(editable) => Some(editable),
                        Err(e) if busy(&e) => return RowOutcome::Busy(e.code().to_owned()),
                        Err(e) => return failed(failure(&e.errors())),
                    }
                };
                let values = crate::flow_runs::launch_values(record, &id, editable);
                let launching = self.records.with_input_only(Arc::new(values));
                // The frozen flow id as a launch body names it: the wire id of a `flows` row.
                let flow =
                    Uuid::try_parse(flow).map_or_else(|_| flow.clone(), |uuid| self.records.wire_id("flows", uuid));
                let body = json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
                "relationships": {
                    "flow": {"data": {"type": "flows", "id": flow}},
                    "record": {"data": {"type": self.collection.name(), "id": id}},
                }}});
                let call = core_api::records::ComposedCall {
                    slug: self.slug,
                    collection: core_flow_runs::FLOW_RUNS,
                    id: None,
                    body: bytes(&body),
                    request: self.job.id,
                };
                match core_api::records::composed_call(&launching, self.identity, self.ready, tx, &call).await {
                    Ok(answer) => {
                        let run = answer
                            .document
                            .as_ref()
                            .and_then(|d| d.pointer("/data/id"))
                            .and_then(Value::as_str)
                            .and_then(stored_id);
                        if let Some(run) = run
                            && store::mark_run(tx, self.job.id, run).await.is_err()
                        {
                            return RowOutcome::Busy("DATABASE_BUSY".to_owned());
                        }
                        RowOutcome::Done(
                            RowResult {
                                row,
                                action: Some("launched"),
                                record_id,
                                run_id: run,
                                errors: json!([]),
                            },
                            answer.pending,
                        )
                    }
                    Err(e) if busy(&e) => RowOutcome::Busy(e.code().to_owned()),
                    Err(e) => failed(failure(&e.errors())),
                }
            }
        }
    }

    /// One row's write, as C23 says; the caller holds its savepoint.
    async fn row(&self, tx: &mut TenantTx<'_>, row: i32, cells: &Map<String, Value>) -> RowOutcome {
        if let Some(action) = &self.action {
            return self.selection_row(tx, row, cells, action).await;
        }
        let failed = |errors: Value| {
            RowOutcome::Done(
                RowResult {
                    row,
                    action: None,
                    record_id: None,
                    run_id: None,
                    errors,
                },
                Vec::new(),
            )
        };
        let match_field = self.job.match_field.as_deref().unwrap_or("id");
        let matched = cells.get(match_field);
        let (operation, action) = match self.op {
            Op::Insert => (
                ToolOperation::Create(bytes(&document(self.collection, cells, None, None, self.csv))),
                "created",
            ),
            Op::Update | Op::Delete | Op::Upsert if is_empty(matched) => {
                if self.op == Op::Upsert && match_field == "id" {
                    (
                        ToolOperation::Create(bytes(&document(self.collection, cells, None, None, self.csv))),
                        "created",
                    )
                } else {
                    return failed(code("MATCH_EMPTY"));
                }
            }
            _ => {
                let value = matched.cloned().unwrap_or(Value::Null);
                let found = match self.find(tx, match_field, &value).await {
                    Ok(found) => found,
                    Err(Ok(errors)) => return failed(errors),
                    Err(Err(e)) => return RowOutcome::Busy(e.code().to_owned()),
                };
                match (self.op, found) {
                    (Op::Delete, Some(id)) => (ToolOperation::Delete(id), "deleted"),
                    (Op::Update | Op::Upsert, Some(id)) => {
                        let body = document(self.collection, cells, Some(&id), Some(match_field), self.csv);
                        (ToolOperation::Update(id, bytes(&body)), "updated")
                    }
                    (Op::Upsert, None) => (
                        ToolOperation::Create(bytes(&document(self.collection, cells, None, None, self.csv))),
                        "created",
                    ),
                    (Op::Update | Op::Delete, None) => return failed(code("NOT_FOUND")),
                    // An insert never matches (C7: the match field is for the other operations).
                    (Op::Insert, _) => return failed(code("NOT_FOUND")),
                }
            }
        };
        let target = match &operation {
            ToolOperation::Update(id, _) | ToolOperation::Delete(id) => Some(id.clone()),
            _ => None,
        };
        match self.call(tx, operation).await {
            Ok(answer) => {
                let id = answer
                    .document
                    .as_ref()
                    .and_then(|d| d.pointer("/data/id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or(target);
                let result = RowResult {
                    row,
                    action: Some(action),
                    record_id: id.and_then(|id| kn_wire_id::decode(&id).ok().map(|(_, uuid)| uuid)),
                    run_id: None,
                    errors: json!([]),
                };
                RowOutcome::Done(result, answer.pending)
            }
            Err(e) if busy(&e) => RowOutcome::Busy(e.code().to_owned()),
            Err(e) => failed(failure(&e.errors())),
        }
    }
}

fn bytes(document: &Value) -> axum::body::Bytes {
    axum::body::Bytes::from(serde_json::to_vec(document).unwrap_or_default())
}

impl BatchHandler {
    /// Ends the job `FAILED` with `code` in `tx` and completes the queue job.
    async fn fail(
        &self,
        mut tx: TenantTx<'_>,
        job: &Job,
        row: &JobRow,
        code: &'static str,
    ) -> Result<Outcome, BoxError> {
        let pending = progress::write(&self.records, &mut tx, row, 0, 0, &End::Failed(code)).await?;
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        Ok(Outcome::Done)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let db = self.records.db();
        let Some((job_id, cursor)) = payload(job) else {
            tracing::warn!(job = %job.id, "bulk batch: a job without its payload is dropped");
            let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        // The owner, read before the batch's transaction for its run identity.
        let owner = {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            store::owner_of(&mut tx, job_id).await?
        };
        let gate = self.records.gate();
        // Kn-dev spec p9/06 R31: the owner acts through the job's stored assignment, at its node
        // (the worker checked that context alive before this attempt); every read and write of
        // the batch is in that node's reach, so a row naming a record outside it is `NOT_FOUND`.
        let context = *job.context();
        let identity = owner.and_then(|owner| match context.assignment() {
            Some(assignment) => gate.bound_run_identity(
                job.tenant.id(),
                owner,
                None,
                kn_service::assertion::Binding {
                    node: context.node(),
                    assignment,
                },
            ),
            None => gate.run_identity(job.tenant.id(), owner, None),
        });
        let ready = match &identity {
            Some(identity) => match core_api::records::tool_ready(&self.records, identity).await {
                Ok(ready) => Some(ready),
                Err(e) if busy(&e) => return Ok(Outcome::Retry(e.code().to_owned())),
                Err(_) => None,
            },
            None => None,
        };
        let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
        let Some(row) = store::lock_job(&mut tx, job_id).await? else {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        if super::hooks::is_final(Some(&row.status)) || row.rows_processed != cursor {
            // Final, or a stale queue job (C9).
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        }
        let (Some(identity), Some(ready)) = (identity, ready) else {
            return self.fail(tx, job, &row, "ACTOR_UNAVAILABLE").await;
        };
        // C2: the owner is still an ACTIVE user with API_ACCESS and the job's permission.
        let caller = match gate.caller(&identity, &mut tx).await {
            Ok(caller) => caller,
            Err(e) if busy(&e) => return Ok(Outcome::Retry(e.code().to_owned())),
            Err(_) => return self.fail(tx, job, &row, "ACTOR_UNAVAILABLE").await,
        };
        // Kn-dev spec p8/26 R9: a selection job's owner needs `RUN_BULK_ACTIONS`, a file job's
        // `BULK_RECORD_JOBS`.
        let needed = if row.action.is_some() {
            RUN_BULK_ACTIONS
        } else {
            BULK_RECORD_JOBS
        };
        let permitted = gate
            .permission_result(&caller, core_api::records::API_ACCESS)
            .unwrap_or(false)
            && gate.permission_result(&caller, needed).unwrap_or(false);
        if !permitted {
            return self.fail(tx, job, &row, "ACTOR_UNAVAILABLE").await;
        }
        // C2: the creating PAT or connected app is still live.
        if !store::credential_live(&mut tx, job_id).await? {
            return self.fail(tx, job, &row, "CREDENTIAL_REVOKED").await;
        }
        // C9: the collection is the one the job was made for.
        let engine = self.records.engine();
        let collection = match engine.resolve(&mut tx, &row.collection, Fresh::Registry).await {
            Ok(resolved) if resolved.collection.id == Some(row.collection_ref_id) => resolved.collection.clone(),
            Ok(_) | Err(core_query::EngineError::CollectionNotFound(_)) => {
                return self.fail(tx, job, &row, "COLLECTION_GONE").await;
            }
            Err(e) => return Err(Box::new(e)),
        };
        let limits = BulkSettings::of(self.records.settings(), job.tenant.id()).await;
        let slug = identity.slug().to_owned();
        let selection = row.action_config.as_ref().and_then(Action::of);
        if row.action.is_some() && selection.is_none() {
            return self.fail(tx, job, &row, "ACTION_UNAVAILABLE").await;
        }
        let op = if selection.is_some() {
            Op::Update
        } else {
            Op::parse(&row.operation).ok_or("a bulk job with an unknown operation")?
        };
        let csv = sqlx::query_scalar::<_, String>("SELECT format FROM bulk_job WHERE tenant_id = $1 AND id = $2")
            .bind(job.tenant.id().as_uuid())
            .bind(job_id)
            .fetch_one(tx.conn())
            .await?
            == "csv";
        let run = Run {
            records: &self.records,
            identity: &identity,
            ready: &ready,
            slug: &slug,
            job: &row,
            op,
            collection: &collection,
            csv,
            action: selection,
        };
        let owner = ResultOwner {
            job: row.id,
            collection_ref: row.collection_ref_id,
            owner: row.created_by.ok_or("a bulk job without its owner")?,
        };
        let started = Instant::now();
        let rows = store::rows_after(&mut tx, row.id, cursor, i64::try_from(limits.batch_size).unwrap_or(200)).await?;
        let (mut succeeded, mut failed, mut pending) = (0, 0, Vec::new());
        for (number, cells) in rows {
            if started.elapsed() >= limits.batch_max {
                break;
            }
            let cells = cells.as_object().cloned().unwrap_or_default();
            let savepoint = tx.savepoint().await?;
            match run.row(&mut tx, number, &cells).await {
                RowOutcome::Busy(code) => return Ok(Outcome::Retry(code)),
                RowOutcome::Done(result, events) => {
                    if result.action.is_some() && !row.dry_run {
                        tx.release_savepoint(savepoint).await?;
                        pending.extend(events);
                        succeeded += 1;
                    } else {
                        // A failed row, or every row of a dry run (C21): nothing of it stays.
                        tx.rollback_to_savepoint(savepoint).await?;
                        if result.action.is_some() {
                            succeeded += 1;
                        } else {
                            failed += 1;
                        }
                    }
                    store::insert_result(&mut tx, owner, &result).await?;
                }
            }
        }
        let processed = row.rows_processed + succeeded + failed;
        let end = if processed >= row.rows_total {
            End::Completed
        } else {
            End::Running
        };
        pending.extend(progress::write(&self.records, &mut tx, &row, succeeded, failed, &end).await?);
        if end == End::Running {
            let delay = super::pace::next_delay(
                u64::try_from(succeeded + failed).unwrap_or(0),
                started.elapsed(),
                limits.rows_per_second,
            );
            self.queue
                .enqueue(
                    &mut tx,
                    &context,
                    NewJob::new(BATCH_KIND, json!({"jobId": row.id, "cursor": processed}))
                        .after(delay)
                        .with_policy(limits.policy()),
                )
                .await?;
        }
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        if end == End::Running {
            self.queue.wake();
        }
        Ok(Outcome::Done)
    }
}

impl Handler for BatchHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            // C11: the batch's own timeout. Dropping the attempt drops its `TenantTx`, which rolls
            // the whole batch back; the retry starts again at the same cursor (C9).
            let limit = job
                .policy
                .timeout
                .saturating_sub(super::BATCH_TIMEOUT_GRACE)
                .max(std::time::Duration::from_secs(1));
            match tokio::time::timeout(limit, self.attempt(job)).await {
                Err(_) => {
                    tracing::info!(job = %job.id, "bulk batch: past its timeout, rolled back");
                    Outcome::Retry(BATCH_TIMED_OUT.to_owned())
                }
                Ok(Ok(outcome)) => outcome,
                Ok(Err(error)) => {
                    tracing::warn!(job = %job.id, error = %error, "bulk batch: an attempt failed inside core");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    /// C11: the job ends `TIMEOUT`, `EXHAUSTED` or `ABANDONED` in the queue's own transaction.
    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let code = match why {
                GiveUp::TimedOut => "TIMEOUT",
                GiveUp::Exhausted(error) if error == BATCH_TIMED_OUT => "TIMEOUT",
                GiveUp::Exhausted(_) => "EXHAUSTED",
                GiveUp::Abandoned => "ABANDONED",
                GiveUp::ContextEnded(_) => "ORG_CONTEXT_ENDED",
            };
            let Some((job_id, _)) = payload(job) else { return Ok(()) };
            let invalid = |e: &dyn std::fmt::Display| kn_jobs::JobError::Invalid(format!("bulk give-up: {e}"));
            let Some(row) = store::lock_job(tx, job_id).await.map_err(|e| invalid(&e))? else {
                return Ok(());
            };
            if super::hooks::is_final(Some(&row.status)) {
                return Ok(());
            }
            let pending = progress::write(&self.records, tx, &row, 0, 0, &End::Failed(code))
                .await
                .map_err(|e| invalid(&e))?;
            // The queue commits `tx`; the relay picks the events up from the outbox table.
            drop(pending);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_keep_codes_and_pointers_only() {
        let errors = vec![
            json!({"code": "required", "detail": "secret value x", "source": {"pointer": "/data/attributes/email"}}),
            json!({"code": "reference", "source": {"pointer": "/data/relationships/account"}}),
            json!({"code": "ruleFailed", "source": {"pointer": "/data"}, "meta": {"rule": "r1"}}),
            json!({"code": "FORBIDDEN"}),
        ];
        assert_eq!(
            failure(&errors),
            json!([
                {"code": "required", "pointer": "/email"},
                {"code": "reference", "pointer": "/account"},
                {"code": "ruleFailed", "pointer": "/data", "rule": "r1"},
                {"code": "FORBIDDEN", "pointer": null},
            ])
        );
    }

    #[test]
    fn empty_cells() {
        assert!(is_empty(None));
        assert!(is_empty(Some(&Value::Null)));
        assert!(is_empty(Some(&json!(""))));
        assert!(!is_empty(Some(&json!(0))));
    }
}
