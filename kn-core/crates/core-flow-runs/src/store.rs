//! The engine's SQL over `flow_run`, `flow_run_step` and `flow_signal` (and the flow versions it
//! pins). Every function runs in the caller's tenant transaction; none serves a field through
//! `/api` (the collections `flow-runs`, `flow-run-steps` and `flow-signals` do, under
//! `MANAGE_WORKFLOWS`).

use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

/// The run's statuses that end it.
pub(crate) const FINAL: [&str; 3] = ["SUCCEEDED", "FAILED", "CANCELLED"];

/// A run as the engine reads it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct Run {
    pub(crate) id: Uuid,
    pub(crate) flow_id: Option<Uuid>,
    pub(crate) flow_name: String,
    pub(crate) flow_version: i32,
    pub(crate) status: String,
    pub(crate) test: bool,
    pub(crate) actor_id: Option<Uuid>,
    /// The service principal the actor acts through (kn-dev spec p5/01 C21).
    pub(crate) actor_via: Option<Uuid>,
    pub(crate) parent_run_id: Option<Uuid>,
    pub(crate) job_run_id: Option<Uuid>,
    pub(crate) root_run_id: Option<Uuid>,
    pub(crate) depth: i32,
    pub(crate) machine: String,
    pub(crate) step_logging: String,
    pub(crate) state: Option<Value>,
    pub(crate) current_state: Option<String>,
    pub(crate) attempt: i32,
    pub(crate) step_count: i32,
    pub(crate) step_id: Option<Uuid>,
    pub(crate) wake: Option<Uuid>,
    pub(crate) awaiting: Option<Value>,
    pub(crate) parent_wait: Option<Uuid>,
    /// Kn-dev spec p6/10 C9: the attempt whose idempotency key the visit's attempt carries.
    pub(crate) key_attempt: i32,
    /// Kn-dev spec p6/10 C13: how often the call budget re-queued the visit's step.
    pub(crate) deferrals: i32,
    /// Kn-dev spec p9/06 R9: the node the run runs at (it never changes).
    pub(crate) org_node_id: Uuid,
    /// The assignment it acts through; `None` only at the root.
    pub(crate) org_assignment_id: Option<Uuid>,
    /// When its context was last seen alive, in microseconds.
    pub(crate) bound_us: i64,
}

impl Run {
    pub(crate) fn is_final(&self) -> bool {
        FINAL.contains(&self.status.as_str())
    }

    /// The run tree's root: the run itself for a root run.
    pub(crate) fn root(&self) -> Uuid {
        self.root_run_id.unwrap_or(self.id)
    }

    /// The run's stored node context (kn-dev spec p9/06 R9).
    pub(crate) fn stored_context(&self) -> StoredContext {
        StoredContext {
            node: self.org_node_id,
            assignment: self.org_assignment_id,
            bound_us: self.bound_us,
        }
    }
}

/// A run's stored node context: its node, assignment and `boundAt` (kn-dev spec p9/06 R1, R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct StoredContext {
    pub(crate) node: Uuid,
    pub(crate) assignment: Option<Uuid>,
    pub(crate) bound_us: i64,
}

impl StoredContext {
    /// The context work that continues the run carries (R17): the run's node, assignment and
    /// `boundAt`, checked in `tx` with the closure probe (no probe when `tx` is bound at the node).
    pub(crate) async fn narrowed(self, tx: &mut TenantTx<'_>) -> Result<kn_jobs::NodeContext, kn_jobs::JobError> {
        let bound_at = jiff::Timestamp::from_microsecond(self.bound_us).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        Ok(kn_jobs::NodeContext::narrowed(tx, self.node, self.assignment, bound_at).await?)
    }

    /// Whether `context` is this one: a step job's context and its run's (R18).
    pub(crate) fn matches(self, context: &kn_jobs::NodeContext) -> bool {
        self.node == context.node() && self.assignment == context.assignment()
    }
}

