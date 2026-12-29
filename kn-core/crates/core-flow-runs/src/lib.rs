//! Flow runs (spec p3/03): the engine that runs a flow version's state machine on the jobs
//! queue (spec p3/01), one state per queue job, and the resources that show it.
//!
//! - [`engine`]: the `core.flow-step` handler. A step job reads the run, executes its current
//!   state with core-flows' interpreter, writes the step and the new run state, and enqueues the
//!   next job, in one transaction (C4). Subflows, parallel branches and map items are child runs
//!   on the same queue; their parent waits without a worker (C10, C11). Run deadlines, task
//!   timeouts and the run tree's limits are enforced (C8, C9).
//! - [`hooks`]: `flow-runs` launch, retry and cancel as resource writes (C1, C12, C13);
//!   `flow-run-steps` read only; a flow with runs not final is not deleted (C17); a `flow.run`
//!   scheduled job names a flow and an input it accepts (C16).
//! - [`job`]: the `flow.run` job type: its job run ends when its flow run ends (C16).
//! - [`events`], [`records`]: the runs an event (spec p3/09) or a record change (spec p3/07)
//!   starts, in the consumer's transaction.
//! - [`tools`]: the tools that run in a step job: a [`Tool`] between two transactions, a
//!   [`StepTool`] (kn-core's record tools, kn-dev spec p3/06) in a savepoint of the step's own
//!   (`flow.invoke` and subflow tools are child runs).
//! - `signals`: `flow-signals` (spec p3/08): a signal sent to a root run ends the first wait of
//!   its tree for its name and key, or waits for one (C8–C14). Waits themselves are the engine's.

pub mod engine;
pub mod events;
pub mod hooks;
pub mod job;
pub mod module_tasks;
pub mod records;
mod signals;
pub(crate) mod store;
pub mod tools;
pub mod webhook;
mod wire_input;

use kn_db::TenantId;
use kn_settings::Settings;

/// A tool's errors are flow errors (C6).
pub use core_flows::errors::{self, FlowError};
pub use engine::{CONNECTOR_RESULT, Engine};
pub use job::FlowRunJob;
pub use signals::deliver as deliver_signal;
pub use tools::{
    ApiAnswer, ApiCall, ApiEntry, ApiSlot, ApiTool, ConnectorAnswer, ConnectorEntry, ConnectorSlot, ConnectorTool,
    ModuleAnswer, ModuleEntry, ModuleSlot, ModuleTool, Prepared, StepAnswer, StepTool, Tool, ToolCall, Tools,
};
pub use webhook::{Started, WebhookStart};

/// The run log.
pub const FLOW_RUNS: &str = "flow-runs";
/// The step log.
pub const FLOW_RUN_STEPS: &str = "flow-run-steps";
/// The signals sent to runs (spec p3/08).
pub const FLOW_SIGNALS: &str = "flow-signals";
/// The queue job of one state of one run: payload `{"runId", "token"}`; a parent's wake
/// `{"runId", "wait"}`, a wait's timeout `{"runId", "wait", "timeout": true}`, a time wait's
/// resume `{"runId", "wait", "resume": true}`, a signal's delivery `{"runId", "wait", "signal"}`
/// (spec p3/08 C4) and a run's deadline `{"runId", "deadline": true}`.
pub const STEP_KIND: &str = "core.flow-step";
/// The core tool that runs a subflow.
pub const INVOKE: &str = "flow.invoke";
/// The job type that starts a flow run (C16).
pub const JOB_TYPE: &str = "flow.run";

