//! The `core.calendar.rescan` queue job (kn-dev spec p10/20 R24): after a write to a calendar,
//! its rules or its days, recompute `nextRunAt` for the active scheduled jobs that follow that
//! calendar or a descendant, in batches, one `TenantTx` each. A rescan that loses a race leaves a
//! stale `nextRunAt` for at most one tick: the scheduler checks the calendar again at the slot's
//! due time, which is the authority.

use core_calendars::Limits;
use core_calendars::rescan::KIND;
use core_calendars::slots::OnNonWorkingDay;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::{Db, NodeBinding, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_settings::Settings;
use uuid::Uuid;

use crate::cron::{self, Cron};
use crate::scheduler::calendar_events;

/// The queue kind of the rescan.
pub const RESCAN_KIND: &str = KIND;
/// Jobs one transaction recomputes.
const BATCH: i64 = 100;

/// The handler of [`RESCAN_KIND`].
pub struct Rescan {
    db: Db,
    settings: Settings,
}

impl Rescan {
    /// The handler over `db`.
    pub fn new(db: Db, settings: Settings) -> Self {
        Self { db, settings }
    }

    async fn attempt(&self, job: &Job) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some(calendar) = job
            .payload
            .get("calendar")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            return Ok(());
        };
        let mut after = Uuid::nil();
        loop {
            let mut tx = self
                .db
                .begin_tenant(&job.tenant, NodeBinding::root("core-jobs:calendar-rescan"))
                .await?;
            let limits = Limits::of(&self.settings, tx.tenant()).await;
            let rows: Vec<(Uuid, String, String, String, String)> = sqlx::query_as(
                "WITH RECURSIVE below(id) AS (\
                    SELECT id FROM calendar WHERE tenant_id = $1 AND id = $2 \
                    UNION ALL \
                    SELECT c.id FROM calendar c JOIN below b ON c.parent_id = b.id WHERE c.tenant_id = $1) \
                 SELECT j.id, j.cron, j.time_zone, j.calendar, j.on_non_working_day \
                 FROM scheduled_job j JOIN calendar c ON c.tenant_id = j.tenant_id AND c.key = j.calendar \
                 WHERE j.tenant_id = $1 AND j.active AND j.on_non_working_day <> 'run' \
                   AND c.id IN (SELECT id FROM below) AND j.id > $3 \
                 ORDER BY j.id LIMIT $4 FOR UPDATE OF j SKIP LOCKED",
            )
            .bind(tx.tenant().as_uuid())
            .bind(calendar)
            .bind(after)
            .bind(BATCH)
            .fetch_all(tx.conn())
            .await?;
            let last = i64::try_from(rows.len()).unwrap_or(BATCH) < BATCH;
            let now = Timestamp::now();
            for (id, expression, zone, key, mode) in rows {
                after = id;
                let (Ok(schedule), Ok(zone), Some(mode)) = (
                    Cron::parse(&expression),
                    cron::zone(&zone),
                    OnNonWorkingDay::parse(&mode),
                ) else {
                    continue;
                };
                let Some(start) = schedule.next_after(now, &zone) else {
                    continue;
                };
                let Some(events) = calendar_events(&mut tx, limits, &key, mode, &schedule, &zone, start, now).await?
                else {
                    continue;
                };
                let next = events.iter().map(|(at, _)| *at).find(|at| *at > now);
                set_next(&mut tx, id, next).await?;
            }
            if last {
                job.complete(&mut tx).await?;
            }
            tx.commit().await?;
            if last {
                return Ok(());
            }
        }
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

impl Handler for Rescan {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "calendar rescan: an attempt failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The scheduler corrects each slot at its due time anyway (R24).
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "calendar rescan: the queue gave up");
            Ok(())
        })
    }
}
