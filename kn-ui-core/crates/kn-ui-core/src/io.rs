//! The core's side of every effect (kn-dev spec p2/46 R9, R12, R13): ids from a counter, the
//! pending table an answer is matched against, and the job queue that orders what happens after
//! an answer the way one turn of the web runtime does.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value};

use crate::json::object;

/// `ui.core.request-timeout-ms`'s default (R13): a read that is not a view source's.
pub(crate) const REQUEST_TIMEOUT_MS: u64 = 30_000;
/// An app view waits this long for its watch's ack.
pub(crate) const ACK_TIMEOUT_MS: u64 = 5_000;

/// What an answered request came back as, before any reading of it.
#[derive(Debug, Clone)]
pub(crate) enum Reply {
    /// An answer with its status (any status but `401`, which signs out first).
    Answer { status: u64, headers: Map<String, Value>, body: Option<Value> },
    /// No answer: the network, the guard timer, or the host's own cancel.
    Failed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Network,
    Timeout,
    Cancelled,
}

impl Reply {
    /// The body of a `2xx`, as a client's `get` reads it.
    pub(crate) fn ok_body(&self) -> Option<&Value> {
        match self {
            Self::Answer { status, body, .. } if (200..=299).contains(status) => Some(body.as_ref().unwrap_or(&Value::Null)),
            _ => None,
        }
    }

    /// The status of an answer that was not a `2xx`.
    pub(crate) fn error_status(&self) -> Option<u64> {
        match self {
            Self::Answer { status, .. } if !(200..=299).contains(status) => Some(*status),
            _ => None,
        }
    }
}

/// What resumes when a request answers.
#[derive(Debug, Clone)]
pub(crate) enum HttpCont {
    /// The view's render read.
    Render { session: u64, generation: u64 },
    /// A source read.
    Source { controller: u64, serial: u64 },
    /// A source's next page.
    LoadMore { controller: u64, serial: u64, module: Option<String> },
    /// An adapter's request in an action run.
    Adapter { controller: u64, run: u64, step: AdapterStep },
}

/// Where an adapter's run stands.
#[derive(Debug, Clone)]
pub(crate) enum AdapterStep {
    /// `module`: the `module-action-calls` POST answered.
    ModuleCall { module: String },
    /// `flow.launch`: the flow's read answered.
    FlowRead { flow: String, record: Option<Value>, input: Value },
    /// `flow.launch`: the run's POST answered.
    FlowRun,
}

#[derive(Debug, Clone)]
pub(crate) enum TimerCont {
    Ack { session: u64, generation: u64 },
    Guard { http: u64 },
}

#[derive(Debug, Clone)]
pub(crate) enum PendingKind {
    Http(HttpCont),
    Confirm { controller: u64, run: u64, record: Option<Value>, input: Value },
    Timer(TimerCont),
}

#[derive(Debug, Clone)]
pub(crate) struct Pending {
    pub(crate) session: u64,
    pub(crate) kind: PendingKind,
}

/// What an action step came to.
#[derive(Debug, Clone)]
pub(crate) enum StepOutcome {
    Done,
    Stop,
    Failed(Value),
}

/// Work queued behind the current step, in order: what the web runtime runs as microtasks.
#[derive(Debug, Clone)]
pub(crate) enum Job {
    Reconcile { controller: u64 },
    Resume { controller: u64, run: u64, outcome: StepOutcome },
    ReadFailed { controller: u64, serial: u64, module: Option<Value> },
    PageFailed { controller: u64, serial: u64 },
}

#[derive(Debug, Default)]
pub(crate) struct Io {
    pub(crate) effects: Vec<Value>,
    pub(crate) pending: BTreeMap<u64, Pending>,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) confirm_open: bool,
    next_effect: u64,
    next_uuid: u64,
    next_controller: u64,
}

pub(crate) fn effect_id(number: u64) -> String {
    format!("e{number}")
}

