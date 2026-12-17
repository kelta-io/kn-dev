//! `core.audit.retention` (kn-dev spec p3/04 C10, p10/19 R22a, R29): per retention class, deletes
//! **whole sealed blocks**, oldest first, whose newest row is older than the class's cutoff, through
//! the SECURITY DEFINER function `audit_retention_delete`, which leaves the chain's anchor. A row
//! not yet sealed is never deleted: the sealer seals it first and the next run takes its block. The
//! storage usage falls by what the blocks held, in the same transaction. An armed run writes one
//! `audit.retention-applied` per class (cutoff, count, block range). **Security path.**

use std::collections::BTreeMap;
use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_audit::details::{AuditChainTruncated, AuditRetentionApplied};
use kn_audit::{AuditEvent, AuditQueue};
use kn_db::{Db, TenantScope};
use kn_settings::Settings;
use serde_json::json;

/// The type's key.
pub const KEY: &str = "core.audit.retention";
/// The default window (spec p2/11).
pub const MAX_AGE_KEY: &str = "audit.retention-days";
/// The per-class windows (R22a).
pub const CLASS_DAYS_KEY: &str = "audit.retention.by-class";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "audit.retention.dry-run";
/// The entry an armed run that deleted rows writes.
pub const APPLIED: &str = "audit.retention-applied";
/// Blocks one class gives up in one run.
const MAX_BLOCKS_PER_CLASS: usize = 50;

const BLOCKS: &str = "SELECT block_no, count(*)::bigint, max(occurred_at) < $3::bigint * interval '1 microsecond' + timestamptz 'epoch', \
     COALESCE(sum(COALESCE(payload_bytes, octet_length(details::text) + 512)), 0)::bigint \
     FROM audit_event WHERE tenant_id = $1 AND retention_class = $2 AND block_no IS NOT NULL \
     GROUP BY block_no ORDER BY block_no LIMIT $4";
const CLASSES: &str = "SELECT DISTINCT class FROM audit_block WHERE tenant_id = $1";
const HELD: &str = "SELECT EXISTS (SELECT 1 FROM legal_hold WHERE tenant_id = $1 AND status = 'ACTIVE' \
     AND suspend_audit_retention AND (expires_at IS NULL OR expires_at > now()))";
const DELETE: &str = "SELECT audit_retention_delete($1, $2, $3)";
const USAGE: &str = "UPDATE audit_storage_usage SET stored_bytes = GREATEST(0, stored_bytes - $2), \
     stored_rows = GREATEST(0, stored_rows - $3), updated_at = now() WHERE tenant_id = $1";

/// What a run is bound by: the settings' values.
#[derive(Clone, Debug)]
pub struct Bounds {
    /// `audit.retention-days`.
    pub default_days: u64,
    /// `audit.retention.by-class`.
    pub class_days: BTreeMap<String, u64>,
    /// `audit.retention.dry-run`.
    pub dry_run: bool,
}

/// The handler.
#[derive(Clone)]
pub struct AuditRetention {
    db: Db,
    settings: Settings,
    queue: AuditQueue,
}

impl AuditRetention {
    /// The handler over `db`, writing its entries to `queue`.
    pub fn new(db: Db, settings: Settings, queue: AuditQueue) -> Arc<Self> {
        Arc::new(Self { db, settings, queue })
    }

