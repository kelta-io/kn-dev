//! The hooks this slice binds in `kn_core::wiring::bind` (spec p3/01):
//!
//! - `scheduled-jobs` normalize: a save that writes `cron`, `timeZone` or `active` (and every
//!   create) recomputes `nextRunAt` from now; an inactive job has none (R1, R7, R9).
//! - `scheduled-jobs` validator: `cronInvalid` (C4), `timeZoneUnknown` (C5),
//!   `jobTypeNotSchedulable` (C2), `timeoutAboveType` (C11), `runAsNotAllowed` and
//!   `runAsInactive` (C16; a `runsAs: user` type without `runAs` is `required`), and the
//!   parameters against the type's `parametersSchema`, each violation at its pointer below
//!   `parameters` (C3: `x-kn-schema-from` only annotates). An unknown `jobType` is the reference
//!   stage's `reference`; an unknown `runAs` user is this validator's `reference` (`runAs` is an
//!   email, not a reference: `users` is a record collection, not a config type).
//! - `job-runs` access: no update or delete except by the platform (C17: its one write is run
//!   now).
//! - `job-runs` defaults: run now fills the run from its scheduled job: `MANUAL`, `QUEUED`, the
//!   requesting user; with `overlap: skip` a run in progress answers `409` `JOB_RUN_IN_PROGRESS`
//!   with `meta.runId` (C8).
//! - `job-runs` effect: the run's queue job, in the same transaction.

use std::sync::Arc;
use std::time::Duration;

use core_metadata::hooks::{
    Access, AccessHook, DefaultsHook, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger,
    ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_jobs::{JobQueue, NewJob};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::catalog::{self, JOB_RUNS, JobType, RUN_KIND, RunsAs, SCHEDULED_JOBS};
use crate::cron::{self, Cron};

/// Binds every jobs hook on `builder`.
pub fn bind(builder: HooksBuilder, settings: &Settings, queue: JobQueue) -> HooksBuilder {
    let settings = Arc::new(settings.clone());
    builder
        .normalize(SCHEDULED_JOBS, "next-slot", Arc::new(NextSlot))
        .validator(SCHEDULED_JOBS, "schedule-and-type", Arc::new(JobRules))
        .access(JOB_RUNS, "run-now-only", Arc::new(RunNowOnly))
        .defaults(JOB_RUNS, "run-now", Arc::new(RunNow))
        .effect(JOB_RUNS, "enqueue-run", Arc::new(EnqueueRun { settings, queue }))
}

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// The type `key` in the transaction's tenant.
async fn job_type(tx: &mut Tx<'_, '_>, key: &str) -> Result<Option<JobType>, WriteError> {
    let found = match tx {
        Tx::Tenant(t) => {
            let tenant = t.tenant();
            catalog::find(t.conn(), tenant, key).await
        }
        Tx::PlatformFor(t, tenant) => {
            let tenant = *tenant;
            catalog::find(t.conn(), tenant, key).await
        }
        Tx::Platform(_) => return Ok(None),
    };
    found.map_err(|e| WriteError::Internal(format!("job type {key}: {e}")))
}

/// The next slot of a schedule from now, `None` when it is inactive or invalid.
pub fn next_slot(cron: &str, time_zone: &str, active: bool, now: Timestamp) -> Option<Timestamp> {
    if !active {
        return None;
    }
    let schedule = Cron::parse(cron).ok()?;
    let zone = cron::zone(time_zone).ok()?;
    schedule.next_after(now, &zone)
}

struct NextSlot;

impl NormalizeHook for NextSlot {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        let schedule_changed = ["cron", "timeZone", "active"].iter().any(|f| body.contains_key(*f));
        if before.is_some() && !schedule_changed {
            return Ok(());
        }
        let value = |field: &str| body.get(field).or_else(|| before.and_then(|b| b.get(field))).cloned();
        let cron = value("cron")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let zone = value("timeZone")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "UTC".to_owned());
        let active = value("active").and_then(|v| v.as_bool()).unwrap_or(true);
        let next = next_slot(&cron, &zone, active, Timestamp::now());
        body.insert(
            "nextRunAt".into(),
            next.map_or(Value::Null, |t| Value::String(t.to_string())),
        );
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update that changes one of the schedule's fields reads the other two.
        StoredRead::each(&Trigger::AnyUpdate, SCHEDULED_JOBS, &["cron", "timeZone", "active"])
    }
}

struct JobRules;

