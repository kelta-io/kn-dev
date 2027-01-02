//! Flow scripts (kn-dev spec p8/42): the JavaScript of a flow's `script.run` step, on the engine
//! a module's bundles run on (`kn:extension/script`).
//!
//! - **A script computes.** It gets one JSON value and returns one. The engine takes `kn` out of
//!   its globals, and the host gives the call no reads ([`NoReads`]), so a script that found a way
//!   to the import would still read nothing.
//! - **Its own share** (R14). Scripts have `KN_SCRIPT_SLOTS` instances of the pool, their own
//!   threads and a fuel bucket per tenant, apart from the write hooks'; one tenant holds at most
//!   half the places. So a flow full of scripts never makes a user's save `busy`. Their memory is
//!   at most the places times one call's cap and is not counted in `KN_WASM_MEMORY_MIB`.
//! - **Compiling runs none of it.** [`Scripts`] keeps the bytecode in memory, keyed by the
//!   source's digest, the engine config's fingerprint and the JavaScript engine's digest: a new
//!   engine compiles again, and nothing is stored.
//! - **The limiter decides what was a memory limit**, not the engine's answer: a script can catch
//!   the out-of-memory error, or throw one of its own.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use uuid::Uuid;
use wasmtime::component::{ComponentType, Lift};

use crate::cache::{Cache, CacheLimits, Key, Miss};
use crate::call::{classify, store};
use crate::caps;
use crate::compile::{CompileError, Digest, sha256};
use crate::engine::Sandbox;
use crate::js::BundleLimits;
use crate::limits::{Limits, Share};
use crate::shares::{Clock, Permit, SystemClock};
use crate::state::{Denied, Logs, NoReads, SharedLogs, with_logs};
use crate::types::{Failure, LogLine};

/// The characters of an error's cause, its place included (R17).
const CAUSE_CHARS: usize = 1000;
/// The characters of an error's name.
const NAME_CHARS: usize = 100;

/// The settings a script's compile and run take, as the settings service resolved them for the
/// tenant. The defaults are the seeded ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptSettings {
    /// `wasm.script.fuel`.
    pub fuel: u64,
    /// `wasm.script.memory-mib`.
    pub memory_mib: u64,
    /// `wasm.script.deadline-ms`.
    pub deadline_ms: u64,
    /// `wasm.script.max-concurrent-per-tenant`.
    pub max_concurrent: u64,
    /// `wasm.script.fuel-per-second-per-tenant`.
    pub fuel_per_second: u64,
    /// How long a compile or a run waits for a place: `wasm.slot-wait-ms`.
    pub slot_wait_ms: u64,
    /// How long a caller waits for a compile: `wasm.compile-wait-ms`.
    pub compile_wait_ms: u64,
    /// `wasm.compile.fuel` and `wasm.compile.max-bytecode-bytes`.
    pub compile: BundleLimits,
    /// `wasm.cache.*`. The scripts' bytecode is a cache of its own under the same bounds.
    pub cache: CacheLimits,
    /// The input's and the output's size: `flows.run.max-state-bytes`.
    pub max_value_bytes: u64,
    /// `wasm.log.max-lines`.
    pub log_max_lines: u64,
    /// `wasm.log.max-bytes`.
    pub log_max_bytes: u64,
}

impl Default for ScriptSettings {
    fn default() -> Self {
        Self {
            fuel: 1_000_000_000,
            memory_mib: 64,
            deadline_ms: 5000,
            max_concurrent: 4,
            fuel_per_second: 4_000_000_000,
            slot_wait_ms: 100,
            compile_wait_ms: 10_000,
            compile: BundleLimits::default(),
            cache: CacheLimits::default(),
            max_value_bytes: 262_144,
            log_max_lines: 20,
            log_max_bytes: 8192,
        }
    }
}

impl ScriptSettings {
    /// One run's limits, each at most its hard cap. `left` is what is left of the caller's own
    /// timeout: the deadline never passes it.
    #[must_use]
    pub fn limits(&self, left: Option<Duration>) -> Limits {
        let deadline = Duration::from_millis(self.deadline_ms.clamp(1, caps::SCRIPT_DEADLINE_MS));
        let memory_mib = self.memory_mib.clamp(1, caps::SCRIPT_MEMORY_MIB);
        let value_bytes = usize::try_from(self.max_value_bytes.min(caps::INPUT_BYTES)).unwrap_or(usize::MAX);
        let capped = |value: u64, cap: u64| usize::try_from(value.min(cap)).unwrap_or(usize::MAX);
        Limits {
            fuel: self.fuel.clamp(caps::FUEL_MIN, caps::SCRIPT_FUEL),
            memory_bytes: capped(memory_mib << 20, caps::SLOT_MEMORY_BYTES as u64),
            deadline: left.map_or(deadline, |left| deadline.min(left)),
            host_calls: caps::HOST_CALLS,
            input_bytes: value_bytes,
            output_bytes: value_bytes,
            reads: 0,
            read_records: 1,
            log_lines: capped(self.log_max_lines, caps::LOG_LINES),
            log_bytes: capped(self.log_max_bytes, caps::LOG_BYTES),
        }
    }

