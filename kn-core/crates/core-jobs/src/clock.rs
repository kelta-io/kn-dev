//! One clock for every table with a cron (kn-dev spec p11/06 R5; specs p3/01 R3–R7, p10/20 R22–R24):
//! which slots of a row are due, which one runs, which were missed, fall on a day off or come while
//! the last run is still going, and when the next one is. A [`Timetable`] says where the rows are and
//! what a slot does there. `scheduled_job` is one ([`crate::scheduler`]); a second table brings its
//! statements and its runs, never its own reading of a cron.

use std::time::Duration;

use core_calendars::pg::PgStore;
use core_calendars::slots::{Effective, OnNonWorkingDay, effective, local_date};
use core_calendars::{Evaluator, Limits};
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::{Db, NodeBinding, TenantScope, TenantTx};
use kn_settings::Settings;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use crate::cron::{self, Cron};
use crate::scheduler::Pass;

/// Rows one tenant's pass takes; the rest wait for the next tick.
const ROWS_PER_PASS: i64 = 100;
/// Slots one row's pass walks before it stops counting.
const MAX_SLOTS: usize = 10_000;
/// Rows one transaction of a calendar's rescan recomputes.
const RESCAN_BATCH: i64 = 100;

/// The statements of one table: `id`, `tenant_id`, `active`, `cron`, `time_zone`, `calendar`,
/// `on_non_working_day` and `next_run_at`, and the columns only this table has.
#[derive(Clone, Copy, Debug)]
pub struct Statements {
    /// The due rows, locked; binds the tenant and the most rows.
    pub due: &'static str,
    /// Moves one row's next slot; binds the tenant, the row and the slot in microseconds.
    pub set_next: &'static str,
    /// The active rows that follow a calendar or one below it; binds the tenant, the calendar, the
    /// last row seen and the most rows.
    pub followers: &'static str,
}

/// The [`Statements`] of `$table`, whose rows also have `$columns`.
#[macro_export]
macro_rules! timetable_statements {
    ($table:literal, $columns:literal) => {
        $crate::clock::Statements {
            due: concat!(
                "SELECT id, cron, time_zone, calendar, on_non_working_day, ",
                "(extract(epoch FROM next_run_at) * 1000000)::bigint AS next_run_us, ",
                $columns,
                " FROM ",
                $table,
                " WHERE tenant_id = $1 AND active AND (next_run_at IS NULL OR next_run_at <= now()) ",
                "ORDER BY next_run_at NULLS FIRST, id LIMIT $2 FOR UPDATE SKIP LOCKED"
            ),
            set_next: concat!(
                "UPDATE ",
                $table,
                " SET next_run_at = timestamptz 'epoch' + $3::bigint * interval '1 microsecond' ",
                "WHERE tenant_id = $1 AND id = $2"
            ),
            followers: concat!(
                "WITH RECURSIVE below(id) AS (",
                "SELECT id FROM calendar WHERE tenant_id = $1 AND id = $2 ",
                "UNION ALL ",
                "SELECT c.id FROM calendar c JOIN below b ON c.parent_id = b.id WHERE c.tenant_id = $1) ",
                "SELECT j.id, j.cron, j.time_zone, j.calendar, j.on_non_working_day, NULL::bigint AS next_run_us ",
                "FROM ",
                $table,
                " j JOIN calendar c ON c.tenant_id = j.tenant_id AND c.key = j.calendar ",
                "WHERE j.tenant_id = $1 AND j.active AND j.on_non_working_day <> 'run' ",
                "AND c.id IN (SELECT id FROM below) AND j.id > $3 ",
                "ORDER BY j.id LIMIT $4 FOR UPDATE OF j SKIP LOCKED"
            ),
        }
    };
}

/// When a row runs.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Slots {
    /// The row.
    pub id: Uuid,
    /// Its cron.
    pub cron: String,
    /// The zone the cron is read in.
    pub time_zone: String,
    calendar: Option<String>,
    on_non_working_day: String,
    next_run_us: Option<i64>,
}

impl Slots {
    /// The calendar's key and what a day off does, for a row that follows one (p10/20 R21).
    fn follows(&self) -> Option<(&str, OnNonWorkingDay)> {
        let mode = OnNonWorkingDay::parse(&self.on_non_working_day)?;
        let key = self.calendar.as_deref()?;
        (mode != OnNonWorkingDay::Run).then_some((key, mode))
    }

    fn next(&self) -> Option<Timestamp> {
        self.next_run_us.and_then(|us| Timestamp::from_microsecond(us).ok())
    }
}

/// Why a slot did not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// It was due while nothing looked, and a later one stands for it.
    Missed,
    /// The last run is still going.
    Overlap,
    /// The calendar says nobody works that day.
    NonWorkingDay,
}

