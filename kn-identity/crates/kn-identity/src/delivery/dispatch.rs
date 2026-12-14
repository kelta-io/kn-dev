//! One bounded delivery attempt. Durable ambiguity precedes HTTP; core's broker receives only
//! the original authenticated bytes, outside all SQL/security locks. Recovery repeats this path.
use super::{fence, store};
use crate::{core_client::security, store::sql};
use kn_db::TenantId;
use tokio::time::Instant;
use uuid::Uuid;

/// No successful settlement is inferred from dependency/crypto/storage failure.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("identity delivery attempt unavailable")]
pub struct Unavailable;
impl From<store::Error> for Unavailable {
    fn from(_: store::Error) -> Self {
        Self
    }
}

/// Attempts an EXISTING intent only. An unknown ID has no minting or repair semantics. The
/// attempt retains its original deadline across discovery, observations, locks and Notify.
pub async fn attempt(
    state: &crate::web::Identity,
    tenant: TenantId,
    id: Uuid,
    deadline: Instant,
) -> Result<(), Unavailable> {
    tokio::time::timeout_at(deadline, run(state, tenant, id, deadline))
        .await
        .map_err(|_| Unavailable)?
}
async fn run(state: &crate::web::Identity, tenant: TenantId, id: Uuid, deadline: Instant) -> Result<(), Unavailable> {
    let scope = crate::store::scope(tenant);
    let controls = state.settings.platform().delivery();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/dispatch"))
        .await
        .map_err(|_| Unavailable)?;
    tx.bound_security_deadline(deadline).map_err(|_| Unavailable)?;
    // ID-only discovery: no ciphertext/recipient is read before metadata/user fencing.
    let user: Option<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM identity.delivery_intent WHERE tenant_id=$1 AND id=$2")
            .bind(tenant.as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|_| Unavailable)?;
    tx.rollback().await.map_err(|_| Unavailable)?;
    let Some(user) = user else {
        return Ok(());
    };
    loop {
        let observed = match state.core.security_subject(tenant.as_uuid(), user, deadline).await {
            Ok(value) => Some(value),
            Err(security::Error::NotFound) => None,
            Err(_) => return Err(Unavailable),
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/dispatch"))
            .await
            .map_err(|_| Unavailable)?;
        let lock = fence::lock(&mut tx, user, deadline).await.map_err(|_| Unavailable)?;
        let current = if let Some(observed) = observed {
            match fence::target(&mut tx, &lock, &observed, deadline).await {
                Ok(value) => value,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Unavailable)?;
                    continue;
                }
                Err(_) => return Err(Unavailable),
            }
        } else {
            if core_identity_data::security::target(&mut tx, user)
                .await
                .map_err(|_| Unavailable)?
                .is_some()
            {
                tx.rollback().await.map_err(|_| Unavailable)?;
                continue;
            }
            None
        };
        let Some(intent) = store::intent(&mut tx, &lock, id, controls.max_request_bytes).await? else {
            tx.rollback().await.map_err(|_| Unavailable)?;
            return Ok(());
        };
        if !matches!(intent.state, store::State::Pending | store::State::Retrying) {
            store::erase_confirmed(&mut tx, &lock, id).await?;
            tx.commit().await.map_err(|_| Unavailable)?;
            return Ok(());
        }
        let now = sql::fresh_now(&mut tx).await.map_err(|_| Unavailable)?;
        let expired = intent.expires_at.is_some_and(|value| value <= now);
        // Kn-dev spec p9/07 R22 (decided 2026-12-13): a pending invitee is mailed only the link
        // its node invitation marked as activating it.
        let activating = match intent.identity.link() {
            Some(link) if current.as_ref().is_some_and(fence::Current::invitee_pending) => sqlx::query_scalar(
                "SELECT coalesce((SELECT activates_user FROM identity.claim_link WHERE tenant_id=$1 AND user_id=$2 AND id=$3),false)",
            )
            .bind(tenant.as_uuid())
            .bind(user)
            .bind(link)
            .fetch_one(tx.conn())
            .await
            .map_err(|_| Unavailable)?,
            _ => false,
        };
        let valid_target = current.as_ref().is_some_and(|value| {
            (value.admits(intent.identity.purpose()) || (activating && value.invitee_pending()))
                && value.generation == intent.generation
                && (!value.protected || intent.protected)
        });
        let mut valid = valid_target && !expired;
        if valid {
            let epoch = store::credential_epoch(&mut tx, &lock).await?;
            valid = epoch == intent.credential_epoch;
        }
        if valid && let Some(link) = intent.identity.link() {
            let epoch = store::credential_epoch(&mut tx, &lock).await?;
            let has = sql::has_credential(&mut tx, user).await.map_err(|_| Unavailable)?;
            use super::crypto::Purpose;
            let reset = intent.identity.purpose() == Purpose::AdminReset;
            // Only an invite and an admin reset depend on the credential: a self-service reset,
            // a verification, a sign-in link or a signup link goes whether a password exists or
            // not (kn-dev spec p5/03, p5/10, p5/11).
            let credential_bound = matches!(intent.identity.purpose(), Purpose::FirstPassword | Purpose::AdminReset);
            let link_valid:bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM identity.claim_link WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND subject_generation=$4 AND credential_epoch=$5 AND purpose=$6 AND revoked_at IS NULL AND redeemed_at IS NULL AND expires_at>clock_timestamp())")
                .bind(tenant.as_uuid()).bind(user).bind(link).bind(intent.generation.as_str()).bind(intent.credential_epoch)
                .bind(intent.identity.purpose().as_str()).fetch_one(tx.conn()).await.map_err(|_| Unavailable)?;
            let forced: bool = if reset {
                sqlx::query_scalar("SELECT coalesce((SELECT force_change FROM identity.password_credential WHERE tenant_id=$1 AND user_id=$2),false)")
                .bind(tenant.as_uuid()).bind(user).fetch_one(tx.conn()).await.map_err(|_| Unavailable)?
            } else {
                false
            };
            valid = epoch == intent.credential_epoch
                && (!credential_bound || has == reset)
                && (!reset || forced)
                && link_valid;
        }
        if !valid {
            store::cancel(&mut tx, &lock, id, expired).await?;
            tx.commit().await.map_err(|_| Unavailable)?;
            return Ok(());
        }
        let current = current.ok_or(Unavailable)?;
        let envelope = intent.envelope.as_ref().ok_or(Unavailable)?;
        let request = match state
            .delivery_key
            .open(intent.identity, envelope, controls.max_request_bytes)
        {
            Ok(value) => value,
            Err(_) => {
                store::retry(&mut tx, &lock, id, true, controls.retry_delay).await?;
                tx.commit().await.map_err(|_| Unavailable)?;
                return Err(Unavailable);
            }
        };
        if !store::dispatching(&mut tx, &lock, id, controls.call_timeout.max(controls.retry_delay)).await? {
            tx.rollback().await.map_err(|_| Unavailable)?;
            return Ok(());
        }
        tx.commit().await.map_err(|_| Unavailable)?;
        let remaining = current
            .deadline
            .min(deadline)
            .checked_duration_since(Instant::now())
            .ok_or(Unavailable)?;
        let accepted = state
            .notify
            .accept(tenant.as_uuid(), &request, remaining.min(controls.call_timeout))
            .await;
        // A new ordinary transaction records only this already-dispatched result. It never
        // issues/mints or uses a remote observation as authority to reopen terminal work.
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/dispatch"))
            .await
            .map_err(|_| Unavailable)?;
        let lock = fence::lock(&mut tx, user, deadline).await.map_err(|_| Unavailable)?;
        match accepted {
            Ok(message) => store::accepted(&mut tx, &lock, id, message).await?,
            Err(_) => store::retry(&mut tx, &lock, id, false, controls.retry_delay).await?,
        }
        tx.commit().await.map_err(|_| Unavailable)?;
        return if accepted.is_ok() { Ok(()) } else { Err(Unavailable) };
    }
}
