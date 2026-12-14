//! Link resolution (kn-dev spec p5/06 C10–C13), the offer check (Callback step 11) and the one
//! `TenantTx` under the user's lock that re-reads the link and writes the link,
//! `federated-identity.linked`, the session and `lastSignInAt`.
//!
//! A linked identity signs in by its link alone; an unlinked one joins an existing user only on
//! proof: an email the IdP verified, equal to the user's (ASCII case-insensitive), and the
//! provider's link rule. A grant holder never signs in by federation (C13). Core is read before
//! the transaction opens (rule 8); the transaction re-reads the link under the lock, so an unlink
//! that committed first wins.

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::provision::{self, Identified, Refused};
use super::reasons;
use crate::audit::attempt::Attempt;
use crate::audit::{Staged, events};
use crate::core_client::provisioning::{Mode, Outcome, Provisioned};
use crate::core_client::sign_in::{OidcProvider, SignInMethod};
use crate::core_client::{CoreError, LiveAssignment, LoginMatch, Principal};
use crate::store::sql::UserLock;
use crate::store::sql::federation::{self as links, VIA_CONFIRM_PASSWORD, VIA_VERIFIED_EMAIL};
use crate::web::{Identity, TenantCtx};

/// `linkRule` `verified-email`.
pub const RULE_VERIFIED_EMAIL: &str = "verified-email";
/// `linkRule` `confirm-password`, the default (D1).
pub const RULE_CONFIRM_PASSWORD: &str = "confirm-password";
/// `emailTrust` `asserted`: every email the IdP sends counts as verified.
pub const TRUST_ASSERTED: &str = "asserted";

/// Why a step stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// A refusal: its `sign-in.failed` reason and the user, once identified.
    Refused(&'static str, Option<Uuid>),
    /// Core, the database or KV: the `503` page.
    Unavailable,
}

/// The verified identity of a callback.
pub struct Claimed<'a> {
    /// The `oidc-providers` row's name.
    pub provider: &'a str,
    /// The state's issuer.
    pub issuer: &'a str,
    /// `sub`.
    pub subject: &'a Secret<String>,
    /// `email`.
    pub email: Option<&'a str>,
    /// `email_verified`.
    pub email_verified: bool,
    /// The verified ID token's payload (kn-dev spec p5/07: only the named claims are sent).
    pub claims: &'a Map<String, Value>,
}

impl Claimed<'_> {
    /// The identity a provisioning call names.
    pub fn identified(&self) -> Identified<'_> {
        Identified {
            provider: self.provider,
            issuer: self.issuer,
            subject: self.subject,
            claims: self.claims,
        }
    }
}

/// What resolution found.
#[derive(Debug)]
pub enum Resolved {
    /// A link of this identity: sign in by it.
    Linked {
        /// The link.
        link: Uuid,
        /// The user (after a reapply, the answered user).
        user: LoginMatch,
        /// `updated` when a reapply wrote (kn-dev spec p5/07 → `sign-in.succeeded`).
        provisioned: Option<&'static str>,
    },
    /// An unlinked identity core just provisioned (kn-dev spec p5/07 → Create): the `jit` link,
    /// then the user checks.
    Provisioned(Provisioned),
    /// An unlinked identity the rule `verified-email` links at once.
    Link {
        /// The user (after a reapply, the answered user).
        user: LoginMatch,
        /// `updated` when a reapply wrote (kn-dev spec p5/07 → `sign-in.succeeded`).
        provisioned: Option<&'static str>,
    },
    /// An unlinked identity the rule `confirm-password` links after the user's password.
    Confirm {
        /// The user.
        user: LoginMatch,
    },
}

/// A lookup match of a principal (the linked path reads the user by id, not by email).
pub fn match_of(p: &Principal) -> LoginMatch {
    LoginMatch {
        user_id: p.user_id,
        email: p.email.clone().unwrap_or_default(),
        profile_id: p.profile_id,
        profile_name: p.profile_name.clone(),
        user_type: p.user_type.clone(),
        display_name: p.name().to_owned(),
        first_name: None,
        last_name: None,
        updated_at: None,
        status_changed_at: p.status_changed_at,
        email_verified: p.email_verified,
        // Read by the offer check (kn-dev spec p9/02 R11, R33).
        assignments: Vec::new(),
    }
}