/// `409`: launching an inactive flow without `test` (R2).
pub const FLOW_INACTIVE: &str = "FLOW_INACTIVE";
/// `409`: cancelling a final run (C12), or signalling one (spec p3/08 C8).
pub const FLOW_RUN_FINAL: &str = "FLOW_RUN_FINAL";
/// `422`: a signal sent to a run another run started (spec p3/08 C8, C12).
pub const FLOW_RUN_NOT_ROOT: &str = "FLOW_RUN_NOT_ROOT";
/// `409`: a signal no wait takes to a run holding `flows.signal.max-pending-per-run` (spec p3/08 C8).
pub const FLOW_SIGNAL_BUFFER_FULL: &str = "FLOW_SIGNAL_BUFFER_FULL";
/// `409`: retrying a run that is not a `FAILED` or `CANCELLED` root run (C13).
pub const FLOW_RUN_NOT_RETRYABLE: &str = "FLOW_RUN_NOT_RETRYABLE";
/// `409`: deleting a flow with runs not final (C17).
pub const FLOW_HAS_ACTIVE_RUNS: &str = "FLOW_HAS_ACTIVE_RUNS";

/// A run's deadline when its flow sets none (C8).
pub const DEFAULT_TIMEOUT_KEY: &str = "flows.run.default-timeout-seconds";
/// The longest run deadline (C8).
pub const MAX_TIMEOUT_KEY: &str = "flows.run.max-timeout-seconds";
/// The most steps of one run tree (C9).
pub const MAX_STEPS_KEY: &str = "flows.run.max-steps";
/// The deepest subflow (C9).
pub const MAX_DEPTH_KEY: &str = "flows.run.max-depth";
/// The largest run state (C9).
pub const MAX_STATE_BYTES_KEY: &str = "flows.run.max-state-bytes";
/// The most items of one map (C9).
pub const MAP_MAX_ITEMS_KEY: &str = "flows.map.max-items";
/// The most map items at once (C9).
pub const MAP_MAX_CONCURRENCY_KEY: &str = "flows.map.max-concurrency";
/// The largest signal payload (spec p3/08 C8).
pub const MAX_SIGNAL_PAYLOAD_KEY: &str = "flows.signal.max-payload-bytes";
/// The most pending signals of one run (spec p3/08 C8).
pub const MAX_PENDING_SIGNALS_KEY: &str = "flows.signal.max-pending-per-run";

/// The run limits of a tenant, read from the settings (C8, C9, R6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunLimits {
    /// `flows.run.default-timeout-seconds`.
    pub default_timeout: u64,
    /// `flows.run.max-timeout-seconds`.
    pub max_timeout: u64,
    /// `flows.run.max-steps`.
    pub max_steps: u64,
    /// `flows.run.max-depth`.
    pub max_depth: u64,
    /// `flows.step-log.max-snapshot-bytes`.
    pub snapshot_bytes: usize,
    /// What one state checks.
    pub state: core_flows::interpret::Limits,
    /// `flows.trigger.max-chain-depth`: a tenant value only lowers its tier's or the platform's
    /// (spec p3/09 C10).
    pub max_chain_depth: u64,
}

impl Default for RunLimits {
    /// The seeded defaults.
    fn default() -> Self {
        Self {
            default_timeout: 3600,
            max_timeout: 86_400,
            max_steps: 500,
            max_depth: 10,
            snapshot_bytes: core_flows::log::DEFAULT_MAX_SNAPSHOT_BYTES,
            state: core_flows::interpret::Limits::default(),
            max_chain_depth: 5,
        }
    }
}

/// `flows.trigger.max-chain-depth` (spec p3/09 C10).
pub const MAX_CHAIN_DEPTH_KEY: &str = "flows.trigger.max-chain-depth";

/// The smaller of a tenant's own value of `key` and the first value set above it (its tier's,
/// the platform's or the default): a tenant value lowers the ceiling, never raises it.
fn lowered(view: &kn_settings::View, key: &str, fallback: u64) -> u64 {
    let Ok(chain) = view.chain(key) else {
        return fallback;
    };
    let value = |entry: &kn_settings::ChainEntry| entry.value.as_ref().and_then(serde_json::Value::as_u64);
    let own = chain.iter().find(|entry| entry.scope == "tenant").and_then(value);
    let ceiling = chain
        .iter()
        .filter(|entry| entry.scope != "tenant")
        .find_map(value)
        .unwrap_or(fallback);
    own.map_or(ceiling, |own| own.min(ceiling))
}

