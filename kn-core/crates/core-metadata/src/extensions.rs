//! Module bindings in the write pipeline (kn-dev spec p4/11 → Where calls run). **A security
//! path**: the stage calls here are where untrusted code's verdict joins a write.
//!
//! This crate knows no sandbox. It gives the pipeline three things:
//!
//! - [`WriteSession`]: what one request's writes share. One instant (C18: the guests' clock and
//!   stage 9's stamp are one value), one wall-clock budget and one call count for every call of
//!   the request, and the runtime's own per-request state.
//! - [`Extensions`]: the stages the runtime implements (kn-core `extensions`): before-save hooks
//!   (stage 6b), validators (the end of stage 8) and before-delete hooks. The pipeline calls them
//!   only for a user collection that has bindings, and never for a cascade's lookup clear.
//! - [`ModuleError`]: the four answers of → What the client sees, as data the router serves.
//!
//! [`runs_bindings`] is the one closed predicate that says which writers run bindings (C16).

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use core_model::Collection;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::actor::Actor;
use crate::error::{FieldError, WriteError};
use crate::history::{ChangeSource, ModuleChange};
use crate::pipeline::{Pipeline, Request};
use crate::store::{Record, Tx};

/// `422`: a hook's `reject`, or a validator's problems.
pub const MODULE_REJECTED: &str = "MODULE_REJECTED";
/// `409`: a hook's `conflict`.
pub const MODULE_CONFLICT: &str = "MODULE_CONFLICT";
/// `422`: the capability could not decide, the same way every time.
pub const MODULE_FAILED: &str = "MODULE_FAILED";
/// `503`: the capability could not run now.
pub const MODULE_UNAVAILABLE: &str = "MODULE_UNAVAILABLE";

/// The reason of a changed value the field's rules refuse, or a change the hook may not make.
pub const INVALID_CHANGE: &str = "invalid-change";

/// What one request's writes share (C18, → One budget per write). The record entry makes one per
/// request, before its transaction; a write with none gets its own.
pub struct WriteSession {
    /// Taken at the first read, so it is the instant of the write itself, never of the request
    /// that waited before it (kn-dev spec p10/17 R17): one instant for the guests' clocks and the
    /// stamp (spec p4/11 C18).
    now: std::sync::OnceLock<jiff::Timestamp>,
    dry_run: bool,
    started: Instant,
    calls: AtomicU64,
    state: Mutex<Option<Arc<dyn Any + Send + Sync>>>,
    /// What the next ledger entry's create stamps (kn-dev spec p10/04 R4, R10): set by a posting
    /// before each operation, the only way a ledger's system fields are written.
    ledger: Mutex<Option<crate::ledger_group::EntryStamp>>,
    /// The rollup parents of the entries of a posting group written so far (kn-dev spec p10/04
    /// R12): recomputed once, after the group's last entry.
    deferred: Mutex<crate::rollups::Parents>,
}

