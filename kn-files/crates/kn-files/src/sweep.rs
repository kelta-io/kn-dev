//! The per-tenant sweep `kn-files.sweep` (kn-dev spec p6/04 C12), a native job seeded every 15
//! minutes. One run, in its tenant's `TenantTx`s, under a budget of 240 s that also ends 5 s
//! before the job assertion's `exp`, stopping between items when either is near:
//!
//! 1. up to 500 parents of `STORED` rows, checked longest ago first, asked with C6's `exists`
//!    while the assertion is fresh: a gone record or collection marks its rows `parent-gone`;
//! 2. `PENDING` rows older than the upload TTL + 15 minutes → `expired`;
//! 3. every `DELETING` row whose upload link has expired is finished (object, then row), 8 at a
//!    time, those steps 1 and 2 just marked included;
//! 4. up to 100 `STORED` rows, compared longest ago first: an object whose `ETag` differs, or
//!    that is gone, is marked `mismatch`.
//!
//! An `exists` answer that is unavailable or malformed is never taken for "gone": the step stops.
use crate::attachments::{self, Reason};
use crate::audit::{self, Change, Staged};
use crate::core::CoreError;
use crate::ops::{FINISH_NOW, Files, FilesError};
use crate::store::{ObjectKey, StoreError};
use kn_config::Secret;
use kn_db::TenantId;
use kn_module::Call;
use kn_module::jobs::JobError;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

/// The job key.
pub const JOB: &str = "sweep";
/// The run's wall-clock budget.
pub const BUDGET: Duration = Duration::from_secs(240);
/// How long before the assertion's `exp` the run stops.
pub const EXP_MARGIN: Duration = Duration::from_secs(5);
/// Parents per run (step 1).
pub const MAX_PARENTS: u32 = 500;
/// Rows per step and run.
pub const MAX_ROWS: u32 = 500;
/// Rows compared per run (step 4).
pub const MAX_COMPARED: u32 = 100;
/// Ids per `exists` call (C6: 1–100).
const EXISTS_BATCH: usize = 100;

/// A run's output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    /// Parents asked about.
    pub parents_checked: u64,
    /// Parents found gone.
    pub parents_gone: u64,
    /// `PENDING` rows expired.
    pub expired: u64,
    /// Rows finished (object and row gone).
    pub deleted: u64,
    /// `STORED` rows whose object changed.
    pub changed: u64,
    /// Whether every step ran to its end within the budget.
    pub complete: bool,
}

/// When the run must stop: the earlier of the budget's end and 5 s before `exp`.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    until: Instant,
}

impl Budget {
    /// The budget from now: [`BUDGET`], cut to `exp - EXP_MARGIN` when `exp` (Unix seconds) is
    /// given.
    pub fn new(exp: Option<i64>) -> Self {
        let now = Instant::now();
        let mut until = now + BUDGET;
        if let Some(exp) = exp {
            let left_ms = exp
                .saturating_mul(1000)
                .saturating_sub(jiff::Timestamp::now().as_millisecond())
                .saturating_sub(i64::try_from(EXP_MARGIN.as_millis()).unwrap_or(i64::MAX));
            let left = Duration::from_millis(u64::try_from(left_ms).unwrap_or(0));
            until = until.min(now + left);
        }
        Self { until }
    }

    /// A budget that ends `after` from now (tests).
    pub fn ending_in(after: Duration) -> Self {
        Self {
            until: Instant::now() + after,
        }
    }

    /// Whether time is left.
    pub fn left(&self) -> bool {
        Instant::now() < self.until
    }

    pub(crate) fn remaining(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
}

/// The job assertion's `exp`.
pub fn exp_of<B>(call: &Call<B>) -> Option<i64> {
    call.context()
        .claims()
        .claims
        .get("exp")
        .and_then(Value::as_i64)
}

/// Marks `rows` `DELETING` with `reason`, each with its audit event, as the platform.
async fn mark(
    files: &Files,
    tenant: TenantId,
    ids: &[Uuid],
    reason: Reason,
) -> Result<u64, FilesError> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut tx = files.begin(tenant).await?;
    let mut staged = Staged::new();
    let mut marked = 0;
    for id in ids {
        if let Some(row) = attachments::mark_deleting(&mut tx, *id, reason).await? {
            staged
                .enqueue(
                    files.queue(),
                    &mut tx,
                    Change::Deleted(reason),
                    &row,
                    audit::actor(None),
                )
                .await?;
            marked += 1;
        }
    }
    staged.commit(files.queue(), tx).await?;
    Ok(marked)
}

