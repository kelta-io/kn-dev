//! The engine (spec p3/03 C4–C12, C19): the handler of the queue job `core.flow-step`.
//!
//! Every job locks its run tree's root, then its run, so two jobs of one tree never deadlock.
//! A job whose token is not the run's (`wake`) is stale and ends at once: a crash re-executes
//! at most the state in flight. A state that runs pure (pass, choice, succeed, fail) or starts
//! child runs (a subflow, parallel branches, map items) writes its step, the new run state and
//! the next job in one transaction. A parent that waits holds no worker: each child that ends
//! enqueues the parent's wake, and the wake reads the children. A tool of [`crate::Tools`] runs
//! between two transactions under the task's timeout (C8); a step tool (kn-dev spec p3/06 C7) in
//! a savepoint of the second, which commits only with the step.
//!
//! A wait (spec p3/08) that has not ended parks its run `WAITING` with no step job: a time
//! wait's resume job runs at its due time, a signal wait's when a signal is delivered to it (or
//! at its timeout). Each acts only while the run still waits on that wait (C4).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_flows::errors::{self, FlowError, Route};
use core_flows::interpret::{self, Action, Wait};
use core_flows::log::{self, Level};
use core_flows::state::{self, RunInfo, Start};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use kn_db::{Db, TenantId, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobError, JobPolicy, JobQueue, NewJob, Outcome};
use kn_outbox::{Outbox, PendingReceipt};
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::module_tasks;
use crate::store::{self, Child, End, NewRun, Parked, Position, Run, Step};
use crate::tools::{
    ApiAnswer, ApiCall, ApiEntry, ConnectorAnswer, ConnectorEntry, ConnectorTool, ModuleAnswer, ModuleEntry,
    ModuleTool, StepTool, Tool, ToolAnswer, ToolCall, Tools,
};
use crate::{INVOKE, RunLimits, STEP_KIND};

/// A task's timeout when neither it nor its tool sets one (rule 8: every call has one).
const DEFAULT_TASK_TIMEOUT: u64 = 60;
/// The tool kind of an installed module's action, which the module host calls (kn-dev spec p4/04
/// C3).
const MODULE: &str = "module";

/// The tool kind of an API's operation, which kn-core's API caller sends (kn-dev spec p6/10 C3).
const API_OPERATION: &str = "api-operation";
/// The `flow-tools` kind of a connector operation (kn-dev spec p10/16 R25).
const CONNECTOR_OPERATION: &str = "connector-operation";
/// The signal a connector request's terminal status sends to the run that waits on it (R26).
pub const CONNECTOR_RESULT: &str = "connector-result";
/// The most definitions the engine keeps (flow versions never change, C3).
const DEFINITIONS_KEPT: usize = 512;

/// The flow engine: the `core.flow-step` handler.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    db: Db,
    settings: Settings,
    queue: JobQueue,
    outbox: Outbox,
    tools: Tools,
    definitions: Mutex<HashMap<(TenantId, Uuid, i32), Arc<Value>>>,
}

/// What a step job was enqueued for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// Run the current state, if the run's token is still this one.
    Step(Uuid),
    /// A child of the wait ended.
    Child(Uuid),
    /// The wait passed the state's `timeoutSeconds`.
    WaitTimeout(Uuid),
    /// A time wait's due time came (spec p3/08 C4).
    Resume(Uuid),
    /// A signal was delivered to the wait (spec p3/08 C9).
    Signal(Uuid, Uuid),
    /// The module completed the task the wait is for (kn-dev spec p4/04 C12).
    Task(Uuid),
    /// A step tool is checking whether its persisted target has settled.
    StepWait(Uuid),
    /// The run passed its deadline.
    Deadline,
}

fn uuid_at(payload: &Value, key: &str) -> Option<Uuid> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
}

fn parse(payload: &Value) -> Option<(Uuid, Wake)> {
    let run = uuid_at(payload, "runId")?;
    let wake = if payload.get("deadline").and_then(Value::as_bool) == Some(true) {
        Wake::Deadline
    } else if let Some(wait) = uuid_at(payload, "wait") {
        if payload.get("timeout").and_then(Value::as_bool) == Some(true) {
            Wake::WaitTimeout(wait)
        } else if payload.get("resume").and_then(Value::as_bool) == Some(true) {
            Wake::Resume(wait)
        } else if payload.get("task").and_then(Value::as_bool) == Some(true) {
            Wake::Task(wait)
        } else if payload.get("stepWait").and_then(Value::as_bool) == Some(true) {
            Wake::StepWait(wait)
        } else if let Some(signal) = uuid_at(payload, "signal") {
            Wake::Signal(wait, signal)
        } else {
            Wake::Child(wait)
        }
    } else {
        Wake::Step(uuid_at(payload, "token")?)
    };
    Some((run, wake))
}

/// A step job: a few attempts for the database, and a timeout above the state's.
fn step_job(payload: Value, delay: Duration, timeout: Duration) -> NewJob {
    NewJob::new(STEP_KIND, payload).after(delay).with_policy(JobPolicy {
        max_attempts: 3,
        backoff: Duration::from_secs(5),
        timeout,
    })
}

/// A job of `payload` that runs at `at`, never before (spec p3/08 C2): the queue's clock may
/// trail this one, so the delay is rounded up, and a resume that comes early waits again.
fn job_at(payload: Value, at: Timestamp) -> NewJob {
    let delay = Duration::try_from(at.duration_since(Timestamp::now())).unwrap_or(Duration::ZERO);
    step_job(payload, delay + Duration::from_millis(100), Duration::from_secs(60))
}

/// The queue timeout of the step job that runs `state`: a task's own timeout and a minute,
/// a minute for anything else.
fn step_timeout(state: Option<&Value>) -> Duration {
    let task = state
        .filter(|s| interpret::state_type(s) == "task")
        .map(|s| s.get("timeoutSeconds").and_then(Value::as_u64).unwrap_or(300));
    Duration::from_secs(task.unwrap_or(0) + 60)
}

/// Places a run at `at` (else its machine's `startAt`) with `run_state` and enqueues its first
/// step job, and its deadline job when `deadline` (seconds) is set. Used by launches, retries,
/// scheduled runs and child runs.
pub(crate) async fn begin(
    tx: &mut TenantTx<'_>,
    queue: &JobQueue,
    run: Uuid,
    machine: &Value,
    at: Option<&str>,
    run_state: &Value,
    deadline: Option<u64>,
) -> Result<(), JobError> {
    let at = at.or_else(|| interpret::start(machine)).unwrap_or_default().to_owned();
    let token = Uuid::now_v7();
    store::place(tx, run, &at, run_state, token, deadline).await?;
    // Kn-dev spec p9/06 R7, R17: the run's jobs carry the run's context, read from its row.
    let stored = store::context_of(tx, run)
        .await?
        .ok_or_else(|| JobError::Invalid(format!("the run {run} is not in reach")))?;
    let context = stored.narrowed(tx).await?;
    let timeout = step_timeout(interpret::state(machine, &at));
    let payload = json!({"runId": run, "token": token});
    queue
        .enqueue(tx, &context, step_job(payload, Duration::ZERO, timeout))
        .await?;
    if let Some(seconds) = deadline {
        let payload = json!({"runId": run, "deadline": true});
        queue
            .enqueue(
                tx,
                &context,
                step_job(payload, Duration::from_secs(seconds), Duration::from_secs(60)),
            )
            .await?;
    }
    Ok(())
}

/// Enqueues `job` for `run` at the run's context (kn-dev spec p9/06 R7, R17).
pub(crate) async fn enqueue_for(
    queue: &JobQueue,
    tx: &mut TenantTx<'_>,
    run: &Run,
    job: NewJob,
) -> Result<(), JobError> {
    let context = run.stored_context().narrowed(tx).await?;
    queue.enqueue(tx, &context, job).await?;
    Ok(())
}

/// The flow `definition`'s state machine of a run snapshot (a `flows` version's attributes).
pub(crate) fn definition_of(snapshot: &Value) -> Value {
    snapshot.get("definition").cloned().unwrap_or_else(|| json!({}))
}

/// One state of a run being executed.
struct Ctx {
    run: Run,
    definition: Arc<Value>,
    name: String,
    state: Value,
    raw: Value,
    sequence: i32,
    step_id: Uuid,
    level: Level,
    limits: RunLimits,
}

impl Ctx {
    fn state_type(&self) -> &str {
        interpret::state_type(&self.state)
    }

    fn tool(&self) -> Option<&str> {
        self.state.get("tool").and_then(Value::as_str)
    }

    fn machine(&self) -> Option<&Value> {
        interpret::machine(&self.definition, &self.run.machine)
    }
}

/// What a step needs after its transaction.
enum Stepped {
    /// Committed; nothing more.
    Done,
    /// Call a tool, then end the step in a second transaction.
    Call(InlineCall),
    /// Prepare a step tool, then call it and end the step in a second transaction.
    Step(Box<StepCall>),
}

/// A step tool's call (kn-dev spec p3/06 C7).
struct StepCall {
    tool: Arc<dyn StepTool>,
    parameters: Value,
    written: Option<Value>,
    step_id: Uuid,
    call_id: Uuid,
    timeout: Duration,
    token: Uuid,
    actor: Option<Uuid>,
    actor_via: Option<Uuid>,
    root: Uuid,
    flow_id: Option<Uuid>,
    record: Option<Value>,
}

/// What an inline call runs.
enum Called {
    /// A core tool.
    Tool(Arc<dyn Tool>),
    /// A module's action (kn-dev spec p4/04 C3).
    Module(Arc<dyn ModuleTool>, Box<ModuleEntry>),
    /// An API's operation, prepared in the step's transaction (kn-dev spec p6/10 C7).
    Api(Box<dyn ApiCall>),
    /// A connector's operation (kn-dev spec p10/16 R25).
    Connector(Arc<dyn ConnectorTool>, Box<ConnectorEntry>),
}

impl Called {
    /// Kn-dev spec p4/07 C20: a module action's call names the task visit (spec p3/10 C3's call
    /// id, made when the run enters the state), the same for every attempt of the visit.
    fn name_the_visit(&mut self, call_id: Uuid) {
        if let Self::Module(_, entry) = self {
            entry.visit_id = call_id;
        }
    }

    /// Kn-dev spec p4/04 C2: a module action's call carries the task's timeouts as written, so
    /// the module host fills an absent one from the action.
    fn bounded(mut self, timeout_seconds: Option<u64>, max_timeout_seconds: Option<u64>) -> Self {
        if let Self::Module(_, entry) = &mut self {
            entry.timeout_seconds = timeout_seconds;
            entry.max_timeout_seconds = max_timeout_seconds;
        }
        self
    }
}

struct InlineCall {
    tool: Called,
    parameters: Value,
    step_id: Uuid,
    call_id: Uuid,
    timeout: Duration,
    token: Uuid,
}

/// How a step ended, for its log row.
struct Logged<'a> {
    status: &'static str,
    output: Option<&'a Value>,
    error: Option<&'a FlowError>,
    caught: bool,
    retrying: bool,
    ends_run: bool,
}

impl<'a> Logged<'a> {
    fn ok(output: &'a Value) -> Self {
        Self {
            status: "SUCCEEDED",
            output: Some(output),
            error: None,
            caught: false,
            retrying: false,
            ends_run: false,
        }
    }

