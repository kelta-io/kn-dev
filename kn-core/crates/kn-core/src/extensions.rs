//! Module bindings: a module's wasm hooks and validators in a record write (kn-dev spec p4/11 →
//! Where calls run in a write). **A security path**: this is where untrusted code's verdict joins
//! a write, and where its record reads are answered.
//!
//! [`Runtime`] is the pipeline's [`Extensions`] (core-metadata calls it at stage 6b, at the end
//! of stage 8 and before a delete, for a user collection that has bindings). For each binding of
//! the write it:
//!
//! 1. checks the write's budget and call count (`wasm.write.budget-ms`, `wasm.write.max-calls`);
//! 2. takes the binding's compiled code, pinned before the transaction ([`Extensions::prepare`])
//!    or already in the cache; code that is missing answers `compiling` at once, since nothing
//!    waits on a compile inside a transaction;
//! 3. checks the install is enabled and its service principal `ACTIVE` (else `unavailable`);
//! 4. builds the `write` record from what the principal may read ([`input`]);
//! 5. runs the call in the sandbox (`core_wasm::Sandbox::run`), serving its record reads on the
//!    write's own transaction ([`reads`]);
//! 6. turns the verdict or the failure into the write's next step or its error.
//!
//! A hook's `failurePolicy: ignore` lets a `MODULE_FAILED` or `MODULE_UNAVAILABLE` through: its
//! verdict is dropped, the outcome is logged at `warn` and counted `ignored`. A rejection or a
//! conflict is never ignored, and a validator always fails closed.
//!
//! The runtime holds no configuration of its own. Bindings ride each collection's definition
//! (`Collection::extensions`), which changes only in a `ConfigChanged` handler (rule 3); limits
//! are settings read per call; compiled code is keyed by content digest.

pub mod code;
pub mod input;
pub(crate) mod reads;
pub mod telemetry;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use core_api::RecordsState;
use core_api::records::ToolProjection;
use core_authz::records::RecordGate;
use core_metadata::WriteError;
use core_metadata::extensions::{Extensions, ModuleError, ModuleRef, Refusal, Saved, StageCall, WriteSession, pointer};
use core_metadata::history::ModuleChange;
use core_metadata::store::{Record, Tx};
use core_model::module_bindings::unwritable;
use core_model::{BindingKind, Collection, ModuleBinding};
use core_modules::wasm_settings;
use core_wasm::{
    Call, Compiled, Entry, Limits, Miss, Operation, Problem, ReadError, Report, Requested, Sandbox, Verdict, Write,
};
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantTx};
use kn_settings::{Settings, View};
use serde_json::{Map, Value};
use tracing::Instrument as _;
use uuid::Uuid;

pub use core_metadata::extensions::runs_bindings;

use crate::record_tools;
use code::{Code, CodeError, ComponentSource};
use reads::{Reader, Served};
use telemetry::{Measured, Metrics, SharedLogRate, Subject};

/// The bindings' own reasons, beside the sandbox's (`core_wasm::Failure::reason`).
pub mod reason {
    /// The code is not compiled yet, or the tenant is past its compile rate (`503`).
    pub const COMPILING: &str = "compiling";
    /// The code could not be loaded, its bytes fail their digest, the principal is not `ACTIVE`,
    /// or a read's savepoint could not be restored (`503`).
    pub const UNAVAILABLE: &str = "unavailable";
    /// The write's budget is spent (`503`); also a call's own deadline.
    pub const DEADLINE: &str = "deadline";
    /// Past `wasm.write.max-calls` (`422`); also a call's host-call limit.
    pub const CALL_LIMIT: &str = "call-limit";
    /// A validator's `fields` the principal can no longer read (`422`).
    pub const FORBIDDEN: &str = "forbidden";
    /// A problem at a field the collection lacks, or a verdict of the wrong shape (`422`).
    pub const INVALID_VERDICT: &str = "invalid-verdict";
    /// A `change` the hook may not make (`422`).
    pub const INVALID_CHANGE: &str = core_metadata::extensions::INVALID_CHANGE;

    /// Whether `reason` may pass on a retry: `503 MODULE_UNAVAILABLE`, else `422 MODULE_FAILED`.
    pub fn transient(reason: &str) -> bool {
        matches!(reason, COMPILING | UNAVAILABLE | DEADLINE | "busy")
    }
}

/// What one request's calls share beside the session's instant and counters.
#[derive(Default)]
struct RequestState {
    /// The code pinned for the request, by digest: eviction cannot drop it mid-write.
    pins: Mutex<HashMap<String, Arc<Compiled>>>,
    /// The definition versions read in the write's transaction (C12).
    verified: Mutex<HashSet<(Uuid, i32)>>,
    /// The tenant's settings, read once.
    view: Mutex<Option<View>>,
    /// Each install's facts, read once per request: `None` when it may not run.
    installs: Mutex<HashMap<Uuid, Option<Arc<InstallFacts>>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a call needs of its install.
struct InstallFacts {
    /// The install's resolved module settings (spec p1/04 C21), a JSON object text.
    settings: String,
}

/// Why a call gave no verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Failed {
    reason: &'static str,
    /// Whether a hook's `failurePolicy: ignore` may let it through. False when the write's
    /// transaction cannot go on.
    ignorable: bool,
}

