//! The `client_credentials` grant of a connected app (kn-dev spec p5/08 C11, C12) at
//! `POST I/oauth2/token`.
//!
//! The checks, in order, each answered as RFC 6749 §5.2 with the code alone: (1) client
//! authentication against the app's live secrets ([`super::secret::check`]; an unknown, inactive
//! or public client is `invalid_client` after the same secret-row read and HMAC); (2) the app
//! lists `client_credentials` (`unauthorized_client`); (3) the scope, absent meaning `api`, is a
//! subset of the app's scopes other than `openid`, `profile` and `email` (`invalid_scope`); (4)
//! the app principal is `ACTIVE` and not retired (`invalid_client`; `503` when core cannot say).
//! The mint is spec p4/02 C20 (10)'s transaction: under the principal's user lock, after reading
//! it again, `iat` and `created_at` from the database clock. Each issue is its own grant with one
//! grant token; past `identity.connected-apps.max-live-machine-grants` the oldest live machine
//! grant is revoked first (`grant-limit`).
//!
//! A refusal for a `client_id` that is one of the tenant's apps writes `connected-app.token-refused`
//! (coalesced); any other refusal only counts the metric and writes the `security` line.

use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use kn_config::Secret;
use serde_json::json;
use uuid::Uuid;

use super::CLIENT_CREDENTIALS;
use super::audit::{Issued, Refused, observe_grant_limit, observe_issued, observe_refused};
use super::secret::{Checked, check};
use crate::audit::Staged;
use crate::clients::{ClientType, IDENTITY_SCOPES};
use crate::core_client::{ConnectedApp, CoreError};
use crate::oidc::claims::{self, MachineIssue, ServiceIssued, Subject};
use crate::oidc::token::{ClientAuth, TokenError, client_auth};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, apps};
use crate::web::{Identity, TenantCtx, json_no_store};

/// Why a machine grant was refused: the answer, and the reason for the audit and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// (1), (4) `401` `invalid_client`.
    InvalidClient(&'static str),
    /// A malformed request: `400` `invalid_request`.
    InvalidRequest(&'static str),
    /// (2) `400` `unauthorized_client`.
    Unauthorized,
    /// (3) `400` `invalid_scope`.
    InvalidScope,
    /// `503` `temporarily_unavailable`.
    Unavailable(&'static str),
}

impl Refusal {
    /// The RFC 6749 error code, also the metric's `outcome`.
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidClient(_) => "invalid_client",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Unauthorized => "unauthorized_client",
            Self::InvalidScope => "invalid_scope",
            Self::Unavailable(_) => "temporarily_unavailable",
        }
    }

    /// The reason (one of [`super::audit::REFUSAL_REASONS`], or a storage reason).
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidClient(reason) | Self::InvalidRequest(reason) | Self::Unavailable(reason) => reason,
            Self::Unauthorized => "grant_type",
            Self::InvalidScope => "scope",
        }
    }

    fn error(self) -> TokenError {
        match self {
            Self::InvalidClient(_) => TokenError::InvalidClient,
            Self::Unavailable(_) => TokenError::Unavailable,
            other => TokenError::Code(other.code()),
        }
    }
}

/// (3): the granted scope. Absent means `api`; each requested scope must be one of the app's
/// that is not an identity scope; the answer keeps the app's order and no repeat.
///
/// # Errors
///
/// [`Refusal::InvalidScope`].
pub fn granted_scope(app_scopes: &[String], requested: Option<&str>) -> Result<Vec<String>, Refusal> {
    let machine: Vec<&String> = app_scopes
        .iter()
        .filter(|s| !IDENTITY_SCOPES.contains(&s.as_str()))
        .collect();
    let asked: Vec<&str> = match requested {
        None => vec![claims::API_SCOPE],
        Some(text) => text.split(' ').filter(|s| !s.is_empty()).collect(),
    };
    if asked.is_empty() || asked.iter().any(|s| !machine.iter().any(|m| m == s)) {
        return Err(Refusal::InvalidScope);
    }
    Ok(machine
        .into_iter()
        .filter(|m| asked.contains(&m.as_str()))
        .cloned()
        .collect())
}

