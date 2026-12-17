//! The delegation grant (kn-dev spec p5/01 C7 to C9): core's request, on the internal token
//! endpoint ([`crate::service_token`]), for a token with which an install's service principal acts
//! for the signed-in caller of an acting module route.
//!
//! [`crate::service_token::token`] runs C8 (1) to (5) for both requests: the internal token, the
//! form, and kn-jose's [`kn_jose::grant::verify_any`], which reads `typ` before any key lookup and
//! answers the claims of a `kn-delegation-grant+jwt` (a nested `act` is malformed there). This
//! module runs the rest, in order, each failure `invalid_grant` with no detail unless stated:
//!
//! - (6) `iss` `kn-core`, `aud` a tenant's issuer; (7) the time window; (8) that tenant `ACTIVE`
//!   and named by `tenant_id`;
//! - (9) `act.sub` is core's `SERVICE` principal of that tenant, `ACTIVE`, not retired, and the
//!   principal of `tenant_module_id` (core's principal read answers `tenantModuleId`);
//! - (10) `sub` is an `INTERNAL` or `PORTAL` user of that tenant, `ACTIVE`, other than `act.sub`;
//! - (11) the source: an `access-token` source is a live `grant_token` of a grant of `sub` with
//!   `exp` equal to the source's, of a first-party client (`identity.clients[].firstParty`) and
//!   unnarrowed ([`crate::clients::Client::is_unnarrowed`]), and never a `kn-module-host` token
//!   (a service or delegated token); a `pat` source is core's to check, and its `exp` is taken.
//!   A source with less than `min_lifetime` seconds left is refused;
//! - (12) the mint: one `TenantTx` under both users' locks (the lower id first), which
//!   `user-inactive` of either takes too. Both users are read again under the locks, (11) runs
//!   under them, `iat` is the database clock, and an `iat` before either user's `statusChangedAt`
//!   answers `503`. It finds or makes the one live delegated grant of `(sub, act.sub, source)` and
//!   records the token's `grant_token` with the request's `jti` as `assertion_jti`, whose unique
//!   index refuses a replay.
//!
//! A core lookup or storage failure is `503` `temporarily_unavailable`. Each refusal writes the
//! `security` line `delegated_token.refused` and counts `kn_identity_delegated_tokens_total`
//! ([`crate::service_token`]). The token ([`claims::issue_delegated`]) lives the earlier of
//! `identity.delegated-tokens.ttl-seconds` and the source's `exp`; its issue is audited as
//! `delegated-token.issued`, coalesced per caller, principal and source type
//! ([`crate::audit::coalesce::observe_delegated_token`]).

use std::time::Duration;

use kn_db::TenantId;
use kn_jose::grant::{DelegationClaims, GRANT_ISSUER, GrantSource, MAX_MIN_LIFETIME_SECONDS};
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::coalesce::{DelegatedTokenIssue, observe_delegated_token};
use crate::clients::MODULE_HOST_CLIENT;
use crate::core_client::{CoreError, Principal, TenantDoc};
use crate::oidc::claims::{self, DelegatedIssue, DelegationSource, ServiceIssued, Subject};
use crate::service_token::{Refusal, Seen, audience_tenant};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, Delegation, NewServiceToken, ServiceTokenInsertError, UserLock};
use crate::web::Identity;

/// `source_type` of an access-token source.
pub const SOURCE_ACCESS_TOKEN: &str = "access-token";
/// `source_type` of a PAT source.
pub const SOURCE_PAT: &str = "pat";

/// The request's source, its reference as a canonical UUID.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    /// `access-token` or `pat`.
    kind: &'static str,
    /// The access token's `jti` or the PAT's id.
    id: Uuid,
    /// Its `exp`, Unix seconds, as core sent it.
    exp: i64,
}