impl Failed {
    fn of(reason: &'static str) -> Self {
        Self {
            reason,
            ignorable: true,
        }
    }
}

/// The module-binding runtime of one process.
pub struct Runtime {
    code: Code,
    settings: Settings,
    records: OnceLock<RecordsState<RecordGate>>,
    metrics: Metrics,
    log_rate: SharedLogRate,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// The runtime on `sandbox`, reading code from `source` and limits from `settings`.
    pub fn new(sandbox: Arc<Sandbox>, source: Arc<dyn ComponentSource>, settings: Settings) -> Arc<Self> {
        let metrics = Metrics::new();
        Arc::new(Self {
            code: Code::new(sandbox, source, metrics.clone()),
            settings,
            records: OnceLock::new(),
            metrics,
            log_rate: SharedLogRate::default(),
        })
    }

    /// Gives the runtime the record entry its capabilities read through, as their install's
    /// principal. Wired once in `main()`, after the entry exists: the entry's pipeline holds this
    /// runtime, so neither can be built with the other.
    pub fn bind(&self, records: RecordsState<RecordGate>) {
        let _ = self.records.set(records);
    }

    /// The compiled code of this process.
    pub fn code(&self) -> &Code {
        &self.code
    }

    /// The instruments.
    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// The tenants' guest lines of this minute, which a flow's scripts count toward too (kn-dev
    /// spec p8/42 R19).
    pub(crate) fn log_rate(&self) -> &SharedLogRate {
        &self.log_rate
    }

    fn sandbox(&self) -> &Arc<Sandbox> {
        self.code.sandbox()
    }

    async fn view(&self, tenant: TenantId) -> View {
        match self.settings.tenant(tenant).await {
            Ok(view) => view,
            // Platform values and defaults only: a tier's lower limit is not applied, and the
            // hard caps of `core_wasm::caps` still are.
            Err(error) => {
                tracing::warn!(%error, "wasm limits: the tenant's settings could not be read");
                self.settings.platform()
            }
        }
    }

    /// Warm-up (→ Compilation): compiles, in the background, each digest `bindings` name that
    /// this process has not compiled, under the tenant's compile limits. The `ConfigChanged`
    /// handler of `tenant-modules` calls it with the tenant's enabled bindings; a write then
    /// rarely waits.
    pub fn warm_up(self: &Arc<Self>, tenant: TenantId, bindings: Vec<ModuleBinding>) {
        let mut seen = HashSet::new();
        let todo: Vec<ModuleBinding> = bindings
            .into_iter()
            .filter(|binding| seen.insert(binding.sha256.clone()) && self.code.cached(binding).is_none())
            .collect();
        if todo.is_empty() {
            return;
        }
        let runtime = Arc::clone(self);
        tokio::spawn(async move {
            let view = runtime.view(tenant).await;
            let limits = wasm_settings::cache(&view);
            let caps = wasm_settings::static_caps(&view);
            let bundle = bundle_of(&view, tenant);
            for binding in todo {
                let _ = runtime.code.ensure(tenant, &binding, limits, caps, bundle).await;
            }
        });
    }

    fn records(&self) -> Result<&RecordsState<RecordGate>, WriteError> {
        self.records
            .get()
            .ok_or_else(|| WriteError::Internal("the module-binding runtime has no record entry".into()))
    }
}

/// Adds the warm-up to `dispatcher` (→ Compilation, Warm-up): on a `tenant-modules` change, after
/// the user-collection registry's own handler, each digest an enabled binding of that tenant
/// names is compiled in the background. A fetched or disabled version has no binding, so it
/// compiles nothing; startup compiles nothing up front.
pub fn follow(
    dispatcher: core_events::ConfigDispatcher,
    runtime: &Arc<Runtime>,
    collections: &core_storage::UserCollections,
) -> core_events::ConfigDispatcher {
    let runtime = Arc::clone(runtime);
    let collections = collections.clone();
    dispatcher.on(core_model::module_bindings::TENANT_MODULES, move |delivery| {
        let runtime = Arc::clone(&runtime);
        let collections = collections.clone();
        async move {
            if let Some(tenant) = delivery.tenant() {
                let bindings: Vec<ModuleBinding> = collections
                    .snapshot()
                    .of(tenant)
                    .flat_map(|collection| collection.extensions.iter().cloned())
                    .collect();
                runtime.warm_up(tenant, bindings);
            }
            Ok(())
        }
    })
}

