//! Tools that run inside a step job (spec p3/03 C4, C8): the engine calls one outside the step's
//! transaction, under the task's timeout, with the step's id as its idempotency key, then
//! commits the result in a second transaction, unless the run moved on meanwhile (a cancel).
//! This slice ships none: `flow.invoke` and subflow tools are child runs. Record tools (slice
//! p3/06) and module ports register here.

use std::collections::HashMap;
use std::sync::Arc;

use core_flows::errors::FlowError;
use futures::future::BoxFuture;
use kn_db::TenantScope;
use serde_json::Value;
use uuid::Uuid;

/// One call of a tool.
pub struct ToolCall<'a> {
    /// The run's tenant.
    pub tenant: &'a TenantScope,
    /// The run.
    pub run_id: Uuid,
    /// The step: the call's idempotency key. A repeated attempt after a crash has the same id.
    pub step_id: Uuid,
    /// The user the run acts as (C14).
    pub actor: Option<Uuid>,
    /// The task's resolved parameters, checked against the tool's `inputSchema`.
    pub parameters: &'a Value,
}

/// The engine of one `flow-tools` key of kind `core` or `port`.
pub trait Tool: Send + Sync {
    /// One call: the result, or an error whose name the tool's catalog entry lists (C6). The
    /// engine drops the future at the task's timeout.
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>>;
}

/// The tools the engine runs in a step job, by key.
#[derive(Clone, Default)]
pub struct Tools(HashMap<String, Arc<dyn Tool>>);

impl Tools {
    /// No tool.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `key` with `tool`.
    #[must_use]
    pub fn with(mut self, key: &str, tool: Arc<dyn Tool>) -> Self {
        self.0.insert(key.to_owned(), tool);
        self
    }

    /// The tool `key`.
    pub fn get(&self, key: &str) -> Option<Arc<dyn Tool>> {
        self.0.get(key).cloned()
    }
}
