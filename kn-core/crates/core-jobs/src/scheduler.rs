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

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use kn_config::Live;
use kn_db::{Db, TenantScope, TenantTx};
use kn_jobs::{JobQueue, NewJob};
use kn_settings::Settings;
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::catalog::{self, RUN_KIND};
use core_calendars::pg::PgStore;
use core_calendars::slots::{Effective, OnNonWorkingDay, effective, local_date};
use core_calendars::{Evaluator, Limits};

use crate::cron::{self, Cron};
use crate::run::timeout_ceiling;

/// The tick.
pub const TICK_KEY: &str = "jobs.scheduler.tick-seconds";
/// Rows one tenant's pass takes; the rest wait for the next tick.
const ROWS_PER_PASS: i64 = 100;
/// Slots one row's pass walks before it stops counting.
const MAX_SLOTS: usize = 10_000;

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
}

/// A due row.
struct Due {
    id: Uuid,
    job_type: String,
    cron: String,
    time_zone: String,
    overlap: String,
    missed_runs: String,
    timeout_seconds: Option<i32>,
    next_run_us: Option<i64>,
    /// The calendar's key and what a non-working day does (kn-dev spec p10/20 R21).
    calendar: Option<(String, OnNonWorkingDay)>,
}

type DueRow = (
    Uuid,
    String,
    String,
    String,
    String,
    String,
    Option<i32>,
    Option<i64>,
    Option<String>,
    String,
);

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
        Self {
            db,
            tenants,
            settings,
            queue,
            tick,
        }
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

    /// One pass over `tenant`'s due rows, in one `TenantTx`.
    pub async fn tick_tenant(&self, tenant: &TenantScope) -> kn_jobs::Result<Pass> {
        let ceiling = timeout_ceiling(&self.settings, tenant.id()).await;
        let grace = self.tick.get() * 2;
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-jobs:scheduler"))
            .await?;
        let now_us: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
            .fetch_one(tx.conn())
            .await?;
        let now = Timestamp::from_microsecond(now_us).unwrap_or(Timestamp::UNIX_EPOCH);
        let rows: Vec<DueRow> = sqlx::query_as(
            "SELECT id, job_type, cron, time_zone, overlap, missed_runs, timeout_seconds, \
                    (extract(epoch FROM next_run_at) * 1000000)::bigint, calendar, on_non_working_day \
             FROM scheduled_job \
             WHERE tenant_id = $1 AND active AND (next_run_at IS NULL OR next_run_at <= now()) \
             ORDER BY next_run_at NULLS FIRST, id LIMIT $2 FOR UPDATE SKIP LOCKED",
        )
        .bind(tenant.id().as_uuid())
        .bind(ROWS_PER_PASS)
        .fetch_all(tx.conn())
        .await?;
        let mut pass = Pass::default();
        for (
            id,
            job_type,
            cron,
            time_zone,
            overlap,
            missed_runs,
            timeout_seconds,
            next_run_us,
            calendar,
            on_non_working,
        ) in rows
        {
            let calendar = calendar
                .zip(OnNonWorkingDay::parse(&on_non_working))
                .filter(|(_, mode)| *mode != OnNonWorkingDay::Run);
            let due = Due {
                id,
                job_type,
                cron,
                time_zone,
                overlap,
                missed_runs,
                timeout_seconds,
                next_run_us,
                calendar,
            };
            pass += self.slot(&mut tx, &due, now, grace, ceiling).await?;
        }
        tx.commit().await?;
        Ok(pass)
    }

    async fn slot(
        &self,
        tx: &mut TenantTx<'_>,
        due: &Due,
        now: Timestamp,
        grace: Duration,
        ceiling: Duration,
    ) -> kn_jobs::Result<Pass> {
        let mut pass = Pass::default();
        let schedule = Cron::parse(&due.cron).and_then(|c| cron::zone(&due.time_zone).map(|z| (c, z)));
        let Ok((schedule, zone)) = schedule else {
            // Saved valid, now refused (a zone left the database): try again in an hour.
            tracing::warn!(job = %due.id, cron = %due.cron, zone = %due.time_zone, "a scheduled job's schedule is invalid");
            set_next(tx, due.id, now.checked_add(jiff::SignedDuration::from_hours(1)).ok()).await?;
            return Ok(pass);
        };
        let Some(first) = due.next_run_us.and_then(|us| Timestamp::from_microsecond(us).ok()) else {
            set_next(tx, due.id, schedule.next_after(now, &zone)).await?;
            pass.scheduled += 1;
            return Ok(pass);
        };
        // Every slot from the stored one up to now.
        let mut slots = vec![first];
        while slots.len() < MAX_SLOTS {
            match schedule.next_after(*slots.last().unwrap_or(&first), &zone) {
                Some(slot) if slot <= now => slots.push(slot),
                _ => break,
            }
        }
        if due.calendar.is_some() {
            return self.calendar_slot(tx, due, now, grace, ceiling, &schedule, &zone).await;
        }
        let latest = *slots.last().unwrap_or(&first);
        let on_time = now.duration_since(latest).unsigned_abs() <= grace;
        let (run, missed) = match due.missed_runs.as_str() {
            "skip" if on_time => (Some(latest), slots.len() > 1),
            "skip" => (None, true),
            _ => (Some(latest), false),
        };
        if missed {
            let newest_missed = if run.is_some() { slots[slots.len() - 2] } else { latest };
            skipped(tx, due, newest_missed, "MISSED").await?;
            pass.skipped += 1;
        }
        if let Some(slot) = run {
            if due.overlap == "skip" && in_progress(tx, due.id).await? {
                skipped(tx, due, slot, "OVERLAP").await?;
                pass.skipped += 1;
            } else if self.queue_run(tx, due, slot, ceiling).await? {
                pass.queued += 1;
            }
        }
        set_next(tx, due.id, schedule.next_after(now, &zone)).await?;
        Ok(pass)
    }

    /// A job that follows a calendar (kn-dev spec p10/20 R22, R23, R24): each cron slot becomes an
    /// effect (run, shifted run, skip, undefined), one run per local date, and the calendar is read
    /// again here, at the slot's due time, which is the authority.
    #[allow(clippy::too_many_arguments)]
    async fn calendar_slot(
        &self,
        tx: &mut TenantTx<'_>,
        due: &Due,
        now: Timestamp,
        grace: Duration,
        ceiling: Duration,
        schedule: &Cron,
        zone: &jiff::tz::TimeZone,
    ) -> kn_jobs::Result<Pass> {
        let mut pass = Pass::default();
        let Some((key, mode)) = due.calendar.clone() else {
            return Ok(pass);
        };
        let first = due
            .next_run_us
            .and_then(|us| Timestamp::from_microsecond(us).ok())
            .unwrap_or(now);
        let limits = Limits::of(&self.settings, tx.tenant()).await;
        let Some(events) = calendar_events(tx, limits, &key, mode, schedule, zone, first, now).await? else {
            tracing::warn!(job = %due.id, calendar = %key, "a scheduled job's calendar cannot be read");
            set_next(tx, due.id, now.checked_add(jiff::SignedDuration::from_hours(1)).ok()).await?;
            return Ok(pass);
        };
        let next = events.iter().map(|(at, _)| *at).find(|at| *at > now);
        let mut runs: Vec<Timestamp> = Vec::new();
        for (at, effect) in events.iter().filter(|(at, _)| *at <= now) {
            match effect {
                Effective::Run(_) => runs.push(*at),
                Effective::Skip => {
                    skipped(tx, due, *at, "NON_WORKING_DAY").await?;
                    pass.skipped += 1;
                }
                Effective::Undefined => {
                    let id = Uuid::now_v7();
                    insert_run(tx, id, due, *at, "QUEUED", None).await?;
                    let detail = format!("no rule of calendar {key} covers {}", local_date(zone, *at));
                    crate::run::finish(tx, id, crate::run::Finish::failed("CALENDAR_NOT_DEFINED", &detail)).await?;
                    pass.skipped += 1;
                }
            }
        }
        if let Some(&latest) = runs.last() {
            let on_time = now.duration_since(latest).unsigned_abs() <= grace;
            let (run, missed) = match due.missed_runs.as_str() {
                "skip" if on_time => (Some(latest), runs.len() > 1),
                "skip" => (None, true),
                _ => (Some(latest), false),
            };
            if missed {
                let newest_missed = if run.is_some() { runs[runs.len() - 2] } else { latest };
                skipped(tx, due, newest_missed, "MISSED").await?;
                pass.skipped += 1;
            }
            if let Some(slot) = run {
                if due.overlap == "skip" && in_progress(tx, due.id).await? {
                    skipped(tx, due, slot, "OVERLAP").await?;
                    pass.skipped += 1;
                } else if self.queue_run(tx, due, slot, ceiling).await? {
                    pass.queued += 1;
                }
            }
        }
        set_next(tx, due.id, next).await?;
        Ok(pass)
    }

    /// Inserts a `QUEUED` run of `slot` and its queue job. `false` when the type is gone (the run
    /// is recorded `FAILED` `TARGET_MISSING`, R8).
    async fn queue_run(
        &self,
        tx: &mut TenantTx<'_>,
        due: &Due,
        slot: Timestamp,
        ceiling: Duration,
    ) -> kn_jobs::Result<bool> {
        let tenant = tx.tenant();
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

async fn set_next(tx: &mut TenantTx<'_>, id: Uuid, next: Option<Timestamp>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE scheduled_job SET next_run_at = timestamptz 'epoch' + $3::bigint * interval '1 microsecond' \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(next.map(Timestamp::as_microsecond))
    .execute(tx.conn())
    .await?;
    Ok(())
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

/// The effects of the cron slots from `first` on, the ones due by `now` and the next after it,
/// sorted by the time each takes effect, one run per local date (R22, R23). `None` when the
/// calendar cannot be read.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn calendar_events(
    tx: &mut TenantTx<'_>,
    limits: Limits,
    key: &str,
    mode: OnNonWorkingDay,
    schedule: &Cron,
    zone: &jiff::tz::TimeZone,
    first: Timestamp,
    now: Timestamp,
) -> Result<Option<Vec<(Timestamp, Effective)>>, sqlx::Error> {
    let mut events: Vec<(Timestamp, Effective)> = Vec::new();
    {
        let mut evaluator = Evaluator::new(PgStore::new(tx), limits);
        let Ok(chain) = evaluator.chain(key).await else {
            return Ok(None);
        };
        let mut cron_slot = first;
        let mut floor = None;
        let mut beyond = 0;
        for _ in 0..MAX_SLOTS {
            let effect = effective(&mut evaluator, &chain, mode, zone, cron_slot, floor)
                .await
                .unwrap_or(Effective::Undefined);
            let at = match effect {
                Effective::Run(at) => at,
                Effective::Skip | Effective::Undefined => cron_slot,
            };
            events.push((at, effect));
            floor = Some(local_date(zone, cron_slot));
            if cron_slot > now {
                beyond += 1;
                if beyond > 2 {
                    break;
                }
            }
            match schedule.next_after(cron_slot, zone) {
                Some(next) => cron_slot = next,
                None => break,
            }
        }
    }
    // One run per local date: the earliest effective time wins (R23).
    events.sort_by_key(|(at, _)| *at);
    let mut dates = std::collections::HashSet::new();
    events.retain(|(at, effect)| match effect {
        Effective::Run(_) => dates.insert(local_date(zone, *at)),
        _ => true,
    });
    Ok(Some(events))
}

async fn insert_run(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    due: &Due,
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
    .bind(due.id)
    .bind(&due.job_type)
    .bind(slot.as_microsecond())
    .bind(status)
    .bind(reason)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A final `SKIPPED` run of `slot`.
async fn skipped(tx: &mut TenantTx<'_>, due: &Due, slot: Timestamp, reason: &str) -> Result<(), sqlx::Error> {
    let id = Uuid::now_v7();
    insert_run(tx, id, due, slot, "QUEUED", Some(reason)).await?;
    crate::run::finish(tx, id, crate::run::Finish::skipped()).await
}
