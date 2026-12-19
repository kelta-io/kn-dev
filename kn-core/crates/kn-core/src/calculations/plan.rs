//! The queue kind `core.calculation.plan` (kn-dev spec p10/06 R11, R14, R16, R22, R26): one job per
//! run. It captures the configuration pin first, resolves the subjects as the owner, then stores
//! each subject's input document as the install principal in batches, each batch in its own transaction, before the first
//! result exists. A crash resumes: a stored pin is kept and planned subjects are not planned again.

use std::sync::Arc;

use core_api::error::ApiError;
use core_api::records::{CalculationCall, ToolOperation};
use core_calculations::hash;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, NewJob, Outcome};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::acting::{self, Acting, Unavailable, busy};
use super::store::{self, Kind, Planned, Run};
use super::{CHUNK_KIND, CalcSettings, Calculations, PLAN_KIND, codes};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The plan handler.
pub(crate) struct PlanHandler {
    state: Calculations,
}

impl PlanHandler {
    /// The handler over the engine's state.
    pub(crate) fn new(state: Calculations) -> Arc<Self> {
        Arc::new(Self { state })
    }
}

fn payload(job: &Job) -> Option<Uuid> {
    job.payload.get("run")?.as_str()?.parse().ok()
}

/// A JSON:API resource as the flat record a function reads: `id`, its attributes, and each
/// to-one relationship as the related id. A field a record lacks stays absent (R9).
pub(crate) fn flat(resource: &Value) -> Value {
    let mut out = Map::new();
    if let Some(attributes) = resource.get("attributes").and_then(Value::as_object) {
        for (name, value) in attributes {
            out.insert(name.clone(), value.clone());
        }
    }
    if let Some(relationships) = resource.get("relationships").and_then(Value::as_object) {
        for (name, relation) in relationships {
            if let Some(id) = relation.pointer("/data/id") {
                out.insert(name.clone(), id.clone());
            }
        }
    }
    if let Some(id) = resource.get("id") {
        out.insert("id".to_owned(), id.clone());
    }
    Value::Object(out)
}

/// A filter template over `{subject.<field>}`, `{params.<name>}` and `{asOf}` (R9).
pub(crate) fn fill(template: &str, subject: &Value, run: &Run) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &rest[start + 1..start + end];
        let value = match name.split_once('.') {
            Some(("subject", field)) => subject.get(field),
            Some(("params", field)) => run.params.get(field),
            _ if name == "asOf" => None,
            _ => None,
        };
        match (name, value) {
            ("asOf", _) => out.push_str(run.as_of.as_deref().unwrap_or_default()),
            (_, Some(Value::String(s))) => out.push_str(s),
            (_, Some(Value::Null) | None) => {}
            (_, Some(other)) => out.push_str(&other.to_string()),
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Filter members `{"status[eq]": "ACTIVE", "owner": "x"}` as list parameters (`eq` by default).
pub(crate) fn filter_params(filter: &Map<String, Value>, subject: &Value, run: &Run) -> Vec<(String, String)> {
    filter
        .iter()
        .map(|(key, value)| {
            let name = if key.contains('[') {
                format!("filter[{}", key.replacen('[', "][", 1))
            } else {
                format!("filter[{key}][eq]")
            };
            let text = match value {
                Value::String(s) => fill(s, subject, run),
                other => other.to_string(),
            };
            (name, text)
        })
        .collect()
}

/// The reads of a run through the record entry, at the run’s node.
pub(crate) struct Reader<'a> {
    pub(crate) state: &'a Calculations,
    pub(crate) acting: &'a Acting,
    pub(crate) run: Uuid,
}

