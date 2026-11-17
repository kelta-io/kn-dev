//! Tools that run inside a step job (spec p3/03 C4, C8): the engine calls a [`Tool`] outside the
//! step's transaction, under the task's timeout, with the step's id as its idempotency key, then
//! commits the result in a second transaction, unless the run moved on meanwhile (a cancel).
//! `flow.invoke` and subflow tools are child runs. A `module` entry runs through the module host
//! ([`ModuleTool`], kn-dev spec p4/04 C3).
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
}

/// The engine of one `flow-tools` key of kind `core` or `port`.
pub trait Tool: Send + Sync {
    /// One call: the result, or an error whose name the tool's catalog entry lists (C6). The
    /// engine drops the future at the task's timeout.
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>>;
}

/// The engine of one `flow-tools` key whose work joins its step's transaction.
pub trait StepTool: Send + Sync {
    /// What the call needs before the step's transaction opens. It holds no transaction, so the
    /// engine drops the future at the task's timeout.
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>>;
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

/// The tools the engine runs in a step job, by key, and the module host.
#[derive(Clone, Default)]
pub struct Tools {
    tools: HashMap<String, Arc<dyn Tool>>,
    step: HashMap<String, Arc<dyn StepTool>>,
    modules: ModuleSlot,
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
}