    fn share(&self, tenant: Uuid) -> Share {
        Share {
            tenant,
            max_concurrent: self.max_concurrent,
            fuel_per_second: self.fuel_per_second,
            // The scripts' share has no memory budget: each call's cap bounds it.
            max_memory_mib: caps::MEMORY_MIB_PER_TENANT,
            slot_wait_ms: self.slot_wait_ms,
        }
    }
}

/// What a script threw. Its texts are the script's: they are for its author, and never for the
/// process's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thrown {
    /// The error's name, `Error` when it has none.
    pub name: String,
    /// Its message.
    pub message: String,
    /// The line and the column in the source, both from 1, when the engine knows them.
    pub at: Option<(u32, u32)>,
}

impl Thrown {
    /// `TypeError: cannot read property 'amount' of undefined (line 3, column 10)`, at most 1000
    /// characters: the message is cut, never the place. Control characters become spaces.
    #[must_use]
    pub fn cause(&self) -> String {
        let clean = |text: &str, chars: usize| -> String {
            text.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(chars)
                .collect()
        };
        let name = clean(&self.name, NAME_CHARS);
        let place = self
            .at
            .map_or_else(String::new, |(line, column)| format!(" (line {line}, column {column})"));
        if self.message.is_empty() {
            return format!("{name}{place}");
        }
        let taken = name.chars().count() + 2 + place.chars().count();
        let message = clean(&self.message, CAUSE_CHARS.saturating_sub(taken));
        format!("{name}: {message}{place}")
    }
}

/// Why a source is no script, or could not be checked now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptRefusal {
    /// A syntax error, or an `import`.
    Syntax(Thrown),
    /// The module has no default export.
    NoDefaultExport,
    /// It does not compile within `wasm.compile.fuel`, `wasm.compile.max-bytecode-bytes`, the
    /// stack or a place's memory.
    TooComplex,
    /// No place, no fuel or no engine in time: another try may pass.
    Busy,
    /// The engine itself failed. The text is for the operator's log.
    Engine(String),
}

/// Why a run gave no value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptFailure {
    /// The source is no script, or there was no place to run it.
    Refused(ScriptRefusal),
    /// It threw, or its default export is not a function.
    Thrown(Thrown),
    /// What it returned has no JSON form, or never came; the text says why.
    InvalidResult(String),
    /// It reached a limit: `fuel`, `memory`, `stack`, `input` or `output`.
    Limit(&'static str),
    /// Its deadline passed.
    Deadline,
    /// It ended in a way the engine has no answer for.
    Ended,
}

/// One run.
#[derive(Clone, Debug)]
pub struct ScriptCall<'a> {
    /// The module's text.
    pub source: &'a str,
    /// The function's argument.
    pub input: &'a Value,
    /// Whose share and fuel it takes.
    pub tenant: Uuid,
    /// The tenant's settings.
    pub settings: ScriptSettings,
    /// What is left of the caller's own timeout.
    pub left: Option<Duration>,
}

/// What one run did.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptReport {
    /// The value, or why there is none.
    pub outcome: Result<Value, ScriptFailure>,
    /// Fuel burned.
    pub fuel_used: u64,
    /// The most linear memory the call held.
    pub memory_peak: usize,
    /// How long it took, its compile and its wait for a place included.
    pub duration: Duration,
    /// The script's `console` lines that were kept.
    pub logs: Vec<LogLine>,
    /// How many were not, or only in part.
    pub logs_dropped: u64,
    /// A short name of the trap, for the operator's log.
    pub trap: Option<&'static str>,
}

/// A script's bytecode.
pub struct Script {
    bytecode: Arc<Vec<u8>>,
}

#[derive(ComponentType, Lift)]
#[component(record)]
struct RawPlace {
    line: u32,
    column: u32,
}

#[derive(ComponentType, Lift)]
#[component(record)]
struct RawThrown {
    name: String,
    message: String,
    at: Option<RawPlace>,
}

