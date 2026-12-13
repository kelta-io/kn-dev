//! Module tasks (kn-dev spec p4/04 C10–C15a): one async module action call waiting for its
//! outcome. A row is made before the call, in its own committed transaction, and found again by
//! the attempt's call id, so a step repeated after a crash finds its task. The module completes it
//! through the API as its install's principal; the waiting step resumes on a queue job, as a wait
//! state does (spec p3/08 C4).
//!
//! This module owns the `module_task` SQL and what binds a task to its run: a completion is
//! written under the root run's row lock (spec p3/08 C9), so it never races a cancel, a timeout
//! or the step that parks. The module host (core-modules) checks who may complete a task and what
//! an outcome may hold before it calls [`complete`].

use std::time::Duration;

use kn_db::TenantTx;
use kn_jobs::{JobError, JobQueue, NewJob};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::STEP_KIND;
use crate::store;

/// The system collection of module tasks.
pub const MODULE_TASKS: &str = "module-tasks";

/// `awaiting.kind` of a run parked on a module task.
pub(crate) const AWAITING: &str = "module-task";

/// A task that waits for its outcome.
pub const PENDING: &str = "PENDING";
/// The module completed it with an output.
pub const SUCCEEDED: &str = "SUCCEEDED";
/// The module completed it with an error.
pub const FAILED: &str = "FAILED";
/// Its deadline passed.
pub const EXPIRED: &str = "EXPIRED";
/// Its call settled without a `202`, its run was cancelled or ended, or its install was disabled
/// or uninstalled.
pub const CANCELLED: &str = "CANCELLED";

/// The call id of attempt `attempt` (from 1) of the task visit `visit` (C4, C6): the visit's own
/// id for the first attempt, and one derived from it for each retry. A step repeated after a
/// crash repeats its attempt, so it repeats the id; a retry is a new attempt with a new id, so a
/// new `Idempotency-Key` and a new task.
pub fn attempt_call_id(visit: Uuid, attempt: u32) -> Uuid {
    if attempt <= 1 {
        visit
    } else {
        Uuid::new_v5(&visit, format!("attempt:{attempt}").as_bytes())
    }
}

/// One `module_task` row.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub struct Task {
    /// Its id.
    pub id: Uuid,
    /// The install it belongs to.
    pub tenant_module_id: Uuid,
    /// The manifest action's key.
    pub action: String,
    /// The flow run.
    pub run_id: Uuid,
    /// The waiting step.
    pub step_id: Uuid,
    /// The attempt's call id.
    pub call_id: Uuid,
    /// [`PENDING`], [`SUCCEEDED`], [`FAILED`], [`EXPIRED`] or [`CANCELLED`].
    pub status: String,
    /// A succeeded task's output.
    pub output: Option<Value>,
    /// A failed task's `{name, cause?}`.
    pub error: Option<Value>,
    /// Its deadline, in microseconds since the epoch.
    pub expires_at: i64,
    /// Whether the deadline has passed, on the database's clock.
    pub expired: bool,
    /// The newest heartbeat, in microseconds since the epoch.
    pub last_heartbeat_at: Option<i64>,
    /// When it was made, in microseconds since the epoch.
    pub created_at: i64,
    /// When it became final, in microseconds since the epoch.
    pub completed_at: Option<i64>,
}

impl Task {
    /// Whether it still waits for its outcome.
    pub fn is_pending(&self) -> bool {
        self.status == PENDING
    }

    /// Its deadline.
    pub fn expires(&self) -> jiff::Timestamp {
        jiff::Timestamp::from_microsecond(self.expires_at).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
    }
}

macro_rules! columns {
    () => {
        "id, tenant_module_id, action, run_id, step_id, call_id, status, output, error, \
         (EXTRACT(EPOCH FROM expires_at) * 1000000)::bigint AS expires_at, expires_at <= now() AS expired, \
         (EXTRACT(EPOCH FROM last_heartbeat_at) * 1000000)::bigint AS last_heartbeat_at, \
         (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS created_at, \
         (EXTRACT(EPOCH FROM completed_at) * 1000000)::bigint AS completed_at"
    };
}

