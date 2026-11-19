//! The background task `sign-in link cleanup` (kn-dev spec p5/10 → Sign-in links, Retention): at
//! start, then hourly, it deletes the sign-in links that ended (redeemed, revoked or expired) more
//! than `identity.sign-in-link.retention-days` ago, with their final mail intents. One `TenantTx`
//! per batch of a tenant, at most [`BATCH`] links each; a tenant that fails is logged and left for
//! the next run. Restartable: it holds no state.

use std::time::Duration;

use kn_db::TenantId;
use tokio_util::sync::CancellationToken;

use crate::web::{AppState, Identity};

/// How often the task runs.
pub const INTERVAL: Duration = Duration::from_secs(3600);
/// The most links one transaction deletes.
pub const BATCH: i64 = 500;
/// The most batches one tenant takes per run, so one tenant cannot hold the task.
pub const MAX_BATCHES: usize = 20;

/// One run over every tenant: answers how many links it deleted.
pub async fn run_once(state: &Identity) -> u64 {
    let retention = state.settings.platform().sign_in_link_retention();
    let mut total = 0;
    for tenant in state.tenants.all() {
        let Ok(id) = TenantId::from_uuid(tenant.id) else {
            continue;
        };
        match tenant_run(state, id, retention).await {
            Ok(deleted) => total += deleted,
            Err(error) => tracing::warn!(%error, tenant_id = %tenant.id, "sign-in link cleanup failed"),
        }
    }
    if total > 0 {
        crate::metrics::sign_in_links_deleted(total);
        tracing::info!(deleted = total, "spent sign-in links deleted");
    }
    total
}

async fn tenant_run(
    state: &Identity,
    tenant: TenantId,
    retention: Duration,
) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
    let scope = crate::store::scope(tenant);
    let mut deleted = 0;
    for _ in 0..MAX_BATCHES {
        let mut tx = state.db.begin_tenant(&scope).await?;
        let batch = super::store::delete_spent(&mut tx, retention, BATCH).await?;
        tx.commit().await?;
        deleted += batch;
        if batch < u64::try_from(BATCH).unwrap_or(u64::MAX) {
            break;
        }
    }
    Ok(deleted)
}

/// The task's loop: a run, then [`INTERVAL`], until `cancel`.
pub async fn run(state: AppState, cancel: CancellationToken) {
    loop {
        run_once(&state).await;
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(INTERVAL) => {}
        }
    }
}
