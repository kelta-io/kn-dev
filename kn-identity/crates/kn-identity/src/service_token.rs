//! The service-token grant (kn-dev spec p4/02 C19 to C21): RFC 7523 §2.1's JWT bearer grant on the
//! internal listener, `POST /internal/oauth2/token`. Core sends it to get an access token for a
//! module install's service principal; nothing else may.
//!
//! - **The request** (C19): `application/x-www-form-urlencoded`, `Authorization: Bearer
//!   <KN_INTERNAL_TOKEN>`, exactly `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer` and
//!   `assertion=<grant request>`. Any other parameter, `scope` included, is `invalid_request`.
//! - **The checks** (C20), in order: (1) the internal token (`401` `invalid_client`); (2) the form
//!   (`invalid_request`); (3) to (5) the grant request's `typ`, `alg` and `crit` before any key
//!   lookup, its `kid` in core's `principal-grant` keys ([`crate::core_keys`]) and its signature,
//!   all through kn-jose's [`kn_jose::grant::verify`]; (6) `iss` `kn-core` and `aud` a tenant's
//!   issuer; (7) the time window; (8) that tenant `ACTIVE` and named by `tenant_id`; (9) core's
//!   principal `SERVICE`, `ACTIVE` and not retired; (10) the mint. (3) to (10) refuse with
//!   `invalid_grant`, except that core's keys being unavailable, a core lookup failure and a
//!   storage failure answer `503` `temporarily_unavailable`. An error answer carries the code
//!   alone (RFC 6749 §5.2, no description). A refusal writes the `security` line
//!   `service_token.refused` with its reason; every answer counts
//!   `kn_identity_service_tokens_total{outcome}`.
//! - **The mint** (C20 (10), C21) is one `TenantTx` under the user lock ([`sql::lock_user`]), which
//!   the `user-inactive` revoke takes too: it reads the principal again, takes `iat` and the rows'
//!   `created_at` from the database clock after the lock, finds or makes the principal's one live
//!   `kn-module-host` grant, and records the token's `grant_token` row with the grant request's
//!   `jti` as `assertion_jti`, whose unique index refuses a replay. A revoke and a mint therefore
//!   never interleave: a mint that waited for a revoke reads `INACTIVE`, and a revoke that waited
//!   for a mint finds its token and writes its marker.
//! - **The token** (C21) is the ordinary `at+jwt` ([`claims::issue_service`]): no `email`, no
//!   `preferred_username`, no ID token and no refresh token. The answer is RFC 6749 §5.1 with
//!   `Cache-Control: no-store`.
//! - **Audit** (C25): `service-token.issued`, coalesced per principal
//!   ([`crate::audit::coalesce::observe_service_token`]), in the mint's transaction: a mint whose
//!   first event's lane is closed rolls back and answers `503`.
//! - **Cleanup** (C21): the background task `service token cleanup` ([`run_cleanup`]) deletes, every
//!   hour, the `grant_token` rows of `kn-module-host` grants expired more than
//!   `identity.service-tokens.retention-hours` ago and the revoked grants left without one.
//!
//! - **The delegation grant** (kn-dev spec p5/01 C7): the same route takes core's delegation grant
//!   request. kn-jose's [`kn_jose::grant::verify_any`] tells the two apart by `typ` before any key
//!   lookup; a principal grant keeps the checks above unchanged, and a delegation grant runs
//!   [`crate::delegation`]'s. Refusals before the request's kind is known count as service-token
//!   refusals.
//!
//! - **The acting principal token** (kn-dev spec p5/01 C24): a principal grant request may carry
//!   `acting` `{caller, tenant_module_id, route, max_exp}`, for one acting module route call that
//!   declares `principal`. After (9): (a) `sub` is the principal of `acting.tenant_module_id`
//!   (`acting-wrong-install`); (b) `acting.caller` is an `ACTIVE` `INTERNAL` or `PORTAL` user of the
//!   tenant, not `sub` (`acting-caller-inactive`); (c) `acting.max_exp` is after `iat` and at most
//!   `iat + identity.delegated-tokens.ttl-seconds` plus the grant request's skew (`acting-max-exp`).
//!   (d) The mint takes both users' locks, the lower id first, reads both again under them, and
//!   caps the token's `exp` at `acting.max_exp`. The token is an ordinary principal token of the
//!   principal's live grant; it names neither the caller nor the route. Its audit is
//!   `acting-principal-token.issued`, coalesced per caller, principal and route over
//!   `identity.delegated-tokens.audit-window-seconds`, instead of `service-token.issued`.
//!
//! Rule 5: the grant request and the token are [`Secret`]s; neither is logged.