impl From<RawThrown> for Thrown {
    fn from(raw: RawThrown) -> Self {
        Self {
            name: raw.name,
            message: raw.message,
            at: raw.at.map(|at| (at.line, at.column)),
        }
    }
}

#[derive(ComponentType, Lift)]
#[component(variant)]
enum RawScriptError {
    #[component(name = "syntax")]
    Syntax(RawThrown),
    #[component(name = "no-default-export")]
    NoDefaultExport,
    #[component(name = "exception")]
    Exception(RawThrown),
    #[component(name = "invalid-result")]
    InvalidResult(String),
}

/// What an engine call gave, before it is read as a compile's or a run's answer.
struct Ran<T> {
    result: Result<Result<T, RawScriptError>, (Failure, Option<&'static str>)>,
    fuel_used: u64,
    memory_peak: usize,
}

/// One call of the engine's `script` interface under `limits`, on the scripts' runtime.
async fn engine_call<T>(
    sandbox: Arc<Sandbox>,
    limits: Limits,
    permit: Permit,
    logs: SharedLogs,
    call: impl AsyncFnOnce(&mut wasmtime::Store<crate::state::State>) -> wasmtime::Result<Result<T, RawScriptError>>,
) -> Ran<T> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut store = store(&sandbox, limits, now, Box::new(NoReads), &permit, logs);
    let result = match store.set_fuel(limits.fuel) {
        Ok(()) => call(&mut store).await,
        Err(error) => Err(error),
    };
    let left = store.get_fuel().unwrap_or(0);
    let state = store.data();
    let burned = limits.fuel.saturating_sub(left).saturating_add(state.debt);
    let result = match result {
        // The limiter refused a growth: a memory limit, whatever the script made of it.
        _ if matches!(state.denied, Some(Denied::Cap | Denied::Budget)) => Err((Failure::Memory, None)),
        Ok(_) if burned > limits.fuel => Err((Failure::Fuel, None)),
        Ok(answer) => Ok(answer),
        Err(error) => Err(classify(&error, state)),
    };
    let ran = Ran {
        result,
        fuel_used: burned.min(limits.fuel),
        memory_peak: state.memory_peak,
    };
    // The place is free only once the store is gone.
    drop(store);
    drop(permit);
    ran
}

impl Sandbox {
    /// Compiles `source` on the engine, in a sandboxed call charged to `tenant`'s script share.
    /// None of it runs.
    async fn compile_script(
        self: &Arc<Self>,
        source: String,
        tenant: Uuid,
        settings: ScriptSettings,
    ) -> Result<Script, ScriptRefusal> {
        let engine = self.js_engine().await.map_err(|error| match error {
            CompileError::Engine(why) => ScriptRefusal::Engine(why),
            other => ScriptRefusal::Engine(other.to_string()),
        })?;
        let fuel = settings.compile.fuel.clamp(caps::FUEL_MIN, caps::COMPILE_FUEL);
        let limits = Limits {
            fuel,
            memory_bytes: caps::SLOT_MEMORY_BYTES,
            log_lines: 0,
            log_bytes: 0,
            deadline: Duration::from_millis(caps::DEADLINE_MS),
            ..settings.limits(None)
        };
        let share = settings.share(tenant);
        let mut permit = self
            .script_shares
            .acquire(&share, fuel)
            .await
            .map_err(|_| ScriptRefusal::Busy)?;
        permit.keep_fuel();
        let logs: SharedLogs = Arc::new(Mutex::new(Logs::new(&limits)));
        let ran = self
            .scripts()
            .spawn(engine_call(
                Arc::clone(self),
                limits,
                permit,
                logs,
                async move |store| {
                    let instance = engine.pre.instantiate_async(&mut *store).await?;
                    let compile = instance.get_typed_func::<(&str,), (Result<Vec<u8>, RawScriptError>,)>(
                        &mut *store,
                        &engine.script_compile,
                    )?;
                    let (compiled,) = compile.call_async(&mut *store, (source.as_str(),)).await?;
                    Ok(compiled)
                },
            ))
            .await;
        let Ok(ran) = ran else {
            self.script_shares.refund(&share, 0);
            return Err(ScriptRefusal::TooComplex);
        };
        self.script_shares.refund(&share, fuel.saturating_sub(ran.fuel_used));
        match ran.result {
            Ok(Ok(bytecode)) if bytecode.len() as u64 > settings.compile.bytecode_bytes.min(caps::BYTECODE_BYTES) => {
                Err(ScriptRefusal::TooComplex)
            }
            Ok(Ok(bytecode)) => Ok(Script {
                bytecode: Arc::new(bytecode),
            }),
            Ok(Err(RawScriptError::NoDefaultExport)) => Err(ScriptRefusal::NoDefaultExport),
            Ok(Err(RawScriptError::Syntax(thrown) | RawScriptError::Exception(thrown))) => {
                Err(ScriptRefusal::Syntax(thrown.into()))
            }
            Ok(Err(RawScriptError::InvalidResult(why))) => Err(ScriptRefusal::Engine(why)),
            Err(_) => Err(ScriptRefusal::TooComplex),
        }
    }

