//! Flow definitions (spec p3/02): the checks a `flows` save runs on its `definition`. Pure: it
//! reads no database and owns no I/O. The `flows` save hook (core-metadata `flows`) gathers the
//! tenant's tools, trigger type and limits into a [`Context`] and calls [`validate`]; kn-protocol's
//! `flow-corpus.v1.json` keeps it in step with `flow-definition.v1`.
//!
//! Every problem is one [`Problem`] with its `FLOW_*` code and a JSON pointer rooted at the
//! definition, each answered as one `422` error object. All problems of a definition are reported
//! at once (R6), sorted by pointer, then code.

mod definition;
pub mod errors;
pub mod interpret;
pub mod log;
mod parameters;
pub mod paths;
pub mod scripts;
pub mod state;
pub mod templates;
#[cfg(test)]
mod wait;
pub mod webhooks;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

pub use definition::{each_task, is_signal_name, not_runnable, tool_keys, validate};

/// A member the language refuses that no other code covers.
pub const FLOW_DEFINITION_INVALID: &str = "FLOW_DEFINITION_INVALID";
/// `startAt` names no state of its machine.
pub const FLOW_START_UNKNOWN: &str = "FLOW_START_UNKNOWN";
/// A transition names no state of its machine.
pub const FLOW_TARGET_UNKNOWN: &str = "FLOW_TARGET_UNKNOWN";
/// Neither or both of `next` and `end`.
pub const FLOW_STATE_EXIT: &str = "FLOW_STATE_EXIT";
/// No path leads from `startAt` to the state.
pub const FLOW_STATE_UNREACHABLE: &str = "FLOW_STATE_UNREACHABLE";
/// A `type` outside the language.
pub const FLOW_STATE_TYPE_UNKNOWN: &str = "FLOW_STATE_TYPE_UNKNOWN";
/// A state type whose engine has not landed.
pub const FLOW_STATE_TYPE_UNAVAILABLE: &str = "FLOW_STATE_TYPE_UNAVAILABLE";
/// A task's tool is not in `flow-tools`.
pub const FLOW_TOOL_UNKNOWN: &str = "FLOW_TOOL_UNKNOWN";
/// A task's tool does not list the flow's trigger type.
pub const FLOW_TOOL_NOT_USABLE: &str = "FLOW_TOOL_NOT_USABLE";
/// A task's parameters fail its tool's `inputSchema`.
pub const FLOW_PARAMETERS_INVALID: &str = "FLOW_PARAMETERS_INVALID";
/// A query the engine does not accept.
pub const FLOW_PATH_INVALID: &str = "FLOW_PATH_INVALID";
/// A `flows.definition.*` limit, or a tool's `maxTimeoutSeconds`.
pub const FLOW_LIMIT_EXCEEDED: &str = "FLOW_LIMIT_EXCEEDED";
/// An active flow names a tool whose engine has not landed (C7).
pub const FLOW_NOT_RUNNABLE: &str = "FLOW_NOT_RUNNABLE";
/// A signal wait names a signal the flow does not declare (spec p3/08 C7).
pub const FLOW_SIGNAL_UNDECLARED: &str = "FLOW_SIGNAL_UNDECLARED";

/// `flows.definition.max-states`.
pub const MAX_STATES: &str = "flows.definition.max-states";
/// `flows.definition.max-bytes`.
pub const MAX_BYTES: &str = "flows.definition.max-bytes";
/// `flows.definition.max-depth`.
pub const MAX_DEPTH: &str = "flows.definition.max-depth";
/// `flows.definition.max-retry`.
pub const MAX_RETRY: &str = "flows.definition.max-retry";
/// `flows.wait.max-seconds`: the longest wait and signal timeout (spec p3/08 C3).
pub const MAX_WAIT_SECONDS: &str = "flows.wait.max-seconds";

/// The state types of the language (C1, R3).
pub const STATE_TYPES: [&str; 8] = ["task", "choice", "pass", "wait", "parallel", "map", "succeed", "fail"];

/// The state types whose engine has not landed (C17): none since slice p3/08 ran waits. The
/// mechanism stays for a later state type.
pub const UNAVAILABLE_STATE_TYPES: [&str; 0] = [];

/// The tool kinds an engine runs today: a `core` entry exists only with the code that runs it;
/// tenant `flow` (subflow) tools run since slice p3/03 (C7); a `module` entry is a module's
/// action, which the engine calls through the module host (kn-dev spec p4/04 C1, C3; p4/07 C14).
/// An `api-operation` entry is an operation of a tenant's `apis` item, called through the api
/// tool (kn-dev spec p6/10 C3). Spec p3/10's `port` kind is gone (kn-dev spec p4/07 C30).
pub const AVAILABLE_TOOL_KINDS: [&str; 5] = ["core", "flow", "module", "api-operation", "connector-operation"];

