//! The operator runners' work (kn-dev spec p5/05 C5, C11 → Break-glass), here so it is tested
//! with kn-identity's harness: kn-identity-admin's `kn identity-mfa-rewrap` and
//! `kn identity-mfa-reset` only read their config, build what these need and print the counts.

use kn_audit::Actor;
use kn_db::{Db, TenantId};
use uuid::Uuid;

use super::seal::{SeedKeys, factor_aad};
use super::store;
use crate::audit::{Staged, events};
use crate::delivery::fence;
use crate::store::sql;
use crate::web::Identity;

/// What a rewrap of one tenant (or all) found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RewrapCounts {
    /// Sealed under a previous key, now under the current one.
    pub rewrapped: u64,
    /// Already under the current key.
    pub current: u64,
    /// Opens under no key of the ring: the factor takes only a recovery code.
    pub unreadable: u64,
}

impl RewrapCounts {
    /// Adds `other`.
    pub fn add(&mut self, other: Self) {
        self.rewrapped += other.rewrapped;
        self.current += other.current;
        self.unreadable += other.unreadable;
    }
}

/// Rewraps every factor of `tenant` that a previous key sealed (C5): one `TenantTx` lists the
/// factors, then each is rewrapped in its own `TenantTx` under its user's lock. A factor that
/// changed meanwhile (reset, or rewrapped by a challenge) is counted as it is now.
///
/// # Errors
///
/// The database.
pub async fn rewrap_tenant(db: &Db, keys: &SeedKeys, tenant: TenantId) -> Result<RewrapCounts, sqlx::Error> {
    let scope = crate::store::scope(tenant);
    let owners = {
        let mut tx = db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/ops"))
            .await
            .map_err(db_error)?;
        let owners = store::factor_owners(&mut tx).await?;
        tx.commit().await.map_err(db_error)?;
        owners
    };
    let mut counts = RewrapCounts::default();
    for (id, user) in owners {
        let mut tx = db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/ops"))
            .await
            .map_err(db_error)?;
        let lock = sql::lock_user(&mut tx, user).await?;
        let Some(factor) = store::factor_for_update(&mut tx, &lock).await?.filter(|f| f.id == id) else {
            continue;
        };
        if factor.key_id == keys.current_id() {
            counts.current += 1;
            continue;
        }
        let aad = factor_aad(tenant.as_uuid(), user, id);
        let Ok(opened) = keys.open(factor.seed_sealed.expose(), &factor.key_id, &aad) else {
            counts.unreadable += 1;
            tracing::error!(
                action = "mfa.seed_unreadable",
                tenant_id = %tenant.as_uuid(),
                factor_id = %id,
                "a TOTP seed opens under no key of the ring"
            );
            continue;
        };
        let Ok(sealed) = keys.seal(opened.seed.expose(), &aad) else {
            counts.unreadable += 1;
            continue;
        };
        if store::rewrap(&mut tx, &lock, id, &factor.key_id, &sealed.bytes, &sealed.key_id).await? {
            tx.commit().await.map_err(db_error)?;
            counts.rewrapped += 1;
        }
    }
    Ok(counts)
}

fn db_error(e: kn_db::DbError) -> sqlx::Error {
    sqlx::Error::Protocol(e.to_string())
}

/// Why an operator reset did not run.
#[derive(Debug, thiserror::Error)]
pub enum OperatorResetError {
    /// The user has no factor (exit `1`).
    #[error("the user has no second factor")]
    NoFactor,
    /// The database, KV, core or the outbox failed; nothing changed.
    #[error("the reset could not run: {0}")]
    Failed(&'static str),
}

/// The break-glass reset of `user`'s factor in `tenant` (C11 → Break-glass): the transaction a
/// `DELETE I/mfa-factors/{id}` runs, with `mfa.reset`'s actor `operator`. Answers the sessions
/// it ended.
///
/// # Errors
///
/// [`OperatorResetError`].
pub async fn operator_reset(state: &Identity, tenant: Uuid, user: Uuid) -> Result<u32, OperatorResetError> {
    let failed = OperatorResetError::Failed;
    let tenant_id = TenantId::from_uuid(tenant).map_err(|_| failed("tenant"))?;
    let scope = crate::store::scope(tenant_id);
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    // Core's observation first: no remote call with the transaction open.
    let observed = match state.core.security_subject(tenant, user, deadline).await {
        Ok(observed) => Some(observed),
        Err(crate::core_client::security::Error::NotFound) => None,
        Err(_) => return Err(failed("core")),
    };
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/ops"))
        .await
        .map_err(|_| failed("database"))?;
    let lock = fence::lock(&mut tx, user, deadline)
        .await
        .map_err(|_| failed("user lock"))?;
    let current = match &observed {
        Some(observed) => fence::target(&mut tx, &lock, observed, deadline)
            .await
            .map_err(|_| failed("user observation"))?,
        None => None,
    };
    let factor = store::factor_for_update(&mut tx, &lock)
        .await
        .map_err(|_| failed("database"))?
        .ok_or(OperatorResetError::NoFactor)?;
    let now = sql::fresh_now(&mut tx).await.map_err(|_| failed("database"))?;
    let done = super::api::reset_locked(state, &mut tx, &lock, current.as_ref(), factor.id, now)
        .await
        .map_err(|_| failed("reset"))?
        .ok_or(OperatorResetError::NoFactor)?;
    let event = events::mfa_reset(user, done.sessions)
        .actor(Actor::operator())
        .build()
        .map_err(|_| failed("audit"))?;
    let mut staged = Staged::new();
    staged
        .enqueue(&state.audit, &mut tx, event)
        .await
        .map_err(|_| failed("audit"))?;
    done.revocations
        .commit_audited(&state.outbox, tx, done.wakes, staged, &state.audit)
        .await
        .map_err(|_| failed("commit"))?;
    super::api::log_reset(tenant, user, done.sessions);
    Ok(done.sessions)
}