    /// A step that has not ended: `RUNNING` (its children run) or `WAITING` (spec p3/08 C5).
    fn open(status: &'static str) -> Self {
        Self {
            status,
            output: None,
            error: None,
            caught: false,
            retrying: false,
            ends_run: false,
        }
    }

    fn failed(error: &'a FlowError, ends_run: bool) -> Self {
        Self {
            status: "FAILED",
            output: None,
            error: Some(error),
            caught: false,
            retrying: false,
            ends_run,
        }
    }
}

fn is_final(status: &str) -> bool {
    store::FINAL.contains(&status)
}

impl Engine {
    /// The engine on `queue` (the workers' own, so a step that enqueues the next can wake them),
    /// with the step-job tools `tools`; `outbox` commits a step tool's events with its step.
    pub fn new(db: Db, settings: Settings, queue: JobQueue, outbox: Outbox, tools: Tools) -> Self {
        Self(Arc::new(Inner {
            db,
            settings,
            queue,
            outbox,
            tools,
            definitions: Mutex::new(HashMap::new()),
        }))
    }
}

impl Engine {
    /// Kn-dev spec p9/12 R17, R41 (p9/06 R4's ending): fails `run_id` with `Flow.OrgContextEnded`
    /// and `reason` in `tx`, its tree locked first; its waits close, its signals drop and the runs
    /// below it are cancelled as any failure does. `false` when the run is gone or already final.
    /// The caller decides which runs end, and holds or skips their locks.
    ///
    /// # Errors
    /// The run's statements.
    pub async fn end_context(&self, tx: &mut TenantTx<'_>, run_id: Uuid, reason: &str) -> Result<bool, JobError> {
        let Some(run) = lock_tree(tx, run_id).await? else {
            return Ok(false);
        };
        if run.is_final() {
            return Ok(false);
        }
        self.0.fail(tx, &run, errors::org_context_ended(reason)).await?;
        Ok(true)
    }
}

/// The span of one flow step.
pub const STEP_SPAN: &str = "kn.flow.step";

impl Handler for Engine {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        // One step of a run, under the job run's span; the claimed job names its tenant
        // (kn-dev spec p5/17 C5).
        let span = tracing::info_span!(STEP_SPAN, job.id = %job.id);
        kn_telemetry::tenant::record(&span, job.tenant.id().as_uuid());
        tracing::Instrument::instrument(
            async move {
                match self.0.attempt(job).await {
                    Ok(outcome) => outcome,
                    Err(e) => Outcome::Retry(format!("the flow step could not be recorded: {e}")),
                }
            },
            span,
        )
        .boxed()
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        async move {
            // C19: a step job the queue gave up on (its worker died on the last attempt, or it
            // kept failing) fails its run `States.Abandoned`.
            let Some((run_id, _)) = parse(&job.payload) else {
                return Ok(());
            };
            let Some(root) = store::root_of(tx, run_id).await? else {
                return Ok(());
            };
            if root != run_id {
                store::lock(tx, root).await?;
            }
            let Some(run) = store::lock(tx, run_id).await? else {
                return Ok(());
            };
            if run.is_final() {
                return Ok(());
            }
            let cause = match why {
                GiveUp::TimedOut => "the step's worker passed its timeout".to_owned(),
                GiveUp::Exhausted(error) => format!("the step could not be recorded: {error}"),
                GiveUp::Abandoned => "the step's worker stopped on its last attempt".to_owned(),
                // Kn-dev spec p9/06 R4: the hop found the run's context ended. The run ends for
                // good, before the interpreter runs, so no Retry or Catch sees it.
                GiveUp::ContextEnded(reason) => {
                    return self.0.fail(tx, &run, errors::org_context_ended(reason.as_str())).await;
                }
            };
            self.0.fail(tx, &run, FlowError::new(errors::ABANDONED, cause)).await
        }
        .boxed()
    }
}

impl Inner {
    async fn attempt(&self, job: &Job) -> Result<Outcome, JobError> {
        let Some((run_id, wake)) = parse(&job.payload) else {
            tracing::warn!(job = %job.id, "a flow step job without a run");
            return Ok(Outcome::Done);
        };
        let limits = RunLimits::of(&self.settings, job.tenant.id()).await;
        let mut tx = self.db.begin_tenant(&job.tenant, job.binding()).await?;
        let Some(run) = lock_tree(&mut tx, run_id).await? else {
            return self.done(job, tx).await;
        };
        if run.is_final() {
            return self.done(job, tx).await;
        }
        // Kn-dev spec p9/06 R18: a step job carries its run's context; any other is a defect.
        if !run.stored_context().matches(job.context()) {
            tracing::error!(job = %job.id, run = %run.id, "a flow step job's node context differs from its run's");
            self.fail(
                &mut tx,
                &run,
                errors::org_context_ended(kn_jobs::EndReason::Mismatch.as_str()),
            )
            .await?;
            return self.done(job, tx).await;
        }
        match wake {
            Wake::Deadline => {
                let error = FlowError::new(errors::RUN_TIMEOUT, "the run passed its timeoutSeconds");
                self.fail(&mut tx, &run, error).await?;
            }
            Wake::Step(token) if run.wake == Some(token) => match self.step(&mut tx, job, run, limits).await? {
                Stepped::Done => {}
                Stepped::Call(call) => {
                    tx.commit().await?;
                    return self.call(job, run_id, call).await;
                }
                Stepped::Step(call) => {
                    tx.commit().await?;
                    return self.call_in_step(job, run_id, *call).await;
                }
            },
            Wake::Child(wait) if awaits(&run, wait) => self.wake(&mut tx, run, limits).await?,
            Wake::Resume(wait) if awaits(&run, wait) => match due(&run) {
                Some(at) if at > Timestamp::now() => {
                    let payload = json!({"runId": run.id, "wait": wait, "resume": true});
                    self.queue.enqueue(&mut tx, job.context(), job_at(payload, at)).await?;
                }
                _ => self.resume(&mut tx, run, limits, None).await?,
            },
            Wake::Signal(wait, signal) if awaits(&run, wait) => {
                let payload = store::signal_payload(&mut tx, signal).await?.unwrap_or(Value::Null);
                self.resume(&mut tx, run, limits, Some(payload)).await?;
            }
            // Kn-dev spec p4/04 C12, C13: the module completed the task, or its deadline came. A
            // completion wins over the deadline, as a delivered signal does.
            Wake::StepWait(wait) if awaits(&run, wait) => self.check_step_wait(&mut tx, run, limits).await?,
            Wake::Task(wait) if awaits(&run, wait) => self.task_ended(&mut tx, run, limits, false).await?,
            Wake::WaitTimeout(wait)
                if awaits(&run, wait) && module_tasks::awaited_task(run.awaiting.as_ref()).is_some() =>
            {
                self.task_ended(&mut tx, run, limits, true).await?;
            }
            // A signal delivered to the wait wins over its timeout (spec p3/08 C9, C11).
            Wake::WaitTimeout(wait) if awaits(&run, wait) && !delivered(&run) => {
                store::cancel_children(&mut tx, run.id, wait).await?;
                let sequence = awaited_sequence(&run);
                if let Some(ctx) = self.ctx(&mut tx, run, sequence, limits).await? {
                    let error = FlowError::new(errors::TIMEOUT, "the state passed its timeoutSeconds");
                    self.route(&mut tx, &ctx, error).await?;
                }
            }
            // Stale: the run moved on.
            Wake::Step(_)
            | Wake::Child(_)
            | Wake::WaitTimeout(_)
            | Wake::Resume(_)
            | Wake::Signal(..)
            | Wake::Task(_)
            | Wake::StepWait(_) => {}
        }
        self.done(job, tx).await
    }

    async fn done(&self, job: &Job, tx: TenantTx<'_>) -> Result<Outcome, JobError> {
        self.done_with(job, tx, Vec::new()).await
    }

    /// [`Inner::done`], committing a step tool's events `pending` with it.
    async fn done_with(
        &self,
        job: &Job,
        mut tx: TenantTx<'_>,
        pending: Vec<PendingReceipt>,
    ) -> Result<Outcome, JobError> {
        job.complete(&mut tx).await?;
        if pending.is_empty() {
            tx.commit().await?;
        } else {
            self.outbox.commit(tx, pending).await.map_err(outbox_error)?;
        }
        self.queue.wake();
        Ok(Outcome::Done)
    }

    /// The definition of `run`'s flow version, kept once read.
    async fn definition(&self, tx: &mut TenantTx<'_>, run: &Run) -> Result<Option<Arc<Value>>, JobError> {
        let Some(flow) = run.flow_id else { return Ok(None) };
        let key = (tx.tenant(), flow, run.flow_version);
        if let Some(found) = self.definitions.lock().ok().and_then(|kept| kept.get(&key).cloned()) {
            return Ok(Some(found));
        }
        let Some(snapshot) = store::version(tx, flow, run.flow_version).await? else {
            return Ok(None);
        };
        let definition = Arc::new(definition_of(&snapshot));
        if let Ok(mut kept) = self.definitions.lock() {
            if kept.len() >= DEFINITIONS_KEPT {
                kept.clear();
            }
            kept.insert(key, definition.clone());
        }
        Ok(Some(definition))
    }

    /// The state `run` is at, or `None` after failing the run when it cannot be read.
    async fn ctx(
        &self,
        tx: &mut TenantTx<'_>,
        run: Run,
        sequence: i32,
        limits: RunLimits,
    ) -> Result<Option<Ctx>, JobError> {
        match self.read_ctx(tx, run, sequence, limits).await? {
            Ok(ctx) => Ok(Some(ctx)),
            Err((run, error)) => {
                self.fail(tx, &run, error).await?;
                Ok(None)
            }
        }
    }

    /// [`Self::ctx`] without failing the run: the run and its error when its flow version or
    /// state cannot be read.
    async fn read_ctx(
        &self,
        tx: &mut TenantTx<'_>,
        run: Run,
        sequence: i32,
        limits: RunLimits,
    ) -> Result<Result<Ctx, (Run, FlowError)>, JobError> {
        let definition = self.definition(tx, &run).await?;
        let found = definition.and_then(|definition| {
            let name = run.current_state.clone()?;
            let state = interpret::state(interpret::machine(&definition, &run.machine)?, &name)?.clone();
            Some((definition, name, state))
        });
        let Some((definition, name, state)) = found else {
            let error = FlowError::new(errors::TASK_FAILED, "the run's flow version or state cannot be read");
            return Ok(Err((run, error)));
        };
        Ok(Ok(Ctx {
            raw: run.state.clone().unwrap_or_else(|| json!({})),
            level: Level::parse(Some(run.step_logging.as_str())),
            step_id: run.step_id.unwrap_or_else(Uuid::now_v7),
            run,
            definition,
            name,
            state,
            sequence,
            limits,
        }))
    }