fn bundle_of(view: &View, tenant: TenantId) -> code::Bundle {
    code::Bundle {
        limits: wasm_settings::bundle(view),
        share: wasm_settings::share(view, tenant.as_uuid()),
    }
}

/// The install plan's check of a JavaScript bundle (→ Install checks): the engine's `compile`,
/// in the sandbox, under the tenant's compile limits. Nothing is kept: the plan only asks whether
/// the bundle compiles and exports a function.
impl core_modules::contributors::wasm::BundleCheck for Runtime {
    fn bundle<'a>(
        &'a self,
        tenant: TenantId,
        bytes: bytes::Bytes,
        view: &'a View,
    ) -> BoxFuture<'a, Result<(), core_wasm::Refusal>> {
        Box::pin(async move {
            let digest = core_wasm::sha256(&bytes);
            let compiled = self
                .sandbox()
                .compile_bundle(
                    &bytes,
                    &digest,
                    core_wasm::check::WORLDS[0],
                    wasm_settings::bundle(view),
                    wasm_settings::share(view, tenant.as_uuid()),
                )
                .await;
            match compiled {
                Ok(_) => Ok(()),
                Err(core_wasm::CompileError::Refused(refusal)) => Err(refusal),
                Err(other) => Err(core_wasm::Refusal {
                    code: core_wasm::check::Code::ComponentInvalid,
                    detail: other.to_string(),
                }),
            }
        })
    }
}

fn module_ref(binding: &ModuleBinding) -> ModuleRef {
    ModuleRef {
        module: binding.module.clone(),
        version: binding.version.clone(),
        capability: binding.key.clone(),
    }
}

fn kind_label(entry: Entry) -> &'static str {
    entry.kind()
}

/// One stage of one write: what every call of it shares.
struct Stage<'a> {
    runtime: &'a Runtime,
    call: StageCall<'a>,
    records: &'a RecordsState<RecordGate>,
    state: Arc<RequestState>,
    view: View,
    tenant: TenantId,
}

/// What a call ended as, before the write's next step.
enum Ended {
    Verdict(Verdict),
    Failed(Failed),
}

impl<'a> Stage<'a> {
    /// Opens a stage on `tx`: the tenant's transaction, the request's state, the settings, and
    /// the binding version read before the first call (C12).
    async fn open(runtime: &'a Runtime, call: StageCall<'a>, tx: &mut Tx<'_, '_>) -> Result<(Self, bool), WriteError> {
        let Tx::Tenant(tx) = tx else {
            // A bound collection written outside its tenant's transaction: fail closed.
            return Err(ModuleRef {
                module: "*".into(),
                version: String::new(),
                capability: String::new(),
            }
            .unavailable(reason::UNAVAILABLE)
            .into());
        };
        let tenant = tx.tenant();
        let state = call.session.state(RequestState::default);
        let cached = lock(&state.view).clone();
        let view = match cached {
            Some(view) => view,
            None => {
                let view = runtime.view(tenant).await;
                *lock(&state.view) = Some(view.clone());
                view
            }
        };
        let stage = Self {
            runtime,
            call,
            records: runtime.records()?,
            state,
            view,
            tenant,
        };
        let current = stage.current(tx).await?;
        Ok((stage, current))
    }

