//! The core's side of every effect (kn-dev spec p2/46 R9, R12, R13): ids from a counter, the
//! pending table an answer is matched against, and the job queue that orders what happens after
//! an answer the way one turn of the web runtime does.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Map, Value};

use crate::json::object;

/// `ui.core.request-timeout-ms`'s default (R13): a read that is not a view source's.
pub(crate) const REQUEST_TIMEOUT_MS: u64 = 30_000;
/// An app view waits this long for its watch's ack.
pub(crate) const ACK_TIMEOUT_MS: u64 = 5_000;
/// How long a safe-mode view stays drawn while its re-admission is uncertain (kn-dev spec p2/41
/// D10; kn-shell's `READMIT_BOUND_MS`).
pub(crate) const READMIT_BOUND_MS: u64 = 10_000;
/// The first wait before a re-admission that failed in passing reads again; each next one doubles.
pub(crate) const READMIT_BACKOFF_MS: u64 = 500;
/// An `upload`'s timeout: one file's `PUT` straight to the store, which takes longer than a read.
pub(crate) const UPLOAD_TIMEOUT_MS: u64 = 600_000;

/// What an answered request came back as, before any reading of it.
#[derive(Debug, Clone)]
pub(crate) enum Reply {
    /// An answer with its status (any status but `401`, which signs out first).
    Answer {
        status: u64,
        headers: Map<String, Value>,
        body: Option<Value>,
    },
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
            Self::Answer { status, body, .. } if (200..=299).contains(status) => {
                Some(body.as_ref().unwrap_or(&Value::Null))
            }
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
    /// The UI manifest's re-read after `manifest.changed` (R40): no session's.
    Manifest,
    /// The view's render read.
    Render { session: u64, generation: u64 },
    /// A `recordPage` target's definition read (`record_view.rs`): the collection the default
    /// record page is built from.
    RecordPage { session: u64, generation: u64 },
    /// A source read.
    Source { controller: u64, serial: u64 },
    /// A source's next page.
    LoadMore {
        controller: u64,
        serial: u64,
        module: Option<String>,
    },
    /// A block's own request (R25): its model reads the answer by node and step.
    Block {
        controller: u64,
        node: String,
        step: String,
    },
    /// A read of a catalog the record blocks share: a collection's definition, the field types.
    Catalog { controller: u64, key: String },
    /// An adapter's request in an action run.
    Adapter {
        controller: u64,
        run: u64,
        step: AdapterStep,
    },
}

/// Where an adapter's run stands.
#[derive(Debug, Clone)]
pub(crate) enum AdapterStep {
    /// `module`: the `module-action-calls` POST answered.
    ModuleCall { module: String },
    /// `flow.launch`: the flow's read answered.
    FlowRead {
        flow: String,
        record: Option<Value>,
        input: Value,
    },
    /// `flow.launch`: the run's POST answered.
    FlowRun,
}

