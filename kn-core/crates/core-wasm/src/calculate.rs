//! One calculator call (kn-dev spec p10/06 R3, R18): a fresh store and instance under fuel, a
//! memory cap and a deadline, as [`crate::call`]. The guest gets one JSON text and answers one;
//! it has no record read, and its clocks and random source are refused at check.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wasmtime::component::{ComponentType, Lift};

use crate::call::{classify, store};
use crate::compile::Calculator;
use crate::engine::Sandbox;
use crate::limits::{Limits, Share};
use crate::shares::Permit;
use crate::state::{Logs, NoReads, SharedLogs, with_logs};
use crate::types::{Failure, LogLine, valid_code};

/// One calculator call's input.
pub struct CalculatorCall {
    /// The input document as JSON text.
    pub input: String,
    /// The call's effective limits (the deadline is `calc.subject-timeout-ms`).
    pub limits: Limits,
    /// The tenant's share of the process.
    pub share: Share,
}

/// A calculator's verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalculationVerdict {
    /// The result document as JSON text.
    Ok(String),
    /// The subject is declined: a definite refusal, never retried.
    Refused {
        /// `^[A-Z][A-Z0-9_]{0,62}$`.
        code: String,
        /// 1 to 1000 characters.
        cause: String,
    },
}

/// What one calculator call did.
#[derive(Clone, Debug, PartialEq)]
pub struct CalculatorReport {
    /// The verdict, or why there is none.
    pub outcome: Result<CalculationVerdict, Failure>,
    /// Fuel burned.
    pub fuel_used: u64,
    /// The most linear memory the call held.
    pub memory_peak: usize,
    /// How long the call ran, its wait for a slot included.
    pub duration: Duration,
    /// The guest's log lines that were kept.
    pub logs: Vec<LogLine>,
    /// A short name of the trap, for the operator's log.
    pub trap: Option<&'static str>,
}

#[derive(ComponentType, Lift)]
#[component(record)]
struct RawRefusal {
    code: String,
    cause: String,
}

#[derive(ComponentType, Lift)]
#[component(variant)]
enum RawVerdict {
    #[component(name = "ok")]
    Ok(String),
    #[component(name = "refused")]
    Refused(RawRefusal),
}

fn verdict(raw: RawVerdict, output_bytes: usize) -> Result<CalculationVerdict, Failure> {
    match raw {
        RawVerdict::Ok(json) if json.len() > output_bytes => Err(Failure::OutputTooLarge),
        RawVerdict::Ok(json) => Ok(CalculationVerdict::Ok(json)),
        RawVerdict::Refused(refusal) => {
            let cause_chars = refusal.cause.chars().count();
            if valid_code(&refusal.code) && (1..=crate::caps::MESSAGE_CHARS).contains(&cause_chars) {
                Ok(CalculationVerdict::Refused {
                    code: refusal.code,
                    cause: refusal.cause,
                })
            } else {
                Err(Failure::InvalidVerdict)
            }
        }
    }
}

struct Ran {
    outcome: Result<CalculationVerdict, Failure>,
    trap: Option<&'static str>,
    fuel_used: u64,
    memory_peak: usize,
}

async fn execute(
    sandbox: Arc<Sandbox>,
    code: Arc<Calculator>,
    call: CalculatorCall,
    permit: Permit,
    logs: SharedLogs,
) -> Ran {
    let CalculatorCall { input, limits, .. } = call;
    // The wall clock reads 0 and the guest cannot import it: a calculator has no time.
    let mut store = store(&sandbox, limits, Duration::ZERO, Box::new(NoReads), &permit, logs);
    let result: wasmtime::Result<Result<CalculationVerdict, Failure>> = async {
        store.set_fuel(limits.fuel)?;
        let instance = code.pre.instantiate_async(&mut store).await?;
        let func = instance.get_typed_func::<(String,), (RawVerdict,)>(&mut store, &code.calculate)?;
        let (raw,) = func.call_async(&mut store, (input,)).await?;
        Ok(verdict(raw, limits.output_bytes))
    }
    .await;
    let left = store.get_fuel().unwrap_or(0);
    let state = store.data();
    let burned = limits.fuel.saturating_sub(left).saturating_add(state.debt);
    let memory_peak = state.memory_peak;
    let mut ran = Ran {
        outcome: Err(Failure::Trap),
        trap: None,
        fuel_used: burned.min(limits.fuel),
        memory_peak,
    };
    match result {
        Ok(Ok(_)) if burned > limits.fuel => ran.outcome = Err(Failure::Fuel),
        Ok(outcome) => ran.outcome = outcome,
        Err(error) => {
            let (failure, trap) = classify(&error, state);
            ran.outcome = Err(failure);
            ran.trap = trap;
        }
    }
    drop(store);
    drop(permit);
    ran
}

impl Sandbox {
    /// Runs one calculator call. It never fails: a call that gives no verdict reports why.
    pub async fn calculate(self: &Arc<Self>, code: &Arc<Calculator>, call: CalculatorCall) -> CalculatorReport {
        let started = Instant::now();
        let mut report = CalculatorReport {
            outcome: Err(Failure::InputTooLarge),
            fuel_used: 0,
            memory_peak: 0,
            duration: Duration::ZERO,
            logs: Vec::new(),
            trap: None,
        };
        if call.input.len() > call.limits.input_bytes {
            return report;
        }
        let fuel = call.limits.fuel;
        let share = call.share;
        let mut permit = match self.shares.acquire(&share, fuel).await {
            Ok(permit) => permit,
            Err(_) => {
                report.outcome = Err(Failure::Busy);
                report.duration = started.elapsed();
                return report;
            }
        };
        permit.keep_fuel();
        let logs: SharedLogs = Arc::new(Mutex::new(Logs::new(&call.limits)));
        let task = self.guests().spawn(execute(
            Arc::clone(self),
            Arc::clone(code),
            call,
            permit,
            SharedLogs::clone(&logs),
        ));
        let used = match task.await {
            Ok(ran) => {
                report.outcome = ran.outcome;
                report.trap = ran.trap;
                report.fuel_used = ran.fuel_used;
                report.memory_peak = ran.memory_peak;
                ran.fuel_used
            }
            Err(_) => {
                report.outcome = Err(Failure::Trap);
                report.trap = Some("host-panic");
                report.fuel_used = fuel;
                fuel
            }
        };
        self.shares.refund(&share, fuel.saturating_sub(used));
        (report.logs, _) = with_logs(&logs, Logs::finish);
        report.duration = started.elapsed();
        report
    }
}
