//! The queue kind `core.report.deliver` (kn-dev spec p11/06 R8 to R11, R15): one piece of work of the
//! workspace's runs, the one that waited longest first, and then itself again. **Security path.** The
//! job acts for nobody: who a message is read as stands on its row.
//!
//! What a job has in hand carries the job's id, so however the job ends, [`released`] finds it.
//! Nothing here is tried again by the queue: a row counts its own tries.

use std::sync::Arc;
use std::time::Duration;

use core_api::error::ApiError;
use core_modules::api::ModulesState;
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, NewJob, NodeContext, Outcome};
use kn_outbox::PendingReceipt;
use kn_settings::View;
use serde_json::{Value, json};
use sqlx::types::Json;
use uuid::Uuid;

use super::super::ai::Client;
use super::super::filing;
use super::form::Data;
use super::store::Schedule;
use super::terms::Request;
use super::{MAX_AT_ONCE, MAX_DELAY, opening, sending, settling};
use crate::documents::Documents;

/// The queue kind.
pub(crate) const KIND: &str = "core.report.deliver";
/// What may succeed later is tried this often (R15).
const TRIES: i32 = 3;
const AGAIN: Duration = Duration::from_secs(30);
/// How long a message waits for the hour's budget before it asks again (R20).
const BUDGET: Duration = Duration::from_mins(2);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The handler.
pub(crate) struct DeliverHandler {
    pub(super) documents: Documents,
    pub(super) client: Client,
    pub(super) modules: ModulesState,
    pub(super) tenants: TenantRegistry,
}

/// The run a job works on.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(super) struct Run {
    pub(super) id: Uuid,
    pub(super) schedule_id: Option<Uuid>,
    /// The flow it is of, by its sender.
    pub(super) sender_id: Option<Uuid>,
    pub(super) report_id: Uuid,
    pub(super) owner_id: Uuid,
    pub(super) node_id: Uuid,
    pub(super) assignment_id: Option<Uuid>,
    data: String,
    pub(super) agreed: Option<Vec<u8>>,
    pub(super) request: Option<Json<Request>>,
    pub(super) recipients: i32,
    opened: bool,
    /// Whether the clock began it, and not its owner.
    pub(super) timed: bool,
    /// Whether it began too long ago to send anything more (R20).
    pub(super) late: bool,
}

impl Run {
    pub(super) fn data(&self) -> Data {
        if self.data == "copy" { Data::Copy } else { Data::Own }
    }

    /// Whether `schedule` still says what this run began with: whose figures it sends and, for a copy,
    /// what its owner agreed to. What was read under other terms is not sent under new ones (R23).
    pub(super) fn is_of(&self, schedule: &Schedule) -> bool {
        self.data() == schedule.data() && (self.data() == Data::Own || self.agreed == schedule.confirmed)
    }
}

/// One message of a run.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(super) struct Delivery {
    pub(super) id: Uuid,
    pub(super) user_id: Option<Uuid>,
    pub(super) address: Option<String>,
    pub(super) chat: Option<String>,
    pub(super) node_id: Option<Uuid>,
    pub(super) assignment_id: Option<Uuid>,
    pub(super) prepared: bool,
}

/// What a job took.
enum Taken {
    Nothing,
    Open(Run),
    Send(Run, Delivery),
}