/// `grant_type=client_credentials` at `ctx`'s token endpoint.
///
/// # Errors
///
/// The refusal's RFC 6749 answer.
pub async fn grant(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    form: &[(String, String)],
) -> Result<Response, TokenError> {
    let auth = client_auth(headers, form)?;
    let app = state.connected_apps.app_by_client(ctx.id(), &auth.client_id);
    let scope = crate::web::single(form, "scope").map_err(|_| Refusal::InvalidRequest("repeated"));
    let outcome = match scope {
        Ok(scope) => issue(state, ctx, &auth, app.as_deref(), scope).await,
        Err(refusal) => Err(refusal),
    };
    match outcome {
        Ok(issued) => {
            crate::metrics::connected_app_token(CLIENT_CREDENTIALS, "issued");
            Ok(answer(&issued.0, &issued.1))
        }
        Err(refusal) => {
            crate::metrics::connected_app_token(CLIENT_CREDENTIALS, refusal.code());
            tracing::info!(
                target: "security",
                action = "connected_app.token_refused",
                tenant_id = %ctx.id(),
                client_id = %auth.client_id,
                error = refusal.code(),
                reason = refusal.reason(),
                "a client_credentials request was refused"
            );
            if let Some(app) = &app
                && !matches!(refusal, Refusal::Unavailable(_))
            {
                audit_refusal(state, ctx, app, refusal).await;
            }
            Err(refusal.error())
        }
    }
}

fn answer(issued: &ServiceIssued, scope: &[String]) -> Response {
    json_no_store(
        StatusCode::OK,
        &json!({
            "access_token": issued.access_token.expose(),
            "token_type": "Bearer",
            "expires_in": issued.expires_in,
            "scope": scope.join(" "),
        }),
    )
}

