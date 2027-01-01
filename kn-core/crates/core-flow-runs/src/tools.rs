//! Tools that run inside a step job (spec p3/03 C4, C8): the engine calls a [`Tool`] outside the
//! step's transaction, under the task's timeout, with the step's id as its idempotency key, then
//! commits the result in a second transaction, unless the run moved on meanwhile (a cancel).
//! `flow.invoke` and subflow tools are child runs. A `module` entry runs through the module host
//! ([`ModuleTool`], kn-dev spec p4/04 C3). An `api-operation` entry runs through kn-core's API
//! caller ([`ApiTool`], kn-dev spec p6/10): prepared in the step's transaction, called outside it.
//!
//! A [`StepTool`] (kn-dev spec p3/06 C3, C7, C13: the record tools) works in the step's own
//! transaction instead: [`StepTool::prepare`] runs before the transaction opens, so a step holds
//! one connection, and [`Prepared::call`] in a savepoint of it, every statement bounded by the
//! task's remaining time. The savepoint is released only once the step's result checks pass
//! and the run is still at the step; any failure, and a run that moved on, roll it back. A
//! step's writes commit with the step or not at all.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use core_flows::errors::FlowError;
use futures::future::BoxFuture;
use kn_db::{TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use serde_json::Value;
use uuid::Uuid;

/// One call of a tool.
pub struct ToolCall<'a> {
    /// The run's tenant.
    pub tenant: &'a TenantScope,
    /// The run.
    pub run_id: Uuid,
    /// The step: a core tool's idempotency key. A repeated attempt after a crash has the same id.
    pub step_id: Uuid,
    /// The task visit (kn-dev spec p3/10 C3): made when the run moves to the state, kept across
    /// the state's Retry attempts and a crash resume, new when the run enters it again. A port
    /// tool's idempotency key; a core tool keeps [`Self::step_id`], its effect commits with the
    /// step.
    pub call_id: Uuid,
    /// The run's flow.
    pub flow_id: Option<Uuid>,
    /// The run's `$.record`, when its state has one.
    pub record: Option<&'a Value>,
    /// When the engine stops waiting: the task's timeout from the call's start.
    pub deadline: tokio::time::Instant,
    /// The root of the run's tree (the run itself for a root run): its events' correlation id.
    pub root_run_id: Uuid,
    /// The user the run acts as (C14).
    pub actor: Option<Uuid>,
    /// The service principal the actor acts through, on a run a delegated request started
    /// (kn-dev spec p5/01 C21): each step is decided two-sided.
    pub actor_via: Option<Uuid>,
    /// The task's resolved parameters, checked against the tool's `inputSchema`.
    pub parameters: &'a Value,
    /// The task's `parameters` as its flow version writes them, before resolution: which names
    /// the author wrote literally (kn-dev spec p3/06 C5). `None` without any.
    pub written: Option<&'a Value>,
    /// The run's node context (kn-dev spec p9/06 R18), the step job's: a tool that reads outside
    /// the step's transaction reads at its node, as its assignment. `None` outside a step job.
    pub context: Option<kn_jobs::NodeContext>,
}

/// The engine of one `flow-tools` key of kind `core` or `port`.
pub trait Tool: Send + Sync {
    /// One call: the result, or an error whose name the tool's catalog entry lists (C6). The
    /// engine drops the future at the task's timeout.
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>>;

    /// A call that can defer to the next budget window without using a retry (p10/12 R24).
    fn call_with_deferrals<'a>(
        &'a self,
        call: ToolCall<'a>,
        _deferrals: u32,
    ) -> BoxFuture<'a, Result<ToolAnswer, FlowError>> {
        Box::pin(async move { self.call(call).await.map(ToolAnswer::Output) })
    }

    /// Reads a durable wait target under the original run's tenant and node.
    fn settled<'a, 'db>(
        &'a self,
        _tx: &'a mut TenantTx<'db>,
        _target: Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        Box::pin(async {
            Ok(Some(Err(FlowError::new(
                crate::errors::TASK_FAILED,
                "This tool cannot resume a wait",
            ))))
        })
    }
}

/// An inline core tool's result, budget deferral or durable wait.
pub enum ToolAnswer {
    /// The result to return to the flow.
    Output(Value),
    /// Delay to the next budget window without spending an attempt.
    Deferred(std::time::Duration),
    /// Poll a stored target without holding a worker between checks.
    Waiting {
        /// The target the tool already committed.
        target: Uuid,
        /// The review deadline, bounded by the flow run's own deadline.
        deadline: jiff::Timestamp,
    },
}