    /// Executes `run`'s current state.
    async fn step(&self, tx: &mut TenantTx<'_>, job: &Job, run: Run, limits: RunLimits) -> Result<Stepped, JobError> {
        // A run with a step id here was calling a tool when its job stopped: the same attempt,
        // counted once, with the same idempotency key.
        let resumed = run.step_id.is_some();
        let sequence = if resumed {
            run.step_count
        } else {
            let (sequence, tree) = store::count_step(tx, &run).await?;
            if u64::try_from(tree).unwrap_or(u64::MAX) > limits.max_steps {
                let error = FlowError::new(
                    errors::STEP_LIMIT_EXCEEDED,
                    format!("the run passed flows.run.max-steps ({})", limits.max_steps),
                );
                self.fail_tree(tx, &run, error).await?;
                return Ok(Stepped::Done);
            }
            sequence
        };
        let Some(ctx) = self.ctx(tx, run, sequence, limits).await? else {
            return Ok(Stepped::Done);
        };
        let action = interpret::execute(&ctx.state, &ctx.raw, &ctx.limits.state);
        if let Action::Call { tool, parameters } = action {
            return self.task(tx, job, &ctx, &tool, parameters).await;
        }
        self.act(tx, &ctx, action).await?;
        Ok(Stepped::Done)
    }

    /// Ends the state with `action`.
    async fn act(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, action: Action) -> Result<(), JobError> {
        match action {
            Action::Next { next, state } => {
                self.log(tx, ctx, Logged::ok(&state)).await?;
                self.go(tx, ctx, &next, &state).await
            }
            Action::End { output } => {
                self.log(tx, ctx, Logged::ok(&output)).await?;
                self.end(tx, &ctx.run, Ok(output), Some((&ctx.raw, &ctx.name))).await
            }
            Action::Fail(error) => {
                self.log(tx, ctx, Logged::failed(&error, true)).await?;
                self.end(tx, &ctx.run, Err(error), Some((&ctx.raw, &ctx.name))).await
            }
            Action::Error(error) => {
                if matches!(ctx.state_type(), "task" | "parallel" | "map" | "wait") {
                    self.route(tx, ctx, error).await
                } else {
                    self.log(tx, ctx, Logged::failed(&error, true)).await?;
                    self.end(tx, &ctx.run, Err(error), Some((&ctx.raw, &ctx.name))).await
                }
            }
            Action::Parallel { input, branches } => self.parallel(tx, ctx, &input, branches).await,
            Action::Map {
                items,
                context,
                concurrency,
                tolerated,
            } => self.map(tx, ctx, items, context, concurrency, tolerated).await,
            Action::Wait(wait) => Box::pin(self.park(tx, ctx, wait)).await,
            // A task's call never reaches here: `step` and `wake` take it.
            Action::Call { .. } => {
                let error = FlowError::new(errors::TASK_FAILED, "a call outside a task");
                self.route(tx, ctx, error).await
            }
        }
    }

    /// A wait that has not ended (spec p3/08 C4, C9): a signal wait first takes the oldest
    /// pending signal of its name and key and ends at once; otherwise the run is `WAITING` with
    /// its resume job at the due time, or its timeout job.
    async fn park(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, wait: Wait) -> Result<(), JobError> {
        let (until, signal) = match &wait {
            Wait::Until(due) => (Some(*due), Value::Null),
            Wait::Signal {
                name,
                key,
                timeout_seconds,
            } => {
                if let Some(payload) =
                    store::take_pending(tx, ctx.run.root(), name, key.as_deref(), ctx.step_id).await?
                {
                    let action = resumed_action(ctx, Some(payload));
                    return self.act(tx, ctx, action).await;
                }
                let until = timeout_seconds
                    .and_then(|s| i64::try_from(s).ok())
                    .and_then(|s| Timestamp::now().checked_add(SignedDuration::from_secs(s)).ok());
                (until, json!({"name": name, "key": key}))
            }
        };
        let id = Uuid::now_v7();
        let until_text = until.map(|t| t.to_string());
        let mut awaiting = json!({"id": id, "sequence": ctx.sequence, "until": until_text});
        match &wait {
            Wait::Until(_) => awaiting["kind"] = json!("time"),
            Wait::Signal { name, key, .. } => {
                awaiting["kind"] = json!("signal");
                awaiting["name"] = json!(name);
                awaiting["key"] = json!(key);
            }
        }
        let waiting = json!({"state": ctx.name, "step": ctx.step_id, "until": until_text, "signal": signal});
        let parked = Parked {
            current: &ctx.name,
            state: &ctx.raw,
            attempt: ctx.run.attempt,
            awaiting: &awaiting,
            waiting: &waiting,
            step_id: ctx.step_id,
        };
        store::park(tx, ctx.run.id, parked).await?;
        self.log(tx, ctx, Logged::open("WAITING")).await?;
        if let Some(at) = until {
            let payload = match wait {
                Wait::Until(_) => json!({"runId": ctx.run.id, "wait": id, "resume": true}),
                Wait::Signal { .. } => json!({"runId": ctx.run.id, "wait": id, "timeout": true}),
            };
            enqueue_for(&self.queue, tx, &ctx.run, job_at(payload, at)).await?;
        }
        Ok(())
    }

    /// Ends `run`'s wait: its due time came, or a signal's `payload` arrived (spec p3/08 C4, C10).
    async fn resume(
        &self,
        tx: &mut TenantTx<'_>,
        run: Run,
        limits: RunLimits,
        payload: Option<Value>,
    ) -> Result<(), JobError> {
        let sequence = awaited_sequence(&run);
        let Some(ctx) = self.ctx(tx, run, sequence, limits).await? else {
            return Ok(());
        };
        let action = resumed_action(&ctx, payload);
        self.act(tx, &ctx, action).await
    }

    /// What a task, a parallel, a map or a wait does with `error`: retry, catch or fail (C6).
    async fn route(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, error: FlowError) -> Result<(), JobError> {
        let mut retry = ctx.state.get("retry").cloned();
        if retry.is_none()
            && let Some(key) = ctx.tool()
            && let Some(tool) = store::tool(tx, key).await?
        {
            retry = tool.retry;
        }
        let attempt = u32::try_from(ctx.run.attempt).unwrap_or(1);
        match errors::route(retry.as_ref(), ctx.state.get("catch"), &error, attempt) {
            Route::Retry { delay } => {
                // Kn-dev spec p3/06 D5: never before the error's own retry time.
                let delay = error.retry_after.map_or(delay, |after| delay.max(after));
                let logged = Logged {
                    retrying: true,
                    ..Logged::failed(&error, false)
                };
                self.log(tx, ctx, logged).await?;
                let token = Uuid::now_v7();
                let position = Position {
                    current: &ctx.name,
                    state: &ctx.raw,
                    attempt: ctx.run.attempt + 1,
                    wake: Some(token),
                    awaiting: None,
                    step_id: None,
                    new_visit: false,
                };
                store::advance(tx, ctx.run.id, position).await?;
                // Kn-dev spec p6/10 C9: after a definite answer the next attempt takes its own
                // idempotency key; after none it repeats the one it carried.
                if error.definite {
                    store::key_attempt(tx, ctx.run.id, ctx.run.attempt + 1).await?;
                }
                let payload = json!({"runId": ctx.run.id, "token": token});
                // C4: the backoff is the next job's due time; no worker sleeps.
                let job = step_job(payload, delay, step_timeout(Some(&ctx.state)));
                enqueue_for(&self.queue, tx, &ctx.run, job).await?;
                Ok(())
            }
            Route::Catch { next, result_path } => {
                match interpret::caught(&ctx.raw, &error, result_path.as_deref(), &ctx.limits.state) {
                    Ok(state) => {
                        let logged = Logged {
                            caught: true,
                            ..Logged::failed(&error, false)
                        };
                        self.log(tx, ctx, logged).await?;
                        self.go(tx, ctx, &next, &state).await
                    }
                    Err(too_large) => {
                        self.log(tx, ctx, Logged::failed(&too_large, true)).await?;
                        self.end(tx, &ctx.run, Err(too_large), Some((&ctx.raw, &ctx.name)))
                            .await
                    }
                }
            }
            Route::Raise => {
                self.log(tx, ctx, Logged::failed(&error, true)).await?;
                self.end(tx, &ctx.run, Err(error), Some((&ctx.raw, &ctx.name))).await
            }
        }
    }

    /// Moves the run to `next` with `state` and enqueues its job.
    async fn go(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, next: &str, state: &Value) -> Result<(), JobError> {
        let token = Uuid::now_v7();
        let position = Position {
            current: next,
            state,
            attempt: 1,
            wake: Some(token),
            awaiting: None,
            step_id: None,
            new_visit: true,
        };
        store::advance(tx, ctx.run.id, position).await?;
        let timeout = step_timeout(ctx.machine().and_then(|m| interpret::state(m, next)));
        let payload = json!({"runId": ctx.run.id, "token": token});
        enqueue_for(&self.queue, tx, &ctx.run, step_job(payload, Duration::ZERO, timeout)).await?;
        Ok(())
    }

    /// Writes the step's row when the run's step-logging level keeps it (R5, D2). An open row
    /// (`RUNNING`, `WAITING`) is kept at `full` only.
    async fn log(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, logged: Logged<'_>) -> Result<(), JobError> {
        let running = matches!(logged.status, "RUNNING" | "WAITING");
        let keeps = if running {
            ctx.level == Level::Full
        } else {
            ctx.level.keeps(logged.status == "FAILED", logged.ends_run)
        };
        if !keeps {
            return Ok(());
        }
        let (input, input_cut) = log::snapshot(&ctx.raw, ctx.limits.snapshot_bytes);
        let output = logged.output.map(|o| log::snapshot(o, ctx.limits.snapshot_bytes));
        let error = logged.error.map(FlowError::to_json);
        let step = Step {
            id: ctx.step_id,
            run: ctx.run.id,
            sequence: ctx.sequence,
            state_name: &ctx.name,
            state_type: ctx.state_type(),
            tool: ctx.tool(),
            status: logged.status,
            attempt: ctx.run.attempt,
            caught: logged.caught,
            retrying: logged.retrying,
            input: Some(&input),
            output: output.as_ref().map(|(o, _)| o),
            truncated: input_cut || output.as_ref().is_some_and(|(_, cut)| *cut),
            error: error.as_ref(),
        };
        store::write_step(tx, step).await?;
        Ok(())
    }

    /// Ends `run`'s machine: its output, or the error nothing took.
    async fn end(
        &self,
        tx: &mut TenantTx<'_>,
        run: &Run,
        result: Result<Value, FlowError>,
        resume: Option<(&Value, &str)>,
    ) -> Result<(), JobError> {
        match result {
            Ok(output) => self.finish(tx, run, "SUCCEEDED", Some(&output), None, None).await,
            Err(error) => self.finish(tx, run, "FAILED", None, Some(&error), resume).await,
        }
    }

    /// Fails `run` with a run-level `error` (a deadline, the abandoned step), where it was.
    async fn fail(&self, tx: &mut TenantTx<'_>, run: &Run, error: FlowError) -> Result<(), JobError> {
        let resume = run.state.as_ref().zip(run.current_state.as_deref());
        self.finish(tx, run, "FAILED", None, Some(&error), resume).await
    }

    /// Fails the whole tree of `run` with `error` at its root (C9: the tree's step limit).
    async fn fail_tree(&self, tx: &mut TenantTx<'_>, run: &Run, error: FlowError) -> Result<(), JobError> {
        // The run that passed the limit fails with it; the root then fails and cancels the rest.
        self.fail(tx, run, error.clone()).await?;
        if run.root() == run.id {
            return Ok(());
        }
        match store::lock(tx, run.root()).await? {
            Some(root) if !root.is_final() => self.fail(tx, &root, error).await,
            _ => Ok(()),
        }
    }

