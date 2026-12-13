//! Error names and what a state does with one (spec p3/03 C5, C6, C8; p3/02 C15, C16): the
//! engine's names, `States.ALL`, a retrier's backoff and a catcher's target. kn-protocol's
//! `flow-run-error.v1` is the shape `{name, cause, details}`.

use std::time::Duration;

use serde_json::{Map, Value, json};

/// Matches every name except the run-level ones.
pub const ALL: &str = "States.ALL";
/// A task past its timeout, or a signal wait past its `timeoutSeconds` (spec p3/08 C11).
pub const TIMEOUT: &str = "States.Timeout";
/// A wait value read from the run state the wait cannot take, or a due time past
/// `flows.wait.max-seconds` (spec p3/08 C3). Its cause names the rule, never the value.
pub const WAIT_INVALID: &str = "States.WaitInvalid";
/// A tool failure without a name of its own.
pub const TASK_FAILED: &str = "States.TaskFailed";
/// Resolved parameters outside the tool's `inputSchema`.
pub const PARAMETERS_INVALID: &str = "States.ParametersInvalid";
/// A singular query that selects nothing.
pub const PATH_NOT_FOUND: &str = "States.PathNotFound";
/// A choice with no rule that holds and no default.
pub const NO_CHOICE_MATCHED: &str = "States.NoChoiceMatched";
/// A run state over `flows.run.max-state-bytes`.
pub const RESULT_TOO_LARGE: &str = "States.ResultTooLarge";
/// A parallel branch's uncaught error.
pub const BRANCH_FAILED: &str = "States.BranchFailed";
/// More map items failed than the map tolerates.
pub const ITEM_FAILED: &str = "States.ItemFailed";
/// A subflow's uncaught error.
pub const FLOW_FAILED: &str = "Flow.Failed";
/// A subflow past `flows.run.max-depth`.
pub const DEPTH_EXCEEDED: &str = "Flow.DepthExceeded";
/// A `fail` state without an `error`.
pub const FAILED: &str = "States.Failed";
/// A module action's call was refused at admission (the install is not installed, not active or
/// degraded), found no connection, a blocked destination, `502`, `503`, `504` or no principal
/// token, or the install holds too many pending tasks (kn-dev spec p4/04 C5, C10). Catchable;
/// every `module` entry lists it implicitly.
pub const MODULE_UNAVAILABLE: &str = "Module.Unavailable";
/// The run's identity does not hold the action's `permission`; the module is not called (kn-dev
/// spec p4/04 C7). Catchable; every `module` entry lists it implicitly.
pub const MODULE_FORBIDDEN: &str = "Module.Forbidden";

/// The run's `timeoutSeconds` passed (run-level).
pub const RUN_TIMEOUT: &str = "States.RunTimeout";
/// The run tree passed `flows.run.max-steps` (run-level).
pub const STEP_LIMIT_EXCEEDED: &str = "Flow.StepLimitExceeded";
/// The step's worker stopped on its last attempt, or a wait's resume job could not run
/// (run-level).
pub const ABANDONED: &str = "States.Abandoned";

/// A hop found the run's node context ended (kn-dev spec p9/06 R3, R4): `details.reason` is the
/// check that failed (`node-deleted`, `node-suspended`, `assignment-ended`, `out-of-reach`,
/// `mismatch`). Run-level.
pub const ORG_CONTEXT_ENDED: &str = "Flow.OrgContextEnded";
/// A `runAs` run whose user holds no live assignment covering the run's node, or one its grantor
/// no longer covers (kn-dev spec p9/06 R14): `details.node`, `details.reason` (`no-assignment`,
/// `not-covered`). The run is created `FAILED`.
pub const RUN_AS_OUT_OF_REACH: &str = "Flow.RunAsOutOfReach";
/// A `kind: module` task in a run below the root (kn-dev spec p9/06 R20). Run-level.
pub const MODULE_TASK_AT_NODE: &str = "Flow.ModuleTaskAtNode";

