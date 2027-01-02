//! The flow tool `script.run` (kn-dev spec p8/42 R1-R19): the JavaScript typed in a flow step, run
//! once on the step's input, outside the step's transaction. It reads nothing and changes
//! nothing, so a step whose worker died runs again.
//!
//! With no free place the step is deferred and spends no attempt (R15). The script's `console`
//! lines go to the process's log, its errors only to the run (R17, R19).

use std::sync::Arc;
use std::time::{Duration, Instant};

use core_flow_runs::tools::{Tool, ToolAnswer, ToolCall};
use core_flows::errors::{self, FlowError};
use core_modules::wasm_settings;
use core_wasm::{Level, LogLine, ScriptCall, ScriptFailure, ScriptRefusal};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;
use uuid::Uuid;

use crate::extensions::telemetry::{self, LogRate};
use crate::scripts::{FlowScripts, refusal_text};

pub use core_flows::scripts::KEY;

/// It threw, or its default export is not a function.
pub const FAILED: &str = "Script.Failed";
/// What it returned has no JSON form, or never came.
pub const INVALID_RESULT: &str = "Script.InvalidResult";
/// It reached a limit; the cause names which.
pub const LIMIT_EXCEEDED: &str = "Script.LimitExceeded";
/// `wasm.script.enabled` is off.
pub const DISABLED: &str = "Script.Disabled";
/// The cause of [`DISABLED`].
pub const DISABLED_CAUSE: &str = "Scripts are switched off (wasm.script.enabled)";

/// The `script.run` tool.
#[derive(Debug)]
pub struct Run(Arc<FlowScripts>);

impl Run {
    /// The tool over the process's scripts.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(scripts: Arc<FlowScripts>) -> Arc<dyn Tool> {
        Arc::new(Self(scripts))
    }

    async fn run(&self, call: ToolCall<'_>) -> Result<ToolAnswer, FlowError> {
        let Some(source) = call.parameters.get("source").and_then(Value::as_str) else {
            return Err(FlowError::new(errors::PARAMETERS_INVALID, "source"));
        };
        let Some(input) = call.parameters.get("input") else {
            return Err(FlowError::new(errors::PARAMETERS_INVALID, "input"));
        };
        let view = match self.0.view(call.tenant.id()).await {
            Ok(view) => view,
            Err(error) => {
                tracing::warn!(error, "a script step waits: the tenant's settings could not be read");
                return Ok(ToolAnswer::Deferred(pause()));
            }
        };
        if !wasm_settings::scripts_enabled(&view) {
            return Err(FlowError::new(DISABLED, DISABLED_CAUSE));
        }
        let report = self
            .0
            .run(ScriptCall {
                source,
                input,
                tenant: call.tenant.id().as_uuid(),
                settings: wasm_settings::script(&view),
                left: Some(call.deadline.saturating_duration_since(tokio::time::Instant::now())),
            })
            .await
            .map_err(|error| {
                tracing::error!(error = %error, "a flow script could not run");
                FlowError::new(errors::TASK_FAILED, "the script could not run")
            })?;
        let dropped = emit_lines(
            self.0.log_rate(),
            Subject {
                tenant: call.tenant.id().as_uuid(),
                run: call.run_id,
                step: call.step_id,
            },
            &report.logs,
            wasm_settings::log_lines_per_minute(&view),
        );
        self.0.metrics().dropped(dropped);
        match report.outcome {
            Ok(value) => Ok(ToolAnswer::Output(value)),
            Err(ScriptFailure::Refused(ScriptRefusal::Busy)) => Ok(ToolAnswer::Deferred(pause())),
            Err(failure) => {
                let (name, cause) = named(&failure);
                Err(FlowError::new(name, cause))
            }
        }
    }
}

/// R15: 1 to 3 seconds, at random, so steps that found no place do not come back together.
fn pause() -> Duration {
    // The last bits of a v4 id are random.
    let spread = u64::from(Uuid::new_v4().as_fields().0) % 2001;
    Duration::from_millis(1000 + spread)
}

/// R16: a failure's name and cause. Both are for the run or the trial, never for the log.
pub(crate) fn named(failure: &ScriptFailure) -> (&'static str, String) {
    match failure {
        ScriptFailure::Refused(refusal) => match refusal_text(refusal) {
            Some(text) => (FAILED, text),
            None => (errors::TASK_FAILED, "the script could not run".to_owned()),
        },
        ScriptFailure::Thrown(thrown) => (FAILED, thrown.cause()),
        ScriptFailure::InvalidResult(why) => (INVALID_RESULT, why.chars().take(errors::MAX_CAUSE).collect()),
        ScriptFailure::Limit(limit) => (LIMIT_EXCEEDED, (*limit).to_owned()),
        ScriptFailure::Deadline => (errors::TIMEOUT, "the script ran past its time limit".to_owned()),
        ScriptFailure::Ended => (FAILED, "the script ended without an answer".to_owned()),
    }
}

/// Whose `console` lines these are.
#[derive(Clone, Copy, Debug)]
struct Subject {
    tenant: Uuid,
    run: Uuid,
    step: Uuid,
}

/// R19: writes `lines` to the target `kn::wasm::guest`, at `warn` at most, as a module's. Returns
/// how many the tenant's rate dropped.
fn emit_lines(rate: &LogRate, subject: Subject, lines: &[LogLine], per_minute: u64) -> u64 {
    let wanted = lines.len() as u64;
    if wanted == 0 {
        return 0;
    }
    let allowed = rate.take(subject.tenant, wanted, per_minute, Instant::now());
    macro_rules! line {
        ($level:ident, $line:expr) => {
            tracing::$level!(
                target: "kn::wasm::guest",
                tenant_id = %subject.tenant, flow_run_id = %subject.run, flow_run_step_id = %subject.step,
                guest_level = telemetry::level_name($line.level),
                "{}", telemetry::escaped(&$line.message, usize::MAX)
            )
        };
    }
    for line in lines.iter().take(usize::try_from(allowed).unwrap_or(usize::MAX)) {
        match line.level {
            Level::Debug => line!(debug, line),
            Level::Info => line!(info, line),
            Level::Warn | Level::Error => line!(warn, line),
        }
    }
    wanted - allowed
}

impl Tool for Run {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            match self.run(call).await? {
                ToolAnswer::Output(value) => Ok(value),
                ToolAnswer::Deferred(after) => {
                    Err(FlowError::new(errors::TASK_FAILED, "there was no place to run the script").retry_after(after))
                }
                ToolAnswer::Waiting { .. } => Err(FlowError::new(errors::TASK_FAILED, "a script never waits")),
            }
        }
        .boxed()
    }

    fn call_with_deferrals<'a>(
        &'a self,
        call: ToolCall<'a>,
        _deferrals: u32,
    ) -> BoxFuture<'a, Result<ToolAnswer, FlowError>> {
        self.run(call).boxed()
    }
}

#[cfg(test)]
mod tests;
