//! Calculation runs (kn-dev spec p10/06, **security path**): a deterministic function over a
//! stored input document per subject, its results written as the run's owner with the change
//! source `CALCULATION`, in chunks on the job queue.
//!
//! - [`create`]: one transaction that stores a `QUEUED` run and enqueues its plan job (R13, R15).
//! - [`plan`]: the queue kind `core.calculation.plan` (R11, R16): the pin, the subjects, the stored
//!   input documents.
//! - [`chunk`]: the queue kind `core.calculation.chunk` (R17-R19, R24): the function outside any
//!   transaction, the results in sub-batches.
//! - [`store`]: the only Rust that names `calculation_kind`, `calculation_run`,
//!   `calculation_subject` and `calculation_subject_input`.

pub(crate) mod acting;
pub mod action_engine;
pub(crate) mod approvals;
pub(crate) mod audit;
pub(crate) mod chunk;
pub(crate) mod create;
pub(crate) mod derived;
pub(crate) mod kinds;
pub(crate) mod plan;
pub(crate) mod purge;
pub mod retention;
pub(crate) mod routes;
pub(crate) mod store;
pub mod wasm_engine;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::FromRef;
use core_api::RecordsState;
use core_authz::RecordGate;
use core_outbox::Emitter;
use futures::future::BoxFuture;
use kn_jobs::JobQueue;
use kn_service::Routes;
use kn_settings::View;
use serde_json::Value;
use uuid::Uuid;

/// The plan queue kind (R15).
pub const PURGE_KIND: &str = "core.calculation.purge";
/// The queue kind of a run's plan job.
pub const PLAN_KIND: &str = "core.calculation.plan";
/// The chunk queue kind (R17).
pub const CHUNK_KIND: &str = "core.calculation.chunk";
/// The run type of the audit events and of a record's `calculationRun`.
pub const CALCULATION_RUNS: &str = "calculation-runs";

/// What a function answers for one subject (R3, R10).
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The result document.
    Ok(Value),
    /// The function's own refusal: its code, never a value (R24).
    Refused {
        /// The refusal's code.
        code: String,
        /// Its cause.
        cause: String,
    },
    /// A trap, fuel exhaustion or a deadline: repeatable, not retried (R24).
    Failed(String),
}

/// A calculation engine of one kind: the function, called with a stored input document.
pub trait Engine: Send + Sync {
    /// The digest recorded on the run and on every subject (R14).
    fn digest(&self) -> String;

    /// The owning module's version the engine runs, recorded beside the digest (R14).
    fn module_version(&self) -> Option<String> {
        None
    }

    /// The immutable module artifact version a wasm run can reopen after an upgrade.
    fn module_version_id(&self) -> Option<Uuid> {
        None
    }

    /// Calls the function with `input` (the document's JSON text), within `timeout`.
    fn calculate<'a>(&'a self, input: &'a str, timeout: Duration) -> BoxFuture<'a, Verdict>;
}

/// Where a kind's engine is found (R2, R14): the owning module install's capability or action.
pub trait Engines: Send + Sync + 'static {
    /// The engine of `kind` for `tenant`, with the digest the run recorded when it names one;
    /// `None` when it is not available (`ENGINE_UNAVAILABLE`).
    fn engine<'a>(
        &'a self,
        tenant: kn_db::TenantId,
        engine: &'a Value,
        recorded: Option<&'a Value>,
    ) -> BoxFuture<'a, Option<Arc<dyn Engine>>>;
}

/// The engines of a process that has none: every kind's engine is unavailable.
#[derive(Debug, Default)]
pub struct NoEngines;

impl Engines for NoEngines {
    fn engine<'a>(
        &'a self,
        _: kn_db::TenantId,
        _: &'a Value,
        _: Option<&'a Value>,
    ) -> BoxFuture<'a, Option<Arc<dyn Engine>>> {
        Box::pin(async { None })
    }
}