/// The user checks of C11, C13 and the offer check, on the current principal: `ACTIVE`, no
/// platform-admin grant now, offered the method (it allows one of the user's live assignments,
/// kn-dev spec p9/02 R33). Answers the principal and those assignments.
///
/// # Errors
///
/// The refusal, or [`Stop::Unavailable`].
pub async fn admit_user(
    state: &Identity,
    ctx: &TenantCtx,
    method: &SignInMethod,
    user: Uuid,
) -> Result<(Principal, Vec<LiveAssignment>), Stop> {
    let principal = check_user(state, ctx, user).await?;
    let live = live_of(state, ctx, &principal).await?;
    if !crate::assignments::allows_any(method, &principal.user_type, &live) {
        return Err(Stop::Refused(reasons::NOT_OFFERED, Some(user)));
    }
    Ok((principal, live))
}

/// `user`'s live assignments (kn-dev spec p9/02 R33), through core's lookup by its address.
async fn live_of(state: &Identity, ctx: &TenantCtx, principal: &Principal) -> Result<Vec<LiveAssignment>, Stop> {
    crate::assignments::live_of(state, ctx.id(), principal.user_id, principal.email.as_deref())
        .await
        .map_err(|_| Stop::Unavailable)
}

/// The user check of C11 and C13 without the offer check: `ACTIVE` (a `PENDING_ACTIVATION` user
/// is `pending-activation`, kn-dev spec p5/07 C9), no platform-admin grant now.
///
/// # Errors
///
/// The refusal, or [`Stop::Unavailable`].
pub async fn check_user(state: &Identity, ctx: &TenantCtx, user: Uuid) -> Result<Principal, Stop> {
    // Kn-dev spec p9/02 C14: the platform-admin flag needs the root read.
    let principal = match state
        .core
        .principal_at(ctx.id(), user, crate::core_client::At::Root)
        .await
    {
        Ok(p) if p.tenant_id == ctx.id() && p.user_id == user => p,
        Ok(_) | Err(CoreError::NotFound) => return Err(Stop::Refused(reasons::USER_NOT_ACTIVE, Some(user))),
        Err(CoreError::Unavailable(_)) => return Err(Stop::Unavailable),
    };
    if principal.status == provision::PENDING {
        return Err(Stop::Refused(reasons::PENDING_ACTIVATION, Some(user)));
    }
    if principal.status != "ACTIVE" {
        return Err(Stop::Refused(reasons::USER_NOT_ACTIVE, Some(user)));
    }
    if principal.platform_admin {
        return Err(Stop::Refused(reasons::GRANT_HOLDER, Some(user)));
    }
    Ok(principal)
}

/// Resolves a verified identity to a user (C10–C13, step 11). Kn-identity writes nothing here;
/// core may (kn-dev spec p5/07: the create branch and the reapply).
///
/// # Errors
///
/// The refusal, or [`Stop::Unavailable`].
pub async fn resolve(
    state: &Identity,
    ctx: &TenantCtx,
    method: &SignInMethod,
    provider: &OidcProvider,
    claimed: &Claimed<'_>,
) -> Result<Resolved, Refused> {
    let scope = ctx.scope().ok_or(Stop::Unavailable)?;
    let existing = async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/link"))
            .await
            .ok()?;
        let found = links::by_subject(&mut tx, claimed.issuer, claimed.subject.expose())
            .await
            .ok()?;
        tx.commit().await.ok()?;
        Some(found)
    }
    .await
    .ok_or(Stop::Unavailable)?;
    if let Some(link) = existing {
        return linked(state, ctx, method, provider, claimed, link.id, link.user_id).await;
    }
    let Some(email) = claimed.email.filter(|e| !e.is_empty()) else {
        return Err(Stop::Refused(reasons::EMAIL_UNVERIFIED, None).into());
    };
    if !(claimed.email_verified || provider.email_trust == TRUST_ASSERTED) {
        return Err(Stop::Refused(reasons::EMAIL_UNVERIFIED, None).into());
    }
    let found = match state.core.lookup(ctx.id(), email).await {
        // ASCII case-insensitive only: a lookup that folds more is no match (C11).
        Ok(m) if m.email.eq_ignore_ascii_case(email) => m,
        Ok(_) | Err(CoreError::NotFound) => {
            // Kn-dev spec p5/07 → Create: where p5/06 refuses `no-account`.
            return match provider.provisioning.as_ref().filter(|p| p.create) {
                Some(provisioning) => provision::call(
                    state,
                    ctx,
                    provisioning,
                    &claimed.identified(),
                    Mode::Create,
                    Some(email),
                    None,
                )
                .await
                .map(Resolved::Provisioned),
                None => Err(Stop::Refused(reasons::NO_ACCOUNT, None).into()),
            };
        }
        Err(CoreError::Unavailable(_)) => return Err(Stop::Unavailable.into()),
    };
    // After the lookup, so the refusal names the user the identity matched (C17): `never` links
    // nobody, whoever it is.
    if provider.link_rule != RULE_VERIFIED_EMAIL && provider.link_rule != RULE_CONFIRM_PASSWORD {
        return Err(Stop::Refused(reasons::LINK_NOT_ALLOWED, Some(found.user_id)).into());
    }
    if provider.link_rule == RULE_VERIFIED_EMAIL {
        // Kn-dev spec p5/07 C8, D4: the sign-in that links by verified email is a sign-in through
        // the provider, so it reapplies like a linked one (only `confirm-password`'s first link
        // does not).
        let principal = check_user(state, ctx, found.user_id).await?;
        let user = LoginMatch {
            profile_id: principal.profile_id,
            profile_name: principal.profile_name.clone(),
            user_type: principal.user_type.clone(),
            ..found
        };
        let (user, provisioned) = reapply_and_offer(state, ctx, method, provider, claimed, user).await?;
        return Ok(Resolved::Link { user, provisioned });
    }
    let (principal, assignments) = admit_user(state, ctx, method, found.user_id).await?;
    let user = LoginMatch {
        profile_id: principal.profile_id,
        profile_name: principal.profile_name.clone(),
        user_type: principal.user_type.clone(),
        assignments,
        ..found
    };
    Ok(Resolved::Confirm { user })
}

