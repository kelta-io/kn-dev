//! The queue kind `core.report.file` (kn-dev spec p11/05 R14, R8, R13, R30): a saved report made into a
//! file while nobody waits. **Security path.** It runs as the person who asked, bound where they
//! worked, with the access they have when it starts. A file that would be shorter than the report is
//! never made: it fails and says what there is too much of.

use std::sync::Arc;
use std::time::Duration;

use core_api::Gate as _;
use core_api::error::ApiError;
use core_metadata::Actor;
use core_wasm::render::{OutputKind, RenderCall, RenderFailure, RenderKind, RenderLimits, ReportOutput, ReportRequest};
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, Outcome};
use kn_outbox::PendingReceipt;
use kn_settings::View;
use serde_json::{Map, Value, json};
use sqlx::types::Json;
use tokio::time::Instant;
use uuid::Uuid;

use super::contents::{self, Contents, Format, Most, Problem, Stopped};
use super::runs::{self, commit, fingerprint, write};
use super::{Definition, files, mailing, measured, ready, summaries, zone_of};
use crate::calculations::acting::{Unavailable, acting};
use crate::documents::generate::fonts;
use crate::documents::{DocumentSettings, Documents};
use crate::form_documents::render::{pdf_only, share};
use crate::form_documents::seal::{REPORT_FILE, Sealer};

/// The queue kind.
pub(crate) const KIND: &str = "core.report.file";
const EXPORTED: &str = "report.exported";
const MAX_SECONDS: &str = "reports.max-background-seconds";
const MAX_BYTES: &str = "reports.files.max-bytes";
const SUMMARY_SECONDS: &str = "reports.files.summary-seconds";
/// How often one under way asks whether it was deleted.
const STOPPED_EVERY: Duration = Duration::from_secs(2);
/// How often it asks whether the summary is there, or a place at the renderer.
const AGAIN_EVERY: Duration = Duration::from_millis(500);
/// What a file may take beyond its statements and its summary: the page, the drawing, the sealing.
const MAKING: Duration = Duration::from_mins(2);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub(super) fn run_time(view: &View) -> Duration {
    Duration::from_secs(view.u64_or(MAX_SECONDS, 300))
}

pub(super) fn summary_time(view: &View) -> Duration {
    Duration::from_secs(view.u64_or(SUMMARY_SECONDS, 30))
}

/// How the queue treats one file. Only what may pass is tried again, a busy database or permissions
/// that are still settling: after 5 seconds, then after 10 more.
pub(super) fn policy(view: &View) -> JobPolicy {
    JobPolicy {
        max_attempts: 3,
        backoff: Duration::from_secs(5),
        timeout: run_time(view) + summary_time(view) + MAKING + Duration::from_secs(30),
    }
}

pub(super) fn payload(job: &Job) -> Option<Uuid> {
    job.payload.get("file")?.as_str()?.parse().ok()
}

/// The handler.
pub(crate) struct FileHandler {
    documents: Documents,
}

/// A file this attempt took.
#[derive(sqlx::FromRow)]
struct Claimed {
    id: Uuid,
    report_id: Uuid,
    user_id: Uuid,
    format: String,
    dataset: Option<String>,
    request: Option<Json<Request>>,
}

/// `report_file.request`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    parameters: Map<String, Value>,
    time_zone: String,
}

/// A file that is made.
struct Done {
    name: String,
    sealed: Vec<u8>,
    size: usize,
    fingerprint: Vec<u8>,
    datasets: usize,
    rows: u64,
    records: bool,
    keep_hours: i32,
}