    /// Ends `run` with `status`: below it everything is cancelled unless it succeeded, its
    /// parent is woken, and a scheduled run's job run ends the same way (C16). A step it leaves
    /// open (a wait, a parent's state at its deadline) ends with it, and its pending signals are
    /// discarded (spec p3/08 C5, C6, C13).
    async fn finish(
        &self,
        tx: &mut TenantTx<'_>,
        run: &Run,
        status: &'static str,
        output: Option<&Value>,
        error: Option<&FlowError>,
        resume: Option<(&Value, &str)>,
    ) -> Result<(), JobError> {
        let error_json = error.map(FlowError::to_json);
        let end = End {
            status,
            output,
            error: error_json.as_ref(),
            resume,
        };
        // Kn-dev spec p10/16 R26: a run that ends while it waits for connector results cancels
        // their `PENDING` requests (before its waits are cleared).
        let awaited = store::awaited_requests(tx, run.id, CONNECTOR_RESULT).await?;
        if !awaited.is_empty()
            && let Some(runtime) = self.tools.connector()
            && let Err(why) = runtime.cancel(tx, &awaited).await
        {
            tracing::warn!(error = %why, run = %run.id, "a connector request could not be cancelled with its run");
        }
        if !store::finish(tx, run.id, end).await? {
            return Ok(());
        }
        kn_telemetry::tenant_event!(
            tracing::Level::INFO,
            "flow run ended",
            flow_run.id = run.id,
            flow.version = run.flow_version,
            status = status,
        );
        let closed = if status == "FAILED" { "FAILED" } else { "CANCELLED" };
        store::close_steps(tx, &[run.id], closed, error_json.as_ref()).await?;
        store::discard_signals(tx, run.id).await?;
        if status != "SUCCEEDED" {
            store::cancel_below(tx, run.id).await?;
        }
        // Kn-dev spec p4/04 C15a: a run that ended leaves no module task pending.
        module_tasks::cancel_ended(tx, run.root()).await?;
        ended(tx, &self.queue, run, status, error).await
    }

    /// A task: a subflow, a tool of [`Tools`], or an error.
    async fn task(
        &self,
        tx: &mut TenantTx<'_>,
        job: &Job,
        ctx: &Ctx,
        key: &str,
        parameters: Value,
    ) -> Result<Stepped, JobError> {
        let tool = store::tool(tx, key).await?;
        if tool.is_none() && key != INVOKE {
            let error = FlowError::new(errors::TASK_FAILED, format!("no tool has the key {key}"));
            self.route(tx, ctx, error).await?;
            return Ok(Stepped::Done);
        }
        if let Some(schema) = tool
            .as_ref()
            .and_then(|t| t.input_schema.as_ref())
            .filter(|s| !s.is_null())
        {
            let violations = core_jobs::catalog::parameter_violations(schema, &parameters);
            if !violations.is_empty() {
                self.route(tx, ctx, parameters_invalid(&violations)).await?;
                return Ok(Stepped::Done);
            }
        }
        if key == INVOKE {
            let flow = parameters
                .get("flow")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let input = parameters.get("input").cloned().unwrap_or_else(|| json!({}));
            self.subflow(tx, ctx, &flow, input).await?;
            return Ok(Stepped::Done);
        }
        let Some(tool) = tool else { return Ok(Stepped::Done) };
        if tool.kind == "flow" {
            let flow = tool.flow.clone().unwrap_or_default();
            self.subflow(tx, ctx, &flow, parameters).await?;
            return Ok(Stepped::Done);
        }
        if tool.kind == API_OPERATION {
            return self.api_task(tx, job, ctx, key, &tool, parameters).await;
        }
        if tool.kind == CONNECTOR_OPERATION {
            return self.connector_task(tx, job, ctx, key, &tool, parameters).await;
        }
        let step_tool = self.tools.get_step(key);
        let listed = || -> Vec<String> {
            tool.errors
                .as_ref()
                .and_then(Value::as_array)
                .map(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default()
        };
        // Kn-dev spec p9/06 R20: a module task is sent with the install's root-assigned token, so
        // a run below the root never sends one; the run ends before the call, uncatchable.
        if tool.kind == MODULE && ctx.run.org_node_id != tx.tenant().as_uuid() {
            let error = FlowError::new(
                errors::MODULE_TASK_AT_NODE,
                format!("the module task {key} runs only in a run at the root"),
            );
            self.fail(tx, &ctx.run, error).await?;
            return Ok(Stepped::Done);
        }
        // Kn-dev spec p4/04 C3: a module entry is data; the module host calls the module's action.
        let engine = if tool.kind == MODULE {
            self.tools.module().map(|host| {
                Called::Module(
                    host,
                    Box::new(ModuleEntry {
                        key: key.to_owned(),
                        owner: tool.owner.clone(),
                        output_schema: tool.output_schema.clone().filter(|schema| !schema.is_null()),
                        errors: listed(),
                        step: ctx.name.clone(),
                        attempt: u32::try_from(ctx.run.attempt).unwrap_or(1).max(1),
                        visit_id: Uuid::nil(),
                        timeout_seconds: None,
                        max_timeout_seconds: None,
                    }),
                )
            })
        } else {
            self.tools.get(key).map(Called::Tool)
        };
        if step_tool.is_none() && engine.is_none() {
            let error = FlowError::new(errors::TASK_FAILED, format!("no engine runs the tool {key} yet"));
            self.route(tx, ctx, error).await?;
            return Ok(Stepped::Done);
        }
        // C8: the task's timeout, else the tool's, at most the tool's ceiling and below the
        // step job's own. Kn-dev spec p4/04 C2: a module row's absent bounds are its action's,
        // which the module host applies; the engine bounds the call by the step job alone.
        let written = ctx
            .state
            .get("timeoutSeconds")
            .and_then(Value::as_u64)
            .or_else(|| tool.timeout_seconds.and_then(|s| u64::try_from(s).ok()));
        let ceiling = tool.max_timeout_seconds.and_then(|s| u64::try_from(s).ok());
        let mut seconds = written.unwrap_or(if matches!(engine, Some(Called::Module(..))) {
            u64::MAX
        } else {
            DEFAULT_TASK_TIMEOUT
        });
        if let Some(max) = ceiling {
            seconds = seconds.min(max);
        }
        let engine = engine.map(|called| called.bounded(written, ceiling));
        let budget = job.policy.timeout.saturating_sub(Duration::from_secs(30));
        let timeout = Duration::from_secs(seconds.max(1)).min(budget.max(Duration::from_secs(1)));
        let call_id = store::begin_attempt(tx, ctx.run.id, ctx.step_id).await?;
        let token = ctx.run.wake.unwrap_or_default();
        if let Some(tool) = step_tool {
            return Ok(Stepped::Step(Box::new(StepCall {
                tool,
                parameters,
                written: ctx.state.get("parameters").cloned(),
                step_id: ctx.step_id,
                call_id,
                timeout,
                token,
                actor: ctx.run.actor_id,
                actor_via: ctx.run.actor_via,
                root: ctx.run.root(),
                flow_id: ctx.run.flow_id,
                record: ctx.raw.get("record").cloned(),
            })));
        }
        let Some(mut tool) = engine else {
            return Ok(Stepped::Done);
        };
        tool.name_the_visit(call_id);
        Ok(Stepped::Call(InlineCall {
            tool,
            parameters,
            step_id: ctx.step_id,
            call_id,
            timeout,
            token,
        }))
    }

    /// An `api-operation` task (kn-dev spec p6/10): the API caller prepares the call in the step's
    /// transaction (C7: the item, its operation and the approved host, never from a cache) and
    /// answers its timeout (C8's chain); the call runs outside the transaction like any tool.
    async fn api_task(
        &self,
        tx: &mut TenantTx<'_>,
        job: &Job,
        ctx: &Ctx,
        key: &str,
        tool: &store::ToolRow,
        parameters: Value,
    ) -> Result<Stepped, JobError> {
        let Some(caller) = self.tools.api() else {
            let error = FlowError::new(errors::TASK_FAILED, format!("no engine runs the tool {key} yet"));
            self.route(tx, ctx, error).await?;
            return Ok(Stepped::Done);
        };
        let entry = ApiEntry {
            key: key.to_owned(),
            api: tool.api.clone().unwrap_or_default(),
            operation: tool.operation.clone().unwrap_or_default(),
            timeout_seconds: ctx.state.get("timeoutSeconds").and_then(Value::as_u64),
            key_attempt: u32::try_from(ctx.run.key_attempt).unwrap_or(1).max(1),
            deferrals: u32::try_from(ctx.run.deferrals).unwrap_or(0),
        };
        let prepared = match caller.prepare(tx, &entry).await {
            Ok(prepared) => prepared,
            Err(error) => {
                self.route(tx, ctx, error).await?;
                return Ok(Stepped::Done);
            }
        };
        // C8: the chain's timeout, below the step job's own (its lease exceeds the largest
        // allowed task timeout, `step_timeout`).
        let budget = job.policy.timeout.saturating_sub(Duration::from_secs(30));
        let timeout = Duration::from_secs(prepared.timeout_seconds().max(1)).min(budget.max(Duration::from_secs(1)));
        let call_id = store::begin_attempt(tx, ctx.run.id, ctx.step_id).await?;
        Ok(Stepped::Call(InlineCall {
            tool: Called::Api(prepared),
            parameters,
            step_id: ctx.step_id,
            call_id,
            timeout,
            token: ctx.run.wake.unwrap_or_default(),
        }))
    }

    /// A `connector-operation` task (kn-dev spec p10/16 R25, R26): the connector runtime makes the
    /// call outside the step's transaction; with `await: true` a `PENDING` request parks the step
    /// as a wait for the signal `connector-result`.
    async fn connector_task(
        &self,
        tx: &mut TenantTx<'_>,
        job: &Job,
        ctx: &Ctx,
        key: &str,
        tool: &store::ToolRow,
        parameters: Value,
    ) -> Result<Stepped, JobError> {
        let Some(runtime) = self.tools.connector() else {
            let error = FlowError::new(errors::TASK_FAILED, format!("no engine runs the tool {key} yet"));
            self.route(tx, ctx, error).await?;
            return Ok(Stepped::Done);
        };
        let entry = ConnectorEntry {
            key: key.to_owned(),
            connector: tool.connector.clone().unwrap_or_default(),
            operation: tool.operation.clone().unwrap_or_default(),
            timeout_seconds: ctx.state.get("timeoutSeconds").and_then(Value::as_u64),
            key_attempt: u32::try_from(ctx.run.key_attempt).unwrap_or(1).max(1),
            await_result: ctx.state.get("await").and_then(Value::as_bool).unwrap_or(false),
        };
        let budget = job.policy.timeout.saturating_sub(Duration::from_secs(30));
        let seconds = entry.timeout_seconds.unwrap_or(DEFAULT_TASK_TIMEOUT);
        let timeout = Duration::from_secs(seconds.max(1)).min(budget.max(Duration::from_secs(1)));
        let call_id = store::begin_attempt(tx, ctx.run.id, ctx.step_id).await?;
        Ok(Stepped::Call(InlineCall {
            tool: Called::Connector(runtime, Box::new(entry)),
            parameters,
            step_id: ctx.step_id,
            call_id,
            timeout,
            token: ctx.run.wake.unwrap_or_default(),
        }))
    }

    /// A step tool's call (kn-dev spec p3/06 C3, C7, C13): prepared before the step's
    /// transaction, then called in a savepoint of it with every statement bounded by what is left
    /// of the task's timeout. The savepoint is released only when the run is still at the step
    /// (read under its lock after the call: a cancel meanwhile discards the write) and the result
    /// passes the step's checks; every other end rolls it back before the step is recorded, so
    /// Retry and Catch never follow a half-done step and a crash repeats an attempt that never
    /// committed.
    async fn call_in_step(&self, job: &Job, run_id: Uuid, call: StepCall) -> Result<Outcome, JobError> {
        let until = tokio::time::Instant::now() + call.timeout;
        let timed_out = || {
            FlowError::new(
                errors::TIMEOUT,
                format!("the task passed its timeout of {} s", call.timeout.as_secs()),
            )
        };
        let tool_call = ToolCall {
            tenant: &job.tenant,
            run_id,
            step_id: call.step_id,
            call_id: call.call_id,
            flow_id: call.flow_id,
            record: call.record.as_ref(),
            deadline: until,
            root_run_id: call.root,
            actor: call.actor,
            actor_via: call.actor_via,
            parameters: &call.parameters,
            written: call.written.as_ref(),
            context: Some(*job.context()),
        };
        // C3: outside any transaction, so it may be dropped at the timeout.
        let prepared = tokio::time::timeout_at(until, call.tool.prepare(tool_call))
            .await
            .unwrap_or_else(|_| Err(timed_out()));
        let limits = RunLimits::of(&self.settings, job.tenant.id()).await;
        let mut tx = self.db.begin_tenant(&job.tenant, job.binding()).await?;
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return self.end_step(job, tx, run_id, &call, limits, error).await,
        };
        let savepoint = tx.savepoint().await?;
        // C13: each statement's `statement_timeout` is what is left until `until`.
        tx.bound_statements(Some(until)).await?;
        let answer = match prepared.call(&mut tx).await {
            Ok(answer) => {
                tx.bound_statements(None).await?;
                answer
            }
            Err(error) => {
                tx.rollback_to_savepoint(savepoint).await?;
                tx.bound_statements(None).await?;
                let error = if tokio::time::Instant::now() >= until {
                    timed_out()
                } else {
                    error
                };
                return self.end_step(job, tx, run_id, &call, limits, error).await;
            }
        };
        let Some(run) = lock_tree(&mut tx, run_id).await? else {
            tx.rollback_to_savepoint(savepoint).await?;
            return self.done(job, tx).await;
        };
        if run.is_final() || run.wake != Some(call.token) || run.step_id != Some(call.step_id) {
            // C7: the run moved on (a cancel): the write is discarded with the result.
            tx.rollback_to_savepoint(savepoint).await?;
            return self.done(job, tx).await;
        }
        let sequence = run.step_count;
        let ctx = match self.read_ctx(&mut tx, run, sequence, limits).await? {
            Ok(ctx) => ctx,
            Err((_, error)) => {
                // The tool's write goes; the run fails outside the savepoint, under its tree's
                // lock again, so the failure is not rolled back with the write.
                tx.rollback_to_savepoint(savepoint).await?;
                if let Some(run) = lock_tree(&mut tx, run_id).await?
                    && !run.is_final()
                    && run.wake == Some(call.token)
                    && run.step_id == Some(call.step_id)
                {
                    self.fail(&mut tx, &run, error).await?;
                }
                return self.done(job, tx).await;
            }
        };
        if let Some(target) = call.tool.wait_for(&answer.output) {
            tx.release_savepoint(savepoint).await?;
            self.park_step_wait(&mut tx, &ctx, target, None).await?;
            return self.done_with(job, tx, answer.pending).await;
        }
        let action = interpret::complete(&ctx.state, &ctx.raw, answer.output, &ctx.limits.state);
        let pending = if matches!(action, Action::Error(_) | Action::Fail(_)) {
            // C7: a result the step cannot keep (`States.ResultTooLarge`) takes its write along.
            tx.rollback_to_savepoint(savepoint).await?;
            Vec::new()
        } else {
            tx.release_savepoint(savepoint).await?;
            answer.pending
        };
        self.act(&mut tx, &ctx, action).await?;
        self.done_with(job, tx, pending).await
    }

