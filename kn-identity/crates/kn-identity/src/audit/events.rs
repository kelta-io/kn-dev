//! One builder per kn-identity catalog entry: the actor, user, target and details the catalog names.

use kn_audit::details::{
    AccountLocked, ClaimLinkCreated, ClaimLinkRedeemed, ClaimLinkRevoked, Coalescing, CredentialReset,
    DelegatedTokenIssued, DelegationSource, PasswordChangeFailed, PasswordChanged, ServiceTokenIssued, SessionEnded,
    SignInFailed, SignInSucceeded, TokenReuseDetected,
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

/// `sign-in.succeeded`. `auth_method` is the `auth-methods` row's name (kn-dev spec p5/02 C11).
pub fn sign_in_succeeded(
    user: Uuid,
    client_id: &str,
    method: &'static str,
    auth_method: &str,
    forced: bool,
) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.succeeded")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(oauth_client(client_id)))
        .details(&SignInSucceeded {
            method: method.to_owned(),
            auth_method: Some(auth_method.to_owned()),
            forced_change: forced,
        })
}

/// `sign-in.failed` with `wrong-password`: individual, never coalesced.
pub fn wrong_password(user: Uuid, login: &str, client_id: Option<&str>) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.failed")
        .actor(Actor::anonymous_login(login))
        .user(Some(user))
        .target(client_id.map(oauth_client))
        .details(&SignInFailed {
            reason: "wrong-password".to_owned(),
            coalescing: None,
            repeats: None,
        })
}

/// `sign-in.failed` with `method-not-offered` for a known user (kn-dev spec p5/02 C12): counted
/// like a wrong password, so individual, never coalesced.
pub fn method_not_offered(user: Uuid, login: &str, client_id: Option<&str>) -> AuditEventBuilder {
    AuditEvent::builder("sign-in.failed")
        .actor(Actor::anonymous_login(login))
        .user(Some(user))
        .target(client_id.map(oauth_client))
        .details(&SignInFailed {
            reason: "method-not-offered".to_owned(),
            coalescing: None,
            repeats: None,
        })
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

/// `password.changed`.
pub fn password_changed(
    actor: Actor,
    user: Uuid,
    forced: bool,
    initial: bool,
    sessions_ended: u32,
) -> AuditEventBuilder {
    AuditEvent::builder("password.changed")
        .actor(actor)
        .user(Some(user))
        .details(&PasswordChanged {
            forced,
            initial,
            sessions_ended,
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

/// `claim-link.created`; its actor is [`super::links::Acting`]'s.
pub fn claim_link_created(user: Uuid, link: Uuid, expires_at: String) -> AuditEventBuilder {
    AuditEvent::builder("claim-link.created")
        .user(Some(user))
        .target(Some(claim_link(link)))
        .details(&ClaimLinkCreated { expires_at })
}

/// `claim-link.redeemed`: the redeemer is the link's user.
pub fn claim_link_redeemed(user: Uuid, link: Uuid) -> AuditEventBuilder {
    AuditEvent::builder("claim-link.redeemed")
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(claim_link(link)))
        .details(&ClaimLinkRedeemed {})
}

/// `claim-link.revoked`; its actor is [`super::links::Acting`]'s.
pub fn claim_link_revoked(user: Uuid, link: Uuid, reason: &str) -> AuditEventBuilder {
    AuditEvent::builder("claim-link.revoked")
        .user(Some(user))
        .target(Some(claim_link(link)))
        .details(&ClaimLinkRevoked {
            reason: reason.to_owned(),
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
