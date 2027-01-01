//! Jobs and schedules (kn-dev spec p3/01).
//!
//! - [`cron`]: the 5-field cron dialect and its slots in an IANA zone (C4, C5).
//! - [`catalog`]: the `job-types` catalog as the scheduler and the runs read it (C2, C16).
//! - [`hooks`]: the `scheduled-jobs` rules (cron, zone, type, timeout, `runAs`, the next slot) and
//!   the `job-runs` rules (run now, overlap, no edits or deletes) (C3–C11, C16, C17).
//! - [`clock`]: which slots of a row are due, for every table with a cron (kn-dev spec p11/06 R5).
//! - [`scheduler`]: turns due slots into runs and queue jobs, one `TenantTx` per tenant (R3–R7,
//!   C6, C7).
//! - [`run`]: the `core.job-run` queue handler: a run from `QUEUED` to its final status, under the
//!   type's timeout and retry (R8, C10–C13).
//! - [`engine`]: the scheduler and the workers a core process runs, their knobs read live.
//! - [`retention`]: the retention job types, one per growing log (C15; spec p3/04).

pub mod calendar_rescan;
pub mod catalog;
pub mod clock;
pub mod cron;
pub mod engine;
pub mod hooks;
pub mod retention;
pub mod run;
pub mod scheduler;

pub use catalog::{JOB_RUNS, JOB_TYPES, JobType, RUN_KIND, RunsAs, SCHEDULED_JOBS};
pub use run::{ModuleJobs, RunHandler, TypeFailure, TypeHandler, TypeOutput, TypeRun};
pub use scheduler::Scheduler;
