//! The queue kind `core.report.draft` (kn-dev spec p11/03 R19 to R28): what the model proposes for a
//! question, checked and repaired as the person who asked. **Security path.** It is sent names,
//! never a record or a figure; what it answers is stored only once the checker passed it. No
//! transaction is open while a model is asked.

use std::sync::Arc;
use std::time::{Duration, Instant};

use core_api::Gate as _;
use core_api::error::ApiError;
use core_flows::errors::{FlowError, TIMEOUT};
use core_metadata::message_templates::TENANT_LOCALE;
use core_reporting::ask::{self, Catalog, Question, Sent};
use core_reporting::explain::{Known, explain};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_settings::View;
use serde_json::{Value, json};
use tracing::Instrument as _;
use uuid::Uuid;

use super::ai::{self, Ai, Client, Kind, Reason};
use super::drafts::{Content, Made, access, unsealed};
use super::extension::hides;
use super::{Records, facts, own_zone, session, sources, zone_of};
use crate::calculations::acting::{Unavailable, acting};
use crate::form_documents::seal::{REPORT_DRAFT, Sealer};
use crate::llm::calls::Identity as Who;
use crate::llm::client::{self, Judge, Purpose, Verdict};
use crate::metric_definitions::Session;

/// The queue kind.
pub(crate) const KIND: &str = "core.report.draft";
const DRAFTS: &str = "report-drafts";
/// The packaged prompts and the versions this code was scored with (R14, R44).
const PICK: (&str, i64) = ("core-report-pick", 1);
const DRAFT: (&str, i64) = ("core-report-draft", 1);
/// The error of a draft that was stopped or is gone.
const STOPPED: &str = "Report.Stopped";

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type Identity = core_authz::records::Identity;

/// The handler.
pub(crate) struct DraftHandler {
    records: Records,
    client: Client,
}

/// A draft this attempt took.
#[derive(sqlx::FromRow)]
struct Claimed {
    id: Uuid,
    user_id: Uuid,
    content: Vec<u8>,
    created: String,
}

/// How an attempt ended.
enum End {
    /// `completed` or `needsAnswer`.
    Made(Made, Vec<u8>),
    /// With what the model asked, if it did.
    Failed(Reason, Option<(Made, Vec<u8>)>),
    /// The workspace's minute is spent.
    Waits(Duration),
    Stopped,
}

fn payload(job: &Job) -> Option<Uuid> {
    job.payload.get("draft")?.as_str()?.parse().ok()
}

/// Ends the draft `id` as failed, when it has not ended.
async fn fail(tx: &mut TenantTx<'_>, id: Uuid, reason: Reason) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE report_draft SET status = 'failed', reason = $3, step = NULL, ended_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(reason.code())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// What the call reads before each attempt, and what it makes of an answer.
struct Checks<'a> {
    handler: &'a DraftHandler,
    job: &'a Job,
    id: Uuid,
    identity: &'a Identity,
    user: Uuid,
    view: &'a View,
    ends: tokio::time::Instant,
    /// Whether the collections are being chosen.
    picks: bool,
    zone: (String, jiff::tz::TimeZone),
    sent: &'a Sent,
    summaries: bool,
    /// What the last answer asked.
    questions: Vec<Value>,
    made: Option<Made>,
}

impl Checks<'_> {
    /// The checked answer, or what a repair is asked with (R24).
    async fn checked(&mut self, value: &Value) -> Result<Result<Made, String>, ApiError> {
        let answer = match ask::read(value, self.sent, self.summaries) {
            Ok(answer) => answer,
            Err(problem) => return Ok(Err(problem)),
        };
        self.questions.clone_from(&answer.questions);
        let mut made = Made {
            title: answer.title,
            assumptions: answer.assumptions,
            questions: answer.questions,
            suggestions: answer.suggestions,
            ..Made::default()
        };
        let Some(definition) = answer.definition else {
            return Ok(Ok(made));
        };
        let records = &self.handler.records;
        let mut session = session(records, self.identity.clone(), self.user, self.view.clone(), DRAFTS).await?;
        let mut asks = session.asks();
        let (checked, mut known) = facts::check(&mut asks, self.view, &definition, self.zone.clone()).await?;
        if let Some(problem) = ask::complaint(&checked.problems) {
            return Ok(Err(problem));
        }
        let mut whole = ask::laid_out(definition, &checked, self.sent);
        // The layout is new, so the whole is checked again: nothing unchecked is ever served.
        let (last, _) = facts::check(&mut asks, self.view, &whole, self.zone.clone()).await?;
        if (!last.valid() || hides(&last))
            && let Some(map) = whole.as_object_mut()
        {
            map.remove("layout");
        }
        let mut labels = Known::default();
        made.reading = loop {
            let reading = explain(&whole, &known, &labels);
            if reading.needs.is_empty() && reading.labels.is_empty() {
                break reading.datasets;
            }
            facts::read(&mut asks, &reading.needs, &mut known).await?;
            let read = facts::labels(&mut asks, &reading.labels).await?;
            labels.take(reading.labels, read);
        };
        made.definition = Some(whole);
        Ok(Ok(made))
    }
}

