//! The reconcile step's analytics part (kn-dev spec p10/17 R32, R36): after every tenant's tables
//! are reconciled, each published schema is compared with the contract stored at its apply. A
//! missing view (or a changed definition) is re-created from the stored declaration; an object the
//! declaration does not know is reported, never dropped. The health job repeats the check every
//! minute with the tenant's own settings; this step runs without them (the migrate step reads the
//! platform layer only), so it plans with the closed switches: a declaration that needs an
//! operator switch to plan is left `drift` for the health job.

use std::time::Duration;

use core_metadata::WriteError;
use core_model::SystemCollectionRegistry;
use kn_db::{Db, NodeBinding, TenantScope};

use crate::apply::{self, Limits};
use crate::health::{self, Drift};
use crate::plan::Switches;

/// One tenant's findings, as report lines `analytics <declaration>@<version>: <what>`.
pub async fn reconcile_tenant(
    tx: &mut kn_db::TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
    limits: &Limits,
) -> Result<Vec<String>, WriteError> {
    let mut lines = Vec::new();
    let grants = apply::grants(tx).await?;
    for item in apply::published_items(tx).await? {
        let at = format!("analytics {}@{}", item.name, item.version);
        let stored = apply::stored_drift(tx, &item).await?;
        let mut found = health::detect(tx, &item, &grants).await?;
        if found.repairable() {
            match apply::apply(tx, registry, lock_timeout, limits, &item, None).await {
                Ok(_) => {
                    lines.push(format!("{at}: re-created ({})", found.as_str()));
                    found = health::detect(tx, &item, &grants).await?;
                }
                Err(error) => lines.push(format!("{at}: {} could not be repaired ({error})", found.as_str())),
            }
        }
        if found == Drift::OrphanObject {
            lines.push(format!("{at}: an object the declaration does not know (kept)"));
        }
        if found == Drift::None && stored.as_deref() == Some(Drift::BlockedColumn.as_str()) {
            found = Drift::BlockedColumn;
        }
        if stored.as_deref() != Some(found.as_str()) {
            apply::set_drift(tx, &item, found.as_str()).await?;
        }
    }
    Ok(lines)
}

/// The limits the step plans with: the closed switches and the platform's `enabled`.
pub fn step_limits(enabled: bool, sync_rows: i64) -> Limits {
    Limits {
        enabled,
        switches: Switches {
            pii_allowed: false,
            sensitive_allowed: false,
            max_views: 500,
            max_columns: 1000,
        },
        min_days: 1,
        sync_rows,
        watermark_lag: 60,
        retention_days: 90,
    }
}

/// Every tenant of `scopes`, one `TenantTx` each; a tenant that fails reports and the step goes on
/// (a view that cannot be re-created is the health job's to retry, never a reason to stop the
/// migrate).
pub async fn run(
    db: &Db,
    registry: &SystemCollectionRegistry,
    scopes: &[TenantScope],
    lock_timeout: Duration,
    limits: &Limits,
    out: &(dyn Fn(&str) + Send + Sync),
) {
    if !limits.enabled {
        return;
    }
    for scope in scopes {
        let done = async {
            let mut tx = db
                .begin_tenant(scope, NodeBinding::root("core-analytics:reconcile"))
                .await
                .map_err(|e| WriteError::Internal(e.to_string()))?;
            let lines = reconcile_tenant(&mut tx, registry, lock_timeout, limits).await?;
            tx.commit().await.map_err(|e| WriteError::Internal(e.to_string()))?;
            Ok::<_, WriteError>(lines)
        }
        .await;
        match done {
            Ok(lines) => lines
                .iter()
                .for_each(|line| out(&format!("tenant {}: {line}", scope.id()))),
            Err(error) => out(&format!("tenant {}: analytics reconcile skipped ({error})", scope.id())),
        }
    }
}