/// The stored context of run `id`, read in `tx` (under its binding: a run outside it is `None`).
pub(crate) async fn context_of(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<StoredContext>, sqlx::Error> {
    sqlx::query_as(
        "SELECT org_node_id AS node, org_assignment_id AS assignment, \
                (extract(epoch FROM bound_at) * 1000000)::bigint AS bound_us \
         FROM flow_run WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
}

/// The columns of a [`Run`].
macro_rules! run_columns {
    () => {
        "id, flow_id, flow_name, flow_version, status, test, actor_id, actor_via, parent_run_id, job_run_id, \
         root_run_id, depth, machine, step_logging, state, current_state, attempt, step_count, step_id, wake, \
         awaiting, parent_wait, key_attempt, deferrals, org_node_id, org_assignment_id, \
         (extract(epoch FROM bound_at) * 1000000)::bigint AS bound_us"
    };
}

/// The root of run `id`'s tree, `None` when the run is gone.
pub(crate) async fn root_of(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    let row: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, root_run_id FROM flow_run WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
    Ok(row.map(|(id, root)| root.unwrap_or(id)))
}

/// Run `id`, `FOR UPDATE`. Lock its root first: every transaction locks a tree root to leaf.
pub(crate) async fn lock(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Run>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ",
        run_columns!(),
        " FROM flow_run WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
}

/// Counts one step on `run` and its tree: the step's sequence and the tree's steps so far (C9).
pub(crate) async fn count_step(tx: &mut TenantTx<'_>, run: &Run) -> Result<(i32, i64), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let tree: i32 = sqlx::query_scalar(
        "UPDATE flow_run SET tree_steps = tree_steps + 1 WHERE tenant_id = $1 AND id = $2 RETURNING tree_steps",
    )
    .bind(tenant)
    .bind(run.root())
    .fetch_one(tx.conn())
    .await?;
    let sequence: i32 = sqlx::query_scalar(
        "UPDATE flow_run SET step_count = step_count + 1, status = 'RUNNING', \
                started_at = COALESCE(started_at, now()), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 RETURNING step_count",
    )
    .bind(tenant)
    .bind(run.id)
    .fetch_one(tx.conn())
    .await?;
    Ok((sequence, i64::from(tree)))
}

/// Where a run goes next: `current` with `state`, attempt `attempt`, run by the step job whose
/// token is `wake`; or waiting on `awaiting` (no step job).
pub(crate) struct Position<'a> {
    pub(crate) current: &'a str,
    pub(crate) state: &'a Value,
    pub(crate) attempt: i32,
    pub(crate) wake: Option<Uuid>,
    pub(crate) awaiting: Option<&'a Value>,
    pub(crate) step_id: Option<Uuid>,
    /// The run moves to `current`: a new visit, whose first attempt makes a new call id
    /// (kn-dev spec p3/10 C3). A Retry or a wait stays in the visit and keeps it.
    pub(crate) new_visit: bool,
}