impl std::fmt::Debug for WriteSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteSession")
            .field("now", &self.now.get())
            .field("calls", &self.calls.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Default for WriteSession {
    fn default() -> Self {
        Self::new()
    }
}

impl WriteSession {
    /// A session whose instant is the clock's at its first read, to the microsecond PostgreSQL
    /// keeps.
    pub fn new() -> Self {
        let mut session = Self::at(jiff::Timestamp::UNIX_EPOCH);
        session.now = std::sync::OnceLock::new();
        session
    }

    /// A session at `now`.
    pub fn at(now: jiff::Timestamp) -> Self {
        Self {
            now: std::sync::OnceLock::from(now),
            dry_run: false,
            started: Instant::now(),
            calls: AtomicU64::new(0),
            state: Mutex::new(None),
            ledger: Mutex::new(None),
            deferred: Mutex::new(crate::rollups::Parents::new()),
        }
    }

    /// Configures the request-scoped preview flag before handing the session to the write pipeline.
    #[must_use]
    pub fn with_dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    /// Whether the request will roll back even when every write succeeds.
    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    /// Sets (or clears) the stamp the next ledger entry create takes (kn-dev spec p10/04 R10).
    pub fn stamp_ledger_entry(&self, stamp: Option<crate::ledger_group::EntryStamp>) {
        *self.ledger.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = stamp;
    }

    /// The stamp of the entry being created, if a posting set one.
    pub fn ledger_stamp(&self) -> Option<crate::ledger_group::EntryStamp> {
        self.ledger
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Holds `parents` for the end of the posting group (R12).
    pub fn defer_rollups(&self, parents: crate::rollups::Parents) {
        self.deferred
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(parents);
    }

    /// Takes the parents held for the posting group's one recompute.
    pub fn take_deferred_rollups(&self) -> crate::rollups::Parents {
        std::mem::take(&mut *self.deferred.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// The write's instant: what every guest's clock reads and what stage 9 stamps.
    pub fn now(&self) -> jiff::Timestamp {
        *self.now.get_or_init(|| {
            let now = jiff::Timestamp::now();
            jiff::Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now)
        })
    }

    /// The wall clock spent since the session began: what the write's budget is taken from.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Counts one call and returns the count, this one included.
    pub fn count_call(&self) -> u64 {
        self.calls.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The calls counted so far.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    /// The runtime's state of this request, made by `init` on first use.
    ///
    /// # Panics
    /// Never: a state of another type is replaced.
    pub fn state<T: Any + Send + Sync>(&self, init: impl FnOnce() -> T) -> Arc<T> {
        let mut slot = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = slot.as_ref().and_then(|state| state.clone().downcast::<T>().ok()) {
            return found;
        }
        let made = Arc::new(init());
        *slot = Some(made.clone());
        made
    }
}

/// The capability an answer names: `meta.module`, `meta.version`, `meta.capability`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleRef {
    /// The module's id.
    pub module: String,
    /// The installed version.
    pub version: String,
    /// The capability's `key`.
    pub capability: String,
}

impl ModuleRef {
    fn meta(&self) -> Map<String, Value> {
        Map::from_iter([
            ("module".to_owned(), json!(self.module)),
            ("version".to_owned(), json!(self.version)),
            ("capability".to_owned(), json!(self.capability)),
        ])
    }

    /// `422 MODULE_FAILED` with `reason`: a static detail, never the guest's text (R8).
    pub fn failed(&self, reason: &str) -> ModuleError {
        let mut meta = self.meta();
        meta.insert("reason".into(), json!(reason));
        ModuleError {
            status: 422,
            code: MODULE_FAILED,
            errors: vec![ModuleProblem {
                detail: format!("Module '{}' could not check this write", self.module),
                pointer: None,
                meta,
            }],
            retry_after: false,
        }
    }

    /// `422 MODULE_FAILED` `invalid-change` at `pointer`.
    pub fn invalid_change(&self, pointer: String) -> ModuleError {
        let mut error = self.failed(INVALID_CHANGE);
        if let Some(problem) = error.errors.first_mut() {
            problem.pointer = Some(pointer);
        }
        error
    }

    /// `503 MODULE_UNAVAILABLE` with `reason` and `Retry-After`.
    pub fn unavailable(&self, reason: &str) -> ModuleError {
        let mut meta = self.meta();
        meta.insert("reason".into(), json!(reason));
        ModuleError {
            status: 503,
            code: MODULE_UNAVAILABLE,
            errors: vec![ModuleProblem {
                detail: format!("Module '{}' is unavailable", self.module),
                pointer: None,
                meta,
            }],
            retry_after: true,
        }
    }

    fn problem(&self, problem: Refusal) -> ModuleProblem {
        let mut meta = self.meta();
        if let Some(code) = problem.code {
            meta.insert("moduleCode".into(), json!(code));
        }
        ModuleProblem {
            detail: problem.message,
            pointer: problem.pointer,
            meta,
        }
    }

    /// `422 MODULE_REJECTED`: one error per problem, in order; without one, the static refusal
    /// naming the module (R6). `pointer` is the pointer of a refusal that names none: `None` on a
    /// delete, which has no request document.
    pub fn rejected(&self, problems: Vec<Refusal>, pointer: Option<&str>) -> ModuleError {
        let errors = if problems.is_empty() {
            vec![ModuleProblem {
                detail: format!("Rejected by module '{}'", self.module),
                pointer: pointer.map(str::to_owned),
                meta: self.meta(),
            }]
        } else {
            problems.into_iter().map(|p| self.problem(p)).collect()
        };
        ModuleError {
            status: 422,
            code: MODULE_REJECTED,
            errors,
            retry_after: false,
        }
    }

    /// `409 MODULE_CONFLICT`: one error (R7).
    pub fn conflict(&self, problem: Refusal) -> ModuleError {
        ModuleError {
            status: 409,
            code: MODULE_CONFLICT,
            errors: vec![self.problem(problem)],
            retry_after: false,
        }
    }
}

/// One problem of a module's refusal, ready to answer: its pointer is already the caller's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// `source.pointer`; `None` for a delete's refusal.
    pub pointer: Option<String>,
    /// The module's own code (`meta.moduleCode`).
    pub code: Option<String>,
    /// The module's message.
    pub message: String,
}

/// One error object of a [`ModuleError`].
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleProblem {
    /// `detail`.
    pub detail: String,
    /// `source.pointer`, when the error has a source.
    pub pointer: Option<String>,
    /// `meta`, without `requestId`.
    pub meta: Map<String, Value>,
}

/// A module's answer that ends a write (→ What the client sees).
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleError {
    /// `422`, `409` or `503`.
    pub status: u16,
    /// The error code of every error object.
    pub code: &'static str,
    /// The error objects, in order.
    pub errors: Vec<ModuleProblem>,
    /// Whether the answer carries `Retry-After` (`api.retry-after-seconds`).
    pub retry_after: bool,
}

impl ModuleError {
    /// `meta.reason` of a `MODULE_FAILED` or `MODULE_UNAVAILABLE` answer.
    pub fn reason(&self) -> Option<&str> {
        self.errors.first()?.meta.get("reason")?.as_str()
    }
}

impl From<ModuleError> for WriteError {
    fn from(error: ModuleError) -> Self {
        WriteError::Module(Box::new(error))
    }
}

/// What the before-save hooks of one write did (stage 6b).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    /// The fields each install's hooks set, in the order the hooks ran (C19).
    pub changes: Vec<ModuleChange>,
    /// The hook that set each field last: who stage 7's error at that field is about (C2).
    pub set_by: BTreeMap<String, ModuleRef>,
}

impl Saved {
    /// Stage 7's answer for this write (C2). An error at a field a hook set last is the hook's:
    /// `422 MODULE_FAILED` `invalid-change` at that field (`_record` when `hides` it). When
    /// anything else fails too, those errors are the answer and `invalid-change` is not reported.
    pub fn judge(&self, error: WriteError, hides: &dyn Fn(&str) -> bool) -> WriteError {
        let WriteError::Validation(errors) = error else {
            return error;
        };
        if self.set_by.is_empty() {
            return WriteError::Validation(errors);
        }
        let hooked = |e: &FieldError| e.field.as_deref().and_then(|f| self.set_by.get_key_value(f));
        let callers: Vec<FieldError> = errors.iter().filter(|e| hooked(e).is_none()).cloned().collect();
        if !callers.is_empty() {
            return WriteError::Validation(callers);
        }
        match errors.iter().find_map(hooked) {
            Some((field, by)) => by.invalid_change(pointer(Some(field), hides)).into(),
            None => WriteError::Validation(errors),
        }
    }
}

/// `source.pointer` of a problem at `field`: `/data/attributes/<field>` when the caller may read
/// it, `/data/attributes/_record` otherwise or without a field.
pub fn pointer(field: Option<&str>, hides: &dyn Fn(&str) -> bool) -> String {
    match field {
        Some(field) if !hides(field) => format!("/data/attributes/{field}"),
        _ => "/data/attributes/_record".to_owned(),
    }
}

/// One stage call: what the runtime needs of the write besides its transaction and records.
#[derive(Clone, Copy)]
pub struct StageCall<'a> {
    /// The write's request: its actor, admissions and correlation id.
    pub request: &'a Request<'a>,
    /// The collection written, with its bindings.
    pub collection: &'a Collection,
    /// The request's session.
    pub session: &'a WriteSession,
    /// The write's change source (spec p2/30): what the guest reads as `change-source`.
    pub source: ChangeSource,
    /// The pipeline running the write.
    pub pipeline: &'a Pipeline,
}