/// The engine of one `flow-tools` key whose work joins its step's transaction.
pub trait StepTool: Send + Sync {
    /// What the call needs before the step's transaction opens. It holds no transaction, so the
    /// engine drops the future at the task's timeout.
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>>;

    /// The resource a successful call is waiting for. Its id is persisted with the step.
    fn wait_for(&self, _output: &Value) -> Option<Uuid> {
        None
    }

    /// Check a parked call in the original run's tenant and node. A pending answer schedules
    /// another job, with no worker held between checks.
    fn settled<'a, 'db>(
        &'a self,
        _tx: &'a mut TenantTx<'db>,
        _target: Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        Box::pin(async {
            Ok(Some(Err(FlowError::new(
                crate::errors::TASK_FAILED,
                "This tool cannot resume a wait",
            ))))
        })
    }
}

/// A [`StepTool`]'s call, prepared.
pub trait Prepared: Send {
    /// The call in `tx`, a savepoint of the step's transaction: its result and the events it
    /// wrote, nothing committed. The engine never drops it: each statement is bounded instead.
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't;
}

/// What a [`Prepared`] call answered.
#[derive(Debug)]
pub struct StepAnswer {
    /// The task's result.
    pub output: Value,
    /// Its events, committed with the step.
    pub pending: Vec<PendingReceipt>,
}

/// A module action's `flow-tools` row and the attempt that calls it (kn-dev spec p4/04 C1, C4).
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleEntry {
    /// The tool key, `<moduleId>.<actionKey>`.
    pub key: String,
    /// The row's `owner`, `module:<moduleId>`.
    pub owner: Option<String>,
    /// The row's `outputSchema`.
    pub output_schema: Option<Value>,
    /// The error names the row lists.
    pub errors: Vec<String>,
    /// The task state's name.
    pub step: String,
    /// The attempt, from 1.
    pub attempt: u32,
    /// The task state's visit (kn-dev spec p3/10 C3, p4/07 C20): the same for every attempt of
    /// one visit, new on each visit. The action call's `visitId`, while its `callId` is the
    /// attempt's.
    pub visit_id: Uuid,
    /// The task's timeout as written: the task state's `timeoutSeconds`, else the row's. Absent,
    /// it is the row's ceiling (kn-dev spec p4/04 C2), which only the module host knows when the
    /// row has none.
    pub timeout_seconds: Option<u64>,
    /// The row's `maxTimeoutSeconds`. Absent, it is the action's bound (C2): `ceil(timeoutMs /
    /// 1000)` for a sync action, `async.maxDurationSeconds` for an async one.
    pub max_timeout_seconds: Option<u64>,
}

/// How a module answered an action call (kn-dev spec p4/04 C5, C11).
#[derive(Clone, Debug, PartialEq)]
pub enum ModuleAnswer {
    /// `200` with an output: the task's result.
    Output(Value),
    /// `202` from an async action: the step waits for its module task.
    Accepted,
}

/// Calls installed modules' actions (kn-dev spec p4/04 C3). The module host implements it; the
/// engine calls it outside any transaction, like every tool. [`ToolCall::call_id`] is the
/// attempt's call id ([`crate::module_tasks::attempt_call_id`]); an async action's task is the
/// `module_task` row of that id, which the implementation makes before the call.
pub trait ModuleTool: Send + Sync {
    /// Calls the action of `entry` for `call`.
    fn call<'a>(&'a self, entry: &'a ModuleEntry, call: ToolCall<'a>)
    -> BoxFuture<'a, Result<ModuleAnswer, FlowError>>;
}

/// Where `main()` puts the module host once it exists: the flow engine is built before the
/// module host, which needs parts built after the engine. Set once, explicitly; until then a
/// `module` tool has no engine and its task fails `States.TaskFailed`.
#[derive(Clone, Default)]
pub struct ModuleSlot(Arc<OnceLock<Arc<dyn ModuleTool>>>);

impl ModuleSlot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `tool` in the slot; `false` when it was set already.
    pub fn set(&self, tool: Arc<dyn ModuleTool>) -> bool {
        self.0.set(tool).is_ok()
    }

    fn get(&self) -> Option<Arc<dyn ModuleTool>> {
        self.0.get().cloned()
    }
}

