//! The world's values on the host side (kn-protocol `wit/kn-extension/types.wit`), and what a
//! call reports.

use std::time::Duration;

use wasmtime::component::{ComponentType, Lift, Lower};

use crate::caps;

/// `types.operation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(enum)]
#[repr(u8)]
pub enum Operation {
    /// A create.
    #[component(name = "create")]
    Create,
    /// An update.
    #[component(name = "update")]
    Update,
    /// A delete.
    #[component(name = "delete")]
    Delete,
}

/// `types.caller-kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(enum)]
#[repr(u8)]
pub enum CallerKind {
    /// A user.
    #[component(name = "user")]
    User,
    /// A service principal.
    #[component(name = "service")]
    Service,
    /// A platform admin.
    #[component(name = "platform-admin")]
    PlatformAdmin,
    /// A guest.
    #[component(name = "guest")]
    Guest,
}

/// `types.caller`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct Caller {
    /// The caller's kind.
    pub kind: CallerKind,
    /// The user id; none for a guest.
    #[component(name = "user-id")]
    pub user_id: Option<String>,
}

/// `types.write`: one record write, as one capability sees it.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct Write {
    /// The capability's `key`.
    pub capability: String,
    /// The tenant's id.
    #[component(name = "tenant-id")]
    pub tenant_id: String,
    /// The collection's name.
    pub collection: String,
    /// The operation.
    pub operation: Operation,
    /// None on create.
    #[component(name = "record-id")]
    pub record_id: Option<String>,
    /// The stored record, a JSON text. None on create.
    pub before: Option<String>,
    /// The record as it will be stored, a JSON text. None on delete.
    pub after: Option<String>,
    /// The fields this write sets or changes, sorted.
    pub changed: Vec<String>,
    /// The caller.
    pub caller: Caller,
    /// `API`, `WORKFLOW` or `APPROVAL`.
    #[component(name = "change-source")]
    pub change_source: String,
    /// The caller's locale.
    pub locale: String,
    /// The write's instant, RFC 3339 UTC with microseconds.
    pub now: String,
    /// The install's resolved module settings, a JSON object.
    pub settings: String,
}

impl Write {
    /// The bytes the record lowers into the guest: what `wasm.write.max-input-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let option = |s: &Option<String>| s.as_ref().map_or(0, String::len);
        self.capability.len()
            + self.tenant_id.len()
            + self.collection.len()
            + option(&self.record_id)
            + option(&self.before)
            + option(&self.after)
            + self.changed.iter().map(String::len).sum::<usize>()
            + option(&self.caller.user_id)
            + self.change_source.len()
            + self.locale.len()
            + self.now.len()
            + self.settings.len()
    }
}

/// `types.problem`: one reason a capability refuses a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// A field of the collection; none for the record as a whole.
    pub field: Option<String>,
    /// The module's own code.
    pub code: Option<String>,
    /// The module's message, 1 to 1000 characters.
    pub message: String,
}

/// What a capability decided.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The write continues.
    Allow,
    /// The write continues with these fields set (before-save only).
    Change(serde_json::Map<String, serde_json::Value>),
    /// The write is refused: a hook's `reject`.
    Reject(Vec<Problem>),
    /// The write is a conflict.
    Conflict(Problem),
    /// A validator's problems; none allows the write.
    Problems(Vec<Problem>),
}

/// Why a call gave no verdict (spec p4/11 → What the client sees). The reasons that are the
/// bindings' own (`invalid-change`, `forbidden`, `compiling`, `unavailable`) are not the sandbox's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Failure {
    /// The call's fuel is spent: an endless loop ends here.
    Fuel,
    /// Past the call's memory cap, or a table past its cap.
    Memory,
    /// A stack overflow.
    Stack,
    /// Any other trap, a panic, or `wasi:cli/exit`.
    Trap,
    /// The verdict breaks a protocol constant.
    InvalidVerdict,
    /// The `write` record is over `wasm.write.max-input-bytes`: the call did not start.
    InputTooLarge,
    /// The verdict is over `wasm.write.max-output-bytes`.
    OutputTooLarge,
    /// Past `wasm.write.max-host-calls`.
    CallLimit,
    /// The wall-clock deadline passed.
    Deadline,
    /// No pool slot, tenant slot or tenant fuel in time; the process's or the tenant's guest
    /// memory is full.
    Busy,
}

impl Failure {
    /// `meta.reason`.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Fuel => "fuel",
            Self::Memory => "memory",
            Self::Stack => "stack",
            Self::Trap => "trap",
            Self::InvalidVerdict => "invalid-verdict",
            Self::InputTooLarge => "input-too-large",
            Self::OutputTooLarge => "output-too-large",
            Self::CallLimit => "call-limit",
            Self::Deadline => "deadline",
            Self::Busy => "busy",
        }
    }

    /// Whether a retry may pass: `503 MODULE_UNAVAILABLE`. Otherwise the failure repeats with
    /// the same input: `422 MODULE_FAILED`.
    #[must_use]
    pub fn transient(self) -> bool {
        matches!(self, Self::Deadline | Self::Busy)
    }
}

/// A `log` line's level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(enum)]
#[repr(u8)]
pub enum Level {
    /// `debug`.
    #[component(name = "debug")]
    Debug,
    /// `info`: also WASI stdout.
    #[component(name = "info")]
    Info,
    /// `warn`: also WASI stderr.
    #[component(name = "warn")]
    Warn,
    /// `error`.
    #[component(name = "error")]
    Error,
}

/// One guest log line. Its text is the guest's: escape it before it is logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// The guest's level.
    pub level: Level,
    /// The guest's text, cut to the bytes that were left.
    pub message: String,
}

/// `records.read-error`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(variant)]
pub enum ReadError {
    /// The capability's `reads` does not name the collection.
    #[component(name = "not-declared")]
    NotDeclared,
    /// The install's principal may not read the collection.
    #[component(name = "forbidden")]
    Forbidden,
    /// The call's read limits are spent.
    #[component(name = "limit-exceeded")]
    LimitExceeded,
    /// The filter does not parse.
    #[component(name = "invalid-filter")]
    InvalidFilter(String),
    /// The read could not run now.
    #[component(name = "unavailable")]
    Unavailable,
}

/// What one call did.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The verdict, or why there is none.
    pub outcome: Result<Verdict, Failure>,
    /// Fuel burned, host calls included.
    pub fuel_used: u64,
    /// The most linear memory the call held, in bytes.
    pub memory_peak: usize,
    /// How long the call ran, its wait for a slot included.
    pub duration: Duration,
    /// How long it waited for a slot.
    pub pool_wait: Duration,
    /// Host calls: `log`, `records`, every WASI call.
    pub host_calls: u64,
    /// `records` calls.
    pub reads: u32,
    /// The guest's log lines that were kept; a last `truncated` line says more were dropped.
    pub logs: Vec<LogLine>,
    /// Lines dropped by the caps.
    pub logs_dropped: u64,
    /// The trap's backtrace: function names from the guest's name section (the guest's text), at
    /// most 20 frames of at most 128 characters.
    pub backtrace: Vec<String>,
    /// A short name of the trap, for the operator's log. Never the guest's text.
    pub trap: Option<&'static str>,
}

pub(crate) fn valid_problem(problem: &Problem) -> bool {
    let chars = problem.message.chars().count();
    (1..=caps::MESSAGE_CHARS).contains(&chars) && problem.code.as_deref().is_none_or(valid_code)
}

/// `^[A-Z][A-Z0-9_]{0,62}$`.
pub(crate) fn valid_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes[0].is_ascii_uppercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}