/// A linked identity: the user check, then [`reapply_and_offer`].
async fn linked(
    state: &Identity,
    ctx: &TenantCtx,
    method: &SignInMethod,
    provider: &OidcProvider,
    claimed: &Claimed<'_>,
    link: Uuid,
    user: Uuid,
) -> Result<Resolved, Refused> {
    let principal = check_user(state, ctx, user).await?;
    let (found, provisioned) = reapply_and_offer(state, ctx, method, provider, claimed, match_of(&principal)).await?;
    Ok(Resolved::Linked {
        link,
        user: found,
        provisioned,
    })
}

/// The reapply when the provider has `reapply: true` (kn-dev spec p5/07 → Reapply), on a user who
/// passed the user check, then the offer check on the answered user: the user and `updated` when
/// the reapply wrote.
async fn reapply_and_offer(
    state: &Identity,
    ctx: &TenantCtx,
    method: &SignInMethod,
    provider: &OidcProvider,
    claimed: &Claimed<'_>,
    mut found: LoginMatch,
) -> Result<(LoginMatch, Option<&'static str>), Refused> {
    let user = found.user_id;
    let mut provisioned = None;
    if let Some(provisioning) = provider.provisioning.as_ref().filter(|p| p.reapply) {
        let answer = provision::call(
            state,
            ctx,
            provisioning,
            &claimed.identified(),
            Mode::Reapply,
            None,
            Some(user),
        )
        .await?;
        if answer.user.user_id != user {
            return Err(Stop::Unavailable.into());
        }
        if answer.outcome == Outcome::Updated {
            provisioned = Some(provision::UPDATED);
        }
        found = LoginMatch {
            profile_id: answer.user.profile_id,
            profile_name: answer.user.profile_name.clone(),
            ..found
        };
    }
    // Kn-dev spec p9/02 R33: the live assignments after the reapply, which may have changed them.
    found.assignments = crate::assignments::live_of(state, ctx.id(), user, Some(found.email.as_str()))
        .await
        .map_err(|_| Stop::Unavailable)?;
    if !crate::assignments::allows_any(method, &found.user_type, &found.assignments) {
        return Err(Stop::Refused(reasons::NOT_OFFERED, Some(user)).into());
    }
    Ok((found, provisioned))
}

/// How the transaction uses the identity.
#[derive(Debug)]
pub enum Plan {
    /// Sign in by the link `id` (re-read under the lock).
    Existing(Uuid),
    /// Write a new link, made `via` (`verified-email` or `confirm-password`).
    New(&'static str),
}

impl Plan {
    /// The new link of a link rule.
    pub fn new_by_password() -> Self {
        Self::New(VIA_CONFIRM_PASSWORD)
    }

