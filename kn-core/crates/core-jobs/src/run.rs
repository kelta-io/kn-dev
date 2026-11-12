//! The run handler (spec p3/01 R8, C10–C13): the queue job `core.job-run` takes one `job-runs` row
//! from `QUEUED` to a final status. A run is read, checked and marked `RUNNING` in one
//! `TenantTx`; its type's handler runs under the queue's timeout; the outcome, the scheduled job's
//! `lastRunAt` / `lastStatus` and the queue job's end commit together. A type owned by a module
//! runs in the module: through the job port when one reaches it (spec p3/04 C15,
//! [`crate::module_port`]), else by calling the tenant's install ([`ModuleJobs`], spec p4/04 C17).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::catalog;
use crate::module_port::ModulePort;

/// The ceiling on a run's output, as compact JSON (C13).
pub const MAX_OUTPUT_KEY: &str = "jobs.run.max-output-bytes";
/// The ceiling on a run's timeout (C11).
pub const MAX_TIMEOUT_KEY: &str = "jobs.max-timeout-seconds";

/// What a type's handler gets for one run.
pub struct TypeRun<'a> {
    /// The run's tenant: every transaction of the run binds it.
    pub tenant: &'a TenantScope,
    /// The `job-runs` row.
    pub run_id: Uuid,
    /// The scheduled job's parameters, checked against the type's schema.
    pub parameters: &'a Value,
    /// The scheduled job's `runAs` email: the user a `runsAs: user` type acts as (spec p3/03 C16).
    pub run_as: Option<&'a str>,
    /// The slot the run is for.
    pub due_at: jiff::Timestamp,
    /// When the queue gives up on this attempt: its start plus the run's timeout (rule 8).
    pub deadline: tokio::time::Instant,
    /// The queue job's attempt, from 1.
    pub attempt: u32,
}

/// A run that worked.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeOutput {
    /// The type's summary, per its `outputSchema`.
    pub output: Value,
    /// Whether the run changed nothing.
    pub dry_run: Option<bool>,
}

/// A run that did not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeFailure {
    /// Worth another attempt (the type's `retry`).
    Transient(String),
    /// Final: `FAILED` `HANDLER_FAILED`.
    Failed(String),
    /// Final: `FAILED` with one of the run's other codes (`TARGET_MISSING`, `TARGET_INACTIVE`,
    /// `PARAMETERS_INVALID`).
    Refused {
        /// The run's `errorCode`.
        code: &'static str,
        /// The run's `errorDetail`.
        detail: String,
    },
    /// Final and not a failure: the run ends `SKIPPED` with `reason`, as a slot the scheduler
    /// skipped does, and is never retried (spec p4/04 C18).
    Skipped {
        /// The run's `reason`.
        reason: &'static str,
    },
}

/// The caller of a module's job in the tenant's install of it (spec p4/04 C17): what runs a
/// `module:<id>` type no core handler and no port takes.
pub trait ModuleJobs: Send + Sync {
    /// One attempt of `run`, of type `job_type`, in the tenant's install of `module`.
    fn run<'a>(
        &'a self,
        module: &'a str,
        job_type: &'a str,
        run: TypeRun<'a>,
    ) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>>;
}

/// The engine of one job type.
pub trait TypeHandler: Send + Sync {
    /// One attempt.
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>>;

    /// Whether a run that worked only started its work: the run stays `RUNNING`, holds no
    /// worker, and its type ends it with [`finish`] (spec p3/03 C16: `flow.run` ends with its
    /// flow run). Its output is then ignored.
    fn detached(&self) -> bool {
        false
    }
}

/// The `core.job-run` handler.
pub struct RunHandler {
    db: Db,
    settings: Settings,
    dispatch: Dispatch,
}

/// Who runs each type: core's handlers by key, the port, and the caller of a tenant's install.
struct Dispatch {
    types: HashMap<String, Arc<dyn TypeHandler>>,
    modules: ModulePort,
    module_jobs: Option<Arc<dyn ModuleJobs>>,
}

impl Dispatch {
    /// The engine of `ty`: core's; else, for a module's type, the port when it reaches the module
    /// (spec p3/04 C15), else the tenant's install of it (spec p4/04 C17).
    fn engine(&self, ty: &catalog::JobType) -> Option<Engine> {
        if let Some(handler) = self.types.get(&ty.key) {
            return Some(Engine::Core(handler.clone()));
        }
        let module = ty.module()?;
        if self.modules.reaches(module) {
            return Some(Engine::Module(module.to_owned()));
        }
        self.module_jobs
            .clone()
            .map(|jobs| Engine::Install(jobs, module.to_owned()))
    }
}

/// A run as its handler reads it.
struct Loaded {
    status: String,
    job_type: String,
    parameters: Value,
    run_as: Option<String>,
    due_at: jiff::Timestamp,
}