    /// One sweep of `tenant`'s chains under the tenant's settings.
    pub async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, String> {
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform().clone());
        let bounds = Bounds {
            default_days: view.u64_or(MAX_AGE_KEY, 365).max(30),
            class_days: view.get_or(CLASS_DAYS_KEY, BTreeMap::new()),
            dry_run: view.get_or(DRY_RUN_KEY, true),
        };
        self.sweep_with(tenant, &bounds).await
    }

    /// One sweep of `tenant`'s chains under `bounds`.
    pub async fn sweep_with(&self, tenant: &TenantScope, bounds: &Bounds) -> Result<TypeOutput, String> {
        let (default_days, class_days, dry_run) = (bounds.default_days, &bounds.class_days, bounds.dry_run);
        let now = Timestamp::now();
        let tenant_id = tenant.id().as_uuid();
        // Kn-dev spec p10/08 R33: while an active hold suspends audit retention, nothing is deleted.
        let held = {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/retention"))
                .await
                .map_err(|e| e.to_string())?;
            let held: bool = sqlx::query_scalar(HELD)
                .bind(tenant_id)
                .fetch_one(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            tx.rollback().await.map_err(|e| e.to_string())?;
            held
        };
        if held {
            return Ok(TypeOutput {
                output: json!({
                    "dryRun": dry_run,
                    "cutoff": now.to_string(),
                    "matched": 0,
                    "deleted": 0,
                    "remaining": false,
                    "held": true,
                }),
                dry_run: Some(dry_run),
            });
        }
        let mut classes: Vec<String> = {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/retention"))
                .await
                .map_err(|e| e.to_string())?;
            let found = sqlx::query_scalar(CLASSES)
                .bind(tenant_id)
                .fetch_all(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            tx.rollback().await.map_err(|e| e.to_string())?;
            found
        };
        classes.sort();
        let (mut matched, mut deleted) = (0_u64, 0_u64);
        let mut cutoff_default = now;
        for class in classes {
            let days = class_days.get(&class).copied().unwrap_or(default_days).clamp(30, 3650);
            let cutoff = now
                .checked_sub(jiff::SignedDuration::from_hours(
                    i64::try_from(days).unwrap_or(3650) * 24,
                ))
                .map_err(|e| e.to_string())?;
            if class == "default" {
                cutoff_default = cutoff;
            }
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/retention"))
                .await
                .map_err(|e| e.to_string())?;
            let blocks: Vec<(i64, i64, Option<bool>, i64)> = sqlx::query_as(BLOCKS)
                .bind(tenant_id)
                .bind(&class)
                .bind(cutoff.as_microsecond())
                .bind(MAX_BLOCKS_PER_CLASS as i64)
                .fetch_all(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            // Oldest first, whole blocks, up to the first one with a row newer than the cutoff.
            let (mut through, mut rows, mut bytes) = (None, 0_i64, 0_i64);
            let first = blocks.first().map(|b| b.0);
            for (no, count, old, size) in &blocks {
                if *old != Some(true) {
                    break;
                }
                through = Some(*no);
                rows += count;
                bytes += size;
            }
            let (Some(through), Some(first)) = (through, first) else {
                tx.rollback().await.map_err(|e| e.to_string())?;
                continue;
            };
            matched += u64::try_from(rows).unwrap_or(0);
            if dry_run {
                tx.rollback().await.map_err(|e| e.to_string())?;
                continue;
            }
            sqlx::query(DELETE)
                .bind(tenant_id)
                .bind(&class)
                .bind(through)
                .execute(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            sqlx::query(USAGE)
                .bind(tenant_id)
                .bind(bytes)
                .bind(rows)
                .execute(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            deleted += u64::try_from(rows).unwrap_or(0);
            let event = AuditEvent::builder(APPLIED)
                .details(&AuditRetentionApplied {
                    cutoff: cutoff.to_string(),
                    deleted: u64::try_from(rows).unwrap_or(0),
                    class: Some(class.clone()),
                    from_block: Some(u64::try_from(first).unwrap_or(0)),
                    through_block: Some(u64::try_from(through).unwrap_or(0)),
                })
                .build()
                .map_err(|e| e.to_string())?;
            let pending = kn_audit::enqueue(&self.queue, &mut tx, event)
                .await
                .map_err(|e| e.to_string())?;
            // R38: one `audit-chain.truncated` per retention run per class.
            let truncated = AuditEvent::builder("audit-chain.truncated")
                .details(&AuditChainTruncated {
                    class: class.clone(),
                    from_block: u64::try_from(first).unwrap_or(0),
                    through_block: u64::try_from(through).unwrap_or(0),
                    deleted_rows: u64::try_from(rows).unwrap_or(0),
                })
                .build()
                .map_err(|e| e.to_string())?;
            let second = kn_audit::enqueue(&self.queue, &mut tx, truncated)
                .await
                .map_err(|e| e.to_string())?;
            self.queue
                .outbox()
                .commit(tx, vec![pending, second])
                .await
                .map(drop)
                .map_err(|e| e.to_string())?;
        }
        // R36: exports past their keep days are erased with the sweep.
        if let Err(error) = super::export::expire(&self.db, tenant, &self.queue).await {
            tracing::warn!(error = %error, "audit export expiry failed");
        }
        Ok(TypeOutput {
            output: json!({
                "dryRun": dry_run,
                "cutoff": cutoff_default.to_string(),
                "matched": matched,
                "deleted": deleted,
                "remaining": false,
            }),
            dry_run: Some(dry_run),
        })
    }
}

impl TypeHandler for AuditRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.sweep(run.tenant).await.map_err(TypeFailure::Transient) }.boxed()
    }
}