use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use kn_config::Secret;
use kn_db::TenantId;
use kn_jose::grant::{
    GRANT_ISSUER, Grant, GrantClaims, GrantError, JWT_BEARER, MAX_GRANT_BYTES, MAX_GRANT_IAT_AHEAD_SECONDS,
};
use kn_service::is_internal_caller;
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::coalesce::{
    ActingTokenIssue, ServiceTokenIssue, observe_acting_principal_token, observe_service_token,
};
use crate::core_client::{CoreError, Principal, TenantDoc};
use crate::oidc::claims::{self, ServiceIssue, ServiceIssued, Subject};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, NewServiceToken, ServiceTokenCleanup, ServiceTokenInsertError};
use crate::web::{AppState, Identity, json_no_store, pairs, single, take_secret, temporarily_unavailable};

/// The grant's route on the internal listener.
pub const TOKEN_PATH: &str = "/internal/oauth2/token";

/// The form's media type (RFC 6749 §3.2).
const FORM: &str = "application/x-www-form-urlencoded";

/// The largest form read: the grant request's cap plus room for `grant_type` and the names.
const MAX_FORM_BYTES: usize = MAX_GRANT_BYTES + 1024;

/// How often the `service token cleanup` runs (C21).
pub const CLEANUP_INTERVAL: Duration = Duration::from_secs(3600);

/// Why a grant was refused: the answer, and the reason for the `security` line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// (1) `401` `invalid_client`.
    InvalidClient,
    /// (2) `400` `invalid_request`.
    InvalidRequest(&'static str),
    /// (3) to (10) `400` `invalid_grant`.
    InvalidGrant(&'static str),
    /// `503` `temporarily_unavailable`.
    Unavailable(&'static str),
}

impl Refusal {
    /// The RFC 6749 error code, also the metric's `outcome`.
    fn code(self) -> &'static str {
        match self {
            Self::InvalidClient => "invalid_client",
            Self::InvalidRequest(_) => "invalid_request",
            Self::InvalidGrant(_) => "invalid_grant",
            Self::Unavailable(_) => "temporarily_unavailable",
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::InvalidClient => "internal_token",
            Self::InvalidRequest(reason) | Self::InvalidGrant(reason) | Self::Unavailable(reason) => reason,
        }
    }

    /// The answer: the code alone (C20), `no-store`.
    fn response(self) -> Response {
        match self {
            Self::InvalidClient => {
                let mut response = json_no_store(StatusCode::UNAUTHORIZED, &json!({ "error": self.code() }));
                response
                    .headers_mut()
                    .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
                response
            }
            Self::InvalidRequest(_) | Self::InvalidGrant(_) => {
                json_no_store(StatusCode::BAD_REQUEST, &json!({ "error": self.code() }))
            }
            Self::Unavailable(_) => temporarily_unavailable(),
        }
    }
}

/// What the `security` line may name: only what a verified grant request said.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Seen {
    /// Which grant the request is: a delegation grant once its claims verified.
    pub(crate) delegation: bool,
    pub(crate) tenant: Option<Uuid>,
    /// The principal of a principal grant; the caller of a delegation grant.
    pub(crate) principal: Option<Uuid>,
    /// The acting principal of a delegation grant.
    pub(crate) actor: Option<Uuid>,
}

impl Seen {
    fn count(self, outcome: &'static str) {
        if self.delegation {
            crate::metrics::delegated_token(outcome);
        } else {
            crate::metrics::service_token(outcome);
        }
    }
}

fn refused(refusal: Refusal, seen: Seen) -> Response {
    if seen.delegation {
        tracing::info!(
            target: "security",
            action = "delegated_token.refused",
            reason = refusal.reason(),
            outcome = refusal.code(),
            tenant_id = seen.tenant.map(tracing::field::display),
            user_id = seen.principal.map(tracing::field::display),
            actor_id = seen.actor.map(tracing::field::display),
            "delegation grant refused"
        );
    } else {
        tracing::info!(
            target: "security",
            action = "service_token.refused",
            reason = refusal.reason(),
            outcome = refusal.code(),
            tenant_id = seen.tenant.map(tracing::field::display),
            user_id = seen.principal.map(tracing::field::display),
            "service-token grant refused"
        );
    }
    seen.count(refusal.code());
    refusal.response()
}

