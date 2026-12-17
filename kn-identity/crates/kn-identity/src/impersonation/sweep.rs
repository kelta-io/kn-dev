//! The impersonation sweep (kn-dev spec p10/14 R44, R49, R53): every
//! `identity.impersonation.sweep-seconds`, one `TenantTx` per tenant and step.
//!
//! 1. **Re-check.** Each live impersonation is asked of core again, as the staff user's own grant
//!    was bound (`impersonation-checks`): a refusal ends it, `disabled` when the tenant turned
//!    impersonation off, `permission-lost` when the staff user lost the permission or the target
//!    is no longer within reach or within the staff user's ceiling. An outage ends nothing: the
//!    token is short, and the next pass asks again.
//! 2. **Audit.** Every impersonation that ended (revoked by the cascade, or past its `exp`) and has
//!    no `impersonation.ended` yet gets one, once (`impersonation_ended_audited_at`), with
//!    [`super::ended_reason`]. The token is dead at its `exp` and at its marker whether or not the
//!    entry exists.

use std::time::Duration;

use kn_db::TenantTx;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{EndContext, ended_reason};
use crate::audit::{Staged, events};
use crate::core_client::CoreError;
use crate::core_client::impersonation::{Actor, Check, CheckError, Target};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::impersonation::{self as store, Impersonation};
use crate::store::sql::{self};
use crate::web::{AppState, Identity};

/// The most rows one step takes in one tenant.
const BATCH: i64 = 200;

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Impersonations ended by a refused re-check.
    pub ended: usize,
    /// `impersonation.ended` entries written.
    pub audited: usize,
    /// Tenants or steps that failed and are left for the next pass.
    pub failed: usize,
}

/// The mode of a stored row, as the check names it.
fn mode_of(mode: &str) -> &'static str {
    if mode == super::READ_WRITE {
        super::READ_WRITE
    } else {
        super::READ_ONLY
    }
}