/// The `flows.definition.*` limits and `flows.wait.max-seconds` a definition is checked against
/// (C12; spec p3/08 C3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Every state of every machine.
    pub max_states: u64,
    /// The definition as compact JSON.
    pub max_bytes: u64,
    /// Parallel and map nesting.
    pub max_depth: u64,
    /// The largest `maxRetries`.
    pub max_retry: u64,
    /// The largest literal wait `seconds` and signal `timeoutSeconds`.
    pub max_wait_seconds: u64,
}

impl Default for Limits {
    /// The seeded defaults.
    fn default() -> Self {
        Self {
            max_states: 200,
            max_bytes: 262_144,
            max_depth: 5,
            max_retry: 10,
            max_wait_seconds: 31_536_000,
        }
    }
}

/// What a task checks about its tool: a `flow-tools` row, its schemas resolved (a subflow tool's
/// are its flow's).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tool {
    /// `kind`: `core`, `flow`, `module`, …
    pub kind: String,
    /// The schema of the parameters; `None`: anything.
    pub input_schema: Option<Value>,
    /// The trigger types that may use it; empty: every one.
    pub trigger_types: Vec<String>,
    /// The largest task `timeoutSeconds`.
    pub max_timeout_seconds: Option<u64>,
}

/// What a definition is checked against.
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    /// The flow's `trigger.type`, when it names a trigger type.
    pub trigger_type: Option<String>,
    /// The tools the definition names that exist, by key ([`tool_keys`] finds them).
    pub tools: BTreeMap<String, Tool>,
    /// The limits.
    pub limits: Limits,
    /// State types refused on save.
    pub unavailable_state_types: BTreeSet<String>,
    /// The signal names the flow declares in its `signals` (spec p3/08 C7).
    pub signals: BTreeSet<String>,
}

impl Context {
    /// A context for `trigger_type` with the default limits, no tools and no declared signals.
    pub fn new(trigger_type: Option<&str>) -> Self {
        Self {
            trigger_type: trigger_type.map(str::to_owned),
            tools: BTreeMap::new(),
            limits: Limits::default(),
            unavailable_state_types: UNAVAILABLE_STATE_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            signals: BTreeSet::new(),
        }
    }
}

/// One problem of a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// The `FLOW_*` code.
    pub code: &'static str,
    /// A JSON pointer rooted at the definition (`""` for the definition itself).
    pub pointer: String,
    /// The detail.
    pub message: String,
    /// The error's `meta`: `limit` and `setting`, or `constraint`.
    pub meta: Map<String, Value>,
}

impl Problem {
    pub(crate) fn new(code: &'static str, pointer: &str, message: impl Into<String>) -> Self {
        Self {
            code,
            pointer: pointer.to_owned(),
            message: message.into(),
            meta: Map::new(),
        }
    }

    pub(crate) fn limit(pointer: &str, limit: u64, setting: Option<&str>, message: impl Into<String>) -> Self {
        let mut problem = Self::new(FLOW_LIMIT_EXCEEDED, pointer, message);
        problem.meta.insert("limit".into(), json!(limit));
        if let Some(setting) = setting {
            problem.meta.insert("setting".into(), json!(setting));
        }
        problem
    }
}

/// `name` as one JSON pointer token.
pub(crate) fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Kn-dev spec p4/07 C30: `port` is no tool kind. No engine runs one, so a saved flow naming
    /// a stored `kind: port` row is not runnable. The `flow-tools` schemas drop the kind with
    /// kn-notify's seeded port row (C27).
    #[test]
    fn port_is_not_a_kind() {
        assert!(!AVAILABLE_TOOL_KINDS.contains(&"port"));
        let context = Context {
            trigger_type: None,
            tools: BTreeMap::from([(
                "mail.send".to_owned(),
                Tool {
                    kind: "port".into(),
                    ..Tool::default()
                },
            )]),
            limits: Limits::default(),
            unavailable_state_types: BTreeSet::new(),
            signals: BTreeSet::new(),
        };
        let definition =
            json!({"startAt": "Send", "states": {"Send": {"type": "task", "tool": "mail.send", "end": true}}});
        let problems = not_runnable(&definition, &context);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].code, FLOW_NOT_RUNNABLE);
    }
}
