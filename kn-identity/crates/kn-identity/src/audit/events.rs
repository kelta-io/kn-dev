//! One builder per kn-identity catalog entry: the actor, user, target and details the catalog names.

use kn_audit::details::{
    AccountLocked, AccountUnlocked, ActingPrincipalTokenIssued, ClaimLinkCreated, ClaimLinkRedeemed, ClaimLinkRevoked,
    Coalescing, CredentialReset, DelegatedTokenIssued, DelegationSource, DeviceAuthorizationApproved,
    DeviceAuthorizationDenied, DeviceSessionRevoked, EmailVerificationRequested, EmailVerified,
    FederatedIdentityLinked, FederatedIdentityUnlinked, FederationBackchannelLogout, ImpersonationEnded,
    ImpersonationNoticeFailed, ImpersonationRefused, ImpersonationStarted, MfaEnrolled, MfaLocked, MfaReset,
    PasswordChangeFailed, PasswordChanged, PasswordExpired, PortalSignupCompleted, ServiceTokenIssued,
    SessionAssignmentSwitched, SessionEnded, SignInFailed, SignInSucceeded, TokenDpopMismatch, TokenReuseDetected,
    UserSignedOutEverywhere,
};
use kn_audit::{Actor, AuditEvent, AuditEventBuilder, Target};
use uuid::Uuid;

/// A `target` of type `oauth-client`.
pub fn oauth_client(client_id: &str) -> Target {
    Target::new("oauth-client", client_id, None)
}

/// A `target` of type `claim-link`.
pub fn claim_link(link: Uuid) -> Target {
    Target::new("claim-link", link.to_string(), None)
}

/// `sign-in.succeeded`. `auth_method` is the `auth-methods` row's name (kn-dev spec p5/02 C11);
/// `provider` the `oidc-providers` row of a federated sign-in (kn-dev spec p5/06 C17).
pub fn sign_in_succeeded(
    user: Uuid,
    client_id: &str,
    method: &'static str,
    auth_method: &str,
    provider: Option<&str>,
    forced: bool,
    second: Second,
) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.succeeded")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&SignInSucceeded {
            method: method.to_owned(),
            auth_method: Some(auth_method.to_owned()),
            provider: provider.map(str::to_owned),
            provisioned: None,
            idp_acr_matched: None,
            forced_change: forced,
            purpose: None,
            client_id: None,
            headless: None,
            second_factor: second.0.map(|f| f.as_str().to_owned()),
            recovery_codes_left: second.1,
        })
}

/// `sign-in.succeeded`'s second factor and, with a recovery code, the codes left (kn-dev spec
/// p5/05 C15).
pub type Second = (Option<crate::mfa::SecondFactor>, Option<u32>);

/// The [`Second`] of a completed step.
pub fn second_of(done: &crate::mfa::SecondFactorDone) -> Second {
    (done.second_factor(), done.recovery_codes_left())
}

/// `sign-in.succeeded` of a federated sign-in that just-in-time provisioning wrote (kn-dev spec
/// p5/07 C14): `provisioned` `created` or `updated`.
pub fn federated_sign_in_succeeded(
    user: Uuid,
    client_id: &str,
    auth_method: &str,
    provider: &str,
    provisioned: Option<&str>,
    second: Second,
    idp_acr_matched: bool,
) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.succeeded")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&SignInSucceeded {
            method: crate::oidc::signin::FEDERATION.to_owned(),
            auth_method: Some(auth_method.to_owned()),
            provider: Some(provider.to_owned()),
            provisioned: provisioned.map(str::to_owned),
            // Kn-dev spec p10/14 R17: whether, never the value; absent unless it matched.
            idp_acr_matched: idp_acr_matched.then_some(true),
            forced_change: false,
            purpose: None,
            client_id: None,
            headless: None,
            second_factor: second.0.map(|f| f.as_str().to_owned()),
            recovery_codes_left: second.1,
        })
}

