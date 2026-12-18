//! `core.llm-calls.retention` (kn-dev spec p10/12 R26): deletes `llm-calls` rows older than
//! `llm.calls.keep-days`, never one still `STARTED` (its answer may yet settle), and the
//! `llm-recordings` older than the same window, in bounded batches.

use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, NodeBinding, TenantScope};
use kn_settings::Settings;
use serde_json::json;

/// The job type.
pub const RETENTION_TYPE: &str = "core.llm-calls.retention";
const BATCH: i64 = 500;

/// The type's handler.
pub(crate) struct Retention {
    db: Db,
    settings: Settings,
}

impl Retention {
    /// The handler over the process's database and settings.
    pub(crate) fn new(db: Db, settings: Settings) -> Arc<Self> {
        Arc::new(Self { db, settings })
    }

    pub(crate) async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("llm retention: {e}"));
        let days = self
            .settings
            .tenant(tenant.id())
            .await
            .map_or(365, |v| v.u64_or("llm.calls.keep-days", 365));
        let days = i64::try_from(days).unwrap_or(365);
        let cutoff = jiff::Timestamp::now();
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:llm/retention"))
            .await
            .map_err(|e| transient(&e))?;
        let calls = sqlx::query(
            "DELETE FROM llm_call WHERE id IN (SELECT id FROM llm_call WHERE tenant_id = $1 \
             AND status <> 'STARTED' AND created_at < now() - make_interval(days => $2::int) \
             AND (status <> 'PENDING_REVIEW' OR NOT EXISTS ( \
                 SELECT 1 FROM flow_run WHERE tenant_id = $1 AND id = llm_call.run_id \
                 AND status IN ('QUEUED', 'RUNNING', 'WAITING'))) \
             ORDER BY created_at LIMIT $3)",
        )
        .bind(tenant.id().as_uuid())
        .bind(days)
        .bind(BATCH)
        .execute(tx.conn())
        .await
        .map_err(|e| transient(&e))?
        .rows_affected();
        let recordings = sqlx::query(
            "DELETE FROM llm_recording WHERE id IN (SELECT id FROM llm_recording WHERE tenant_id = $1 \
             AND created_at < now() - make_interval(days => $2::int) ORDER BY created_at LIMIT $3)",
        )
        .bind(tenant.id().as_uuid())
        .bind(days)
        .bind(BATCH)
        .execute(tx.conn())
        .await
        .map_err(|e| transient(&e))?
        .rows_affected();
        tx.commit().await.map_err(|e| transient(&e))?;
        let deleted = i64::try_from(calls + recordings).unwrap_or(i64::MAX);
        Ok(TypeOutput {
            output: json!({
                "dryRun": false,
                "cutoff": cutoff.to_string(),
                "matched": deleted,
                "deleted": deleted,
                "remaining": i64::try_from(calls).unwrap_or(0) >= BATCH || i64::try_from(recordings).unwrap_or(0) >= BATCH,
            }),
            dry_run: Some(false),
        })
    }
}

impl TypeHandler for Retention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.sweep(run.tenant).await }.boxed()
    }
}