    /// The new link of `verified-email`.
    pub fn new_by_email() -> Self {
        Self::New(VIA_VERIFIED_EMAIL)
    }
}

/// The link part of the sign-in transaction, under `lock` (the user's): re-reads the link and
/// stamps it, or writes a new one and stages `federated-identity.linked`. The link's id.
///
/// # Errors
///
/// `already-linked` (one identity per user per issuer, D5; a concurrent sign-in linked first),
/// `no-account` when the link is gone (an unlink committed first, C14), or unavailable.
#[allow(clippy::too_many_arguments)]
pub async fn write(
    state: &Identity,
    attempt: &Attempt,
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    staged: &mut Staged,
    plan: &Plan,
    issuer: &str,
    subject: &Secret<String>,
    provider: &str,
    email: &str,
) -> Result<Uuid, Stop> {
    let user = lock.user();
    let current = links::by_subject(tx, issuer, subject.expose())
        .await
        .map_err(|_| Stop::Unavailable)?;
    match plan {
        Plan::Existing(id) => {
            match current {
                Some(link) if link.id == *id && link.user_id == user => {}
                _ => return Err(Stop::Refused(reasons::NO_ACCOUNT, Some(user))),
            }
            if !links::signed_in(tx, lock, *id, provider)
                .await
                .map_err(|_| Stop::Unavailable)?
            {
                return Err(Stop::Refused(reasons::NO_ACCOUNT, Some(user)));
            }
            Ok(*id)
        }
        Plan::New(via) => {
            if current.is_some()
                || links::of_user_and_issuer(tx, lock, issuer)
                    .await
                    .map_err(|_| Stop::Unavailable)?
                    .is_some()
            {
                return Err(Stop::Refused(reasons::ALREADY_LINKED, Some(user)));
            }
            let id = Uuid::now_v7();
            if !links::insert(tx, lock, id, provider, issuer, subject.expose(), via, email)
                .await
                .map_err(|_| Stop::Unavailable)?
            {
                return Err(Stop::Refused(reasons::ALREADY_LINKED, Some(user)));
            }
            let event = attempt
                .stamp(events::federated_identity_linked(user, id, provider, via))
                .build()
                .map_err(|_| Stop::Unavailable)?;
            staged
                .enqueue(&state.audit, tx, event)
                .await
                .map_err(|_| Stop::Unavailable)?;
            crate::metrics::federated_identity_linked(via);
            Ok(id)
        }
    }
}

/// Whether the locked user already has a link of `issuer` (the confirmation page is not offered
/// then: `already-linked`).
///
/// # Errors
///
/// Unavailable.
pub async fn has_issuer_link(state: &Identity, ctx: &TenantCtx, user: Uuid, issuer: &str) -> Result<bool, Stop> {
    let scope = ctx.scope().ok_or(Stop::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/link"))
        .await
        .map_err(|_| Stop::Unavailable)?;
    let lock = crate::store::sql::lock_user(&mut tx, user)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let found = links::of_user_and_issuer(&mut tx, &lock, issuer)
        .await
        .map_err(|_| Stop::Unavailable)?;
    tx.commit().await.map_err(|_| Stop::Unavailable)?;
    Ok(found.is_some())
}

/// The session's `auth_time`: the ID token's, never later than `now`, else `now`.
pub fn auth_time(claimed: Option<Timestamp>, now: Timestamp) -> Timestamp {
    claimed.map_or(now, |at| at.min(now))
}

/// The confirmation page's email: the first character, then `***`, then the domain.
pub fn masked(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => {
            let first: String = local.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        None => "***".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_the_local_part() {
        assert_eq!(masked("ada@example.test"), "a***@example.test");
        assert_eq!(masked("nope"), "***");
    }

    /// The session's `auth_time` is the IdP's, never in the future.
    #[test]
    fn auth_time_is_the_idps_but_never_later_than_now() {
        let now: Timestamp = "2026-11-17T12:00:00Z".parse().unwrap_or(Timestamp::UNIX_EPOCH);
        let earlier: Timestamp = "2026-11-17T11:00:00Z".parse().unwrap_or(Timestamp::UNIX_EPOCH);
        let later: Timestamp = "2026-11-17T13:00:00Z".parse().unwrap_or(Timestamp::UNIX_EPOCH);
        assert_eq!(auth_time(Some(earlier), now), earlier);
        assert_eq!(auth_time(Some(later), now), now);
        assert_eq!(auth_time(None, now), now);
    }
}