/// How a piece of work ended, when not by its own transaction.
pub(super) enum Failed {
    /// It may succeed later.
    Again(String),
    /// It would fail again.
    For(&'static str),
    /// The hour's budget is spent: no try was made.
    Budget,
}

impl From<ApiError> for Failed {
    fn from(error: ApiError) -> Self {
        if error.status().is_server_error() && error.code() != "QUERY_TIMEOUT" {
            Failed::Again(error.code().to_owned())
        } else {
            tracing::warn!(code = error.code(), "a report's message could not be made");
            Failed::For("broken")
        }
    }
}

impl From<sqlx::Error> for Failed {
    fn from(error: sqlx::Error) -> Self {
        Failed::Again(error.to_string())
    }
}

impl From<kn_db::DbError> for Failed {
    fn from(error: kn_db::DbError) -> Self {
        Failed::Again(error.to_string())
    }
}

impl From<kn_jobs::JobError> for Failed {
    fn from(error: kn_jobs::JobError) -> Self {
        Failed::Again(error.to_string())
    }
}

/// Whether the row `$row` is free for the job `$2`: no other job that still is has it, and it does
/// not wait.
macro_rules! free {
    ($row:literal) => {
        concat!(
            "(",
            $row,
            ".not_before IS NULL OR ",
            $row,
            ".not_before <= now()) AND (",
            $row,
            ".job_id IS NULL OR ",
            $row,
            ".job_id = $2 OR NOT EXISTS (SELECT 1 FROM job_queue q WHERE q.tenant_id = $1 AND q.id = ",
            $row,
            ".job_id))"
        )
    };
}

/// A run with something to do now: it is not opened, a message of it waits and none is in hand (a run
/// holds one place, R8), or nothing of it waits and it only has to be closed.
macro_rules! due {
    () => {
        concat!(
            "r.going AND CASE WHEN r.opened THEN (EXISTS (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 \
             AND d.run_id = r.id AND d.status = 'waiting' AND ",
            free!("d"),
            ") OR NOT EXISTS (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 AND d.run_id = r.id \
             AND d.status = 'waiting')) AND NOT EXISTS (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 AND d.run_id = r.id \
             AND d.status = 'waiting' AND d.job_id <> $2 AND EXISTS \
             (SELECT 1 FROM job_queue q WHERE q.tenant_id = $1 AND q.id = d.job_id)) ELSE ",
            free!("r"),
            " END"
        )
    };
}

fn most_at_once(view: &View) -> i64 {
    i64::try_from(view.u64_or(MAX_AT_ONCE, 1)).unwrap_or(1).max(1)
}

/// From here to its end, `tx` alone gives out the work of its workspace.
async fn lock(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('report-deliveries/' || $1::text, 0))")
        .bind(tx.tenant().as_uuid())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Whether a run stands while no job would go on with it: asked at every tick of every tenant.
pub(super) async fn stands(tx: &mut TenantTx<'_>) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM report_schedule_run WHERE tenant_id = $1 AND going) \
         AND NOT EXISTS (SELECT 1 FROM job_queue WHERE tenant_id = $1 AND kind = $2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(KIND)
    .fetch_one(tx.conn())
    .await
}

/// Sees to it that a job goes on with whatever is left: now, or when the first of it has waited
/// long enough. `ending` is the job that asks and is about to end.
pub(super) async fn ensure(tx: &mut TenantTx<'_>, view: &View, ending: Option<Uuid>) -> kn_jobs::Result<()> {
    lock(tx).await?;
    let tenant = tx.tenant().as_uuid();
    let ending = ending.unwrap_or_default();
    let due: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM report_schedule_run r WHERE r.tenant_id = $1 AND ",
        due!()
    ))
    .bind(tenant)
    .bind(ending)
    .fetch_one(tx.conn())
    .await?;
    let waits: Option<f64> = if due > 0 {
        Some(0.0)
    } else {
        sqlx::query_scalar(
            "SELECT extract(epoch FROM min(w.not_before) - now())::float8 FROM ( \
                 SELECT not_before FROM report_schedule_run WHERE tenant_id = $1 AND going AND NOT opened \
                 UNION ALL SELECT d.not_before FROM report_delivery d \
                 JOIN report_schedule_run r ON r.tenant_id = d.tenant_id AND r.id = d.run_id \
                 WHERE d.tenant_id = $1 AND r.going AND d.status = 'waiting') w \
             WHERE w.not_before > now()",
        )
        .bind(tenant)
        .fetch_one(tx.conn())
        .await?
    };
    let Some(waits) = waits else { return Ok(()) };
    // Jobs that will look at it by then: those at work do when they end.
    let there: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = $2 AND id <> $3 \
         AND run_at <= now() + make_interval(secs => $4::float8)",
    )
    .bind(tenant)
    .bind(KIND)
    .bind(ending)
    .bind(waits)
    .fetch_one(tx.conn())
    .await?;
    if there >= most_at_once(view).min(due.max(1)) {
        return Ok(());
    }
    let job = NewJob::new(KIND, json!({}))
        .with_policy(JobPolicy {
            max_attempts: 1,
            timeout: filing::policy(view).timeout + Duration::from_mins(2),
            backoff: AGAIN,
        })
        .after(Duration::from_secs_f64(waits.max(0.0)));
    let nobody = NodeContext::system(tx.tenant(), KIND);
    core_jobs::engine::queue().enqueue(tx, &nobody, job).await?;
    Ok(())
}