/// The names no catcher and no retrier takes, `States.ALL` included: they end the run.
pub const RUN_LEVEL: [&str; 5] = [
    RUN_TIMEOUT,
    STEP_LIMIT_EXCEEDED,
    ABANDONED,
    ORG_CONTEXT_ENDED,
    MODULE_TASK_AT_NODE,
];

/// [`ORG_CONTEXT_ENDED`] for `reason`.
pub fn org_context_ended(reason: &str) -> FlowError {
    FlowError::new(ORG_CONTEXT_ENDED, format!("the run's org node context ended: {reason}"))
        .with_facts([("reason", Value::String(reason.to_owned()))])
}

/// The longest `cause`.
pub const MAX_CAUSE: usize = 1000;

/// The most `details` of one error.
pub const MAX_DETAILS: usize = 100;

/// An error a state raised: its name and a cause without record values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowError {
    /// What Retry and Catch match.
    pub name: String,
    /// What happened, at most [`MAX_CAUSE`] characters.
    pub cause: Option<String>,
    /// A record tool's refusal: one entry per error object of the record answer (kn-dev spec
    /// p3/06 C6), at most [`MAX_DETAILS`]; empty on every other error.
    pub details: Vec<Detail>,
    /// The earliest next attempt a retrier may make (kn-dev spec p3/06 D5: an exhausted
    /// admission budget's retry time). Not stored.
    pub retry_after: Option<Duration>,
    /// The outside party answered (kn-dev spec p6/10 C9: an `Api.ServerError`, not a timeout):
    /// a Retry's attempt carries a new idempotency key, so an API that stores answers by key
    /// does not replay this one. Not stored.
    pub definite: bool,
    /// The tree errors' `details` object (kn-dev spec p9/06 R4, R14, R18): `reason` and, for
    /// some, `node`. Served as `details` when there is no record tool entry. Boxed, so the error
    /// stays small (most errors carry none).
    pub facts: Option<Box<Map<String, Value>>>,
}

/// One error object of a record tool's refusal: where and what, never a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    /// The error object's `code`.
    pub code: String,
    /// The error object's `source.pointer`.
    pub pointer: Option<String>,
    /// The error object's `source.parameter`.
    pub parameter: Option<String>,
    /// The validation rule's name.
    pub rule: Option<String>,
}

impl Detail {
    fn to_json(&self) -> Value {
        let mut detail = Map::new();
        detail.insert("code".into(), json!(self.code));
        for (key, value) in [
            ("pointer", &self.pointer),
            ("parameter", &self.parameter),
            ("rule", &self.rule),
        ] {
            if let Some(value) = value {
                detail.insert(key.into(), json!(value));
            }
        }
        Value::Object(detail)
    }

    fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            code: text("code")?,
            pointer: text("pointer"),
            parameter: text("parameter"),
            rule: text("rule"),
        })
    }
}

impl FlowError {
    /// `name` with `cause`, cut to [`MAX_CAUSE`] characters.
    pub fn new(name: &str, cause: impl Into<String>) -> Self {
        let cause: String = cause.into();
        Self {
            name: name.to_owned(),
            cause: Some(cause.chars().take(MAX_CAUSE).collect()),
            details: Vec::new(),
            retry_after: None,
            definite: false,
            facts: None,
        }
    }

    /// Marks the error as a definite answer of the outside party (kn-dev spec p6/10 C9).
    #[must_use]
    pub fn definite(mut self) -> Self {
        self.definite = true;
        self
    }

    /// With `details`, at most [`MAX_DETAILS`] of them.
    #[must_use]
    pub fn with_details(mut self, details: Vec<Detail>) -> Self {
        self.details = details.into_iter().take(MAX_DETAILS).collect();
        self
    }

