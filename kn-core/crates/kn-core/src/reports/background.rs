//! The queue kind `core.report.run` (kn-dev spec p11/02 R27, R28): a saved report run while nobody
//! waits. **Security path.** It runs as the person who asked, bound where they worked, with the
//! access they have when it starts, and asks again whether they may open the report. Its result is
//! sealed for them alone.

use std::sync::Arc;
use std::time::Duration;

use core_api::Gate as _;
use core_api::error::ApiError;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, Outcome};
use kn_settings::View;
use serde_json::{Map, Value};
use sqlx::types::Json;
use uuid::Uuid;

use super::facts::Cost;
use super::runs::{Finished, ended, fingerprint, finish, status_of};
use super::{Definition, Records, measured, ready, rules, zone_of};
use crate::calculations::acting::{Unavailable, acting};
use crate::form_documents::seal::{REPORT_RESULT, Sealer};

/// The queue kind.
pub(crate) const KIND: &str = "core.report.run";
const MAX_SECONDS: &str = "reports.max-background-seconds";
const KEEP_HOURS: &str = "reports.results.retention-hours";
/// How often a run under way asks whether it was stopped.
const STOPPED_EVERY: Duration = Duration::from_secs(2);
/// What a run may take beyond its statements: the checks before them, and the sealing after.
const AROUND: Duration = Duration::from_secs(60);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

fn max_time(view: &View) -> Duration {
    Duration::from_secs(view.u64_or(MAX_SECONDS, 300))
}

/// How the queue treats one run. A report that failed twice would fail again.
pub(super) fn policy(view: &View) -> JobPolicy {
    JobPolicy {
        max_attempts: 2,
        backoff: Duration::from_secs(5),
        timeout: max_time(view) + AROUND,
    }
}

/// The handler.
pub(crate) struct RunHandler {
    records: Records,
}

/// A run this attempt took.
#[derive(sqlx::FromRow)]
struct Claimed {
    id: Uuid,
    report_id: Uuid,
    user_id: Uuid,
    parameters: Json<Map<String, Value>>,
    request: Option<Json<Asked>>,
}

/// `report_run.request`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    time_zone: String,
    datasets: Option<Vec<String>>,
}

/// What a finished run stores.
struct Done {
    status: &'static str,
    datasets: Value,
    hash: String,
    fingerprint: Vec<u8>,
    sealed: Vec<u8>,
    keep_hours: i32,
    cost: Cost,
}

fn payload(job: &Job) -> Option<Uuid> {
    job.payload.get("run")?.as_str()?.parse().ok()
}