    /// Runs `script` once with the JSON text `input`.
    async fn run_script(
        self: &Arc<Self>,
        script: &Script,
        input: String,
        tenant: Uuid,
        settings: &ScriptSettings,
        limits: Limits,
    ) -> ScriptReport {
        let mut report = ScriptReport {
            outcome: Err(ScriptFailure::Refused(ScriptRefusal::Busy)),
            fuel_used: 0,
            memory_peak: 0,
            duration: Duration::ZERO,
            logs: Vec::new(),
            logs_dropped: 0,
            trap: None,
        };
        let engine = match self.js_engine().await {
            Ok(engine) => engine,
            Err(error) => {
                report.outcome = Err(ScriptFailure::Refused(ScriptRefusal::Engine(error.to_string())));
                return report;
            }
        };
        let share = settings.share(tenant);
        let Ok(mut permit) = self.script_shares.acquire(&share, limits.fuel).await else {
            return report;
        };
        permit.keep_fuel();
        let logs: SharedLogs = Arc::new(Mutex::new(Logs::new(&limits)));
        let bytecode = Arc::clone(&script.bytecode);
        let ran = self
            .scripts()
            .spawn(engine_call(
                Arc::clone(self),
                limits,
                permit,
                SharedLogs::clone(&logs),
                async move |store| {
                    let instance = engine.pre.instantiate_async(&mut *store).await?;
                    let run = instance.get_typed_func::<(&[u8], &str), (Result<String, RawScriptError>,)>(
                        &mut *store,
                        &engine.script_run,
                    )?;
                    let (answer,) = run
                        .call_async(&mut *store, (bytecode.as_slice(), input.as_str()))
                        .await?;
                    Ok(answer)
                },
            ))
            .await;
        match ran {
            Ok(ran) => {
                report.fuel_used = ran.fuel_used;
                report.memory_peak = ran.memory_peak;
                report.outcome = match ran.result {
                    Ok(Ok(json)) => value(&json, limits.output_bytes),
                    Ok(Err(RawScriptError::InvalidResult(why))) => Err(ScriptFailure::InvalidResult(why)),
                    Ok(Err(RawScriptError::Exception(thrown) | RawScriptError::Syntax(thrown))) => {
                        Err(ScriptFailure::Thrown(thrown.into()))
                    }
                    Ok(Err(RawScriptError::NoDefaultExport)) => Err(ScriptFailure::Ended),
                    Err((failure, trap)) => {
                        report.trap = trap;
                        Err(failed(failure))
                    }
                };
            }
            // A host panic: all of the call's fuel counts as used.
            Err(_) => {
                report.fuel_used = limits.fuel;
                report.trap = Some("host-panic");
                report.outcome = Err(ScriptFailure::Ended);
            }
        }
        self.script_shares
            .refund(&share, limits.fuel.saturating_sub(report.fuel_used));
        (report.logs, report.logs_dropped) = with_logs(&logs, Logs::finish);
        report
    }
}

/// A limit's name, as R16's `cause` has it. A host call is a `console` line, and each costs fuel.
fn failed(failure: Failure) -> ScriptFailure {
    match failure {
        Failure::Fuel | Failure::CallLimit => ScriptFailure::Limit("fuel"),
        Failure::Memory | Failure::Busy => ScriptFailure::Limit("memory"),
        Failure::Stack => ScriptFailure::Limit("stack"),
        Failure::InputTooLarge => ScriptFailure::Limit("input"),
        Failure::OutputTooLarge => ScriptFailure::Limit("output"),
        Failure::Deadline => ScriptFailure::Deadline,
        Failure::Trap | Failure::InvalidVerdict => ScriptFailure::Ended,
    }
}

/// The returned JSON text as a value a run's state can hold.
fn value(json: &str, output_bytes: usize) -> Result<Value, ScriptFailure> {
    if json.len() > output_bytes {
        return Err(ScriptFailure::Limit("output"));
    }
    // Postgres stores no U+0000, in a text or in a key.
    if json.contains("\\u0000") && serde_json::from_str(json).is_ok_and(|value| holds_nul(&value)) {
        return Err(ScriptFailure::InvalidResult(
            "the function returned a text with the character U+0000, which a flow cannot store".to_owned(),
        ));
    }
    serde_json::from_str(json).map_err(|_| {
        ScriptFailure::InvalidResult(
            "the function returned a value a flow cannot store: it is nested too deep, or a text is not valid Unicode"
                .to_owned(),
        )
    })
}