/// `sign-in.succeeded` of a redeemed sign-in link (kn-dev spec p5/10 → The landing and the
/// redemption, step 5): `method` `magic-link`, the `auth-methods` row's name and the link's
/// `purpose`; `client_id` is the pending request's client, when the link resumed one.
pub fn sign_in_link_succeeded(
    user: Uuid,
    client_id: Option<&str>,
    auth_method: &str,
    purpose: &str,
) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.succeeded")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(client_id.map(oauth_client))
        .details(&SignInSucceeded {
            method: crate::core_client::sign_in::MAGIC_LINK_KIND.to_owned(),
            auth_method: Some(auth_method.to_owned()),
            provider: None,
            provisioned: None,
            idp_acr_matched: None,
            forced_change: false,
            purpose: Some(purpose.to_owned()),
            client_id: None,
            headless: None,
            second_factor: None,
            recovery_codes_left: None,
        })
}

/// `sign-in.succeeded` of a link-code redeemed at the token endpoint (kn-dev spec p5/11 → The
/// redemption, step 5): `method` `magic-link`, the `auth-methods` row's name, the link's
/// `purpose` (`MAGIC_LINK` or `PORTAL_SIGNUP`), `clientId` the portal app and `headless: true`.
pub fn headless_sign_in_succeeded(user: Uuid, client_id: &str, auth_method: &str, purpose: &str) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.succeeded")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&SignInSucceeded {
            method: crate::core_client::sign_in::MAGIC_LINK_KIND.to_owned(),
            auth_method: Some(auth_method.to_owned()),
            provider: None,
            provisioned: None,
            idp_acr_matched: None,
            forced_change: false,
            purpose: Some(purpose.to_owned()),
            client_id: Some(client_id.to_owned()),
            headless: Some(true),
            second_factor: None,
            recovery_codes_left: None,
        })
}

/// `portal-signup.completed` (kn-dev spec p5/11 → Activation): core activated the self-signup
/// `user` on its first `200`, so the actor is `system`, the target the user and `clientId` the
/// portal app.
pub fn portal_signup_completed(user: Uuid, client_id: &str) -> AuditEventBuilder {
    AuditEvent::builder("portal-signup.completed")
        .actor(Actor::system())
        .user(Some(user))
        .target(Some(Target::new("user", user.to_string(), None)))
        .details(&PortalSignupCompleted {
            client_id: client_id.to_owned(),
        })
}

/// `sign-in.failed` of a counted attempt (`wrong-password`, `method-not-offered`,
/// `link-confirm-failed`): individual, never coalesced.
fn counted_failure(
    reason: &str,
    user: Uuid,
    login: &str,
    client_id: Option<&str>,
    federation: Option<&super::outcome::Federation>,
) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.failed")
        .actor(Actor::anonymous_login(login))
        .user(Some(user))
        .target(client_id.map(oauth_client))
        .details(&SignInFailed {
            reason: reason.to_owned(),
            provider: federation.map(|f| f.provider.clone()),
            auth_method: federation.map(|f| f.auth_method.clone()),
            idp_error: None,
            check: None,
            code: None,
            claim: None,
            coalescing: None,
            repeats: None,
        })
}

/// `sign-in.failed` with `link-confirm-failed` (kn-dev spec p5/06 C12): a wrong password at the
/// link confirmation, counted like a wrong password.
pub fn link_confirm_failed(
    user: Uuid,
    login: &str,
    client_id: Option<&str>,
    federation: &super::outcome::Federation,
) -> AuditEventBuilder {
    counted_failure("link-confirm-failed", user, login, client_id, Some(federation))
}

/// `federated-identity.linked` (kn-dev spec p5/06 C17): the user links an identity by `via`.
pub fn federated_identity_linked(user: Uuid, identity: Uuid, provider: &str, via: &str) -> AuditEventBuilder {
    AuditEvent::builder("federated-identity.linked")
        .actor(Actor::user(user))
        .user(Some(user))
        .details(&FederatedIdentityLinked {
            federated_identity_id: identity,
            provider: provider.to_owned(),
            via: via.to_owned(),
        })
}

/// `federated-identity.unlinked` (kn-dev spec p5/06 C14): `actor` removed `user`'s identity.
pub fn federated_identity_unlinked(
    actor: Uuid,
    user: Uuid,
    identity: Uuid,
    provider: &str,
    sessions_ended: u32,
) -> AuditEventBuilder {
    AuditEvent::builder("federated-identity.unlinked")
        .actor(Actor::user(actor))
        .user(Some(user))
        .details(&FederatedIdentityUnlinked {
            federated_identity_id: identity,
            provider: provider.to_owned(),
            reason: if actor == user { "self" } else { "admin" }.to_owned(),
            sessions_ended,
        })
}

