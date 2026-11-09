//! `core.job-runs.retention` (spec p3/01 C15; spec p3/04 C1, C3, C4, C6, C8): deletes final job
//! runs that ended before `jobs.log-retention.max-age-days`, keeping each scheduled job's newest
//! final run, so its `lastRunAt` and `lastStatus` stay true. A run that is not final is never
//! deleted.
//!
//! The window and dry-run are settings read at the run's start. The run takes oldest first, in
//! batches of `retention.batch-size`, at most `retention.max-batches`; each batch is its own short
//! `TenantTx` that selects ids through `job_run_finished` (`FOR UPDATE SKIP LOCKED`), deletes them
//! and commits. A dry run selects the same rows by keyset and deletes nothing. A delete publishes
//! no event and writes no version: the run's output is its record.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::{Db, TenantScope};
use kn_settings::Settings;
use serde_json::json;
use uuid::Uuid;

use crate::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};

/// The type's key.
pub const KEY: &str = "core.job-runs.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "jobs.log-retention.max-age-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "jobs.log-retention.dry-run";
/// Rows per batch (shared by every retention type).
pub const BATCH_SIZE_KEY: &str = "retention.batch-size";
/// Batches per run (shared by every retention type).
pub const MAX_BATCHES_KEY: &str = "retention.max-batches";

/// Final runs that ended before the cutoff (`$2`, microseconds), except each scheduled job's
/// newest final run, after the keyset `($3, $4)` (microseconds, id), oldest first. Timestamps
/// cross as whole microseconds, so the keyset is exact.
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
const SELECT: &str = select!();

/// [`SELECT`], locking what a deleting run takes.
const SELECT_LOCKED: &str = concat!(select!(), " FOR UPDATE OF r SKIP LOCKED");

/// The cutoff: the database's now less the window, in microseconds.
const CUTOFF: &str = "SELECT (extract(epoch FROM now() - make_interval(days => $1)) * 1000000)::bigint";

/// The handler.
pub struct JobRunRetention {
    db: Db,
    settings: Settings,
}

/// What one run of the sweep decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The window, in days.
    pub max_age_days: u64,
    /// Count only.
    pub dry_run: bool,
    /// Rows per batch.
    pub batch_size: u64,
    /// Batches per run.
    pub max_batches: u64,
}

impl JobRunRetention {
    /// The handler over `db`, reading `settings`.
    pub fn new(db: Db, settings: Settings) -> Self {
        Self { db, settings }
    }

    async fn bounds(&self, tenant: &TenantScope) -> Bounds {
        let platform = self.settings.platform();
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| platform.clone());
        Bounds {
            max_age_days: view.u64_or(MAX_AGE_KEY, 60).max(1),
            dry_run: view.get_or(DRY_RUN_KEY, true),
            batch_size: platform.u64_or(BATCH_SIZE_KEY, 1000).max(1),
            max_batches: platform.u64_or(MAX_BATCHES_KEY, 20).max(1),
        }
    }

    /// One sweep of `tenant`'s runs under `bounds`.
    pub async fn sweep(&self, tenant: &TenantScope, bounds: Bounds) -> Result<TypeOutput, kn_db::DbError> {
        let cutoff_us: i64 = {
            let mut tx = self.db.begin_tenant(tenant).await?;
            let cutoff = sqlx::query_scalar(CUTOFF)
                .bind(i32::try_from(bounds.max_age_days).unwrap_or(i32::MAX))
                .fetch_one(tx.conn())
                .await?;
            tx.commit().await?;
            cutoff
        };
        let cutoff = Timestamp::from_microsecond(cutoff_us).unwrap_or(Timestamp::UNIX_EPOCH);
        let limit = i64::try_from(bounds.batch_size).unwrap_or(1000);
        let mut matched: u64 = 0;
        let mut deleted: u64 = 0;
        // Before every row: the epoch less a millennium.
        let mut cursor: (i64, Uuid) = (-31_556_952_000_000_000, Uuid::nil());
        let mut remaining = false;
        for batch in 0..bounds.max_batches {
            let mut tx = self.db.begin_tenant(tenant).await?;
            let rows: Vec<(i64, Uuid)> = sqlx::query_as(if bounds.dry_run { SELECT } else { SELECT_LOCKED })
                .bind(tenant.id().as_uuid())
                .bind(cutoff_us)
                .bind(cursor.0)
                .bind(cursor.1)
                .bind(limit)
                .fetch_all(tx.conn())
                .await?;
            let count = u64::try_from(rows.len()).unwrap_or(0);
            matched += count;
            if !bounds.dry_run && !rows.is_empty() {
                let ids: Vec<Uuid> = rows.iter().map(|(_, id)| *id).collect();
                deleted += sqlx::query("DELETE FROM job_run WHERE tenant_id = $1 AND id = ANY($2)")
                    .bind(tenant.id().as_uuid())
                    .bind(&ids)
                    .execute(tx.conn())
                    .await?
                    .rows_affected();
            }
            tx.commit().await?;
            if let Some(last) = rows.last() {
                cursor = *last;
            }
            if count < bounds.batch_size {
                break;
            }
            if batch + 1 == bounds.max_batches {
                remaining = true;
            }
        }
        Ok(TypeOutput {
            output: json!({
                "dryRun": bounds.dry_run,
                "cutoff": cutoff.to_string(),
                "matched": matched,
                "deleted": deleted,
                "remaining": remaining,
            }),
            dry_run: Some(bounds.dry_run),
        })
    }
}

impl TypeHandler for JobRunRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let bounds = self.bounds(run.tenant).await;
            self.sweep(run.tenant, bounds)
                .await
                .map_err(|e| TypeFailure::Transient(format!("job run retention: {e}")))
        }
        .boxed()
    }
}