    async fn park_step_wait(
        &self,
        tx: &mut TenantTx<'_>,
        ctx: &Ctx,
        target: Uuid,
        deadline: Option<Timestamp>,
    ) -> Result<(), JobError> {
        let wait = Uuid::now_v7();
        let awaiting = json!({"id": wait, "kind": "step-tool", "sequence": ctx.sequence, "target": target, "toolDeadline": deadline.map(|at| at.to_string())});
        let waiting = json!({"state": ctx.name, "step": ctx.step_id});
        store::park(
            tx,
            ctx.run.id,
            Parked {
                current: &ctx.name,
                state: &ctx.raw,
                attempt: ctx.run.attempt,
                awaiting: &awaiting,
                waiting: &waiting,
                step_id: ctx.step_id,
            },
        )
        .await?;
        self.log(tx, ctx, Logged::open("WAITING")).await?;
        self.enqueue_step_wait(tx, &ctx.run, wait).await
    }

    async fn enqueue_step_wait(&self, tx: &mut TenantTx<'_>, run: &Run, wait: Uuid) -> Result<(), JobError> {
        let job = step_job(
            json!({"runId": run.id, "wait": wait, "stepWait": true}),
            Duration::from_secs(1),
            Duration::from_secs(60),
        );
        enqueue_for(&self.queue, tx, run, job).await?;
        Ok(())
    }

    async fn check_step_wait(&self, tx: &mut TenantTx<'_>, run: Run, limits: RunLimits) -> Result<(), JobError> {
        let Some(awaiting) = run.awaiting.as_ref().filter(|value| value["kind"] == "step-tool") else {
            return Ok(());
        };
        let Some((wait, target)) = uuid_at(awaiting, "id").zip(uuid_at(awaiting, "target")) else {
            return Ok(());
        };
        let deadline = awaiting
            .get("toolDeadline")
            .and_then(Value::as_str)
            .and_then(|text| text.parse::<Timestamp>().ok());
        let sequence = awaited_sequence(&run);
        let Some(ctx) = self.ctx(tx, run, sequence, limits).await? else {
            return Ok(());
        };
        let key = ctx.state.get("tool").and_then(Value::as_str).unwrap_or_default();
        let settled = match (deadline, self.tools.get(key), self.tools.get_step(key)) {
            (Some(at), _, _) if at <= Timestamp::now() => Some(Err(FlowError::new(
                errors::TIMEOUT,
                "the task's review deadline passed",
            ))),
            (Some(_), Some(tool), _) => tool.settled(tx, target).await?,
            (None, _, Some(tool)) => tool.settled(tx, target).await?,
            _ => Some(Err(FlowError::new(
                errors::TASK_FAILED,
                "The waiting tool is unavailable",
            ))),
        };
        match settled {
            None => self.enqueue_step_wait(tx, &ctx.run, wait).await,
            Some(Err(error)) => self.route(tx, &ctx, error).await,
            Some(Ok(output)) => {
                let action = interpret::complete(&ctx.state, &ctx.raw, output, &ctx.limits.state);
                self.act(tx, &ctx, action).await
            }
        }
    }

    /// Ends a step tool's step whose call failed with `error`, or was never made: nothing it
    /// wrote is left.
    async fn end_step(
        &self,
        job: &Job,
        mut tx: TenantTx<'_>,
        run_id: Uuid,
        call: &StepCall,
        limits: RunLimits,
        error: FlowError,
    ) -> Result<Outcome, JobError> {
        let Some(run) = lock_tree(&mut tx, run_id).await? else {
            return self.done(job, tx).await;
        };
        if run.is_final() || run.wake != Some(call.token) || run.step_id != Some(call.step_id) {
            return self.done(job, tx).await;
        }
        let sequence = run.step_count;
        if let Some(ctx) = self.ctx(&mut tx, run, sequence, limits).await? {
            self.route(&mut tx, &ctx, error).await?;
        }
        self.done(job, tx).await
    }