/// The `target` of an impersonation event: its grant.
pub fn impersonation_grant(grant: Uuid) -> Target {
    Target::new("grant", grant.to_string(), None)
}

/// What `impersonation.started` names (kn-dev spec p10/14 R49). No token, no `jti`.
#[derive(Clone, Debug)]
pub struct ImpersonationOpened {
    /// The staff user: the event's actor.
    pub actor: Uuid,
    /// The impersonated user.
    pub user: Uuid,
    /// The impersonation's grant.
    pub grant: Uuid,
    /// The stated reason.
    pub reason: String,
    /// `read-only` or `read-write`.
    pub mode: String,
    /// The target's bound assignment.
    pub assignment: Uuid,
    /// When the token expires.
    pub expires_at: String,
    /// The token's lifetime.
    pub ttl_seconds: u32,
}

/// `impersonation.started` (kn-dev spec p10/14 R49): never coalesced.
pub fn impersonation_started(opened: &ImpersonationOpened) -> AuditEventBuilder {
    AuditEvent::builder("impersonation.started")
        .actor(Actor::user(opened.actor))
        .user(Some(opened.user))
        .target(Some(impersonation_grant(opened.grant)))
        .details(&ImpersonationStarted {
            reason: opened.reason.clone(),
            mode: opened.mode.clone(),
            assignment: opened.assignment,
            expires_at: opened.expires_at.clone(),
            ttl_seconds: opened.ttl_seconds,
        })
}

/// `impersonation.ended` (kn-dev spec p10/14 R44, R49): `actor` ended it, or the system did
/// (`None`: the sweep writes the ends nobody asked for).
pub fn impersonation_ended(actor: Option<Uuid>, user: Uuid, grant: Uuid, reason: &str) -> AuditEventBuilder {
    AuditEvent::builder("impersonation.ended")
        .actor(actor.map_or_else(Actor::system, Actor::user))
        .user(Some(user))
        .target(Some(impersonation_grant(grant)))
        .details(&ImpersonationEnded {
            reason: reason.to_owned(),
        })
}

/// `impersonation.refused` (kn-dev spec p10/14 R49): `actor` asked for `user` and the answer was
/// `reason`, a code. The reason text the actor stated is not kept.
pub fn impersonation_refused(actor: Uuid, user: Option<Uuid>, reason: &str) -> AuditEventBuilder {
    AuditEvent::builder("impersonation.refused")
        .actor(Actor::user(actor))
        .user(user)
        .details(&ImpersonationRefused {
            reason: reason.to_owned(),
        })
}

/// `impersonation.notice-failed` (kn-dev spec p10/14 R52): the notice mail to `user`, the
/// impersonated user, could not be staged. `reason` is a closed word; never the address.
pub fn impersonation_notice_failed(user: Uuid, reason: &str) -> AuditEventBuilder {
    AuditEvent::builder("impersonation.notice-failed")
        .actor(Actor::system())
        .user(Some(user))
        .details(&ImpersonationNoticeFailed {
            reason: reason.to_owned(),
        })
}

/// `federation.backchannel-logout` (kn-dev spec p10/14 R24): an accepted logout token ended
/// `sessions_ended` sessions of `user`. The provider's name and counts only: never the token, its
/// `jti`, `sub` or `sid`.
pub fn backchannel_logout(user: Uuid, provider: &str, sessions_ended: u32, sid_present: bool) -> AuditEventBuilder {
    AuditEvent::builder("federation.backchannel-logout")
        .actor(Actor::system())
        .user(Some(user))
        .details(&FederationBackchannelLogout {
            provider: provider.to_owned(),
            sessions_ended,
            sid_present,
        })
}