/// Ends the file `id` with `problem`, when it has not ended.
async fn fail(tx: &mut TenantTx<'_>, id: Uuid, problem: Problem) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE report_file SET status = 'failed', request = NULL, problem = $3 \
         WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(Json(problem.json()))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// What a refused step means for the file: nothing of it will change by trying again.
fn problem_of(error: &ApiError) -> Problem {
    match error.code() {
        "REPORT_INVALID" | "REPORT_PARAMETER_REQUIRED" | "INVALID_PAYLOAD" | "reportDataset" => Problem::Invalid,
        "QUERY_TIMEOUT" => Problem::TimedOut,
        _ => Problem::NotAllowed,
    }
}

impl FileHandler {
    /// The handler over the documents' state: the records, the outbox and the renderer.
    pub(crate) fn new(documents: Documents) -> Arc<Self> {
        Arc::new(Self { documents })
    }

    async fn begin(&self, job: &Job) -> Result<TenantTx<'_>, BoxError> {
        let db = self.documents.records.db();
        Ok(db.begin_tenant(&job.tenant, job.binding()).await?)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let mut tx = self.begin(job).await?;
        // A second attempt finds its file already `running`.
        let claimed: Option<Claimed> = sqlx::query_as(
            "UPDATE report_file SET status = 'running' \
             WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running') AND expires_at > now() \
             RETURNING id, report_id, user_id, format, dataset, request",
        )
        .bind(tx.tenant().as_uuid())
        .bind(payload(job))
        .fetch_optional(tx.conn())
        .await?;
        let Some(claimed) = claimed else {
            // Deleted before it began, or its report is gone.
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        tx.commit().await?;
        let made = tokio::select! {
            made = self.work(job, &claimed) => Some(made),
            () = self.stopped(job, claimed.id) => None,
        };
        let mut tx = self.begin(job).await?;
        let mut pending = Vec::new();
        match made {
            None => {}
            Some(Ok(done)) => pending.extend(self.store(job, &mut tx, &claimed, done).await?),
            Some(Err(Stopped::Error(error)))
                if error.status().is_server_error() && problem_of(&error) != Problem::TimedOut =>
            {
                tracing::warn!(code = error.code(), "a report file: an attempt failed");
                return Ok(Outcome::Retry(error.code().to_owned()));
            }
            Some(Err(Stopped::Error(error))) => fail(&mut tx, claimed.id, problem_of(&error)).await?,
            Some(Err(Stopped::Problem(problem))) => fail(&mut tx, claimed.id, problem).await?,
        }
        job.complete(&mut tx).await?;
        self.documents.emitter.outbox().commit(tx, pending).await?;
        Ok(Outcome::Done)
    }

    /// Returns once the file `id` is no longer wanted.
    async fn stopped(&self, job: &Job, id: Uuid) {
        loop {
            tokio::time::sleep(STOPPED_EVERY).await;
            let asked = async {
                let mut tx = self.begin(job).await?;
                let running: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM report_file WHERE tenant_id = $1 AND id = $2 AND status = 'running')",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_one(tx.conn())
                .await?;
                Ok::<_, BoxError>(running)
            };
            // One that cannot be asked goes on: its end asks again.
            if matches!(asked.await, Ok(false)) {
                return;
            }
        }
    }

    async fn work(&self, job: &Job, file: &Claimed) -> Result<Done, Stopped> {
        let records = &self.documents.records;
        let tenant = job.tenant.id();
        let request = file.request.as_ref();
        let request = request.ok_or_else(|| ApiError::internal(&"a report file without its request"))?;
        let format = Format::named(&file.format).ok_or_else(|| ApiError::internal(&"a report file of no format"))?;
        let view = records
            .settings()
            .tenant(tenant)
            .await
            .map_err(|error| ApiError::busy(&error.to_string()))?;
        let acting = match acting(records, job, file.user_id).await {
            Ok(acting) => acting,
            Err(Unavailable::Busy(code)) => return Err(ApiError::busy(&code).into()),
            Err(Unavailable::Gone) => return Err(Problem::NotAllowed.into()),
        };
        let identity = acting.identity;
        let gate = records.gate();
        let assignment = gate.bound(&identity).map(|(_, assignment)| assignment);
        let (began, clock) = (jiff::Timestamp::now(), std::time::Instant::now());
        // The run, in the person's one snapshot, which closes before anything is made of it.
        let mut stopped = None;
        let ran = measured(tenant, async {
            let zone = zone_of(&request.time_zone).map(|zone| (request.time_zone.clone(), zone));
            let report = Definition::Saved(file.report_id);
            let mut ready = ready(
                records,
                identity.clone(),
                file.user_id,
                &view,
                report,
                zone,
                files::FILES,
            )
            .await?;
            if !files::exports(gate, &ready.session.caller)? {
                return Err(ApiError::forbidden("create", files::FILES));
            }
            let choice = contents::choose(&ready, format, file.dataset.as_deref())?;
            let mark = fingerprint(&mut ready, assignment).await?;
            let plan = match format {
                Format::Csv => None,
                _ => summaries::plan(&mut ready, &view, file.report_id, assignment).await?,
            };
            let named = contents::named(&mut ready, file.report_id, &acting.slug).await?;
            let rules = plan.as_ref().map(|plan| &plan.rules);
            let ends = Instant::now() + run_time(&view);
            match contents::read(ready, named, &choice, &request.parameters, format, ends, rules).await {
                Ok(read) => Ok((Some((choice, mark, plan, read)), false)),
                Err(Stopped::Error(error)) => Err(error),
                Err(Stopped::Problem(problem)) => {
                    stopped = Some(problem);
                    Ok((None, problem == Problem::TimedOut))
                }
            }
        })
        .await?;
        let Some((choice, mark, plan, read)) = ran else {
            return Err(stopped.unwrap_or(Problem::Failed).into());
        };
        let took = i32::try_from(clock.elapsed().as_millis()).unwrap_or(i32::MAX);
        let run = {
            let mut tx = write(records, &identity).await?;
            let run = runs::filed(
                &mut tx,
                file.report_id,
                file.user_id,
                &request.parameters,
                (began, took),
                &read,
            )
            .await?;
            commit(tx).await?;
            run
        };
        let noted = plan
            .zip(read.gathered)
            .and_then(|(plan, gathered)| plan.noted(gathered));
        let summary = match noted {
            None => None,
            Some(noted) => {
                let asked = summaries::ask(records, &identity, file.user_id, &view, run, noted).await;
                // The file never fails for want of the words (R30).
                match asked.unwrap_or_default() {
                    None => None,
                    Some(id) => self.summary(job, id, Instant::now() + summary_time(&view)).await,
                }
            }
        };
        let contents = Arc::new(read.contents);
        let name = contents.file_name(format);
        let rows = contents.rows;
        let bytes = bytes(&self.documents, tenant, &view, contents, format, summary).await?;
        let most = view.u64_or(MAX_BYTES, 10 << 20);
        if bytes.len() as u64 > most {
            return Err(Problem::TooLarge {
                of: "bytes",
                limit: Some(most),
            }
            .into());
        }
        let sealed = Sealer::of(records.engine(), tenant)?
            .sealed(REPORT_FILE, file.id, &bytes)
            .await?;
        Ok(Done {
            name,
            sealed,
            size: bytes.len(),
            fingerprint: mark,
            datasets: choice.datasets.len(),
            rows,
            records: choice.records,
            keep_hours: files::keep_hours(&view),
        })
    }

    /// The words of the summary `id` once they are there; `None` when they are not in time.
    async fn summary(&self, job: &Job, id: Uuid, ends: Instant) -> Option<Value> {
        loop {
            let asked = async {
                let mut tx = self.begin(job).await?;
                let row: Option<(String, Vec<u8>)> =
                    sqlx::query_as("SELECT status, content FROM report_summary WHERE tenant_id = $1 AND id = $2")
                        .bind(tx.tenant().as_uuid())
                        .bind(id)
                        .fetch_optional(tx.conn())
                        .await?;
                Ok::<_, BoxError>(row)
            };
            let (status, sealed) = asked.await.ok().flatten()?;
            match status.as_str() {
                "completed" => {
                    let sealer = Sealer::of(self.documents.records.engine(), job.tenant.id()).ok()?;
                    let content = summaries::unsealed(&sealer, id, &sealed).await.ok()?;
                    return Some(json!({
                        "status": status,
                        "parts": content.parts,
                        "language": content.basis.language,
                        "partial": content.basis.gathered.partial,
                    }));
                }
                "queued" | "running" if Instant::now() < ends => tokio::time::sleep(AGAIN_EVERY).await,
                _ => return None,
            }
        }
    }

    /// Stores the file, unless it was deleted meanwhile, with its audit event and its mail.
    async fn store(
        &self,
        job: &Job,
        tx: &mut TenantTx<'_>,
        file: &Claimed,
        done: Done,
    ) -> Result<Option<PendingReceipt>, BoxError> {
        let email_me: Option<bool> = sqlx::query_scalar(
            "UPDATE report_file SET status = 'completed', request = NULL, name = $3, content = $4, size = $5, \
             fingerprint = $6, records = $7, expires_at = now() + make_interval(hours => $8) \
             WHERE tenant_id = $1 AND id = $2 AND status = 'running' RETURNING email_me",
        )
        .bind(tx.tenant().as_uuid())
        .bind(file.id)
        .bind(done.name)
        .bind(done.sealed)
        .bind(i64::try_from(done.size)?)
        .bind(done.fingerprint)
        .bind(done.records)
        .bind(done.keep_hours)
        .fetch_optional(tx.conn())
        .await?;
        let Some(email_me) = email_me else { return Ok(None) };
        let actor = Actor::User {
            tenant_id: tx.tenant(),
            user_id: file.user_id,
            via: None,
            credential: None,
        };
        let details =
            json!({"format": file.format, "datasets": done.datasets, "rows": done.rows, "records": done.records});
        let target = kn_audit::Target::new("report", file.report_id.to_string(), None);
        let event = core_metadata::audit::builder(EXPORTED, &actor, Some(&file.id.to_string()), None)
            .target(Some(target))
            .details(&details)
            .build()?;
        let queue = self
            .documents
            .emitter
            .audit()
            .ok_or("report files need the audit queue")?;
        let receipt = kn_audit::enqueue(queue, tx, event).await?;
        if email_me {
            core_jobs::engine::queue()
                .enqueue(tx, job.context(), mailing::job(file.id))
                .await?;
        }
        Ok(Some(receipt))
    }
}