/// A table with a cron.
pub trait Timetable: Send + Sync + 'static {
    /// A due row: its [`Slots`] and what else a run needs.
    type Row: for<'r> sqlx::FromRow<'r, PgRow> + AsRef<Slots> + Send + Sync + Unpin;

    /// Its statements ([`timetable_statements!`](crate::timetable_statements)).
    const STATEMENTS: Statements;
    /// What the logs call a row.
    const NAME: &'static str;

    /// Whether a slot that was missed is left out, and not made up for by one run of the latest.
    fn leaves_missed(&self, _row: &Self::Row) -> bool {
        false
    }

    /// Whether a slot is left out while the last run is still going.
    fn leaves_overlap(&self, _row: &Self::Row) -> bool {
        true
    }

    /// Whether a run of `row` is still going.
    fn in_progress<'a>(&'a self, tx: &'a mut TenantTx<'_>, row: &'a Self::Row) -> BoxFuture<'a, kn_jobs::Result<bool>>;

    /// Starts the run of `slot`; `false` when it ended at once.
    fn start<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a Self::Row,
        slot: Timestamp,
    ) -> BoxFuture<'a, kn_jobs::Result<bool>>;

    /// Records that `slot` did not run.
    fn skip<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a Self::Row,
        slot: Timestamp,
        why: Skipped,
    ) -> BoxFuture<'a, kn_jobs::Result<()>>;

    /// Records that the calendar has no answer for `slot`, as `detail` says (p10/20 R22).
    fn undefined<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a Self::Row,
        slot: Timestamp,
        detail: &'a str,
    ) -> BoxFuture<'a, kn_jobs::Result<()>>;

    /// What else a tick does for this table, due rows or none: work that lost its job goes on here
    /// (kn-dev spec p11/06 R8). Asked at every tick of every tenant, so it costs one statement.
    fn upkeep<'a>(&'a self, _tx: &'a mut TenantTx<'_>) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// A [`Timetable`] as the scheduler and the calendars' rescan hold it.
pub trait Clocked: Send + Sync {
    /// One pass over `tenant`'s due rows, in one `TenantTx`.
    fn tick<'a>(&'a self, clock: &'a Clock, tenant: &'a TenantScope) -> BoxFuture<'a, kn_jobs::Result<Pass>>;

    /// Moves the next slot of up to one batch of the rows after `after` that follow `calendar`; the
    /// last row seen, `None` when there is none left.
    fn rescan<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        limits: Limits,
        calendar: Uuid,
        after: Uuid,
    ) -> BoxFuture<'a, Result<Option<Uuid>, sqlx::Error>>;
}

/// What a pass needs beside its table.
#[derive(Clone)]
pub struct Clock {
    pub(crate) db: Db,
    pub(crate) settings: Settings,
    /// How late a slot still counts as on time.
    pub(crate) grace: Duration,
}

/// What is due of a row's slots up to now.
struct Due<'a, T: Timetable> {
    table: &'a T,
    row: &'a T::Row,
    now: Timestamp,
    grace: Duration,
}

impl<T: Timetable> Clocked for T {
    fn tick<'a>(&'a self, clock: &'a Clock, tenant: &'a TenantScope) -> BoxFuture<'a, kn_jobs::Result<Pass>> {
        Box::pin(async move {
            let mut tx = clock
                .db
                .begin_tenant(tenant, NodeBinding::root("core-jobs:scheduler"))
                .await?;
            let now_us: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
                .fetch_one(tx.conn())
                .await?;
            let rows: Vec<T::Row> = sqlx::query_as(T::STATEMENTS.due)
                .bind(tenant.id().as_uuid())
                .bind(ROWS_PER_PASS)
                .fetch_all(tx.conn())
                .await?;
            let mut pass = Pass::default();
            for row in &rows {
                let due = Due {
                    table: self,
                    row,
                    now: Timestamp::from_microsecond(now_us).unwrap_or(Timestamp::UNIX_EPOCH),
                    grace: clock.grace,
                };
                pass += due.pass(&mut tx, &clock.settings).await?;
            }
            self.upkeep(&mut tx).await?;
            tx.commit().await?;
            Ok(pass)
        })
    }

    fn rescan<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        limits: Limits,
        calendar: Uuid,
        after: Uuid,
    ) -> BoxFuture<'a, Result<Option<Uuid>, sqlx::Error>> {
        Box::pin(async move {
            let rows: Vec<Slots> = sqlx::query_as(T::STATEMENTS.followers)
                .bind(tx.tenant().as_uuid())
                .bind(calendar)
                .bind(after)
                .bind(RESCAN_BATCH)
                .fetch_all(tx.conn())
                .await?;
            let now = Timestamp::now();
            for row in &rows {
                let (Ok(schedule), Ok(zone), Some((key, mode))) =
                    (Cron::parse(&row.cron), cron::zone(&row.time_zone), row.follows())
                else {
                    continue;
                };
                let Some(start) = schedule.next_after(now, &zone) else {
                    continue;
                };
                let events = calendar_events(tx, limits, key, mode, &schedule, &zone, start, now).await?;
                let Some(events) = events else { continue };
                let next = events.iter().map(|(at, _)| *at).find(|at| *at > now);
                set_next::<T>(tx, row.id, next).await?;
            }
            let full = i64::try_from(rows.len()).unwrap_or(0) >= RESCAN_BATCH;
            Ok(rows.last().filter(|_| full).map(|row| row.id))
        })
    }
}