/// `sign-in.failed` of the MFA step (kn-dev spec p5/05 C15): `mfa-wrong-code`, `mfa-replayed`,
/// `mfa-locked`, `mfa-recovery-wrong`, `mfa-recovery-none`, `mfa-enrol-wrong` or `mfa-required`,
/// with the method that succeeded. The user and the method are proven, so never coalesced.
pub fn mfa_failed(reason: &str, user: Uuid, client_id: Option<&str>, auth_method: &str) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.failed")
        .actor(Actor::anonymous())
        .user(Some(user))
        .target(client_id.map(oauth_client))
        .details(&SignInFailed {
            reason: reason.to_owned(),
            provider: None,
            auth_method: Some(auth_method.to_owned()),
            idp_error: None,
            check: None,
            code: None,
            claim: None,
            coalescing: None,
            repeats: None,
        })
}

/// `mfa.enrolled` (kn-dev spec p5/05 C8, C15): the user enrolled a factor at sign-in.
pub fn mfa_enrolled(user: Uuid, client_id: &str, recovery_codes: u32, auth_method: &str) -> AuditEventBuilder {
    AuditEvent::builder("mfa.enrolled")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&MfaEnrolled {
            kind: crate::mfa::TOTP.to_owned(),
            recovery_codes,
            auth_method: auth_method.to_owned(),
        })
}

/// `mfa.locked` (kn-dev spec p5/05 C7, C15).
pub fn mfa_locked(
    user: Uuid,
    client_id: &str,
    failed_attempts: u32,
    lock_count: u32,
    locked_until: String,
    notice_staged: bool,
) -> AuditEventBuilder {
    AuditEvent::builder("mfa.locked")
        .actor(Actor::anonymous())
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&MfaLocked {
            failed_attempts,
            lock_count,
            locked_until,
            notice_staged,
        })
}

/// `mfa.reset` (kn-dev spec p5/05 C11, C15), without its actor: the caller sets the administrator
/// (`links::Acting::on`) or the operator.
pub fn mfa_reset(user: Uuid, sessions_ended: u32) -> AuditEventBuilder {
    AuditEvent::builder("mfa.reset")
        .user(Some(user))
        .target(Some(Target::new("user", user.to_string(), None)))
        .details(&MfaReset { sessions_ended })
}

/// `sign-in.failed` with `wrong-password`: individual, never coalesced.
pub fn wrong_password(user: Uuid, login: &str, client_id: Option<&str>) -> AuditEventBuilder {
    counted_failure("wrong-password", user, login, client_id, None)
}

/// `sign-in.failed` with `method-not-offered` for a known user (kn-dev spec p5/02 C12): counted
/// like a wrong password, so individual, never coalesced. `federation` names the method of a
/// confirmation (kn-dev spec p5/06 C12).
pub fn method_not_offered(
    user: Uuid,
    login: &str,
    client_id: Option<&str>,
    federation: Option<&super::outcome::Federation>,
) -> AuditEventBuilder {
    counted_failure("method-not-offered", user, login, client_id, federation)
}

/// `account.locked`.
pub fn account_locked(user: Uuid, failed_attempts: u32, locked_until: String) -> AuditEventBuilder {
    AuditEvent::builder("account.locked")
        .actor(Actor::anonymous())
        .user(Some(user))
        .details(&AccountLocked {
            failed_attempts,
            locked_until,
        })
}

/// `account.unlocked` (kn-dev spec p5/04 C10, C14), without its actor: the caller sets the
/// administrator with `links::Acting::on` (a user, or a platform admin of another tenant).
/// `wasLocked` says whether a lock was lifted. Written by every unlock; `via` is
/// `PASSWORD_RESET` when a password reset lifted it (kn-dev spec p5/03 C7).
pub fn account_unlocked(user: Uuid, was_locked: bool, via: Option<&str>) -> AuditEventBuilder {
    AuditEvent::builder("account.unlocked")
        .user(Some(user))
        .details(&AccountUnlocked {
            was_locked,
            via: via.map(str::to_owned),
        })
}

/// `password.expired` (kn-dev spec p5/04 C8, C14): a right password whose age passed
/// `identity.password.max-age-days`. The sign-in writes no `sign-in.succeeded`.
pub fn password_expired(user: Uuid, client_id: &str, password_set_at: jiff::Timestamp) -> AuditEventBuilder {
    AuditEvent::builder("password.expired")
        .actor(Actor::anonymous())
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&PasswordExpired {
            password_set_at: password_set_at.to_string(),
        })
}