    /// Calls a tool outside any transaction, then ends its step unless the run moved on (a
    /// cancel discards the result, C12).
    async fn call(&self, job: &Job, run_id: Uuid, call: InlineCall) -> Result<Outcome, JobError> {
        let run = {
            let mut tx = self.db.begin_tenant(&job.tenant, job.binding()).await?;
            let run = store::lock(&mut tx, run_id).await?;
            tx.commit().await?;
            run
        };
        let Some(run) = run else {
            return self.complete(job).await;
        };
        let until = tokio::time::Instant::now() + call.timeout;
        // Kn-dev spec p4/04 C4, C6: a module call's id is the attempt's, so a retry is a new call.
        let call_id = match &call.tool {
            Called::Tool(_) | Called::Api(_) | Called::Connector(..) => call.call_id,
            Called::Module(_, entry) => module_tasks::attempt_call_id(call.call_id, entry.attempt),
        };
        let tool_call = ToolCall {
            tenant: &job.tenant,
            run_id,
            step_id: call.step_id,
            call_id,
            flow_id: run.flow_id,
            record: run.state.as_ref().and_then(|state| state.get("record")),
            deadline: until,
            root_run_id: run.root(),
            actor: run.actor_id,
            actor_via: run.actor_via,
            parameters: &call.parameters,
            written: None,
            context: Some(*job.context()),
        };
        let timed_out = || {
            FlowError::new(
                errors::TIMEOUT,
                format!("the task passed its timeout of {} s", call.timeout.as_secs()),
            )
        };
        let module = matches!(call.tool, Called::Module(..));
        // Kn-dev specs p6/10 C13 and p10/12 R24: a call deferred by the tenant's budget.
        let mut deferred: Option<Duration> = None;
        let mut tool_wait = None;
        // Kn-dev spec p10/16 R26: the request the step waits for, and its wait's timeout.
        let mut awaiting: Option<(String, Option<u64>)> = None;
        // `Ok(None)` is a module's `202`: the step waits for its task.
        let result: Result<Option<Value>, FlowError> = match call.tool {
            Called::Tool(tool) => {
                let previous = u32::try_from(run.deferrals).unwrap_or(0);
                match tokio::time::timeout_at(until, tool.call_with_deferrals(tool_call, previous)).await {
                    Err(_) => Err(timed_out()),
                    Ok(Err(error)) => Err(error),
                    Ok(Ok(ToolAnswer::Output(output))) => Ok(Some(output)),
                    Ok(Ok(ToolAnswer::Deferred(after))) => {
                        deferred = Some(after);
                        Ok(None)
                    }
                    Ok(Ok(ToolAnswer::Waiting { target, deadline })) => {
                        tool_wait = Some((target, deadline));
                        Ok(None)
                    }
                }
            }
            Called::Module(host, entry) => tokio::time::timeout_at(until, host.call(&entry, tool_call))
                .await
                .unwrap_or_else(|_| Err(timed_out()))
                .map(|answer| match answer {
                    ModuleAnswer::Output(output) => Some(output),
                    ModuleAnswer::Accepted => None,
                }),
            // C8: the outer timer, whatever kn-egress's own limit does.
            Called::Api(prepared) => match tokio::time::timeout_at(until, prepared.call(tool_call)).await {
                Err(_) => Err(timed_out()),
                Ok(Err(error)) => Err(error),
                Ok(Ok(ApiAnswer::Output(output))) => Ok(Some(output)),
                Ok(Ok(ApiAnswer::Deferred(after))) => {
                    deferred = Some(after);
                    Ok(None)
                }
            },
            Called::Connector(runtime, entry) => {
                match tokio::time::timeout_at(until, runtime.call(&entry, tool_call)).await {
                    Err(_) => Err(timed_out()),
                    Ok(Err(error)) => Err(error),
                    Ok(Ok(ConnectorAnswer::Output(output))) => Ok(Some(output)),
                    Ok(Ok(ConnectorAnswer::Awaiting {
                        request_id,
                        timeout_seconds,
                    })) => {
                        awaiting = Some((request_id, timeout_seconds));
                        Ok(None)
                    }
                }
            }
        };
        let limits = RunLimits::of(&self.settings, job.tenant.id()).await;
        let mut tx = self.db.begin_tenant(&job.tenant, job.binding()).await?;
        let Some(run) = lock_tree(&mut tx, run_id).await? else {
            return self.done(job, tx).await;
        };
        // The attempt's module task, if the action is async: found by the call id, whatever the
        // call's outcome (the call may have been dropped at its deadline).
        let task = if module {
            module_tasks::by_call(&mut tx, call_id).await?
        } else {
            None
        };
        if run.is_final() || run.wake != Some(call.token) || run.step_id != Some(call.step_id) {
            // The run moved on (a cancel): the result is dropped and the task ends.
            if let Some(task) = task.filter(module_tasks::Task::is_pending) {
                module_tasks::cancel(&mut tx, task.id).await?;
            }
            return self.done(job, tx).await;
        }
        if let Some(after) = deferred {
            // C13: the same step job again at the next window; no retry or job attempt spent.
            store::defer(&mut tx, run_id).await?;
            let payload = json!({"runId": run_id, "token": call.token});
            self.queue
                .enqueue(&mut tx, job.context(), step_job(payload, after, job.policy.timeout))
                .await?;
            return self.done(job, tx).await;
        }
        let sequence = run.step_count;
        if let Some(ctx) = self.ctx(&mut tx, run, sequence, limits).await? {
            if let Some((target, deadline)) = tool_wait {
                self.park_step_wait(&mut tx, &ctx, target, Some(deadline)).await?;
                return self.done(job, tx).await;
            }
            if let Some((request, timeout_seconds)) = awaiting {
                // R26: the wait takes a result delivered before it started, at once.
                let wait = Wait::Signal {
                    name: CONNECTOR_RESULT.to_owned(),
                    key: Some(request),
                    timeout_seconds,
                };
                Box::pin(self.park(&mut tx, &ctx, wait)).await?;
                return self.done(job, tx).await;
            }
            match settle_call(result, task) {
                CallEnd::Complete { value, cancel } => {
                    if let Some(task) = cancel {
                        module_tasks::cancel(&mut tx, task).await?;
                    }
                    let action = interpret::complete(&ctx.state, &ctx.raw, value, &ctx.limits.state);
                    self.act(&mut tx, &ctx, action).await?;
                }
                CallEnd::Raise { error, cancel } => {
                    if let Some(task) = cancel {
                        module_tasks::cancel(&mut tx, task).await?;
                    }
                    self.route(&mut tx, &ctx, error).await?;
                }
                CallEnd::Park(task) => self.park_task(&mut tx, &ctx, &task).await?,
            }
        }
        self.done(job, tx).await
    }

    /// Parks the step on its module task (kn-dev spec p4/04 C11), as a wait state waits (spec
    /// p3/08 C4): the step and the run are `WAITING`, and a job at the task's deadline ends the
    /// wait if the module never completes it.
    async fn park_task(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, task: &module_tasks::Task) -> Result<(), JobError> {
        let id = Uuid::now_v7();
        let until = task.expires();
        let until_text = until.to_string();
        let awaiting = json!({
            "id": id, "sequence": ctx.sequence, "until": until_text, "kind": module_tasks::AWAITING, "task": task.id,
        });
        let waiting = json!({
            "state": ctx.name, "step": ctx.step_id, "until": until_text, "signal": Value::Null,
            "moduleTask": {"id": task.id},
        });
        let parked = Parked {
            current: &ctx.name,
            state: &ctx.raw,
            attempt: ctx.run.attempt,
            awaiting: &awaiting,
            waiting: &waiting,
            step_id: ctx.step_id,
        };
        store::park(tx, ctx.run.id, parked).await?;
        self.log(tx, ctx, Logged::open("WAITING")).await?;
        let payload = json!({"runId": ctx.run.id, "wait": id, "timeout": true});
        enqueue_for(&self.queue, tx, &ctx.run, job_at(payload, until)).await?;
        Ok(())
    }

    /// Ends the wait of a run parked on a module task (kn-dev spec p4/04 C12, C13): the module's
    /// outcome is the task's result. At the deadline (`timed_out`) a task nobody completed
    /// becomes `EXPIRED` and the step raises `States.Timeout`; a completion that was written
    /// first wins.
    async fn task_ended(
        &self,
        tx: &mut TenantTx<'_>,
        run: Run,
        limits: RunLimits,
        timed_out: bool,
    ) -> Result<(), JobError> {
        let Some(id) = module_tasks::awaited_task(run.awaiting.as_ref()) else {
            return Ok(());
        };
        let task = module_tasks::get(tx, id, true).await?;
        if task.as_ref().is_some_and(module_tasks::Task::is_pending) {
            if !timed_out {
                // A wake without an outcome: the deadline's job ends the wait.
                return Ok(());
            }
            // Early (the queue's clock trails): wait for the deadline again.
            if let Some(at) = due(&run).filter(|at| *at > Timestamp::now())
                && let Some(wait) = run.awaiting.as_ref().and_then(|a| uuid_at(a, "id"))
            {
                let payload = json!({"runId": run.id, "wait": wait, "timeout": true});
                enqueue_for(&self.queue, tx, &run, job_at(payload, at)).await?;
                return Ok(());
            }
            module_tasks::expire(tx, id).await?;
        }
        let sequence = awaited_sequence(&run);
        let Some(ctx) = self.ctx(tx, run, sequence, limits).await? else {
            return Ok(());
        };
        match task_outcome(task.as_ref()) {
            Ok(output) => {
                let action = interpret::complete(&ctx.state, &ctx.raw, output, &ctx.limits.state);
                self.act(tx, &ctx, action).await
            }
            Err(error) => self.route(tx, &ctx, error).await,
        }
    }

    async fn complete(&self, job: &Job) -> Result<Outcome, JobError> {
        let tx = self.db.begin_tenant(&job.tenant, job.binding()).await?;
        self.done(job, tx).await
    }

    /// A subflow task (C11): a child run of `name`'s current version as the same actor.
    async fn subflow(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, name: &str, input: Value) -> Result<(), JobError> {
        let depth = ctx.run.depth + 1;
        if u64::try_from(depth).unwrap_or(u64::MAX) > ctx.limits.max_depth {
            let error = FlowError::new(
                errors::DEPTH_EXCEEDED,
                format!(
                    "the subflow {name} would run at depth {depth}, past flows.run.max-depth ({})",
                    ctx.limits.max_depth
                ),
            );
            return self.route(tx, ctx, error).await;
        }
        let Some(flow) = store::flow_by_name(tx, name).await? else {
            let error = FlowError::new(errors::TASK_FAILED, format!("no flow is named {name}"));
            return self.route(tx, ctx, error).await;
        };
        if !flow.active && !ctx.run.test {
            let error = FlowError::new(errors::TASK_FAILED, format!("the flow {name} is not active"));
            return self.route(tx, ctx, error).await;
        }
        let Some((version, snapshot)) = store::newest_version(tx, flow.id).await? else {
            let error = FlowError::new(errors::TASK_FAILED, format!("the flow {name} has no version"));
            return self.route(tx, ctx, error).await;
        };
        if let Some(schema) = snapshot.get("inputSchema").filter(|s| !s.is_null()) {
            let violations = core_jobs::catalog::parameter_violations(schema, &input);
            if !violations.is_empty() {
                return self.route(tx, ctx, parameters_invalid(&violations)).await;
            }
        }
        let wait = Uuid::now_v7();
        let child = Uuid::now_v7();
        let trigger = Start::Subflow.to_json();
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        store::insert(
            tx,
            NewRun {
                id: child,
                flow_id: Some(flow.id),
                flow_name: &flow.name,
                flow_version: version,
                test: ctx.run.test,
                trigger: &trigger,
                input: &input,
                actor_id: ctx.run.actor_id,
                actor_via: ctx.run.actor_via,
                actor_source: "PARENT",
                parent_run_id: Some(ctx.run.id),
                root_run_id: ctx.run.root(),
                job_run_id: None,
                depth,
                machine: "",
                step_logging,
                parent_wait: Some(wait),
                child_index: Some(0),
                chain_depth: None,
                trigger_event: None,
                record: None,
                context: ctx.run.stored_context(),
                fan_out_job_run_id: None,
            },
        )
        .await?;
        let info = RunInfo {
            id: child.to_string(),
            flow: flow.name.clone(),
            version: i64::from(version),
            started_at: Timestamp::now().to_string(),
        };
        let run_state = state::initial(input, Start::Subflow, &info);
        let deadline = ctx
            .limits
            .timeout(snapshot.get("timeoutSeconds").and_then(Value::as_u64));
        begin(
            tx,
            &self.queue,
            child,
            &definition_of(&snapshot),
            None,
            &run_state,
            Some(deadline),
        )
        .await?;
        self.await_children(
            tx,
            ctx,
            json!({"id": wait, "kind": "subflow", "sequence": ctx.sequence}),
        )
        .await
    }

    /// Parks the state on `awaiting` (no step job) and logs it running.
    async fn await_children(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, awaiting: Value) -> Result<(), JobError> {
        let position = Position {
            current: &ctx.name,
            state: &ctx.raw,
            attempt: ctx.run.attempt,
            wake: None,
            awaiting: Some(&awaiting),
            step_id: Some(ctx.step_id),
            new_visit: false,
        };
        store::advance(tx, ctx.run.id, position).await?;
        self.log(tx, ctx, Logged::open("RUNNING")).await?;
        if let (Some(seconds), Some(wait)) = (
            ctx.state.get("timeoutSeconds").and_then(Value::as_u64),
            awaiting.get("id").cloned(),
        ) {
            let payload = json!({"runId": ctx.run.id, "wait": wait, "timeout": true});
            let job = step_job(payload, Duration::from_secs(seconds), Duration::from_secs(60));
            enqueue_for(&self.queue, tx, &ctx.run, job).await?;
        }
        Ok(())
    }