impl Judge for Checks<'_> {
    fn go(&mut self, attempt: i32) -> BoxFuture<'_, Result<(), FlowError>> {
        async move {
            if tokio::time::Instant::now() >= self.ends {
                return Err(FlowError::new(TIMEOUT, "the draft passed its time"));
            }
            ai::still_on(&self.handler.records, self.job.tenant.id(), Kind::Draft).await?;
            let step = match (self.picks, attempt) {
                (true, _) => "choosing",
                (false, 1) => "drafting",
                (false, _) => "repairing",
            };
            let under_way = self.handler.step(self.job, self.id, step).await;
            match under_way {
                Ok(true) => Ok(()),
                Ok(false) => Err(FlowError::new(STOPPED, "the draft was stopped")),
                Err(error) => Err(client::unread(&error)),
            }
        }
        .boxed()
    }

    fn judge<'a>(&'a mut self, answer: &'a Value) -> BoxFuture<'a, Verdict> {
        async move {
            if self.picks {
                return Verdict::Accept;
            }
            match self.checked(answer).await {
                Ok(Ok(made)) => {
                    self.made = Some(made);
                    Verdict::Accept
                }
                Ok(Err(problem)) => Verdict::Repair(problem),
                // They may no longer write reports, or the database is away.
                Err(error) if error.status().is_server_error() => Verdict::Stop(client::unread(&error.code())),
                Err(_) => Verdict::Stop(FlowError::new("Llm.Disabled", "the person may no longer ask")),
            }
        }
        .boxed()
    }
}

impl DraftHandler {
    /// The handler over the record routes' state and the one client.
    pub(crate) fn new(records: Records, client: Client) -> Arc<Self> {
        Arc::new(Self { records, client })
    }