/// `session.ended`.
pub fn session_ended(user: Uuid, client_id: Option<&str>, sessions: u32, grants_revoked: u32) -> AuditEventBuilder {
    AuditEvent::builder("session.ended")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(client_id.map(oauth_client))
        .details(&SessionEnded {
            sessions,
            grants_revoked,
        })
}

/// `token.reuse-detected`.
pub fn token_reuse(user: Uuid, grant: Uuid, client_id: &str, grants_revoked: u32) -> AuditEventBuilder {
    AuditEvent::builder("token.reuse-detected")
        .actor(Actor::anonymous())
        .user(Some(user))
        .target(Some(Target::new("grant", grant.to_string(), None)))
        .details(&TokenReuseDetected {
            client_id: client_id.to_owned(),
            grants_revoked,
        })
}

/// `session.assignment-switched` (kn-dev spec p9/02 R22): the user switched the grant's
/// assignment; the target is the grant.
pub fn assignment_switched(user: Uuid, grant: Uuid, client_id: &str, from: Uuid, to: Uuid) -> AuditEventBuilder {
    AuditEvent::builder("session.assignment-switched")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(Target::new("grant", grant.to_string(), None)))
        .details(&SessionAssignmentSwitched {
            client_id: client_id.to_owned(),
            from_assignment: from,
            to_assignment: to,
        })
}

/// `token.dpop-mismatch` (kn-dev spec p8/03 R8): anonymous, like reuse.
pub fn dpop_mismatch(user: Uuid, grant: Uuid, client_id: &str, grants_revoked: u32) -> AuditEventBuilder {
    AuditEvent::builder("token.dpop-mismatch")
        .actor(Actor::anonymous())
        .user(Some(user))
        .target(Some(Target::new("grant", grant.to_string(), None)))
        .details(&TokenDpopMismatch {
            client_id: client_id.to_owned(),
            grants_revoked,
        })
}

/// `device-session.revoked` (kn-dev spec p8/03 R22): `actor` the caller, `user` the owner.
pub fn device_session_revoked(
    actor: Actor,
    owner: Uuid,
    grant: Uuid,
    client_id: &str,
    by_admin: bool,
) -> AuditEventBuilder {
    AuditEvent::builder("device-session.revoked")
        .actor(actor)
        .user(Some(owner))
        .target(Some(Target::new("grant", grant.to_string(), None)))
        .details(&DeviceSessionRevoked {
            client_id: client_id.to_owned(),
            reason: if by_admin { "admin" } else { "user" }.to_owned(),
        })
}

/// `user.signed-out-everywhere` (kn-dev spec p8/03 R23).
pub fn signed_out_everywhere(
    actor: Actor,
    user: Uuid,
    grants_revoked: u32,
    sessions_ended: u32,
    by_admin: bool,
) -> AuditEventBuilder {
    AuditEvent::builder("user.signed-out-everywhere")
        .actor(actor)
        .user(Some(user))
        .target(Some(Target::new("user", user.to_string(), None)))
        .details(&UserSignedOutEverywhere {
            grants_revoked,
            sessions_ended,
            by_admin,
        })
}

/// `user.status-changed` from `PENDING_ACTIVATION` to `ACTIVE` (kn-dev spec p9/07 R22, decided
/// 2026-12-13): the invited `user` redeemed the link that activated it. The actor is the user.
pub fn invitee_activated(user: Uuid) -> AuditEventBuilder {
    AuditEvent::builder("user.status-changed")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(Target::new("user", user.to_string(), None)))
        .details(&kn_audit::details::UserStatusChanged {
            from: "PENDING_ACTIVATION".to_owned(),
            to: "ACTIVE".to_owned(),
        })
}

/// `device-authorization.approved` or `.denied` (kn-dev spec p8/03 R17).
pub fn device_authorization(
    actor: Actor,
    user: Uuid,
    client_id: &str,
    client_name: &str,
    approved: bool,
) -> AuditEventBuilder {
    let target = Some(Target::new(
        "oauth-client",
        client_id.to_owned(),
        Some(client_name.to_owned()),
    ));
    if approved {
        AuditEvent::builder("device-authorization.approved")
            .actor(actor)
            .user(Some(user))
            .target(target)
            .details(&DeviceAuthorizationApproved {
                client_id: client_id.to_owned(),
            })
    } else {
        AuditEvent::builder("device-authorization.denied")
            .actor(actor)
            .user(Some(user))
            .target(target)
            .details(&DeviceAuthorizationDenied {
                client_id: client_id.to_owned(),
            })
    }
}

