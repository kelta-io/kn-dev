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
    password::{history, policy},
    store::{
        revoke::{Reason, Revocations, Selector},
        sql,
    },
};
use kn_config::Secret;
use kn_db::TenantId;
use tokio::time::Instant;

/// A committed password set.
#[derive(Debug)]
pub struct Changed {
    /// The configured UI base for the sign-in link.
    pub base: Option<String>,
    /// The link's purpose.
    pub purpose: Purpose,
    /// The link was a mailed link (kn-dev spec p5/03 → Terms): its address is now proven.
    pub mailed: bool,
}

/// Closed result for the existing claim HTML route; no token/password is retained here.
pub enum Outcome {
    /// Successful password mutation.
    Changed(Changed),
    /// Capability no longer matches; render the existing expired page.
    Expired,
    /// Current password policy failed; render the existing form with these safe errors.
    Invalid(Vec<crate::pages::copy::Message>),
    /// `identity.password.history-refusal-limit` (kn-dev spec p5/04 C6): `429` with
    /// `Retry-After`, the form showing "Too many attempts. Try again later.".
    TooMany(std::time::Duration),
    /// The hashing queue lacks the units the history check needs: `503` with `Retry-After: 1`.
    Busy,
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
    // kn-dev spec p5/03 → The reset, step 1: only a credential purpose sets a password; another
    // link answers the expired page and is neither spent nor revoked.
    if !purpose.sets_password() {
        return Ok(Outcome::Expired);
    }
    // Step 3's facts read outside the locks: the switch, the method and the grant-holder bit.
    let unrecoverable = if purpose == Purpose::PasswordReset {
        crate::recovery::unrecoverable(state, tenant, link.user_id)
            .await
            .map_err(|_| Unavailable)?
    } else {
        None
    };
    // Kn-dev spec p9/09 R29: the tenant's policy tightened by every live assignment's (core's
    // lookup in any status: a claim's user is not active yet, and has none).
    let live = match state.core.lookup_any(tenant.as_uuid(), &link.login).await {
        Ok(found) if found.matched.user_id == link.user_id => found.matched.assignments,
        Ok(_) | Err(crate::core_client::CoreError::NotFound) => Vec::new(),
        Err(crate::core_client::CoreError::Unavailable(_)) => return Err(Unavailable),
    };
    let policy = state
        .core
        .password_policy(tenant.as_uuid(), deadline)
        .await
        .map_err(|_| Unavailable)?
        .for_person(&live);
    let values = state.settings.tenant(tenant).await.map_err(|_| Unavailable)?;
    let mut errors = policy::violations(&policy.rules(), password.expose(), "", "");
    if password.expose() != confirm {
        errors.push(crate::pages::PASSWORDS_DIFFER.into());
    }
    if !errors.is_empty() {
        return Ok(Outcome::Invalid(errors));
    }
    // kn-dev spec p5/04 C6: after the rules, the current password (by hash: a link knows no
    // plain text) and the history, outside every lock.
    let limits = history::Limits {
        depth: policy.history_depth(),
        refusal_limit: policy.refusal_limit(),
        argon2: policy.argon2(),
        queue: values.hash_queue(),
    };
    let history::Prepared { hash: hashed, snapshot } = match history::prepare(
        state,
        tenant,
        link.user_id,
        &password,
        history::Current::ByHash,
        limits,
        deadline,
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(history::Refused::Used) => return Ok(Outcome::Invalid(vec![crate::pages::PASSWORD_REUSED.into()])),
        Err(history::Refused::Limited(retry)) => return Ok(Outcome::TooMany(retry)),
        Err(history::Refused::Busy) => return Ok(Outcome::Busy),
        Err(history::Refused::Unavailable) => return Err(Unavailable),
    };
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
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/redeem"))
            .await
            .map_err(|_| Unavailable)?;
        let lock = fence::lock_activating(&mut tx, link.user_id, deadline, link.activates_user)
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
        // Kn-dev spec p9/07 R22 (decided 2026-12-13): an invitation's first-password link
        // activates the `INTERNAL` user it created, which is `PENDING_ACTIVATION` until then.
        let activating = link.activates_user
            && purpose == Purpose::FirstPassword
            && current.invitee_pending()
            && current.row.user_type == "INTERNAL";
        if !(current.active_internal() || activating)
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
            || open.activates_user != link.activates_user
            || store::credential_epoch(&mut tx, &lock).await.map_err(|_| Unavailable)? != epoch
        {
            return Ok(Outcome::Expired);
        }
        let credential = sql::credential_for_update(&mut tx, &lock)
            .await
            .map_err(|_| Unavailable)?;
        // kn-dev spec p5/03 → The reset, step 3: still recoverable. A user without a password who
        // has a federated identity never gets one from a mailbox alone (review finding 5).
        if purpose == Purpose::PasswordReset {
            let federated = credential.is_none()
                && !sql::federation::of_user(&mut tx, link.user_id)
                    .await
                    .map_err(|_| Unavailable)?
                    .is_empty();
            if let Some(reason) = unrecoverable.or(federated.then_some(crate::recovery::NOT_RECOVERABLE)) {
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
        }
        let was_locked = credential
            .as_ref()
            .is_some_and(|c| c.locked_until.is_some() || c.failed_attempts > 0);
        let initial = credential.is_none();
        if (purpose == Purpose::FirstPassword && credential.is_some())
            || (purpose == Purpose::AdminReset && !credential.as_ref().is_some_and(|value| value.force_change))
        {
            return Ok(Outcome::Expired);
        }
        // Nothing replaced the credential or wrote an entry while the history was verified.
        if !snapshot
            .unchanged(&mut tx, &lock, credential.as_ref().map(|c| &c.password_hash))
            .await
            .map_err(|_| Unavailable)?
        {
            tx.rollback().await.map_err(|_| Unavailable)?;
            return Ok(Outcome::Invalid(vec![crate::pages::PASSWORD_CHANGED_MEANWHILE.into()]));
        }
        // Mark consumed before the credential helper cancels all OTHER open links. Every
        // subsequent failure rolls back this consumption and the password/grant writes.
        if !sql::redeem_link(&mut tx, link.id).await.map_err(|_| Unavailable)? {
            return Ok(Outcome::Expired);
        }
        let changed = if let Some(credential) = credential {
            sql::change_password(
                &mut tx,
                &lock,
                credential.id,
                &credential.password_hash,
                &hashed,
                policy.history_depth(),
                policy.node_depth(),
            )
            .await
            .map_err(|_| Unavailable)?
        } else {
            let inserted = sql::insert_credential(&mut tx, link.user_id, &hashed, sql::Standing::Chosen)
                .await
                .map_err(|_| Unavailable)?;
            if inserted {
                sql::set_node_history_depth(&mut tx, &lock, policy.node_depth())
                    .await
                    .map_err(|_| Unavailable)?;
            }
            inserted
        };
        if !changed {
            return Ok(Outcome::Expired);
        }
        // The invitee becomes `ACTIVE` with the password it set, in this transaction: a refused
        // activation (the row changed under the lock's reads) sets nothing.
        if activating
            && !core_identity_data::signin::activate_invitee(&mut tx, link.user_id)
                .await
                .map_err(|_| Unavailable)?
        {
            tx.rollback().await.map_err(|_| Unavailable)?;
            return Ok(Outcome::Expired);
        }
        let mailed = sql::link_mailed(&mut tx, link.id).await.map_err(|_| Unavailable)?;
        store::cancel_links(&mut tx, &lock).await.map_err(|_| Unavailable)?;
        sqlx::query("UPDATE identity.delivery_intent SET state='CANCELED',sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND link_id=$3 AND state IN ('PENDING','RETRYING')")
            .bind(tenant.as_uuid()).bind(link.user_id).bind(link.id).execute(tx.conn()).await.map_err(|_|Unavailable)?;
        let changed_at = sql::fresh_now(&mut tx).await.map_err(|_| Unavailable)?;
        // An activated invitee is told nothing: its account was not active before its first
        // password, which it set itself just now.
        let notice = if activating {
            None
        } else {
            Some(
                super::notices::enqueue(
                    state,
                    &mut tx,
                    &lock,
                    &current,
                    super::notices::Transition::PasswordChanged(changed_at),
                )
                .await
                .map_err(|_| Unavailable)?,
            )
        };
        let mut revocations = Revocations::new();
        revocations
            .revoke(&state.outbox, &mut tx, &lock, Selector::User, Reason::PasswordChange)
            .await
            .map_err(|_| Unavailable)?;
        // The redeemer is the link's user, so its events draw on `ordinary`.
        let mut audit = Staged::new();
        let event = attempt
            .stamp(events::claim_link_redeemed(link.user_id, link.id, purpose.as_str()))
            .build()
            .map_err(|_| Unavailable)?;
        audit
            .enqueue(&state.audit, &mut tx, event)
            .await
            .map_err(|_| Unavailable)?;
        if activating {
            let activated = attempt
                .stamp(events::invitee_activated(link.user_id))
                .build()
                .map_err(|_| Unavailable)?;
            audit
                .enqueue(&state.audit, &mut tx, activated)
                .await
                .map_err(|_| Unavailable)?;
        }
        // kn-dev spec p5/03 → The reset, step 4: every session ends too, and the change and a
        // lifted lock are recorded with `via: PASSWORD_RESET`. The events go before the purge,
        // which cannot roll back.
        let listed = if purpose == Purpose::PasswordReset {
            let listed = crate::password::forced::list_sessions(state, &tx, &lock)
                .await
                .ok_or(Unavailable)?;
            let ended = crate::password::forced::live(&listed);
            let via = Some(crate::recovery::VIA_PASSWORD_RESET);
            let changed = events::password_changed(
                kn_audit::Actor::user(link.user_id),
                link.user_id,
                false,
                initial,
                u32::try_from(ended).unwrap_or(u32::MAX),
                via,
            );
            let changed = attempt.stamp(changed).build().map_err(|_| Unavailable)?;
            audit
                .enqueue(&state.audit, &mut tx, changed)
                .await
                .map_err(|_| Unavailable)?;
            if was_locked {
                let unlocked = Acting::user(link.user_id).on(events::account_unlocked(link.user_id, true, via));
                let unlocked = attempt.stamp(unlocked).build().map_err(|_| Unavailable)?;
                audit
                    .enqueue(&state.audit, &mut tx, unlocked)
                    .await
                    .map_err(|_| Unavailable)?;
            }
            Some(listed)
        } else {
            None
        };
        let actor = Acting::user(link.user_id);
        links::stage_revoked(&state.audit, &mut tx, &mut audit, &actor, link.user_id)
            .await
            .map_err(|_| Unavailable)?;
        if let Some(listed) = listed {
            crate::password::forced::purge_sessions(state, &tx, &lock, listed)
                .await
                .ok_or(Unavailable)?;
        }
        revocations
            .commit_audited(&state.outbox, tx, notice.into_iter().collect(), audit, &state.audit)
            .await
            .map_err(|_| Unavailable)?;
        history::clear_refusals(state, tenant, link.user_id).await;
        return Ok(Outcome::Changed(Changed {
            base: values.ui_base_url(),
            purpose,
            mailed,
        }));
    }
}