impl RunLimits {
    /// `tenant`'s limits; the platform's when its settings cannot be read.
    pub async fn of(settings: &Settings, tenant: TenantId) -> Self {
        let view = match settings.tenant(tenant).await {
            Ok(view) => view,
            Err(_) => settings.platform(),
        };
        let d = Self::default();
        let size = |key: &str, default: usize| {
            usize::try_from(view.u64_or(key, u64::try_from(default).unwrap_or(u64::MAX))).unwrap_or(default)
        };
        Self {
            default_timeout: view.u64_or(DEFAULT_TIMEOUT_KEY, d.default_timeout).max(1),
            max_timeout: view.u64_or(MAX_TIMEOUT_KEY, d.max_timeout).max(1),
            max_steps: view.u64_or(MAX_STEPS_KEY, d.max_steps).max(1),
            max_depth: view.u64_or(MAX_DEPTH_KEY, d.max_depth),
            snapshot_bytes: size(core_flows::log::MAX_SNAPSHOT_KEY, d.snapshot_bytes),
            state: core_flows::interpret::Limits {
                max_state_bytes: size(MAX_STATE_BYTES_KEY, d.state.max_state_bytes),
                max_map_items: size(MAP_MAX_ITEMS_KEY, d.state.max_map_items),
                max_map_concurrency: view.u64_or(MAP_MAX_CONCURRENCY_KEY, d.state.max_map_concurrency).max(1),
                max_wait_seconds: view
                    .u64_or(core_flows::MAX_WAIT_SECONDS, d.state.max_wait_seconds)
                    .max(1),
            },
            max_chain_depth: lowered(&view, MAX_CHAIN_DEPTH_KEY, d.max_chain_depth),
        }
    }

    /// A run's deadline in seconds: its flow's `timeoutSeconds`, else the default, at most the
    /// ceiling (C8).
    pub fn timeout(&self, flow: Option<u64>) -> u64 {
        flow.unwrap_or(self.default_timeout).min(self.max_timeout).max(1)
    }
}

#[cfg(test)]
mod tests {
    use core_flows::errors::PATH_NOT_FOUND;
    use core_flows::interpret::resolve;
    use serde_json::json;

    /// Kn-dev spec p6/10 C4 (the pitfall of reading `$.<key>`): a top-level api task reads
    /// `$.input.<key>`, a task in a map item reads `$.item`, and a query of a member the run state
    /// does not hold, such as today's `$.url`, fails `States.PathNotFound` before anything is sent.
    #[test]
    fn api_tool_parameters_read_input_and_item() {
        let top = json!({"input": {"id": 7, "lang": "nl"}, "trigger": {"type": "manual"}, "run": {}});
        let parameters = json!({"path": {"id.$": "$.input.id"}, "query": {"lang.$": "$.input.lang"}});
        assert_eq!(
            resolve(&parameters, &top).unwrap_or_default(),
            json!({"path": {"id": 7}, "query": {"lang": "nl"}})
        );
        let item = json!({"item": {"id": 9}, "context": {"lang": "en"}});
        let in_map = json!({"path": {"id.$": "$.item.id"}, "query": {"lang.$": "$.context.lang"}});
        assert_eq!(
            resolve(&in_map, &item).unwrap_or_default(),
            json!({"path": {"id": 9}, "query": {"lang": "en"}})
        );
        for root in [&top, &item] {
            let error = resolve(&json!({"path": {"id.$": "$.url"}}), root).err();
            assert_eq!(error.map(|e| e.name), Some(PATH_NOT_FOUND.to_owned()));
        }
        // The pitfall's shape: a top-level `$.id` is not the input's id.
        assert!(resolve(&json!({"path": {"id.$": "$.id"}}), &top).is_err());
    }
}