impl Source {
    fn of(source: &GrantSource) -> Result<Self, Refusal> {
        let id = Uuid::parse_str(source.reference()).map_err(|_| Refusal::InvalidGrant("source"))?;
        Ok(Self {
            kind: source.kind(),
            id,
            exp: source.exp(),
        })
    }

    fn reference(&self) -> String {
        self.id.hyphenated().to_string()
    }
}

/// What the mint needs from the checked request.
struct Request<'a> {
    tenant: &'a TenantDoc,
    caller: Uuid,
    actor: Uuid,
    install: Uuid,
    source: Source,
    /// The source's assignment, the request's `org_assignment` (kn-dev spec p9/02 R18).
    assignment: Uuid,
    /// The request's `claims.resource` (kn-dev spec p8/07 C6, C21).
    resource: Option<String>,
    min_lifetime: i64,
    assertion_jti: Uuid,
}

fn uuid(value: &str, reason: &'static str) -> Result<Uuid, Refusal> {
    Uuid::parse_str(value).map_err(|_| Refusal::InvalidGrant(reason))
}

/// C8 (6) to (12) for a verified delegation grant request.
pub(crate) async fn grant(
    state: &Identity,
    claims: &DelegationClaims,
    seen: &mut Seen,
) -> Result<ServiceIssued, Refusal> {
    seen.tenant = Uuid::parse_str(&claims.tenant_id).ok();
    seen.principal = Uuid::parse_str(&claims.sub).ok();
    seen.actor = Uuid::parse_str(&claims.act.sub).ok();
    // (6) Core's request, for a tenant's issuer.
    if claims.iss != GRANT_ISSUER {
        return Err(Refusal::InvalidGrant("iss"));
    }
    let tenant = audience_tenant(state, &claims.aud).ok_or(Refusal::InvalidGrant("aud"))?;
    // (7) The time window.
    if !claims.check_time(state.clock.now().as_second()) {
        return Err(Refusal::InvalidGrant("time"));
    }
    // (8) The tenant answers and is the one `tenant_id` names.
    if !tenant.is_routable() {
        return Err(Refusal::InvalidGrant("tenant_inactive"));
    }
    if seen.tenant != Some(tenant.id) {
        return Err(Refusal::InvalidGrant("tenant_id"));
    }
    let caller = seen.principal.ok_or(Refusal::InvalidGrant("sub"))?;
    let actor = seen.actor.ok_or(Refusal::InvalidGrant("act"))?;
    let install = uuid(&claims.tenant_module_id, "tenant_module_id")?;
    let assertion_jti = uuid(&claims.jti, "jti")?;
    if !(1..=MAX_MIN_LIFETIME_SECONDS).contains(&claims.min_lifetime) {
        return Err(Refusal::InvalidGrant("min_lifetime"));
    }
    let source = Source::of(&claims.source)?;
    let assignment = uuid(&claims.org_assignment, "org_assignment")?;
    // (9) The acting principal, the install's.
    acting_principal(state, tenant.id, actor, install).await?;
    // (10) The caller: a person, not the principal.
    if actor == caller {
        return Err(Refusal::InvalidGrant("act_is_sub"));
    }
    subject(state, tenant.id, caller, assignment, state.clock.now()).await?;
    // (11) and (12), under both users' locks.
    mint(
        state,
        &Request {
            tenant: &tenant,
            caller,
            actor,
            install,
            source,
            assignment,
            resource: claims.resource.clone(),
            min_lifetime: claims.min_lifetime,
            assertion_jti,
        },
    )
    .await
}

/// Kn-dev spec p8/07 C21: how a source token's resource and the request's `claims.resource`
/// must agree. `Ok(Some(uri))` for a resource token bound to the claimed URI, `Ok(None)` for a
/// token without one and no claim.
///
/// # Errors
///
/// `invalid_grant`: a claim without a resource token, a resource token without its claim, or
/// two different URIs.
pub(crate) fn resource_binding<'a>(token: Option<&'a str>, claimed: Option<&str>) -> Result<Option<&'a str>, Refusal> {
    match (token, claimed) {
        (Some(token), Some(claimed)) if token == claimed => Ok(Some(token)),
        (Some(_), Some(_)) => Err(Refusal::InvalidGrant("source_resource_mismatch")),
        (Some(_), None) => Err(Refusal::InvalidGrant("source_resource_unclaimed")),
        (None, Some(_)) => Err(Refusal::InvalidGrant("source_resource_claim")),
        (None, None) => Ok(None),
    }
}