    /// C12, a stale pod never runs a removed binding: the collection's definition version is
    /// read in the write's transaction before the first call. False when it moved.
    async fn current(&self, tx: &mut TenantTx<'_>) -> Result<bool, WriteError> {
        let Some(stamp) = self.call.collection.definition_stamp else {
            return Ok(true);
        };
        if lock(&self.state.verified).contains(&stamp) {
            return Ok(true);
        }
        let version = core_storage::definition::version(tx, stamp.0).await?;
        if version == Some(stamp.1) {
            lock(&self.state.verified).insert(stamp);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn collection(&self) -> &'a Collection {
        self.call.collection
    }

    /// The collection as the authorization bundle serves it: the write's own when it is stamped,
    /// else the engine's. `None` when it cannot be resolved now.
    async fn scoped(&self, tx: &mut TenantTx<'_>) -> Option<std::borrow::Cow<'a, Collection>> {
        if self.collection().authorization_version.is_some() {
            return Some(std::borrow::Cow::Borrowed(self.collection()));
        }
        let resolved = self
            .records
            .engine()
            .resolve(tx, self.collection().name(), core_query::Fresh::Registry)
            .await;
        match resolved {
            Ok(resolved) => Some(std::borrow::Cow::Owned(resolved.collection)),
            Err(error) => {
                tracing::warn!(%error, collection = %self.collection().name(), "a bound collection did not resolve");
                None
            }
        }
    }

    /// The code of `binding`, pinned for the request.
    fn code(&self, binding: &ModuleBinding) -> Option<Arc<Compiled>> {
        if let Some(found) = lock(&self.state.pins).get(&binding.sha256) {
            return Some(Arc::clone(found));
        }
        let found = self.runtime.code.cached(binding)?;
        lock(&self.state.pins).insert(binding.sha256.clone(), Arc::clone(&found));
        Some(found)
    }

    /// The install's facts: it is enabled and runs, and its principal is `ACTIVE` and not
    /// retired. `None`: `unavailable`.
    async fn install(
        &self,
        tx: &mut TenantTx<'_>,
        binding: &ModuleBinding,
    ) -> Result<Option<Arc<InstallFacts>>, WriteError> {
        if let Some(found) = lock(&self.state.installs).get(&binding.install) {
            return Ok(found.clone());
        }
        let install = core_modules::installs::store::get(tx, binding.install, false).await?;
        let principal: Option<(String, bool)> =
            sqlx::query_as("SELECT status, retired_at IS NOT NULL FROM platform_user WHERE tenant_id = $1 AND id = $2")
                .bind(self.tenant.as_uuid())
                .bind(binding.principal)
                .fetch_optional(tx.conn())
                .await?;
        let active = matches!(&principal, Some((status, false)) if status == "ACTIVE");
        let facts = install
            .filter(|install| {
                active
                    && install.enabled
                    && install.principal_id == binding.principal
                    && matches!(install.status.as_str(), "active" | "pending")
            })
            .map(|install| {
                Arc::new(InstallFacts {
                    settings: core_modules::module_settings::resolve(&install.setting_defaults, &install.settings)
                        .to_string(),
                })
            });
        lock(&self.state.installs).insert(binding.install, facts.clone());
        Ok(facts)
    }

    /// One call of `binding`: the checks before it, the run, its telemetry and its logs.
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        tx: &mut TenantTx<'_>,
        binding: &ModuleBinding,
        entry: Entry,
        operation: Operation,
        before: Option<&Record>,
        after: Option<&Record>,
        changed: &[String],
    ) -> Result<(Ended, Option<ToolProjection>), WriteError> {
        let kind = kind_label(entry);
        let failed = |reason: &'static str| Ok((Ended::Failed(Failed::of(reason)), None));
        // One budget per write: every capability, every record, every cascade child.
        let Some(left) = wasm_settings::budget(&self.view)
            .checked_sub(self.call.session.elapsed())
            .filter(|left| !left.is_zero())
        else {
            return failed(reason::DEADLINE);
        };
        if self.call.session.count_call() > wasm_settings::max_calls(&self.view) {
            return failed(reason::CALL_LIMIT);
        }
        let Some(code) = self.code(binding) else {
            return failed(reason::COMPILING);
        };
        let Some(install) = self.install(tx, binding).await? else {
            return failed(reason::UNAVAILABLE);
        };
        // The principal's scope is judged on a definition the authorization bundle stamped. A
        // cascade's child comes from the database without one, and an unstamped collection
        // reads as one the principal cannot see.
        let Some(scoped) = self.scoped(tx).await else {
            return failed(reason::UNAVAILABLE);
        };
        let projection =
            match record_tools::principal_projection(self.records, self.tenant, binding.principal, tx, &scoped).await {
                Ok(projection) => projection,
                Err(error) => {
                    tracing::warn!(
                        status = error.status().as_u16(),
                        code = error.code(),
                        "a module principal's read scope could not be built"
                    );
                    return failed(reason::UNAVAILABLE);
                }
            };
        // C8: a validator whose `fields` the principal can no longer read fails closed.
        if let (Entry::Validate, Some(fields)) = (entry, &binding.spec.fields)
            && fields
                .iter()
                .any(|field| !projection.as_ref().is_some_and(|p| p.reads(field)))
        {
            return Ok((Ended::Failed(Failed::of(reason::FORBIDDEN)), projection));
        }
        let text = |record: &Record| Value::Object(input::record_json(projection.as_ref(), record)).to_string();
        let record_id = before
            .and_then(|record| record.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let write = Write {
            capability: binding.key.clone(),
            tenant_id: self.tenant.as_uuid().to_string(),
            collection: self.collection().name().to_owned(),
            operation,
            record_id,
            before: before.map(text),
            after: after.map(text),
            changed: input::visible_changed(projection.as_ref(), changed),
            caller: input::caller(
                self.call.request.actor,
                self.call.pipeline.user_evidence().map(|evidence| evidence.amr()),
                self.call.request.stamp(self.tenant),
            ),
            change_source: self.call.source.as_str().to_owned(),
            // The request carries no locale yet; a module's messages default to English.
            locale: "en".to_owned(),
            now: self.call.session.now().to_string(),
            settings: install.settings.clone(),
        };
        let requested = Requested {
            fuel: binding.spec.fuel,
            memory_mib: binding.spec.memory_mib,
            timeout_ms: binding.spec.timeout_ms,
        };
        let limits = Limits::effective(&wasm_settings::call(&self.view), &requested, Some(left));
        let now = self.call.session.now();
        let since_epoch = Duration::new(
            u64::try_from(now.as_second()).unwrap_or_default(),
            u32::try_from(now.subsec_nanosecond()).unwrap_or_default(),
        );
        let (host, mut requests) = reads::channel();
        let sandbox_call = Call {
            entry,
            write,
            dry_run: self.call.session.is_dry_run(),
            now: since_epoch,
            limits,
            share: wasm_settings::share(&self.view, self.tenant.as_uuid()),
            host: Box::new(host),
        };
        let reader = Reader {
            records: self.records,
            tenant: self.tenant,
            principal: binding.principal,
            declared: &binding.spec.reads,
            max_records: limits.read_records,
            correlation: self
                .call
                .request
                .correlation_id
                .and_then(|id| Uuid::parse_str(id).ok())
                .unwrap_or_else(Uuid::nil),
        };
        // No record value, problem message or guest log line is ever an attribute.
        let span = tracing::info_span!(
            "wasm.call",
            kn.tenant_id = %self.tenant.as_uuid(),
            kn.module.id = %binding.module,
            kn.module.version = %binding.version,
            kn.wasm.code.sha256 = %binding.sha256,
            kn.wasm.capability.kind = kind,
            kn.wasm.capability.key = %binding.key,
            kn.collection = %self.collection().name(),
            kn.wasm.fuel_used = tracing::field::Empty,
            kn.wasm.memory_peak = tracing::field::Empty,
            kn.wasm.reads = tracing::field::Empty,
            kn.wasm.outcome = tracing::field::Empty,
        );
        let sandbox = Arc::clone(self.runtime.sandbox());
        let mut broken = false;
        let report: Report = async {
            let run = sandbox.run(&code, sandbox_call);
            tokio::pin!(run);
            loop {
                tokio::select! {
                    report = &mut run => break report,
                    Some(request) = requests.recv() => {
                        let answer = match reader.serve(tx, &request.read, request.remaining).await {
                            Served::Answered(answer) => answer,
                            Served::Broken => {
                                broken = true;
                                Err(ReadError::Unavailable)
                            }
                        };
                        // A guest that stopped waiting has ended; its report says how.
                        let _ = request.reply.send(answer);
                    }
                }
            }
        }
        .instrument(span.clone())
        .await;
        let measured = Measured {
            duration: report.duration,
            pool_wait: report.pool_wait,
            fuel: report.fuel_used,
            memory: u64::try_from(report.memory_peak).unwrap_or(u64::MAX),
        };
        let ended = if broken {
            Ended::Failed(Failed {
                reason: reason::UNAVAILABLE,
                ignorable: false,
            })
        } else {
            match report.outcome.clone() {
                Ok(verdict) => Ended::Verdict(verdict),
                Err(failure) => Ended::Failed(Failed::of(failure.reason())),
            }
        };
        let outcome = match &ended {
            Ended::Verdict(Verdict::Allow) => "allow",
            Ended::Verdict(Verdict::Change(_)) => "change",
            Ended::Verdict(Verdict::Reject(_)) => "reject",
            Ended::Verdict(Verdict::Conflict(_)) => "conflict",
            Ended::Verdict(Verdict::Problems(problems)) if problems.is_empty() => "allow",
            Ended::Verdict(Verdict::Problems(_)) => "reject",
            Ended::Failed(failed) => failed.reason,
        };
        span.record("kn.wasm.fuel_used", report.fuel_used);
        span.record("kn.wasm.memory_peak", measured.memory);
        span.record("kn.wasm.reads", report.reads);
        span.record("kn.wasm.outcome", outcome);
        self.runtime
            .metrics
            .measured(kind, &measured, self.runtime.sandbox().in_use());
        self.after_run(binding, kind, &report, &ended);
        Ok((ended, projection))
    }

    /// A call's host log: the guest's lines, and a failure's trap and backtrace.
    fn after_run(&self, binding: &ModuleBinding, kind: &'static str, report: &Report, ended: &Ended) {
        let subject = Subject {
            tenant: self.tenant.as_uuid(),
            module: &binding.module,
            capability: &binding.key,
        };
        let dropped = report.logs_dropped
            + telemetry::emit_guest_lines(
                &self.runtime.log_rate,
                subject,
                &report.logs,
                wasm_settings::log_lines_per_minute(&self.view),
                usize::try_from(wasm_settings::value(&self.view, wasm_settings::LOG_MAX_BYTES)).unwrap_or(usize::MAX),
            );
        self.runtime.metrics.dropped(dropped);
        if let Ended::Failed(failed) = ended {
            tracing::warn!(
                tenant_id = %subject.tenant,
                module = %subject.module,
                version = %binding.version,
                capability = %subject.capability,
                kind,
                reason = failed.reason,
                trap = report.trap.unwrap_or(""),
                backtrace = %telemetry::backtrace(&report.backtrace),
                "a wasm capability could not decide"
            );
        }
    }

    /// The count of one call's outcome (R14).
    fn count(&self, kind: &'static str, outcome: &str) {
        self.runtime.metrics.call(kind, outcome);
    }

    /// A failure as the write's next step: let through for a hook with `failurePolicy: ignore`,
    /// else the error.
    fn fail(&self, binding: &ModuleBinding, kind: &'static str, failed: &Failed) -> Result<(), WriteError> {
        let ignored = binding.kind == BindingKind::Hook && binding.spec.ignore_failure && failed.ignorable;
        if ignored {
            tracing::warn!(
                tenant_id = %self.tenant.as_uuid(),
                module = %binding.module,
                capability = %binding.key,
                kind,
                reason = failed.reason,
                "a hook with failurePolicy ignore could not decide; the write continues"
            );
            self.count(kind, "ignored");
            return Ok(());
        }
        self.count(kind, failed.reason);
        Err(self.error(binding, failed.reason).into())
    }

    fn error(&self, binding: &ModuleBinding, reason: &str) -> ModuleError {
        let by = module_ref(binding);
        if reason::transient(reason) {
            by.unavailable(reason)
        } else {
            by.failed(reason)
        }
    }

    /// A module's problems as the answer's refusals. `Err`: a problem at a field the collection
    /// lacks, an invalid verdict. `delete`: a delete has no request document, so no `source`.
    fn refusals(&self, problems: Vec<Problem>, delete: bool) -> Result<Vec<Refusal>, Failed> {
        problems
            .into_iter()
            .map(|problem| {
                if let Some(field) = &problem.field
                    && self.collection().field(field).is_none()
                {
                    return Err(Failed::of(reason::INVALID_VERDICT));
                }
                let hides = |field: &str| self.call.hides(field);
                Ok(Refusal {
                    pointer: (!delete).then(|| pointer(problem.field.as_deref(), &hides)),
                    code: problem.code,
                    message: problem.message,
                })
            })
            .collect()
    }

    /// A `change` verdict against what the hook may set (R4): only fields of its `writes`, none
    /// the platform keeps to itself, each one the principal may write now. The values come back
    /// coerced like a caller's. `Err` is the field of the `invalid-change`.
    async fn changes(
        &self,
        tx: &mut TenantTx<'_>,
        binding: &ModuleBinding,
        fields: Map<String, Value>,
        create: bool,
    ) -> Result<Result<Map<String, Value>, String>, WriteError> {
        if fields.is_empty() {
            return Ok(Ok(fields));
        }
        // What the principal may write is read from the bundle. A bundle that is being rebuilt, or
        // a collection that does not resolve now, is no "may not": the write is unavailable
        // (`503`), not `invalid-change` (`422`, the same way on every retry).
        let unavailable = || module_ref(binding).unavailable(reason::UNAVAILABLE);
        let Some(scoped) = self.scoped(tx).await else {
            return Err(unavailable().into());
        };
        let writable =
            match record_tools::principal_writes(self.records, self.tenant, binding.principal, tx, &scoped, create)
                .await
            {
                Ok(found) => found.unwrap_or_default(),
                Err(error) => {
                    tracing::warn!(
                        status = error.status().as_u16(),
                        code = error.code(),
                        "a module principal's write grants could not be read"
                    );
                    return Err(unavailable().into());
                }
            };
        let mut coerced = Map::new();
        for (name, value) in fields {
            let allowed = binding.spec.writes.contains(&name)
                && unwritable(self.collection(), &name).is_none()
                && writable.contains(&name);
            let Some(field) = self.collection().field(&name).filter(|_| allowed) else {
                return Ok(Err(name));
            };
            coerced.insert(name, field.coerce(value));
        }
        Ok(Ok(coerced))
    }
}

/// The error of a write that found its bound collection's definition moved: the request runs
/// again within the record entry's wait, on the definition the registry then holds.
fn definition_moved(collection: &str) -> WriteError {
    WriteError::Unavailable {
        code: "DATABASE_BUSY",
        detail: format!("the definition of {collection} changed"),
        retry_after_secs: 1,
    }
}

fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Result<&'t mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(tx) => Ok(&mut **tx),
        _ => Err(WriteError::Internal(
            "module bindings need the tenant's transaction".into(),
        )),
    }
}