    /// Starts child `index` of a parallel or a map.
    #[allow(clippy::too_many_arguments)]
    async fn spawn(
        &self,
        tx: &mut TenantTx<'_>,
        ctx: &Ctx,
        wait: Uuid,
        index: usize,
        machine_pointer: &str,
        trigger: &Value,
        run_state: &Value,
    ) -> Result<(), JobError> {
        let child = Uuid::now_v7();
        store::insert(
            tx,
            NewRun {
                id: child,
                flow_id: ctx.run.flow_id,
                flow_name: &ctx.run.flow_name,
                flow_version: ctx.run.flow_version,
                test: ctx.run.test,
                trigger,
                input: run_state,
                actor_id: ctx.run.actor_id,
                actor_via: ctx.run.actor_via,
                actor_source: "PARENT",
                parent_run_id: Some(ctx.run.id),
                root_run_id: ctx.run.root(),
                job_run_id: None,
                depth: ctx.run.depth,
                machine: machine_pointer,
                step_logging: &ctx.run.step_logging,
                parent_wait: Some(wait),
                child_index: Some(i32::try_from(index).unwrap_or(i32::MAX)),
                chain_depth: None,
                trigger_event: None,
                record: None,
                context: ctx.run.stored_context(),
                fan_out_job_run_id: None,
            },
        )
        .await?;
        let machine = interpret::machine(&ctx.definition, machine_pointer)
            .cloned()
            .unwrap_or_else(|| json!({}));
        begin(tx, &self.queue, child, &machine, None, run_state, None).await
    }

    /// A parallel (C10): one child run per branch, on the parallel's input.
    async fn parallel(&self, tx: &mut TenantTx<'_>, ctx: &Ctx, input: &Value, branches: usize) -> Result<(), JobError> {
        if branches == 0 {
            let action = interpret::complete(&ctx.state, &ctx.raw, json!([]), &ctx.limits.state);
            return Box::pin(self.act(tx, ctx, action)).await;
        }
        let wait = Uuid::now_v7();
        for index in 0..branches {
            let pointer = interpret::branch_pointer(&ctx.run.machine, &ctx.name, index);
            let trigger = Start::Branch(u64::try_from(index).unwrap_or(u64::MAX)).to_json();
            self.spawn(tx, ctx, wait, index, &pointer, &trigger, input).await?;
        }
        let awaiting = json!({"id": wait, "kind": "parallel", "sequence": ctx.sequence, "count": branches});
        self.await_children(tx, ctx, awaiting).await
    }

    /// A map (C10): child runs of the iterator, at most `concurrency` at once.
    async fn map(
        &self,
        tx: &mut TenantTx<'_>,
        ctx: &Ctx,
        items: Vec<Value>,
        context: Value,
        concurrency: u64,
        tolerated: u64,
    ) -> Result<(), JobError> {
        if items.is_empty() {
            let action = interpret::complete(&ctx.state, &ctx.raw, json!([]), &ctx.limits.state);
            return Box::pin(self.act(tx, ctx, action)).await;
        }
        let wait = Uuid::now_v7();
        let first = items.len().min(usize::try_from(concurrency).unwrap_or(usize::MAX));
        for (index, item) in items.iter().enumerate().take(first) {
            self.spawn_item(tx, ctx, wait, index, item, &context).await?;
        }
        let awaiting = json!({"id": wait, "kind": "map", "sequence": ctx.sequence, "items": items,
            "context": context, "concurrency": concurrency, "tolerated": tolerated});
        self.await_children(tx, ctx, awaiting).await
    }

    async fn spawn_item(
        &self,
        tx: &mut TenantTx<'_>,
        ctx: &Ctx,
        wait: Uuid,
        index: usize,
        item: &Value,
        context: &Value,
    ) -> Result<(), JobError> {
        let pointer = interpret::iterator_pointer(&ctx.run.machine, &ctx.name);
        let position = u64::try_from(index).unwrap_or(u64::MAX);
        let trigger = Start::Item(position).to_json();
        let run_state = state::item(item.clone(), position, context.clone());
        self.spawn(tx, ctx, wait, index, &pointer, &trigger, &run_state).await
    }

    /// A child of `run`'s wait ended: end the waiting state, start more map items, or wait on.
    async fn wake(&self, tx: &mut TenantTx<'_>, run: Run, limits: RunLimits) -> Result<(), JobError> {
        let Some(awaiting) = run.awaiting.clone() else {
            return Ok(());
        };
        let Some(wait) = uuid_at(&awaiting, "id") else {
            return Ok(());
        };
        let sequence = awaited_sequence(&run);
        let Some(ctx) = self.ctx(tx, run, sequence, limits).await? else {
            return Ok(());
        };
        let children = store::children(tx, ctx.run.id, wait).await?;
        let failed = |c: &Child| matches!(c.status.as_str(), "FAILED" | "CANCELLED");
        let cause = |c: &Child, wrapper: &str| match c.error.as_ref().and_then(FlowError::from_json) {
            Some(error) => error.wrapped(wrapper),
            None => FlowError::new(wrapper, format!("child {} was cancelled", c.child_index)),
        };
        match awaiting.get("kind").and_then(Value::as_str).unwrap_or_default() {
            "subflow" => {
                let Some(child) = children.first().filter(|c| is_final(&c.status)) else {
                    return Ok(());
                };
                if failed(child) {
                    return self.route(tx, &ctx, cause(child, errors::FLOW_FAILED)).await;
                }
                let output = child.output.clone().unwrap_or(Value::Null);
                let action = interpret::complete(&ctx.state, &ctx.raw, output, &ctx.limits.state);
                self.act(tx, &ctx, action).await
            }
            "parallel" => {
                if let Some(child) = children.iter().find(|c| failed(c)) {
                    // C10: a branch's uncaught failure cancels its siblings.
                    store::cancel_children(tx, ctx.run.id, wait).await?;
                    return self.route(tx, &ctx, cause(child, errors::BRANCH_FAILED)).await;
                }
                let count = awaiting.get("count").and_then(Value::as_u64).unwrap_or(0);
                let done = children.iter().filter(|c| c.status == "SUCCEEDED").count();
                if u64::try_from(done).unwrap_or(0) < count {
                    return Ok(());
                }
                let outputs = children
                    .iter()
                    .map(|c| c.output.clone().unwrap_or(Value::Null))
                    .collect();
                let action = interpret::complete(&ctx.state, &ctx.raw, Value::Array(outputs), &ctx.limits.state);
                self.act(tx, &ctx, action).await
            }
            "map" => {
                let items = awaiting
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let tolerated = awaiting.get("tolerated").and_then(Value::as_u64).unwrap_or(0);
                let concurrency = awaiting.get("concurrency").and_then(Value::as_u64).unwrap_or(1);
                let context = awaiting.get("context").cloned().unwrap_or(Value::Null);
                let failures = children.iter().filter(|c| failed(c)).count();
                if u64::try_from(failures).unwrap_or(u64::MAX) > tolerated {
                    store::cancel_children(tx, ctx.run.id, wait).await?;
                    let first = children.iter().find(|c| failed(c));
                    let error = first.map_or_else(
                        || FlowError::named(errors::ITEM_FAILED),
                        |c| cause(c, errors::ITEM_FAILED),
                    );
                    return self.route(tx, &ctx, error).await;
                }
                let mut running = children.iter().filter(|c| !is_final(&c.status)).count();
                let mut started = children.len();
                while u64::try_from(running).unwrap_or(u64::MAX) < concurrency && started < items.len() {
                    self.spawn_item(tx, &ctx, wait, started, &items[started], &context)
                        .await?;
                    started += 1;
                    running += 1;
                }
                if started < items.len() || running > 0 {
                    return Ok(());
                }
                let outputs = children
                    .iter()
                    .map(|c| match c.status.as_str() {
                        "SUCCEEDED" => c.output.clone().unwrap_or(Value::Null),
                        _ => Value::Null,
                    })
                    .collect();
                let action = interpret::complete(&ctx.state, &ctx.raw, Value::Array(outputs), &ctx.limits.state);
                self.act(tx, &ctx, action).await
            }
            _ => Ok(()),
        }
    }
}

/// How a module call ends its step (kn-dev spec p4/04 C11).
#[derive(Debug, PartialEq)]
enum CallEnd {
    /// The result; `cancel` is the pending task a `200` leaves behind.
    Complete { value: Value, cancel: Option<Uuid> },
    /// The error; `cancel` is the pending task it leaves behind.
    Raise { error: FlowError, cancel: Option<Uuid> },
    /// A `202`: the step waits for the task.
    Park(Box<module_tasks::Task>),
}