/// Ends the run `id` as failed, when it has not ended.
async fn fail(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE report_run SET status = 'failed', request = NULL, updated_at = now(), \
         duration_ms = least(extract(epoch FROM now() - started_at) * 1000, 2147483647)::int \
         WHERE tenant_id = $1 AND id = $2 AND status IN ('queued', 'running')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

impl RunHandler {
    /// The handler over the record routes' state.
    pub(crate) fn new(records: Records) -> Arc<Self> {
        Arc::new(Self { records })
    }

    async fn begin(&self, job: &Job) -> Result<TenantTx<'_>, BoxError> {
        Ok(self.records.db().begin_tenant(&job.tenant, job.binding()).await?)
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let mut tx = self.begin(job).await?;
        // A second attempt finds its run already `running`.
        let claimed: Option<Claimed> = sqlx::query_as(
            "UPDATE report_run SET status = 'running', started_at = coalesce(started_at, now()), updated_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND mode = 'background' AND status IN ('queued', 'running') \
             RETURNING id, report_id, user_id, parameters, request",
        )
        .bind(tx.tenant().as_uuid())
        .bind(payload(job))
        .fetch_optional(tx.conn())
        .await?;
        let Some(claimed) = claimed else {
            // Stopped before it began, or its report is gone.
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        tx.commit().await?;
        let work = measured(job.tenant.id(), async {
            let done = self.work(job, &claimed).await?;
            let timed_out = done.status == status_of(true);
            Ok((done, timed_out))
        });
        let done = tokio::select! {
            done = work => Some(done),
            () = self.stopped(job, claimed.id) => None,
        };
        let mut tx = self.begin(job).await?;
        match done {
            None => {}
            Some(Ok(done)) => store(&mut tx, claimed.id, done).await?,
            Some(Err(error)) if error.status().is_server_error() => return Ok(Outcome::Retry(error.code().to_owned())),
            Some(Err(_)) => fail(&mut tx, claimed.id).await?,
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(Outcome::Done)
    }

    /// Returns once the run `id` was stopped.
    async fn stopped(&self, job: &Job, id: Uuid) {
        loop {
            tokio::time::sleep(STOPPED_EVERY).await;
            let asked = async {
                let mut tx = self.begin(job).await?;
                let running: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM report_run WHERE tenant_id = $1 AND id = $2 AND status = 'running')",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_one(tx.conn())
                .await?;
                Ok::<_, BoxError>(running)
            };
            // One that cannot be asked runs on: its end asks again.
            if matches!(asked.await, Ok(false)) {
                return;
            }
        }
    }

    async fn work(&self, job: &Job, run: &Claimed) -> Result<Done, ApiError> {
        let records = &self.records;
        let tenant = job.tenant.id();
        let asked = run
            .request
            .as_ref()
            .ok_or_else(|| ApiError::internal(&"a background report run without its request"))?;
        let view = records
            .settings()
            .tenant(tenant)
            .await
            .map_err(|error| ApiError::busy(&error.to_string()))?;
        let identity = match acting(records, job, run.user_id).await {
            Ok(acting) => acting.identity,
            Err(Unavailable::Busy(code)) => return Err(ApiError::busy(&code)),
            Err(Unavailable::Gone) => return Err(ApiError::forbidden("create", rules::RUNS)),
        };
        let ends = tokio::time::Instant::now() + max_time(&view);
        let assignment = records.gate().bound(&identity).map(|(_, assignment)| assignment);
        let zone = zone_of(&asked.time_zone).map(|zone| (asked.time_zone.clone(), zone));
        let report = Definition::Saved(run.report_id);
        let mut ready = ready(records, identity, run.user_id, &view, report, zone, rules::RUNS).await?;
        let fingerprint = fingerprint(&mut ready, assignment).await?;
        let Finished { ran, hash, cost, .. } =
            finish(ready, &run.parameters, asked.datasets.as_deref(), ends, None).await?;
        let sealer = Sealer::of(records.engine(), tenant)?;
        let sealed = sealer
            .sealed(REPORT_RESULT, run.id, ran.result.to_string().as_bytes())
            .await?;
        Ok(Done {
            status: status_of(ran.timed_out),
            datasets: ended(&ran.result),
            hash,
            fingerprint,
            sealed,
            keep_hours: i32::try_from(view.u64_or(KEEP_HOURS, 24)).unwrap_or(i32::MAX),
            cost,
        })
    }
}

/// Stores the result of the run `id`, unless it was stopped or failed meanwhile.
async fn store(tx: &mut TenantTx<'_>, id: Uuid, done: Done) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let ended = sqlx::query(
        "UPDATE report_run SET status = $3, datasets = $4, definition_hash = $5, request = NULL, updated_at = now(), \
         duration_ms = least(extract(epoch FROM now() - started_at) * 1000, 2147483647)::int, \
         result_until = now() + make_interval(hours => $6), database_ms = $7, rows_read = $8 \
         WHERE tenant_id = $1 AND id = $2 AND status = 'running'",
    )
    .bind(tenant)
    .bind(id)
    .bind(done.status)
    .bind(Json(done.datasets))
    .bind(done.hash)
    .bind(done.keep_hours)
    .bind(done.cost.database_ms())
    .bind(done.cost.rows_read())
    .execute(tx.conn())
    .await?;
    if ended.rows_affected() == 1 {
        sqlx::query(
            "INSERT INTO report_run_result (id, tenant_id, result, fingerprint, expires_at) \
             SELECT id, tenant_id, $3, $4, result_until FROM report_run WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant)
        .bind(id)
        .bind(done.sealed)
        .bind(done.fingerprint)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

impl Handler for RunHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            self.attempt(job).await.unwrap_or_else(|error| {
                tracing::warn!(job = %job.id, %error, "report run: an attempt failed inside core");
                Outcome::Retry("INTERNAL_ERROR".to_owned())
            })
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        _why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some(id) = payload(job) else { return Ok(()) };
            fail(tx, id)
                .await
                .map_err(|error| kn_jobs::JobError::Invalid(format!("report run give-up: {error}")))
        })
    }
}
