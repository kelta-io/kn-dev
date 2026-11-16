//! Purpose-aware emailed capability redemption. Core P/subject observations and password
//! hashing happen outside B; the actual target, names, generation and epoch are checked after
//! metadata/user/link locks on one ordinary tenant transaction. No sign-in is created.
use super::{crypto::Purpose, fence, store};
use crate::{
    audit::{
        Staged,
        attempt::Attempt,
        events,
        links::{self, Acting},
    },
    core_client::security::{self, Generation},
    password::policy,
    store::{
        revoke::{Reason, Revocations, Selector},
        sql,
    },
};
use kn_config::Secret;
use kn_db::TenantId;
use tokio::time::Instant;

/// Closed result for the existing claim HTML route; no token/password is retained here.
pub enum Outcome {
    /// Successful password mutation; optional configured UI base for the sign-in link.
    Changed(Option<String>),
    /// Capability no longer matches; render the existing expired page.
    Expired,
    /// Current password policy failed; render the existing form with these safe errors.
    Invalid(Vec<crate::pages::copy::Message>),
}
/// Constant dependency failure, never raw password/SQL/Core diagnostics.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("identity claim redemption unavailable")]
pub struct Unavailable;

/// Redeems a captured purpose/generation/epoch capability within one original request budget.
#[allow(clippy::too_many_arguments, reason = "one request's captured values")]
pub async fn apply(
    state: &crate::web::Identity,
    attempt: &Attempt,
    tenant: TenantId,
    link: &sql::OpenLink,
    hash: &Secret<[u8; 32]>,
    password: Secret<String>,
    confirm: &str,
    deadline: Instant,
) -> Result<Outcome, Unavailable> {
    tokio::time::timeout_at(
        deadline,
        run(state, attempt, tenant, link, hash, password, confirm, deadline),
    )
    .await
    .map_err(|_| Unavailable)?
}
#[allow(clippy::too_many_arguments, reason = "one request's captured values")]
async fn run(
    state: &crate::web::Identity,
    attempt: &Attempt,
    tenant: TenantId,
    link: &sql::OpenLink,
    hash: &Secret<[u8; 32]>,
    password: Secret<String>,
    confirm: &str,
    deadline: Instant,
) -> Result<Outcome, Unavailable> {
    let generation = link.subject_generation.as_deref().ok_or(Unavailable)?;
    let generation = Generation::parse(generation, tenant.as_uuid(), link.user_id).map_err(|_| Unavailable)?;
    let epoch = link.credential_epoch.filter(|v| *v > 0).ok_or(Unavailable)?;
    let purpose = Purpose::parse(&link.purpose).map_err(|_| Unavailable)?;
    if !matches!(purpose, Purpose::FirstPassword | Purpose::AdminReset) {
        return Err(Unavailable);
    }
    let policy = state
        .core
        .password_policy(tenant.as_uuid(), deadline)
        .await
        .map_err(|_| Unavailable)?;
    let values = state.settings.tenant(tenant).await.map_err(|_| Unavailable)?;
    let mut errors = policy::violations(&policy.rules(), password.expose(), "", "");
    if password.expose() != confirm {
        errors.push(crate::pages::PASSWORDS_DIFFER.into());
    }
    if !errors.is_empty() {
        return Ok(Outcome::Invalid(errors));
    }
    let hashed = state
        .hasher
        .hash(password.clone(), policy.argon2(), values.hash_queue())
        .await
        .map_err(|_| Unavailable)?
        .ok_or(Unavailable)?;
    let scope = crate::store::scope(tenant);
    loop {
        let observation = match state
            .core
            .security_subject(tenant.as_uuid(), link.user_id, deadline)
            .await
        {
            Ok(value) => Some(value),
            Err(security::Error::NotFound) => None,
            Err(_) => return Err(Unavailable),
        };
        let mut tx = state.db.begin_tenant(&scope).await.map_err(|_| Unavailable)?;
        let lock = fence::lock(&mut tx, link.user_id, deadline)
            .await
            .map_err(|_| Unavailable)?;
        let current = if let Some(observation) = observation {
            match fence::target(&mut tx, &lock, &observation, deadline).await {
                Ok(value) => value,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Unavailable)?;
                    continue;
                }
                Err(_) => return Err(Unavailable),
            }
        } else {
            if core_identity_data::security::target(&mut tx, link.user_id)
                .await
                .map_err(|_| Unavailable)?
                .is_some()
            {
                tx.rollback().await.map_err(|_| Unavailable)?;
                continue;
            }
            None
        };
        let Some(current) = current else {
            tx.rollback().await.map_err(|_| Unavailable)?;
            return Ok(Outcome::Expired);
        };
        if !policy.current(tenant.as_uuid(), current.now) {
            return Err(Unavailable);
        }
        policy
            .bind_deadline(&mut tx, current.now, current.clock_started)
            .map_err(|_| Unavailable)?;
        if !current.active_internal()
            || current.generation != generation
            || current.recipient() != Some(link.login.as_str())
            || (current.protected && !link.minted_by_platform_admin)
        {
            let reason = if current.protected && !link.minted_by_platform_admin {
                "grant-holder"
            } else {
                "user-changed"
            };
            sql::revoke_link(&mut tx, link.id, reason)
                .await
                .map_err(|_| Unavailable)?;
            sqlx::query("UPDATE identity.delivery_intent SET state='CANCELED',sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND link_id=$3 AND state IN ('PENDING','RETRYING')")
                .bind(tenant.as_uuid()).bind(link.user_id).bind(link.id).execute(tx.conn()).await.map_err(|_|Unavailable)?;
            let mut staged = Staged::new();
            links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), link.user_id)
                .await
                .map_err(|_| Unavailable)?;
            staged.commit(&state.audit, tx).await.map_err(|_| Unavailable)?;
            crate::claim::audit(
                "claim_link.refused",
                link.id,
                tenant.as_uuid(),
                link.user_id,
                None,
                Some(reason),
            );
            return Ok(Outcome::Expired);
        }
        // Display-name changes need not alter the semantic subject tuple. Cheap personal-data
        // checks therefore use CURRENT same-transaction fields after the expensive hash too.
        let Some(recipient) = current.recipient() else {
            return Err(Unavailable);
        };
        let errors = policy::violations(&policy.rules(), password.expose(), recipient, &current.row.display_name);
        if !errors.is_empty() {
            tx.rollback().await.map_err(|_| Unavailable)?;
            return Ok(Outcome::Invalid(errors));
        }
        let Some(open) = sql::open_link(&mut tx, hash, true).await.map_err(|_| Unavailable)? else {
            return Ok(Outcome::Expired);
        };
        if open.id != link.id
            || open.user_id != link.user_id
            || open.purpose != link.purpose
            || open.subject_generation.as_deref() != Some(generation.as_str())
            || open.credential_epoch != Some(epoch)
            || store::credential_epoch(&mut tx, &lock).await.map_err(|_| Unavailable)? != epoch
        {
            return Ok(Outcome::Expired);
        }
        let credential = sql::credential_for_update(&mut tx, &lock)
            .await
            .map_err(|_| Unavailable)?;
        if (purpose == Purpose::FirstPassword && credential.is_some())
            || (purpose == Purpose::AdminReset && !credential.as_ref().is_some_and(|value| value.force_change))
        {
            return Ok(Outcome::Expired);
        }
        // Mark consumed before the credential helper cancels all OTHER open links. Every
        // subsequent failure rolls back this consumption and the password/grant writes.
        if !sql::redeem_link(&mut tx, link.id).await.map_err(|_| Unavailable)? {
            return Ok(Outcome::Expired);
        }
        let changed = if let Some(credential) = credential {
            sql::change_password(&mut tx, &lock, credential.id, &credential.password_hash, &hashed)
                .await
                .map_err(|_| Unavailable)?
        } else {
            sql::insert_credential(&mut tx, link.user_id, &hashed, false)
                .await
                .map_err(|_| Unavailable)?
        };
        if !changed {
            return Ok(Outcome::Expired);
        }
        store::cancel_links(&mut tx, &lock).await.map_err(|_| Unavailable)?;
        sqlx::query("UPDATE identity.delivery_intent SET state='CANCELED',sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND link_id=$3 AND state IN ('PENDING','RETRYING')")
            .bind(tenant.as_uuid()).bind(link.user_id).bind(link.id).execute(tx.conn()).await.map_err(|_|Unavailable)?;
        let changed_at = sql::fresh_now(&mut tx).await.map_err(|_| Unavailable)?;
        let notice = super::notices::enqueue(
            state,
            &mut tx,
            &lock,
            &current,
            super::notices::Transition::PasswordChanged(changed_at),
        )
        .await
        .map_err(|_| Unavailable)?;
        let mut revocations = Revocations::new();
        revocations
            .revoke(&state.outbox, &mut tx, &lock, Selector::User, Reason::PasswordChange)
            .await
            .map_err(|_| Unavailable)?;
        // The redeemer is the link's user, so its events draw on `ordinary`.
        let mut audit = Staged::new();
        let event = attempt
            .stamp(events::claim_link_redeemed(link.user_id, link.id))
            .build()
            .map_err(|_| Unavailable)?;
        audit
            .enqueue(&state.audit, &mut tx, event)
            .await
            .map_err(|_| Unavailable)?;
        let actor = Acting::user(link.user_id);
        links::stage_revoked(&state.audit, &mut tx, &mut audit, &actor, link.user_id)
            .await
            .map_err(|_| Unavailable)?;
        revocations
            .commit_audited(&state.outbox, tx, vec![notice], audit, &state.audit)
            .await
            .map_err(|_| Unavailable)?;
        return Ok(Outcome::Changed(values.ui_base_url()));
    }
}