impl ValidatorHook for JobRules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = Vec::new();
            if let Some(expression) = text(after, "cron")
                && let Err(e) = Cron::parse(expression)
            {
                errors.push(FieldError::new("cron", "cronInvalid", format!("{expression}: {e}")));
            }
            if let Some(zone) = text(after, "timeZone")
                && let Err(e) = cron::zone(zone)
            {
                errors.push(FieldError::new("timeZone", "timeZoneUnknown", e.to_string()));
            }
            let Some(key) = text(after, "jobType") else {
                return Ok(errors);
            };
            // An unknown key is the reference stage's.
            let Some(ty) = job_type(tx, key).await? else {
                return Ok(errors);
            };
            // C3: each violation at its pointer below `parameters`, with its constraint code.
            let parameters = after.get("parameters").cloned().unwrap_or_else(|| json!({}));
            for violation in catalog::parameter_violations(&ty.parameters_schema, &parameters) {
                errors.push(FieldError::new(
                    &format!("parameters{}", violation.path),
                    violation.code,
                    violation.message,
                ));
            }
            if !ty.tenant_schedulable() {
                errors.push(FieldError::new(
                    "jobType",
                    "jobTypeNotSchedulable",
                    format!("{key} is not scheduled by a tenant"),
                ));
            }
            if let Some(seconds) = after.get("timeoutSeconds").and_then(Value::as_u64)
                && Duration::from_secs(seconds) > ty.timeout
            {
                errors.push(FieldError::new(
                    "timeoutSeconds",
                    "timeoutAboveType",
                    format!("{key} runs at most {} s", ty.timeout.as_secs()),
                ));
            }
            let run_as = text(after, "runAs").filter(|s| !s.is_empty());
            match (ty.runs_as, run_as) {
                (RunsAs::System, Some(_)) => errors.push(FieldError::new(
                    "runAs",
                    "runAsNotAllowed",
                    format!("{key} runs as the system, not as a user"),
                )),
                (RunsAs::User, None) => errors.push(FieldError::new(
                    "runAs",
                    "required",
                    format!("{key} runs as a user: name an active user"),
                )),
                (RunsAs::User, Some(email)) => match user_status(tx, email).await? {
                    None => errors.push(FieldError::new(
                        "runAs",
                        "reference",
                        format!("{email} is not a user of this tenant"),
                    )),
                    Some(status) if status != "ACTIVE" => errors.push(FieldError::new(
                        "runAs",
                        "runAsInactive",
                        format!("{email} is not an active user"),
                    )),
                    Some(_) => {}
                },
                (RunsAs::System, None) => {}
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(
            &Trigger::AnyUpdate,
            SCHEDULED_JOBS,
            &["cron", "timeZone", "jobType", "timeoutSeconds", "runAs"],
        )
    }
}

/// The status of the user `email` names, `None` when none does.
async fn user_status(tx: &mut Tx<'_, '_>, email: &str) -> Result<Option<String>, WriteError> {
    const SQL: &str = "SELECT status FROM platform_user WHERE tenant_id = $1 AND lower(email) = lower($2)";
    let found = match tx {
        Tx::Tenant(t) => {
            let tenant = t.tenant().as_uuid();
            sqlx::query_scalar(SQL)
                .bind(tenant)
                .bind(email)
                .fetch_optional(t.conn())
                .await
        }
        Tx::PlatformFor(t, tenant) => {
            let tenant = tenant.as_uuid();
            sqlx::query_scalar(SQL)
                .bind(tenant)
                .bind(email)
                .fetch_optional(t.conn())
                .await
        }
        Tx::Platform(_) => return Ok(None),
    };
    found.map_err(|e| WriteError::Internal(format!("runAs user: {e}")))
}

struct RunNowOnly;

