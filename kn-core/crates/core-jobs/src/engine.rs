//! The engine a core process runs (spec p3/01 R3, R8, C12): the scheduler and the job workers,
//! their knobs read live from the settings.

use std::sync::Arc;
use std::time::Duration;

use core_tenancy::TenantRegistry;
use kn_config::Live;
use kn_db::{Db, TenantId};
use kn_jobs::{Handler, JobQueue, WorkerSettings, Workers};
use kn_settings::Settings;

use crate::catalog::RUN_KIND;
use crate::retention;
use crate::run::{RunHandler, TypeHandler};
use crate::scheduler::Scheduler;

/// The scheduler's background task.
pub const SCHEDULER_LABEL: &str = "job scheduler";
/// The workers' background task.
pub const WORKERS_LABEL: &str = "job workers";
/// Jobs one process runs at once.
pub const WORKERS_KEY: &str = "jobs.workers";
/// A claim's lease.
pub const LEASE_KEY: &str = "jobs.lease-seconds";
/// The idle poll.
pub const POLL_KEY: &str = "jobs.queue.poll-ms";
/// Jobs one tenant runs at once across the processes.
pub const PER_TENANT_KEY: &str = "jobs.max-concurrent-per-tenant";

/// What core's job types need beyond the database and the settings.
#[derive(Clone)]
pub struct Engines {
    /// Where the audit sweep writes its entry (spec p3/04 C10).
    pub audit_queue: kn_audit::AuditQueue,
    /// The quota keys whose period is a month: the quota catalog (spec p3/04 C13).
    pub monthly_quotas: Vec<String>,
    /// The caller of every module's jobs: natively or in the tenant's install (spec p4/04 C17;
    /// kn-dev spec p4/07 C21).
    pub module_jobs: Option<Arc<dyn crate::run::ModuleJobs>>,
    /// Job types of crates above this one: `job-types` keys and their engines (spec p3/03:
    /// `flow.run`; spec p3/15: `core.config-git.drift`).
    pub types: Vec<(&'static str, Arc<dyn TypeHandler>)>,
    /// Queue job kinds of crates above this one and their handlers (spec p3/03: the flow
    /// engine's `core.flow-step`; spec p3/15: `core.config-git.push`).
    pub handlers: Vec<(&'static str, Arc<dyn Handler>)>,
    /// Queue kinds whose ended context names other work (kn-dev spec p9/06 R4): `(kind, work,
    /// payload key)`, as `core_org_tree::hop::HopAudit::work` takes them.
    pub work: Vec<(&'static str, &'static str, &'static str)>,
}

/// The core's queue: `public.job_queue`.
pub fn queue() -> JobQueue {
    JobQueue::core()
}

/// The scheduler over `tenants`.
pub fn scheduler(db: Db, tenants: TenantRegistry, settings: Settings) -> Scheduler {
    Scheduler::new(db, Arc::new(tenants), settings, queue())
}

/// The workers, with every job type this core runs and the modules' through their caller.
pub fn workers(db: Db, tenants: TenantRegistry, settings: Settings, engines: Engines) -> Workers {
    workers_with(db, tenants, settings, queue(), engines)
}

/// [`workers`] on `queue`, whose [`JobQueue::wake`] the handlers that enqueue may call (spec
/// p3/03: the flow engine shares its queue with the workers).
pub fn workers_with(db: Db, tenants: TenantRegistry, settings: Settings, queue: JobQueue, engines: Engines) -> Workers {
    let live = settings.live_platform();
    let knobs = Live::from_fn(move || {
        let view = live.get();
        WorkerSettings {
            workers: usize::try_from(view.u64_or(WORKERS_KEY, 4).clamp(1, 64)).unwrap_or(4),
            lease: Duration::from_secs(view.u64_or(LEASE_KEY, 60).clamp(15, 600)),
            poll: Duration::from_millis(view.u64_or(POLL_KEY, 1000).clamp(100, 60_000)),
        }
    });
    let limits = {
        let settings = settings.clone();
        move |tenant: TenantId| {
            let view = settings.cached_tenant(tenant).unwrap_or_else(|| settings.platform());
            u32::try_from(view.u64_or(PER_TENANT_KEY, 2).clamp(1, 64)).unwrap_or(2)
        }
    };
    let scopes = move |tenant: TenantId| tenants.get(tenant).map(|t| t.scope());
    let mut runs = RunHandler::new(db.clone(), settings.clone());
    if let Some(module_jobs) = engines.module_jobs {
        runs = runs.with_module_jobs(module_jobs);
    }
    for (key, handler) in retention::handlers(&db, &settings, engines.audit_queue.clone(), engines.monthly_quotas) {
        runs = runs.with_type(key, handler);
    }
    for (key, handler) in engines.types {
        runs = runs.with_type(key, handler);
    }
    // Kn-dev spec p9/06 R3: every job's first transaction runs the hop check before its handler.
    let builder = Workers::builder(db, queue, knobs, Arc::new(scopes), Arc::new(limits))
        .context_check(Arc::new(engines.work.iter().fold(
            core_org_tree::hop::HopAudit::new(engines.audit_queue.clone()),
            |audit, (kind, name, key)| audit.work(kind, name, key),
        )))
        .handle(RUN_KIND, Arc::new(runs));
    engines
        .handlers
        .into_iter()
        .fold(builder, |builder, (kind, handler)| builder.handle(kind, handler))
        .build()
}
