//! The retention jobs of the channels (kn-dev spec p10/13 R34, R48): `kn-notify.inbox.retention`
//! deletes inbox rows older than the window and, per user, beyond the newest `max-per-user`;
//! `kn-notify.deliveries.retention` deletes terminal channel deliveries older than its window.
//! Both are dry-run (count only) until armed, bounded in batches per run like the mail log's.

use kn_db::{Db, TenantScope};
use serde_json::Value;
use sqlx::Row as _;

use crate::retention::{Bounds, Summary, cutoff};

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

/// The job type of the inbox's.
pub const INBOX_JOB_TYPE: &str = "kn-notify.inbox.retention";
/// The job type of the deliveries'.
pub const DELIVERIES_JOB_TYPE: &str = "kn-notify.deliveries.retention";
/// The inbox job's key in the manifest and route.
pub const INBOX_JOB_KEY: &str = "inbox.retention";
/// The deliveries job's key.
pub const DELIVERIES_JOB_KEY: &str = "deliveries.retention";

/// Which job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The inbox's.
    Inbox,
    /// The channel deliveries'.
    Deliveries,
}

impl Kind {
    /// The route-and-manifest key.
    pub fn key(self) -> &'static str {
        match self {
            Self::Inbox => INBOX_JOB_KEY,
            Self::Deliveries => DELIVERIES_JOB_KEY,
        }
    }
}

/// The run's bounds: this job's window and dry-run, and the platform's batch bounds.
pub fn bounds(
    kind: Kind,
    tenant: &crate::settings::Values,
    platform: &crate::settings::Values,
) -> (Bounds, u64) {
    let (batch_size, max_batches) = platform.retention_bounds();
    match kind {
        Kind::Inbox => {
            let (days, per_user, dry_run) = tenant.inbox_retention();
            (
                Bounds {
                    max_age_days: days,
                    dry_run,
                    batch_size,
                    max_batches,
                },
                per_user,
            )
        }
        Kind::Deliveries => {
            let (days, dry_run) = tenant.deliveries_retention();
            (
                Bounds {
                    max_age_days: days,
                    dry_run,
                    batch_size,
                    max_batches,
                },
                0,
            )
        }
    }
}

/// One run for the tenant of `scope`, due at `due`.
pub async fn sweep(
    db: &Db,
    scope: &TenantScope,
    kind: Kind,
    bounds: Bounds,
    per_user: u64,
    due: jiff::Timestamp,
) -> Result<Summary, Error> {
    let at = cutoff(due, bounds.max_age_days);
    let (inbox, job) = match kind {
        Kind::Inbox => (true, INBOX_JOB_TYPE),
        Kind::Deliveries => (false, DELIVERIES_JOB_TYPE),
    };
    let per_user = i64::try_from(per_user).unwrap_or(i64::MAX);
    let limit = i64::try_from(bounds.batch_size).unwrap_or(1000);
    // One statement per job and mode, all static: the pick, then the count or the delete.
    let sql: &'static str = match (inbox, bounds.dry_run) {
        (true, true) => {
            "SELECT count(*) FROM (SELECT id, created_at, row_number() OVER (PARTITION BY recipient_id ORDER BY created_at DESC, id DESC) AS rn FROM public.notification WHERE tenant_id=$1) t WHERE t.created_at < to_timestamp($2::bigint / 1000000.0) OR t.rn > $3"
        }
        (true, false) => {
            "WITH gone AS (DELETE FROM public.notification WHERE tenant_id=$1 AND id IN (SELECT id FROM (SELECT id, created_at, row_number() OVER (PARTITION BY recipient_id ORDER BY created_at DESC, id DESC) AS rn FROM public.notification WHERE tenant_id=$1) t WHERE t.created_at < to_timestamp($2::bigint / 1000000.0) OR t.rn > $3 LIMIT $4) RETURNING 1) SELECT count(*) FROM gone"
        }
        (false, true) => {
            "SELECT count(*) FROM notify.channel_message WHERE tenant_id=$1 AND created_at < to_timestamp($2::bigint / 1000000.0) AND $3::bigint IS NOT NULL AND status IN ('SENT','DELIVERED','FAILED','BOUNCED','SUPPRESSED','SKIPPED')"
        }
        (false, false) => {
            "WITH gone AS (DELETE FROM notify.channel_message WHERE tenant_id=$1 AND id IN (SELECT id FROM notify.channel_message WHERE tenant_id=$1 AND created_at < to_timestamp($2::bigint / 1000000.0) AND $3::bigint IS NOT NULL AND status IN ('SENT','DELIVERED','FAILED','BOUNCED','SUPPRESSED','SKIPPED') LIMIT $4) RETURNING 1) SELECT count(*) FROM gone"
        }
    };
    let mut summary = Summary {
        bounds,
        cutoff: at,
        matched: 0,
        deleted: 0,
        remaining: false,
    };
    let mut full = 0;
    for _ in 0..bounds.max_batches {
        let mut tx = db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-notify:retention"))
            .await
            .map_err(|_| Error::Integrity)?;
        let row = sqlx::query(sql)
            .bind(scope.id().as_uuid())
            .bind(at.as_microsecond())
            .bind(per_user)
            .bind(limit)
            .fetch_one(tx.conn())
            .await?;
        let count = u64::try_from(row.try_get::<i64, _>(0)?).unwrap_or(0);
        tx.commit().await.map_err(|_| Error::Integrity)?;
        summary.matched += count;
        if bounds.dry_run {
            // A dry run counts the whole match once and deletes nothing.
            break;
        }
        summary.deleted += count;
        if count < bounds.batch_size {
            break;
        }
        full += 1;
    }
    summary.remaining = full == bounds.max_batches && !bounds.dry_run;
    crate::metrics::retention(job, summary.matched, summary.deleted);
    Ok(summary)
}

/// The job's `output` (the shared retention output).
pub fn output(summary: &Summary) -> Value {
    summary.output()
}
