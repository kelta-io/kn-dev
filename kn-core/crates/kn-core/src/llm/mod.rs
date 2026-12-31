//! The LLM step (kn-dev spec p10/12): the flow tool `llm.complete` and its call rows.
//!
//! [`Complete`] is a core [`Tool`]. It reads the prompt and the model in its own short
//! transaction (R9, R12: never from a cache), renders the messages with `core_llm`, then makes
//! its one outbound call outside any step transaction, as `ApiTool` does (R15). Its call row is
//! committed `STARTED` before the provider is asked ([`calls::Calls::started`]) and settled
//! after. The credential is opened only through `flows.llm` (R12). It reads no record (R11).
//!
//! An exhausted call window defers the step without spending an attempt (R24). A reviewed
//! answer parks the step on its approval request (R27, R28).

pub mod calls;
pub(crate) mod client;
pub mod retention;
mod review;

use std::sync::Arc;

use core_flow_runs::tools::{Tool, ToolAnswer, ToolCall};
use core_flows::errors::{self, FlowError};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, NodeBinding, TenantTx};
use kn_settings::Settings;
use serde_json::{Value, json};

use self::calls::Identity;
use self::client::{Ask, Client, Outcome, Purpose, SchemaOnly};

/// The tool's `flow-tools` key.
pub const KEY: &str = "llm.complete";

fn error(name: &str, cause: &str) -> FlowError {
    FlowError::new(name, cause)
}

fn internal(e: impl std::fmt::Display) -> FlowError {
    tracing::warn!(error = %e, "an llm call could not read its state");
    FlowError::new(errors::TASK_FAILED, "the call could not read its state")
}

/// The `llm.complete` tool.
pub struct Complete {
    db: Db,
    settings: Settings,
    client: Arc<Client>,
}

impl Complete {
    /// The tool over the process's one client of a model.
    #[allow(clippy::new_ret_no_self)]
    pub(crate) fn new(db: Db, settings: Settings, client: Arc<Client>) -> Arc<dyn Tool> {
        Arc::new(Self { db, settings, client })
    }

    async fn run(&self, call: ToolCall<'_>, deferrals: u32) -> Result<ToolAnswer, FlowError> {
        let params = call.parameters;
        let prompt_ref = params.get("prompt").and_then(Value::as_object);
        let Some(prompt) = prompt_ref.and_then(|p| p.get("name")).and_then(Value::as_str) else {
            return Err(error(errors::PARAMETERS_INVALID, "prompt"));
        };
        let version = prompt_ref.and_then(|p| p.get("version")).and_then(Value::as_i64);
        let review = review::Review::read(params)?;
        let binding = call
            .context
            .as_ref()
            .map_or_else(|| NodeBinding::root("kn-core:llm"), |c| c.binding());
        let none = json!({});
        let ask = Ask {
            purpose: Purpose::Flow,
            tenant: call.tenant,
            binding,
            who: Identity {
                run: Some(call.run_id),
                flow: call.flow_id,
                actor: call.actor,
                call_id: call.step_id,
            },
            prompt: (prompt, version),
            model: params.get("model").and_then(Value::as_str),
            variables: params.get("variables").unwrap_or(&none),
            parameters: params,
            tree: Some(call.root_run_id),
            review: review.is_some(),
            attempts: None,
            deadline: call.deadline,
        };
        let done = match self.client.complete(&ask, &mut SchemaOnly).await? {
            Outcome::Done(done) => done,
            Outcome::Deferred(after) => {
                let tenant = self.settings.tenant(call.tenant.id()).await;
                let view = tenant.unwrap_or_else(|_| self.settings.platform());
                if u64::from(deferrals) >= view.u64_or("llm.max-deferrals", 10) {
                    return Err(error("Llm.BudgetExceeded", "rate"));
                }
                return Ok(ToolAnswer::Deferred(after));
            }
        };
        if let Some(review) = review {
            return self
                .request_review(&call, binding, &ask.who, done.row, review, done.unsettled)
                .await;
        }
        Ok(ToolAnswer::Output(json!({
            "output": done.value,
            "call": done.row,
            "promptVersion": done.prompt_version,
            "model": done.model,
            "usage": done.usage,
            "cost": done.cost,
            "replayed": done.replayed,
        })))
    }
}

impl Tool for Complete {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            match self.run(call, 0).await? {
                ToolAnswer::Output(value) => Ok(value),
                ToolAnswer::Deferred(after) => Err(error("Llm.BudgetExceeded", "rate").retry_after(after)),
                ToolAnswer::Waiting { .. } => Err(error(errors::TASK_FAILED, "the review needs a durable flow run")),
            }
        }
        .boxed()
    }

    fn call_with_deferrals<'a>(
        &'a self,
        call: ToolCall<'a>,
        deferrals: u32,
    ) -> BoxFuture<'a, Result<ToolAnswer, FlowError>> {
        self.run(call, deferrals).boxed()
    }

    fn settled<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        target: uuid::Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        self.review_decision(tx, target).boxed()
    }
}

/// Where `main()` puts the tool once the egress client and the credential reader exist (like
/// `core_flow_runs::ApiSlot`): until it is set a call fails `States.TaskFailed`.
#[derive(Clone, Default)]
pub struct Slot(Arc<std::sync::OnceLock<Arc<dyn Tool>>>);

impl Slot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `tool` in the slot; `false` when it was set already.
    pub fn set(&self, tool: Arc<dyn Tool>) -> bool {
        self.0.set(tool).is_ok()
    }
}

impl Tool for Slot {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        match self.0.get() {
            Some(tool) => tool.call(call),
            None => async { Err(FlowError::new(errors::TASK_FAILED, "the LLM step is not wired")) }.boxed(),
        }
    }

    fn call_with_deferrals<'a>(
        &'a self,
        call: ToolCall<'a>,
        deferrals: u32,
    ) -> BoxFuture<'a, Result<ToolAnswer, FlowError>> {
        match self.0.get() {
            Some(tool) => tool.call_with_deferrals(call, deferrals),
            None => async { Err(FlowError::new(errors::TASK_FAILED, "the LLM step is not wired")) }.boxed(),
        }
    }

    fn settled<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        target: uuid::Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        match self.0.get() {
            Some(tool) => tool.settled(tx, target),
            None => Box::pin(async { Ok(Some(Err(error(errors::TASK_FAILED, "the LLM tool is unavailable")))) }),
        }
    }
}