/// Who runs a type: core's engine, a module through the port, or the tenant's install of a
/// module.
enum Engine {
    Core(Arc<dyn TypeHandler>),
    Module(String),
    Install(Arc<dyn ModuleJobs>, String),
}

impl RunHandler {
    /// The handler, with no job type yet.
    pub fn new(db: Db, settings: Settings) -> Self {
        Self {
            db,
            settings,
            dispatch: Dispatch {
                types: HashMap::new(),
                modules: ModulePort::none(),
                module_jobs: None,
            },
        }
    }

    /// Runs the type `key` with `handler`.
    #[must_use]
    pub fn with_type(mut self, key: &str, handler: Arc<dyn TypeHandler>) -> Self {
        self.dispatch.types.insert(key.to_owned(), handler);
        self
    }

    /// Runs every `module:<id>` type of a module `modules` reaches through the job port.
    #[must_use]
    pub fn with_modules(mut self, modules: ModulePort) -> Self {
        self.dispatch.modules = modules;
        self
    }

    /// Runs every other `module:<id>` type by calling the tenant's install of the module (spec
    /// p4/04 C17).
    #[must_use]
    pub fn with_module_jobs(mut self, module_jobs: Arc<dyn ModuleJobs>) -> Self {
        self.dispatch.module_jobs = Some(module_jobs);
        self
    }

    fn run_id(job: &Job) -> Option<Uuid> {
        job.payload
            .get("runId")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, kn_jobs::JobError> {
        let deadline = tokio::time::Instant::now() + job.policy.timeout;
        let Some(run_id) = Self::run_id(job) else {
            tracing::warn!(job = %job.id, "a job-run queue job without a runId");
            return Ok(Outcome::Done);
        };
        let tenant = job.tenant.id();
        let mut tx = self.db.begin_tenant(&job.tenant).await?;
        let Some(run) = load(&mut tx, run_id).await? else {
            // Deleted with its scheduled job.
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        if is_final(&run.status) {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        }
        let ty = catalog::find(tx.conn(), tenant, &run.job_type).await?;
        let Some((ty, engine)) = ty.and_then(|ty| self.dispatch.engine(&ty).map(|e| (ty, e))) else {
            let detail = format!("job type {} is not in the catalog or has no engine", run.job_type);
            finish(&mut tx, run_id, Finish::failed("TARGET_MISSING", &detail)).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        if let Err(problem) = catalog::check_parameters(&ty.parameters_schema, &run.parameters) {
            finish(&mut tx, run_id, Finish::failed("PARAMETERS_INVALID", &problem)).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        }
        sqlx::query(
            "UPDATE job_run SET status = 'RUNNING', started_at = COALESCE(started_at, now()), attempts = $3, \
                                updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant.as_uuid())
        .bind(run_id)
        .bind(i32::try_from(job.attempt).unwrap_or(i32::MAX))
        .execute(tx.conn())
        .await?;
        tx.commit().await?;

        let type_run = TypeRun {
            tenant: &job.tenant,
            run_id,
            parameters: &run.parameters,
            run_as: run.run_as.as_deref(),
            due_at: run.due_at,
            deadline,
            attempt: job.attempt.max(1),
        };
        let detached = matches!(&engine, Engine::Core(handler) if handler.detached());
        let result = match engine {
            Engine::Core(handler) => handler.run(type_run).await,
            Engine::Module(module) => self.dispatch.modules.run(&module, &ty.key, type_run).await,
            Engine::Install(jobs, module) => jobs.run(&module, &ty.key, type_run).await,
        };
        match result {
            Ok(_) if detached => {
                let mut tx = self.db.begin_tenant(&job.tenant).await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                Ok(Outcome::Done)
            }
            Ok(done) => {
                let limit = self.output_limit(&job.tenant).await;
                let output = capped(done.output, limit);
                let mut tx = self.db.begin_tenant(&job.tenant).await?;
                finish(
                    &mut tx,
                    run_id,
                    Finish {
                        status: "SUCCEEDED",
                        error_code: None,
                        error_detail: None,
                        output: Some(output),
                        dry_run: done.dry_run,
                    },
                )
                .await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                Ok(Outcome::Done)
            }
            Err(TypeFailure::Transient(error)) => Ok(Outcome::Retry(error)),
            Err(TypeFailure::Failed(error)) => {
                let mut tx = self.db.begin_tenant(&job.tenant).await?;
                finish(&mut tx, run_id, Finish::failed("HANDLER_FAILED", &error)).await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                Ok(Outcome::Done)
            }
            Err(TypeFailure::Refused { code, detail }) => {
                let mut tx = self.db.begin_tenant(&job.tenant).await?;
                finish(&mut tx, run_id, Finish::failed(code, &detail)).await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                Ok(Outcome::Done)
            }
            Err(TypeFailure::Skipped { reason }) => {
                let mut tx = self.db.begin_tenant(&job.tenant).await?;
                skip(&mut tx, run_id, reason).await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                Ok(Outcome::Done)
            }
        }
    }

    async fn output_limit(&self, tenant: &TenantScope) -> usize {
        let platform = self.settings.platform().u64_or(MAX_OUTPUT_KEY, 4096);
        let limit = match self.settings.tenant(tenant.id()).await {
            Ok(view) => view.u64_or(MAX_OUTPUT_KEY, platform),
            Err(_) => platform,
        };
        usize::try_from(limit).unwrap_or(4096)
    }
}

impl Handler for RunHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        async move {
            match self.attempt(job).await {
                Ok(outcome) => outcome,
                Err(e) => Outcome::Retry(format!("the run could not be recorded: {e}")),
            }
        }
        .boxed()
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        async move {
            let Some(run_id) = Self::run_id(job) else { return Ok(()) };
            let (code, detail) = match &why {
                GiveUp::TimedOut => (
                    "TIMEOUT",
                    format!("the run passed its timeout of {} s", job.policy.timeout.as_secs()),
                ),
                GiveUp::Exhausted(error) => ("HANDLER_FAILED", error.clone()),
                GiveUp::Abandoned => (
                    "ABANDONED",
                    format!("the run's process stopped on attempt {}", job.policy.max_attempts),
                ),
            };
            sqlx::query("UPDATE job_run SET attempts = $3 WHERE tenant_id = $1 AND id = $2")
                .bind(job.tenant.id().as_uuid())
                .bind(run_id)
                .bind(i32::try_from(job.attempt.min(job.policy.max_attempts)).unwrap_or(i32::MAX))
                .execute(tx.conn())
                .await?;
            finish(tx, run_id, Finish::failed(code, &detail)).await?;
            Ok(())
        }
        .boxed()
    }
}

fn is_final(status: &str) -> bool {
    matches!(status, "SUCCEEDED" | "FAILED" | "SKIPPED" | "CANCELLED")
}

/// A run's row: status, type, parameters, `runAs`, and its slot in microseconds.
type LoadedRow = (String, String, Option<Value>, Option<String>, i64);

async fn load(tx: &mut TenantTx<'_>, run_id: Uuid) -> Result<Option<Loaded>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<LoadedRow> = sqlx::query_as(
        "SELECT r.status, r.job_type, s.parameters, s.run_as, (extract(epoch FROM r.due_at) * 1000000)::bigint FROM job_run r \
         LEFT JOIN scheduled_job s ON s.tenant_id = r.tenant_id AND s.id = r.scheduled_job_id \
         WHERE r.tenant_id = $1 AND r.id = $2 FOR UPDATE OF r",
    )
    .bind(tenant)
    .bind(run_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(status, job_type, parameters, run_as, due_us)| Loaded {
        status,
        job_type,
        parameters: parameters.unwrap_or_else(|| json!({})),
        run_as,
        due_at: jiff::Timestamp::from_microsecond(due_us).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
    }))
}