/// `POST /internal/oauth2/token`.
pub async fn token(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    let mut seen = Seen::default();
    match grant(&state, &headers, body, &mut seen).await {
        Ok(issued) => {
            seen.count("issued");
            json_no_store(
                StatusCode::OK,
                &json!({
                    "access_token": issued.access_token.expose(),
                    "token_type": "Bearer",
                    "expires_in": issued.expires_in,
                }),
            )
        }
        Err(refusal) => refused(refusal, seen),
    }
}

/// (2): the form, its two parameters exactly once each, and nothing else.
fn form(headers: &HeaderMap, body: &[u8]) -> Result<Secret<String>, Refusal> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim);
    if !content_type.is_some_and(|v| v.eq_ignore_ascii_case(FORM)) {
        return Err(Refusal::InvalidRequest("content_type"));
    }
    let text = std::str::from_utf8(body).map_err(|_| Refusal::InvalidRequest("encoding"))?;
    let mut pairs = pairs(text);
    let assertion = take_secret(&mut pairs, "assertion")
        .map_err(|_| Refusal::InvalidRequest("repeated"))?
        .ok_or(Refusal::InvalidRequest("assertion"))?;
    let grant_type = single(&pairs, "grant_type").map_err(|_| Refusal::InvalidRequest("repeated"))?;
    if grant_type != Some(JWT_BEARER) {
        return Err(Refusal::InvalidRequest("grant_type"));
    }
    if pairs.iter().any(|(name, _)| name != "grant_type") {
        return Err(Refusal::InvalidRequest("parameter"));
    }
    if assertion.expose().is_empty() {
        return Err(Refusal::InvalidRequest("assertion"));
    }
    Ok(assertion)
}

/// (6): the tenant whose issuer `aud` is, whatever its status.
pub(crate) fn audience_tenant(state: &Identity, aud: &str) -> Option<TenantDoc> {
    let slug = aud.strip_prefix(state.issuer.as_str())?.strip_prefix('/')?;
    let tenant = state.tenants.by_slug(slug)?;
    (state.issuer.tenant_issuer(&tenant.slug) == aud).then_some(tenant)
}

/// Kn-dev spec p9/02 R18: a principal's token is bound to its root assignment, which must be live.
///
/// # Errors
///
/// `invalid_grant` `principal_assignment`.
pub(crate) fn root_pick(principal: &Principal, at: jiff::Timestamp) -> Result<crate::assignments::Pick, Refusal> {
    let root = principal
        .assignment
        .as_ref()
        .filter(|a| a.org_node_id == principal.tenant_id)
        .ok_or(Refusal::InvalidGrant("principal_assignment"))?;
    let pick = crate::assignments::Pick::of_state(root, at);
    crate::assignments::judge(Some(root), pick.bound(), at)
        .map_err(|_| Refusal::InvalidGrant("principal_assignment"))?;
    Ok(pick)
}

/// (9), and again under the lock: core's principal, a `SERVICE` user that is `ACTIVE` and not
/// retired, read with its root assignment (kn-dev spec p9/02 R18).
async fn service_principal(state: &Identity, tenant: Uuid, principal: Uuid) -> Result<Principal, Refusal> {
    match state
        .core
        .principal_at(tenant, principal, crate::core_client::At::Root)
        .await
    {
        Ok(found) if found.user_id == principal && found.tenant_id == tenant && found.is_active_service() => Ok(found),
        Ok(_) => Err(Refusal::InvalidGrant("principal_inactive")),
        Err(CoreError::NotFound) => Err(Refusal::InvalidGrant("principal_unknown")),
        Err(CoreError::Unavailable(_)) => Err(Refusal::Unavailable("core_unavailable")),
    }
}