impl Extensions for Runtime {
    fn prepare<'a>(
        &'a self,
        tenant: TenantId,
        session: &'a WriteSession,
        bindings: &'a [ModuleBinding],
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let state = session.state(RequestState::default);
            let view = self.view(tenant).await;
            *lock(&state.view) = Some(view.clone());
            let limits = wasm_settings::cache(&view);
            let caps = wasm_settings::static_caps(&view);
            let bundle = bundle_of(&view, tenant);
            let until = Instant::now() + wasm_settings::compile_wait(&view);
            let mut seen = HashSet::new();
            for binding in bindings.iter().filter(|binding| seen.insert(&binding.sha256)) {
                if lock(&state.pins).contains_key(&binding.sha256) {
                    continue;
                }
                // The compile runs to its end whoever waits: a write past its wait answers
                // `compiling`, and the next finds the code.
                let wait = until.saturating_duration_since(Instant::now());
                let compiled =
                    tokio::time::timeout(wait, self.code.ensure(tenant, binding, limits, caps, bundle)).await;
                match compiled {
                    Ok(Ok(code)) => {
                        lock(&state.pins).insert(binding.sha256.clone(), code);
                    }
                    Ok(Err(Miss::Failed(CodeError::Digest | CodeError::Unavailable(_) | CodeError::Invalid(_))))
                    | Ok(Err(Miss::Limited | Miss::Lost))
                    | Err(_) => {}
                }
            }
        })
    }

    fn before_save<'a>(
        &'a self,
        call: StageCall<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Saved, WriteError>> {
        Box::pin(async move {
            let event = if before.is_some() {
                "beforeUpdate"
            } else {
                "beforeCreate"
            };
            let hooks: Vec<&ModuleBinding> = call
                .collection
                .extensions
                .iter()
                .filter(|binding| binding.on_event(event))
                .collect();
            let mut saved = Saved::default();
            if hooks.is_empty() {
                return Ok(saved);
            }
            let (stage, current) = Stage::open(self, call, tx).await?;
            if !current {
                return Err(definition_moved(call.collection.name()));
            }
            let tx = tenant_tx(tx)?;
            let operation = if before.is_some() {
                Operation::Update
            } else {
                Operation::Create
            };
            let mut by_install: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
            let mut order: Vec<Uuid> = Vec::new();
            for binding in hooks {
                let kind = kind_label(Entry::BeforeSave);
                // Each hook sees the record as the earlier hooks left it (R3).
                let after = input::merged(before, body);
                let changed = input::changed_fields(before, body);
                let (ended, _) = stage
                    .run(
                        tx,
                        binding,
                        Entry::BeforeSave,
                        operation,
                        before,
                        Some(&after),
                        &changed,
                    )
                    .await?;
                let by = module_ref(binding);
                match ended {
                    Ended::Failed(failed) => stage.fail(binding, kind, &failed)?,
                    Ended::Verdict(Verdict::Allow) => stage.count(kind, "allow"),
                    Ended::Verdict(Verdict::Change(fields)) => {
                        match stage.changes(tx, binding, fields, before.is_none()).await? {
                            Ok(fields) => {
                                stage.count(kind, "change");
                                for (name, value) in fields {
                                    saved.set_by.insert(name.clone(), by.clone());
                                    if !by_install.contains_key(&binding.principal) {
                                        order.push(binding.principal);
                                    }
                                    by_install.entry(binding.principal).or_default().push(name.clone());
                                    body.insert(name, value);
                                }
                            }
                            Err(field) => {
                                let ignored = binding.spec.ignore_failure;
                                if ignored {
                                    stage.fail(binding, kind, &Failed::of(reason::INVALID_CHANGE))?;
                                } else {
                                    stage.count(kind, reason::INVALID_CHANGE);
                                    let hides = |field: &str| call.hides(field);
                                    return Err(by.invalid_change(pointer(Some(&field), &hides)).into());
                                }
                            }
                        }
                    }
                    Ended::Verdict(Verdict::Reject(problems)) => match stage.refusals(problems, false) {
                        Ok(refusals) => {
                            stage.count(kind, "reject");
                            return Err(by.rejected(refusals, Some("/data/attributes/_record")).into());
                        }
                        Err(failed) => stage.fail(binding, kind, &failed)?,
                    },
                    Ended::Verdict(Verdict::Conflict(problem)) => match stage.refusals(vec![problem], false) {
                        Ok(mut refusals) => {
                            stage.count(kind, "conflict");
                            let Some(refusal) = refusals.pop() else {
                                return Err(by.failed(reason::INVALID_VERDICT).into());
                            };
                            return Err(by.conflict(refusal).into());
                        }
                        Err(failed) => stage.fail(binding, kind, &failed)?,
                    },
                    Ended::Verdict(Verdict::Problems(_)) => {
                        stage.fail(binding, kind, &Failed::of(reason::INVALID_VERDICT))?;
                    }
                }
            }
            saved.changes = order
                .into_iter()
                .filter_map(|principal| {
                    let mut fields = by_install.remove(&principal)?;
                    fields.sort();
                    fields.dedup();
                    Some(ModuleChange { principal, fields })
                })
                .collect();
            Ok(saved)
        })
    }

    fn validate<'a>(
        &'a self,
        call: StageCall<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let operation = if before.is_some() { "update" } else { "create" };
            let changed = input::changed_fields(before, body);
            // `changed` is computed before the principal's projection, so a field the principal
            // could read at consent still triggers its validator.
            let validators: Vec<&ModuleBinding> = call
                .collection
                .extensions
                .iter()
                .filter(|binding| binding.on_operation(operation))
                .filter(|binding| match &binding.spec.fields {
                    Some(fields) => fields.iter().any(|field| changed.contains(field)),
                    None => true,
                })
                .collect();
            if validators.is_empty() {
                return Ok(());
            }
            let (stage, current) = Stage::open(self, call, tx).await?;
            if !current {
                return Err(definition_moved(call.collection.name()));
            }
            let tx = tenant_tx(tx)?;
            let after = input::merged(before, body);
            let kind = kind_label(Entry::Validate);
            let operation = if before.is_some() {
                Operation::Update
            } else {
                Operation::Create
            };
            // Every validator runs. Their problems are collected in order, then answered together.
            let mut errors: Option<ModuleError> = None;
            for binding in validators {
                let (ended, _) = stage
                    .run(tx, binding, Entry::Validate, operation, before, Some(&after), &changed)
                    .await?;
                let problems = match ended {
                    // A validator always fails closed (R16).
                    Ended::Failed(failed) => {
                        stage.count(kind, failed.reason);
                        return Err(stage.error(binding, failed.reason).into());
                    }
                    Ended::Verdict(Verdict::Problems(problems)) => problems,
                    Ended::Verdict(Verdict::Allow) => Vec::new(),
                    Ended::Verdict(_) => {
                        stage.count(kind, reason::INVALID_VERDICT);
                        return Err(stage.error(binding, reason::INVALID_VERDICT).into());
                    }
                };
                if problems.is_empty() {
                    stage.count(kind, "allow");
                    continue;
                }
                match stage.refusals(problems, false) {
                    Ok(refusals) => {
                        stage.count(kind, "reject");
                        let found = module_ref(binding).rejected(refusals, Some("/data/attributes/_record"));
                        match &mut errors {
                            Some(errors) => errors.errors.extend(found.errors),
                            None => errors = Some(found),
                        }
                    }
                    Err(failed) => {
                        stage.count(kind, failed.reason);
                        return Err(stage.error(binding, failed.reason).into());
                    }
                }
            }
            match errors {
                Some(errors) => Err(errors.into()),
                None => Ok(()),
            }
        })
    }

    fn before_delete<'a>(
        &'a self,
        call: StageCall<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let hooks: Vec<&ModuleBinding> = call
                .collection
                .extensions
                .iter()
                .filter(|binding| binding.on_event("beforeDelete"))
                .collect();
            if hooks.is_empty() {
                return Ok(());
            }
            let (stage, current) = Stage::open(self, call, tx).await?;
            if !current {
                return Err(definition_moved(call.collection.name()));
            }
            let tx = tenant_tx(tx)?;
            let kind = kind_label(Entry::BeforeDelete);
            for binding in hooks {
                let (ended, _) = stage
                    .run(
                        tx,
                        binding,
                        Entry::BeforeDelete,
                        Operation::Delete,
                        Some(before),
                        None,
                        &[],
                    )
                    .await?;
                let by = module_ref(binding);
                match ended {
                    Ended::Failed(failed) => stage.fail(binding, kind, &failed)?,
                    Ended::Verdict(Verdict::Allow) => stage.count(kind, "allow"),
                    // A before-delete refusal has no `source`: a delete has no request document.
                    Ended::Verdict(Verdict::Reject(problems)) => match stage.refusals(problems, true) {
                        Ok(refusals) => {
                            stage.count(kind, "reject");
                            return Err(by.rejected(refusals, None).into());
                        }
                        Err(failed) => stage.fail(binding, kind, &failed)?,
                    },
                    Ended::Verdict(Verdict::Conflict(problem)) => match stage.refusals(vec![problem], true) {
                        Ok(mut refusals) => {
                            stage.count(kind, "conflict");
                            let Some(refusal) = refusals.pop() else {
                                return Err(by.failed(reason::INVALID_VERDICT).into());
                            };
                            return Err(by.conflict(refusal).into());
                        }
                        Err(failed) => stage.fail(binding, kind, &failed)?,
                    },
                    // On delete, a hook only allows or refuses (R5).
                    Ended::Verdict(Verdict::Change(_) | Verdict::Problems(_)) => {
                        stage.fail(binding, kind, &Failed::of(reason::INVALID_VERDICT))?;
                    }
                }
            }
            Ok(())
        })
    }
}