/// `password.changed`; `via` is `PASSWORD_RESET` for a reset link (kn-dev spec p5/03 C7).
pub fn password_changed(
    actor: Actor,
    user: Uuid,
    forced: bool,
    initial: bool,
    sessions_ended: u32,
    via: Option<&str>,
) -> AuditEventBuilder {
    AuditEvent::builder("password.changed")
        .actor(actor)
        .user(Some(user))
        .details(&PasswordChanged {
            forced,
            initial,
            sessions_ended,
            via: via.map(str::to_owned),
        })
}

/// `password.change-failed`.
pub fn password_change_failed(user: Uuid, reason: &'static str) -> AuditEventBuilder {
    AuditEvent::builder("password.change-failed")
        .actor(Actor::user(user))
        .user(Some(user))
        .details(&PasswordChangeFailed {
            reason: reason.to_owned(),
        })
}

/// `claim-link.created`; its actor is [`super::links::Acting`]'s. `purpose` is the link's.
pub fn claim_link_created(user: Uuid, link: Uuid, expires_at: String, purpose: &str) -> AuditEventBuilder {
    claim_link_created_for(user, link, expires_at, purpose, None)
}

/// [`claim_link_created`] of a link-code: `client_id` is the headless request's app (kn-dev spec
/// p5/11 C11).
pub fn claim_link_created_for(
    user: Uuid,
    link: Uuid,
    expires_at: String,
    purpose: &str,
    client_id: Option<&str>,
) -> AuditEventBuilder {
    AuditEvent::builder("claim-link.created")
        .user(Some(user))
        .target(Some(claim_link(link)))
        .details(&ClaimLinkCreated {
            expires_at,
            purpose: Some(purpose.to_owned()),
            client_id: client_id.map(str::to_owned),
        })
}

/// `claim-link.redeemed`: the redeemer is the link's user.
pub fn claim_link_redeemed(user: Uuid, link: Uuid, purpose: &str) -> AuditEventBuilder {
    claim_link_redeemed_for(user, link, purpose, None)
}

/// [`claim_link_redeemed`] of a link-code: `client_id` is the headless request's app (kn-dev spec
/// p5/11 C11).
pub fn claim_link_redeemed_for(user: Uuid, link: Uuid, purpose: &str, client_id: Option<&str>) -> AuditEventBuilder {
    AuditEvent::builder("claim-link.redeemed")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(claim_link(link)))
        .details(&ClaimLinkRedeemed {
            purpose: Some(purpose.to_owned()),
            client_id: client_id.map(str::to_owned),
        })
}

/// `email.verification-requested` (kn-dev spec p5/03 C11): `actor` asked for a verification
/// mail to `user`.
pub fn email_verification_requested(actor: Uuid, user: Uuid) -> AuditEventBuilder {
    AuditEvent::builder("email.verification-requested")
        .actor(Actor::user(actor))
        .user(Some(actor))
        .target(Some(Target::new("user", user.to_string(), None)))
        .details(&EmailVerificationRequested {})
}

/// `email.verified` (kn-dev spec p5/03 C9): a mailed link of `via` proved the address.
pub fn email_verified(user: Uuid, via: &str) -> AuditEventBuilder {
    AuditEvent::builder("email.verified")
        .actor(Actor::user(user))
        .user(Some(user))
        .details(&EmailVerified { via: via.to_owned() })
}

/// `claim-link.revoked`; its actor is [`super::links::Acting`]'s. `client_id` is a link-code's
/// app (kn-dev spec p5/11 C11).
pub fn claim_link_revoked(
    user: Uuid,
    link: Uuid,
    reason: &str,
    purpose: &str,
    client_id: Option<&str>,
) -> AuditEventBuilder {
    AuditEvent::builder("claim-link.revoked")
        .user(Some(user))
        .target(Some(claim_link(link)))
        .details(&ClaimLinkRevoked {
            reason: reason.to_owned(),
            purpose: Some(purpose.to_owned()),
            client_id: client_id.map(str::to_owned),
        })
}

