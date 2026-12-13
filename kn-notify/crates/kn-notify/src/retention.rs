//! `notify.email-log.retention` (kn-dev spec p3/04 C14): deletes the tenant's email-log rows whose
//! delivery ended (`SENT`, `FAILED`, `SUPPRESSED`: kn-dev spec p5/13 C4) and that were created before
//! `notify.log-retention.max-age-days`; `QUEUED` and `SENDING` rows are delivery work and stay.
//! It runs like core's retention types (C4): oldest first, in batches of `retention.batch-size`,
//! at most `retention.max-batches`, each batch its own `TenantTx` that selects ids through
//! `email_message_ended` (`FOR UPDATE SKIP LOCKED` when armed), deletes them and commits. A dry
//! run selects the same rows and deletes nothing; no statement counts the table. A delete
//! publishes nothing. The answer is the shared output, kn-protocol `retention-output.v1`. The
//! cutoff is the call's `dueAt` less the window, so every attempt of one run (one
//! `Idempotency-Key`) has the same cutoff, whenever it arrives.
use crate::{settings::Values, store::Error};
use kn_db::{Db, TenantScope};
use serde_json::{Value, json};
use uuid::Uuid;
/// The module's one job type.
pub const JOB_TYPE: &str = "kn-notify.email-log.retention";
/// Before every row: the epoch less a millennium, in microseconds.
const BEFORE_EVERY_ROW: i64 = -31_556_952_000_000_000;
/// `(created_at in microseconds, id)` of ended rows before the cutoff `$2`, after the keyset
/// `($3, $4)`, oldest first, at most `$5`.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM m.created_at) * 1000000)::bigint, m.id FROM notify.email_message m \
         WHERE m.tenant_id = $1 AND m.status IN ('SENT','FAILED','SUPPRESSED') \
           AND m.created_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (m.created_at, m.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY m.created_at, m.id LIMIT $5"
    };
}
/// The dry run's select.
pub const SELECT: &str = select!();
/// The armed run's select.
pub const SELECT_LOCKED: &str = concat!(select!(), " FOR UPDATE OF m SKIP LOCKED");
/// Deletes the batch; a row whose status changed since stays.
pub const DELETE: &str = "DELETE FROM notify.email_message \
     WHERE tenant_id = $1 AND id = ANY($2) AND status IN ('SENT','FAILED','SUPPRESSED') RETURNING id";
/// What a run decided at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The window, in days.
    pub max_age_days: u64,
    /// Select only.
    pub dry_run: bool,
    /// Rows per batch.
    pub batch_size: u64,
    /// Batches per run.
    pub max_batches: u64,
}
impl Bounds {
    /// The tenant's window and dry-run and the platform's shared bounds, read once at the start.
    pub fn of(tenant: &Values, platform: &Values) -> Self {
        let (max_age_days, dry_run) = tenant.log_retention();
        let (batch_size, max_batches) = platform.retention_bounds();
        Self {
            max_age_days,
            dry_run,
            batch_size,
            max_batches,
        }
    }
}
/// What a run did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    /// The run's settings.
    pub bounds: Bounds,
    /// The run's `dueAt` less the window.
    pub cutoff: jiff::Timestamp,
    /// Rows selected.
    pub matched: u64,
    /// Rows deleted.
    pub deleted: u64,
    /// The bound was reached.
    pub remaining: bool,
}
impl Summary {
    /// The shared retention output.
    pub fn output(&self) -> Value {
        json!({
            "dryRun": self.bounds.dry_run,
            "cutoff": self.cutoff.to_string(),
            "matched": self.matched,
            "deleted": self.deleted,
            "remaining": self.remaining,
        })
    }
}
/// The cutoff of a run due at `due`: `due` less `max_age_days` whole days (the earliest instant
/// when the window reaches past it).
pub fn cutoff(due: jiff::Timestamp, max_age_days: u64) -> jiff::Timestamp {
    // Twenty thousand years is past every timestamp; the cap keeps the hours in range.
    const MAX_DAYS: u64 = 7_305_000;
    let hours = i64::try_from(max_age_days.min(MAX_DAYS)).unwrap_or(0) * 24;
    due.checked_sub(jiff::SignedDuration::from_hours(hours))
        .unwrap_or(jiff::Timestamp::MIN)
}
/// One sweep of `tenant`'s email log under `bounds`, for the run due at `due`. Database
/// diagnostics are dropped.
pub async fn sweep(
    db: &Db,
    tenant: &TenantScope,
    bounds: Bounds,
    due: jiff::Timestamp,
) -> Result<Summary, Error> {
    let cutoff = cutoff(due, bounds.max_age_days);
    let cutoff_us = cutoff.as_microsecond();
    let mut summary = Summary {
        bounds,
        cutoff,
        matched: 0,
        deleted: 0,
        remaining: false,
    };
    let limit = i64::try_from(bounds.batch_size).unwrap_or(1000);
    let mut cursor: (i64, Uuid) = (BEFORE_EVERY_ROW, Uuid::nil());
    let mut full = 0;
    for _ in 0..bounds.max_batches {
        let mut tx = db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-notify:retention"))
            .await
            .map_err(|_| Error::Database)?;
        let select = if bounds.dry_run {
            SELECT
        } else {
            SELECT_LOCKED
        };
        let rows: Vec<(i64, Uuid)> = sqlx::query_as(select)
            .bind(tenant.id().as_uuid())
            .bind(cutoff_us)
            .bind(cursor.0)
            .bind(cursor.1)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?;
        let count = u64::try_from(rows.len()).unwrap_or(0);
        summary.matched += count;
        if !bounds.dry_run && !rows.is_empty() {
            let ids: Vec<Uuid> = rows.iter().map(|(_, id)| *id).collect();
            let gone = sqlx::query(DELETE)
                .bind(tenant.id().as_uuid())
                .bind(&ids)
                .fetch_all(tx.conn())
                .await?;
            summary.deleted += u64::try_from(gone.len()).unwrap_or(0);
        }
        tx.commit().await.map_err(|_| Error::Database)?;
        if let Some(last) = rows.last() {
            cursor = *last;
        }
        if count < bounds.batch_size {
            break;
        }
        full += 1;
    }
    summary.remaining = full == bounds.max_batches;
    crate::metrics::retention(JOB_TYPE, summary.matched, summary.deleted);
    Ok(summary)
}
#[cfg(test)]
pub(crate) mod it;