/// The bytes of a file of `contents`.
pub(super) async fn bytes(
    documents: &Documents,
    tenant: TenantId,
    view: &View,
    contents: Arc<Contents>,
    format: Format,
    summary: Option<Value>,
) -> Result<Vec<u8>, Stopped> {
    let made = Arc::clone(&contents).made(format, summary).await?;
    if format != Format::Pdf {
        return Ok(made);
    }
    let drawing = Drawing {
        tenant,
        view,
        kind: RenderKind::Generate,
        page: made,
        now: contents.now(),
        output: pdf_only(),
        ends: Instant::now() + MAKING,
    };
    let drawn = draw(documents, drawing).await?;
    drawn.pdf.ok_or_else(|| Problem::Failed.into())
}

/// One drawing of a report's pages.
pub(super) struct Drawing<'a> {
    pub(super) tenant: TenantId,
    pub(super) view: &'a View,
    pub(super) kind: RenderKind,
    /// `report-render.v1`.
    pub(super) page: Vec<u8>,
    pub(super) now: String,
    pub(super) output: OutputKind,
    /// Until then it waits for a place at the renderer.
    pub(super) ends: Instant,
}

/// The pages drawn in the sandbox, within `reports.files.max-pages`.
pub(super) async fn draw(documents: &Documents, drawing: Drawing<'_>) -> Result<ReportOutput, Stopped> {
    let settings = DocumentSettings::of_view(drawing.view);
    let report = String::from_utf8(drawing.page).map_err(|error| ApiError::internal(&error))?;
    let request = ReportRequest {
        report,
        fonts: fonts(&Map::new()),
        now: drawing.now,
        output: drawing.output,
    };
    let output = loop {
        #[cfg(test)]
        if let Some(pdf) = crate::form_documents::render::fake::pdf(&request.report) {
            let images = matches!(request.output, OutputKind::Preview(_));
            break crate::form_documents::render::fake::report(pdf, images);
        }
        let mut limits = RenderLimits::effective(&core_documents::settings::render(drawing.view));
        let left = drawing.ends.saturating_duration_since(Instant::now());
        limits.deadline = limits.deadline.min(left);
        let outcome = match documents.renderers.ready() {
            // It compiles when the process starts.
            None => Err(RenderFailure::Busy),
            Some(renderer) => {
                let call = RenderCall {
                    kind: drawing.kind,
                    request: request.clone(),
                    share: share(drawing.tenant, &settings, drawing.kind, left),
                    limits,
                };
                documents
                    .renderers
                    .sandbox()
                    .render_report(&renderer, call)
                    .await
                    .outcome
            }
        };
        match outcome {
            Ok(output) => break output,
            Err(RenderFailure::Busy) if Instant::now() + AGAIN_EVERY < drawing.ends => {
                tokio::time::sleep(AGAIN_EVERY).await;
            }
            Err(RenderFailure::Busy) => return Err(crate::documents::generate::busy().into()),
            Err(RenderFailure::Deadline) => return Err(Problem::TimedOut.into()),
            // R8: more than a page can hold, which no single number says.
            Err(
                RenderFailure::InputTooLarge
                | RenderFailure::OutputTooLarge
                | RenderFailure::Fuel
                | RenderFailure::Memory,
            ) => {
                return Err(Problem::TooLarge {
                    of: "content",
                    limit: None,
                }
                .into());
            }
            Err(failure) => {
                // Which step refused the page; nothing of what stands on it.
                let step = match &failure {
                    RenderFailure::Guest(error) => Some(error.kind),
                    _ => None,
                };
                tracing::error!(reason = failure.outcome(), ?step, "a report's pages could not be drawn");
                return Err(Problem::Failed.into());
            }
        }
    };
    let most = Most::of(drawing.view).pages;
    if u64::from(output.page_count) > most {
        return Err(Problem::TooLarge {
            of: "pages",
            limit: Some(most),
        }
        .into());
    }
    Ok(output)
}

impl Handler for FileHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            self.attempt(job).await.unwrap_or_else(|error| {
                tracing::warn!(job = %job.id, %error, "a report file: an attempt failed inside core");
                Outcome::Retry("INTERNAL_ERROR".to_owned())
            })
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some(id) = payload(job) else { return Ok(()) };
            tracing::warn!(?why, "a report file was given up");
            fail(tx, id, Problem::Failed)
                .await
                .map_err(|error| kn_jobs::JobError::Invalid(format!("report file give-up: {error}")))
        })
    }
}