impl AccessHook for RunNowOnly {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            match (access, context.actor) {
                (Access::Create, _) | (_, Actor::Platform(_)) => Ok(()),
                _ => Err(WriteError::ReadOnly(JOB_RUNS.to_owned())),
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct RunNow;

impl DefaultsHook for RunNow {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let refused = |message: &str| {
                WriteError::Validation(vec![FieldError::new("scheduledJob", "reference", message.to_owned())])
            };
            let job_id = text(record, "scheduledJob")
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| refused("run now names a scheduled job"))?;
            let jobs = context
                .registry
                .get(SCHEDULED_JOBS)
                .ok_or_else(|| WriteError::Internal("scheduled-jobs is not registered".into()))?;
            // Locked: two run-nows of one job decide the overlap one after the other.
            let job = core_metadata::store::find(tx, jobs, job_id, true)
                .await?
                .ok_or_else(|| refused("no scheduled job has that id"))?;
            if text(&job, "overlap") != Some("allow")
                && let Some(running) = run_in_progress(tx, job_id).await?
            {
                let mut meta = Map::new();
                meta.insert("runId".into(), Value::String(running.to_string()));
                return Err(WriteError::Conflict {
                    code: "JOB_RUN_IN_PROGRESS",
                    detail: format!("run {running} of this job is still in progress"),
                    meta,
                });
            }
            let now = Value::String(Timestamp::now().to_string());
            record.insert("jobType".into(), job.get("jobType").cloned().unwrap_or(Value::Null));
            record.insert("trigger".into(), json!("MANUAL"));
            record.insert("status".into(), json!("QUEUED"));
            record.insert("attempts".into(), json!(0));
            record.insert("dueAt".into(), now.clone());
            record.insert("queuedAt".into(), now);
            if let Actor::User { user_id, .. } = context.actor {
                record.insert("requestedBy".into(), Value::String(user_id.to_string()));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads the scheduled job's type and overlap.
        StoredRead::each(&Trigger::AnyCreate, SCHEDULED_JOBS, &["jobType", "overlap"])
    }
}

/// A `QUEUED` or `RUNNING` run of `job`.
async fn run_in_progress(tx: &mut Tx<'_, '_>, job: Uuid) -> Result<Option<Uuid>, WriteError> {
    const SQL: &str = "SELECT id FROM job_run WHERE tenant_id = $1 AND scheduled_job_id = $2 \
                       AND status IN ('QUEUED', 'RUNNING') ORDER BY queued_at LIMIT 1";
    let found = match tx {
        Tx::Tenant(t) => {
            let tenant = t.tenant().as_uuid();
            sqlx::query_scalar(SQL)
                .bind(tenant)
                .bind(job)
                .fetch_optional(t.conn())
                .await
        }
        Tx::PlatformFor(t, tenant) => {
            let tenant = tenant.as_uuid();
            sqlx::query_scalar(SQL)
                .bind(tenant)
                .bind(job)
                .fetch_optional(t.conn())
                .await
        }
        Tx::Platform(_) => return Ok(None),
    };
    found.map_err(|e| WriteError::Internal(format!("runs in progress: {e}")))
}

struct EnqueueRun {
    settings: Arc<Settings>,
    queue: JobQueue,
}

impl EffectHook for EnqueueRun {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if previous.is_some() || text(stored, "status") != Some("QUEUED") {
                return Ok(Vec::new());
            }
            let Tx::Tenant(t) = tx else {
                return Err(WriteError::Internal("run now writes in a tenant transaction".into()));
            };
            let run_id = text(stored, "id").unwrap_or_default().to_owned();
            let key = text(stored, "jobType").unwrap_or_default().to_owned();
            let job_id = text(stored, "scheduledJob").and_then(|id| Uuid::parse_str(id).ok());
            let tenant = t.tenant();
            let ty = catalog::find(t.conn(), tenant, &key)
                .await
                .map_err(|e| WriteError::Internal(format!("job type {key}: {e}")))?;
            let row_timeout: Option<i32> = match job_id {
                Some(id) => {
                    sqlx::query_scalar("SELECT timeout_seconds FROM scheduled_job WHERE tenant_id = $1 AND id = $2")
                        .bind(tenant.as_uuid())
                        .bind(id)
                        .fetch_optional(t.conn())
                        .await
                        .map_err(|e| WriteError::Internal(format!("scheduled job: {e}")))?
                        .flatten()
                }
                None => None,
            };
            let ceiling = crate::run::timeout_ceiling(&self.settings, tenant).await;
            // A type that is gone still gets its queue job: the run then records TARGET_MISSING.
            let policy = ty.map_or_else(kn_jobs::JobPolicy::default, |ty| {
                ty.policy(
                    row_timeout.and_then(|s| u64::try_from(s).ok()).map(Duration::from_secs),
                    ceiling,
                )
            });
            let job = NewJob::new(RUN_KIND, json!({ "runId": run_id })).with_policy(policy);
            let system = kn_jobs::NodeContext::system(tenant, "core.job-run");
            self.queue
                .enqueue(t, &system, job)
                .await
                .map_err(|e| WriteError::Internal(format!("enqueue run {run_id}: {e}")))?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_slot_is_in_the_zone_and_none_when_inactive() {
        let now: Timestamp = "2026-11-08T12:00:00Z".parse().unwrap_or(Timestamp::UNIX_EPOCH);
        assert_eq!(
            next_slot("30 9 * * *", "Europe/Amsterdam", true, now).map(|t| t.to_string()),
            Some("2026-11-09T08:30:00Z".to_owned())
        );
        assert_eq!(next_slot("30 9 * * *", "Europe/Amsterdam", false, now), None);
        assert_eq!(next_slot("61 * * * *", "UTC", true, now), None);
    }
}