const RUN: &str = concat!(
    "UPDATE report_schedule_run u SET worked_at = now(), \
     job_id = CASE WHEN u.opened THEN u.job_id ELSE $2 END, \
     attempts = CASE WHEN u.opened THEN u.attempts ELSE u.attempts + 1 END \
     FROM (SELECT r.id FROM report_schedule_run r WHERE r.tenant_id = $1 AND ",
    due!(),
    " ORDER BY r.worked_at NULLS FIRST, r.created_at, r.id LIMIT 1) due \
     WHERE u.tenant_id = $1 AND u.id = due.id \
     RETURNING u.id, u.schedule_id, u.sender_id, u.report_id, u.owner_id, u.node_id, u.assignment_id, u.data, \
     u.agreed, u.request, u.recipients, u.opened, u.slot IS NOT NULL AS timed, \
     u.created_at + make_interval(mins => $3) < now() AS late"
);

/// The run `id` as it is now.
pub(super) async fn run_of(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Run>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, schedule_id, sender_id, report_id, owner_id, node_id, assignment_id, data, agreed, request, \
         recipients, opened, slot IS NOT NULL AS timed, false AS late \
         FROM report_schedule_run WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
}

const DELIVERY: &str = concat!(
    "UPDATE report_delivery u SET job_id = $2, attempts = u.attempts + 1 \
     FROM (SELECT d.id FROM report_delivery d WHERE d.tenant_id = $1 AND d.run_id = $3 AND d.status = 'waiting' AND ",
    free!("d"),
    " ORDER BY d.position LIMIT 1) due \
     WHERE u.tenant_id = $1 AND u.id = due.id \
     RETURNING u.id, u.user_id, u.address, u.chat, u.node_id, u.assignment_id, u.prepared"
);

async fn take(tx: &mut TenantTx<'_>, job: Uuid, view: &View) -> Result<Taken, sqlx::Error> {
    lock(tx).await?;
    let tenant = tx.tenant().as_uuid();
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue q WHERE q.tenant_id = $1 AND q.kind = $2 AND q.id <> $3 AND (EXISTS \
             (SELECT 1 FROM report_schedule_run r WHERE r.tenant_id = $1 AND r.job_id = q.id AND r.going AND NOT r.opened) \
         OR EXISTS (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 AND d.job_id = q.id AND d.status = 'waiting'))",
    )
    .bind(tenant)
    .bind(KIND)
    .bind(job)
    .fetch_one(tx.conn())
    .await?;
    if others >= most_at_once(view) {
        return Ok(Taken::Nothing);
    }
    let delay = i32::try_from(view.u64_or(MAX_DELAY, 120)).unwrap_or(i32::MAX);
    let run: Option<Run> = sqlx::query_as(RUN)
        .bind(tenant)
        .bind(job)
        .bind(delay)
        .fetch_optional(tx.conn())
        .await?;
    let Some(run) = run else {
        return Ok(Taken::Nothing);
    };
    if !run.opened {
        return Ok(Taken::Open(run));
    }
    let delivery: Option<Delivery> = sqlx::query_as(DELIVERY)
        .bind(tenant)
        .bind(job)
        .bind(run.id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(delivery.map_or(Taken::Nothing, |delivery| Taken::Send(run, delivery)))
}

