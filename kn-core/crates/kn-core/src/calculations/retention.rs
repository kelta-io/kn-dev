//! `core.calculations.retention` (kn-dev spec p10/06 R29, spec p3/04): deletes final `CANCELLED`
//! and `FAILED` runs (and `VERIFY` runs) older than `calc.retention.max-age-days`, those that
//! wrote no result rows, and the stored inputs of `CLOSED` runs older than
//! `calc.inputs.keep-days-after-close`. A `CLOSED` run is never deleted. With both settings empty
//! it does nothing.

use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, TenantScope};
use kn_settings::Settings;
use serde_json::json;

use super::{CalcSettings, store};

/// The job type.
pub const RETENTION_TYPE: &str = "core.calculations.retention";
const BATCH: i64 = 200;

/// The type's handler.
pub(crate) struct CalculationsRetention {
    db: Db,
    settings: Settings,
}

impl CalculationsRetention {
    /// The handler over the process's database and settings.
    pub(crate) fn new(db: Db, settings: Settings) -> Arc<Self> {
        Arc::new(Self { db, settings })
    }

    async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("calculations retention: {e}"));
        let limits = CalcSettings::of(&self.settings, tenant.id()).await;
        let cutoff = jiff::Timestamp::now();
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:calculations/retention"))
            .await
            .map_err(|e| transient(&e))?;
        let (deleted, left, inputs) = store::sweep(
            &mut tx,
            i64::try_from(limits.retention_max_age_days).unwrap_or(0),
            i64::try_from(limits.keep_input_days).unwrap_or(0),
            BATCH,
        )
        .await
        .map_err(|e| transient(&e))?;
        tx.commit().await.map_err(|e| transient(&e))?;
        Ok(TypeOutput {
            output: json!({
                "dryRun": false,
                "cutoff": cutoff.to_string(),
                "matched": deleted + left + inputs,
                "deleted": deleted + inputs,
                "remaining": deleted >= BATCH,
            }),
            dry_run: Some(false),
        })
    }
}

impl TypeHandler for CalculationsRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.sweep(run.tenant).await }.boxed()
    }
}