fn holds_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(holds_nul),
        Value::Object(members) => members
            .iter()
            .any(|(key, value)| key.contains('\0') || holds_nul(value)),
        _ => false,
    }
}

/// The scripts of one process: their bytecode, and the sandbox they run in.
pub struct Scripts {
    sandbox: Arc<Sandbox>,
    cache: Cache<Script, ScriptRefusal>,
    /// The JavaScript engine's digest: part of every key.
    engine: Digest,
}

impl std::fmt::Debug for Scripts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scripts").finish_non_exhaustive()
    }
}

impl Scripts {
    /// Scripts on `sandbox`, none compiled yet.
    #[must_use]
    pub fn new(sandbox: Arc<Sandbox>) -> Arc<Self> {
        Self::with(sandbox, sha256(crate::js::ENGINE), Arc::new(SystemClock::default()))
    }

    fn with(sandbox: Arc<Sandbox>, engine: Digest, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            sandbox,
            cache: Cache::uncounted(clock),
            engine,
        })
    }

    /// Compiles the JavaScript engine itself, once per process: the first script then waits for
    /// its own compile only.
    ///
    /// # Errors
    ///
    /// The engine's text, for the operator's log.
    pub async fn warm(&self) -> Result<(), String> {
        self.sandbox
            .js_engine()
            .await
            .map(drop)
            .map_err(|error| error.to_string())
    }

    fn key(&self, source: &str) -> Key {
        Key {
            code: sha256(source.as_bytes()),
            engine: *self.sandbox.fingerprint(),
            js_engine: Some(self.engine),
        }
    }

    async fn compiled(
        &self,
        source: &str,
        tenant: Uuid,
        settings: &ScriptSettings,
    ) -> Result<Arc<Script>, ScriptRefusal> {
        let (sandbox, text, settings) = (Arc::clone(&self.sandbox), source.to_owned(), *settings);
        let compiled = self
            .cache
            .get_or_compile(self.key(source), tenant, settings.cache, move || async move {
                let script = sandbox.compile_script(text, tenant, settings).await?;
                let bytes = script.bytecode.len().max(1) as u64;
                Ok((script, bytes))
            });
        let wait = Duration::from_millis(settings.compile_wait_ms.min(caps::COMPILE_WAIT_MS));
        // The compile goes on when its caller stops waiting.
        match tokio::time::timeout(wait, compiled).await {
            Ok(Ok(script)) => Ok(script),
            Ok(Err(Miss::Failed(refusal))) => Err(refusal),
            Ok(Err(Miss::Limited | Miss::Lost)) | Err(_) => Err(ScriptRefusal::Busy),
        }
    }

    /// Checks `source`: it compiles and has a default export. None of it runs.
    ///
    /// # Errors
    ///
    /// [`ScriptRefusal`].
    pub async fn check(&self, source: &str, tenant: Uuid, settings: &ScriptSettings) -> Result<(), ScriptRefusal> {
        self.compiled(source, tenant, settings).await.map(drop)
    }

    /// Runs a script once, compiling it first when it is not compiled. It never fails: a run that
    /// gives no value reports why.
    pub async fn run(&self, call: ScriptCall<'_>) -> ScriptReport {
        let started = Instant::now();
        let ended = |failure| ScriptReport {
            outcome: Err(failure),
            fuel_used: 0,
            memory_peak: 0,
            duration: started.elapsed(),
            logs: Vec::new(),
            logs_dropped: 0,
            trap: None,
        };
        let input = call.input.to_string();
        if input.len() > call.settings.limits(None).input_bytes {
            return ended(ScriptFailure::Limit("input"));
        }
        let script = match self.compiled(call.source, call.tenant, &call.settings).await {
            Ok(script) => script,
            Err(refusal) => return ended(ScriptFailure::Refused(refusal)),
        };
        let left = call.left.map(|left| left.saturating_sub(started.elapsed()));
        if left.is_some_and(|left| left.is_zero()) {
            return ended(ScriptFailure::Deadline);
        }
        let limits = call.settings.limits(left);
        let mut report = self
            .sandbox
            .run_script(&script, input, call.tenant, &call.settings, limits)
            .await;
        report.duration = started.elapsed();
        report
    }
}

#[cfg(test)]
mod tests;
