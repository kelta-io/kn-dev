//! The queue kind `core.report.summary` (kn-dev spec p11/03 R30 to R37): the words of one summary.
//! **Security path.** It reads the facts sealed with the run and no record; the model names facts,
//! and `core_reporting::summary` puts the figures in or refuses the text. No transaction is open
//! while the model is asked.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use core_api::error::ApiError;
use core_flows::errors::{FlowError, TIMEOUT};
use core_reporting::summary::{Told, read, variables};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use serde_json::{Value, json};
use tracing::Instrument as _;
use uuid::Uuid;

use super::Records;
use super::ai::{self, Ai, Client, Kind, Reason};
use super::summaries::{Basis, Content, Noted, sealed, unsealed};
use crate::form_documents::seal::Sealer;
use crate::llm::calls::Identity as Who;
use crate::llm::client::{self, Judge, Purpose, Verdict};

/// The queue kind.
pub(crate) const KIND: &str = "core.report.summary";
/// The packaged prompt and the version this code was tried with (R14).
pub(super) const PROMPT: (&str, i64) = ("core-report-summary", 1);
/// A text that was refused is tried once more (R35).
const ATTEMPTS: u64 = 2;
static NO_PARAMETERS: LazyLock<Value> = LazyLock::new(|| json!({}));
/// The error of a summary that is gone.
const GONE: &str = "Report.Gone";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The handler.
pub(crate) struct SummaryHandler {
    records: Records,
    client: Client,
}

/// A summary this attempt took.
#[derive(sqlx::FromRow)]
struct Claimed {
    id: Uuid,
    user_id: Uuid,
    content: Vec<u8>,
    created: String,
}

/// How an attempt ended.
enum End {
    Written(Vec<Value>),
    /// The text was refused twice: the page shows nothing (R35).
    Nothing,
    Failed(Reason),
    Waits(Duration),
}

fn payload(job: &Job) -> Option<Uuid> {
    job.payload.get("summary")?.as_str()?.parse().ok()
}

async fn fail(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE report_summary SET status = 'failed' \
         WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Reads an answer against the facts.
struct Reader<'a> {
    records: &'a Records,
    tenant: kn_db::TenantId,
    /// The summary whose row must still be there; `None` for one without a row.
    row: Option<(&'a SummaryHandler, &'a Job, Uuid)>,
    basis: &'a Basis,
    ends: tokio::time::Instant,
    parts: Option<Vec<Value>>,
}

impl Judge for Reader<'_> {
    fn go(&mut self, _attempt: i32) -> BoxFuture<'_, Result<(), FlowError>> {
        async move {
            if tokio::time::Instant::now() >= self.ends {
                return Err(FlowError::new(TIMEOUT, "the summary passed its time"));
            }
            ai::still_on(self.records, self.tenant, Kind::Summary).await?;
            let Some((handler, job, id)) = self.row else {
                return Ok(());
            };
            match handler.kept(job, id).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(FlowError::new(GONE, "the summary is gone")),
                Err(error) => Err(client::unread(&error)),
            }
        }
        .boxed()
    }

    fn judge<'a>(&'a mut self, answer: &'a Value) -> BoxFuture<'a, Verdict> {
        async move {
            match read(answer, &self.basis.gathered.facts, &self.basis.language) {
                Ok(parts) => {
                    self.parts = Some(parts);
                    Verdict::Accept
                }
                Err(problem) => Verdict::Repair(problem),
            }
        }
        .boxed()
    }
}

impl SummaryHandler {
    /// The handler over the record routes' state and the one client.
    pub(crate) fn new(records: Records, client: Client) -> Arc<Self> {
        Arc::new(Self { records, client })
    }

