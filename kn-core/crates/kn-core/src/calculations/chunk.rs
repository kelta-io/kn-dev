//! The queue kind `core.calculation.chunk` (kn-dev spec p10/06 R17-R19, R22, R24, R31): one chunk of
//! a run's subjects. The function runs outside any transaction on the stored input documents; the
//! results are checked against R10 and hashed; each subject's outputs, its subject row and the run's
//! counters commit together in sub-batches (a subject's row going `PENDING` to `SUCCEEDED` is the
//! exactly-once key, R19), the run's row read under its lock first so a cancel or a spent failure
//! policy wins.

use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use core_api::error::ApiError;
use core_api::records::{CalculationCall, ToolOperation};
use core_calculations::hash;
use core_calculations::policy::{Failure, Verdict as Policy};
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, NewJob, Outcome};
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::acting::{self, Acting, Unavailable, busy};
use super::store::{self, Kind, Pending, Run};
use super::{CALCULATION_RUNS, CHUNK_KIND, CalcSettings, Calculations, Engine, Verdict, codes};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The chunk handler.
pub(crate) struct ChunkHandler {
    state: Calculations,
}

impl ChunkHandler {
    /// The handler over the engine's state.
    pub(crate) fn new(state: Calculations) -> Arc<Self> {
        Arc::new(Self { state })
    }
}

fn payload(job: &Job) -> Option<(Uuid, i64, i64)> {
    Some((
        job.payload.get("run")?.as_str()?.parse().ok()?,
        job.payload.get("chunk")?.as_i64()?,
        job.payload.get("generation").and_then(Value::as_i64).unwrap_or(0),
    ))
}

/// One declared output of a kind (R10).
struct Output<'a> {
    key: &'a str,
    collection: &'a str,
    run_field: &'a str,
    subject_field: &'a str,
    line_field: Option<&'a str>,
    trace_field: Option<&'a str>,
    events: bool,
}

fn outputs(kind: &Kind) -> Vec<Output<'_>> {
    kind.outputs
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|o| {
            Some(Output {
                key: o.get("key")?.as_str()?,
                collection: o.get("collection")?.as_str()?,
                run_field: o.get("runField")?.as_str()?,
                subject_field: o.get("subjectField")?.as_str()?,
                line_field: o.get("lineField").and_then(Value::as_str),
                trace_field: o.get("traceField").and_then(Value::as_str),
                events: store::output_events(o),
            })
        })
        .collect()
}

/// A subject's rows to write: `(output index, row values)`.
type Rows = Vec<(usize, Map<String, Value>)>;

