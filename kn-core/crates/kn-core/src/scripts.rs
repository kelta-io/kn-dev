//! The JavaScript of flow steps (kn-dev spec p8/42): the one place of this process that compiles
//! and runs a script, and the check every save of a flow makes (R20). The step is
//! [`crate::script_tool`], the trial [`crate::script_evaluations`]. What a script wrote or threw
//! is its author's: it is in a run or an answer, and never in an error of this process.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use core_metadata::flows::FLOWS;
use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::plan_checks::RowCheck;
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use core_modules::wasm_settings;
use core_wasm::{Bootstrap, Sandbox, ScriptCall, ScriptRefusal, ScriptReport, ScriptSettings, Scripts, caps};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantId;
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};

use crate::extensions::telemetry::{Metrics, SharedLogRate};

/// The validator's name on `flows`.
pub const NAME: &str = "flow-scripts";
/// `503`: no place to check or to try a script now (R23).
pub const SCRIPT_BUSY: &str = "SCRIPT_BUSY";
/// The metrics' `kind` of a script.
const KIND: &str = "script";

/// The scripts of this process.
pub struct FlowScripts {
    settings: Settings,
    /// The process's sandbox; without one, a small sandbox of its own, started by the first
    /// script: an operator command that writes flows checks their scripts too.
    scripts: OnceLock<Result<Arc<Scripts>, String>>,
    /// Whether no startup task compiles the engine: the first script then waits for it, however
    /// long it takes, and not for `wasm.compile-wait-ms` only.
    cold: bool,
    metrics: Metrics,
    log_rate: SharedLogRate,
    #[cfg(test)]
    checks: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for FlowScripts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowScripts").finish_non_exhaustive()
    }
}

fn problem(pointer: &str, constraint: &str, message: impl Into<String>) -> FieldError {
    field_error(core_flows::scripts::problem(pointer, constraint, message))
}

fn field_error(problem: core_flows::Problem) -> FieldError {
    FieldError {
        field: Some(format!("definition{}", problem.pointer)),
        code: Some(problem.code.to_owned()),
        message: problem.message,
        meta: problem.meta,
    }
}

/// `503 SCRIPT_BUSY`, with `Retry-After: 1`.
fn busy() -> WriteError {
    WriteError::Unavailable {
        code: SCRIPT_BUSY,
        detail: "There is no free place to check the flow's scripts now. Try again.".to_owned(),
        retry_after_secs: 1,
    }
}

/// Why `source` is refused, in words for its author; `None` when it was not judged.
pub(crate) fn refusal_text(refusal: &ScriptRefusal) -> Option<String> {
    match refusal {
        ScriptRefusal::Syntax(thrown) => Some(thrown.cause()),
        ScriptRefusal::NoDefaultExport => Some("The script has no default export".to_owned()),
        ScriptRefusal::TooComplex => Some("The script is too large or too deeply nested to compile".to_owned()),
        ScriptRefusal::Busy | ScriptRefusal::Engine(_) => None,
    }
}