/// Lets go of what `job` has in hand: for another try, or for good.
async fn released(tx: &mut TenantTx<'_>, job: Uuid, why: &Failed) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (tries, back, wait, reason) = match why {
        Failed::Again(_) => (TRIES, 0, AGAIN, "broken"),
        Failed::For(reason) => (0, 0, AGAIN, *reason),
        Failed::Budget => (i32::MAX, 1, BUDGET, "late"),
    };
    let wait = wait.as_secs_f64();
    sqlx::query(
        "UPDATE report_schedule_run SET job_id = NULL, \
         attempts = attempts - $4, not_before = now() + make_interval(secs => $5::float8 * greatest(attempts, 1)), \
         status = CASE WHEN attempts >= $3 THEN 'failed' ELSE status END, opened = attempts >= $3 \
         WHERE tenant_id = $1 AND job_id = $2 AND going AND NOT opened",
    )
    .bind(tenant)
    .bind(job)
    .bind(tries)
    .bind(back)
    .bind(wait)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE report_delivery SET job_id = NULL, \
         attempts = attempts - $4, not_before = now() + make_interval(secs => $5::float8 * greatest(attempts, 1)), \
         status = CASE WHEN attempts >= $3 THEN 'failed' ELSE status END, \
         reason = CASE WHEN attempts >= $3 THEN $6 ELSE reason END \
         WHERE tenant_id = $1 AND job_id = $2 AND status = 'waiting'",
    )
    .bind(tenant)
    .bind(job)
    .bind(tries)
    .bind(back)
    .bind(wait)
    .bind(reason)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// How one message ended.
pub(super) struct Ended {
    pub(super) status: &'static str,
    pub(super) reason: Option<&'static str>,
    /// `[{channel, status}]` as kn-notify answered.
    pub(super) channels: Value,
    pub(super) notification: Option<Uuid>,
}

impl Ended {
    /// Nothing was sent, because of `reason`.
    pub(super) fn not_sent(reason: &'static str) -> Ended {
        Ended {
            status: "notSent",
            reason: Some(reason),
            channels: json!([]),
            notification: None,
        }
    }

    pub(super) fn failed(reason: &'static str) -> Ended {
        Ended {
            status: "failed",
            ..Ended::not_sent(reason)
        }
    }
}