/// The refusal's audit entry, in its own transaction; a failure is logged, never answered.
async fn audit_refusal(state: &Identity, ctx: &TenantCtx, app: &ConnectedApp, refusal: Refusal) {
    let Some(scope) = ctx.scope() else { return };
    let refused = Refused {
        app_id: app.app_id,
        client_id: app.client_id.clone(),
        name: app.name.clone(),
        error: refusal.code(),
        reason: refusal.reason(),
    };
    let window = state.settings.platform().app_audit_window();
    let mut tx = match state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/token"))
        .await
    {
        Ok(tx) => tx,
        Err(error) => {
            tracing::warn!(%error, tenant_id = %ctx.id(), "connected app: a refusal's audit entry was not written");
            return;
        }
    };
    let mut staged = Staged::new();
    let written = match observe_refused(&state.audit, &mut tx, &mut staged, &refused, window).await {
        Ok(()) => staged.commit(&state.audit, tx).await.map_err(|e| e.to_string()),
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = written {
        tracing::warn!(%error, tenant_id = %ctx.id(), "connected app: a refusal's audit entry was not written");
    }
}

async fn issue(
    state: &Identity,
    ctx: &TenantCtx,
    auth: &ClientAuth,
    app: Option<&ConnectedApp>,
    requested: Option<&str>,
) -> Result<(ServiceIssued, Vec<String>), Refusal> {
    let tenant_scope = ctx.scope().ok_or(Refusal::Unavailable("tenant"))?;
    // (1) Client authentication: one secret-row read and one HMAC, known client or not.
    let usable = app.filter(|a| a.active && a.client_type == ClientType::Confidential);
    let (method_ok, presented) = match &auth.method {
        Some((method, secret)) => (
            usable.is_some_and(|a| crate::connected_apps::registry::client_of(a).allows(*method)),
            Secret::new(secret.clone()),
        ),
        None => (false, Secret::new(String::new())),
    };
    let mut tx = state
        .db
        .begin_tenant(
            &tenant_scope,
            kn_db::NodeBinding::root("kn-identity:connected_apps/token"),
        )
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?;
    let checked = check(
        state,
        &mut tx,
        &auth.client_id,
        &presented,
        usable.is_some() && method_ok,
    )
    .await
    .map_err(|_| Refusal::Unavailable("storage"))?;
    drop(presented);
    match checked {
        Checked::Matched(_) => tx.commit().await.map_err(|_| Refusal::Unavailable("storage"))?,
        Checked::Busy => return Err(Refusal::Unavailable("hash_queue")),
        Checked::Refused(reason) => {
            let reason = match app {
                None => "unknown_client",
                Some(a) if !a.active => "unknown_client",
                Some(a) if a.client_type == ClientType::Public => "public_client",
                Some(_) if auth.method.is_none() || !method_ok => "auth_method",
                Some(_) => reason,
            };
            return Err(Refusal::InvalidClient(reason));
        }
    }
    let app = usable.ok_or(Refusal::InvalidClient("unknown_client"))?;
    // (2) The grant type.
    if !app.allows_grant(CLIENT_CREDENTIALS) {
        return Err(Refusal::Unauthorized);
    }
    // (3) The scope.
    let scope = granted_scope(&app.scopes, requested)?;
    // (4) The principal, then the mint.
    let principal = app.principal_id.ok_or(Refusal::InvalidClient("principal_unknown"))?;
    let issued = mint(state, ctx, app, principal, &scope).await?;
    Ok((issued, scope))
}

async fn current_principal(
    state: &Identity,
    tenant: Uuid,
    principal: Uuid,
) -> Result<crate::core_client::Principal, Refusal> {
    // Kn-dev spec p9/02 R18: read with the principal's root assignment.
    match state
        .core
        .principal_at(tenant, principal, crate::core_client::At::Root)
        .await
    {
        Ok(found) if found.user_id == principal && found.tenant_id == tenant && found.is_active_service() => Ok(found),
        Ok(_) => Err(Refusal::InvalidClient("principal_inactive")),
        Err(CoreError::NotFound) => Err(Refusal::InvalidClient("principal_unknown")),
        Err(CoreError::Unavailable(_)) => Err(Refusal::Unavailable("core_unavailable")),
    }
}

/// The mint (C12): one grant per issue, the cap, the audit, under the principal's lock.
async fn mint(
    state: &Identity,
    ctx: &TenantCtx,
    app: &ConnectedApp,
    principal: Uuid,
    scope: &[String],
) -> Result<ServiceIssued, Refusal> {
    let storage = |_| Refusal::Unavailable("storage");
    // (4) before the lock: a refused principal costs no transaction.
    current_principal(state, ctx.id(), principal).await?;
    let tenant_id = ctx.tenant_id().ok_or(Refusal::Unavailable("tenant"))?;
    let values = state
        .settings
        .tenant(tenant_id)
        .await
        .map_err(|_| Refusal::Unavailable("settings"))?;
    let mut tx = state
        .db
        .begin_tenant(
            &crate::store::scope(tenant_id),
            kn_db::NodeBinding::root("kn-identity:connected_apps/token"),
        )
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?;
    let lock = sql::lock_user(&mut tx, principal).await.map_err(storage)?;
    // Again under the lock: a suspend that ran first left it inactive, and one that waits for
    // this transaction finds the token and revokes it.
    let current = current_principal(state, ctx.id(), principal).await?;
    let at = sql::fresh_now(&mut tx).await.map_err(storage)?;
    if at < current.status_changed_at {
        return Err(Refusal::Unavailable("clock"));
    }
    let subject = Subject {
        user_id: principal,
        email: None,
        profile_id: current.profile_id,
        profile_name: current.profile_name.clone(),
        user_type: current.user_type.clone(),
        display_name: current.name().to_owned(),
        email_verified: current.email_verified,
        binding: Some(
            crate::service_token::root_pick(&current, at)
                .map_err(|_| Refusal::InvalidClient("principal_assignment"))?,
        ),
    };
    let binding = subject
        .binding
        .map(|b| b.bound())
        .ok_or(Refusal::InvalidClient("principal_assignment"))?;
    let issued = claims::issue_machine(
        &state.keys,
        &MachineIssue {
            issuer: &ctx.issuer,
            tenant_id: ctx.id(),
            subject: &subject,
            client_id: &app.client_id,
            scope,
            issued_at: at,
            ttl: Duration::from_secs(app.access_token_ttl_seconds),
        },
    );
    // The grant ends at the token's `exp`, to the second the token says.
    let expires_at =
        jiff::Timestamp::from_second(issued.access_expires_at.as_second()).unwrap_or(issued.access_expires_at);
    // The cap: room for this issue among the live machine grants.
    let cap = usize::try_from(values.app_max_live_machine_grants().max(1)).unwrap_or(usize::MAX);
    let live = apps::live_machine_grants(&mut tx, &lock, &app.client_id)
        .await
        .map_err(storage)?;
    let mut revocations = Revocations::new();
    let mut staged = Staged::new();
    let window = state.settings.platform().app_audit_window();
    let over = (live.len() + 1).saturating_sub(cap);
    for oldest in live.iter().take(over) {
        revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Grant(*oldest),
                Reason::GrantLimit,
            )
            .await
            .map_err(|_| Refusal::Unavailable("storage"))?;
    }
    if over > 0 {
        observe_grant_limit(&state.audit, &mut tx, &mut staged, app.app_id, &app.name, window)
            .await
            .map_err(audit_refusal_reason)?;
    }
    let grant = Uuid::now_v7();
    apps::insert_machine_grant(
        &mut tx,
        &lock,
        &apps::NewMachineGrant {
            id: grant,
            client_id: &app.client_id,
            scope,
            at,
            expires_at,
            jti: issued.access_jti,
            binding,
        },
    )
    .await
    .map_err(storage)?;
    observe_issued(
        &state.audit,
        &mut tx,
        &mut staged,
        &Issued {
            app_id: app.app_id,
            client_id: app.client_id.clone(),
            name: app.name.clone(),
            grant_id: grant,
            jti: issued.access_jti,
            grant_type: CLIENT_CREDENTIALS,
            scope: scope.to_vec(),
            exp: expires_at,
            subject: principal,
        },
        window,
    )
    .await
    .map_err(audit_refusal_reason)?;
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(|_| Refusal::Unavailable("storage"))?;
    Ok(issued)
}

