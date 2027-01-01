//! `core.reports.retention` (kn-dev spec p11/02 R7, R28, R32): deletes runs older than
//! `reports.runs.retention-days`, and each kept result, draft, summary and file (p11/05 R15) once its
//! time is over; the runs of schedules with them (p11/06 R12). A waiting or running run stays.

use std::sync::Arc;
use std::time::Duration;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::Db;
use kn_settings::Settings;
use serde_json::json;

/// The job type.
pub(crate) const RETENTION_TYPE: &str = "core.reports.retention";
const DAYS: &str = "reports.runs.retention-days";
/// The rows one statement takes, and the statements one run makes of each kind.
const BATCH: i64 = 1000;
const ROUNDS: usize = 100;

/// Results first: a run's delete takes its result with it, and an expired one goes either way.
const EXPIRED: &str = "DELETE FROM report_run_result WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_run_result WHERE tenant_id = $1 AND expires_at <= $2::text::timestamptz LIMIT $3)";
const OLD: &str = "DELETE FROM report_run WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_run WHERE tenant_id = $1 AND created_at < $2::text::timestamptz \
         AND status NOT IN ('queued', 'running') LIMIT $3)";

/// Drafts, and summaries that did not go with their run.
const DRAFTS: &str = "DELETE FROM report_draft WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_draft WHERE tenant_id = $1 AND expires_at <= $2::text::timestamptz LIMIT $3)";
const SUMMARIES: &str = "DELETE FROM report_summary WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_summary WHERE tenant_id = $1 AND expires_at <= $2::text::timestamptz LIMIT $3)";

/// Files, and the empty rows of deleted ones.
const FILES: &str = "DELETE FROM report_file WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_file WHERE tenant_id = $1 AND expires_at <= $2::text::timestamptz LIMIT $3)";

/// What a message held (p11/06 R9), and a schedule's runs with their deliveries.
const PARTS: &str = "DELETE FROM report_delivery_part WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_delivery_part WHERE tenant_id = $1 AND expires_at <= $2::text::timestamptz LIMIT $3)";
const DELIVERED: &str = "DELETE FROM report_schedule_run WHERE tenant_id = $1 AND id IN \
     (SELECT id FROM report_schedule_run WHERE tenant_id = $1 AND created_at < $2::text::timestamptz \
         AND NOT going LIMIT $3)";

/// The type's handler.
pub(crate) struct ReportsRetention {
    db: Db,
    settings: Settings,
}

impl ReportsRetention {
    /// The handler over the process's database and settings.
    pub(crate) fn new(db: Db, settings: Settings) -> Arc<Self> {
        Arc::new(Self { db, settings })
    }

    async fn sweep(&self, run: &TypeRun<'_>) -> Result<TypeOutput, Box<dyn std::error::Error + Send + Sync>> {
        let view = self.settings.tenant(run.tenant.id()).await?;
        let now = Timestamp::now();
        let age = Duration::from_secs(view.u64_or(DAYS, 90).saturating_mul(86_400));
        let cutoff = now.checked_sub(age)?;
        let (mut deleted, mut remaining) = (0, false);
        for (sql, before) in [
            (EXPIRED, now),
            (DRAFTS, now),
            (SUMMARIES, now),
            (FILES, now),
            (PARTS, now),
            (OLD, cutoff),
            (DELIVERED, cutoff),
        ] {
            let mut more = true;
            for _ in 0..ROUNDS {
                let binding = kn_db::NodeBinding::root("kn-core:reports/retention");
                let mut tx = self.db.begin_tenant(run.tenant, binding).await?;
                let gone = sqlx::query(sql)
                    .bind(tx.tenant().as_uuid())
                    .bind(before.to_string())
                    .bind(BATCH)
                    .execute(tx.conn())
                    .await?
                    .rows_affected();
                tx.commit().await?;
                deleted += gone;
                more = gone >= BATCH.unsigned_abs();
                if !more {
                    break;
                }
            }
            remaining |= more;
        }
        Ok(TypeOutput {
            output: json!({
                "dryRun": false,
                "cutoff": cutoff.to_string(),
                "matched": deleted,
                "deleted": deleted,
                "remaining": remaining,
            }),
            dry_run: Some(false),
        })
    }
}

impl TypeHandler for ReportsRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            self.sweep(&run)
                .await
                .map_err(|error| TypeFailure::Transient(format!("reports retention: {error}")))
        }
        .boxed()
    }
}