/// Records how `delivery` ended.
pub(super) async fn ended(tx: &mut TenantTx<'_>, delivery: Uuid, ended: &Ended) -> Result<(), sqlx::Error> {
    super::metrics::delivered(ended.status, ended.reason);
    sqlx::query(
        "UPDATE report_delivery SET status = $3, reason = $4, channels = $5, notification_id = $6, job_id = NULL, \
         not_before = NULL WHERE tenant_id = $1 AND id = $2 AND status = 'waiting'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(delivery)
    .bind(ended.status)
    .bind(ended.reason)
    .bind(&ended.channels)
    .bind(ended.notification)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// What follows from work that was done: a run with nothing left to do is over, its owner learns no
/// more than that their own message is (R13), and the next job is queued.
pub(super) async fn onward(
    documents: &Documents,
    tx: &mut TenantTx<'_>,
    view: &View,
    job: Uuid,
) -> Result<Vec<PendingReceipt>, Failed> {
    let tenant = tx.tenant().as_uuid();
    // The owner's own message is the first. Once it is no longer waited for, the run says `done`.
    sqlx::query(
        "UPDATE report_schedule_run r SET status = 'done' \
         WHERE r.tenant_id = $1 AND r.going AND r.opened AND r.status = 'running' AND r.data = 'own' \
         AND NOT EXISTS (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 AND d.run_id = r.id \
             AND d.user_id = r.owner_id AND d.status = 'waiting')",
    )
    .bind(tenant)
    .execute(tx.conn())
    .await?;
    let over: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE report_schedule_run r SET going = false, \
         status = CASE WHEN r.status = 'running' THEN 'done' ELSE r.status END \
         WHERE r.tenant_id = $1 AND r.going AND r.opened \
         AND NOT EXISTS (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 AND d.run_id = r.id \
             AND d.status = 'waiting') RETURNING r.id",
    )
    .bind(tenant)
    .fetch_all(tx.conn())
    .await?;
    let mut pending = Vec::new();
    for run in over {
        pending.extend(settling::over(documents, tx, run).await?);
    }
    ensure(tx, view, Some(job)).await?;
    Ok(pending)
}

impl DeliverHandler {
    /// The handler over the documents' state, the one model client and the modules.
    pub(crate) fn new(
        documents: Documents,
        client: Client,
        modules: ModulesState,
        tenants: TenantRegistry,
    ) -> Arc<Self> {
        Arc::new(Self {
            documents,
            client,
            modules,
            tenants,
        })
    }

    /// The workspace's own transaction, for the rows of a run. No record is read in it.
    pub(super) async fn begin(&self, job: &Job) -> Result<TenantTx<'_>, kn_db::DbError> {
        let binding = NodeBinding::root("kn-core:reports/schedules");
        self.documents.records.db().begin_tenant(&job.tenant, binding).await
    }

    /// Ends `job` with what its transaction wrote, and lets the next one go.
    pub(super) async fn end(
        &self,
        job: &Job,
        mut tx: TenantTx<'_>,
        view: &View,
        mut pending: Vec<PendingReceipt>,
    ) -> Result<(), Failed> {
        pending.extend(onward(&self.documents, &mut tx, view, job.id).await?);
        job.complete(&mut tx).await?;
        let committed = self.documents.emitter.outbox().commit(tx, pending).await;
        committed.map_err(|error| Failed::Again(error.to_string()))?;
        core_jobs::engine::queue().wake();
        Ok(())
    }

    async fn attempt(&self, job: &Job) -> Result<(), BoxError> {
        let view = self.documents.records.settings().tenant(job.tenant.id()).await?;
        let taken = {
            let mut tx = self.begin(job).await?;
            let taken = take(&mut tx, job.id, &view).await?;
            tx.commit().await?;
            taken
        };
        let worked = match &taken {
            Taken::Nothing => {
                let tx = self.begin(job).await?;
                self.end(job, tx, &view, Vec::new()).await
            }
            Taken::Open(run) => opening::open(self, job, &view, run).await,
            Taken::Send(run, delivery) => sending::send(self, job, &view, run, delivery).await,
        };
        let Err(why) = worked else { return Ok(()) };
        if let Failed::Again(error) = &why {
            tracing::warn!(%error, "a report's message: a try failed");
        }
        let mut tx = self.begin(job).await?;
        released(&mut tx, job.id, &why).await?;
        match self.end(job, tx, &view, Vec::new()).await {
            Ok(()) => Ok(()),
            Err(Failed::Again(error)) => Err(error.into()),
            Err(_) => Err("a report's message could not be let go".into()),
        }
    }
}

impl Handler for DeliverHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, %error, "a report's message: the job failed inside core");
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
            // One that ran out of time would again (R15).
            let failed = match why {
                GiveUp::TimedOut => Failed::For("broken"),
                _ => Failed::Again(format!("{why:?}")),
            };
            released(tx, job.id, &failed).await?;
            let view = self.documents.records.settings().tenant(tx.tenant()).await;
            let view = view.map_err(|error| kn_jobs::JobError::Invalid(error.to_string()))?;
            // The clock sees to runs that are over, and to what is left, when this cannot.
            ensure(tx, &view, Some(job.id)).await
        })
    }
}