/// A task to make.
#[derive(Clone, Copy, Debug)]
pub struct NewTask<'a> {
    /// The install.
    pub install: Uuid,
    /// The manifest action's key.
    pub action: &'a str,
    /// The run.
    pub run_id: Uuid,
    /// The step.
    pub step_id: Uuid,
    /// The attempt's call id ([`attempt_call_id`]).
    pub call_id: Uuid,
    /// How long it may wait.
    pub expires_in: Duration,
}

/// The task of `new.call_id`, made now unless it exists (C10): a repeated step finds its row.
/// The flag says whether this call made it.
///
/// # Errors
/// The query's.
pub async fn create(tx: &mut TenantTx<'_>, new: &NewTask<'_>) -> Result<(Task, bool), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let seconds = i64::try_from(new.expires_in.as_secs().max(1)).unwrap_or(i64::MAX);
    let made = sqlx::query(
        "INSERT INTO module_task (id, tenant_id, tenant_module_id, action, run_id, step_id, call_id, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, now() + $8::bigint * interval '1 second') \
         ON CONFLICT (tenant_id, call_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(new.install)
    .bind(new.action)
    .bind(new.run_id)
    .bind(new.step_id)
    .bind(new.call_id)
    .bind(seconds)
    .execute(tx.conn())
    .await?
    .rows_affected()
        == 1;
    let task = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM module_task WHERE tenant_id = $1 AND call_id = $2"
    ))
    .bind(tenant)
    .bind(new.call_id)
    .fetch_one(tx.conn())
    .await?;
    Ok((task, made))
}

/// The install's pending tasks (C10's `modules.tasks.max-pending-per-install`).
///
/// # Errors
/// The query's.
pub async fn pending_count(tx: &mut TenantTx<'_>, install: Uuid) -> Result<u64, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM module_task WHERE tenant_id = $1 AND tenant_module_id = $2 AND status = 'PENDING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(install)
    .fetch_one(tx.conn())
    .await?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// The task `id`; with `lock`, `FOR UPDATE`.
///
/// # Errors
/// The query's.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<Option<Task>, sqlx::Error> {
    let sql = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM module_task WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM module_task WHERE tenant_id = $1 AND id = $2"
        )
    };
    sqlx::query_as(sql)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// The task of the attempt `call_id`, `FOR UPDATE`.
pub(crate) async fn by_call(tx: &mut TenantTx<'_>, call_id: Uuid) -> Result<Option<Task>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM module_task WHERE tenant_id = $1 AND call_id = $2 FOR UPDATE"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(call_id)
    .fetch_optional(tx.conn())
    .await
}

async fn end(tx: &mut TenantTx<'_>, id: Uuid, status: &str) -> Result<bool, sqlx::Error> {
    let changed = sqlx::query(
        "UPDATE module_task SET status = $3, completed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(status)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(changed == 1)
}

/// Makes a pending task `CANCELLED` (C11: its call settled without a `202`). `false` when it was
/// final already.
pub(crate) async fn cancel(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    end(tx, id, CANCELLED).await
}

/// Makes a pending task `EXPIRED` (C13). `false` when it was final already.
pub(crate) async fn expire(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    end(tx, id, EXPIRED).await
}

/// Cancels the pending tasks of the final runs of `root`'s tree (C15a): a cancelled run, a run
/// that timed out or failed, and their descendants. The module learns it from its next heartbeat
/// or completion.
pub(crate) async fn cancel_ended(tx: &mut TenantTx<'_>, root: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE module_task SET status = 'CANCELLED', completed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND status = 'PENDING' AND run_id IN ( \
             SELECT id FROM flow_run WHERE tenant_id = $1 AND (id = $2 OR root_run_id = $2) \
             AND status IN ('SUCCEEDED', 'FAILED', 'CANCELLED'))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(root)
    .execute(tx.conn())
    .await
    .map(|_| ())
}

/// Cancels every pending task of `install` (C15a: a disable or an uninstall). Their waiting steps
/// end at their deadlines with `States.Timeout`; how many it cancelled.
///
/// # Errors
/// The query's.
pub async fn cancel_install(tx: &mut TenantTx<'_>, install: Uuid) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "UPDATE module_task SET status = 'CANCELLED', completed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND tenant_module_id = $2 AND status = 'PENDING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(install)
    .execute(tx.conn())
    .await
    .map(|done| done.rows_affected())
}

/// What a module completes its task with (C12).
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// `{status: "SUCCEEDED", output}`.
    Succeeded(Value),
    /// `{status: "FAILED", error: {name, cause?}}`.
    Failed(Value),
}