#[derive(Debug, Clone)]
pub(crate) enum TimerCont {
    Ack {
        session: u64,
        generation: u64,
    },
    Guard {
        http: u64,
    },
    /// A safe-mode view's re-admission (R37): its recheck tick, its backoff or its bound; the
    /// session knows which by the timer's id.
    Readmit {
        session: u64,
    },
    /// A watch the server answered `view.unavailable`: the next watch, after the session's
    /// backoff (R40), in the generation that waits for it.
    Rewatch {
        session: u64,
        generation: u64,
    },
    /// A block's own delay (kn.tree's 800 ms before it stores its state).
    Block {
        controller: u64,
        node: String,
        step: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum PendingKind {
    Http(HttpCont),
    /// An `upload`, or a `files.save` of a module route's file: answered like a request, but its
    /// `401` is not a sign-out (the store's, or a module route's, which never signs out).
    Upload(HttpCont),
    /// A `files.pick` of a block.
    Pick {
        controller: u64,
        node: String,
        step: String,
    },
    /// A device port's effect of a block (`scanner.scan`, `location.locate`, kn-dev spec p2/45 R1,
    /// R2): answered `{value}`, which the block reads by node and step.
    Device {
        controller: u64,
        node: String,
        step: String,
    },
    Confirm {
        controller: u64,
        run: u64,
        record: Option<Value>,
        input: Value,
    },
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
    Reconcile {
        controller: u64,
    },
    Resume {
        controller: u64,
        run: u64,
        outcome: StepOutcome,
    },
    ReadFailed {
        controller: u64,
        serial: u64,
        module: Option<Value>,
    },
    PageFailed {
        controller: u64,
        serial: u64,
    },
}

#[derive(Debug, Default)]
pub(crate) struct Io {
    pub(crate) effects: Vec<Value>,
    pub(crate) pending: BTreeMap<u64, Pending>,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) confirm_open: bool,
    /// The read-only sessions (kn-dev spec p8/10 R14), by number: no write of theirs leaves.
    pub(crate) read_only: BTreeSet<u64>,
    /// Requests of a read-only session the guard refused, by effect id: answered locally by the
    /// settle loop, never emitted.
    pub(crate) refused: Vec<u64>,
    /// R40: the collections held on the host's socket, by how many blocks hold each.
    collections: BTreeMap<String, u32>,
    /// The reports that take a record of a collection, with when they were read (kn-dev spec
    /// p11/07 R7).
    pub(crate) kept_reports: BTreeMap<String, (jiff::Timestamp, Value)>,
    next_effect: u64,
    next_uuid: u64,
    /// The host's random seed (kn-dev spec p8/32 R17): with it, this core's UUIDs differ from
    /// every other's.
    seed: Option<u128>,
    next_controller: u64,
}

pub(crate) fn effect_id(number: u64) -> String {
    format!("e{number}")
}

impl Io {
    pub(crate) fn next_effect(&mut self) -> u64 {
        self.next_effect += 1;
        self.next_effect
    }

    /// Holds `collection` on the socket (R40): the first hold sends `subscribe`.
    pub(crate) fn hold_collection(&mut self, collection: &str) {
        let count = self.collections.entry(collection.to_owned()).or_insert(0);
        *count += 1;
        if *count == 1 {
            self.realtime_send("subscribe", collection);
        }
    }

    /// Releases a hold: the last one sends `unsubscribe`.
    pub(crate) fn release_collection(&mut self, collection: &str) {
        let Some(count) = self.collections.get_mut(collection) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.collections.remove(collection);
            self.realtime_send("unsubscribe", collection);
        }
    }

    fn realtime_send(&mut self, kind: &str, collection: &str) {
        self.effects.push(object([
            ("kind", Value::from("realtime.send")),
            (
                "frame",
                object([
                    ("type", Value::from(kind)),
                    ("collection", Value::from(collection)),
                ]),
            ),
        ]));
    }

    /// The counter-derived UUID used for subscriptions and idempotency keys (R19, R40).
    pub(crate) fn uuid(&mut self) -> String {
        self.next_uuid += 1;
        let Some(seed) = self.seed else {
            return format!("00000000-0000-4000-8000-{:012x}", self.next_uuid);
        };
        let hex = format!("{:032x}", seed ^ u128::from(self.next_uuid));
        format!(
            "{}-{}-4{}-8{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[13..16],
            &hex[17..20],
            &hex[20..32]
        )
    }

    /// Takes `context.seed` (32 hex digits); anything else leaves the counter's UUIDs.
    pub(crate) fn seed(&mut self, seed: Option<&str>) {
        self.seed = seed
            .filter(|seed| seed.len() == 32 && seed.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|seed| u128::from_str_radix(seed, 16).ok());
    }

    pub(crate) fn controller_id(&mut self) -> u64 {
        self.next_controller += 1;
        self.next_controller
    }

    pub(crate) fn push(&mut self, effect: Value) {
        self.effects.push(effect);
    }

    pub(crate) fn timer(&mut self, session: u64, after_ms: u64, cont: TimerCont) -> u64 {
        let id = self.next_effect();
        self.effects.push(object([
            ("kind", Value::from("timer")),
            ("id", Value::from(effect_id(id))),
            ("afterMs", Value::from(after_ms)),
        ]));
        self.pending.insert(
            id,
            Pending {
                session,
                kind: PendingKind::Timer(cont),
            },
        );
        id
    }

