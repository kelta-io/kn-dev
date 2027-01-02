//! `core.bulk-jobs.retention` (spec p6/09 C15, spec p3/04 C1, C3, C4). Its first step ends the
//! orphans C11 names, armed or not: a `QUEUED` or `RUNNING` job with no live queue job for longer
//! than twice `bulk.batch-timeout-seconds` becomes `FAILED` `ABANDONED` through the pipeline (its
//! rows deleted, `bulk-job.finished` written). Then the shared sweep deletes final jobs whose
//! `finishedAt` is older than `bulk.retention.max-age-days`; each delete takes the job's results
//! by their foreign key in the same statement. `matched` and `deleted` count jobs.

use std::sync::Arc;

use core_api::RecordsState;
use core_authz::RecordGate;
use core_jobs::retention::{Keys, Log, Retention, Table};
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantScope;
use kn_settings::Settings;

use super::progress::{self, End};
use super::{BATCH_KIND, BulkSettings, RETENTION_TYPE, store};

/// The window.
pub(crate) const MAX_AGE_KEY: &str = "bulk.retention.max-age-days";
/// Dry-run.
pub(crate) const DRY_RUN_KEY: &str = "bulk.retention.dry-run";

/// Final jobs that ended before the cutoff, oldest first (`bulk_job_finished`).
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM j.finished_at) * 1000000)::bigint, j.id FROM bulk_job j \
         WHERE j.tenant_id = $1 AND j.finished_at IS NOT NULL \
           AND j.status IN ('COMPLETED', 'FAILED', 'CANCELLED') \
           AND j.finished_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (j.finished_at, j.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY j.finished_at, j.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "bulk_job",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF j SKIP LOCKED"),
    // The results go with their job (`ON DELETE CASCADE`); one row per job deleted.
    delete: "DELETE FROM bulk_job WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
    extra: false,
}];

/// The bulk job log.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BulkJobsLog;

impl Log for BulkJobsLog {
    fn key(&self) -> &'static str {
        RETENTION_TYPE
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 90,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}

/// The type's handler: the orphan step, then the sweep.
pub(crate) struct BulkRetention {
    records: RecordsState<RecordGate>,
    settings: Settings,
    sweep: Retention<BulkJobsLog>,
}

impl BulkRetention {
    /// The handler over the record routes' state.
    pub(crate) fn new(records: RecordsState<RecordGate>) -> Arc<Self> {
        let sweep = Retention::new(records.db().clone(), records.settings().clone(), BulkJobsLog);
        let settings = records.settings().clone();
        Arc::new(Self {
            records,
            settings,
            sweep,
        })
    }

    /// Ends `tenant`'s orphans (C11) in one transaction; how many it ended.
    pub(crate) async fn end_orphans(&self, tenant: &TenantScope) -> Result<u64, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("bulk orphans: {e}"));
        let limits = BulkSettings::of(&self.settings, tenant.id()).await;
        let older_than = i64::try_from(limits.batch_timeout.as_secs().saturating_mul(2)).unwrap_or(i64::MAX);
        let mut tx = self
            .records
            .db()
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:bulk_jobs/retention"))
            .await
            .map_err(|e| transient(&e))?;
        let orphans = store::orphans(&mut tx, older_than, BATCH_KIND)
            .await
            .map_err(|e| transient(&e))?;
        let mut pending = Vec::new();
        for id in &orphans {
            let Some(row) = store::lock_job(&mut tx, *id).await.map_err(|e| transient(&e))? else {
                continue;
            };
            if super::hooks::is_final(Some(&row.status)) {
                continue;
            }
            let receipts = progress::write(&self.records, &mut tx, &row, 0, 0, &End::Failed("ABANDONED"))
                .await
                .map_err(|e| transient(&e))?;
            pending.extend(receipts);
        }
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| transient(&e))?;
        Ok(u64::try_from(orphans.len()).unwrap_or(0))
    }
}

impl TypeHandler for BulkRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let ended = self.end_orphans(run.tenant).await?;
            if ended > 0 {
                tracing::info!(tenant = %run.tenant.id(), ended, "bulk jobs: orphans ended ABANDONED");
            }
            let (bounds, extra) = self.sweep.bounds(run.tenant).await;
            // The shared output (spec p3/04 C3): the orphans are the log line's, not the output's.
            Ok(self.sweep.sweep(run.tenant, bounds, &extra).await?.output())
        }
        .boxed()
    }
}