impl Outcome {
    fn status(&self) -> &'static str {
        match self {
            Self::Succeeded(_) => SUCCEEDED,
            Self::Failed(_) => FAILED,
        }
    }

    fn matches(&self, task: &Task) -> bool {
        match self {
            Self::Succeeded(output) => task.status == SUCCEEDED && task.output.as_ref() == Some(output),
            Self::Failed(error) => task.status == FAILED && task.error.as_ref() == Some(error),
        }
    }
}

/// How a completion or a heartbeat ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Settled {
    /// The task took the outcome (or the heartbeat); the row after it.
    Done(Task),
    /// The same outcome again (C12: a module may retry a lost answer); the row, unchanged.
    Same(Task),
    /// The task is final, or past its deadline: `409 MODULE_TASK_FINAL` with this status
    /// ([`EXPIRED`] for a pending task past its deadline). Nothing changed.
    Final(String),
    /// No such task.
    Missing,
}

/// Completes task `id` with `outcome` (C12), under the root run's row lock: the row takes the
/// outcome, and when its step is waiting, the step's resume job is enqueued at once. A completion
/// that arrives before the engine has read the call's `202` is kept, and taken when the step
/// parks. The caller has checked that the task is the calling install's and that the outcome fits
/// the action.
///
/// # Errors
/// The write's or the queue's.
pub async fn complete(
    tx: &mut TenantTx<'_>,
    queue: &JobQueue,
    id: Uuid,
    outcome: &Outcome,
) -> Result<Settled, JobError> {
    let Some(seen) = get(tx, id, false).await? else {
        return Ok(Settled::Missing);
    };
    // Root, then the run, then the task: the order every flow transaction locks in.
    let run = match store::root_of(tx, seen.run_id).await? {
        Some(root) => {
            store::lock(tx, root).await?;
            store::lock(tx, seen.run_id).await?
        }
        None => None,
    };
    let Some(task) = get(tx, id, true).await? else {
        return Ok(Settled::Missing);
    };
    if !task.is_pending() {
        return Ok(if outcome.matches(&task) {
            Settled::Same(task)
        } else {
            Settled::Final(task.status)
        });
    }
    if task.expired {
        return Ok(Settled::Final(EXPIRED.to_owned()));
    }
    let (output, error) = match outcome {
        Outcome::Succeeded(output) => (Some(output), None),
        Outcome::Failed(error) => (None, Some(error)),
    };
    sqlx::query(
        "UPDATE module_task SET status = $3, output = $4, error = $5, completed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(outcome.status())
    .bind(output)
    .bind(error)
    .execute(tx.conn())
    .await?;
    if let Some(run) = run.filter(|run| !run.is_final())
        && let Some(wait) = awaited(run.awaiting.as_ref(), id)
    {
        let payload = json!({"runId": run.id, "wait": wait, "task": true});
        crate::engine::enqueue_for(queue, tx, &run, NewJob::new(STEP_KIND, payload)).await?;
    }
    let done = get(tx, id, false).await?.unwrap_or(task);
    Ok(Settled::Done(done))
}

/// Records a heartbeat of task `id` (C14): `last_heartbeat_at` only, never the deadline. A final
/// or expired task takes none.
///
/// # Errors
/// The query's.
pub async fn heartbeat(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Settled, sqlx::Error> {
    let Some(task) = get(tx, id, true).await? else {
        return Ok(Settled::Missing);
    };
    if !task.is_pending() {
        return Ok(Settled::Final(task.status));
    }
    if task.expired {
        return Ok(Settled::Final(EXPIRED.to_owned()));
    }
    sqlx::query(
        "UPDATE module_task SET last_heartbeat_at = now(), updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(Settled::Done(get(tx, id, false).await?.unwrap_or(task)))
}

/// The id of the wait a run parked on task `task` holds, if `awaiting` is that wait.
pub(crate) fn awaited(awaiting: Option<&Value>, task: Uuid) -> Option<Uuid> {
    let awaiting = awaiting?;
    if awaiting.get("kind").and_then(Value::as_str) != Some(AWAITING) {
        return None;
    }
    let held = awaiting
        .get("task")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())?;
    (held == task)
        .then(|| {
            awaiting
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
        })
        .flatten()
}

/// The task a parked run waits for.
pub(crate) fn awaited_task(awaiting: Option<&Value>) -> Option<Uuid> {
    let awaiting = awaiting?;
    if awaiting.get("kind").and_then(Value::as_str) != Some(AWAITING) {
        return None;
    }
    awaiting
        .get("task")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// What a task's outcome must fit: the `outputSchema` and `errors` of the action's `flow-tools`
/// row `key` (C12 (3)). `None` when the row is gone.
///
/// # Errors
/// The query's.
pub async fn contract(tx: &mut TenantTx<'_>, key: &str) -> Result<Option<(Option<Value>, Vec<String>)>, sqlx::Error> {
    Ok(store::tool(tx, key).await?.map(|row| {
        let errors = row
            .errors
            .as_ref()
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        (row.output_schema.filter(|schema| !schema.is_null()), errors)
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Spec p4/04 C4, C6.
    #[test]
    fn a_repeated_step_keeps_its_call_id_and_a_retry_gets_a_new_one() {
        let visit = Uuid::now_v7();
        assert_eq!(attempt_call_id(visit, 1), visit);
        assert_eq!(attempt_call_id(visit, 0), visit);
        let second = attempt_call_id(visit, 2);
        assert_ne!(second, visit);
        assert_eq!(second, attempt_call_id(visit, 2), "the same attempt repeats its id");
        assert_ne!(second, attempt_call_id(visit, 3));
        assert_ne!(second, attempt_call_id(Uuid::now_v7(), 2));
    }

    #[test]
    fn a_wait_is_found_only_for_its_own_task() {
        let task = Uuid::now_v7();
        let wait = Uuid::now_v7();
        let awaiting = json!({"id": wait, "kind": "module-task", "task": task, "sequence": 3});
        assert_eq!(awaited(Some(&awaiting), task), Some(wait));
        assert_eq!(awaited(Some(&awaiting), Uuid::now_v7()), None);
        assert_eq!(awaited_task(Some(&awaiting)), Some(task));
        let signal = json!({"id": wait, "kind": "signal", "name": "approved"});
        assert_eq!(awaited(Some(&signal), task), None);
        assert_eq!(awaited_task(Some(&signal)), None);
        assert_eq!(awaited(None, task), None);
    }

    #[test]
    fn a_repeated_completion_matches_only_the_same_outcome() {
        let mut task = Task {
            id: Uuid::now_v7(),
            tenant_module_id: Uuid::now_v7(),
            action: "export".to_owned(),
            run_id: Uuid::now_v7(),
            step_id: Uuid::now_v7(),
            call_id: Uuid::now_v7(),
            status: SUCCEEDED.to_owned(),
            output: Some(json!({"rows": 42})),
            error: None,
            expires_at: 0,
            expired: true,
            last_heartbeat_at: None,
            created_at: 0,
            completed_at: Some(0),
        };
        assert!(Outcome::Succeeded(json!({"rows": 42})).matches(&task));
        assert!(!Outcome::Succeeded(json!({"rows": 43})).matches(&task));
        assert!(!Outcome::Failed(json!({"name": "Orders.NotFound"})).matches(&task));
        task.status = FAILED.to_owned();
        task.output = None;
        task.error = Some(json!({"name": "Orders.NotFound"}));
        assert!(Outcome::Failed(json!({"name": "Orders.NotFound"})).matches(&task));
        assert!(!task.is_pending());
    }
}