/// The `calc.*` settings a run reads (R26), each clamped to its definition's range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CalcSettings {
    pub(crate) max_subjects: u64,
    pub(crate) chunk_size: u64,
    pub(crate) max_parallel_chunks: u64,
    pub(crate) max_active_runs: u64,
    pub(crate) subject_timeout: Duration,
    pub(crate) chunk_timeout: Duration,
    pub(crate) chunk_max_attempts: u32,
    pub(crate) max_input_bytes: u64,
    pub(crate) max_run_input_bytes: u64,
    pub(crate) max_output_bytes: u64,
    pub(crate) max_rows_per_commit: u64,
    pub(crate) max_trace_bytes: u64,
    pub(crate) plan_batch_size: u64,
    pub(crate) max_explicit_subjects: u64,
    pub(crate) sample_percent: u64,
    /// `calc.queue-timeout-minutes`, in seconds.
    pub(crate) queue_timeout_seconds: u64,
    /// The differing subjects a `VERIFY` run lists (R30).
    pub(crate) max_differences: u64,
    /// `calc.retention.max-age-days` (0: keep).
    pub(crate) retention_max_age_days: u64,
    /// `calc.inputs.keep-days-after-close` (0: keep).
    pub(crate) keep_input_days: u64,
}

impl CalcSettings {
    /// The values of `view`.
    pub(crate) fn of_view(view: &View) -> Self {
        let get = |key: &str, default: u64, min: u64, max: u64| view.u64_or(key, default).clamp(min, max);
        Self {
            max_subjects: get("calc.max-subjects", 500_000, 1, 2_000_000),
            chunk_size: get("calc.chunk-size", 200, 1, 5000),
            max_parallel_chunks: get("calc.max-parallel-chunks", 4, 1, 64),
            max_active_runs: get("calc.max-active-runs", 2, 1, 50),
            subject_timeout: Duration::from_millis(get("calc.subject-timeout-ms", 5000, 10, 60_000)),
            chunk_timeout: Duration::from_secs(get("calc.chunk-timeout-seconds", 120, 10, 900)),
            chunk_max_attempts: u32::try_from(get("calc.chunk-max-attempts", 5, 1, 10)).unwrap_or(5),
            max_input_bytes: get("calc.max-input-bytes", 262_144, 1024, 8_388_608),
            max_run_input_bytes: get("calc.max-run-input-bytes", 4_294_967_296, 1_048_576, 68_719_476_736),
            max_output_bytes: get("calc.max-output-bytes", 1_048_576, 1024, 8_388_608),
            max_rows_per_commit: get("calc.max-rows-per-commit", 2000, 10, 5000),
            max_trace_bytes: get("calc.max-trace-bytes", 65_536, 1024, 1_048_576),
            plan_batch_size: get("calc.plan-batch-size", 2000, 100, 10_000),
            max_explicit_subjects: get("calc.max-explicit-subjects", 10_000, 1, 100_000),
            sample_percent: get("calc.verify.sample-percent", 1, 0, 100),
            queue_timeout_seconds: get("calc.queue-timeout-minutes", 1440, 1, 525_600) * 60,
            max_differences: get("calc.verify.max-differences", 50, 1, 1000),
            retention_max_age_days: get("calc.retention.max-age-days", 0, 0, 3650),
            keep_input_days: get("calc.inputs.keep-days-after-close", 0, 0, 3650),
        }
    }

    /// The tenant's effective values; the platform's when the tenant's view cannot be read.
    pub(crate) async fn of(settings: &kn_settings::Settings, tenant: kn_db::TenantId) -> Self {
        match settings.tenant(tenant).await {
            Ok(view) => Self::of_view(&view),
            Err(_) => Self::of_view(&settings.platform()),
        }
    }

    /// The queue policy of a chunk job (R17).
    pub(crate) fn chunk_policy(&self) -> kn_jobs::JobPolicy {
        kn_jobs::JobPolicy {
            max_attempts: self.chunk_max_attempts,
            backoff: Duration::from_secs(2),
            timeout: self.chunk_timeout,
        }
    }

    /// The queue policy of the plan job.
    pub(crate) fn plan_policy(&self) -> kn_jobs::JobPolicy {
        kn_jobs::JobPolicy {
            max_attempts: self.chunk_max_attempts,
            backoff: Duration::from_secs(2),
            timeout: Duration::from_secs(900),
        }
    }
}

/// The engine's state: the record routes' own, the outbox, the queue and the engines.
#[derive(Clone)]
pub struct Calculations {
    pub(crate) records: RecordsState<RecordGate>,
    pub(crate) emitter: Emitter,
    pub(crate) queue: JobQueue,
    pub(crate) engines: Arc<dyn Engines>,
    pub(crate) meter: core_settings::quota::QuotaMeter,
}