/// Kn-dev spec p8/07 C21: the resource route core read is one of the install whose principal
/// acts.
///
/// # Errors
///
/// `invalid_grant` for another install's route.
pub(crate) fn resource_install(
    found: &crate::core_client::OauthResource,
    actor: Uuid,
    install: Uuid,
) -> Result<(), Refusal> {
    if found.principal_id == actor && found.install_id == install {
        Ok(())
    } else {
        Err(Refusal::InvalidGrant("source_resource_install"))
    }
}

/// C8 (11): a source token without a resource must be a first-party client's, unnarrowed.
///
/// # Errors
///
/// `invalid_grant`.
pub(crate) fn first_party_source(client: Option<&crate::clients::Client>, scope: &[String]) -> Result<(), Refusal> {
    let client = client.ok_or(Refusal::InvalidGrant("source_client"))?;
    if !client.first_party {
        return Err(Refusal::InvalidGrant("source_third_party"));
    }
    if !client.is_unnarrowed(scope) {
        return Err(Refusal::InvalidGrant("source_narrowed"));
    }
    Ok(())
}

/// (9), and again under the locks: core's `SERVICE` principal, `ACTIVE`, not retired, of `install`.
async fn acting_principal(state: &Identity, tenant: Uuid, actor: Uuid, install: Uuid) -> Result<Principal, Refusal> {
    match state.core.principal(tenant, actor).await {
        Ok(found) if found.user_id == actor && found.tenant_id == tenant && found.is_active_service() => {
            if found.tenant_module_id == Some(install) {
                Ok(found)
            } else {
                Err(Refusal::InvalidGrant("principal_install"))
            }
        }
        Ok(_) => Err(Refusal::InvalidGrant("principal_inactive")),
        Err(CoreError::NotFound) => Err(Refusal::InvalidGrant("principal_unknown")),
        Err(CoreError::Unavailable(_)) => Err(Refusal::Unavailable("core_unavailable")),
    }
}

/// (10), and again under the locks: core's `INTERNAL` or `PORTAL` user, `ACTIVE`, read with the
/// source's assignment, which is live at `at` (kn-dev spec p9/02 R18).
pub(crate) async fn subject(
    state: &Identity,
    tenant: Uuid,
    caller: Uuid,
    assignment: Uuid,
    at: jiff::Timestamp,
) -> Result<Principal, Refusal> {
    match state
        .core
        .principal_at(tenant, caller, crate::core_client::At::Assignment(assignment))
        .await
    {
        Ok(found) if found.user_id == caller && found.tenant_id == tenant && found.is_active_person() => {
            let read = found
                .assignment
                .as_ref()
                .ok_or(Refusal::InvalidGrant("source_assignment"))?;
            let bound = crate::assignments::Bound {
                assignment,
                node: read.org_node_id,
            };
            crate::assignments::judge(Some(read), bound, at).map_err(|_| Refusal::InvalidGrant("source_assignment"))?;
            Ok(found)
        }
        Ok(_) => Err(Refusal::InvalidGrant("subject_inactive")),
        Err(CoreError::NotFound) => Err(Refusal::InvalidGrant("subject_unknown")),
        Err(CoreError::Unavailable(_)) => Err(Refusal::Unavailable("core_unavailable")),
    }
}