    async fn begin(&self, job: &Job) -> Result<TenantTx<'_>, BoxError> {
        Ok(self.records.db().begin_tenant(&job.tenant, job.binding()).await?)
    }

    /// Whether the row is still there: an erasure takes it, and then nothing is sent.
    async fn kept(&self, job: &Job, id: Uuid) -> Result<bool, BoxError> {
        let mut tx = self.begin(job).await?;
        let kept = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM report_summary WHERE tenant_id = $1 AND id = $2 AND status = 'running')",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_one(tx.conn())
        .await?;
        Ok(kept)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let started = Instant::now();
        let mut tx = self.begin(job).await?;
        let claimed: Option<Claimed> = sqlx::query_as(
            "UPDATE report_summary SET status = 'running' \
             WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running') \
             RETURNING id, user_id, content, \
             to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created",
        )
        .bind(tx.tenant().as_uuid())
        .bind(payload(job))
        .fetch_optional(tx.conn())
        .await?;
        let Some(claimed) = claimed else {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        tx.commit().await?;
        let sealer = Sealer::of(self.records.engine(), job.tenant.id()).map_err(failed)?;
        let mut content = unsealed(&sealer, claimed.id, &claimed.content).await.map_err(failed)?;
        let end = self.write(job, &claimed, &mut content, started).await?;
        let (status, outcome, wait) = match end {
            End::Written(parts) => {
                content.parts = Some(parts);
                ("completed", "completed", None)
            }
            End::Nothing => ("none", Reason::NotUnderstood.code(), None),
            End::Failed(reason) => ("failed", reason.code(), None),
            End::Waits(after) => ("queued", "", Some(after)),
        };
        let sealed = sealed(&sealer, claimed.id, &content).await.map_err(failed)?;
        let mut tx = self.begin(job).await?;
        let stored = sqlx::query(
            "UPDATE report_summary SET status = $3, content = $4 \
             WHERE tenant_id = $1 AND id = $2 AND status = 'running'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(claimed.id)
        .bind(status)
        .bind(sealed)
        .execute(tx.conn())
        .await?;
        if let Some(after) = wait.filter(|_| stored.rows_affected() == 1) {
            ai::again(&mut tx, job, json!({"summary": claimed.id}), after).await?;
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        if wait.is_none() {
            ai::ended(Kind::Summary, outcome, started);
        }
        Ok(Outcome::Done)
    }

    async fn write(
        &self,
        job: &Job,
        claimed: &Claimed,
        content: &mut Content,
        started: Instant,
    ) -> Result<End, BoxError> {
        let view = self.records.settings().tenant(job.tenant.id()).await?;
        let settings = Ai::of(&view);
        let spent = Duration::from_millis(content.spent);
        let ends = tokio::time::Instant::now() + settings.seconds.saturating_sub(spent);
        let basis = &content.basis;
        let variables = told(basis, &content.today);
        let mut reader = Reader {
            records: &self.records,
            tenant: job.tenant.id(),
            row: Some((self, job, claimed.id)),
            basis,
            ends,
            parts: None,
        };
        let writer = Writer {
            tenant: &job.tenant,
            binding: job.binding(),
            user: claimed.user_id,
            id: claimed.id,
        };
        let asked = ask(&writer, &settings, basis, &variables, ends);
        let answer = self.client.complete(&asked, &mut reader).await;
        let parts = reader.parts.take();
        Ok(match (answer, parts) {
            (Ok(client::Outcome::Deferred(after)), _) => {
                let created = claimed.created.parse().unwrap_or_else(|_| jiff::Timestamp::now());
                content.spent += u64::try_from(started.elapsed().as_millis()).unwrap_or(0);
                match ai::waits(created, after) {
                    Some(after) => End::Waits(after),
                    None => End::Failed(Reason::LimitReached),
                }
            }
            (Ok(client::Outcome::Done(_)), Some(parts)) => End::Written(parts),
            (Ok(client::Outcome::Done(_)), None) => End::Nothing,
            (Err(error), _) => match Reason::of(&error) {
                Reason::NotUnderstood => End::Nothing,
                reason => End::Failed(reason),
            },
        })
    }
}

/// For whom a summary is written, and its id.
pub(super) struct Writer<'a> {
    pub(super) tenant: &'a TenantScope,
    pub(super) binding: NodeBinding,
    pub(super) user: Uuid,
    pub(super) id: Uuid,
}

/// What the prompt is told.
fn told(basis: &Basis, today: &str) -> Value {
    let told = Told {
        title: &basis.title,
        report: &basis.report_instructions,
        workspace: &basis.instructions,
        language: &basis.language,
        today,
    };
    variables(told, &basis.gathered.facts)
}

fn ask<'a>(
    writer: &Writer<'a>,
    settings: &Ai,
    basis: &'a Basis,
    variables: &'a Value,
    deadline: tokio::time::Instant,
) -> client::Ask<'a> {
    client::Ask {
        purpose: Purpose::ReportSummary,
        tenant: writer.tenant,
        binding: writer.binding,
        who: Who {
            run: None,
            flow: None,
            actor: Some(writer.user),
            call_id: writer.id,
        },
        prompt: (PROMPT.0, Some(PROMPT.1)),
        model: Some(&basis.model),
        variables,
        parameters: &NO_PARAMETERS,
        tree: None,
        review: false,
        attempts: Some(settings.attempts.min(ATTEMPTS)),
        deadline,
    }
}

/// The words for one message, which are kept with it and nowhere else (kn-dev spec p11/06 R17);
/// `None` when there are none by `ends`.
pub(super) async fn words(
    records: &Records,
    client: &Client,
    writer: &Writer<'_>,
    settings: &Ai,
    noted: Noted,
    ends: tokio::time::Instant,
) -> Option<Value> {
    let (basis, today) = noted.told();
    let variables = told(&basis, &today);
    let mut reader = Reader {
        records,
        tenant: writer.tenant.id(),
        row: None,
        basis: &basis,
        ends,
        parts: None,
    };
    let started = Instant::now();
    let asked = ask(writer, settings, &basis, &variables, ends);
    let answer = client.complete(&asked, &mut reader).await;
    let parts = reader.parts.take();
    let outcome = match (&answer, &parts) {
        (Ok(client::Outcome::Done(_)), Some(_)) => "completed",
        (Ok(client::Outcome::Done(_)), None) => Reason::NotUnderstood.code(),
        (Ok(client::Outcome::Deferred(_)), _) => Reason::LimitReached.code(),
        (Err(error), _) => Reason::of(error).code(),
    };
    ai::ended(Kind::Summary, outcome, started);
    let parts = parts.filter(|_| matches!(answer, Ok(client::Outcome::Done(_))))?;
    Some(json!({
        "status": "completed",
        "parts": parts,
        "language": basis.language,
        "partial": basis.gathered.partial,
    }))
}

fn failed(error: ApiError) -> BoxError {
    error.code().to_owned().into()
}

impl Handler for SummaryHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        let span = tracing::info_span!(ai::SPAN);
        kn_telemetry::tenant::record(&span, job.tenant.id().as_uuid());
        Box::pin(
            async move {
                self.attempt(job).await.unwrap_or_else(|error| {
                    tracing::warn!(job = %job.id, %error, "report summary: an attempt failed inside core");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                })
            }
            .instrument(span),
        )
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some(id) = payload(job) else { return Ok(()) };
            let reason = match why {
                GiveUp::TimedOut => Reason::TimedOut,
                _ => Reason::ModelUnavailable,
            };
            ai::ended(Kind::Summary, reason.code(), Instant::now());
            fail(tx, id)
                .await
                .map_err(|error| kn_jobs::JobError::Invalid(format!("report summary give-up: {error}")))
        })
    }
}