impl std::fmt::Debug for StageCall<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StageCall")
            .field("collection", &self.collection.name())
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl StageCall<'_> {
    /// Whether the caller may not see `field`: its problems point at `_record`.
    pub fn hides(&self, field: &str) -> bool {
        self.request.hides(self.collection.name(), field)
    }
}

/// The stages a module-binding runtime implements. One per process, bound to every collection
/// ([`crate::hooks::HooksBuilder::extensions`]); the pipeline calls it only when the collection
/// has bindings.
pub trait Extensions: Send + Sync {
    /// Before the write's transaction (→ Before the transaction): the code of `bindings` is
    /// waited for, at most `wasm.compile-wait-ms`, holding no connection, and pinned in `session`
    /// so eviction cannot drop it mid-write. It never fails: code still missing answers
    /// `compiling` at its stage, where the hook's failure policy applies.
    fn prepare<'a>(
        &'a self,
        tenant: kn_db::TenantId,
        session: &'a WriteSession,
        bindings: &'a [core_model::ModuleBinding],
    ) -> BoxFuture<'a, ()>;

    /// Stage 6b: the before-save hooks of a create (`before` is `None`) or an update, over
    /// `body`, the fields the write sets. A `change` sets fields in `body`, coerced like a
    /// caller's. A `reject`, a `conflict` or a failure is the error.
    fn before_save<'a>(
        &'a self,
        call: StageCall<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Saved, WriteError>>;

    /// The end of stage 8: every validator of the write, their problems answered together.
    fn validate<'a>(
        &'a self,
        call: StageCall<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>>;

    /// The before-delete hooks, over the stored record.
    fn before_delete<'a>(
        &'a self,
        call: StageCall<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>>;
}