fn audit_refusal_reason(error: kn_audit::AuditError) -> Refusal {
    match error {
        kn_audit::AuditError::LaneClosed(_) => Refusal::Unavailable("audit_lane_closed"),
        _ => Refusal::Unavailable("audit"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn scopes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    /// C11 (3): absent is `api`; identity scopes and unknown ones are `invalid_scope`.
    #[test]
    fn scope_defaults_to_api() {
        let app = scopes(&["openid", "api"]);
        assert_eq!(granted_scope(&app, None).unwrap(), scopes(&["api"]));
        assert_eq!(granted_scope(&app, Some("api")).unwrap(), scopes(&["api"]));
        assert_eq!(granted_scope(&app, Some("api api")).unwrap(), scopes(&["api"]));
        for bad in ["openid", "api openid", "email", "admin", "", " "] {
            assert_eq!(granted_scope(&app, Some(bad)), Err(Refusal::InvalidScope), "{bad:?}");
        }
        assert_eq!(granted_scope(&scopes(&["openid"]), None), Err(Refusal::InvalidScope));
    }

    #[test]
    fn refusals_answer_the_code_alone() {
        for (refusal, status, code) in [
            (Refusal::Unauthorized, 400, "unauthorized_client"),
            (Refusal::InvalidScope, 400, "invalid_scope"),
            (Refusal::InvalidClient("secret_mismatch"), 401, "invalid_client"),
            (Refusal::Unavailable("storage"), 503, "temporarily_unavailable"),
        ] {
            let response = refusal.error().into_response();
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(refusal.code(), code);
        }
        assert!(super::super::audit::REFUSAL_REASONS.contains(&Refusal::Unauthorized.reason()));
        assert!(super::super::audit::REFUSAL_REASONS.contains(&Refusal::InvalidScope.reason()));
    }
}
