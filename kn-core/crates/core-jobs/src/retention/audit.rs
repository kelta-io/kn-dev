//! `core.audit.retention` (spec p3/04 C10; spec p2/11): deletes the tenant's `audit_event` rows
//! that occurred before `audit.retention-days` (30–3650, a guard setting). Each batch lowers
//! `audit_storage_usage` by the rows and payload bytes it removed, in the same transaction; a row
//! stored before its `payload_bytes` was recorded counts as its details plus a fixed 512. Receipts
//! (`audit_receipt`) stay, so a late duplicate is still acknowledged as stored and never
//! reinserted. An armed run that deleted rows writes one `audit.retention-applied` entry (its
//! cutoff and count); a dry run writes none. The select goes through `audit_event_tenant_occurred`.
//! Platform audit rows wait for a platform-scope schedule (spec p3/04 → Not ported).

use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::details::AuditRetentionApplied;
use kn_audit::{AuditEvent, AuditQueue};
use kn_db::{Db, TenantScope};

use super::{Keys, Log, Summary, SweepError, Table};

/// The type's key.
pub const KEY: &str = "core.audit.retention";
/// The window (spec p2/11).
pub const MAX_AGE_KEY: &str = "audit.retention-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "audit.retention.dry-run";
/// The entry an armed run that deleted rows writes.
pub const APPLIED: &str = "audit.retention-applied";

/// Entries that occurred before the cutoff.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM e.occurred_at) * 1000000)::bigint, e.id FROM audit_event e \
         WHERE e.tenant_id = $1 \
           AND e.occurred_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (e.occurred_at, e.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY e.occurred_at, e.id LIMIT $5"
    };
}

/// Deletes the batch and lowers the tenant's usage by what it removed; the usage row is never
/// taken below zero.
const DELETE: &str = "WITH d AS ( \
        DELETE FROM audit_event WHERE tenant_id = $1 AND id = ANY($2) \
        RETURNING id, COALESCE(payload_bytes, octet_length(details::text) + 512)::bigint AS bytes), \
     u AS ( \
        UPDATE audit_storage_usage s \
        SET stored_bytes = GREATEST(0, s.stored_bytes - t.bytes), \
            stored_rows = GREATEST(0, s.stored_rows - t.rows), updated_at = now() \
        FROM (SELECT COALESCE(sum(bytes), 0)::bigint AS bytes, count(*)::bigint AS rows FROM d) t \
        WHERE s.tenant_id = $1 RETURNING 1) \
     SELECT id FROM d";

const TABLES: &[Table] = &[Table {
    name: "audit_event",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF e SKIP LOCKED"),
    delete: DELETE,
    extra: false,
}];

/// The tenant's audit log.
#[derive(Clone)]
pub struct Audit {
    queue: AuditQueue,
}

impl Audit {
    /// The log, writing its entry to `queue`.
    pub fn new(queue: AuditQueue) -> Self {
        Self { queue }
    }
}

impl Log for Audit {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 365,
            max_age_min: 30,
            dry_run: DRY_RUN_KEY,
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }

    fn finish<'a>(
        &'a self,
        db: &'a Db,
        tenant: &'a TenantScope,
        summary: &'a Summary,
    ) -> BoxFuture<'a, Result<(), SweepError>> {
        async move {
            if summary.bounds.dry_run || summary.deleted == 0 {
                return Ok(());
            }
            let event = AuditEvent::builder(APPLIED)
                .details(&AuditRetentionApplied {
                    cutoff: summary.cutoff.to_string(),
                    deleted: summary.deleted,
                    class: None,
                    from_block: None,
                    through_block: None,
                })
                .build()
                .map_err(|e| SweepError::Finish(e.to_string()))?;
            let mut tx = db
                .begin_tenant(tenant, kn_db::NodeBinding::root("core-jobs:retention/audit"))
                .await?;
            let pending = kn_audit::enqueue(&self.queue, &mut tx, event)
                .await
                .map_err(|e| SweepError::Finish(e.to_string()))?;
            self.queue
                .outbox()
                .commit(tx, vec![pending])
                .await
                .map(drop)
                .map_err(|e| SweepError::Finish(e.to_string()))
        }
        .boxed()
    }
}