impl<T: Timetable> Due<'_, T> {
    async fn pass(&self, tx: &mut TenantTx<'_>, settings: &Settings) -> kn_jobs::Result<Pass> {
        let (slots, now) = (self.row.as_ref(), self.now);
        let in_an_hour = now.checked_add(jiff::SignedDuration::from_hours(1)).ok();
        let schedule = Cron::parse(&slots.cron).and_then(|c| cron::zone(&slots.time_zone).map(|z| (c, z)));
        let Ok((schedule, zone)) = schedule else {
            // Saved valid, now refused (a zone left the database): try again in an hour.
            tracing::warn!(row = %slots.id, cron = %slots.cron, zone = %slots.time_zone, "the schedule of a {} is invalid", T::NAME);
            set_next::<T>(tx, slots.id, in_an_hour).await?;
            return Ok(Pass::default());
        };
        let Some(first) = slots.next() else {
            set_next::<T>(tx, slots.id, schedule.next_after(now, &zone)).await?;
            return Ok(Pass {
                scheduled: 1,
                ..Pass::default()
            });
        };
        let Some((key, mode)) = slots.follows() else {
            // Every slot from the stored one up to now.
            let mut due = vec![first];
            while due.len() < MAX_SLOTS {
                match schedule.next_after(*due.last().unwrap_or(&first), &zone) {
                    Some(slot) if slot <= now => due.push(slot),
                    _ => break,
                }
            }
            let pass = self.settle(tx, &due).await?;
            set_next::<T>(tx, slots.id, schedule.next_after(now, &zone)).await?;
            return Ok(pass);
        };
        // A row that follows a calendar (p10/20 R22, R23, R24): each cron slot becomes an effect (run,
        // shifted run, skip, undefined), one run per local date, and the calendar is read again here,
        // at the slot's due time, which is the authority.
        let limits = Limits::of(settings, tx.tenant()).await;
        let Some(events) = calendar_events(tx, limits, key, mode, &schedule, &zone, first, now).await? else {
            tracing::warn!(row = %slots.id, calendar = %key, "the calendar of a {} cannot be read", T::NAME);
            set_next::<T>(tx, slots.id, in_an_hour).await?;
            return Ok(Pass::default());
        };
        let mut pass = Pass::default();
        let mut runs: Vec<Timestamp> = Vec::new();
        for (at, effect) in events.iter().filter(|(at, _)| *at <= now) {
            match effect {
                Effective::Run(_) => runs.push(*at),
                Effective::Skip => {
                    self.table.skip(tx, self.row, *at, Skipped::NonWorkingDay).await?;
                    pass.skipped += 1;
                }
                Effective::Undefined => {
                    let detail = format!("no rule of calendar {key} covers {}", local_date(&zone, *at));
                    self.table.undefined(tx, self.row, *at, &detail).await?;
                    pass.skipped += 1;
                }
            }
        }
        pass += self.settle(tx, &runs).await?;
        let next = events.iter().map(|(at, _)| *at).find(|at| *at > now);
        set_next::<T>(tx, slots.id, next).await?;
        Ok(pass)
    }

    /// Runs the latest of the slots `due`, or says why it does not run.
    async fn settle(&self, tx: &mut TenantTx<'_>, due: &[Timestamp]) -> kn_jobs::Result<Pass> {
        let mut pass = Pass::default();
        let Some((&latest, before)) = due.split_last() else {
            return Ok(pass);
        };
        let on_time = self.now.duration_since(latest).unsigned_abs() <= self.grace;
        let leaves = self.table.leaves_missed(self.row);
        let run = on_time || !leaves;
        if leaves && let Some(missed) = if run { before.last().copied() } else { Some(latest) } {
            self.table.skip(tx, self.row, missed, Skipped::Missed).await?;
            pass.skipped += 1;
        }
        if run {
            if self.table.leaves_overlap(self.row) && self.table.in_progress(tx, self.row).await? {
                self.table.skip(tx, self.row, latest, Skipped::Overlap).await?;
                pass.skipped += 1;
            } else if self.table.start(tx, self.row, latest).await? {
                pass.queued += 1;
            }
        }
        Ok(pass)
    }
}

async fn set_next<T: Timetable>(tx: &mut TenantTx<'_>, id: Uuid, next: Option<Timestamp>) -> Result<(), sqlx::Error> {
    sqlx::query(T::STATEMENTS.set_next)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(next.map(Timestamp::as_microsecond))
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The effects of the cron slots from `first` on, the ones due by `now` and the next after it,
/// sorted by the time each takes effect, one run per local date (R22, R23). `None` when the
/// calendar cannot be read.
#[allow(clippy::too_many_arguments)]
pub async fn calendar_events(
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
