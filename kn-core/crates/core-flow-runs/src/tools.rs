//! Tools that run inside a step job (spec p3/03 C4, C8): the engine calls a [`Tool`] outside the
//! step's transaction, under the task's timeout, with the step's id as its idempotency key, then
//! commits the result in a second transaction, unless the run moved on meanwhile (a cancel).
//! `flow.invoke` and subflow tools are child runs. A `port` entry runs through [`Ports`], the
//! module tool port (kn-dev spec p3/10 C2): its owner module's `POST /internal/flow-tools/calls`.
//!
//! A [`StepTool`] (kn-dev spec p3/06 C3, C7, C13: the record tools) works in the step's own
//! transaction instead: [`StepTool::prepare`] runs before the transaction opens, so a step holds
//! one connection, and [`Prepared::call`] in a savepoint of it, every statement bounded by the
//! task's remaining time. The savepoint is released only once the step's result checks pass
//! and the run is still at the step; any failure, and a run that moved on, roll it back. A
//! step's writes commit with the step or not at all.

use std::collections::HashMap;
use std::sync::Arc;

use core_flows::errors::FlowError;
use futures::future::BoxFuture;
use kn_db::{TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use serde_json::Value;
use uuid::Uuid;

use crate::ports::{self, Ports};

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

/// The tools the engine runs in a step job, by key, and the module ports.
#[derive(Clone, Default)]
pub struct Tools {
    tools: HashMap<String, Arc<dyn Tool>>,
    step: HashMap<String, Arc<dyn StepTool>>,
    ports: Ports,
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

    /// Runs every `port` entry through `ports` (kn-dev spec p3/10 C2).
    #[must_use]
    pub fn with_ports(mut self, ports: Ports) -> Self {
        self.ports = ports;
        self
    }

    /// The engine of the port entry `entry`.
    pub fn port(&self, entry: ports::Entry) -> Arc<dyn Tool> {
        self.ports.tool(entry)
    }
}
