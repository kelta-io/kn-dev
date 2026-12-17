//! One call (spec p4/11 → One call): a fresh `Store` and a fresh instance from the pool, under
//! fuel, a memory cap and an epoch deadline, on the guest runtime. Nothing survives it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wasmtime::component::{ComponentType, Lift, ResourceTable};
use wasmtime::{CallHook, Store, Trap, UpdateDeadline, WasmBacktrace};
use wasmtime_wasi::WasiCtx;

use crate::caps;
use crate::compile::Compiled;
use crate::engine::Sandbox;
use crate::limits::{Limits, Share};
use crate::linker::{Ended, LogStream};
use crate::shares::Permit;
use crate::state::{Denied, Host, Logs, SharedLogs, State, with_logs};
use crate::types::{Failure, Problem, Report, Verdict, Write, valid_problem};

/// Which export a call runs: the capability's kind and the write's event pick it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Entry {
    /// `hooks.before-save`: a hook on create or update.
    BeforeSave,
    /// `hooks.before-delete`: a hook on delete.
    BeforeDelete,
    /// `validators.validate`.
    Validate,
}

impl Entry {
    /// The metric label `kind`.
    #[must_use]
    pub fn kind(self) -> &'static str {
        match self {
            Self::BeforeSave => "before-save",
            Self::BeforeDelete => "before-delete",
            Self::Validate => "validate",
        }
    }
}

/// One call's input.
pub struct Call {
    /// The export to run.
    pub entry: Entry,
    /// The write.
    pub write: Write,
    /// Whether the enclosing atomic write will roll back on success.
    pub dry_run: bool,
    /// The write's instant, since the Unix epoch: what the guest's clocks read.
    pub now: Duration,
    /// The call's effective limits.
    pub limits: Limits,
    /// The tenant's share of the process.
    pub share: Share,
    /// The record reads the call may make.
    pub host: Box<dyn Host>,
}

// The verdict is lifted whole when the export returns: the guest frees it right after
// (post-return), so nothing of it may be read from guest memory later. The memory cap bounds what
// a guest can make the host copy here.
#[derive(ComponentType, Lift)]
#[component(record)]
pub(crate) struct RawProblem {
    field: Option<String>,
    code: Option<String>,
    message: String,
}

#[derive(ComponentType, Lift)]
#[component(variant)]
pub(crate) enum RawSave {
    #[component(name = "allow")]
    Allow,
    #[component(name = "change")]
    Change(String),
    #[component(name = "reject")]
    Reject(Vec<RawProblem>),
    #[component(name = "conflict")]
    Conflict(RawProblem),
}

#[derive(ComponentType, Lift)]
#[component(variant)]
pub(crate) enum RawDelete {
    #[component(name = "allow")]
    Allow,
    #[component(name = "reject")]
    Reject(Vec<RawProblem>),
    #[component(name = "conflict")]
    Conflict(RawProblem),
}

fn raw_bytes(problem: &RawProblem) -> usize {
    problem.field.as_ref().map_or(0, String::len) + problem.code.as_ref().map_or(0, String::len) + problem.message.len()
}

pub(crate) fn one(problem: RawProblem, output_bytes: usize) -> Result<Problem, Failure> {
    many(vec![problem], output_bytes).map(|mut problems| problems.remove(0))
}

/// The problems of a verdict: their size against the output cap first, then the protocol
/// constants.
pub(crate) fn many(problems: Vec<RawProblem>, output_bytes: usize) -> Result<Vec<Problem>, Failure> {
    if problems.iter().map(raw_bytes).sum::<usize>() > output_bytes {
        return Err(Failure::OutputTooLarge);
    }
    if problems.len() > caps::PROBLEMS {
        return Err(Failure::InvalidVerdict);
    }
    problems
        .into_iter()
        .map(|raw| {
            let problem = Problem {
                field: raw.field,
                code: raw.code,
                message: raw.message,
            };
            if valid_problem(&problem) {
                Ok(problem)
            } else {
                Err(Failure::InvalidVerdict)
            }
        })
        .collect()
}

