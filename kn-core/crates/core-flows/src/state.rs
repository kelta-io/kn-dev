//! The run state `$` (spec p3/03 C2, C10; README design call 3): one shape for every trigger.
//! A launch's input lands at `$.input` once, how the run started at `$.trigger` and the run at
//! `$.run`; a record trigger (slice p3/07) adds `$.record`. A map item's state is its own:
//! `{"item", "index", "context"}`; a parallel branch's is the parallel's input.

use serde_json::{Value, json};

/// How a run started: `$.trigger.type` and the run's `trigger` attribute
/// (kn-protocol `flow-run-trigger.v1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// `POST /api/flow-runs` naming a flow.
    Launch,
    /// A `flow.run` scheduled job.
    Schedule,
    /// A retry of a final run.
    Retry,
    /// A task of `flow.invoke` or of a tenant subflow tool.
    Subflow,
    /// Branch `n` of a parallel.
    Branch(u64),
    /// Item `n` of a map.
    Item(u64),
}

impl Start {
    /// The `type` member.
    pub fn kind(self) -> &'static str {
        match self {
            Start::Launch => "launch",
            Start::Schedule => "schedule",
            Start::Retry => "retry",
            Start::Subflow => "subflow",
            Start::Branch(_) => "branch",
            Start::Item(_) => "item",
        }
    }

    /// `{type}`, with `index` for a branch or an item.
    pub fn to_json(self) -> Value {
        match self {
            Start::Branch(index) | Start::Item(index) => json!({"type": self.kind(), "index": index}),
            _ => json!({"type": self.kind()}),
        }
    }
}

/// `$.run`: the run's id, its flow's name and version, and when it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunInfo {
    /// The run's id.
    pub id: String,
    /// The flow's name.
    pub flow: String,
    /// The flow version the run pins.
    pub version: i64,
    /// RFC 3339.
    pub started_at: String,
}

/// The first run state of a run of a whole flow: `{"input", "trigger", "run"}`.
pub fn initial(input: Value, start: Start, run: &RunInfo) -> Value {
    started(input, start.to_json(), run)
}

/// The first run state of a run whose `trigger` carries more than its type: an event run's
/// `{"type": "event", "event", "eventId", "occurredAt"}` (kn-dev spec p3/09 C7).
pub fn started(input: Value, trigger: Value, run: &RunInfo) -> Value {
    json!({
        "input": input,
        "trigger": trigger,
        "run": {"id": run.id, "flow": run.flow, "version": run.version, "startedAt": run.started_at},
    })
}

/// The run state of map item `index`.
pub fn item(item: Value, index: u64, context: Value) -> Value {
    json!({"item": item, "index": index, "context": context})
}

/// `state` restarted by a retry from failure: the state before the failed state, with this
/// run's `trigger` and `run` (C13).
pub fn resumed(mut state: Value, start: Start, run: &RunInfo) -> Value {
    if let Value::Object(members) = &mut state {
        members.insert("trigger".into(), start.to_json());
        members.insert(
            "run".into(),
            json!({"id": run.id, "flow": run.flow, "version": run.version, "startedAt": run.started_at}),
        );
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> RunInfo {
        RunInfo {
            id: "r1".into(),
            flow: "sizer".into(),
            version: 3,
            started_at: "2026-11-08T12:00:00Z".into(),
        }
    }

    #[test]
    fn one_shape_per_trigger() {
        for start in [Start::Launch, Start::Schedule, Start::Retry, Start::Subflow] {
            let state = initial(json!({"amount": 5}), start, &run());
            // Sorted: a workspace build may enable serde_json's `preserve_order`.
            let mut members: Vec<&str> = state
                .as_object()
                .map(|m| m.keys().map(String::as_str).collect())
                .unwrap_or_default();
            members.sort_unstable();
            assert_eq!(members, ["input", "run", "trigger"], "{start:?}");
            assert_eq!(state["input"], json!({"amount": 5}), "the input is at $.input once");
            assert_eq!(state["trigger"]["type"], start.kind());
            assert_eq!(state["run"]["version"], 3);
        }
        assert_eq!(
            item(json!("x"), 2, json!({"tag": "t"})),
            json!({"item": "x", "index": 2, "context": {"tag": "t"}})
        );
        assert_eq!(Start::Branch(1).to_json(), json!({"type": "branch", "index": 1}));
    }

    #[test]
    fn a_resumed_state_keeps_its_data_and_takes_the_new_run() {
        let before = json!({"input": {"go": false}, "first": 1, "trigger": {"type": "launch"}, "run": {"id": "old"}});
        let state = resumed(before, Start::Retry, &run());
        assert_eq!(state["first"], 1);
        assert_eq!(state["input"], json!({"go": false}));
        assert_eq!(state["trigger"], json!({"type": "retry"}));
        assert_eq!(state["run"]["id"], "r1");
    }
}
