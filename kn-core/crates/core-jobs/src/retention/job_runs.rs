//! `core.job-runs.retention` (spec p3/01 C15; spec p3/04 C1, C8): deletes final job runs that
//! ended before `jobs.log-retention.max-age-days`, keeping each scheduled job's newest final run,
//! so its `lastRunAt` and `lastStatus` stay true. A run that is not final is never deleted. The
//! select goes through `job_run_finished`.

use super::{Keys, Log, Table};

/// The type's key.
pub const KEY: &str = "core.job-runs.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "jobs.log-retention.max-age-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "jobs.log-retention.dry-run";

/// Final runs that ended before the cutoff, except each scheduled job's newest final run.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM r.finished_at) * 1000000)::bigint, r.id FROM job_run r \
         WHERE r.tenant_id = $1 AND r.finished_at IS NOT NULL \
           AND r.finished_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND r.status IN ('SUCCEEDED', 'FAILED', 'SKIPPED', 'CANCELLED') \
           AND (r.finished_at, r.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
           AND EXISTS (SELECT 1 FROM job_run n \
                       WHERE n.tenant_id = r.tenant_id AND n.scheduled_job_id = r.scheduled_job_id \
                         AND n.finished_at IS NOT NULL AND (n.finished_at, n.id) > (r.finished_at, r.id)) \
         ORDER BY r.finished_at, r.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "job_run",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF r SKIP LOCKED"),
    delete: "DELETE FROM job_run WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
    extra: false,
}];

/// The job run log.
#[derive(Clone, Copy, Debug, Default)]
pub struct JobRuns;

impl Log for JobRuns {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 60,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