/// A `change`: its size against the output cap before it is parsed as JSON.
pub(crate) fn change(json: &str, output_bytes: usize) -> Result<Verdict, Failure> {
    if json.len() > output_bytes {
        return Err(Failure::OutputTooLarge);
    }
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(fields)) => Ok(Verdict::Change(fields)),
        _ => Err(Failure::InvalidVerdict),
    }
}

/// What ended a call that gave no verdict.
pub(crate) fn classify(error: &wasmtime::Error, state: &State) -> (Failure, Option<&'static str>) {
    if let Some(failure) = state.failure {
        return (failure, None);
    }
    let denied = |fallback| match state.denied {
        Some(Denied::Cap) => Failure::Memory,
        Some(Denied::Budget) => Failure::Busy,
        None => fallback,
    };
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => (Failure::Fuel, Some("out-of-fuel")),
        Some(Trap::StackOverflow) => (Failure::Stack, Some("stack-overflow")),
        Some(Trap::Interrupt) => (Failure::Deadline, Some("interrupt")),
        Some(Trap::UnreachableCodeReached) => (denied(Failure::Trap), Some("unreachable")),
        Some(Trap::MemoryOutOfBounds) => (denied(Failure::Trap), Some("memory-out-of-bounds")),
        Some(_) => (denied(Failure::Trap), Some("trap")),
        None if error.downcast_ref::<wasmtime_wasi::I32Exit>().is_some() => (Failure::Trap, Some("exit")),
        None if error.downcast_ref::<Ended>().is_some() => (Failure::Trap, Some("host")),
        // An instantiation the limiter or the pool refused, or any other engine error.
        None => (denied(Failure::Trap), Some("engine")),
    }
}

fn backtrace(error: &wasmtime::Error) -> Vec<String> {
    let Some(trace) = error.downcast_ref::<WasmBacktrace>() else {
        return Vec::new();
    };
    trace
        .frames()
        .iter()
        .take(caps::BACKTRACE.0)
        .map(|frame| {
            frame.func_name().map_or_else(
                || format!("<{}>", frame.func_index()),
                |name| name.chars().take(caps::BACKTRACE.1).collect(),
            )
        })
        .collect()
}

struct Ran {
    outcome: Result<Verdict, Failure>,
    trap: Option<&'static str>,
    backtrace: Vec<String>,
    fuel_used: u64,
    memory_peak: usize,
    host_calls: u64,
    reads: u32,
}

/// A fresh store for one call: its limiter, its epoch deadline and its host-call hook.
pub(crate) fn store(
    sandbox: &Sandbox,
    limits: Limits,
    now: Duration,
    host: Box<dyn Host>,
    permit: &Permit,
    logs: SharedLogs,
) -> Store<State> {
    let mut wasi = WasiCtx::builder();
    wasi.stdout(LogStream {
        logs: SharedLogs::clone(&logs),
        stream: 0,
    })
    .stderr(LogStream {
        logs: SharedLogs::clone(&logs),
        stream: 1,
    });
    let deadline_ticks = u64::try_from(limits.deadline.as_millis().div_ceil(u128::from(caps::EPOCH_TICK_MS)))
        .unwrap_or(u64::MAX)
        .max(1);
    let state = State {
        wasi: wasi.build(),
        table: ResourceTable::new(),
        host,
        limits,
        now,
        dry_run: false,
        logs,
        memory: permit.memory(),
        deadline_tick: sandbox.ticks.now().saturating_add(deadline_ticks),
        ticks: Arc::clone(&sandbox.ticks),
        host_calls: 0,
        debt: 0,
        reads: 0,
        read_bytes: 0,
        memory_peak: 0,
        denied: None,
        failure: None,
    };
    let mut store = Store::new(sandbox.engine(), state);
    store.limiter(|state| state);
    // The guest gives its worker back at every tick, and traps when its deadline passes.
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(|mut ctx| {
        let state = ctx.data_mut();
        // The tick came through the call hook as a host call: it is none.
        state.host_calls = state.host_calls.saturating_sub(1);
        state.debt = state.debt.saturating_sub(caps::HOST_CALL_FUEL);
        if state.past_deadline() {
            state.failure.get_or_insert(Failure::Deadline);
            return Err(wasmtime::Error::new(Ended));
        }
        state.ticks.yielded();
        Ok(UpdateDeadline::Yield(1))
    });
    // Every host call counts and costs, the WASI ones included. wasmtime reports an epoch tick
    // through the same hook, before the epoch callback runs: the callback takes the count and
    // the cost back, and the limits are checked when a call returns, so a tick is never a host
    // call and fuel stays deterministic.
    store.call_hook(|mut ctx, hook| match hook {
        CallHook::CallingHost => {
            let state = ctx.data_mut();
            state.host_calls += 1;
            state.debt = state.debt.saturating_add(caps::HOST_CALL_FUEL);
            Ok(())
        }
        CallHook::ReturningFromHost => {
            let fuel = wasmtime::AsContext::as_context(&ctx).get_fuel().unwrap_or(0);
            let state = ctx.data_mut();
            if state.host_calls > state.limits.host_calls {
                state.failure.get_or_insert(Failure::CallLimit);
                return Err(wasmtime::Error::new(Ended));
            }
            if fuel < state.debt {
                state.failure.get_or_insert(Failure::Fuel);
                return Err(wasmtime::Error::new(Ended));
            }
            Ok(())
        }
        _ => Ok(()),
    });
    store
}