impl FlowScripts {
    /// The scripts on the process's `sandbox`, counted in `metrics`, their `console` lines under
    /// the tenants' one `log_rate`. `warmed` says that a startup task calls [`Self::warm`].
    pub(crate) fn new(
        sandbox: Arc<Sandbox>,
        settings: Settings,
        metrics: Metrics,
        log_rate: SharedLogRate,
        warmed: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            settings,
            scripts: OnceLock::from(Ok(Scripts::new(sandbox))),
            cold: !warmed,
            metrics,
            log_rate,
            #[cfg(test)]
            checks: Default::default(),
        })
    }

    /// The scripts of a process with no sandbox wired: an operator command, or a test.
    pub(crate) fn alone(settings: Settings) -> Arc<Self> {
        Arc::new(Self {
            settings,
            scripts: OnceLock::new(),
            cold: true,
            metrics: Metrics::new(),
            log_rate: SharedLogRate::default(),
            #[cfg(test)]
            checks: Default::default(),
        })
    }

    /// Binds the save check on `flows`.
    pub(crate) fn bind(self: &Arc<Self>, builder: HooksBuilder) -> HooksBuilder {
        builder.validator(FLOWS, NAME, Arc::clone(self) as Arc<dyn ValidatorHook>)
    }

    fn scripts(&self) -> Result<&Arc<Scripts>, WriteError> {
        self.scripts
            .get_or_init(|| {
                let small = Bootstrap {
                    pool_slots: 1,
                    threads: 1,
                    compile_threads: 1,
                    memory_mib: caps::PROCESS_MEMORY_MIB.0,
                    script_slots: caps::SCRIPT_SLOTS.0,
                    ..Bootstrap::default()
                };
                Sandbox::start(&small).map(Scripts::new).map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|error| WriteError::Internal(format!("the script sandbox did not start: {error}")))
    }

    /// Compiles the JavaScript engine, so the first script waits for its own compile only.
    ///
    /// # Errors
    ///
    /// The engine's text, for the operator's log.
    pub(crate) async fn warm(&self) -> Result<(), String> {
        self.scripts().map_err(|e| e.to_string())?.warm().await
    }

    /// The tenant's settings.
    ///
    /// # Errors
    ///
    /// They could not be read. Nothing runs then: the switch (R18) is one of them.
    pub(crate) async fn view(&self, tenant: TenantId) -> Result<View, String> {
        self.settings.tenant(tenant).await.map_err(|e| e.to_string())
    }

    pub(crate) fn log_rate(&self) -> &SharedLogRate {
        &self.log_rate
    }

    pub(crate) fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// Checks one source: it compiles and has a default export. None of it runs.
    pub(crate) async fn check(
        &self,
        source: &str,
        tenant: TenantId,
        settings: &ScriptSettings,
    ) -> Result<(), ScriptRefusal> {
        #[cfg(test)]
        self.checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let scripts = self.scripts().map_err(|e| ScriptRefusal::Engine(e.to_string()))?;
        if self.cold {
            scripts.warm().await.map_err(ScriptRefusal::Engine)?;
        }
        let checked = scripts.check(source, tenant.as_uuid(), settings).await;
        if let Err(ScriptRefusal::Engine(error)) = &checked {
            tracing::error!(error = %error, "the JavaScript engine could not check a flow script");
        }
        checked
    }

    /// Runs one script, and counts what it used.
    ///
    /// # Errors
    ///
    /// The sandbox did not start.
    pub(crate) async fn run(&self, call: ScriptCall<'_>) -> Result<ScriptReport, WriteError> {
        let scripts = self.scripts()?;
        if self.cold {
            // An engine that does not compile is the run's own refusal, below.
            let _ = scripts.warm().await;
        }
        let report = scripts.run(call).await;
        self.metrics.call(KIND, outcome(&report));
        if report.fuel_used > 0 {
            let memory = report.memory_peak as u64;
            self.metrics.used(KIND, report.duration, report.fuel_used, memory);
        }
        self.metrics.dropped(report.logs_dropped);
        Ok(report)
    }

    /// R20: the problems of every script of `definition`, each distinct source compiled once.
    async fn problems(&self, tenant: TenantId, definition: &Value) -> Result<Vec<FieldError>, WriteError> {
        let sources = core_flows::scripts::sources(definition);
        if sources.is_empty() {
            return Ok(Vec::new());
        }
        let view = self.view(tenant).await.map_err(WriteError::Internal)?;
        let most = view.u64_or(core_flows::MAX_STATES, core_flows::Limits::default().max_states);
        if sources.len() as u64 > most {
            // The definition rules refuse its size.
            return Ok(Vec::new());
        }
        let limit = wasm_settings::value(&view, wasm_settings::SCRIPT_MAX_SOURCE_BYTES);
        let settings = ScriptSettings {
            // A person waits for this save: it waits for a place as long as a save may.
            slot_wait_ms: caps::SLOT_WAIT_MS,
            ..wasm_settings::script(&view)
        };
        let mut judged: BTreeMap<&str, Result<(), ScriptRefusal>> = BTreeMap::new();
        let mut found = Vec::new();
        for (pointer, source) in &sources {
            if let Some(long) = core_flows::scripts::too_long(pointer, source, limit) {
                found.push(field_error(long));
                continue;
            }
            let verdict = match judged.get(source.as_str()) {
                Some(verdict) => verdict.clone(),
                None => {
                    let verdict = self.check(source, tenant, &settings).await;
                    judged.insert(source, verdict.clone());
                    verdict
                }
            };
            let Err(refusal) = verdict else { continue };
            let Some(text) = refusal_text(&refusal) else {
                return Err(match refusal {
                    ScriptRefusal::Engine(error) => WriteError::Internal(error),
                    _ => busy(),
                });
            };
            found.push(match refusal {
                ScriptRefusal::NoDefaultExport => problem(
                    pointer,
                    "scriptExport",
                    "The script has no default export. Write it as `export default function (state) { … }`.",
                ),
                ScriptRefusal::Syntax(thrown) => {
                    let mut error = problem(pointer, "scriptSyntax", text);
                    if let Some((line, column)) = thrown.at {
                        error.meta.insert("line".into(), json!(line));
                        error.meta.insert("column".into(), json!(column));
                    }
                    error
                }
                _ => problem(pointer, "scriptSyntax", text),
            });
        }
        Ok(found)
    }

    async fn judge(&self, tenant: TenantId, flow: &Map<String, Value>) -> Result<(), WriteError> {
        let Some(definition) = flow.get("definition") else {
            return Ok(());
        };
        let errors = self.problems(tenant, definition).await?;
        if errors.is_empty() {
            Ok(())
        } else {
            Err(WriteError::View { status: 422, errors })
        }
    }
}