/// The result of a final module task: its output, its error, or `States.Timeout` for a task that
/// ended without an outcome.
fn task_outcome(task: Option<&module_tasks::Task>) -> Result<Value, FlowError> {
    let timeout = || FlowError::new(errors::TIMEOUT, "the module task passed its deadline");
    let Some(task) = task else {
        return Err(timeout());
    };
    match task.status.as_str() {
        module_tasks::SUCCEEDED => Ok(task.output.clone().unwrap_or_else(|| json!({}))),
        module_tasks::FAILED => {
            let error = task.error.as_ref();
            let name = error
                .and_then(|e| e.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(errors::TASK_FAILED);
            let cause = error
                .and_then(|e| e.get("cause"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            Err(FlowError::new(name, cause))
        }
        _ => Err(timeout()),
    }
}

/// C11: what the call's answer and the attempt's task make of the step. A `202` parks the step,
/// unless the module completed the task before the engine read the `202`: that completion is
/// taken at once. Any other outcome settles the task: a `200` is the result and an error is
/// raised, each cancelling a pending task; but a task the module already completed is the result
/// of a call that then failed.
fn settle_call(result: Result<Option<Value>, FlowError>, task: Option<module_tasks::Task>) -> CallEnd {
    let pending = task.as_ref().filter(|task| task.is_pending()).map(|task| task.id);
    let completed = task
        .as_ref()
        .is_some_and(|task| matches!(task.status.as_str(), module_tasks::SUCCEEDED | module_tasks::FAILED));
    match (result, task) {
        (Ok(Some(value)), _) => CallEnd::Complete { value, cancel: pending },
        (Ok(None), Some(task)) if task.is_pending() && !task.expired => CallEnd::Park(Box::new(task)),
        (Ok(None), Some(task)) if task.is_pending() => CallEnd::Raise {
            error: FlowError::new(errors::TIMEOUT, "the module task passed its deadline"),
            cancel: Some(task.id),
        },
        (Ok(None), task) => match task_outcome(task.as_ref()) {
            Ok(value) => CallEnd::Complete { value, cancel: None },
            Err(error) => CallEnd::Raise { error, cancel: None },
        },
        (Err(_), Some(task)) if completed => match task_outcome(Some(&task)) {
            Ok(value) => CallEnd::Complete { value, cancel: None },
            Err(error) => CallEnd::Raise { error, cancel: None },
        },
        (Err(error), _) => CallEnd::Raise { error, cancel: pending },
    }
}

/// The action of a wait that ended with `payload`. A task that waited for a connector's result
/// (kn-dev spec p10/16 R26) completes with the payload as its result, so `resultSelector` and
/// `resultPath` apply; a wait state writes it at its `resultPath`.
fn resumed_action(ctx: &Ctx, payload: Option<Value>) -> Action {
    let task = ctx.state.get("type").and_then(Value::as_str) == Some("task");
    match payload {
        Some(payload) if task => interpret::complete(&ctx.state, &ctx.raw, payload, &ctx.limits.state),
        payload => interpret::resumed(&ctx.state, &ctx.raw, payload, &ctx.limits.state),
    }
}

/// Whether `run` waits on `wait`.
fn awaits(run: &Run, wait: Uuid) -> bool {
    run.awaiting.as_ref().and_then(|a| uuid_at(a, "id")) == Some(wait)
}

/// Whether a signal was delivered to `run`'s wait (its resume job is on the queue).
fn delivered(run: &Run) -> bool {
    run.awaiting.as_ref().is_some_and(|a| a.get("delivered").is_some())
}

/// A waiting run's due time: a time wait's, or a signal wait's timeout.
fn due(run: &Run) -> Option<Timestamp> {
    run.awaiting
        .as_ref()
        .and_then(|a| a.get("until"))
        .and_then(Value::as_str)
        .and_then(|t| t.parse().ok())
}

/// The sequence of the step a waiting run is in.
fn awaited_sequence(run: &Run) -> i32 {
    run.awaiting
        .as_ref()
        .and_then(|a| a.get("sequence"))
        .and_then(Value::as_i64)
        .and_then(|s| i32::try_from(s).ok())
        .unwrap_or(run.step_count)
}

/// Locks run `id` after its tree's root.
async fn lock_tree(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Run>, JobError> {
    let Some(root) = store::root_of(tx, id).await? else {
        return Ok(None);
    };
    if root != id {
        store::lock(tx, root).await?;
    }
    Ok(store::lock(tx, id).await?)
}

/// `States.ParametersInvalid` with each violation's pointer and constraint, never its value.
/// A step tool's events could not be committed.
fn outbox_error(error: kn_outbox::OutboxError) -> JobError {
    match error {
        kn_outbox::OutboxError::Db(error) => JobError::Db(error),
        other => JobError::Invalid(other.to_string()),
    }
}

fn parameters_invalid(violations: &[core_catalogs::json_schema::Violation]) -> FlowError {
    let problems: Vec<String> = violations
        .iter()
        .map(|v| format!("{} at {}", v.code, if v.path.is_empty() { "/" } else { &v.path }))
        .collect();
    FlowError::new(errors::PARAMETERS_INVALID, problems.join(", "))
}

/// After `run` ended with `status`: its parent's wake, and a scheduled run's job run (C16).
pub(crate) async fn ended(
    tx: &mut TenantTx<'_>,
    queue: &JobQueue,
    run: &Run,
    status: &'static str,
    error: Option<&FlowError>,
) -> Result<(), JobError> {
    if let (Some(parent), Some(wait)) = (run.parent_run_id, run.parent_wait) {
        let payload = json!({"runId": parent, "wait": wait});
        // A child carries its parent's context (R17).
        enqueue_for(
            queue,
            tx,
            run,
            step_job(payload, Duration::ZERO, Duration::from_secs(60)),
        )
        .await?;
    }
    if let Some(job_run) = run.job_run_id {
        let detail = error.map(|e| match &e.cause {
            Some(cause) => format!("{}: {cause}", e.name),
            None => e.name.clone(),
        });
        let end = core_jobs::run::Finish {
            status,
            error_code: (status == "FAILED").then_some("HANDLER_FAILED"),
            error_detail: detail.as_deref(),
            output: Some(json!({"flowRun": run.id})),
            dry_run: None,
        };
        core_jobs::run::finish(tx, job_run, end).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p6/10 C8: a task step job's lease exceeds the largest timeout the task may
    /// run under by more than the 30 s `api_task` keeps: its own `timeoutSeconds`, or, without
    /// one, the largest allowed (`apis.call.max-timeout-seconds` and every tool's at most 300).
    #[test]
    fn lease_exceeds_the_largest_task_timeout() {
        let largest = 300;
        let without = json!({"type": "task", "tool": "api.a.b"});
        assert!(step_timeout(Some(&without)) > Duration::from_secs(largest + 30));
        for seconds in [1_u64, 30, 120, 300] {
            let task = json!({"type": "task", "tool": "api.a.b", "timeoutSeconds": seconds});
            assert!(
                step_timeout(Some(&task)) > Duration::from_secs(seconds + 30),
                "{seconds}"
            );
        }
    }

    #[test]
    fn payloads_name_their_wake() {
        let run = Uuid::now_v7();
        let other = Uuid::now_v7();
        assert_eq!(
            parse(&json!({"runId": run, "token": other})),
            Some((run, Wake::Step(other)))
        );
        assert_eq!(
            parse(&json!({"runId": run, "wait": other})),
            Some((run, Wake::Child(other)))
        );
        assert_eq!(
            parse(&json!({"runId": run, "wait": other, "timeout": true})),
            Some((run, Wake::WaitTimeout(other)))
        );
        assert_eq!(
            parse(&json!({"runId": run, "deadline": true})),
            Some((run, Wake::Deadline))
        );
        assert_eq!(parse(&json!({"runId": run})), None);
    }

    #[test]
    fn a_task_step_job_outlasts_the_task() {
        assert_eq!(step_timeout(None), Duration::from_secs(60));
        assert_eq!(
            step_timeout(Some(&json!({"type": "task", "timeoutSeconds": 10}))),
            Duration::from_secs(70)
        );
        assert_eq!(step_timeout(Some(&json!({"type": "pass"}))), Duration::from_secs(60));
    }

    fn task(status: &str, expired: bool) -> module_tasks::Task {
        module_tasks::Task {
            id: Uuid::now_v7(),
            tenant_module_id: Uuid::now_v7(),
            action: "export".to_owned(),
            run_id: Uuid::now_v7(),
            step_id: Uuid::now_v7(),
            call_id: Uuid::now_v7(),
            status: status.to_owned(),
            output: (status == module_tasks::SUCCEEDED).then(|| json!({"rows": 42})),
            error: (status == module_tasks::FAILED).then(|| json!({"name": "Orders.NotFound", "cause": "no A-17"})),
            expires_at: 0,
            expired,
            last_heartbeat_at: None,
            created_at: 0,
            completed_at: None,
        }
    }

    fn unavailable() -> FlowError {
        FlowError::new(errors::MODULE_UNAVAILABLE, "HTTP 503")
    }

    struct NoHost;

    impl ModuleTool for NoHost {
        fn call<'a>(
            &'a self,
            _: &'a ModuleEntry,
            _: ToolCall<'a>,
        ) -> futures::future::BoxFuture<'a, Result<ModuleAnswer, FlowError>> {
            Box::pin(async { Err(unavailable()) })
        }
    }

    /// Kn-dev spec p4/07 C20: the action call carries the visit's call id as `visitId`; the
    /// entry made for the step has none until the visit is known, and a core tool has none.
    #[test]
    fn action_call_carries_the_visit_id() {
        let entry = ModuleEntry {
            key: "kn-notify.email".to_owned(),
            owner: Some("module:kn-notify".to_owned()),
            output_schema: None,
            errors: Vec::new(),
            step: "Send".to_owned(),
            attempt: 2,
            visit_id: Uuid::nil(),
            timeout_seconds: None,
            max_timeout_seconds: None,
        };
        let visit = Uuid::now_v7();
        let mut called = Called::Module(Arc::new(NoHost), Box::new(entry));
        called.name_the_visit(visit);
        let Called::Module(_, entry) = &called else {
            unreachable!()
        };
        assert_eq!(entry.visit_id, visit);
        // A second attempt of the same visit keeps it.
        called.name_the_visit(visit);
        let Called::Module(_, entry) = &called else {
            unreachable!()
        };
        assert_eq!(entry.visit_id, visit);
    }

    /// Kn-dev spec p4/04 C11: a `202` parks the step on its pending task.
    #[test]
    fn a_202_parks_on_the_pending_task() {
        let pending = task(module_tasks::PENDING, false);
        assert_eq!(
            settle_call(Ok(None), Some(pending.clone())),
            CallEnd::Park(Box::new(pending))
        );
    }

    /// C12: a completion that arrives before the engine has read the `202` is kept and taken
    /// when the step would park.
    #[test]
    fn a_completion_before_the_202_is_taken() {
        let done = settle_call(Ok(None), Some(task(module_tasks::SUCCEEDED, false)));
        assert_eq!(
            done,
            CallEnd::Complete {
                value: json!({"rows": 42}),
                cancel: None
            }
        );
        let CallEnd::Raise { error, cancel } = settle_call(Ok(None), Some(task(module_tasks::FAILED, false))) else {
            panic!("a failed task raises its error");
        };
        assert_eq!(
            (error.name.as_str(), error.cause.as_deref(), cancel),
            ("Orders.NotFound", Some("no A-17"), None)
        );
    }

    /// C11: a `200` is the result and cancels the task it leaves pending.
    #[test]
    fn a_200_cancels_the_task() {
        let pending = task(module_tasks::PENDING, false);
        let id = pending.id;
        assert_eq!(
            settle_call(Ok(Some(json!({"ok": true}))), Some(pending)),
            CallEnd::Complete {
                value: json!({"ok": true}),
                cancel: Some(id)
            }
        );
        // A sync action has no task.
        assert_eq!(
            settle_call(Ok(Some(json!({}))), None),
            CallEnd::Complete {
                value: json!({}),
                cancel: None
            }
        );
    }

    /// C11: the reference deleted the task when the call failed, losing an outcome the module had
    /// already delivered. A completed task is the result of a call that then failed.
    #[test]
    fn a_completed_task_survives_a_failed_call() {
        assert_eq!(
            settle_call(Err(unavailable()), Some(task(module_tasks::SUCCEEDED, false))),
            CallEnd::Complete {
                value: json!({"rows": 42}),
                cancel: None
            }
        );
        let pending = task(module_tasks::PENDING, false);
        let id = pending.id;
        assert_eq!(
            settle_call(Err(unavailable()), Some(pending)),
            CallEnd::Raise {
                error: unavailable(),
                cancel: Some(id)
            }
        );
        assert_eq!(
            settle_call(Err(unavailable()), None),
            CallEnd::Raise {
                error: unavailable(),
                cancel: None
            }
        );
    }

    /// C13: a task past its deadline never parks; a task that ended without an outcome is a
    /// timeout.
    #[test]
    fn a_task_past_its_deadline_raises_timeout() {
        let late = task(module_tasks::PENDING, true);
        let id = late.id;
        let CallEnd::Raise { error, cancel } = settle_call(Ok(None), Some(late)) else {
            panic!("an expired task does not park");
        };
        assert_eq!((error.name.as_str(), cancel), (errors::TIMEOUT, Some(id)));
        for status in [module_tasks::EXPIRED, module_tasks::CANCELLED] {
            let CallEnd::Raise { error, .. } = settle_call(Ok(None), Some(task(status, true))) else {
                panic!("{status} has no outcome");
            };
            assert_eq!(error.name, errors::TIMEOUT, "{status}");
        }
        assert_eq!(task_outcome(None).unwrap_err().name, errors::TIMEOUT);
    }

    #[test]
    fn a_task_wake_is_parsed() {
        let run = Uuid::now_v7();
        let wait = Uuid::now_v7();
        assert_eq!(
            parse(&json!({"runId": run, "wait": wait, "task": true})),
            Some((run, Wake::Task(wait)))
        );
        assert_eq!(
            parse(&json!({"runId": run, "wait": wait, "timeout": true})),
            Some((run, Wake::WaitTimeout(wait)))
        );
    }
}
