//! The background task `link cleanup`: at start, then hourly, it deletes every kind of claim link
//! that ended long enough ago, with its final mail intents ([`sql::delete_ended_links`]).
//!
//! | Links | Kept for | Spec |
//! |---|---|---|
//! | `PASSWORD_RESET`, `EMAIL_VERIFICATION` | `identity.recovery-link.retention-days` | p5/03 C16 |
//! | `FIRST_PASSWORD`, `ADMIN_RESET`, redeemed or revoked | the same | p2/17 |
//! | the sign-in links | `identity.sign-in-link.retention-days` | p5/10 |
//!
//! An expired first-password or admin-reset link that nobody used stays: while it is there, no
//! automatic invite is sent (`delivery::automatic`), and a user has at most one. One `TenantTx`
//! per batch of a tenant, at most [`BATCH`] links each; a tenant that fails is logged and left for
//! the next run. Restartable: it holds no state.
//!
//! Each run also asks core to anonymize every routable tenant's expired self-signups (kn-dev spec
//! p5/11 → Cleanup): `POST /internal/tenants/{tenantId}/portal-signups/expired`, again while core
//! answers `more`, at most [`MAX_BATCHES`] calls per tenant.

use std::time::Duration;

use kn_db::TenantId;
use tokio_util::sync::CancellationToken;

use crate::store::sql::{self, LinkClass};
use crate::web::{AppState, Identity};

/// How often the task runs.
pub const INTERVAL: Duration = Duration::from_secs(3600);
/// The most links one transaction deletes.
pub const BATCH: i64 = 500;
/// The most batches of one class one tenant takes per run, so one tenant cannot hold the task.
pub const MAX_BATCHES: usize = 20;

const RECOVERY: LinkClass = LinkClass {
    purposes: &["PASSWORD_RESET", "EMAIL_VERIFICATION"],
    expired: true,
};
const PASSWORD: LinkClass = LinkClass {
    purposes: &["FIRST_PASSWORD", "ADMIN_RESET"],
    expired: false,
};
const SIGN_IN: LinkClass = LinkClass {
    purposes: &["MAGIC_LINK", "PORTAL_INVITE", "PORTAL_SIGNUP"],
    expired: true,
};

/// One run over every tenant: answers how many links it deleted.
pub async fn run_once(state: &Identity) -> u64 {
    let platform = state.settings.platform();
    let recovery = platform.recovery_retention();
    let classes = [
        (RECOVERY, recovery),
        (PASSWORD, recovery),
        (SIGN_IN, platform.sign_in_link_retention()),
    ];
    let (mut total, mut sign_in) = (0, 0);
    for tenant in state.tenants.all() {
        let Ok(id) = TenantId::from_uuid(tenant.id) else {
            continue;
        };
        for (class, retention) in classes {
            match tenant_run(state, id, class, retention).await {
                Ok(deleted) => {
                    total += deleted;
                    if class.purposes == SIGN_IN.purposes {
                        sign_in += deleted;
                    }
                }
                Err(error) => tracing::warn!(%error, tenant_id = %tenant.id, "link cleanup failed"),
            }
        }
        if tenant.is_routable() {
            expire_signups(state, tenant.id).await;
        }
    }
    if sign_in > 0 {
        crate::metrics::sign_in_links_deleted(sign_in);
    }
    if total > 0 {
        tracing::info!(deleted = total, "ended links deleted");
    }
    total
}

async fn tenant_run(
    state: &Identity,
    tenant: TenantId,
    class: LinkClass,
    retention: Duration,
) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
    let scope = crate::store::scope(tenant);
    let mut deleted = 0;
    for _ in 0..MAX_BATCHES {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:link_cleanup"))
            .await?;
        let batch = sql::delete_ended_links(&mut tx, class, retention, BATCH).await?;
        tx.commit().await?;
        deleted += batch;
        if batch < u64::try_from(BATCH).unwrap_or(u64::MAX) {
            break;
        }
    }
    Ok(deleted)
}

/// Core's signup cleanup for `tenant`, while it answers `more`; answers the signups anonymized.
pub async fn expire_signups(state: &Identity, tenant: uuid::Uuid) -> u64 {
    let timeout = state.settings.platform().core_timeout();
    let mut anonymized = 0;
    for _ in 0..MAX_BATCHES {
        match state.signups.expired(tenant, timeout).await {
            Ok(answer) => {
                anonymized += answer.anonymized;
                if !answer.more {
                    break;
                }
            }
            Err(()) => {
                tracing::warn!(tenant_id = %tenant, "expired signup cleanup failed");
                break;
            }
        }
    }
    anonymized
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