/// Whether a write by `actor` with change source `source` runs bindings (C16): users, service
/// principals, platform admins and guests through the API, flows and bulk record jobs (kn-dev spec
/// p6/09 C3), and an approval's outcome for its acting user. Every other platform writer and the sources `SYSTEM`, `IMPORT` and
/// `APPLY` run none: imported history and configuration must load.
pub fn runs_bindings(actor: &Actor, source: ChangeSource) -> bool {
    let by_source = match source {
        ChangeSource::Api
        | ChangeSource::Workflow
        | ChangeSource::Approval
        | ChangeSource::Bulk
        | ChangeSource::Calculation
        | ChangeSource::Revalidation => true,
        ChangeSource::System | ChangeSource::Import | ChangeSource::Apply | ChangeSource::Erasure => false,
    };
    let by_actor = match actor {
        Actor::User { .. } | Actor::Guest { .. } | Actor::PlatformAdmin { .. } => true,
        Actor::Platform(writer) => writer.runs_bindings(),
    };
    by_source && by_actor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by() -> ModuleRef {
        ModuleRef {
            module: "stub".into(),
            version: "1.0.0".into(),
            capability: "guard".into(),
        }
    }

    #[test]
    fn one_session_one_instant_and_one_count() {
        let session = WriteSession::new();
        assert_eq!(session.now(), session.now());
        assert_eq!(session.now().subsec_nanosecond() % 1000, 0, "microseconds, as stored");
        assert_eq!(session.count_call(), 1);
        assert_eq!(session.count_call(), 2);
        let first = session.state(|| 7_u32);
        let again = session.state(|| 9_u32);
        assert_eq!((*first, *again), (7, 7));
    }

    #[test]
    fn an_error_at_a_hooks_field_is_invalid_change() {
        let saved = Saved {
            changes: Vec::new(),
            set_by: BTreeMap::from([("note".to_owned(), by())]),
        };
        let judged = saved.judge(
            WriteError::Validation(vec![FieldError::new("note", "maxLength", "too long")]),
            &|_| false,
        );
        let WriteError::Module(error) = judged else {
            panic!("{judged:?}");
        };
        assert_eq!(
            (error.status, error.code, error.reason()),
            (422, MODULE_FAILED, Some(INVALID_CHANGE))
        );
        assert_eq!(error.errors[0].pointer.as_deref(), Some("/data/attributes/note"));
        assert_eq!(error.errors[0].meta["capability"], "guard");
    }

    #[test]
    fn the_callers_errors_win_over_invalid_change() {
        let saved = Saved {
            changes: Vec::new(),
            set_by: BTreeMap::from([("note".to_owned(), by())]),
        };
        let judged = saved.judge(
            WriteError::Validation(vec![
                FieldError::new("note", "maxLength", "too long"),
                FieldError::new("name", "nullable", "required"),
            ]),
            &|_| false,
        );
        let WriteError::Validation(errors) = judged else {
            panic!("{judged:?}");
        };
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].field.as_deref(), Some("name"));
    }

    #[test]
    fn a_hidden_field_points_at_the_record() {
        assert_eq!(pointer(Some("note"), &|_| true), "/data/attributes/_record");
        assert_eq!(pointer(None, &|_| false), "/data/attributes/_record");
        assert_eq!(pointer(Some("note"), &|_| false), "/data/attributes/note");
    }

    #[test]
    fn a_rejection_without_a_problem_names_the_module() {
        let error = by().rejected(Vec::new(), Some("/data/attributes/_record"));
        assert_eq!(error.errors.len(), 1);
        assert_eq!(error.errors[0].detail, "Rejected by module 'stub'");
        let deleted = by().rejected(Vec::new(), None);
        assert_eq!(deleted.errors[0].pointer, None);
    }
}
