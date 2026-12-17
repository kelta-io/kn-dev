//! The rescan of spec p10/20 R24: a write to a calendar, its rules or its days enqueues, in the
//! same transaction, one queue job that recomputes the next run of the scheduled jobs following
//! that calendar or a descendant.

use kn_db::TenantTx;
use kn_jobs::{JobQueue, NewJob, NodeContext};
use serde_json::json;
use uuid::Uuid;

/// The queue kind (not a `job-types` entry: a tenant never schedules it).
pub const KIND: &str = "core.calendar.rescan";

/// Enqueues a rescan of `calendar` in `tx`, unless one is already waiting for it (at most one
/// pending per calendar).
///
/// # Errors
/// The database's or the queue's failure.
pub async fn enqueue(tx: &mut TenantTx<'_>, queue: &JobQueue, calendar: Uuid) -> Result<(), String> {
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM job_queue WHERE tenant_id = $1 AND kind = $2 \
                        AND payload ->> 'calendar' = $3 AND lease IS NULL)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(KIND)
    .bind(calendar.to_string())
    .fetch_one(tx.conn())
    .await
    .map_err(|e| e.to_string())?;
    if pending {
        return Ok(());
    }
    let context = NodeContext::system(tx.tenant(), "core.calendar.rescan");
    queue
        .enqueue(tx, &context, NewJob::new(KIND, json!({ "calendar": calendar })))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}