/// (11) for an access-token source, under the caller's lock: its `exp` if it may be the source.
async fn access_token_source(
    state: &Identity,
    tx: &mut kn_db::TenantTx<'_>,
    lock: &UserLock,
    request: &Request<'_>,
    caller_cutoff: Option<jiff::Timestamp>,
) -> Result<i64, Refusal> {
    let source = &request.source;
    let found = sql::live_source_token(tx, lock, source.id)
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?
        .ok_or(Refusal::InvalidGrant("source_not_live"))?;
    if found.exp != source.exp {
        return Err(Refusal::InvalidGrant("source_exp"));
    }
    if found.delegated || found.client_id.eq_ignore_ascii_case(MODULE_HOST_CLIENT) {
        return Err(Refusal::InvalidGrant("source_module_host"));
    }
    // Kn-dev spec p9/02 R18: the request names the source grant's assignment, and the grant was
    // bound after its cutoff (R34).
    if found.assignment != request.assignment {
        return Err(Refusal::InvalidGrant("source_assignment"));
    }
    if let Some(cutoff) = caller_cutoff
        && crate::assignments::dead(found.bound_at, Some(cutoff))
    {
        return Err(Refusal::InvalidGrant("source_assignment"));
    }
    // Kn-dev spec p8/07 C21: a resource token is admitted only for the install its resource names.
    if let Some(resource) = resource_binding(found.resource.as_deref(), request.resource.as_deref())? {
        return match crate::consent::read_resource(state, request.tenant.id, resource, None).await {
            crate::consent::ResourceRead::Found(route) => {
                resource_install(&route, request.actor, request.install)?;
                Ok(found.exp)
            }
            crate::consent::ResourceRead::Refused(_) => Err(Refusal::InvalidGrant("source_resource_gone")),
            crate::consent::ResourceRead::Unavailable => Err(Refusal::Unavailable("core_unavailable")),
        };
    }
    let client = state.settings.platform().client(&found.client_id);
    first_party_source(client.as_ref(), &found.scope)?;
    Ok(found.exp)
}