async fn grant(state: &Identity, headers: &HeaderMap, body: Body, seen: &mut Seen) -> Result<ServiceIssued, Refusal> {
    // (1) The caller is a platform service.
    if !is_internal_caller(headers, &state.internal_token) {
        return Err(Refusal::InvalidClient);
    }
    // (2) The form.
    let body = axum::body::to_bytes(body, MAX_FORM_BYTES)
        .await
        .map_err(|_| Refusal::InvalidRequest("size"))?;
    let assertion = form(headers, &body)?;
    // (3) to (5) The header, core's key and the signature.
    let values = state.settings.platform();
    let verified = kn_jose::grant::verify_any(
        assertion.expose(),
        &state.core_keys,
        crate::core_keys::intervals(&values),
    )
    .await
    .map_err(|error| match error {
        GrantError::Unavailable => Refusal::Unavailable(error.reason()),
        _ => Refusal::InvalidGrant(error.reason()),
    })?;
    drop(assertion);
    let claims: GrantClaims = match verified {
        Grant::Principal(claims) => claims,
        Grant::Delegation(claims) => {
            seen.delegation = true;
            return crate::delegation::grant(state, &claims, seen).await;
        }
    };
    seen.tenant = Uuid::parse_str(&claims.tenant_id).ok();
    seen.principal = Uuid::parse_str(&claims.sub).ok();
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
    let principal = seen.principal.ok_or(Refusal::InvalidGrant("sub"))?;
    let assertion_jti = Uuid::parse_str(&claims.jti).map_err(|_| Refusal::InvalidGrant("jti"))?;
    // (9) Core's principal.
    let found = service_principal(state, tenant.id, principal).await?;
    // Kn-dev spec p5/01 C24 (a)–(c): the acting route call the token is for.
    let acting = match &claims.acting {
        Some(acting) => Some(check_acting(state, &values, &claims, acting, tenant.id, &found).await?),
        None => None,
    };
    // (10) The mint.
    let ttl = values.service_token_ttl();
    let window = match acting {
        Some(_) => values.delegated_token_audit_window(),
        None => values.service_token_audit_window(),
    };
    mint(state, &tenant, principal, assertion_jti, ttl, window, acting.as_ref()).await
}

/// A checked `acting` claim (kn-dev spec p5/01 C24).
#[derive(Clone, Debug)]
pub(crate) struct Acting {
    pub(crate) caller: Uuid,
    pub(crate) install: Uuid,
    pub(crate) route: String,
    pub(crate) max_exp: i64,
}

/// C24 (c): `max_exp` after `iat`, and no later than a delegated token minted with it could live.
pub(crate) fn max_exp_admitted(iat: i64, max_exp: i64, delegated_ttl: Duration) -> bool {
    let ttl = i64::try_from(delegated_ttl.as_secs()).unwrap_or(i64::MAX);
    max_exp > iat && max_exp <= iat.saturating_add(ttl).saturating_add(MAX_GRANT_IAT_AHEAD_SECONDS)
}

/// C24 (a)–(c), before the locks.
async fn check_acting(
    state: &Identity,
    values: &crate::settings::Values,
    claims: &GrantClaims,
    acting: &kn_jose::grant::Acting,
    tenant: Uuid,
    principal: &Principal,
) -> Result<Acting, Refusal> {
    let install =
        Uuid::parse_str(&acting.tenant_module_id).map_err(|_| Refusal::InvalidGrant("acting-wrong-install"))?;
    // (a) The principal is the install's.
    if principal.tenant_module_id != Some(install) {
        return Err(Refusal::InvalidGrant("acting-wrong-install"));
    }
    // (b) The caller: a live person of the tenant, not the principal.
    let caller = Uuid::parse_str(&acting.caller).map_err(|_| Refusal::InvalidGrant("acting-caller-inactive"))?;
    if caller == principal.user_id {
        return Err(Refusal::InvalidGrant("acting-caller-inactive"));
    }
    acting_caller(state, tenant, caller).await?;
    // (c) The expiry cap.
    if !max_exp_admitted(claims.iat, acting.max_exp, values.delegated_token_ttl()) {
        return Err(Refusal::InvalidGrant("acting-max-exp"));
    }
    if acting.route.is_empty() || acting.route.len() > 64 {
        return Err(Refusal::InvalidGrant("acting-route"));
    }
    Ok(Acting {
        caller,
        install,
        route: acting.route.clone(),
        max_exp: acting.max_exp,
    })
}