async fn execute(sandbox: Arc<Sandbox>, code: Arc<Compiled>, call: Call, permit: Permit, logs: SharedLogs) -> Ran {
    let Call {
        entry,
        write,
        dry_run,
        now,
        limits,
        host,
        ..
    } = call;
    let mut store = store(&sandbox, limits, now, host, &permit, logs);
    store.data_mut().dry_run = dry_run;

    let result = match store.set_fuel(limits.fuel) {
        Ok(()) => run_entry(&mut store, &code, entry, write, limits.output_bytes).await,
        Err(error) => Err(error),
    };

    let left = store.get_fuel().unwrap_or(0);
    let state = store.data();
    let burned = limits.fuel.saturating_sub(left).saturating_add(state.debt);
    let mut ran = Ran {
        outcome: Ok(Verdict::Allow),
        trap: None,
        backtrace: Vec::new(),
        fuel_used: burned.min(limits.fuel),
        memory_peak: state.memory_peak,
        host_calls: state.host_calls,
        reads: state.reads,
    };
    match result {
        // A guest that answered, but only by spending host fuel it did not have.
        Ok(Ok(_)) if burned > limits.fuel => ran.outcome = Err(Failure::Fuel),
        Ok(outcome) => ran.outcome = outcome,
        Err(error) => {
            let (failure, trap) = classify(&error, state);
            ran.outcome = Err(failure);
            ran.trap = trap;
            ran.backtrace = backtrace(&error);
        }
    }
    // The slot is free only once the store, its instance and its fiber stack are gone.
    drop(store);
    drop(permit);
    ran
}