/// R10, R12, R32: the result document checked. `Err` is the subject's failure cause.
fn check(result: &Value, declared: &[Output<'_>], limits: &CalcSettings) -> Result<Rows, &'static str> {
    let text = serde_json::to_vec(result).map_err(|_| "the result is not JSON")?;
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > limits.max_output_bytes {
        return Err("the result is over calc.max-output-bytes");
    }
    if hash::floats(result).is_some() {
        return Err("the result holds a float");
    }
    let object = result.as_object().ok_or("the result is not an object")?;
    let by_key = object
        .get("outputs")
        .and_then(Value::as_object)
        .ok_or("the result has no outputs object")?;
    let trace = object.get("trace");
    if let Some(trace) = trace {
        let size = serde_json::to_vec(trace).map(|t| t.len()).unwrap_or(usize::MAX);
        if u64::try_from(size).unwrap_or(u64::MAX) > limits.max_trace_bytes {
            return Err("the trace is over calc.max-trace-bytes");
        }
    }
    let mut rows = Rows::new();
    for (key, list) in by_key {
        let index = declared
            .iter()
            .position(|o| o.key == key)
            .ok_or("the result names an output the kind does not declare")?;
        let list = list.as_array().ok_or("an output is not a list")?;
        for row in list {
            let mut row = row.as_object().cloned().ok_or("an output row is not an object")?;
            let output = &declared[index];
            for reserved in [Some(output.run_field), Some(output.subject_field), output.line_field]
                .into_iter()
                .flatten()
            {
                if row.contains_key(reserved) {
                    return Err("a row sets a field the engine sets");
                }
            }
            if let (Some(field), Some(trace)) = (output.trace_field, trace) {
                row.insert(field.to_owned(), trace.clone());
            }
            rows.push((index, row));
        }
    }
    Ok(rows)
}

/// A subject's computed outcome.
struct Computed {
    pending: Pending,
    duration_ms: i32,
    result: Result<(String, Rows), (String, String)>,
}

/// Ordinals start at 1, so the first subject is ordinal 0 of the hash and any percent above 0 takes it.
fn sampled(ordinal: i32, percent: u64) -> bool {
    u64::from(u32::try_from(ordinal.saturating_sub(1)).unwrap_or(0)).wrapping_mul(2_654_435_761) % 100 < percent
}

enum Flush {
    Written,
    /// The run is no longer `CALCULATING`: nothing was written.
    Discarded,
    /// The failure policy ended the run.
    Failed,
    Retry(String),
}

impl ChunkHandler {
    async fn end(&self, job: &Job, run: Uuid, code: &str) -> Result<Outcome, BoxError> {
        let mut tx = self.state.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        let mut pending = Vec::new();
        if let Some(row) = store::lock_run(&mut tx, run).await?
            && row.status == "CALCULATING"
            && payload(job).is_some_and(|(_, _, generation)| generation == row.chunk_generation)
        {
            store::end_run(&mut tx, run, "FAILED", code).await?;
            super::audit::engine_stage(&self.state, &mut tx, &row, "FAILED").await?;
            pending.push(
                super::audit::failed(&self.state, &mut tx, &row, code)
                    .await
                    .map_err(|e| e.code().to_owned())?,
            );
        }
        job.complete(&mut tx).await?;
        self.state.emitter.outbox().commit(tx, pending).await?;
        Ok(Outcome::Done)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let records = &self.state.records;
        let db = records.db();
        let Some((run_id, chunk, generation)) = payload(job) else {
            let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        let limits = CalcSettings::of(records.settings(), job.tenant.id()).await;
        // (1) The run, the kind and the chunk's pending subjects with their stored inputs.
        let (run, kind, pending) = {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            let Some(run) = store::get_run(&mut tx, run_id).await? else {
                drop(tx);
                return self.finish(job).await;
            };
            if run.status != "CALCULATING" || run.chunk_generation != generation {
                drop(tx);
                return self.finish(job).await;
            }
            let Some(kind) = store::kind(&mut tx, &run.kind).await? else {
                drop(tx);
                return self.end(job, run_id, codes::KIND_GONE).await;
            };
            let size = i32::try_from(limits.chunk_size).unwrap_or(i32::MAX);
            let from = i32::try_from(chunk)
                .unwrap_or(i32::MAX)
                .saturating_mul(size)
                .saturating_add(1);
            let to = from.saturating_add(size - 1);
            let pending = store::pending(&mut tx, run_id, from, to).await?;
            (run, kind, pending)
        };
        let acting = match acting::acting(records, job, run.owner_id).await {
            Ok(acting) => acting,
            Err(Unavailable::Busy(code)) => return Ok(Outcome::Retry(code)),
            Err(Unavailable::Gone) => return self.end(job, run_id, codes::OWNER_NOT_PERMITTED).await,
        };
        {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            match acting::permitted(records, &acting.identity, &mut tx, &kind.permission).await {
                Ok(true) => {}
                Ok(false) | Err(Unavailable::Gone) => {
                    drop(tx);
                    return self.end(job, run_id, codes::OWNER_NOT_PERMITTED).await;
                }
                Err(Unavailable::Busy(code)) => return Ok(Outcome::Retry(code)),
            }
        }
        let recorded = run.engine.as_ref();
        let Some(engine) = self.state.engines.engine(job.tenant.id(), &kind.engine, recorded).await else {
            return self.end(job, run_id, codes::ENGINE_UNAVAILABLE).await;
        };
        // (2)-(3) The function outside any transaction, then R10's checks and the hash.
        let declared = outputs(&kind);
        let action = kind.engine.get("type").and_then(Value::as_str) == Some("action");
        let mut computed = Vec::with_capacity(pending.len());
        for subject in pending {
            computed.push(self.compute(&*engine, subject, &declared, &limits, action).await);
        }
        // (4) Sub-batches of at most `calc.max-rows-per-commit` result rows.
        let cap = usize::try_from(limits.max_rows_per_commit).unwrap_or(2000);
        let mut batches: Vec<Vec<Computed>> = vec![Vec::new()];
        let mut rows = 0usize;
        for item in computed {
            let size = item.result.as_ref().map_or(0, |(_, r)| r.len());
            if rows + size > cap && !batches.last().is_some_and(Vec::is_empty) {
                batches.push(Vec::new());
                rows = 0;
            }
            rows += size;
            if let Some(last) = batches.last_mut() {
                last.push(item);
            }
        }
        let count = batches.len();
        let digest = engine.digest();
        for (index, batch) in batches.iter().enumerate() {
            match self
                .flush(
                    job,
                    &run,
                    &kind,
                    &acting,
                    &declared,
                    &digest,
                    batch,
                    index + 1 == count,
                    chunk,
                    &limits,
                )
                .await?
            {
                Flush::Written => {}
                Flush::Discarded | Flush::Failed => return Ok(Outcome::Done),
                Flush::Retry(code) => return Ok(Outcome::Retry(code)),
            }
        }
        Ok(Outcome::Done)
    }

    /// Completes the job doing nothing else.
    async fn finish(&self, job: &Job) -> Result<Outcome, BoxError> {
        let mut tx = self.state.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(Outcome::Done)
    }

    async fn compute(
        &self,
        engine: &dyn Engine,
        pending: Pending,
        declared: &[Output<'_>],
        limits: &CalcSettings,
        action: bool,
    ) -> Computed {
        let text = pending.document.to_string();
        let started = Instant::now();
        let verdict = engine.calculate(&text, limits.subject_timeout).await;
        let duration_ms = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
        let result = match verdict {
            Verdict::Refused { code, cause } => Err((code, cause)),
            Verdict::Failed(cause) => Err((codes::FUNCTION_FAILED.to_owned(), cause)),
            Verdict::Ok(value) => match check(&value, declared, limits) {
                Err(cause) => Err((codes::OUTPUT_INVALID.to_owned(), cause.to_owned())),
                Ok(rows) => {
                    let first = hash::of(&value);
                    // R31: a sampled second call must agree.
                    if action && sampled(pending.ordinal, limits.sample_percent) {
                        match engine.calculate(&text, limits.subject_timeout).await {
                            Verdict::Ok(again) if hash::of(&again) == first => Ok((first, rows)),
                            _ => Err((
                                codes::NON_DETERMINISTIC.to_owned(),
                                "a second call gave another result".to_owned(),
                            )),
                        }
                    } else {
                        Ok((first, rows))
                    }
                }
            },
        };
        Computed {
            pending,
            duration_ms,
            result,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn flush(
        &self,
        job: &Job,
        run: &Run,
        kind: &Kind,
        acting: &Acting,
        declared: &[Output<'_>],
        digest: &str,
        batch: &[Computed],
        last: bool,
        chunk: i64,
        limits: &CalcSettings,
    ) -> Result<Flush, BoxError> {
        let records = &self.state.records;
        let mut tx = records.db().begin_tenant(&job.tenant, job.binding()).await?;
        // The run's row under its lock: a cancel or a spent policy wins (R18, R21).
        let Some(locked) = store::lock_run(&mut tx, run.id).await? else {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Flush::Discarded);
        };
        if locked.status != "CALCULATING" || locked.chunk_generation != run.chunk_generation {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Flush::Discarded);
        }
        let mut pending: Vec<PendingReceipt> = Vec::new();
        let (mut succeeded, mut failed, mut written) = (0i32, 0i32, 0i32);
        let verify = run.mode == "VERIFY";
        let stored = match run.verifies_id.filter(|_| verify) {
            Some(verified) => {
                let ids: Vec<Uuid> = batch.iter().map(|i| i.pending.subject).collect();
                store::result_hashes(&mut tx, verified, &ids).await?
            }
            None => std::collections::HashMap::new(),
        };
        let (mut matched, mut differ, mut missing) = (0i32, 0i32, 0i32);
        let listed = u64::try_from(locked.subjects_differ).unwrap_or(0);
        for item in batch {
            let ordinal = item.pending.ordinal;
            let savepoint = tx.savepoint().await?;
            if verify {
                // R30: compare, write nothing.
                let (status, hash, error) = match &item.result {
                    Ok((result_hash, _)) if stored.get(&item.pending.subject) == Some(result_hash) => {
                        matched += 1;
                        ("SUCCEEDED", Some(result_hash.as_str()), None)
                    }
                    Ok((result_hash, _)) => {
                        differ += 1;
                        if listed + u64::try_from(differ).unwrap_or(0) <= limits.max_differences {
                            (
                                "FAILED",
                                Some(result_hash.as_str()),
                                Some((codes::HASH_DIFFERS, "the recomputed result differs from the stored one")),
                            )
                        } else {
                            ("SUCCEEDED", Some(result_hash.as_str()), None)
                        }
                    }
                    Err((code, cause)) => {
                        missing += 1;
                        ("FAILED", None, Some((code.as_str(), cause.as_str())))
                    }
                };
                tx.release_savepoint(savepoint).await?;
                store::settle_subject(&mut tx, run.id, ordinal, status, hash, digest, error, item.duration_ms).await?;
                continue;
            }
            match &item.result {
                Ok((result_hash, rows)) => {
                    let settled = store::settle_subject(
                        &mut tx,
                        run.id,
                        ordinal,
                        "SUCCEEDED",
                        Some(result_hash),
                        digest,
                        None,
                        item.duration_ms,
                    )
                    .await?;
                    if !settled {
                        // R19: an earlier run of this chunk wrote it.
                        tx.rollback_to_savepoint(savepoint).await?;
                        continue;
                    }
                    match self
                        .write(&mut tx, acting, run, kind, declared, item.pending.subject, rows)
                        .await
                    {
                        Ok(receipts) => {
                            tx.release_savepoint(savepoint).await?;
                            pending.extend(receipts);
                            succeeded += 1;
                            written += i32::try_from(rows.len()).unwrap_or(0);
                        }
                        Err(e) if busy(&e) => return Ok(Flush::Retry(e.code().to_owned())),
                        Err(e) => {
                            tx.rollback_to_savepoint(savepoint).await?;
                            let settled = store::settle_subject(
                                &mut tx,
                                run.id,
                                ordinal,
                                "FAILED",
                                None,
                                digest,
                                Some((codes::OUTPUT_INVALID, e.code())),
                                item.duration_ms,
                            )
                            .await?;
                            failed += i32::from(settled);
                        }
                    }
                }
                Err((code, cause)) => {
                    tx.release_savepoint(savepoint).await?;
                    let settled = store::settle_subject(
                        &mut tx,
                        run.id,
                        ordinal,
                        "FAILED",
                        None,
                        digest,
                        Some((code, cause)),
                        item.duration_ms,
                    )
                    .await?;
                    failed += i32::from(settled);
                }
            }
        }
        if verify {
            store::bump_verify(&mut tx, run.id, matched, differ, missing).await?;
        }
        let total_failed = store::bump(&mut tx, run.id, succeeded, failed, written).await?;
        // R24: the policy.
        let policy = Failure::parse(&locked.failure_policy).unwrap_or(Failure::Stop);
        if let Policy::Fail(code) = policy.after(u64::try_from(total_failed).unwrap_or(u64::MAX)) {
            store::end_run(&mut tx, run.id, "FAILED", code).await?;
            super::audit::engine_stage(&self.state, &mut tx, &locked, "FAILED").await?;
            let after = store::get_run(&mut tx, run.id).await?.unwrap_or_else(|| locked.clone());
            pending.push(
                super::audit::failed(&self.state, &mut tx, &after, code)
                    .await
                    .map_err(|e| e.code().to_owned())?,
            );
            job.complete(&mut tx).await?;
            self.state.emitter.outbox().commit(tx, pending).await?;
            return Ok(Flush::Failed);
        }
        if last {
            let finished = store::chunk_done(&mut tx, run.id).await?;
            if finished {
                super::audit::engine_stage(&self.state, &mut tx, &locked, "CALCULATED").await?;
            }
            if verify && finished {
                let after = store::get_run(&mut tx, run.id).await?.unwrap_or_else(|| locked.clone());
                let actor = super::audit::owner(&tx, &after);
                let bad = after.subjects_differ + after.subjects_missing > 0;
                if bad {
                    store::end_run(&mut tx, run.id, "FAILED", codes::NON_DETERMINISTIC).await?;
                    super::audit::engine_stage(&self.state, &mut tx, &after, "FAILED").await?;
                }
                pending.push(
                    super::audit::record(
                        &self.state,
                        &mut tx,
                        &actor,
                        &run.id.to_string(),
                        None,
                        "calculation-run.verified",
                        &after,
                        &json!({
                            "kind": after.kind, "key": after.key, "version": after.version,
                            "matched": after.subjects_matched, "differ": after.subjects_differ,
                            "missing": after.subjects_missing,
                        }),
                    )
                    .await
                    .map_err(|e| e.code().to_owned())?,
                );
            }
            let next = chunk + i64::try_from(limits.max_parallel_chunks).unwrap_or(4);
            if !finished && next < i64::from(run.chunks_total) {
                self.state
                    .queue
                    .enqueue(
                        &mut tx,
                        job.context(),
                        NewJob::new(
                            CHUNK_KIND,
                            json!({"run": run.id, "chunk": next, "generation": run.chunk_generation}),
                        )
                        .with_policy(limits.chunk_policy()),
                    )
                    .await?;
            }
            job.complete(&mut tx).await?;
        }
        self.state.emitter.outbox().commit(tx, pending).await?;
        Ok(Flush::Written)
    }

    /// R10, R18: one subject's rows as the owner, `CALCULATION` in history.
    #[allow(clippy::too_many_arguments)]
    async fn write(
        &self,
        tx: &mut TenantTx<'_>,
        acting: &Acting,
        run: &Run,
        kind: &Kind,
        declared: &[Output<'_>],
        subject: Uuid,
        rows: &Rows,
    ) -> Result<Vec<PendingReceipt>, ApiError> {
        let records = &self.state.records;
        let run_id = records.wire_id(CALCULATION_RUNS, run.id);
        let subject_collection = &kind.subject_collection;
        let resolved = records
            .engine()
            .resolve(tx, subject_collection, core_query::Fresh::Registry)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let subject_id = resolved
            .collection
            .prefixes
            .wire(subject_collection, &subject.to_string());
        let mut receipts = Vec::new();
        let mut touched = Vec::with_capacity(rows.len());
        let session = core_metadata::extensions::WriteSession::new();
        let mut lines = vec![0u64; declared.len()];
        for (index, row) in rows {
            let output = &declared[*index];
            lines[*index] += 1;
            let mut attributes = row.clone();
            if let Some(line) = output.line_field {
                attributes.insert(line.to_owned(), json!(lines[*index]));
            }
            let mut relationships = Map::new();
            relationships.insert(
                output.run_field.to_owned(),
                json!({"data": {"type": CALCULATION_RUNS, "id": run_id}}),
            );
            relationships.insert(
                output.subject_field.to_owned(),
                json!({"data": {"type": subject_collection, "id": subject_id}}),
            );
            let document = json!({"data": {
                "type": output.collection,
                "attributes": attributes,
                "relationships": relationships,
            }});
            let call = CalculationCall {
                slug: &acting.slug,
                collection: output.collection,
                operation: ToolOperation::Create(Bytes::from(document.to_string())),
                run: run.id,
                events: output.events,
                subject_session: Some(&session),
            };
            let answer =
                core_api::records::calculation_call(&self.state.records, &acting.identity, &acting.ready, tx, &call)
                    .await?;
            receipts.extend(answer.pending);
            let mut row = answer
                .touched
                .ok_or_else(|| ApiError::internal(&"missing calculation output row"))?;
            row.operation = touched.len();
            touched.push(row);
        }
        core_api::records::run_group_checks(records, tx, &touched)
            .await
            .map_err(|refusal| ApiError::from(*refusal.error))?;
        Ok(receipts)
    }
}

impl Handler for ChunkHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "calculation chunk: an attempt failed inside core");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let code = match why {
                GiveUp::TimedOut => "TIMEOUT",
                GiveUp::Exhausted(_) => "EXHAUSTED",
                GiveUp::Abandoned => "ABANDONED",
                GiveUp::ContextEnded(_) => "ORG_CONTEXT_ENDED",
            };
            let Some((run, _, generation)) = payload(job) else {
                return Ok(());
            };
            let invalid =
                |e: &dyn std::fmt::Display| kn_jobs::JobError::Invalid(format!("calculation chunk give-up: {e}"));
            if let Some(row) = store::lock_run(tx, run).await.map_err(|e| invalid(&e))?
                && row.status == "CALCULATING"
                && row.chunk_generation == generation
            {
                store::end_run(tx, run, "FAILED", code).await.map_err(|e| invalid(&e))?;
                super::audit::engine_stage(&self.state, tx, &row, "FAILED")
                    .await
                    .map_err(|e| invalid(&e))?;
                let _receipt = super::audit::failed(&self.state, tx, &row, code)
                    .await
                    .map_err(|e| invalid(&e.code()))?;
            }
            Ok(())
        })
    }
}