/// Step 1. Returns whether it ran to its end.
async fn parents(
    files: &Files,
    tenant: TenantId,
    assertion: &Secret<String>,
    budget: &Budget,
    out: &mut Output,
) -> Result<bool, FilesError> {
    let mut tx = files.begin(tenant).await?;
    let parents = attachments::parents_to_check(&mut tx, MAX_PARENTS).await?;
    tx.commit().await?;
    let mut by_collection: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (collection, record) in parents {
        by_collection.entry(collection).or_default().push(record);
    }
    let check = files.settings().platform().check_timeout();
    for (collection, records) in by_collection {
        for batch in records.chunks(EXISTS_BATCH) {
            if !budget.left() {
                return Ok(false);
            }
            let deadline = check.min(budget.remaining());
            let existence = match files
                .core()
                .exists(assertion, &collection, batch, deadline)
                .await
            {
                Ok(existence) => existence,
                Err(
                    CoreError::Unavailable
                    | CoreError::Malformed
                    | CoreError::Refused(_)
                    | CoreError::NotFound,
                ) => {
                    return Ok(false);
                }
            };
            out.parents_checked += batch.len() as u64;
            for record in batch {
                let gone = !existence.collection
                    || !existence.records.get(record).copied().unwrap_or(true);
                if gone {
                    files
                        .parent_gone(tenant, &collection, record, Reason::ParentGone)
                        .await?;
                    out.parents_gone += 1;
                } else {
                    let mut tx = files.begin(tenant).await?;
                    attachments::touch_checked(&mut tx, &collection, record).await?;
                    tx.commit().await?;
                }
            }
        }
    }
    Ok(true)
}

/// Step 2.
async fn expire(files: &Files, tenant: TenantId, out: &mut Output) -> Result<(), FilesError> {
    let ttl = files.settings().platform().upload_ttl_seconds();
    let mut tx = files.begin(tenant).await?;
    let rows = attachments::expire_pending(&mut tx, ttl, MAX_ROWS).await?;
    let mut staged = Staged::new();
    for row in &rows {
        staged
            .enqueue(
                files.queue(),
                &mut tx,
                Change::Deleted(Reason::Expired),
                row,
                audit::actor(None),
            )
            .await?;
    }
    staged.commit(files.queue(), tx).await?;
    out.expired += rows.len() as u64;
    Ok(())
}

/// Step 3. Returns whether it ran to its end.
async fn finish(
    files: &Files,
    tenant: TenantId,
    budget: &Budget,
    out: &mut Output,
) -> Result<bool, FilesError> {
    let mut taken = 0;
    while taken < MAX_ROWS {
        if !budget.left() {
            return Ok(false);
        }
        let done = files.finish(tenant, None, FINISH_NOW).await?;
        out.deleted += done;
        taken += FINISH_NOW;
        if done < u64::from(FINISH_NOW) {
            return Ok(true);
        }
    }
    Ok(true)
}

/// Step 4. Returns whether it ran to its end.
async fn compare(
    files: &Files,
    tenant: TenantId,
    budget: &Budget,
    out: &mut Output,
) -> Result<bool, FilesError> {
    let Some(store) = files.store_slot().store() else {
        return Ok(false);
    };
    let mut tx = files.begin(tenant).await?;
    let rows = attachments::to_compare(&mut tx, MAX_COMPARED).await?;
    tx.commit().await?;
    for row in rows {
        if !budget.left() {
            return Ok(false);
        }
        let key = ObjectKey::attachment(tenant.as_uuid(), row.id);
        let same = match store.head(&key).await {
            Ok(head) => row.etag.as_deref() == Some(head.etag.as_str()),
            Err(StoreError::NotFound) => false,
            // The store did not answer: no verdict on this row.
            Err(_) => continue,
        };
        if same {
            let mut tx = files.begin(tenant).await?;
            attachments::touch_compared(&mut tx, row.id).await?;
            tx.commit().await?;
        } else {
            out.changed += mark(files, tenant, &[row.id], Reason::Mismatch).await?;
        }
    }
    Ok(true)
}

/// One run for `tenant` with the job's `assertion`, within `budget`.
///
/// # Errors
/// The database or the audit queue failed: a transient run.
pub async fn run(
    files: &Files,
    tenant: TenantId,
    assertion: &Secret<String>,
    budget: Budget,
) -> Result<Output, FilesError> {
    let mut out = Output::default();
    let mut complete = parents(files, tenant, assertion, &budget, &mut out).await?;
    if budget.left() {
        expire(files, tenant, &mut out).await?;
    } else {
        complete = false;
    }
    complete &= finish(files, tenant, &budget, &mut out).await?;
    complete &= compare(files, tenant, &budget, &mut out).await?;
    if budget.left() {
        complete &= crate::public_media_sweep::run(files, tenant, assertion, &budget).await?;
    } else {
        complete = false;
    }
    out.complete = complete && budget.left();
    Ok(out)
}

/// Registers the job on `builder`.
pub fn register(files: Files, builder: kn_module::Builder) -> kn_module::Builder {
    builder.job::<Value, Output, _, _>(JOB, move |call| {
        let files = files.clone();
        async move {
            let tenant = call
                .tenant_id()
                .and_then(|id| TenantId::from_uuid(id).ok())
                .ok_or_else(|| JobError::Failed {
                    code: "TENANT_REQUIRED".into(),
                })?;
            let budget = Budget::new(exp_of(&call));
            let assertion = call.context().assertion().clone();
            run(&files, tenant, &assertion, budget)
                .await
                .map_err(|_| JobError::Transient)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_ends_before_the_assertion() {
        let exp = jiff::Timestamp::now().as_second() + 6;
        let budget = Budget::new(Some(exp));
        assert!(budget.remaining() <= Duration::from_secs(1));
        let past = Budget::new(Some(jiff::Timestamp::now().as_second() - 1));
        assert!(!past.left());
        let open = Budget::new(None);
        assert!(open.remaining() > Duration::from_secs(239));
    }
}

#[cfg(test)]
mod it;