    /// With the `details` object's members `facts` (kn-dev spec p9/06).
    #[must_use]
    pub fn with_facts<'k>(mut self, facts: impl IntoIterator<Item = (&'k str, Value)>) -> Self {
        self.facts
            .get_or_insert_with(Box::default)
            .extend(facts.into_iter().map(|(k, v)| (k.to_owned(), v)));
        self
    }

    /// With the earliest next attempt `after` from now.
    #[must_use]
    pub fn retry_after(mut self, after: Duration) -> Self {
        self.retry_after = Some(after);
        self
    }

    /// `name` without a cause.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            cause: None,
            details: Vec::new(),
            retry_after: None,
            definite: false,
            facts: None,
        }
    }

    /// Whether no catcher may take it (C8).
    pub fn is_run_level(&self) -> bool {
        RUN_LEVEL.contains(&self.name.as_str())
    }

    /// `{name, cause, details}`, as a run, a step and a catcher's `resultPath` hold it.
    pub fn to_json(&self) -> Value {
        let mut error = Map::new();
        error.insert("name".into(), json!(self.name));
        if let Some(cause) = &self.cause {
            error.insert("cause".into(), json!(cause));
        }
        if !self.details.is_empty() {
            let details = self.details.iter().map(Detail::to_json).collect();
            error.insert("details".into(), Value::Array(details));
        } else if let Some(facts) = self.facts.as_deref().filter(|facts| !facts.is_empty()) {
            error.insert("details".into(), Value::Object(facts.clone()));
        }
        Value::Object(error)
    }

    /// An error of a child run as its parent's task sees it: `wrapper` (`Flow.Failed`,
    /// `States.BranchFailed`, `States.ItemFailed`) with the child's name and cause in `cause`.
    pub fn wrapped(&self, wrapper: &str) -> Self {
        let cause = match &self.cause {
            Some(cause) => format!("{}: {cause}", self.name),
            None => self.name.clone(),
        };
        Self::new(wrapper, cause)
    }

    /// The error a stored `{name, cause, details}` holds, `None` when it is not one.
    pub fn from_json(value: &Value) -> Option<Self> {
        let name = value.get("name")?.as_str()?;
        let details = value
            .get("details")
            .and_then(Value::as_array)
            .map(|details| details.iter().filter_map(Detail::from_json).collect())
            .unwrap_or_default();
        Some(Self {
            name: name.to_owned(),
            cause: value.get("cause").and_then(Value::as_str).map(str::to_owned),
            details,
            retry_after: None,
            definite: false,
            facts: value.get("details").and_then(Value::as_object).cloned().map(Box::new),
        })
    }
}

/// Whether `error_equals` (a retrier's or a catcher's) takes `name`: `States.ALL` takes every
/// name but the run-level ones, which nothing takes (C6, C8).
pub fn matches(error_equals: &Value, name: &str) -> bool {
    if RUN_LEVEL.contains(&name) {
        return false;
    }
    error_equals
        .as_array()
        .is_some_and(|names| names.iter().filter_map(Value::as_str).any(|n| n == ALL || n == name))
}

/// What a state does with an error it raised on attempt `attempt` (from 1).
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// Run the state again after `delay`.
    Retry {
        /// The backoff: `intervalSeconds × backoffRate^(n−1)`, at most `maxIntervalSeconds`.
        delay: Duration,
    },
    /// Go to `next`, the error at `result_path` (`None` discards it).
    Catch {
        /// The catcher's target.
        next: String,
        /// The catcher's `resultPath`, default `$.error`.
        result_path: Option<String>,
    },
    /// Nothing takes it: the machine fails.
    Raise,
}

/// The route of `error` through `retry` (the state's, else its tool's default) and `catch`
/// (spec p3/02 C15, C16): the first retrier whose `errorEquals` matches applies, and retries
/// while it has retries left; then the first matching catcher.
pub fn route(retry: Option<&Value>, catch: Option<&Value>, error: &FlowError, attempt: u32) -> Route {
    let retriers = retry.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    if let Some(retrier) = retriers.iter().find(|retrier| {
        retrier
            .get("errorEquals")
            .is_some_and(|names| matches(names, &error.name))
    }) {
        let max = retrier.get("maxRetries").and_then(Value::as_u64).unwrap_or(3);
        if u64::from(attempt) <= max {
            return Route::Retry {
                delay: backoff(retrier, attempt),
            };
        }
    }
    let catchers = catch.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    if let Some(catcher) = catchers.iter().find(|catcher| {
        catcher
            .get("errorEquals")
            .is_some_and(|names| matches(names, &error.name))
    }) {
        let next = catcher
            .get("next")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let result_path = match catcher.get("resultPath") {
            None => Some("$.error".to_owned()),
            Some(Value::Null) => None,
            Some(path) => path.as_str().map(str::to_owned),
        };
        return Route::Catch { next, result_path };
    }
    Route::Raise
}