    /// A `confirm` effect; `None` when one is already open (the adapter gets "no").
    pub(crate) fn confirm(
        &mut self,
        session: u64,
        prompt: Value,
        kind: PendingKind,
    ) -> Option<u64> {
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

    /// A `files.pick` of one file (R9): `digest: "sha256"` asks the host for the file's SHA-256
    /// with its handle, so the bytes never enter the core.
    pub(crate) fn pick(&mut self, session: u64, accept: Option<&str>, kind: PendingKind) -> u64 {
        let id = self.next_effect();
        let mut effect = object([
            ("kind", Value::from("files.pick")),
            ("id", Value::from(effect_id(id))),
            ("multiple", Value::Bool(false)),
            ("digest", Value::from("sha256")),
        ]);
        if let (Some(accept), Some(map)) = (accept, effect.as_object_mut()) {
            map.insert("accept".to_owned(), Value::from(accept));
        }
        self.effects.push(effect);
        self.pending.insert(id, Pending { session, kind });
        id
    }

    /// A device port's effect (kn-dev spec p2/45 R1–R3): `kind` with its own members, offered only
    /// when the host context lists its capability (the caller checks). The host enforces its
    /// `timeoutMs` and answers `{value}`.
    pub(crate) fn device(
        &mut self,
        session: u64,
        kind: &str,
        fields: Value,
        pending: PendingKind,
    ) -> u64 {
        let id = self.next_effect();
        let mut effect = object([
            ("kind", Value::from(kind)),
            ("id", Value::from(effect_id(id))),
        ]);
        if let (Value::Object(fields), Some(map)) = (fields, effect.as_object_mut()) {
            map.extend(fields);
        }
        self.effects.push(effect);
        self.pending.insert(
            id,
            Pending {
                session,
                kind: pending,
            },
        );
        id
    }

    /// An `ink.render` (p2/45 R3) of `request` (`strokes` or `text`, `width`, `height`, `scale`,
    /// `background`), answered like a pick.
    pub(crate) fn ink(
        &mut self,
        session: u64,
        request: Map<String, Value>,
        kind: PendingKind,
    ) -> u64 {
        let id = self.next_effect();
        let mut effect = Map::from_iter([
            ("kind".to_owned(), Value::from("ink.render")),
            ("id".to_owned(), Value::from(effect_id(id))),
        ]);
        effect.extend(request);
        self.effects.push(Value::Object(effect));
        self.pending.insert(id, Pending { session, kind });
        id
    }

    /// Withdraws a pending effect: a `cancel` for a request or a confirm, nothing for a timer.
    pub(crate) fn cancel(&mut self, id: u64) {
        let Some(pending) = self.pending.remove(&id) else {
            return;
        };
        match pending.kind {
            PendingKind::Timer(_) => {}
            PendingKind::Confirm { .. } => {
                self.confirm_open = false;
                self.push_cancel(id);
            }
            PendingKind::Http(_)
            | PendingKind::Upload(_)
            | PendingKind::Pick { .. }
            | PendingKind::Device { .. } => {
                self.push_cancel(id);
            }
        }
    }

    pub(crate) fn push_cancel(&mut self, id: u64) {
        self.effects.push(object([
            ("kind", Value::from("cancel")),
            ("id", Value::from(effect_id(id))),
        ]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_differ_between_seeds() {
        let mut first = Io::default();
        first.seed(Some("0123456789abcdef0123456789abcdef"));
        let mut second = Io::default();
        second.seed(Some("fedcba9876543210fedcba9876543210"));
        let (a, b) = (first.uuid(), second.uuid());
        assert_ne!(a, b);
        assert_ne!(a, first.uuid(), "each call is a new key");
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'4');
        assert_eq!(a.as_bytes()[19], b'8');

        let mut none = Io::default();
        none.seed(Some("not hex"));
        assert_eq!(none.uuid(), Io::default().uuid());
    }
}