/// C8 (12): one transaction under both users' locks, the lower id first.
async fn mint(state: &Identity, request: &Request<'_>) -> Result<ServiceIssued, Refusal> {
    let storage = |_| Refusal::Unavailable("storage");
    let tenant = request.tenant;
    let tenant_id = TenantId::from_uuid(tenant.id).map_err(|_| Refusal::InvalidGrant("tenant_id"))?;
    let mut tx = state
        .db
        .begin_tenant(
            &crate::store::scope(tenant_id),
            kn_db::NodeBinding::root("kn-identity:delegation"),
        )
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?;
    let (first, second) = if request.caller < request.actor {
        (request.caller, request.actor)
    } else {
        (request.actor, request.caller)
    };
    let first = sql::lock_user(&mut tx, first).await.map_err(storage)?;
    let second = sql::lock_user(&mut tx, second).await.map_err(storage)?;
    let lock = if first.user() == request.caller {
        &first
    } else {
        &second
    };
    // Both users again, now that no revoke of either can run: a revoke that ran first set its user
    // `INACTIVE`, and a later one waits for this transaction and finds its token.
    let principal = acting_principal(state, tenant.id, request.actor, request.install).await?;
    let at = sql::fresh_now(&mut tx).await.map_err(storage)?;
    let caller = subject(state, tenant.id, request.caller, request.assignment, at).await?;
    let read = caller
        .assignment
        .clone()
        .ok_or(Refusal::InvalidGrant("source_assignment"))?;
    if at < principal.status_changed_at || at < caller.status_changed_at {
        return Err(Refusal::Unavailable("clock"));
    }
    // (11) The source, under the caller's lock: a revoke of it waits for this mint, or ran first.
    let source_exp = if request.source.kind == SOURCE_ACCESS_TOKEN {
        access_token_source(state, &mut tx, lock, request, read.access_cutoff_at).await?
    } else if request.resource.is_some() {
        // Kn-dev spec p8/07 C21: a resource claim for a PAT source.
        return Err(Refusal::InvalidGrant("source_resource_claim"));
    } else {
        request.source.exp
    };
    let remaining = source_exp.saturating_sub(at.as_second());
    if remaining < request.min_lifetime {
        return Err(Refusal::InvalidGrant("source_expiring"));
    }
    let values = state.settings.platform();
    let ttl = values
        .delegated_token_ttl()
        .min(Duration::from_secs(u64::try_from(remaining).unwrap_or(0)));
    let subject = Subject {
        user_id: request.caller,
        email: None,
        profile_id: caller.profile_id,
        profile_name: caller.profile_name.clone(),
        user_type: caller.user_type.clone(),
        display_name: caller.name().to_owned(),
        email_verified: caller.email_verified,
        binding: Some(crate::assignments::Pick::of_state(&read, at)),
    };
    let binding = crate::assignments::Bound {
        assignment: read.id,
        node: read.org_node_id,
    };
    let reference = request.source.reference();
    let source = if request.source.kind == SOURCE_ACCESS_TOKEN {
        DelegationSource::AccessToken(&reference)
    } else {
        DelegationSource::Pat(&reference)
    };
    let issuer = state.issuer.tenant_issuer(&tenant.slug);
    let issued = claims::issue_delegated(
        &state.keys,
        &DelegatedIssue {
            issuer: &issuer,
            tenant_id: tenant.id,
            subject: &subject,
            actor: request.actor,
            source,
            issued_at: at,
            ttl,
        },
    );
    // One live delegated grant per caller, principal and source; one made before either user's last
    // status change (a suspend the revoke has not reached yet) is revoked, never reused.
    let delegation = Delegation {
        actor: request.actor,
        source_type: request.source.kind,
        source_ref: &reference,
    };
    let mut revocations = Revocations::new();
    let grant = match sql::live_delegated_grant(&mut tx, lock, delegation)
        .await
        .map_err(storage)?
    {
        Some((id, created, assignment))
            if created >= principal.status_changed_at
                && created >= caller.status_changed_at
                && assignment == binding.assignment =>
        {
            id
        }
        stale => {
            if let Some((id, _, _)) = stale {
                revocations
                    .revoke(&state.outbox, &mut tx, lock, Selector::Grant(id), Reason::UserInactive)
                    .await
                    .map_err(|_| Refusal::Unavailable("storage"))?;
            }
            let id = Uuid::now_v7();
            sql::insert_delegated_grant(&mut tx, lock, id, delegation, at, issued.access_expires_at, binding)
                .await
                .map_err(storage)?;
            id
        }
    };
    let recorded = sql::insert_service_token(
        &mut tx,
        lock,
        &NewServiceToken {
            grant,
            access_jti: issued.access_jti,
            access_expires_at: issued.access_expires_at,
            created_at: at,
            assertion_jti: request.assertion_jti,
        },
    )
    .await;
    match recorded {
        Ok(()) => {}
        Err(ServiceTokenInsertError::Replayed) => return Err(Refusal::InvalidGrant("replayed")),
        Err(ServiceTokenInsertError::Db(_)) => return Err(Refusal::Unavailable("storage")),
    }
    let mut audit = Staged::new();
    let observed = observe_delegated_token(
        &state.audit,
        &mut tx,
        &mut audit,
        &DelegatedTokenIssue {
            caller: request.caller,
            principal: request.actor,
            install: request.install,
            grant,
            source_type: request.source.kind,
            jti: issued.access_jti,
            expires_at: issued.access_expires_at,
        },
        values.delegated_token_audit_window(),
    )
    .await;
    match observed {
        Ok(()) => {}
        Err(kn_audit::AuditError::LaneClosed(_)) => return Err(Refusal::Unavailable("audit_lane_closed")),
        Err(_) => return Err(Refusal::Unavailable("audit")),
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), audit, &state.audit)
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?;
    Ok(issued)
}

#[cfg(test)]
mod tests;
