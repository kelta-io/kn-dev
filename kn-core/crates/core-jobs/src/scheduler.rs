//! The scheduler (spec p3/01 R3–R7, C6, C7): every `jobs.scheduler.tick-seconds` it walks the
//! routable tenants, one `TenantTx` each, takes the active scheduled jobs whose next slot is due
//! (`FOR UPDATE SKIP LOCKED`, so two schedulers never take one row), turns the due slots into
//! runs and queue jobs, and moves the next slot, all in that transaction: a slot runs at most
//! once (R3).
//!
//! - Missed slots (`missedRuns`): `once` collapses every due slot into one run of the latest
//!   (R5); `skip` runs a slot due within the grace (two ticks) and records the older ones as one
//!   `SKIPPED` run with reason `MISSED` (C6).
//! - Overlap (`overlap`): `skip` records a slot due while the job has a `QUEUED` or `RUNNING` run
//!   as a `SKIPPED` run with reason `OVERLAP`; `allow` queues it (C7).
//! - A row without a next slot (seeded by a package, or saved before its type's engine arrived)
//!   gets one from now; nothing runs for it this tick.
//!
//! The scheduler writes `job_run` rows and the scheduler's columns of `scheduled_job` directly:
//! they are not config (C17), so no history, no record event and no `updatedAt` change.
//!
//! Which slot runs is [`crate::clock`]'s, over every table with a cron; this module walks the tenants
//! and says what a slot of `scheduled_job` does.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::Live;
use kn_db::{Db, TenantScope, TenantTx};
use kn_jobs::{JobQueue, NewJob};
use kn_settings::Settings;
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::catalog::{self, RUN_KIND};
use crate::clock::{Clock, Clocked, Skipped, Slots, Statements, Timetable};
use crate::run::timeout_ceiling;
use crate::timetable_statements;

pub use crate::clock::calendar_events;

/// The tick.
pub const TICK_KEY: &str = "jobs.scheduler.tick-seconds";

/// The tenants the scheduler walks.
pub trait Tenants: Send + Sync {
    /// Every tenant that answers requests now.
    fn routable(&self) -> Vec<TenantScope>;
}

impl Tenants for core_tenancy::TenantRegistry {
    fn routable(&self) -> Vec<TenantScope> {
        self.snapshot().routable().map(|t| t.scope()).collect()
    }
}

/// The scheduler.
#[derive(Clone)]
pub struct Scheduler {
    db: Db,
    tenants: Arc<dyn Tenants>,
    settings: Settings,
    queue: JobQueue,
    tick: Live<Duration>,
    tables: Vec<Arc<dyn Clocked>>,
}

/// What one pass did, for tests and logs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// Runs queued.
    pub queued: usize,
    /// Runs recorded as `SKIPPED`.
    pub skipped: usize,
    /// Rows given their first next slot.
    pub scheduled: usize,
}

impl std::ops::AddAssign for Pass {
    fn add_assign(&mut self, other: Self) {
        self.queued += other.queued;
        self.skipped += other.skipped;
        self.scheduled += other.scheduled;
    }
}

impl Scheduler {
    /// The scheduler over `db`, enqueueing on `queue`.
    pub fn new(db: Db, tenants: Arc<dyn Tenants>, settings: Settings, queue: JobQueue) -> Self {
        let live = settings.live_platform();
        let tick = Live::from_fn(move || Duration::from_secs(live.get().u64_or(TICK_KEY, 5).clamp(1, 60)));
        let jobs = Jobs::new(settings.clone(), queue.clone());
        Self {
            db,
            tenants,
            settings,
            queue,
            tick,
            tables: vec![Arc::new(jobs)],
        }
    }

    /// The same, over `table` too (kn-dev spec p11/06 R5).
    #[must_use]
    pub fn with_table(mut self, table: Arc<dyn Clocked>) -> Self {
        self.tables.push(table);
        self
    }

    /// Ticks until `cancel`.
    pub async fn run(self, cancel: CancellationToken) {
        loop {
            match self.tick().await {
                Ok(pass) if pass != Pass::default() => tracing::debug!(?pass, "scheduler pass"),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "scheduler pass failed"),
            }
            tokio::select! {
                () = cancel.cancelled() => return,
                () = tokio::time::sleep(self.tick.get()) => {}
            }
        }
    }

    /// One pass over every routable tenant.
    pub async fn tick(&self) -> kn_jobs::Result<Pass> {
        let mut total = Pass::default();
        for tenant in self.tenants.routable() {
            match self.tick_tenant(&tenant).await {
                Ok(pass) => total += pass,
                Err(e) => tracing::warn!(tenant = %tenant.id(), error = %e, "scheduler pass of a tenant failed"),
            }
        }
        if total.queued > 0 {
            self.queue.wake();
        }
        Ok(total)
    }

    /// One pass over `tenant`'s due rows, in one `TenantTx` per table. A table that fails leaves the
    /// others their pass.
    pub async fn tick_tenant(&self, tenant: &TenantScope) -> kn_jobs::Result<Pass> {
        let clock = Clock {
            db: self.db.clone(),
            settings: self.settings.clone(),
            grace: self.tick.get() * 2,
        };
        let mut total = Pass::default();
        let mut failed = None;
        for table in &self.tables {
            match table.tick(&clock, tenant).await {
                Ok(pass) => total += pass,
                Err(error) => failed = Some(error),
            }
        }
        match failed {
            Some(error) if total == Pass::default() => Err(error),
            Some(error) => {
                tracing::warn!(tenant = %tenant.id(), error = %error, "scheduler pass of a table failed");
                Ok(total)
            }
            None => Ok(total),
        }
    }
}

