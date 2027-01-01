//! The hooks this slice binds in `kn_core::wiring::bind` (spec p10/20):
//!
//! - `calendars` validator: `timeZoneUnknown` (R1), `calendarDepth` (R3), and `CALENDAR_CYCLE`
//!   (R3), both under a per-tenant advisory lock so two concurrent parent writes cannot close a
//!   loop between them.
//! - `calendar-rules` validator: `workDays` is a non-empty set of ISO weekdays (R5).
//! - `period-schedules` and `cutoff-rules` validators: `anchorInvalid` (R8, R9) and the schedule
//!   a cutoff rule names exists in the calendar's chain (R9).
//! - `calendars` delete guard: `IN_USE` while a child, row or scheduled job refers to it (R1).

use std::collections::HashSet;
use std::sync::Arc;

use core_metadata::hooks::{
    DeleteGuard, EffectHook, HookContext, HooksBuilder, PreLockHook, PreLocked, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::civil::Date;
use kn_db::TenantTx;
use kn_jobs::JobQueue;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::model::{Schedule, Unit};
use crate::{Limits, periods, tz};

/// The collections, by name.
pub const CALENDARS: &str = "calendars";
/// `calendar-rules`.
pub const CALENDAR_RULES: &str = "calendar-rules";
/// `calendar-days`.
pub const CALENDAR_DAYS: &str = "calendar-days";
/// `scheduled-jobs`.
pub const SCHEDULED_JOBS: &str = "scheduled-jobs";
/// `period-schedules`.
pub const PERIOD_SCHEDULES: &str = "period-schedules";
/// `cutoff-rules`.
pub const CUTOFF_RULES: &str = "cutoff-rules";

/// `409`: the parent chain loops.
pub const CALENDAR_CYCLE: &str = "CALENDAR_CYCLE";
/// `409`: something still refers to the calendar.
pub const IN_USE: &str = "IN_USE";

/// Binds every calendar hook on `builder`.
pub fn bind(builder: HooksBuilder, settings: &Settings, queue: JobQueue) -> HooksBuilder {
    let settings = Arc::new(settings.clone());
    let rescan = Arc::new(Rescan { queue });
    builder
        .pre_lock(CALENDARS, "chain-lock", Arc::new(ChainLock))
        .validator(SCHEDULED_JOBS, "calendar", Arc::new(JobCalendar))
        .effect(
            CALENDARS,
            "rescan",
            Arc::new(Rescan {
                queue: rescan.queue.clone(),
            }),
        )
        .effect(CALENDAR_RULES, "rescan", rescan.clone())
        .effect(CALENDAR_DAYS, "rescan", rescan)
        .validator(CALENDARS, "zone-and-parent", Arc::new(CalendarRules { settings }))
        .validator(CALENDAR_RULES, "work-days", Arc::new(WorkDays))
        .validator(PERIOD_SCHEDULES, "anchor", Arc::new(ScheduleRules))
        .validator(CUTOFF_RULES, "anchor-and-schedule", Arc::new(CutoffRules))
        .delete_guard(CALENDARS, "in-use", Arc::new(InUse))
}

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

fn date_of(record: &Record, field: &str) -> Option<Date> {
    text(record, field).and_then(|d| d.parse().ok())
}

fn internal(what: &'static str) -> impl Fn(sqlx::Error) -> WriteError {
    move |e| WriteError::Internal(format!("{what}: {e}"))
}

fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Option<&'t mut TenantTx<'db>> {
    match tx {
        Tx::Tenant(t) => Some(t),
        Tx::PlatformFor(..) | Tx::Platform(_) => None,
    }
}

struct CalendarRules {
    settings: Arc<Settings>,
}

impl ValidatorHook for CalendarRules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = Vec::new();
            if let Some(zone) = text(after, "timeZone")
                && tz::zone(zone).is_none()
            {
                errors.push(FieldError::new(
                    "timeZone",
                    "timeZoneUnknown",
                    format!("{zone} is not an IANA time zone"),
                ));
            }
            let Some(parent) = id_of(after, "parent") else {
                return Ok(errors);
            };
            let Some(tx) = tenant_tx(tx) else { return Ok(errors) };
            let tenant = tx.tenant();
            // The lock is taken again here (the pre-lock hook took it before the row's own lock
            // on an update): it is the same advisory lock, so this is free, and a create takes it
            // here.
            chain_lock(tx).await?;
            let limits = Limits::of(&self.settings, tenant).await;
            let own = id_of(after, "id");
            // The ancestors, nearest first, then how long the chain below this row is.
            let mut seen: HashSet<Uuid> = own.into_iter().collect();
            let mut next = Some(parent);
            let mut depth = 1_u32;
            while let Some(id) = next {
                if !seen.insert(id) {
                    return Err(WriteError::Conflict {
                        code: CALENDAR_CYCLE,
                        detail: "the parent chain would loop back to this calendar".into(),
                        meta: Map::new(),
                    });
                }
                depth += 1;
                next = sqlx::query_scalar::<_, Option<Uuid>>(
                    "SELECT parent_id FROM calendar WHERE tenant_id = $1 AND id = $2",
                )
                .bind(tenant.as_uuid())
                .bind(id)
                .fetch_optional(tx.conn())
                .await
                .map_err(internal("calendar chain"))?
                .flatten();
            }
            // The deepest descendant below this row adds to the chain it joins.
            let below = match own {
                Some(own) => descendants_depth(tx, own).await?,
                None => 0,
            };
            if depth + below > limits.max_depth {
                errors.push(FieldError::new(
                    "parent",
                    "calendarDepth",
                    format!(
                        "the chain would be {} calendars; the limit is {}",
                        depth + below,
                        limits.max_depth
                    ),
                ));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// The longest chain of children below `id`, `0` for a leaf.
async fn descendants_depth(tx: &mut TenantTx<'_>, id: Uuid) -> Result<u32, WriteError> {
    let depth: Option<i32> = sqlx::query_scalar(
        "WITH RECURSIVE below(id, depth) AS (\
            SELECT id, 1 FROM calendar WHERE tenant_id = $1 AND parent_id = $2 \
            UNION ALL \
            SELECT c.id, b.depth + 1 FROM calendar c JOIN below b ON c.parent_id = b.id \
            WHERE c.tenant_id = $1 AND b.depth < 64) \
         SELECT max(depth) FROM below",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_one(tx.conn())
    .await
    .map_err(internal("calendar descendants"))?;
    Ok(depth.and_then(|d| u32::try_from(d).ok()).unwrap_or(0))
}

struct WorkDays;

impl ValidatorHook for WorkDays {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(days) = after.get("workDays").and_then(Value::as_array) else {
                return Ok(Vec::new());
            };
            let mut errors = Vec::new();
            let mut seen = HashSet::new();
            let mut repeated = false;
            for day in days {
                match day.as_u64() {
                    Some(d @ 1..=7) => repeated |= !seen.insert(d),
                    _ => errors.push(FieldError::new(
                        "workDays",
                        "maxValue",
                        "a work day is an ISO weekday, 1 (Monday) to 7 (Sunday)",
                    )),
                }
            }
            if repeated {
                errors.push(FieldError::new("workDays", "uniqueItems", "a weekday is named once"));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

fn schedule_of(record: &Record) -> Option<Schedule> {
    Some(Schedule {
        calendar: Uuid::nil(),
        key: text(record, "key")?.to_owned(),
        from: date_of(record, "effectiveFrom")?,
        to: date_of(record, "effectiveTo"),
        unit: Unit::parse(text(record, "unit")?)?,
        every: i32::try_from(record.get("every").and_then(Value::as_i64).unwrap_or(1)).ok()?,
        anchor: date_of(record, "anchorDate")?,
        days_of_month: record
            .get("daysOfMonth")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_u64().and_then(|d| u8::try_from(d).ok()))
            .collect(),
    })
}

struct ScheduleRules;

impl ValidatorHook for ScheduleRules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(schedule) = schedule_of(after) else {
                return Ok(Vec::new());
            };
            Ok(match periods::check(&schedule) {
                Ok(()) => Vec::new(),
                Err(invalid) => vec![FieldError::new("anchorDate", "anchorInvalid", invalid.0)],
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct CutoffRules;

impl ValidatorHook for CutoffRules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let schedule = text(after, "schedule").filter(|s| !s.is_empty());
            let anchor = text(after, "anchor");
            let mut errors = Vec::new();
            match (anchor, schedule) {
                (Some("reference-date"), Some(_)) => errors.push(FieldError::new(
                    "anchor",
                    "anchorInvalid",
                    "reference-date takes no schedule",
                )),
                (Some("period-start" | "period-end"), None) => errors.push(FieldError::new(
                    "anchor",
                    "anchorInvalid",
                    "period-start and period-end need a schedule",
                )),
                _ => {}
            }
            if let (Some(key), Some(calendar)) = (schedule, id_of(after, "calendar"))
                && let Some(tx) = tenant_tx(tx)
                && !schedule_in_chain(tx, calendar, key).await?
            {
                errors.push(FieldError::new(
                    "schedule",
                    "reference",
                    format!("no period schedule {key} in this calendar or its parents"),
                ));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

async fn schedule_in_chain(tx: &mut TenantTx<'_>, calendar: Uuid, key: &str) -> Result<bool, WriteError> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain(id, depth) AS (\
            SELECT id, 1 FROM calendar WHERE tenant_id = $1 AND id = $2 \
            UNION ALL \
            SELECT c.parent_id, chain.depth + 1 FROM calendar c JOIN chain ON c.id = chain.id \
            WHERE c.tenant_id = $1 AND c.parent_id IS NOT NULL AND chain.depth < 64) \
         SELECT EXISTS (SELECT 1 FROM period_schedule s JOIN chain ON s.calendar_id = chain.id \
                        WHERE s.tenant_id = $1 AND s.key = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(calendar)
    .bind(key)
    .fetch_one(tx.conn())
    .await
    .map_err(internal("schedule in chain"))
}

struct InUse;

impl DeleteGuard for InUse {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(id) = id_of(record, "id") else { return Ok(()) };
            let Some(key) = text(record, "key").map(str::to_owned) else {
                return Ok(());
            };
            let Some(tx) = tenant_tx(tx) else { return Ok(()) };
            let tenant = tx.tenant().as_uuid();
            // Child calendars, rules, days, schedules and cutoff rules count as one use each.
            let owned: i64 = sqlx::query_scalar(
                "SELECT (SELECT count(*) FROM calendar WHERE tenant_id = $1 AND parent_id = $2) \
                      + (SELECT count(*) FROM calendar_rule WHERE tenant_id = $1 AND calendar_id = $2) \
                      + (SELECT count(*) FROM calendar_day WHERE tenant_id = $1 AND calendar_id = $2) \
                      + (SELECT count(*) FROM period_schedule WHERE tenant_id = $1 AND calendar_id = $2) \
                      + (SELECT count(*) FROM cutoff_rule WHERE tenant_id = $1 AND calendar_id = $2)",
            )
            .bind(tenant)
            .bind(id)
            .fetch_one(tx.conn())
            .await
            .map_err(internal("calendar rows"))?;
            let jobs: i64 =
                sqlx::query_scalar("SELECT count(*) FROM scheduled_job WHERE tenant_id = $1 AND calendar = $2")
                    .bind(tenant)
                    .bind(&key)
                    .fetch_one(tx.conn())
                    .await
                    .map_err(internal("calendar jobs"))?;
            // Kn-dev spec p11/06 R5: a report's schedule follows one too.
            let reports: i64 =
                sqlx::query_scalar("SELECT count(*) FROM report_schedule WHERE tenant_id = $1 AND calendar = $2")
                    .bind(tenant)
                    .bind(&key)
                    .fetch_one(tx.conn())
                    .await
                    .map_err(internal("calendar report schedules"))?;
            if owned == 0 && jobs == 0 && reports == 0 {
                return Ok(());
            }
            let mut meta = Map::new();
            meta.insert("rows".into(), json!(owned));
            meta.insert("scheduledJobs".into(), json!(jobs));
            meta.insert("reportSchedules".into(), json!(reports));
            Err(WriteError::Conflict {
                code: IN_USE,
                detail: format!(
                    "the calendar is still used by {owned} row(s), {jobs} scheduled job(s) and {reports} report schedule(s)"
                ),
                meta,
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, CALENDARS, &["key"])
    }
}

/// R24: the write's own transaction carries the rescan job.
struct Rescan {
    queue: JobQueue,
}

impl EffectHook for Rescan {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(tx) = tenant_tx(tx) else { return Ok(Vec::new()) };
            // A calendar's own id, or the calendar a rule or a day belongs to.
            let field = if context.collection.name() == CALENDARS {
                "id"
            } else {
                "calendar"
            };
            let mut ids: Vec<Uuid> = id_of(stored, field).into_iter().collect();
            // A rule moved to another calendar changes both.
            ids.extend(previous.and_then(|p| id_of(p, field)).filter(|p| !ids.contains(p)));
            for id in ids {
                crate::rescan::enqueue(tx, &self.queue, id)
                    .await
                    .map_err(|e| WriteError::Internal(format!("enqueue {}: {e}", crate::rescan::KIND)))?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

/// R21: a scheduled job's `calendar` names a calendar, and a non-`run` choice needs one.
struct JobCalendar;

impl ValidatorHook for JobCalendar {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let calendar = text(after, "calendar").filter(|c| !c.is_empty());
            let mode = text(after, "onNonWorkingDay").unwrap_or("run");
            let mut errors = Vec::new();
            match calendar {
                None if mode != "run" => errors.push(FieldError::new(
                    "onNonWorkingDay",
                    "calendarRequired",
                    "a schedule that skips or moves on a non-working day needs a calendar",
                )),
                Some(key) => {
                    if let Some(tx) = tenant_tx(tx) {
                        let known: bool = sqlx::query_scalar(
                            "SELECT EXISTS (SELECT 1 FROM calendar WHERE tenant_id = $1 AND key = $2)",
                        )
                        .bind(tx.tenant().as_uuid())
                        .bind(key)
                        .fetch_one(tx.conn())
                        .await
                        .map_err(internal("calendar"))?;
                        if !known {
                            errors.push(FieldError::new("calendar", "reference", format!("no calendar {key}")));
                        }
                    }
                }
                None => {}
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// One advisory lock per tenant orders every parent write: a write reads the chain after every
/// earlier one stored (R3).
async fn chain_lock(tx: &mut TenantTx<'_>) -> Result<(), WriteError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('calendar-chain:' || $1::text, 0))")
        .bind(tx.tenant().as_uuid())
        .execute(tx.conn())
        .await
        .map_err(internal("calendar lock"))?;
    Ok(())
}

/// Takes the chain lock before an update or a delete locks its own row: two writes that each
/// would close the loop must not hold one row each while they wait for the other's.
struct ChainLock;

impl PreLockHook for ChainLock {
    fn lock<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>> {
        async move {
            if let Some(tx) = tenant_tx(tx) {
                chain_lock(tx).await?;
            }
            Ok(None)
        }
        .boxed()
    }
}