/// The wait before retry `n` (after attempt `n` failed): `intervalSeconds` (default 1) ×
/// `backoffRate` (default 2) ^ (n − 1), at most `maxIntervalSeconds`, at most a day.
pub fn backoff(retrier: &Value, attempt: u32) -> Duration {
    let interval = retrier.get("intervalSeconds").and_then(Value::as_f64).unwrap_or(1.0);
    let rate = retrier.get("backoffRate").and_then(Value::as_f64).unwrap_or(2.0);
    let exponent = i32::try_from(attempt.saturating_sub(1)).unwrap_or(i32::MAX);
    let mut seconds = interval * rate.powi(exponent);
    if let Some(cap) = retrier.get("maxIntervalSeconds").and_then(Value::as_f64) {
        seconds = seconds.min(cap);
    }
    Duration::from_secs_f64(seconds.clamp(0.0, 86_400.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_all_skips_run_level_errors() {
        let all = json!([ALL]);
        for name in [TIMEOUT, TASK_FAILED, FLOW_FAILED, BRANCH_FAILED, "Acc.Boom"] {
            assert!(matches(&all, name), "{name}");
        }
        for name in RUN_LEVEL {
            assert!(!matches(&all, name), "{name}");
            assert!(
                !matches(&json!([name]), name),
                "{name} is not taken even by its own name"
            );
        }
        assert!(matches(&json!(["Acc.Boom"]), "Acc.Boom"));
        assert!(!matches(&json!(["Acc.Boom"]), "Acc.Other"));
    }

    #[test]
    fn the_first_matching_retrier_applies_then_the_first_catcher() {
        let retry = json!([
            {"errorEquals": ["Flow.Failed"], "maxRetries": 2, "intervalSeconds": 1, "backoffRate": 3},
            {"errorEquals": ["States.ALL"], "maxRetries": 9}
        ]);
        let catch = json!([{"errorEquals": ["States.ALL"], "next": "Done"}]);
        let error = FlowError::named(FLOW_FAILED);
        assert_eq!(
            route(Some(&retry), Some(&catch), &error, 1),
            Route::Retry {
                delay: Duration::from_secs(1)
            }
        );
        assert_eq!(
            route(Some(&retry), Some(&catch), &error, 2),
            Route::Retry {
                delay: Duration::from_secs(3)
            }
        );
        assert_eq!(
            route(Some(&retry), Some(&catch), &error, 3),
            Route::Catch {
                next: "Done".into(),
                result_path: Some("$.error".into())
            },
            "the first matching retrier is spent; the second is not consulted"
        );
        assert_eq!(route(None, None, &error, 1), Route::Raise);
        assert_eq!(
            route(None, Some(&catch), &FlowError::named(RUN_TIMEOUT), 1),
            Route::Raise
        );
    }

    #[test]
    fn backoff_is_capped() {
        let retrier = json!({"errorEquals": ["X"], "intervalSeconds": 2, "backoffRate": 2, "maxIntervalSeconds": 5});
        assert_eq!(backoff(&retrier, 1), Duration::from_secs(2));
        assert_eq!(backoff(&retrier, 2), Duration::from_secs(4));
        assert_eq!(backoff(&retrier, 3), Duration::from_secs(5));
    }

    #[test]
    fn a_wrapped_error_keeps_the_childs_name_in_its_cause() {
        let child = FlowError::new("Acc.Boom", "it failed on purpose");
        let wrapped = child.wrapped(FLOW_FAILED);
        assert_eq!(wrapped.name, FLOW_FAILED);
        assert_eq!(wrapped.cause.as_deref(), Some("Acc.Boom: it failed on purpose"));
        assert_eq!(
            FlowError::new("X", "y".repeat(2000)).cause.map(|c| c.len()),
            Some(MAX_CAUSE)
        );
    }
}