/// A row of `scheduled_job`.
#[derive(sqlx::FromRow)]
pub struct JobRow {
    #[sqlx(flatten)]
    slots: Slots,
    job_type: String,
    overlap: String,
    missed_runs: String,
    timeout_seconds: Option<i32>,
}

impl AsRef<Slots> for JobRow {
    fn as_ref(&self) -> &Slots {
        &self.slots
    }
}

/// `scheduled_job` on the clock.
pub struct Jobs {
    settings: Settings,
    queue: JobQueue,
}

impl Jobs {
    /// The table, for what moves its slots and starts nothing.
    pub(crate) fn new(settings: Settings, queue: JobQueue) -> Self {
        Self { settings, queue }
    }

    /// Inserts a `QUEUED` run of `slot` and its queue job. `false` when the type is gone (the run
    /// is recorded `FAILED` `TARGET_MISSING`, R8).
    async fn queue_run(&self, tx: &mut TenantTx<'_>, due: &JobRow, slot: Timestamp) -> kn_jobs::Result<bool> {
        let tenant = tx.tenant();
        let ceiling = timeout_ceiling(&self.settings, tenant).await;
        let ty = catalog::find(tx.conn(), tenant, &due.job_type).await?;
        let run_id = Uuid::now_v7();
        insert_run(tx, run_id, due, slot, "QUEUED", None).await?;
        let Some(ty) = ty else {
            let detail = format!("job type {} is not in the catalog", due.job_type);
            crate::run::finish(tx, run_id, crate::run::Finish::failed("TARGET_MISSING", &detail)).await?;
            return Ok(false);
        };
        let row_timeout = due
            .timeout_seconds
            .and_then(|s| u64::try_from(s).ok())
            .map(Duration::from_secs);
        let job = NewJob::new(RUN_KIND, json!({ "runId": run_id })).with_policy(ty.policy(row_timeout, ceiling));
        // Kn-dev spec p9/06 R21: a scheduled job runs at the root (a fan-out starts its node runs).
        let system = kn_jobs::NodeContext::system(tenant, "core.job-run");
        self.queue.enqueue(tx, &system, job).await?;
        Ok(true)
    }
}

impl Timetable for Jobs {
    type Row = JobRow;

    const STATEMENTS: Statements =
        timetable_statements!("scheduled_job", "job_type, overlap, missed_runs, timeout_seconds");
    const NAME: &'static str = "scheduled job";

    fn leaves_missed(&self, row: &JobRow) -> bool {
        row.missed_runs == "skip"
    }

    fn leaves_overlap(&self, row: &JobRow) -> bool {
        row.overlap == "skip"
    }

    fn in_progress<'a>(&'a self, tx: &'a mut TenantTx<'_>, row: &'a JobRow) -> BoxFuture<'a, kn_jobs::Result<bool>> {
        Box::pin(async move { Ok(in_progress(tx, row.slots.id).await?) })
    }

    fn start<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a JobRow,
        slot: Timestamp,
    ) -> BoxFuture<'a, kn_jobs::Result<bool>> {
        Box::pin(self.queue_run(tx, row, slot))
    }

    /// A final `SKIPPED` run of `slot`.
    fn skip<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a JobRow,
        slot: Timestamp,
        why: Skipped,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        let reason = match why {
            Skipped::Missed => "MISSED",
            Skipped::Overlap => "OVERLAP",
            Skipped::NonWorkingDay => "NON_WORKING_DAY",
        };
        Box::pin(async move {
            let id = Uuid::now_v7();
            insert_run(tx, id, row, slot, "QUEUED", Some(reason)).await?;
            Ok(crate::run::finish(tx, id, crate::run::Finish::skipped()).await?)
        })
    }

    fn undefined<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a JobRow,
        slot: Timestamp,
        detail: &'a str,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let id = Uuid::now_v7();
            insert_run(tx, id, row, slot, "QUEUED", None).await?;
            let failed = crate::run::Finish::failed("CALENDAR_NOT_DEFINED", detail);
            Ok(crate::run::finish(tx, id, failed).await?)
        })
    }
}

async fn in_progress(tx: &mut TenantTx<'_>, job: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM job_run WHERE tenant_id = $1 AND scheduled_job_id = $2 \
                        AND status IN ('QUEUED', 'RUNNING'))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(job)
    .fetch_one(tx.conn())
    .await
}

async fn insert_run(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    due: &JobRow,
    slot: Timestamp,
    status: &str,
    reason: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO job_run (id, tenant_id, scheduled_job_id, job_type, trigger, due_at, status, reason, \
                              attempts, queued_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'SCHEDULE', timestamptz 'epoch' + $5::bigint * interval '1 microsecond', \
                 $6, $7, 0, now(), now())",
    )
    .bind(id)
    .bind(tx.tenant().as_uuid())
    .bind(due.slots.id)
    .bind(&due.job_type)
    .bind(slot.as_microsecond())
    .bind(status)
    .bind(reason)
    .execute(tx.conn())
    .await?;
    Ok(())
}