impl std::fmt::Debug for ModuleSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSlot")
            .field("set", &self.0.get().is_some())
            .finish()
    }
}

/// One call of an `api-operation` row (kn-dev spec p6/10 C3): which operation of which API, and
/// what the visit carries across its attempts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiEntry {
    /// The tool key, `api.<api>.<operation>`.
    pub key: String,
    /// The row's `api`: the `apis` item's name.
    pub api: String,
    /// The row's `operation`: the operation's key.
    pub operation: String,
    /// The task state's `timeoutSeconds`, as written (C8: the first of the timeout chain).
    pub timeout_seconds: Option<u64>,
    /// The attempt whose `Idempotency-Key` this attempt carries (C9): 1 on a visit's first
    /// attempt, kept by a Retry after an attempt without a definite answer, the new attempt's
    /// number after a definite one.
    pub key_attempt: u32,
    /// How often this visit's step was deferred by the tenant's call budget (C13).
    pub deferrals: u32,
}

/// An inline call's output or its next eligible budget window.
#[derive(Clone, Debug, PartialEq)]
pub enum ApiAnswer {
    /// The answer, as the task's result `{status, headers, body}`.
    Output(Value),
    /// The tenant's call budget is spent (C13): the step's job runs again after this long (the
    /// next window), holding no worker and spending neither a retry attempt nor a job attempt.
    Deferred(std::time::Duration),
}

/// kn-core's API caller (kn-dev spec p6/10). [`ApiTool::prepare`] reads the API item, its
/// operation and the approved host in the step's transaction (C7: never from a cache);
/// [`ApiCall::call`] sends the request outside any transaction.
pub trait ApiTool: Send + Sync {
    /// The call of `entry`, or the error the task raises at once (the operation is gone, the
    /// host is no longer approved).
    fn prepare<'t, 'db>(
        &'t self,
        tx: &'t mut TenantTx<'db>,
        entry: &'t ApiEntry,
    ) -> BoxFuture<'t, Result<Box<dyn ApiCall>, FlowError>>;
}

/// A prepared API call.
pub trait ApiCall: Send {
    /// The task's timeout in seconds (C8's chain, clamped to the current ceiling).
    fn timeout_seconds(&self) -> u64;

    /// Sends the request for `call`. The engine drops the future at the task's timeout.
    fn call<'a>(self: Box<Self>, call: ToolCall<'a>) -> BoxFuture<'a, Result<ApiAnswer, FlowError>>;
}

/// Where `main()` puts kn-core's API caller (like [`ModuleSlot`]): until it is set an
/// `api-operation` task fails `States.TaskFailed`.
#[derive(Clone, Default)]
pub struct ApiSlot(Arc<OnceLock<Arc<dyn ApiTool>>>);

impl ApiSlot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `tool` in the slot; `false` when it was set already.
    pub fn set(&self, tool: Arc<dyn ApiTool>) -> bool {
        self.0.set(tool).is_ok()
    }

    fn get(&self) -> Option<Arc<dyn ApiTool>> {
        self.0.get().cloned()
    }
}

impl std::fmt::Debug for ApiSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiSlot").field("set", &self.0.get().is_some()).finish()
    }
}

/// One call of a `connector-operation` row (kn-dev spec p10/16 R25): which operation of which
/// connector, what the visit carries across its attempts, and whether the task waits for the
/// result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorEntry {
    /// The tool key, `connector.<connector>.<operation>`.
    pub key: String,
    /// The row's `connector`: the `connectors` item's name.
    pub connector: String,
    /// The row's `operation`: the operation's key.
    pub operation: String,
    /// The task state's `timeoutSeconds`, as written.
    pub timeout_seconds: Option<u64>,
    /// The attempt whose idempotency key this attempt carries (as for an API call, p6/10 C9).
    pub key_attempt: u32,
    /// The task's `await: true` (R26): wait for the vendor's result when the request is `PENDING`.
    pub await_result: bool,
}

/// How a connector call ended without an error.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnectorAnswer {
    /// The task's result `{requestId, status, output?, externalReference?, replayed}`.
    Output(Value),
    /// The request is `PENDING` and the task awaits it (R26): the step waits for the signal
    /// `connector-result` keyed by `request_id`, for at most `timeout_seconds`.
    Awaiting {
        /// The request's id, the signal's key.
        request_id: String,
        /// The request's `callbackTimeoutSeconds`, the wait's timeout.
        timeout_seconds: Option<u64>,
    },
}