/// A request's parts.
pub(crate) struct Request {
    pub(crate) method: &'static str,
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) headers: Map<String, Value>,
    pub(crate) body: Option<Value>,
    pub(crate) timeout_ms: u64,
}

impl Request {
    pub(crate) fn get(path: impl Into<String>, query: Vec<(String, String)>, timeout_ms: u64) -> Self {
        Self { method: "GET", path: path.into(), query, headers: Map::new(), body: None, timeout_ms }
    }

    pub(crate) fn post(path: impl Into<String>, body: Value, timeout_ms: u64) -> Self {
        Self { method: "POST", path: path.into(), query: Vec::new(), headers: Map::new(), body: Some(body), timeout_ms }
    }
}

impl Io {
    fn next_effect(&mut self) -> u64 {
        self.next_effect += 1;
        self.next_effect
    }

    /// The counter-derived UUID used for subscriptions and idempotency keys (R19, R40).
    pub(crate) fn uuid(&mut self) -> String {
        self.next_uuid += 1;
        format!("00000000-0000-4000-8000-{:012x}", self.next_uuid)
    }

    pub(crate) fn controller_id(&mut self) -> u64 {
        self.next_controller += 1;
        self.next_controller
    }

    pub(crate) fn push(&mut self, effect: Value) {
        self.effects.push(effect);
    }

    /// One `http` effect and its guard `timer` (R13).
    pub(crate) fn http(&mut self, session: u64, request: Request, cont: HttpCont) -> u64 {
        let id = self.next_effect();
        let mut effect = object([
            ("kind", Value::from("http")),
            ("id", Value::from(effect_id(id))),
            ("method", Value::from(request.method)),
            ("path", Value::from(request.path)),
            (
                "query",
                Value::Array(
                    request.query.into_iter().map(|(name, value)| Value::Array(vec![name.into(), value.into()])).collect(),
                ),
            ),
            ("headers", Value::Object(request.headers)),
            ("timeoutMs", Value::from(request.timeout_ms)),
        ]);
        if let (Some(body), Some(map)) = (request.body, effect.as_object_mut()) {
            map.insert("body".to_owned(), body);
        }
        self.effects.push(effect);
        self.timer(session, request.timeout_ms, TimerCont::Guard { http: id });
        self.pending.insert(id, Pending { session, kind: PendingKind::Http(cont) });
        id
    }

    pub(crate) fn timer(&mut self, session: u64, after_ms: u64, cont: TimerCont) -> u64 {
        let id = self.next_effect();
        self.effects.push(object([
            ("kind", Value::from("timer")),
            ("id", Value::from(effect_id(id))),
            ("afterMs", Value::from(after_ms)),
        ]));
        self.pending.insert(id, Pending { session, kind: PendingKind::Timer(cont) });
        id
    }

    /// A `confirm` effect; `None` when one is already open (the adapter gets "no").
    pub(crate) fn confirm(&mut self, session: u64, prompt: Value, kind: PendingKind) -> Option<u64> {
        if self.confirm_open {
            return None;
        }
        self.confirm_open = true;
        let id = self.next_effect();
        self.effects.push(object([
            ("kind", Value::from("confirm")),
            ("id", Value::from(effect_id(id))),
            ("prompt", prompt),
        ]));
        self.pending.insert(id, Pending { session, kind });
        Some(id)
    }

    /// Withdraws a pending effect: a `cancel` for a request or a confirm, nothing for a timer.
    pub(crate) fn cancel(&mut self, id: u64) {
        let Some(pending) = self.pending.remove(&id) else { return };
        match pending.kind {
            PendingKind::Timer(_) => {}
            PendingKind::Confirm { .. } => {
                self.confirm_open = false;
                self.push_cancel(id);
            }
            PendingKind::Http(_) => self.push_cancel(id),
        }
    }

    pub(crate) fn push_cancel(&mut self, id: u64) {
        self.effects.push(object([("kind", Value::from("cancel")), ("id", Value::from(effect_id(id)))]));
    }
}