/// `credential.reset`.
pub fn credential_reset(user: Uuid) -> AuditEventBuilder {
    AuditEvent::builder("credential.reset")
        .actor(Actor::operator())
        .user(Some(user))
        .details(&CredentialReset {})
}

/// A `target` of type `user`: a service principal (kn-dev spec p4/02 C25).
pub fn service_principal(principal: Uuid, name: Option<String>) -> Target {
    Target::new("user", principal.to_string(), name)
}

/// `service-token.issued` (kn-dev spec p4/02 C25): kn-identity minted a token for the principal on
/// core's request, so the actor is `system`. Always coalesced: `coalescing` is the window's phase,
/// and a closed event carries the `repeats`.
pub fn service_token_issued(
    principal: Uuid,
    target: Target,
    jti: Uuid,
    expires_at: String,
    coalescing: Coalescing,
    repeats: Option<u64>,
) -> AuditEventBuilder {
    AuditEvent::builder(super::coalesce::SERVICE_TOKEN_ISSUED)
        .actor(Actor::system())
        .user(Some(principal))
        .target(Some(target))
        .details(&ServiceTokenIssued {
            jti,
            expires_at,
            coalescing: Some(coalescing),
            repeats,
        })
}

/// A `target` of type `grant`: a delegated grant (kn-dev spec p5/01 C18).
pub fn delegated_grant(grant: Uuid) -> Target {
    Target::new("grant", grant.to_string(), None)
}

/// What one `delegated-token.issued` event names (kn-dev spec p5/01 C18).
#[derive(Clone, Debug)]
pub struct DelegatedIssued {
    /// The caller: the `user` actor and the event's user.
    pub caller: Uuid,
    /// The install's service principal: the actor's `via`.
    pub principal: Uuid,
    /// The install.
    pub install: Uuid,
    /// `access-token` or `pat`; never the source's `jti` or id.
    pub source_type: String,
    /// The delegated token's `jti`.
    pub jti: Uuid,
    /// Its `exp`.
    pub exp: String,
}

/// `delegated-token.issued` (kn-dev spec p5/01 C18): the caller acted through the install's
/// principal, so the actor is the caller with `via` the principal. Always coalesced.
pub fn delegated_token_issued(
    issued: &DelegatedIssued,
    target: Target,
    coalescing: Coalescing,
    repeats: Option<u64>,
) -> AuditEventBuilder {
    AuditEvent::builder(super::coalesce::DELEGATED_TOKEN_ISSUED)
        .actor(Actor::user_via(issued.caller, issued.principal))
        .user(Some(issued.caller))
        .target(Some(target))
        .details(&DelegatedTokenIssued {
            tenant_module: issued.install,
            source: DelegationSource {
                source_type: issued.source_type.clone(),
            },
            jti: issued.jti,
            exp: issued.exp.clone(),
            coalescing: Some(coalescing),
            repeats,
        })
}

/// What one `acting-principal-token.issued` event names (kn-dev spec p5/01 C28).
#[derive(Clone, Debug)]
pub struct ActingIssued {
    /// The caller: the `user` actor and the event's user.
    pub caller: Uuid,
    /// The install's service principal: the actor's `via`.
    pub principal: Uuid,
    /// The install.
    pub install: Uuid,
    /// The route's key.
    pub route: String,
    /// The acting principal token's `jti`.
    pub jti: Uuid,
    /// Its `exp`.
    pub exp: String,
}

/// `acting-principal-token.issued` (kn-dev spec p5/01 C28): the actor is the caller with `via` the
/// principal, as `delegated-token.issued`; the target is the principal's grant.
pub fn acting_principal_token_issued(
    issued: &ActingIssued,
    target: Target,
    coalescing: Coalescing,
    repeats: Option<u64>,
) -> AuditEventBuilder {
    AuditEvent::builder(super::coalesce::ACTING_PRINCIPAL_TOKEN_ISSUED)
        .actor(Actor::user_via(issued.caller, issued.principal))
        .user(Some(issued.caller))
        .target(Some(target))
        .details(&ActingPrincipalTokenIssued {
            tenant_module: issued.install,
            route: issued.route.clone(),
            jti: issued.jti,
            exp: issued.exp.clone(),
            coalescing: Some(coalescing),
            repeats,
        })
}