/// kn-core's connector runtime (kn-dev spec p10/16). The engine hands it each call and the runs
/// it ends.
pub trait ConnectorTool: Send + Sync {
    /// Makes the call of `entry` through the connector call function.
    fn call<'a>(
        &'a self,
        entry: &'a ConnectorEntry,
        call: ToolCall<'a>,
    ) -> BoxFuture<'a, Result<ConnectorAnswer, FlowError>>;

    /// Cancels the `PENDING` requests `requests` in `tx`: their run ended while it waited for
    /// them (R26). The vendor is not told; a request already terminal is left as it is.
    fn cancel<'a, 'db>(&'a self, tx: &'a mut TenantTx<'db>, requests: &'a [Uuid]) -> BoxFuture<'a, Result<(), String>>;
}

/// Where `main()` puts kn-core's connector runtime (like [`ApiSlot`]): until it is set a
/// `connector-operation` task fails `States.TaskFailed`.
#[derive(Clone, Default)]
pub struct ConnectorSlot(Arc<OnceLock<Arc<dyn ConnectorTool>>>);

impl ConnectorSlot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `tool` in the slot; `false` when it was set already.
    pub fn set(&self, tool: Arc<dyn ConnectorTool>) -> bool {
        self.0.set(tool).is_ok()
    }

    fn get(&self) -> Option<Arc<dyn ConnectorTool>> {
        self.0.get().cloned()
    }
}

impl std::fmt::Debug for ConnectorSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectorSlot")
            .field("set", &self.0.get().is_some())
            .finish()
    }
}

/// The tools the engine runs in a step job, by key, the module host and the API caller.
#[derive(Clone, Default)]
pub struct Tools {
    tools: HashMap<String, Arc<dyn Tool>>,
    step: HashMap<String, Arc<dyn StepTool>>,
    modules: ModuleSlot,
    apis: ApiSlot,
    connectors: ConnectorSlot,
}

impl Tools {
    /// No tool.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `key` with `tool`.
    #[must_use]
    pub fn with(mut self, key: &str, tool: Arc<dyn Tool>) -> Self {
        self.tools.insert(key.to_owned(), tool);
        self
    }

    /// Runs `key` with `tool`, in its step's transaction.
    #[must_use]
    pub fn with_step(mut self, key: &str, tool: Arc<dyn StepTool>) -> Self {
        self.step.insert(key.to_owned(), tool);
        self
    }

    /// Runs each of `tools`, a key and what runs it, in its step's transaction.
    #[must_use]
    pub fn with_steps(mut self, tools: impl IntoIterator<Item = (&'static str, Arc<dyn StepTool>)>) -> Self {
        self.step
            .extend(tools.into_iter().map(|(key, tool)| (key.to_owned(), tool)));
        self
    }

    /// The tool `key`.
    pub fn get(&self, key: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(key).cloned()
    }

    /// The step tool `key`.
    pub fn get_step(&self, key: &str) -> Option<Arc<dyn StepTool>> {
        self.step.get(key).cloned()
    }

    /// Runs every `module` entry through the module host in `slot` (kn-dev spec p4/04 C3).
    #[must_use]
    pub fn with_modules(mut self, slot: ModuleSlot) -> Self {
        self.modules = slot;
        self
    }

    /// The module host, once `main()` set it.
    pub fn module(&self) -> Option<Arc<dyn ModuleTool>> {
        self.modules.get()
    }

    /// Runs every `api-operation` entry through the API caller in `slot` (kn-dev spec p6/10).
    #[must_use]
    pub fn with_apis(mut self, slot: ApiSlot) -> Self {
        self.apis = slot;
        self
    }

    /// Runs every `connector-operation` entry through the connector runtime in `slot` (kn-dev
    /// spec p10/16 R25).
    #[must_use]
    pub fn with_connectors(mut self, slot: ConnectorSlot) -> Self {
        self.connectors = slot;
        self
    }

    /// The connector runtime, once `main()` set it.
    pub fn connector(&self) -> Option<Arc<dyn ConnectorTool>> {
        self.connectors.get()
    }

    /// The API caller, once `main()` set it.
    pub fn api(&self) -> Option<Arc<dyn ApiTool>> {
        self.apis.get()
    }
}