    async fn begin(&self, job: &Job) -> Result<TenantTx<'_>, BoxError> {
        Ok(self.records.db().begin_tenant(&job.tenant, job.binding()).await?)
    }

    /// Notes the step; `false` once the draft was stopped or is gone.
    async fn step(&self, job: &Job, id: Uuid, step: &str) -> Result<bool, BoxError> {
        let mut tx = self.begin(job).await?;
        let noted =
            sqlx::query("UPDATE report_draft SET step = $3 WHERE tenant_id = $1 AND id = $2 AND status = 'running'")
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .bind(step)
                .execute(tx.conn())
                .await?;
        tx.commit().await?;
        Ok(noted.rows_affected() == 1)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let started = Instant::now();
        let mut tx = self.begin(job).await?;
        // A second attempt finds its draft already `running`.
        let claimed: Option<Claimed> = sqlx::query_as(
            "UPDATE report_draft SET status = 'running' \
             WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running') \
             RETURNING id, user_id, content, \
             to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created",
        )
        .bind(tx.tenant().as_uuid())
        .bind(payload(job))
        .fetch_optional(tx.conn())
        .await?;
        let Some(claimed) = claimed else {
            // Stopped before it began, or gone.
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        tx.commit().await?;
        let done = async {
            let mut content = unsealed(&self.records, job.tenant.id(), claimed.id, &claimed.content).await?;
            let end = self.work(job, &claimed, &mut content, started).await?;
            Ok::<_, ApiError>((content, end))
        };
        let (mut content, end) = match done.await {
            Ok(done) => done,
            Err(error) if error.status().is_server_error() => return Ok(Outcome::Retry(error.code().to_owned())),
            // They may no longer sign in or write reports.
            Err(_) => {
                let mut tx = self.begin(job).await?;
                fail(&mut tx, claimed.id, Reason::AiOff).await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                ai::ended(Kind::Draft, Reason::AiOff.code(), started);
                return Ok(Outcome::Done);
            }
        };
        let (status, reason, fingerprint, wait) = match end {
            End::Made(made, fingerprint) => {
                let status = if made.questions.is_empty() {
                    "completed"
                } else {
                    "needsAnswer"
                };
                content.made = Some(made);
                (status, None, Some(fingerprint), None)
            }
            End::Failed(reason, asked) => {
                let fingerprint = asked.map(|(made, fingerprint)| {
                    content.made = Some(made);
                    fingerprint
                });
                ("failed", Some(reason), fingerprint, None)
            }
            End::Waits(after) => ("queued", None, None, Some(after)),
            End::Stopped => ("cancelled", None, None, None),
        };
        content.picked = content.picked.filter(|_| wait.is_some());
        let sealer = Sealer::of(self.records.engine(), job.tenant.id()).map_err(failed)?;
        sealer.ready().await.map_err(failed)?;
        let sealed = sealer
            .seal(REPORT_DRAFT, claimed.id, &serde_json::to_vec(&content)?)
            .map_err(failed)?;
        let mut tx = self.begin(job).await?;
        // One that was stopped meanwhile keeps nothing of the answer.
        let stored = sqlx::query(
            "UPDATE report_draft SET status = $3, reason = $4, fingerprint = $5, content = $6, step = NULL, \
             ended_at = CASE WHEN $3 = 'queued' THEN NULL ELSE now() END \
             WHERE tenant_id = $1 AND id = $2 AND status = 'running'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(claimed.id)
        .bind(status)
        .bind(reason.map(Reason::code))
        .bind(fingerprint)
        .bind(sealed)
        .execute(tx.conn())
        .await?;
        if let Some(after) = wait.filter(|_| stored.rows_affected() == 1) {
            ai::again(&mut tx, job, json!({"draft": claimed.id}), after).await?;
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        if wait.is_none() {
            ai::ended(Kind::Draft, reason.map_or(status, Reason::code), started);
        }
        Ok(Outcome::Done)
    }

    async fn work(
        &self,
        job: &Job,
        claimed: &Claimed,
        content: &mut Content,
        started: Instant,
    ) -> Result<End, ApiError> {
        let records = &self.records;
        let user = claimed.user_id;
        let view = records.settings().tenant(job.tenant.id()).await;
        let view = view.map_err(|error| ApiError::busy(&error.to_string()))?;
        let settings = Ai::of(&view);
        if !settings.on(Kind::Draft) {
            return Ok(End::Failed(Reason::AiOff, None));
        }
        let identity = match acting(records, job, user).await {
            Ok(acting) => acting.identity,
            Err(Unavailable::Busy(code)) => return Err(ApiError::busy(&code)),
            Err(Unavailable::Gone) => return Err(ApiError::forbidden("create", DRAFTS)),
        };
        let spent = Duration::from_millis(content.spent);
        let ends = tokio::time::Instant::now() + settings.seconds.saturating_sub(spent);
        let assignment = records.gate().bound(&identity).map(|(_, assignment)| assignment);

        // What the model may be sent, read as the person in one snapshot.
        let mut session = session(records, identity.clone(), user, view.clone(), DRAFTS).await?;
        let zone = match zone_of(&content.time_zone) {
            Some(zone) => (content.time_zone.clone(), zone),
            None => own_zone(&mut session.asks()).await?,
        };
        let leave_out = settings.leave_out_personal;
        let sent = match &content.base {
            None => Sent::default(),
            Some(base) => {
                let (checked, known) = facts::check(&mut session.asks(), &view, base, zone.clone()).await?;
                // Their access changed since they asked: its names are not theirs to send any more.
                if !checked.valid() || hides(&checked) {
                    return Ok(End::Failed(Reason::NotUnderstood, None));
                }
                Sent::of(base, &known, leave_out)
            }
        };
        let locale = session.asks().own("locale").await?;
        let locale = locale.unwrap_or_else(|| view.get_or(TENANT_LOCALE, "en-US".to_owned()));
        let (cards, known) = sources::catalog(&mut session.asks(), &view, zone.clone(), leave_out).await?;
        drop(session);
        let catalog = Catalog::new(cards);
        let present = content.base.as_ref().map(ask::collections).unwrap_or_default();
        let question = Question {
            text: &content.question,
            earlier: &content.earlier,
            locale: &locale,
            instructions: &settings.instructions,
        };

        let mut checks = Checks {
            handler: self,
            job,
            id: claimed.id,
            identity: &identity,
            user,
            view: &view,
            ends,
            picks: false,
            zone,
            sent: &sent,
            summaries: settings.on(Kind::Summary),
            questions: Vec::new(),
            made: None,
        };
        let max = settings.catalog_bytes;
        let cards = match (catalog.whole(max), &content.picked) {
            (Some(cards), _) => cards,
            (None, Some(picked)) => catalog.picked(picked, max),
            (None, None) => {
                // R22: names only, and once.
                let index = catalog.index(max);
                let variables = ask::variables(question, &index, &sent, &known);
                checks.picks = true;
                let answer = self
                    .call(job, claimed, PICK, &variables, &settings, 1, &mut checks)
                    .await;
                checks.picks = false;
                let picked = match answer {
                    Ok(client::Outcome::Done(done)) => catalog.named(&done.value, &present),
                    Ok(client::Outcome::Deferred(after)) => return Ok(waiting(claimed, content, after, started)),
                    Err(error) => return Ok(ended(&error, None)),
                };
                let cards = catalog.picked(&picked, max);
                content.picked = Some(picked);
                // With nothing chosen the names alone are enough to ask back.
                if cards.is_empty() { index } else { cards }
            }
        };
        let sources = named(&cards, &present);
        let question = Question {
            text: &content.question,
            earlier: &content.earlier,
            locale: &locale,
            instructions: &settings.instructions,
        };
        let variables = ask::variables(question, &cards, &sent, &known);
        let answer = self
            .call(
                job,
                claimed,
                DRAFT,
                &variables,
                &settings,
                settings.attempts,
                &mut checks,
            )
            .await;
        if let Ok(client::Outcome::Deferred(after)) = answer {
            return Ok(waiting(claimed, content, after, started));
        }
        let (made, questions) = (checks.made.take(), std::mem::take(&mut checks.questions));
        let mut made = match (&answer, made) {
            (Ok(_), Some(made)) => made,
            (Err(error), _) if Reason::of(error) == Reason::NotUnderstood && !questions.is_empty() => Made {
                questions,
                ..Made::default()
            },
            (Err(error), _) => return Ok(ended(error, None)),
            (Ok(_), None) => return Err(ApiError::internal(&"a draft was accepted without its check")),
        };
        made.personal_left_out = catalog.personal_left_out || sent.personal_left_out();
        made.sources = sources;
        let mut session: Session<'_, _> = super::session(records, identity.clone(), user, view.clone(), DRAFTS).await?;
        let fingerprint = access(&mut session, assignment, &made.sources).await?;
        Ok(match answer {
            Ok(_) => End::Made(made, fingerprint),
            Err(error) => ended(&error, Some((made, fingerprint))),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn call(
        &self,
        job: &Job,
        claimed: &Claimed,
        (prompt, version): (&str, i64),
        variables: &Value,
        settings: &Ai,
        attempts: u64,
        checks: &mut Checks<'_>,
    ) -> Result<client::Outcome, FlowError> {
        let deadline = checks.ends;
        let asked = client::Ask {
            purpose: Purpose::ReportDraft,
            tenant: &job.tenant,
            binding: job.binding(),
            who: Who {
                run: None,
                flow: None,
                actor: Some(claimed.user_id),
                call_id: claimed.id,
            },
            prompt: (prompt, Some(version)),
            model: Some(&settings.model),
            variables,
            parameters: &json!({}),
            tree: None,
            review: false,
            attempts: Some(attempts),
            deadline,
        };
        self.client.complete(&asked, checks).await
    }
}

/// The collections the cards name, their references' targets and those of the present definition.
fn named(cards: &[Value], present: &[String]) -> Vec<String> {
    let mut out: std::collections::BTreeSet<String> = present.iter().cloned().collect();
    for card in cards {
        out.extend(card["collection"].as_str().map(str::to_owned));
        let fields = card["fields"].as_array().into_iter().flatten();
        out.extend(fields.filter_map(|field| field["target"].as_str().map(str::to_owned)));
    }
    out.into_iter().collect()
}

/// A job whose turn has not come: later again, or the end once it waited too long (R17).
fn waiting(claimed: &Claimed, content: &mut Content, after: Duration, started: Instant) -> End {
    let created = claimed.created.parse().unwrap_or_else(|_| jiff::Timestamp::now());
    content.spent += u64::try_from(started.elapsed().as_millis()).unwrap_or(0);
    match ai::waits(created, after) {
        Some(after) => End::Waits(after),
        None => End::Failed(Reason::LimitReached, None),
    }
}

fn ended(error: &FlowError, asked: Option<(Made, Vec<u8>)>) -> End {
    if error.name == STOPPED {
        return End::Stopped;
    }
    tracing::debug!(error = %error.name, "a draft of a report has no answer");
    End::Failed(Reason::of(error), asked)
}

fn failed(error: ApiError) -> BoxError {
    error.code().to_owned().into()
}

impl Handler for DraftHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        let span = tracing::info_span!(ai::SPAN);
        kn_telemetry::tenant::record(&span, job.tenant.id().as_uuid());
        Box::pin(
            async move {
                self.attempt(job).await.unwrap_or_else(|error| {
                    tracing::warn!(job = %job.id, %error, "report draft: an attempt failed inside core");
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
            ai::ended(Kind::Draft, reason.code(), Instant::now());
            fail(tx, id, reason)
                .await
                .map_err(|error| kn_jobs::JobError::Invalid(format!("report draft give-up: {error}")))
        })
    }
}