/// A run's outcome, as `kn.wasm.calls` counts it.
fn outcome(report: &ScriptReport) -> &'static str {
    use core_wasm::ScriptFailure;
    match &report.outcome {
        Ok(_) => "ok",
        Err(ScriptFailure::Refused(ScriptRefusal::Busy)) => "busy",
        Err(ScriptFailure::Refused(_)) => "invalid",
        Err(ScriptFailure::Thrown(_)) => "thrown",
        Err(ScriptFailure::InvalidResult(_)) => "invalid-result",
        Err(ScriptFailure::Limit(limit)) => limit,
        Err(ScriptFailure::Deadline) => "deadline",
        Err(ScriptFailure::Ended) => "trap",
    }
}

impl ValidatorHook for FlowScripts {
    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| StoredRead::each(trigger, FLOWS, &["definition"]))
            .collect()
    }

    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            // A definition that does not change was checked when it was written. So a flow can
            // always be renamed or switched off, whatever an engine upgrade makes of its scripts.
            if before.is_some_and(|before| before.get("definition") == after.get("definition")) {
                return Ok(Vec::new());
            }
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("a flow write needs a tenant".into()))?;
            self.judge(tenant, after).await.map(|()| Vec::new())
        }
        .boxed()
    }
}

impl RowCheck for FlowScripts {
    fn check<'a>(&'a self, tenant: TenantId, row: &'a Record) -> BoxFuture<'a, Result<(), WriteError>> {
        self.judge(tenant, row).boxed()
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use kn_settings::testing::StaticLayers;

    use super::*;

    /// Settings with the seeded defaults, and `changed` on the platform.
    pub(crate) async fn settings(changed: &[(&str, Value)]) -> Settings {
        let registry = core_settings::definitions::fallback_registry();
        let mut layers = registry.to_layers(&[]);
        for (key, value) in changed {
            layers.values.push(kn_settings::PlatformValue {
                key: (*key).to_owned(),
                scope: kn_settings::Scope::Platform,
                tier_id: None,
                value: value.clone(),
            });
        }
        let settings = Settings::new(
            Arc::new(StaticLayers::new(layers)),
            core_settings::definitions::fallback_registry(),
        );
        settings.load().await.unwrap();
        settings
    }

    /// Warmed scripts on a sandbox of two places, and that sandbox.
    pub(crate) async fn scripts(settings: Settings) -> (Arc<FlowScripts>, Arc<Sandbox>) {
        let sandbox = Sandbox::start(&crate::testing::test_wasm_bootstrap()).unwrap();
        let scripts = FlowScripts::new(
            Arc::clone(&sandbox),
            settings,
            Metrics::new(),
            SharedLogRate::default(),
            true,
        );
        scripts.warm().await.unwrap();
        (scripts, sandbox)
    }

    /// Takes both places with endless scripts of two other tenants: the calls, which end at their
    /// own limit after a second or more.
    pub(crate) async fn occupy(scripts: &Arc<FlowScripts>, sandbox: &Arc<Sandbox>) -> Vec<tokio::task::JoinHandle<()>> {
        let held = (0..2)
            .map(|_| {
                let scripts = Arc::clone(scripts);
                tokio::spawn(async move {
                    let call = ScriptCall {
                        source: "export default function () { for (;;) {} }",
                        input: &Value::Null,
                        tenant: uuid::Uuid::new_v4(),
                        settings: ScriptSettings {
                            fuel: caps::SCRIPT_FUEL,
                            fuel_per_second: caps::SCRIPT_FUEL * 4,
                            slot_wait_ms: caps::SLOT_WAIT_MS,
                            ..ScriptSettings::default()
                        },
                        left: None,
                    };
                    let report = scripts.run(call).await.unwrap();
                    assert!(report.fuel_used > 0, "{report:?}");
                })
            })
            .collect();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while sandbox.scripts_in_use() < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("both places are taken");
        held
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    fn step(source: &str) -> Value {
        json!({"type": "task", "tool": "script.run", "parameters": {"source": source, "input": 1}, "next": "End"})
    }

    /// R20: the same text in many states is compiled once, and each state has its own problem.
    #[tokio::test]
    async fn one_compile_per_source() {
        let (scripts, _) = testing::scripts(testing::settings(&[]).await).await;
        let good = "export default () => 1";
        let definition = json!({"startAt": "A", "states": {
            "A": step(good), "B": step(good), "C": step("export default ("), "D": step("export default ("),
            "E": step("const a = 1"), "End": {"type": "succeed"}}});
        let found = scripts
            .problems(TenantId::from_uuid(uuid::Uuid::now_v7()).unwrap(), &definition)
            .await
            .unwrap();
        assert_eq!(scripts.checks.load(Ordering::SeqCst), 3);
        let shown: Vec<_> = found
            .iter()
            .map(|e| (e.field.as_deref().unwrap(), e.meta["constraint"].as_str().unwrap()))
            .collect();
        assert_eq!(
            shown,
            [
                ("definition/states/C/parameters/source", "scriptSyntax"),
                ("definition/states/D/parameters/source", "scriptSyntax"),
                ("definition/states/E/parameters/source", "scriptExport"),
            ]
        );
        assert_eq!(found[0].meta["line"], 1, "{found:?}");
        assert!(found[0].meta["column"].is_u64(), "{found:?}");
        assert!(
            found
                .iter()
                .all(|e| e.code.as_deref() == Some("FLOW_PARAMETERS_INVALID"))
        );
    }

    /// R20, R23: with no free place a save is refused as busy, never stored unchecked.
    #[tokio::test]
    async fn a_check_without_a_place_is_busy() {
        let (scripts, sandbox) = testing::scripts(testing::settings(&[]).await).await;
        let held = testing::occupy(&scripts, &sandbox).await;
        let error = scripts
            .check(
                "export default () => 2",
                TenantId::from_uuid(uuid::Uuid::now_v7()).unwrap(),
                &ScriptSettings {
                    slot_wait_ms: 1,
                    compile_wait_ms: 1,
                    ..ScriptSettings::default()
                },
            )
            .await;
        assert_eq!(error, Err(ScriptRefusal::Busy));
        assert!(matches!(
            busy(),
            WriteError::Unavailable {
                code: SCRIPT_BUSY,
                retry_after_secs: 1,
                ..
            }
        ));
        for call in held {
            call.await.unwrap();
        }
    }

    /// A process with no sandbox of its own still checks.
    #[tokio::test]
    async fn an_operator_command_checks_too() {
        let scripts = FlowScripts::alone(testing::settings(&[]).await);
        let tenant = TenantId::from_uuid(uuid::Uuid::now_v7()).unwrap();
        let flow = |source: &str| {
            Map::from_iter([(
                "definition".to_owned(),
                json!({"startAt": "A", "states": {"A": step(source), "End": {"type": "succeed"}}}),
            )])
        };
        scripts.judge(tenant, &flow("export default () => 1")).await.unwrap();
        let refused = scripts.judge(tenant, &flow("import 'x'; export default () => 1")).await;
        assert!(
            matches!(refused, Err(WriteError::View { status: 422, .. })),
            "{refused:?}"
        );
    }
}