/// A run's final state.
pub struct Finish<'a> {
    /// `SUCCEEDED`, `FAILED`, `SKIPPED` or `CANCELLED`.
    pub status: &'static str,
    /// Why it failed.
    pub error_code: Option<&'static str>,
    /// The failure, in a sentence (cut to 1000 characters).
    pub error_detail: Option<&'a str>,
    /// The type's summary.
    pub output: Option<Value>,
    /// Whether the run changed nothing.
    pub dry_run: Option<bool>,
}

impl<'a> Finish<'a> {
    /// `SKIPPED`: the reason is the run's own.
    pub(crate) fn skipped() -> Self {
        Self {
            status: "SKIPPED",
            error_code: None,
            error_detail: None,
            output: None,
            dry_run: None,
        }
    }

    /// `FAILED` with `code`.
    pub fn failed(code: &'static str, detail: &'a str) -> Self {
        Self {
            status: "FAILED",
            error_code: Some(code),
            error_detail: Some(detail),
            output: None,
            dry_run: None,
        }
    }
}

/// Ends run `run_id` and records it on its scheduled job, in `tx`. A run already final is left
/// as it is.
pub async fn finish(tx: &mut TenantTx<'_>, run_id: Uuid, end: Finish<'_>) -> Result<(), sqlx::Error> {
    let detail = end.error_detail.map(|d| d.chars().take(1000).collect::<String>());
    sqlx::query(
        "WITH r AS ( \
            UPDATE job_run SET status = $3, error_code = $4, error_detail = $5, output = $6, dry_run = $7, \
                   started_at = COALESCE(started_at, now()), finished_at = now(), \
                   duration_ms = (extract(epoch FROM now() - COALESCE(started_at, now())) * 1000)::integer, \
                   updated_at = now() \
            WHERE tenant_id = $1 AND id = $2 AND status IN ('QUEUED', 'RUNNING') \
            RETURNING scheduled_job_id, finished_at, status) \
         UPDATE scheduled_job s SET last_run_at = r.finished_at, last_status = r.status \
         FROM r WHERE s.tenant_id = $1 AND s.id = r.scheduled_job_id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run_id)
    .bind(end.status)
    .bind(end.error_code)
    .bind(detail)
    .bind(end.output)
    .bind(end.dry_run)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Ends run `run_id` `SKIPPED` with `reason`, in `tx`: the row a slot the scheduler skipped gets.
/// A run already final is left as it is.
pub(crate) async fn skip(tx: &mut TenantTx<'_>, run_id: Uuid, reason: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE job_run SET reason = $3 WHERE tenant_id = $1 AND id = $2 AND status IN ('QUEUED', 'RUNNING')")
        .bind(tx.tenant().as_uuid())
        .bind(run_id)
        .bind(reason)
        .execute(tx.conn())
        .await?;
    finish(tx, run_id, Finish::skipped()).await
}

/// `output`, or a note of its size when it is larger than `limit` bytes as compact JSON (C13).
pub(crate) fn capped(output: Value, limit: usize) -> Value {
    let bytes = output.to_string().len();
    if bytes <= limit {
        output
    } else {
        json!({ "truncated": true, "bytes": bytes, "limit": limit })
    }
}

/// How long a run may take at most, for `tenant` (C11).
pub(crate) async fn timeout_ceiling(settings: &Settings, tenant: kn_db::TenantId) -> Duration {
    let platform = settings.platform().u64_or(MAX_TIMEOUT_KEY, 3600);
    let seconds = match settings.tenant(tenant).await {
        Ok(view) => view.u64_or(MAX_TIMEOUT_KEY, platform),
        Err(_) => platform,
    };
    Duration::from_secs(seconds.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl TypeHandler for Fixed {
        fn run<'a>(&'a self, _: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
            async { Err(TypeFailure::Failed("unused".to_owned())) }.boxed()
        }
    }

    impl ModuleJobs for Fixed {
        fn run<'a>(&'a self, _: &'a str, _: &'a str, _: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
            async { Err(TypeFailure::Failed("unused".to_owned())) }.boxed()
        }
    }

    fn ty(key: &str, owner: &str) -> catalog::JobType {
        catalog::JobType {
            key: key.to_owned(),
            owner: owner.to_owned(),
            scopes: vec!["tenant".to_owned()],
            runs_as: catalog::RunsAs::System,
            parameters_schema: json!({}),
            timeout: Duration::from_secs(60),
            max_attempts: 1,
            backoff: Duration::from_secs(1),
        }
    }

    fn which(engine: Option<Engine>) -> &'static str {
        match engine {
            Some(Engine::Core(_)) => "core",
            Some(Engine::Module(_)) => "port",
            Some(Engine::Install(..)) => "install",
            None => "none",
        }
    }

    /// Spec p4/04 C17: a module's type runs in core's own handler when one is registered, else
    /// through the port when it reaches the module, else in the tenant's install; without either
    /// it has no engine (`TARGET_MISSING`). A core type never goes to a module.
    #[test]
    fn a_module_type_prefers_its_port_then_its_install() {
        let port = || {
            ModulePort::new(
                kn_config::Secret::new("token".to_owned()),
                [("ported".to_owned(), url::Url::parse("http://127.0.0.1:9").unwrap())],
            )
        };
        let bare = Dispatch {
            types: HashMap::new(),
            modules: port(),
            module_jobs: None,
        };
        assert_eq!(which(bare.engine(&ty("ported.sweep", "module:ported"))), "port");
        assert_eq!(which(bare.engine(&ty("other.sync", "module:other"))), "none");

        let own: Arc<dyn TypeHandler> = Arc::new(Fixed);
        let full = Dispatch {
            types: HashMap::from([("ported.own".to_owned(), own)]),
            modules: port(),
            module_jobs: Some(Arc::new(Fixed)),
        };
        assert_eq!(which(full.engine(&ty("ported.own", "module:ported"))), "core");
        assert_eq!(which(full.engine(&ty("ported.sweep", "module:ported"))), "port");
        assert_eq!(which(full.engine(&ty("other.sync", "module:other"))), "install");
        assert_eq!(which(full.engine(&ty("core.sweep", "core"))), "none");
    }

    #[test]
    fn output_over_the_limit_becomes_a_note() {
        let small = json!({"matched": 1});
        assert_eq!(capped(small.clone(), 4096), small);
        let big = json!({"x": "a".repeat(300)});
        assert_eq!(capped(big, 256), json!({"truncated": true, "bytes": 308, "limit": 256}));
    }
}