impl Calculations {
    /// The state over the record routes' own, the outbox, the job queue and the engines.
    pub fn new(
        records: RecordsState<RecordGate>,
        emitter: Emitter,
        queue: JobQueue,
        engines: Arc<dyn Engines>,
        meter: core_settings::quota::QuotaMeter,
    ) -> Self {
        Self {
            records,
            emitter,
            queue,
            engines,
            meter,
        }
    }
}

/// The error codes a run ends with or a subject fails with (`docs/errors.md` → Calculation runs).
pub mod codes {
    /// A subject's result broke R10.
    pub const OUTPUT_INVALID: &str = "OUTPUT_INVALID";
    /// A trap, fuel exhaustion or a deadline (R24).
    pub const FUNCTION_FAILED: &str = "FUNCTION_FAILED";
    /// A sampled recomputation differed (R31).
    pub const NON_DETERMINISTIC: &str = "NON_DETERMINISTIC";
    /// The run's engine is not available (R14).
    pub const ENGINE_UNAVAILABLE: &str = "ENGINE_UNAVAILABLE";
    /// The owner no longer holds the permission, or is gone (R22).
    pub const OWNER_NOT_PERMITTED: &str = "OWNER_NOT_PERMITTED";
    /// The owner cannot read a pinned item (R11).
    pub const PIN_UNREADABLE: &str = "PIN_UNREADABLE";
    /// More subjects than `calc.max-subjects` (R7).
    pub const QUOTA_EXCEEDED: &str = "QUOTA_EXCEEDED";
    /// `MAX_SUBJECTS`.
    pub const MAX_SUBJECTS: &str = "MAX_SUBJECTS";
    /// A subject's input document or the run's inputs are over their limit (R16).
    pub const INPUT_TOO_LARGE: &str = "INPUT_TOO_LARGE";
    /// The kind is gone.
    pub const HASH_DIFFERS: &str = "HASH_DIFFERS";
    /// `INPUTS_PURGED`.
    pub const INPUTS_PURGED: &str = "INPUTS_PURGED";
    /// A run that stayed `QUEUED` past `calc.queue-timeout-minutes` (R26).
    pub const QUEUE_TIMEOUT: &str = "QUEUE_TIMEOUT";
    /// `KIND_GONE`.
    pub const KIND_GONE: &str = "KIND_GONE";
}

/// Adds the routes (→ Routes).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Calculations: FromRef<S>,
{
    routes
        .post_api(routes::PATH, &core_api::routes::NONE, routes::add)
        .get_api(routes::PATH, &LIST, routes::list)
        .get_api(routes::ONE_PATH, &core_api::routes::NONE, routes::get)
        .patch_api(routes::ONE_PATH, &core_api::routes::NONE, routes::patch)
        .delete_api(routes::ONE_PATH, &core_api::routes::NONE, routes::remove)
        .get_api(routes::SUBJECTS_PATH, &LIST, routes::subjects)
        .post_api(routes::RETRIES_PATH, &core_api::routes::NONE, routes::retries)
}

/// `GET /calculation-runs` and `…/subjects`: the filters and cursor pages.
pub(crate) const LIST: kn_jsonapi::Policy = kn_jsonapi::Policy::new().filter().cursor();

/// The engines this process runs: none until a module's capability lands (a test names its own).
pub(crate) fn process_engines(real: Arc<dyn Engines>) -> Arc<dyn Engines> {
    #[cfg(test)]
    if let Some(engines) = TEST_ENGINES.lock().ok().and_then(|g| g.clone()) {
        return engines;
    }
    real
}

/// The first of several engine sources that has the engine (a wasm calculator, a pure action).
pub struct FirstOf(pub Vec<Arc<dyn Engines>>);

impl Engines for FirstOf {
    fn engine<'a>(
        &'a self,
        tenant: kn_db::TenantId,
        engine: &'a Value,
        recorded: Option<&'a Value>,
    ) -> BoxFuture<'a, Option<Arc<dyn Engine>>> {
        Box::pin(async move {
            for source in &self.0 {
                if let Some(found) = source.engine(tenant, engine, recorded).await {
                    return Some(found);
                }
            }
            None
        })
    }
}

/// A test's engines, set before the service starts (one process per test under nextest).
#[cfg(test)]
pub(crate) static TEST_ENGINES: std::sync::Mutex<Option<Arc<dyn Engines>>> = std::sync::Mutex::new(None);