/// Ends `row` for `reason` under the staff user's lock, writing its `impersonation.ended` in the
/// same transaction.
async fn end(
    state: &Identity,
    scope: &kn_db::TenantScope,
    row: &Impersonation,
    reason: Reason,
    event_reason: &str,
) -> Result<bool, String> {
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:impersonation/sweep"))
        .await
        .map_err(|e| e.to_string())?;
    let lock = sql::lock_user(&mut tx, row.actor_user_id)
        .await
        .map_err(|e| e.to_string())?;
    let mut revocations = Revocations::new();
    let ended = revocations
        .revoke(&state.outbox, &mut tx, &lock, Selector::Impersonation(row.id), reason)
        .await
        .map_err(|e| e.to_string())?;
    let mut staged = Staged::new();
    if ended > 0 && store::mark_audited(&mut tx, row.id).await.map_err(|e| e.to_string())? {
        let event = events::impersonation_ended(None, row.user_id, row.id, event_reason)
            .build()
            .map_err(|e| e.to_string())?;
        staged
            .enqueue(&state.audit, &mut tx, event)
            .await
            .map_err(|e| e.to_string())?;
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(|e| e.to_string())?;
    if ended > 0 {
        crate::metrics::impersonation("ended");
    }
    Ok(ended > 0)
}

async fn read<T>(
    state: &Identity,
    scope: &kn_db::TenantScope,
    what: impl for<'a> FnOnce(&'a mut TenantTx<'_>) -> futures::future::BoxFuture<'a, Result<T, sqlx::Error>>,
) -> Result<T, String> {
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:impersonation/sweep"))
        .await
        .map_err(|e| e.to_string())?;
    let found = what(&mut tx).await.map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(found)
}

/// Step 1 for one tenant.
async fn recheck(state: &Identity, tenant: Uuid, scope: &kn_db::TenantScope, swept: &mut Swept) -> Result<(), String> {
    let live = read(state, scope, |tx| Box::pin(store::live(tx, BATCH))).await?;
    for row in live {
        let (Some(node), Some(assignment)) = (row.source_node, row.source_assignment) else {
            continue;
        };
        let check = Check {
            actor: Actor {
                user_id: row.actor_user_id,
                node,
                assignment,
            },
            target: Target {
                user_id: row.user_id,
                assignment: Some(row.assignment),
            },
            mode: mode_of(&row.mode),
        };
        match state.core.impersonation_check(tenant, &check).await {
            Ok(_) | Err(CheckError::Unavailable(_)) => {}
            Err(CheckError::Refused { code, .. }) => {
                let (reason, event) = if code == "IMPERSONATION_DISABLED" {
                    (Reason::ImpersonationDisabled, "disabled")
                } else {
                    (Reason::ImpersonationPermissionLost, "permission-lost")
                };
                if end(state, scope, &row, reason, event).await? {
                    swept.ended += 1;
                }
            }
        }
    }
    Ok(())
}

/// Whether the staff user of `row` is still `ACTIVE`, read from core: only an inactivity revoke
/// needs it.
async fn actor_active(state: &Identity, tenant: Uuid, row: &Impersonation) -> bool {
    if !matches!(row.revoke_reason.as_deref(), Some("user-inactive" | "tenant-inactive")) {
        return true;
    }
    match state.core.principal(tenant, row.actor_user_id).await {
        Ok(found) => found.status == "ACTIVE",
        Err(CoreError::NotFound) => false,
        // An outage: say nothing yet, the next pass asks again.
        Err(CoreError::Unavailable(_)) => true,
    }
}

/// Step 2 for one tenant.
async fn audit(state: &Identity, tenant: Uuid, scope: &kn_db::TenantScope, swept: &mut Swept) -> Result<(), String> {
    let ended = read(state, scope, |tx| Box::pin(store::unaudited_ended(tx, BATCH))).await?;
    if ended.is_empty() {
        return Ok(());
    }
    let mut reasons = Vec::with_capacity(ended.len());
    for row in &ended {
        let active = actor_active(state, tenant, row).await;
        reasons.push(ended_reason(row, EndContext { actor_active: active }));
    }
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:impersonation/sweep"))
        .await
        .map_err(|e| e.to_string())?;
    let mut staged = Staged::new();
    let mut written = 0;
    for (row, reason) in ended.iter().zip(reasons) {
        if store::mark_audited(&mut tx, row.id).await.map_err(|e| e.to_string())? {
            let event = events::impersonation_ended(None, row.user_id, row.id, reason)
                .build()
                .map_err(|e| e.to_string())?;
            staged
                .enqueue(&state.audit, &mut tx, event)
                .await
                .map_err(|e| e.to_string())?;
            written += 1;
        }
    }
    staged.commit(&state.audit, tx).await.map_err(|e| e.to_string())?;
    swept.audited += written;
    for _ in 0..written {
        crate::metrics::impersonation("ended");
    }
    Ok(())
}

/// One pass over every tenant. A tenant that fails is logged with its id only and left for the
/// next pass.
pub async fn pass(state: &Identity) -> Swept {
    let mut swept = Swept::default();
    for tenant in state.tenants.all() {
        let Ok(id) = kn_db::TenantId::from_uuid(tenant.id) else {
            continue;
        };
        let scope = crate::store::scope(id);
        for step in [Step::Recheck, Step::Audit] {
            let result = match step {
                Step::Recheck => recheck(state, tenant.id, &scope, &mut swept).await,
                Step::Audit => audit(state, tenant.id, &scope, &mut swept).await,
            };
            if let Err(error) = result {
                swept.failed += 1;
                tracing::warn!(%error, tenant_id = %tenant.id, "impersonation sweep failed");
            }
        }
    }
    swept
}

#[derive(Clone, Copy)]
enum Step {
    Recheck,
    Audit,
}

/// The `impersonation sweep` task: runs until `cancel`.
pub async fn run(state: AppState, cancel: CancellationToken) {
    loop {
        pass(&state).await;
        let wait = state
            .settings
            .platform()
            .impersonation_sweep()
            .max(Duration::from_secs(1));
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(wait) => {}
        }
    }
}