impl Reader<'_> {
    /// One list page: its resources.
    pub(crate) async fn list(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &str,
        params: Vec<(String, String)>,
    ) -> Result<Vec<Value>, ApiError> {
        let call = CalculationCall {
            slug: &self.acting.slug,
            collection,
            operation: ToolOperation::List(params),
            run: self.run,
            events: true,
            subject_session: None,
        };
        let answer = core_api::records::calculation_call(
            &self.state.records,
            &self.acting.identity,
            &self.acting.ready,
            tx,
            &call,
        )
        .await?;
        Ok(answer
            .document
            .as_ref()
            .and_then(|d| d.get("data"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }
}

enum Planning {
    Done(Outcome),
    Fail(&'static str),
}

impl PlanHandler {
    /// Ends the run `FAILED` with `code` and completes the job.
    async fn fail(&self, job: &Job, run: Uuid, code: &str) -> Result<Outcome, BoxError> {
        let mut tx = self.state.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        if let Some(row) = store::lock_run(&mut tx, run).await?
            && matches!(row.status.as_str(), "QUEUED" | "PLANNING")
        {
            return self.fail_locked(job, tx, &row, code).await;
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(Outcome::Done)
    }

    async fn fail_locked(&self, job: &Job, mut tx: TenantTx<'_>, run: &Run, code: &str) -> Result<Outcome, BoxError> {
        store::end_run(&mut tx, run.id, "FAILED", code).await?;
        super::audit::engine_stage(&self.state, &mut tx, run, "FAILED").await?;
        let receipt = super::audit::failed(&self.state, &mut tx, run, code)
            .await
            .map_err(|e| e.code().to_owned())?;
        job.complete(&mut tx).await?;
        self.state.emitter.outbox().commit(tx, vec![receipt]).await?;
        Ok(Outcome::Done)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let records = &self.state.records;
        let db = records.db();
        let Some(run_id) = payload(job) else {
            let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        let limits = CalcSettings::of(records.settings(), job.tenant.id()).await;
        // 1. The run's row: only a run still to plan is planned.
        let (run, kind) = {
            // Admission is tenant-wide. Only the run at the queued job's verified node can
            // transition here. The planner reads subjects and writes inputs at that node.
            let mut tx = db
                .begin_tenant(&job.tenant, NodeBinding::root("kn-core:calculations/admission"))
                .await?;
            store::lock_admission(&mut tx).await?;
            let Some(run) = store::lock_run(&mut tx, run_id).await? else {
                job.complete(&mut tx).await?;
                tx.commit().await?;
                return Ok(Outcome::Done);
            };
            if run.org_node_id != job.context().node() || !matches!(run.status.as_str(), "QUEUED" | "PLANNING") {
                job.complete(&mut tx).await?;
                tx.commit().await?;
                return Ok(Outcome::Done);
            }
            if run.status == "QUEUED" {
                let seconds_left = store::queue_seconds_left(&mut tx, run.id, limits.queue_timeout_seconds).await?;
                if seconds_left <= 0 {
                    return self.fail_locked(job, tx, &run, codes::QUEUE_TIMEOUT).await;
                }
                if u64::try_from(store::active_runs(&mut tx, run.id).await?).unwrap_or(u64::MAX)
                    >= limits.max_active_runs
                {
                    // Leave a single plan job queued and wake no later than the queue deadline.
                    let delay = u64::try_from(seconds_left).unwrap_or(30).min(30);
                    self.state
                        .queue
                        .enqueue(
                            &mut tx,
                            job.context(),
                            NewJob::new(PLAN_KIND, json!({"run": run.id}))
                                .after(std::time::Duration::from_secs(delay))
                                .with_policy(limits.plan_policy()),
                        )
                        .await?;
                    job.complete(&mut tx).await?;
                    tx.commit().await?;
                    return Ok(Outcome::Done);
                }
            }
            let kind = store::kind(&mut tx, &run.kind).await?;
            if kind.is_some() {
                store::start_planning(&mut tx, run.id).await?;
                super::audit::engine_stage(&self.state, &mut tx, &run, "PLANNING").await?;
            }
            tx.commit().await?;
            match kind {
                Some(kind) => (run, kind),
                None => return self.fail(job, run_id, codes::KIND_GONE).await,
            }
        };
        match self.plan(job, &run, &kind, &limits).await? {
            Planning::Done(outcome) => Ok(outcome),
            Planning::Fail(code) => self.fail(job, run_id, code).await,
        }
    }

    async fn plan(&self, job: &Job, run: &Run, kind: &Kind, limits: &CalcSettings) -> Result<Planning, BoxError> {
        let records = &self.state.records;
        let db = records.db();
        // The engine, and its digest recorded on the run (R14).
        let verified = match run.verifies_id {
            Some(id) => {
                let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
                store::get_run(&mut tx, id).await?
            }
            None => None,
        };
        if run.mode == "VERIFY" && verified.is_none() {
            return Ok(Planning::Fail(codes::INPUTS_PURGED));
        }
        let recorded = verified.as_ref().unwrap_or(run).engine.as_ref();
        let Some(engine) = self.state.engines.engine(job.tenant.id(), &kind.engine, recorded).await else {
            return Ok(Planning::Fail(codes::ENGINE_UNAVAILABLE));
        };
        let acting = match acting::acting(records, job, run.owner_id).await {
            Ok(acting) => acting,
            Err(Unavailable::Busy(code)) => return Ok(Planning::Done(Outcome::Retry(code))),
            Err(Unavailable::Gone) => return Ok(Planning::Fail(codes::OWNER_NOT_PERMITTED)),
        };
        // R22: the owner still holds the permission.
        {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            match acting::permitted(records, &acting.identity, &mut tx, &kind.permission).await {
                Ok(true) => {}
                Ok(false) | Err(Unavailable::Gone) => return Ok(Planning::Fail(codes::OWNER_NOT_PERMITTED)),
                Err(Unavailable::Busy(code)) => return Ok(Planning::Done(Outcome::Retry(code))),
            }
        }
        let mut engine_doc = recorded
            .and_then(Value::as_object)
            .or_else(|| kind.engine.as_object())
            .cloned()
            .unwrap_or_default();
        engine_doc.remove("moduleVersionId");
        engine_doc.remove("moduleVersion");
        engine_doc.insert("digest".to_owned(), json!(engine.digest()));
        if let Some(id) = engine.module_version_id() {
            engine_doc.insert("moduleVersionId".to_owned(), json!(id));
        }
        if let Some(version) = engine.module_version() {
            engine_doc.insert("moduleVersion".to_owned(), json!(version));
        }
        if let Some(verified) = verified.filter(|_| run.mode == "VERIFY") {
            if let Some(id) = verified.snapshot_id {
                let snapshots = crate::data_snapshots::Snapshots::new(records.clone(), self.state.emitter.clone());
                match crate::data_snapshots::read::pin(&snapshots, &acting.identity, &job.tenant, id).await {
                    Ok(_) => {}
                    Err(error) if busy(&error) => return Ok(Planning::Done(Outcome::Retry(error.code().to_owned()))),
                    Err(_) => return Ok(Planning::Fail(codes::PIN_UNREADABLE)),
                }
            }
            // R30: the verified run's pin, engine digest and stored inputs; nothing is assembled.
            let copied = {
                let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
                store::set_engine_and_pin(&mut tx, run.id, &Value::Object(engine_doc), verified.snapshot_id).await?;
                let copied = store::copy_verified(&mut tx, run, verified.id).await?;
                tx.commit().await?;
                copied
            };
            if copied.0 == 0 && copied.1 == 0 {
                return Ok(Planning::Fail(codes::INPUTS_PURGED));
            }
            return self
                .start(job, run, usize::try_from(copied.0).unwrap_or(0), 0, limits)
                .await;
        }
        // R11: the configuration pin, before any input is read.
        let mut snapshot = run.snapshot_id;
        if let (Some(spec), None) = (&kind.pins, run.snapshot_id) {
            match self.pin(job, run, &acting, spec).await? {
                Ok(id) => snapshot = Some(id),
                Err(Planning::Fail(code)) => return Ok(Planning::Fail(code)),
                Err(done) => return Ok(done),
            }
        }
        {
            let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
            store::set_engine_and_pin(&mut tx, run.id, &Value::Object(engine_doc), snapshot).await?;
            tx.commit().await?;
        }
        let run = Run {
            snapshot_id: snapshot,
            ..run.clone()
        };
        // R7: the subjects, as the owner, in id order.
        let reader = Reader {
            state: &self.state,
            acting: &acting,
            run: run.id,
        };
        let (ids, skipped) = {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            match self.resolve(&reader, &mut tx, &run, kind, limits).await {
                Ok(found) => found,
                Err(e) if busy(&e) => return Ok(Planning::Done(Outcome::Retry(e.code().to_owned()))),
                Err(_) => return Ok(Planning::Fail(codes::OWNER_NOT_PERMITTED)),
            }
        };
        if u64::try_from(ids.len()).unwrap_or(u64::MAX) > limits.max_subjects {
            return Ok(Planning::Fail(codes::MAX_SUBJECTS));
        }
        // R9: only the owner selects subjects. The module's consented service principal
        // assembles the input documents, while the run's node stays bound by the transaction.
        // Core-owned kinds have no install and retain the owner's identity.
        let input_acting = match kind
            .engine
            .get("owner")
            .and_then(Value::as_str)
            .and_then(|owner| owner.strip_prefix("module:"))
        {
            Some(module) => {
                let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
                let install = core_modules::installs::store::by_module(&mut tx, module, false).await?;
                tx.commit().await?;
                let Some(install) = install.filter(|install| install.enabled) else {
                    return Ok(Planning::Fail(codes::ENGINE_UNAVAILABLE));
                };
                match acting::install_input_identity(records, job, install.principal_id).await {
                    Ok(acting) => Some(acting),
                    Err(Unavailable::Busy(code)) => return Ok(Planning::Done(Outcome::Retry(code))),
                    Err(Unavailable::Gone) => return Ok(Planning::Fail(codes::ENGINE_UNAVAILABLE)),
                }
            }
            None => None,
        };
        let input_reader = Reader {
            state: &self.state,
            acting: input_acting.as_ref().unwrap_or(&acting),
            run: run.id,
        };
        // R16: the stored inputs, a batch per transaction.
        let (planned, mut bytes, frozen) = {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            let (planned, bytes) = store::planned_so_far(&mut tx, run.id).await?;
            let frozen: std::collections::HashSet<_> =
                store::planned_subjects(&mut tx, run.id).await?.into_iter().collect();
            (planned, bytes, frozen)
        };
        let pinned = match run.snapshot_id {
            Some(id) => {
                let snapshots = crate::data_snapshots::Snapshots::new(records.clone(), self.state.emitter.clone());
                match crate::data_snapshots::read::pinned_document(&snapshots, acting.identity.clone(), &job.tenant, id)
                    .await
                {
                    Ok(document) => document,
                    Err(error) if busy(&error) => return Ok(Planning::Done(Outcome::Retry(error.code().to_owned()))),
                    Err(_) => return Ok(Planning::Fail(codes::PIN_UNREADABLE)),
                }
            }
            None => Value::Null,
        };
        let batch = usize::try_from(limits.plan_batch_size).unwrap_or(2000);
        let mut next = i32::try_from(planned).unwrap_or(i32::MAX);
        let remaining: Vec<_> = ids.iter().filter(|id| !frozen.contains(id)).collect();
        for chunk in remaining.chunks(batch) {
            let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
            let locked = store::lock_run(&mut tx, run.id).await?;
            if locked.is_none_or(|row| row.status != "PLANNING") {
                job.complete(&mut tx).await?;
                tx.commit().await?;
                return Ok(Planning::Done(Outcome::Done));
            }
            // Another lease may have committed a batch while this worker was resolving inputs.
            // Retry from the committed subjects rather than let two batches reuse an ordinal.
            if store::planned_so_far(&mut tx, run.id).await?.0 != i64::from(next) {
                return Ok(Planning::Done(Outcome::Retry("planning-progress-changed".to_owned())));
            }
            let mut rows = Vec::with_capacity(chunk.len());
            for &subject in chunk {
                let document = match self
                    .document(&input_reader, &mut tx, &run, kind, *subject, &pinned)
                    .await
                {
                    Ok(Some(document)) => document,
                    // The subject vanished or became unreadable since the list: counted, not planned.
                    Ok(None) if input_acting.is_some() => return Ok(Planning::Fail(codes::ENGINE_UNAVAILABLE)),
                    Ok(None) => continue,
                    Err(e) if busy(&e) => return Ok(Planning::Done(Outcome::Retry(e.code().to_owned()))),
                    Err(_) => return Ok(Planning::Fail(codes::OWNER_NOT_PERMITTED)),
                };
                next = next.saturating_add(1);
                let ordinal = next;
                let text = serde_json::to_vec(&document)?;
                let size = i64::try_from(text.len()).unwrap_or(i64::MAX);
                if u64::try_from(size).unwrap_or(u64::MAX) > limits.max_input_bytes {
                    return Ok(Planning::Fail(codes::INPUT_TOO_LARGE));
                }
                bytes += size;
                if u64::try_from(bytes).unwrap_or(u64::MAX) > limits.max_run_input_bytes {
                    return Ok(Planning::Fail(codes::INPUT_TOO_LARGE));
                }
                rows.push(Planned {
                    ordinal,
                    subject: *subject,
                    input_hash: hash::of(&document),
                    bytes: i32::try_from(size).unwrap_or(i32::MAX),
                    document,
                });
            }
            store::insert_subjects(&mut tx, &run, &rows).await?;
            tx.commit().await?;
        }
        self.start(job, &run, ids.len(), skipped, limits).await
    }

    /// The stage `CALCULATING` and the first chunk jobs (R16, R17).
    async fn start(
        &self,
        job: &Job,
        run: &Run,
        listed: usize,
        skipped: i32,
        limits: &CalcSettings,
    ) -> Result<Planning, BoxError> {
        let db = self.state.records.db();
        let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
        let Some(locked) = store::lock_run(&mut tx, run.id).await? else {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Planning::Done(Outcome::Done));
        };
        if locked.status != "PLANNING" {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Planning::Done(Outcome::Done));
        }
        let (total, _) = store::planned_so_far(&mut tx, run.id).await?;
        let total = i32::try_from(total).unwrap_or(i32::MAX);
        let missing = i32::try_from(listed).unwrap_or(i32::MAX).saturating_sub(total);
        let chunks = i32::try_from(core_calculations::policy::chunks(
            u64::try_from(total).unwrap_or(0),
            limits.chunk_size,
        ))
        .unwrap_or(i32::MAX);
        // R28: a CALCULATE run spends its planned subjects against the monthly quota.
        if run.mode == "CALCULATE" && total > 0 {
            match self
                .state
                .meter
                .consume(&mut tx, "quota.calculation-subjects-per-month", i64::from(total))
                .await
            {
                Ok(_) => {}
                Err(core_settings::quota::MeterError::Exceeded { .. }) => {
                    store::end_run(&mut tx, run.id, "FAILED", codes::QUOTA_EXCEEDED).await?;
                    super::audit::engine_stage(&self.state, &mut tx, &locked, "FAILED").await?;
                    let after = store::get_run(&mut tx, run.id).await?.unwrap_or(locked);
                    let receipt = super::audit::failed(&self.state, &mut tx, &after, codes::QUOTA_EXCEEDED)
                        .await
                        .map_err(|e| e.code().to_owned())?;
                    job.complete(&mut tx).await?;
                    self.state.emitter.outbox().commit(tx, vec![receipt]).await?;
                    return Ok(Planning::Done(Outcome::Done));
                }
                Err(other) => return Err(other.into()),
            }
        }
        store::finish_planning(&mut tx, run.id, total, skipped + missing, chunks).await?;
        let after = if total == 0 { "CALCULATED" } else { "CALCULATING" };
        super::audit::engine_stage(&self.state, &mut tx, &locked, after).await?;
        for chunk in 0..i64::from(chunks).min(i64::try_from(limits.max_parallel_chunks).unwrap_or(4)) {
            self.state
                .queue
                .enqueue(
                    &mut tx,
                    job.context(),
                    NewJob::new(
                        CHUNK_KIND,
                        json!({"run": run.id, "chunk": chunk, "generation": run.chunk_generation}),
                    )
                    .with_policy(limits.chunk_policy()),
                )
                .await?;
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(Planning::Done(Outcome::Done))
    }

    /// R11: captures the spec `spec` with the run's parameters as the owner.
    async fn pin(&self, job: &Job, run: &Run, acting: &Acting, spec: &str) -> Result<Result<Uuid, Planning>, BoxError> {
        let snapshots = crate::data_snapshots::Snapshots::new(self.state.records.clone(), self.state.emitter.clone());
        let records = &self.state.records;
        let view = match records.settings().tenant(job.tenant.id()).await {
            Ok(view) => view,
            Err(_) => records.settings().platform(),
        };
        let limits = crate::data_snapshots::SnapshotSettings::of_view(&view);
        let mut parameters = run.params.as_object().cloned().unwrap_or_default();
        if let Some(as_of) = &run.as_of {
            parameters.insert("asOf".to_owned(), json!(as_of));
        }
        let body = crate::data_snapshots::capture::Body {
            spec: spec.to_owned(),
            params: parameters,
            label: Some(format!("{}/{} v{}", run.kind, run.key, run.version)),
            retain_days: None,
            subject: None,
        };
        let prepared = match crate::data_snapshots::capture::prepare(
            &snapshots,
            &acting.identity,
            &job.tenant,
            &acting.slug,
            body,
            &limits,
            &view,
            true,
        )
        .await
        {
            Ok(prepared) => prepared,
            Err(e) if busy(&e) => return Ok(Err(Planning::Done(Outcome::Retry(e.code().to_owned())))),
            Err(_) => return Ok(Err(Planning::Fail(codes::PIN_UNREADABLE))),
        };
        let mut tx = records.db().begin_tenant(&job.tenant, job.binding()).await?;
        let pending = match crate::data_snapshots::capture::write(
            &snapshots,
            &mut tx,
            &acting.identity,
            &run.id.to_string(),
            None,
            &limits,
            &prepared,
        )
        .await
        {
            Ok(pending) => pending,
            Err(e) if busy(&e) => return Ok(Err(Planning::Done(Outcome::Retry(e.code().to_owned())))),
            Err(_) => return Ok(Err(Planning::Fail(codes::PIN_UNREADABLE))),
        };
        // The pin is recorded on the run in the same transaction as the snapshot.
        sqlx::query("UPDATE calculation_run SET snapshot_id = $3, updated_at = now() WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(run.id)
            .bind(prepared.snap.id)
            .execute(tx.conn())
            .await?;
        self.state.emitter.outbox().commit(tx, pending).await?;
        Ok(Ok(prepared.snap.id))
    }

    /// R7: the subject ids in id order and the count skipped.
    async fn resolve(
        &self,
        reader: &Reader<'_>,
        tx: &mut TenantTx<'_>,
        run: &Run,
        kind: &Kind,
        limits: &CalcSettings,
    ) -> Result<(Vec<Uuid>, i32), ApiError> {
        let collection = kind.subject_collection.as_str();
        let resolved = self
            .state
            .records
            .engine()
            .resolve(tx, collection, core_query::Fresh::Registry)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let prefixes = &resolved.collection.prefixes;
        let stored_id = |resource: &Value| {
            let id = resource.get("id")?.as_str()?;
            prefixes.stored_or_bare(collection, id).ok()
        };
        let size = 1000usize;
        if let Some(ids) = run.subjects.get("ids").and_then(Value::as_array) {
            let mut wanted: Vec<Uuid> = ids
                .iter()
                .filter_map(|id| id.as_str().and_then(|id| prefixes.stored_or_bare(collection, id).ok()))
                .collect();
            wanted.sort();
            wanted.dedup();
            let mut found = Vec::new();
            for batch in wanted.chunks(200) {
                let list = batch
                    .iter()
                    .map(|id| prefixes.wire(collection, &id.to_string()))
                    .collect::<Vec<_>>()
                    .join(",");
                let params = vec![
                    ("filter[id][in]".to_owned(), list),
                    ("page[size]".to_owned(), "200".to_owned()),
                ];
                let page = reader.list(tx, collection, params).await?;
                found.extend(page.iter().filter_map(stored_id));
            }
            found.sort();
            let skipped = i32::try_from(wanted.len().saturating_sub(found.len())).unwrap_or(i32::MAX);
            return Ok((found, skipped));
        }
        let filter = run
            .subjects
            .get("filter")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut found = Vec::new();
        for number in 1u64.. {
            let mut params = filter_params(&filter, &Value::Null, run);
            params.push(("sort".to_owned(), "id".to_owned()));
            params.push(("page[size]".to_owned(), size.to_string()));
            params.push(("page[number]".to_owned(), number.to_string()));
            let page = reader.list(tx, collection, params).await?;
            let count = page.len();
            found.extend(page.iter().filter_map(stored_id));
            if count < size || u64::try_from(found.len()).unwrap_or(u64::MAX) > limits.max_subjects {
                break;
            }
        }
        Ok((found, 0))
    }

    /// R9: the input document of `subject`; `None` when the subject cannot be read now.
    async fn document(
        &self,
        reader: &Reader<'_>,
        tx: &mut TenantTx<'_>,
        run: &Run,
        kind: &Kind,
        subject: Uuid,
        pinned: &Value,
    ) -> Result<Option<Value>, ApiError> {
        let collection = &kind.subject_collection;
        let resolved = self
            .state
            .records
            .engine()
            .resolve(tx, collection, core_query::Fresh::Registry)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let id = resolved.collection.prefixes.wire(collection, &subject.to_string());
        let params = vec![
            ("filter[id][eq]".to_owned(), id),
            ("page[size]".to_owned(), "1".to_owned()),
        ];
        let Some(resource) = reader
            .list(tx, &kind.subject_collection, params)
            .await?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let record = flat(&resource);
        let mut inputs = Map::new();
        for input in kind.inputs.as_array().map(Vec::as_slice).unwrap_or_default() {
            let (Some(name), Some(collection)) = (
                input.get("name").and_then(Value::as_str),
                input.get("collection").and_then(Value::as_str),
            ) else {
                continue;
            };
            let filter = input
                .get("filter")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut params = filter_params(&filter, &record, run);
            params.push(("sort".to_owned(), "id".to_owned()));
            params.push((
                "page[size]".to_owned(),
                input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(1000)
                    .clamp(1, 1000)
                    .to_string(),
            ));
            if let Some(fields) = input.get("fields").and_then(Value::as_array) {
                let names = fields.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",");
                params.push((format!("fields[{collection}]"), names));
            }
            let rows: Vec<Value> = reader.list(tx, collection, params).await?.iter().map(flat).collect();
            inputs.insert(name.to_owned(), Value::Array(rows));
        }
        let mut document = Map::new();
        document.insert(
            "run".to_owned(),
            json!({"key": run.key, "version": run.version, "asOf": run.as_of}),
        );
        document.insert("params".to_owned(), run.params.clone());
        document.insert("subject".to_owned(), record);
        document.insert("inputs".to_owned(), Value::Object(inputs));
        document.insert("pinned".to_owned(), pinned.clone());
        Ok(Some(Value::Object(document)))
    }
}

impl Handler for PlanHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "calculation plan: an attempt failed inside core");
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
            let Some(run) = payload(job) else { return Ok(()) };
            let invalid =
                |e: &dyn std::fmt::Display| kn_jobs::JobError::Invalid(format!("calculation plan give-up: {e}"));
            if let Some(row) = store::lock_run(tx, run).await.map_err(|e| invalid(&e))?
                && matches!(row.status.as_str(), "QUEUED" | "PLANNING")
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