/// Moves `run` to `position`.
pub(crate) async fn advance(tx: &mut TenantTx<'_>, run: Uuid, position: Position<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_run SET current_state = $3, state = $4, attempt = $5, wake = $6, awaiting = $7, step_id = $8, waiting = NULL, \
                step_started_at = CASE WHEN $8::uuid IS NULL THEN NULL ELSE COALESCE(step_started_at, now()) END, \
                call_id = CASE WHEN $9 THEN NULL ELSE call_id END, \
                key_attempt = CASE WHEN $9 THEN 1 ELSE key_attempt END, \
                deferrals = CASE WHEN $9 THEN 0 ELSE deferrals END, \
                status = 'RUNNING', started_at = COALESCE(started_at, now()), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(position.current)
    .bind(position.state)
    .bind(position.attempt)
    .bind(position.wake)
    .bind(position.awaiting)
    .bind(position.step_id)
    .bind(position.new_visit)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Puts a `QUEUED` run at its first state `current` with `state`, run by the step job `wake`.
/// Its status stays `QUEUED` until that job runs.
pub(crate) async fn place(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    current: &str,
    state: &Value,
    wake: Uuid,
    deadline_seconds: Option<u64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_run SET current_state = $3, state = $4, attempt = 1, wake = $5, awaiting = NULL, \
                waiting = NULL, step_id = NULL, call_id = NULL, step_started_at = NULL, key_attempt = 1, deferrals = 0, \
                deadline_at = CASE WHEN $6::bigint IS NULL THEN deadline_at \
                                   ELSE now() + $6::bigint * interval '1 second' END, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(current)
    .bind(state)
    .bind(wake)
    .bind(deadline_seconds.map(|s| i64::try_from(s).unwrap_or(i64::MAX)))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Marks the attempt in flight on `run` before a tool runs outside the transaction: its step
/// id (a core tool's idempotency key) and start. Answers the visit's call id (kn-dev spec p3/10
/// C3): the one the visit's first attempt made, else a new one.
pub(crate) async fn begin_attempt(tx: &mut TenantTx<'_>, run: Uuid, step_id: Uuid) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE flow_run SET step_id = $3, call_id = COALESCE(call_id, $4), step_started_at = now(), \
                updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 RETURNING call_id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(step_id)
    .bind(Uuid::now_v7())
    .fetch_one(tx.conn())
    .await
}

/// Kn-dev spec p6/10 C9: the next attempt of `run`'s visit carries the idempotency key of
/// attempt `attempt` (a Retry after a definite answer takes its own).
pub(crate) async fn key_attempt(tx: &mut TenantTx<'_>, run: Uuid, attempt: i32) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE flow_run SET key_attempt = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .bind(attempt.max(1))
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Kn-dev spec p6/10 C13: one more deferral of `run`'s step by the call budget.
pub(crate) async fn defer(tx: &mut TenantTx<'_>, run: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE flow_run SET deferrals = deferrals + 1, updated_at = now() WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// How a run ended.
pub(crate) struct End<'a> {
    pub(crate) status: &'static str,
    pub(crate) output: Option<&'a Value>,
    pub(crate) error: Option<&'a Value>,
    /// The run state and the state a retry `from-failure` resumes at (C13).
    pub(crate) resume: Option<(&'a Value, &'a str)>,
}

/// Ends `run` unless it is final already. `true` when this call ended it.
pub(crate) async fn finish(tx: &mut TenantTx<'_>, run: Uuid, end: End<'_>) -> Result<bool, sqlx::Error> {
    let (resume_state, resume_at) = end.resume.unzip();
    let ended = sqlx::query(
        "UPDATE flow_run SET status = $3, output = $4, error = $5, resume_state = $6, resume_at = $7, \
                finished_at = now(), started_at = COALESCE(started_at, now()), state = NULL, current_state = NULL, \
                wake = NULL, awaiting = NULL, waiting = NULL, step_id = NULL, call_id = NULL, \
                step_started_at = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(end.status)
    .bind(end.output)
    .bind(end.error)
    .bind(resume_state)
    .bind(resume_at)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(ended == 1)
}

/// The engine's columns of a run a user cancelled (its `status` is already `CANCELLED`): it
/// keeps where it was for a retry `from-failure`.
pub(crate) async fn stop_cancelled(tx: &mut TenantTx<'_>, run: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_run SET resume_state = state, resume_at = current_state, finished_at = now(), \
                state = NULL, current_state = NULL, wake = NULL, awaiting = NULL, waiting = NULL, step_id = NULL, \
                call_id = NULL, step_started_at = NULL \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The ids of the requests `run` and the runs below it wait for as the signal `name` (kn-dev spec
/// p10/16 R26): the keys of their open signal waits.
pub(crate) async fn awaited_requests(tx: &mut TenantTx<'_>, run: Uuid, name: &str) -> Result<Vec<Uuid>, sqlx::Error> {
    let keys: Vec<Option<String>> = sqlx::query_scalar(
        "WITH RECURSIVE below AS ( \
             SELECT id FROM flow_run WHERE tenant_id = $1 AND id = $2 \
             UNION ALL \
             SELECT r.id FROM flow_run r JOIN below b ON r.parent_run_id = b.id WHERE r.tenant_id = $1) \
         SELECT awaiting->>'key' FROM flow_run \
         WHERE tenant_id = $1 AND id IN (SELECT id FROM below) AND status = 'WAITING' \
           AND awaiting->>'kind' = 'signal' AND awaiting->>'name' = $3 AND NOT (awaiting ? 'delivered')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(name)
    .fetch_all(tx.conn())
    .await?;
    Ok(keys
        .into_iter()
        .flatten()
        .filter_map(|k| Uuid::parse_str(&k).ok())
        .collect())
}

/// Cancels every run below `run` that is not final: children, their children, … (C10, C12).
/// Their open steps are `CANCELLED` (spec p3/08 C5).
pub(crate) async fn cancel_below(tx: &mut TenantTx<'_>, run: Uuid) -> Result<u64, sqlx::Error> {
    let cancelled: Vec<Uuid> = sqlx::query_scalar(
        "WITH RECURSIVE below AS ( \
             SELECT id FROM flow_run WHERE tenant_id = $1 AND parent_run_id = $2 \
             UNION ALL \
             SELECT r.id FROM flow_run r JOIN below b ON r.parent_run_id = b.id WHERE r.tenant_id = $1) \
         UPDATE flow_run SET status = 'CANCELLED', resume_state = state, resume_at = current_state, \
                finished_at = now(), state = NULL, current_state = NULL, wake = NULL, awaiting = NULL, \
                waiting = NULL, step_id = NULL, call_id = NULL, step_started_at = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND id IN (SELECT id FROM below) \
           AND status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED') RETURNING id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .fetch_all(tx.conn())
    .await?;
    close_steps(tx, &cancelled, "CANCELLED", None).await?;
    Ok(cancelled.len() as u64)
}

/// Cancels the children of `run`'s wait `wait` that are not final, and everything below them.
pub(crate) async fn cancel_children(tx: &mut TenantTx<'_>, run: Uuid, wait: Uuid) -> Result<(), sqlx::Error> {
    let children: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE flow_run SET status = 'CANCELLED', resume_state = state, resume_at = current_state, \
                finished_at = now(), state = NULL, current_state = NULL, wake = NULL, awaiting = NULL, \
                waiting = NULL, step_id = NULL, call_id = NULL, step_started_at = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND parent_run_id = $2 AND parent_wait = $3 \
           AND status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED') RETURNING id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(wait)
    .fetch_all(tx.conn())
    .await?;
    close_steps(tx, &children, "CANCELLED", None).await?;
    for child in children {
        cancel_below(tx, child).await?;
    }
    Ok(())
}

/// Ends the steps of `runs` still `RUNNING` or `WAITING` with `status` (`CANCELLED`, or `FAILED`
/// with `error`): their run ended while a state ran or waited (spec p3/08 C5, C6).
pub(crate) async fn close_steps(
    tx: &mut TenantTx<'_>,
    runs: &[Uuid],
    status: &str,
    error: Option<&Value>,
) -> Result<(), sqlx::Error> {
    if runs.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE flow_run_step SET status = $3, error = COALESCE($4, error), finished_at = now(), \
                duration_ms = (extract(epoch FROM now() - started_at) * 1000)::integer, updated_at = now() \
         WHERE tenant_id = $1 AND run_id = ANY($2) AND status IN ('RUNNING', 'WAITING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(runs)
    .bind(status)
    .bind(error)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A run's wait that has not ended (spec p3/08 C4, C5): no step job; `awaiting` names the wait
/// for its resume jobs, `waiting` is what the API shows.
pub(crate) struct Parked<'a> {
    pub(crate) current: &'a str,
    pub(crate) state: &'a Value,
    pub(crate) attempt: i32,
    pub(crate) awaiting: &'a Value,
    pub(crate) waiting: &'a Value,
    pub(crate) step_id: Uuid,
}

/// Makes `run` `WAITING` at `parked`. The wait's start stays `step_started_at`.
pub(crate) async fn park(tx: &mut TenantTx<'_>, run: Uuid, parked: Parked<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_run SET current_state = $3, state = $4, attempt = $5, wake = NULL, awaiting = $6, \
                waiting = $7, step_id = $8, step_started_at = COALESCE(step_started_at, now()), \
                status = 'WAITING', started_at = COALESCE(started_at, now()), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(parked.current)
    .bind(parked.state)
    .bind(parked.attempt)
    .bind(parked.awaiting)
    .bind(parked.waiting)
    .bind(parked.step_id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The oldest `PENDING` signal `name` with `key` (`None` matches only a signal without one) of
/// the root run `root`, now `DELIVERED` to the step `step`: its payload (spec p3/08 C9). The
/// caller holds the root's lock.
pub(crate) async fn take_pending(
    tx: &mut TenantTx<'_>,
    root: Uuid,
    name: &str,
    key: Option<&str>,
    step: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let taken: Option<(Uuid, Option<Value>)> = sqlx::query_as(
        "UPDATE flow_signal SET status = 'DELIVERED', delivered_to_id = $5, delivered_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = (SELECT id FROM flow_signal \
             WHERE tenant_id = $1 AND run_id = $2 AND status = 'PENDING' AND name = $3 \
               AND key IS NOT DISTINCT FROM $4 ORDER BY created_at, id LIMIT 1) \
         RETURNING id, payload",
    )
    .bind(tx.tenant().as_uuid())
    .bind(root)
    .bind(name)
    .bind(key)
    .bind(step)
    .fetch_optional(tx.conn())
    .await?;
    Ok(taken.map(|(_, payload)| payload.unwrap_or(Value::Null)))
}

/// The payload of signal `id`, `None` when it is gone.
pub(crate) async fn signal_payload(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Value>, sqlx::Error> {
    let row: Option<(Option<Value>,)> =
        sqlx::query_as("SELECT payload FROM flow_signal WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
    Ok(row.map(|(payload,)| payload.unwrap_or(Value::Null)))
}

/// The `PENDING` signals of the root run `run`, now `DISCARDED`: the run ended (spec p3/08 C13).
pub(crate) async fn discard_signals(tx: &mut TenantTx<'_>, run: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_signal SET status = 'DISCARDED', updated_at = now() \
         WHERE tenant_id = $1 AND run_id = $2 AND status = 'PENDING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The run of `root`'s tree whose wait started first among those waiting for signal `name`
/// with `key` and not yet given one, `FOR UPDATE` (spec p3/08 C9). The caller holds the root's
/// lock.
pub(crate) async fn waiting_for(
    tx: &mut TenantTx<'_>,
    root: Uuid,
    name: &str,
    key: Option<&str>,
) -> Result<Option<Run>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ",
        run_columns!(),
        " FROM flow_run WHERE tenant_id = $1 AND root_run_id = $2 AND status = 'WAITING' \
           AND awaiting->>'kind' = 'signal' AND awaiting->>'name' = $3 \
           AND (awaiting->>'key') IS NOT DISTINCT FROM $4 AND NOT (awaiting ? 'delivered') \
         ORDER BY step_started_at, id LIMIT 1 FOR UPDATE"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(root)
    .bind(name)
    .bind(key)
    .fetch_optional(tx.conn())
    .await
}

/// Marks `run`'s wait as given the signal `signal`: no other signal and no timeout ends it.
pub(crate) async fn mark_delivered(tx: &mut TenantTx<'_>, run: Uuid, signal: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_run SET awaiting = awaiting || jsonb_build_object('delivered', $3::text), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(signal.to_string())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// How many `PENDING` signals the root run `run` holds.
pub(crate) async fn pending_signals(tx: &mut TenantTx<'_>, run: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM flow_signal WHERE tenant_id = $1 AND run_id = $2 AND status = 'PENDING'")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .fetch_one(tx.conn())
        .await
}

/// A child of a wait, as its parent reads it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct Child {
    pub(crate) child_index: i32,
    pub(crate) status: String,
    pub(crate) output: Option<Value>,
    pub(crate) error: Option<Value>,
}

/// The children `run` started for its wait `wait`, by index.
pub(crate) async fn children(tx: &mut TenantTx<'_>, run: Uuid, wait: Uuid) -> Result<Vec<Child>, sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(child_index, 0) AS child_index, status, output, error FROM flow_run \
         WHERE tenant_id = $1 AND parent_run_id = $2 AND parent_wait = $3 ORDER BY child_index",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(wait)
    .fetch_all(tx.conn())
    .await
}

/// The record a run ran against (kn-dev spec p3/07 C8): its collection and id, and for a run
/// that starts, the run state's `$.record` (with a record run's `$.trigger`) a full retry runs on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RunRecord<'a> {
    pub(crate) collection: &'a str,
    pub(crate) id: Uuid,
    pub(crate) state: Option<&'a Value>,
}

/// A run to insert: a launch, a retry or a child.
pub(crate) struct NewRun<'a> {
    pub(crate) id: Uuid,
    pub(crate) flow_id: Option<Uuid>,
    pub(crate) flow_name: &'a str,
    pub(crate) flow_version: i32,
    pub(crate) test: bool,
    pub(crate) trigger: &'a Value,
    pub(crate) input: &'a Value,
    pub(crate) actor_id: Option<Uuid>,
    /// The service principal the actor acts through (kn-dev spec p5/01 C21).
    pub(crate) actor_via: Option<Uuid>,
    pub(crate) actor_source: &'static str,
    pub(crate) parent_run_id: Option<Uuid>,
    pub(crate) root_run_id: Uuid,
    pub(crate) job_run_id: Option<Uuid>,
    pub(crate) depth: i32,
    pub(crate) machine: &'a str,
    pub(crate) step_logging: &'a str,
    pub(crate) parent_wait: Option<Uuid>,
    pub(crate) child_index: Option<i32>,
    /// The chain depth (spec p3/09 C10); `None`: the parent's, else `0`.
    pub(crate) chain_depth: Option<i32>,
    /// The event that started it (spec p3/09 C6).
    pub(crate) trigger_event: Option<Uuid>,
    /// The record it runs against (spec p3/07 C8).
    pub(crate) record: Option<RunRecord<'a>>,
    /// Its node context (kn-dev spec p9/06 R11–R17): a child's is its parent's.
    pub(crate) context: StoredContext,
    /// The fan-out tick that started it (R24).
    pub(crate) fan_out_job_run_id: Option<Uuid>,
}

/// The `flow_display_name` a new run takes (kn-dev spec p3/12 C7): the `displayName` of the
/// version it pins (`$3` the flow, `$5` the version), else its flow name (`$4`).
macro_rules! display_name {
    () => {
        "COALESCE((SELECT v.snapshot->>'displayName' FROM record_version v \
                   JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
                   WHERE v.tenant_id = $2 AND c.name = 'flows' AND v.record_id = $3 \
                     AND v.version_number = $5), $4)"
    };
}

/// Inserts a `QUEUED` run (the engine's own: a child run or a scheduled run).
pub(crate) async fn insert(tx: &mut TenantTx<'_>, run: NewRun<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(concat!(
        "INSERT INTO flow_run (id, tenant_id, flow_id, flow_name, flow_version, status, test, trigger, input, \
                               actor_id, actor_source, parent_run_id, root_run_id, job_run_id, depth, machine, \
                               step_logging, parent_wait, child_index, chain_depth, trigger_event, \
                               record_collection, record_id, record_state, flow_display_name, queued_at, \
                               updated_at, actor_via, org_node_id, org_assignment_id, bound_at, fan_out_job_run_id) \
         VALUES ($1, $2, $3, $4, $5, 'QUEUED', $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, \
                 COALESCE($19, (SELECT p.chain_depth FROM flow_run p WHERE p.tenant_id = $2 AND p.id = $11), 0), \
                 $20, $21, $22, $23, ",
        display_name!(),
        ", now(), now(), $24, $25, $26, to_timestamp($27::bigint / 1000000.0), $28)"
    ))
    .bind(run.id)
    .bind(tx.tenant().as_uuid())
    .bind(run.flow_id)
    .bind(run.flow_name)
    .bind(run.flow_version)
    .bind(run.test)
    .bind(run.trigger)
    .bind(run.input)
    .bind(run.actor_id)
    .bind(run.actor_source)
    .bind(run.parent_run_id)
    .bind(run.root_run_id)
    .bind(run.job_run_id)
    .bind(run.depth)
    .bind(run.machine)
    .bind(run.step_logging)
    .bind(run.parent_wait)
    .bind(run.child_index)
    .bind(run.chain_depth)
    .bind(run.trigger_event.map(|id| id.to_string()))
    .bind(run.record.map(|r| r.collection))
    .bind(run.record.map(|r| r.id))
    .bind(run.record.and_then(|r| r.state))
    .bind(run.actor_via)
    .bind(run.context.node)
    .bind(run.context.assignment)
    .bind(run.context.bound_us)
    .bind(run.fan_out_job_run_id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A run created `FAILED` without input (spec p3/09 C8, C10; p3/07 C5, C7): an event or record
/// run whose actor is missing or inactive, or whose chain is too deep. It holds no run state and
/// nothing is enqueued.
pub(crate) struct RefusedRun<'a> {
    pub(crate) id: Uuid,
    pub(crate) flow_id: Uuid,
    pub(crate) flow_name: &'a str,
    pub(crate) flow_version: i32,
    pub(crate) trigger: &'a Value,
    pub(crate) error: &'a Value,
    pub(crate) chain_depth: i32,
    pub(crate) trigger_event: Uuid,
    /// Who it would have acted as: `RUN_AS`, or `WRITER` for a record run (spec p3/07 C5).
    pub(crate) actor_source: &'static str,
    /// A record run's record, without state (spec p3/07 C8).
    pub(crate) record: Option<RunRecord<'a>>,
    /// The node it sits at: the root, unless it acts through an assignment (kn-dev spec p9/06
    /// R1's check), so a refused run without one sits at the root.
    pub(crate) context: Option<StoredContext>,
}

/// Inserts a [`RefusedRun`].
pub(crate) async fn insert_refused(tx: &mut TenantTx<'_>, run: RefusedRun<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(concat!(
        "INSERT INTO flow_run (id, tenant_id, flow_id, flow_name, flow_version, status, test, trigger, input, error, \
                               actor_source, root_run_id, chain_depth, trigger_event, record_collection, \
                               record_id, flow_display_name, queued_at, finished_at, updated_at, \
                               org_node_id, org_assignment_id, bound_at) \
         VALUES ($1, $2, $3, $4, $5, 'FAILED', false, $6, '{}', $7, $10, $1, $8, $9, $11, $12, ",
        display_name!(),
        ", now(), now(), now(), COALESCE($13, $2), $14, COALESCE(to_timestamp($15::bigint / 1000000.0), now()))"
    ))
    .bind(run.id)
    .bind(tx.tenant().as_uuid())
    .bind(run.flow_id)
    .bind(run.flow_name)
    .bind(run.flow_version)
    .bind(run.trigger)
    .bind(run.error)
    .bind(run.chain_depth)
    .bind(run.trigger_event.to_string())
    .bind(run.actor_source)
    .bind(run.record.map(|r| r.collection))
    .bind(run.record.map(|r| r.id))
    .bind(run.context.map(|c| c.node))
    .bind(run.context.and_then(|c| c.assignment))
    .bind(run.context.map(|c| c.bound_us))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Sets the engine's columns of a root run the API created (a launch or a retry).
pub(crate) async fn adopt(tx: &mut TenantTx<'_>, run: Uuid, step_logging: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE flow_run SET root_run_id = id, depth = 0, machine = '', step_logging = $3 \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(step_logging)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// One step row.
pub(crate) struct Step<'a> {
    pub(crate) id: Uuid,
    pub(crate) run: Uuid,
    pub(crate) sequence: i32,
    pub(crate) state_name: &'a str,
    pub(crate) state_type: &'a str,
    pub(crate) tool: Option<&'a str>,
    pub(crate) status: &'static str,
    pub(crate) attempt: i32,
    pub(crate) caught: bool,
    pub(crate) retrying: bool,
    pub(crate) input: Option<&'a Value>,
    pub(crate) output: Option<&'a Value>,
    pub(crate) truncated: bool,
    pub(crate) error: Option<&'a Value>,
}

/// Writes step `step`, or ends the `RUNNING` or `WAITING` row of its id. Its start is the
/// attempt's start on the run (`step_started_at`), else now.
pub(crate) async fn write_step(tx: &mut TenantTx<'_>, step: Step<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO flow_run_step (id, tenant_id, run_id, sequence, state_name, state_type, tool, status, attempt, \
                                    caught, retrying, input, output, truncated, error, started_at, finished_at, \
                                    duration_ms, updated_at, org_node_id) \
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, s.started, \
                CASE WHEN $8 IN ('RUNNING', 'WAITING') THEN NULL ELSE now() END, \
                CASE WHEN $8 IN ('RUNNING', 'WAITING') THEN NULL \
                     ELSE (extract(epoch FROM now() - s.started) * 1000)::integer END, now(), s.node \
         FROM (SELECT COALESCE((SELECT step_started_at FROM flow_run WHERE tenant_id = $2 AND id = $3), now()) \
                      AS started, \
                      COALESCE((SELECT org_node_id FROM flow_run WHERE tenant_id = $2 AND id = $3), $2) AS node) s \
         ON CONFLICT (id) DO UPDATE SET status = EXCLUDED.status, caught = EXCLUDED.caught, \
                retrying = EXCLUDED.retrying, output = EXCLUDED.output, truncated = EXCLUDED.truncated, \
                error = EXCLUDED.error, finished_at = EXCLUDED.finished_at, \
                duration_ms = (extract(epoch FROM now() - flow_run_step.started_at) * 1000)::integer, \
                updated_at = now()",
    )
    .bind(step.id)
    .bind(tx.tenant().as_uuid())
    .bind(step.run)
    .bind(step.sequence)
    .bind(step.state_name)
    .bind(step.state_type)
    .bind(step.tool)
    .bind(step.status)
    .bind(step.attempt)
    .bind(step.caught)
    .bind(step.retrying)
    .bind(step.input)
    .bind(step.output)
    .bind(step.truncated)
    .bind(step.error)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The newest metadata history version of flow `flow` and its snapshot (C3).
pub(crate) async fn newest_version(tx: &mut TenantTx<'_>, flow: Uuid) -> Result<Option<(i32, Value)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT v.version_number, v.snapshot FROM record_version v \
         JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND c.name = 'flows' AND v.record_id = $2 AND v.change_type <> 'DELETED' \
         ORDER BY v.version_number DESC LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(flow)
    .fetch_optional(tx.conn())
    .await
}

/// The snapshot of version `version` of flow `flow`.
pub(crate) async fn version(tx: &mut TenantTx<'_>, flow: Uuid, version: i32) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT v.snapshot FROM record_version v \
         JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND c.name = 'flows' AND v.record_id = $2 AND v.version_number = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(flow)
    .bind(version)
    .fetch_optional(tx.conn())
    .await
}

/// A flow by name, as a subflow or a scheduled run finds it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct FlowRow {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) active: bool,
    pub(crate) input_schema: Option<Value>,
    pub(crate) trigger: Value,
}

/// The flow `name`.
pub(crate) async fn flow_by_name(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<FlowRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, active, input_schema, trigger FROM flow WHERE tenant_id = $1 AND name = $2")
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await
}

/// The flow `id`.
pub(crate) async fn flow_by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<FlowRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, active, input_schema, trigger FROM flow WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// A run a retry starts from (C13).
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct RetrySource {
    pub(crate) status: String,
    pub(crate) parent_run_id: Option<Uuid>,
    pub(crate) flow_id: Option<Uuid>,
    pub(crate) flow_name: String,
    pub(crate) flow_display_name: String,
    pub(crate) flow_version: i32,
    pub(crate) input: Value,
    pub(crate) test: bool,
    pub(crate) actor_id: Option<Uuid>,
    pub(crate) actor_via: Option<Uuid>,
    pub(crate) resume_state: Option<Value>,
    pub(crate) resume_at: Option<String>,
    pub(crate) chain_depth: i32,
    pub(crate) record_collection: Option<String>,
    pub(crate) record_id: Option<Uuid>,
    pub(crate) record_state: Option<Value>,
    pub(crate) org_node_id: Uuid,
    pub(crate) org_assignment_id: Option<Uuid>,
}

/// The run `id` as a retry reads it.
pub(crate) async fn retry_source(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<RetrySource>, sqlx::Error> {
    sqlx::query_as(
        "SELECT status, parent_run_id, flow_id, flow_name, flow_display_name, flow_version, input, test, actor_id, actor_via, \
                resume_state, resume_at, chain_depth, record_collection, record_id, record_state, \
                org_node_id, org_assignment_id \
         FROM flow_run WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
}

/// A `flow-tools` row, as a task reads it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct ToolRow {
    pub(crate) kind: String,
    pub(crate) owner: Option<String>,
    pub(crate) input_schema: Option<Value>,
    pub(crate) output_schema: Option<Value>,
    pub(crate) errors: Option<Value>,
    pub(crate) timeout_seconds: Option<i32>,
    pub(crate) max_timeout_seconds: Option<i32>,
    pub(crate) retry: Option<Value>,
    pub(crate) flow: Option<String>,
    /// Kind `api-operation` (kn-dev spec p6/10 C3): the `apis` item and its operation.
    pub(crate) api: Option<String>,
    pub(crate) operation: Option<String>,
    /// Kind `connector-operation` (kn-dev spec p10/16 R25): the `connectors` item.
    pub(crate) connector: Option<String>,
}

/// The tool `key`.
pub(crate) async fn tool(tx: &mut TenantTx<'_>, key: &str) -> Result<Option<ToolRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT kind, owner, input_schema, output_schema, errors, timeout_seconds, max_timeout_seconds, retry, flow, \
                api, operation, connector \
         FROM flow_tool \
         WHERE tenant_id = $1 AND key = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(key)
    .fetch_optional(tx.conn())
    .await
}

/// The runs of flow `flow` that are not final, oldest first, at most `limit` (C17).
pub(crate) async fn active_runs<'e, E>(conn: E, tenant: Uuid, flow: Uuid, limit: i64) -> Result<Vec<Uuid>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_scalar(
        "SELECT id FROM flow_run WHERE tenant_id = $1 AND flow_id = $2 \
         AND status NOT IN ('SUCCEEDED', 'FAILED', 'CANCELLED') ORDER BY queued_at LIMIT $3",
    )
    .bind(tenant)
    .bind(flow)
    .bind(limit)
    .fetch_all(conn)
    .await
}

/// The flow run a scheduled job run started, if any (C16: idempotent).
pub(crate) async fn run_of_job(tx: &mut TenantTx<'_>, job_run: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM flow_run WHERE tenant_id = $1 AND job_run_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(job_run)
        .fetch_optional(tx.conn())
        .await
}

/// Whether `event` already started a run of `flow` (spec p3/09 C6): `(flow, triggerEvent)` is
/// unique, so a redelivery starts none.
pub(crate) async fn started(tx: &mut TenantTx<'_>, flow: Uuid, event: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM flow_run WHERE tenant_id = $1 AND flow_id = $2 AND trigger_event = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(flow)
    .bind(event.to_string())
    .fetch_one(tx.conn())
    .await
}

/// The chain depth of runs an event starts (spec p3/09 C10): one past the run its correlation id
/// names, else `0`.
pub(crate) async fn chain_depth(tx: &mut TenantTx<'_>, correlation_id: Option<&str>) -> Result<i32, sqlx::Error> {
    let Some(run) = correlation_id.and_then(|id| Uuid::parse_str(id).ok()) else {
        return Ok(0);
    };
    let depth: Option<i32> = sqlx::query_scalar("SELECT chain_depth FROM flow_run WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .fetch_optional(tx.conn())
        .await?;
    Ok(depth.map_or(0, |depth| depth.saturating_add(1)))
}

/// `user` when it is an active user of the transaction's tenant.
pub(crate) async fn active_user_id(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM platform_user WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE'")
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await
}

/// The id of the active user `email` names.
pub(crate) async fn active_user(tx: &mut TenantTx<'_>, email: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM platform_user WHERE tenant_id = $1 AND lower(email) = lower($2) AND status = 'ACTIVE'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(email)
    .fetch_optional(tx.conn())
    .await
}

/// A flow as the webhook receiver starts it (spec p3/14): its trigger and run-as user.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct WebhookFlowRow {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) active: bool,
    pub(crate) trigger: Value,
    pub(crate) run_as: Option<String>,
}

/// The flow `name`, with its trigger and run-as user, locked against a concurrent change.
pub(crate) async fn webhook_flow(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<WebhookFlowRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, active, trigger, run_as FROM flow WHERE tenant_id = $1 AND name = $2 FOR SHARE")
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await
}

/// The id of the tenant credential `name`, locked against a concurrent change (spec p3/14 C8).
pub(crate) async fn credential_for_share(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM credential WHERE tenant_id = $1 AND name = $2 FOR SHARE")
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await
}

/// Whether a run of `flow` already holds `delivery` as its `trigger_delivery` (spec p3/14 C10).
pub(crate) async fn delivered(tx: &mut TenantTx<'_>, flow: Uuid, delivery: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM flow_run WHERE tenant_id = $1 AND flow_id = $2 AND trigger_delivery = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(flow)
    .bind(delivery)
    .fetch_one(tx.conn())
    .await
}

/// `flow`'s `QUEUED` runs, counted up to `cap` (spec p3/14 C9).
pub(crate) async fn queued(tx: &mut TenantTx<'_>, flow: Uuid, cap: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT 1 FROM flow_run WHERE tenant_id = $1 AND flow_id = $2 AND status = 'QUEUED' \
         LIMIT $3) q",
    )
    .bind(tx.tenant().as_uuid())
    .bind(flow)
    .bind(cap)
    .fetch_one(tx.conn())
    .await
}

/// Inserts a `QUEUED` webhook run holding `delivery`, unless a run of its flow already holds it:
/// whether it inserted (spec p3/14 C10). A concurrent delivery of the same id waits on the unique
/// index and inserts nothing.
pub(crate) async fn insert_delivered(
    tx: &mut TenantTx<'_>,
    run: NewRun<'_>,
    delivery: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(concat!(
        "INSERT INTO flow_run (id, tenant_id, flow_id, flow_name, flow_version, status, test, trigger, input, \
                               actor_id, actor_source, parent_run_id, root_run_id, job_run_id, depth, machine, \
                               step_logging, parent_wait, child_index, trigger_delivery, chain_depth, \
                               flow_display_name, queued_at, updated_at, org_node_id, org_assignment_id, bound_at) \
         VALUES ($1, $2, $3, $4, $5, 'QUEUED', $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, \
                 COALESCE($20, 0), ",
        display_name!(),
        ", now(), now(), $21, $22, to_timestamp($23::bigint / 1000000.0)) \
         ON CONFLICT (tenant_id, flow_id, trigger_delivery) WHERE trigger_delivery IS NOT NULL DO NOTHING"
    ))
    .bind(run.id)
    .bind(tx.tenant().as_uuid())
    .bind(run.flow_id)
    .bind(run.flow_name)
    .bind(run.flow_version)
    .bind(run.test)
    .bind(run.trigger)
    .bind(run.input)
    .bind(run.actor_id)
    .bind(run.actor_source)
    .bind(run.parent_run_id)
    .bind(run.root_run_id)
    .bind(run.job_run_id)
    .bind(run.depth)
    .bind(run.machine)
    .bind(run.step_logging)
    .bind(run.parent_wait)
    .bind(run.child_index)
    .bind(delivery)
    .bind(run.chain_depth)
    .bind(run.context.node)
    .bind(run.context.assignment)
    .bind(run.context.bound_us)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The input schema runs of a flow are checked against: its own `inputSchema`, or for an event
/// flow its `event-types` entry's (spec p3/09 C9).
pub(crate) async fn input_schema_of(
    tx: &mut TenantTx<'_>,
    own: Option<&Value>,
    trigger: &Value,
) -> Result<Option<Value>, sqlx::Error> {
    if let Some(schema) = own.filter(|schema| !schema.is_null()) {
        return Ok(Some(schema.clone()));
    }
    let Some(event) = crate::events::event_of(trigger) else {
        return Ok(None);
    };
    let schema: Option<Option<Value>> =
        sqlx::query_scalar("SELECT input_schema FROM event_type WHERE tenant_id = $1 AND name = $2")
            .bind(tx.tenant().as_uuid())
            .bind(event)
            .fetch_optional(tx.conn())
            .await?;
    Ok(schema.flatten())
}

/// The run state's `$.record` (and a record run's `$.trigger`) run `id` started with (kn-dev spec
/// p3/07 C8, C9): a launch's that named a record, a record run's, or the original's of a retry.
pub(crate) async fn record_state(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query_scalar("SELECT record_state FROM flow_run WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map(Option::flatten)
}