/// C24 (b), and again under the locks: core's `INTERNAL` or `PORTAL` user, `ACTIVE`, of the tenant.
async fn acting_caller(state: &Identity, tenant: Uuid, caller: Uuid) -> Result<Principal, Refusal> {
    match state.core.principal(tenant, caller).await {
        Ok(found) if found.user_id == caller && found.tenant_id == tenant && found.is_active_person() => Ok(found),
        Ok(_) | Err(CoreError::NotFound) => Err(Refusal::InvalidGrant("acting-caller-inactive")),
        Err(CoreError::Unavailable(_)) => Err(Refusal::Unavailable("core_unavailable")),
    }
}

/// C20 (10): one transaction under the user lock; with `acting` (kn-dev spec p5/01 C24 (d)), under
/// both users' locks, the lower id first.
async fn mint(
    state: &Identity,
    tenant: &TenantDoc,
    principal: Uuid,
    assertion_jti: Uuid,
    ttl: Duration,
    window: Duration,
    acting: Option<&Acting>,
) -> Result<ServiceIssued, Refusal> {
    let storage = |_| Refusal::Unavailable("storage");
    let tenant_id = TenantId::from_uuid(tenant.id).map_err(|_| Refusal::InvalidGrant("tenant_id"))?;
    let mut tx = state
        .db
        .begin_tenant(
            &crate::store::scope(tenant_id),
            kn_db::NodeBinding::root("kn-identity:service_token"),
        )
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?;
    let lock = match acting {
        Some(acting) if acting.caller < principal => {
            sql::lock_user(&mut tx, acting.caller).await.map_err(storage)?;
            sql::lock_user(&mut tx, principal).await.map_err(storage)?
        }
        Some(acting) => {
            let lock = sql::lock_user(&mut tx, principal).await.map_err(storage)?;
            sql::lock_user(&mut tx, acting.caller).await.map_err(storage)?;
            lock
        }
        None => sql::lock_user(&mut tx, principal).await.map_err(storage)?,
    };
    // The principal again, now that no revoke of it can run: a revoke that ran first set it
    // `INACTIVE`, and a later one waits for this transaction and finds its token.
    let current = service_principal(state, tenant.id, principal).await?;
    // Kn-dev spec p5/01 C24 (d): the install and the caller again, under the caller's lock too.
    let caller = match acting {
        Some(acting) => {
            if current.tenant_module_id != Some(acting.install) {
                return Err(Refusal::InvalidGrant("acting-wrong-install"));
            }
            Some(acting_caller(state, tenant.id, acting.caller).await?)
        }
        None => None,
    };
    // The database clock after the lock: at or after `statusChangedAt` (one clock, spec p1/09b), so
    // the edge's `iat` rule never refuses a token minted after a resume.
    let at = sql::fresh_now(&mut tx).await.map_err(storage)?;
    if at < current.status_changed_at || caller.as_ref().is_some_and(|c| at < c.status_changed_at) {
        return Err(Refusal::Unavailable("clock"));
    }
    // C24: `exp` is the earlier of `iat + ttl` and `acting.max_exp`.
    let ttl = match acting {
        Some(acting) => {
            let left = acting.max_exp.saturating_sub(at.as_second());
            if left <= 0 {
                return Err(Refusal::InvalidGrant("acting-max-exp"));
            }
            ttl.min(Duration::from_secs(u64::try_from(left).unwrap_or(0)))
        }
        None => ttl,
    };
    let subject = Subject {
        user_id: principal,
        email: None,
        profile_id: current.profile_id,
        profile_name: current.profile_name.clone(),
        user_type: current.user_type.clone(),
        display_name: current.name().to_owned(),
        email_verified: false,
        binding: Some(root_pick(&current, at)?),
    };
    let binding = subject
        .binding
        .map(|b| b.bound())
        .ok_or(Refusal::InvalidGrant("principal_assignment"))?;
    let issuer = state.issuer.tenant_issuer(&tenant.slug);
    let issued = claims::issue_service(
        &state.keys,
        &ServiceIssue {
            issuer: &issuer,
            tenant_id: tenant.id,
            subject: &subject,
            issued_at: at,
            ttl,
        },
    );
    // One live grant per principal; a grant made before the principal's last status change (a
    // suspend the revoke has not reached yet, then a resume) is revoked, never reused.
    let mut revocations = Revocations::new();
    let grant = match sql::live_service_grant(&mut tx, &lock).await.map_err(storage)? {
        Some((id, created, assignment)) if created >= current.status_changed_at && assignment == binding.assignment => {
            id
        }
        stale => {
            if let Some((id, _, assignment)) = stale {
                // A grant of another root assignment (removed and made again) ends as removed.
                let reason = if assignment == binding.assignment {
                    Reason::UserInactive
                } else {
                    Reason::AssignmentRemoved
                };
                revocations
                    .revoke(&state.outbox, &mut tx, &lock, Selector::Grant(id), reason)
                    .await
                    .map_err(|_| Refusal::Unavailable("storage"))?;
            }
            let id = Uuid::now_v7();
            sql::insert_service_grant(&mut tx, &lock, id, at, issued.access_expires_at, binding)
                .await
                .map_err(storage)?;
            id
        }
    };
    let recorded = sql::insert_service_token(
        &mut tx,
        &lock,
        &NewServiceToken {
            grant,
            access_jti: issued.access_jti,
            access_expires_at: issued.access_expires_at,
            created_at: at,
            assertion_jti,
        },
    )
    .await;
    match recorded {
        Ok(()) => {}
        Err(ServiceTokenInsertError::Replayed) => return Err(Refusal::InvalidGrant("replayed")),
        Err(ServiceTokenInsertError::Db(_)) => return Err(Refusal::Unavailable("storage")),
    }
    let mut audit = Staged::new();
    let observed = match acting {
        Some(acting) => {
            observe_acting_principal_token(
                &state.audit,
                &mut tx,
                &mut audit,
                &ActingTokenIssue {
                    caller: acting.caller,
                    principal,
                    install: acting.install,
                    grant,
                    route: acting.route.clone(),
                    jti: issued.access_jti,
                    expires_at: issued.access_expires_at,
                },
                window,
            )
            .await
        }
        None => {
            observe_service_token(
                &state.audit,
                &mut tx,
                &mut audit,
                &ServiceTokenIssue {
                    principal,
                    name: current.display_name.clone(),
                    jti: issued.access_jti,
                    expires_at: issued.access_expires_at,
                },
                window,
            )
            .await
        }
    };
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

/// One `service token cleanup` pass (C21; kn-dev spec p5/01 C9 for the delegated rows): every
/// tenant, one `TenantTx` each. A tenant that fails
/// is logged and retried on the next pass. Answers what it deleted.
pub async fn cleanup(state: &Identity) -> ServiceTokenCleanup {
    let values = state.settings.platform();
    let retention = (values.service_token_retention(), values.delegated_token_retention());
    let mut total = ServiceTokenCleanup::default();
    for tenant in state.tenants.all() {
        let Ok(id) = TenantId::from_uuid(tenant.id) else {
            continue;
        };
        match cleanup_tenant(state, id, retention).await {
            Ok(deleted) => {
                total.tokens += deleted.tokens;
                total.grants += deleted.grants;
                total.delegated_tokens += deleted.delegated_tokens;
                total.delegated_grants += deleted.delegated_grants;
            }
            Err(error) => tracing::warn!(%error, tenant_id = %tenant.id, "service token cleanup failed"),
        }
    }
    if total != ServiceTokenCleanup::default() {
        tracing::info!(
            tokens = total.tokens,
            grants = total.grants,
            delegated_tokens = total.delegated_tokens,
            delegated_grants = total.delegated_grants,
            "service token rows deleted"
        );
    }
    total
}

async fn cleanup_tenant(
    state: &Identity,
    tenant: TenantId,
    (retention, delegated): (Duration, Duration),
) -> Result<ServiceTokenCleanup, Box<dyn std::error::Error + Send + Sync>> {
    let mut tx = state
        .db
        .begin_tenant(
            &crate::store::scope(tenant),
            kn_db::NodeBinding::root("kn-identity:service_token"),
        )
        .await?;
    let deleted = sql::delete_expired_service_tokens(&mut tx, retention, delegated).await?;
    tx.commit().await?;
    Ok(deleted)
}

/// The `service token cleanup` task: a pass now, then one every [`CLEANUP_INTERVAL`], until
/// `cancel`.
pub async fn run_cleanup(state: AppState, cancel: CancellationToken) {
    loop {
        cleanup(&state).await;
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(CLEANUP_INTERVAL) => {}
        }
    }
}

#[cfg(test)]
mod tests;