/// Instantiates, calls the export and reads the verdict. `Err` is an engine error or a trap; the
/// inner `Err` is a verdict the host refuses.
async fn run_entry(
    store: &mut Store<State>,
    code: &Compiled,
    entry: Entry,
    write: Write,
    output_bytes: usize,
) -> wasmtime::Result<Result<Verdict, Failure>> {
    let instance = code.pre.instantiate_async(&mut *store).await?;
    if let Some(bytecode) = &code.bytecode {
        return crate::js::run_bundle(store, &instance, code, bytecode, entry, write, output_bytes).await;
    }
    match entry {
        Entry::BeforeSave => {
            let func = instance.get_typed_func::<(Write,), (RawSave,)>(&mut *store, &code.before_save)?;
            let (verdict,) = func.call_async(&mut *store, (write,)).await?;
            Ok(match verdict {
                RawSave::Allow => Ok(Verdict::Allow),
                RawSave::Change(json) => change(&json, output_bytes),
                RawSave::Reject(problems) => many(problems, output_bytes).map(Verdict::Reject),
                RawSave::Conflict(problem) => one(problem, output_bytes).map(Verdict::Conflict),
            })
        }
        Entry::BeforeDelete => {
            let func = instance.get_typed_func::<(Write,), (RawDelete,)>(&mut *store, &code.before_delete)?;
            let (verdict,) = func.call_async(&mut *store, (write,)).await?;
            Ok(match verdict {
                RawDelete::Allow => Ok(Verdict::Allow),
                RawDelete::Reject(problems) => many(problems, output_bytes).map(Verdict::Reject),
                RawDelete::Conflict(problem) => one(problem, output_bytes).map(Verdict::Conflict),
            })
        }
        Entry::Validate => {
            let func = instance.get_typed_func::<(Write,), (Vec<RawProblem>,)>(&mut *store, &code.validate)?;
            let (problems,) = func.call_async(&mut *store, (write,)).await?;
            Ok(many(problems, output_bytes).map(Verdict::Problems))
        }
    }
}

impl Sandbox {
    /// Runs one call of `code`. It never fails: a call that gives no verdict reports why.
    pub async fn run(self: &Arc<Self>, code: &Arc<Compiled>, call: Call) -> Report {
        let started = Instant::now();
        let mut report = Report {
            outcome: Err(Failure::InputTooLarge),
            fuel_used: 0,
            memory_peak: 0,
            duration: Duration::ZERO,
            pool_wait: Duration::ZERO,
            host_calls: 0,
            reads: 0,
            logs: Vec::new(),
            logs_dropped: 0,
            backtrace: Vec::new(),
            trap: None,
        };
        // Over the input cap, the call does not start.
        if call.write.bytes() > call.limits.input_bytes {
            return report;
        }
        let fuel = call.limits.fuel;
        let mut permit = match self.shares.acquire(&call.share, fuel).await {
            Ok(permit) => permit,
            Err(_) => {
                report.outcome = Err(Failure::Busy);
                report.pool_wait = started.elapsed();
                report.duration = report.pool_wait;
                return report;
            }
        };
        report.pool_wait = started.elapsed();
        // The fuel's refund needs the permit after the call; the call owns it while it runs.
        let refund = RefundOnDrop {
            sandbox: Arc::clone(self),
            share: call.share,
            fuel,
            used: Arc::new(Mutex::new(None)),
        };
        let used = Arc::clone(&refund.used);
        let logs: SharedLogs = Arc::new(Mutex::new(Logs::new(&call.limits)));
        permit.keep_fuel();
        let task = self.guests().spawn(execute(
            Arc::clone(self),
            Arc::clone(code),
            call,
            permit,
            SharedLogs::clone(&logs),
        ));
        match task.await {
            Ok(ran) => {
                *used.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ran.fuel_used);
                report.outcome = ran.outcome;
                report.trap = ran.trap;
                report.backtrace = ran.backtrace;
                report.fuel_used = ran.fuel_used;
                report.memory_peak = ran.memory_peak;
                report.host_calls = ran.host_calls;
                report.reads = ran.reads;
            }
            // A host panic ends the call like a trap; all of its fuel counts as used.
            Err(_) => {
                report.outcome = Err(Failure::Trap);
                report.trap = Some("host-panic");
                report.fuel_used = fuel;
            }
        }
        drop(refund);
        (report.logs, report.logs_dropped) = with_logs(&logs, Logs::finish);
        report.duration = started.elapsed();
        report
    }
}

/// Returns a call's unused fuel to its tenant's bucket, whatever ends the call.
struct RefundOnDrop {
    sandbox: Arc<Sandbox>,
    share: Share,
    fuel: u64,
    used: Arc<Mutex<Option<u64>>>,
}

impl Drop for RefundOnDrop {
    fn drop(&mut self) {
        let used = self
            .used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unwrap_or(self.fuel);
        self.sandbox.shares.refund(&self.share, self.fuel.saturating_sub(used));
    }
}
