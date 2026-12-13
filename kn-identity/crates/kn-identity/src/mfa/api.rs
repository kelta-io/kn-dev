//! `GET` and `DELETE I/mfa-factors` (kn-dev spec p5/05 C11), JSON:API like
//! `I/federated-identities`.
//!
//! - `GET I/mfa-factors?filter[user]=<id>`: the user's factor as a list of 0 or 1. A signed-in
//!   session or a PAT of the issuer's tenant; a delegated, app or service token is `403`.
//!   `filter[user]` is required and a UUID (`400` `INVALID_PARAMETER`). Another user's needs
//!   a credential bound at the tenant's root (`403` `ORG_NODE_NOT_ENFORCED`, kn-dev spec p9/07
//!   C9, until slice p9/07) and `MANAGE_USERS` (`403`). The seed, `key_id`, `last_step` and the
//!   codes are never served.
//! - `DELETE I/mfa-factors/{id}`: the reset. Only a user's code-flow access token, before the
//!   factor is looked up; a factor that is not the caller's (another user's or none) needs a
//!   credential bound at the tenant's root (`403` `ORG_NODE_NOT_ENFORCED`, spec p9/07 C9); core's
//!   `MFA_RESET` admission (current `MANAGE_USERS`, the grant-holder
//!   protection, a platform admin across tenants); the step-up (the caller's grant's `auth_time`
//!   within `identity.mfa.reset-max-auth-age-seconds`, else `403` `REAUTHENTICATION_REQUIRED`).
//!   Under the user lock: the factor deleted (its codes cascade), the user's grants revoked and
//!   sessions purged (`mfa-reset`), `user.mfa_reset` staged, `mfa.reset` written. `204`.

#![allow(clippy::result_large_err)]

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorObject, Identifier, QueryParams, Relationship, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::{Amr, Credential};
use serde_json::{Value, json};
use uuid::Uuid;

use super::store;
use crate::audit::links::Acting;
use crate::audit::{Staged, events};
use crate::claim::MANAGE_USERS;
use crate::core_client::security::{Action, AdmissionRequest, Resource as Target};
use crate::core_client::{CoreError, Principal};
use crate::delivery::commands::{Failure, code_flow_caller};
use crate::delivery::{fence, notices};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, UserLock};
use crate::web::{AppState, Identity, TenantCtx, api_error, cors, resolve};

/// The resource type.
pub const TYPE: &str = "mfa-factors";

fn error(status: StatusCode, code: &str, detail: &str) -> ErrorObject {
    ErrorObject::new(status, code, detail)
}

fn unavailable() -> ErrorObject {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "The service is temporarily unavailable",
    )
}

fn storage<E>(_: E) -> ErrorObject {
    unavailable()
}

fn forbidden(detail: &str) -> ErrorObject {
    error(StatusCode::FORBIDDEN, "FORBIDDEN", detail)
}

fn not_found() -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found")
}

/// The reader: a signed-in session or a PAT of this tenant (spec p5/06's callers).
async fn reader(state: &Identity, ctx: &TenantCtx) -> Result<Principal, ErrorObject> {
    let Some(user) = ctx.assertion.subject else {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Authentication required",
        ));
    };
    if !matches!(ctx.assertion.amr, Some(Amr::Oidc | Amr::Pat)) || ctx.assertion.actor.is_some() {
        return Err(forbidden("A signed-in session or a personal access token is required"));
    }
    // Kn-dev spec p9/02 C14: the caller's permissions are its credential's assignment's.
    match crate::authority::bound(state.core.as_ref(), &ctx.assertion, ctx.id(), user).await {
        Ok(p) if p.tenant_id == ctx.id() && p.user_id == user && p.status == "ACTIVE" => Ok(p),
        Ok(_) | Err(CoreError::NotFound) => Err(forbidden("The caller is not an active user")),
        Err(CoreError::Unavailable(_)) => Err(unavailable()),
    }
}

/// `filter[user]`, required and a UUID; another filter is `400`.
fn user_filter(params: &QueryParams) -> Result<Uuid, ErrorObject> {
    let mut user = None;
    for (raw, value) in params.filters() {
        let parameter = format!("filter{raw}");
        if (raw != "[user]" && raw != "[user][eq]") || user.is_some() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMETER",
                "Only filter[user] is accepted, once",
            )
            .with_source(Source::Parameter(parameter)));
        }
        user = Some(Uuid::parse_str(value).map_err(|_| {
            error(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMETER",
                "filter[user] is a user id",
            )
            .with_source(Source::Parameter(parameter.clone()))
        })?);
    }
    user.ok_or_else(|| {
        error(StatusCode::BAD_REQUEST, "INVALID_PARAMETER", "filter[user] is required")
            .with_source(Source::Parameter("filter[user]".to_owned()))
    })
}

fn resource(ctx: &TenantCtx, factor: &store::Factor, left: u32, now: Timestamp) -> Resource {
    let at = |t: Option<Timestamp>| t.map_or(Value::Null, |t| Value::String(t.to_string()));
    Resource::new(TYPE, factor.id.to_string())
        .attribute("kind", factor.kind.clone())
        .attribute("enrolledAt", factor.created_at.to_string())
        .attribute("lastUsedAt", at(factor.last_used_at))
        .attribute("recoveryCodesLeft", json!(left))
        .attribute("lockedUntil", at(factor.locked_until.filter(|u| *u > now)))
        .relationship(
            "user",
            Relationship::to_one(Some(Identifier::new("users", factor.user_id.to_string()))),
        )
        .self_link(ctx.url(&format!("/{TYPE}/{}", factor.id)))
}

fn finish(state: &Identity, headers: &HeaderMap, mut response: Response) -> Response {
    crate::pages::security_headers(response.headers_mut());
    cors(headers, &state.settings.platform().cors_origins(), false, &mut response);
    response
}

/// `GET I/mfa-factors?filter[user]=<id>`.
pub async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    params: QueryParams,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answer = async {
        let caller = reader(&state, &ctx).await?;
        let user = user_filter(&params)?;
        if user != caller.user_id {
            // Kn-dev spec p9/07 C9: another user's factor only from the root.
            crate::authority::other_user_at_root(&ctx.assertion, ctx.id())?;
            if !(caller.platform_admin || caller.has(MANAGE_USERS)) {
                return Err(forbidden("MANAGE_USERS is required to read another user's factor"));
            }
        }
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/api"))
            .await
            .map_err(storage)?;
        let factor = store::factor_of(&mut tx, user).await.map_err(storage)?;
        let left = match &factor {
            Some(f) => store::codes_left(&mut tx, f.id).await.map_err(storage)?,
            None => 0,
        };
        let now = sql::now(&mut tx).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let built: Result<Vec<Value>, _> = factor.iter().map(|f| resource(&ctx, f, left, now).build()).collect();
        built
            .map(Document::collection)
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error"))
    }
    .await;
    let response = match answer {
        Ok(document) => document.render(StatusCode::OK).into_response(),
        Err(error) => api_error(&request_id, uri.path(), error),
    };
    finish(&state, &headers, response)
}

/// `DELETE I/mfa-factors/{id}`: the reset.
pub async fn delete(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let response = match reset(&state, &ctx, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => api_error(&request_id, uri.path(), error),
    };
    finish(&state, &headers, response)
}

/// `403` `REAUTHENTICATION_REQUIRED` with `meta.maxAuthAge` (C11 → Step-up).
fn reauthenticate(max_age: i64) -> ErrorObject {
    error(
        StatusCode::FORBIDDEN,
        "REAUTHENTICATION_REQUIRED",
        "Sign in again to reset two-factor authentication",
    )
    .with_meta("maxAuthAge", json!(max_age))
}

async fn reset(state: &Identity, ctx: &TenantCtx, id: &str) -> Result<(), ErrorObject> {
    // Only a user's code-flow access token, before the factor is looked up.
    code_flow_caller(&ctx.assertion).map_err(Failure::object)?;
    let Some(Credential::AccessToken { jti, .. }) = ctx.assertion.credential.as_ref() else {
        return Err(Failure::Forbidden.object());
    };
    let jti = Uuid::parse_str(jti).map_err(|_| Failure::Forbidden.object())?;
    let caller = ctx.assertion.subject.ok_or_else(|| Failure::Unauthorized.object())?;
    let id = Uuid::parse_str(id).map_err(|_| not_found())?;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let tenant_values = state
        .settings
        .tenant(ctx.tenant_id().ok_or_else(unavailable)?)
        .await
        .map_err(storage)?;
    let max_age = tenant_values.mfa().reset_max_auth_age_seconds;
    // The factor's owner (no lock): the admission's target.
    let (owner, auth_time) = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/api"))
            .await
            .map_err(storage)?;
        let factor = store::factor_by_id(&mut tx, id).await.map_err(storage)?;
        let auth_time = store::grant_auth_time(&mut tx, caller, jti).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        (factor.map(|f| f.user_id), auth_time)
    };
    // Kn-dev spec p9/07 C9: a factor that is not the caller's, known or not, only from the root
    // (an unknown one answers the same, so a node binding learns nothing of other users' ids).
    if owner != Some(caller) {
        crate::authority::other_user_at_root(&ctx.assertion, ctx.id())?;
    }
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    let tenant = ctx.id();
    // An unknown factor still passes the admission of the caller (a tenant user target is not
    // disclosed before it): the caller's own record stands in.
    let target = Target::User {
        user_id: owner.unwrap_or(caller),
    };
    let request =
        AdmissionRequest::for_context(ctx, Action::MfaReset, tenant, target).map_err(|e| Failure::from(e).object())?;
    let admission = state
        .core
        .security_admit(request, deadline)
        .await
        .map_err(|e| Failure::from(e).object())?;
    // Step-up: the caller's sign-in is recent enough.
    let now = state.clock.now();
    let fresh = auth_time.is_some_and(|t| now.as_second() - t.as_second() <= max_age);
    if !fresh {
        return Err(reauthenticate(max_age));
    }
    let Some(owner) = owner else {
        return Err(not_found());
    };
    let observed = match state.core.security_subject(tenant, owner, deadline).await {
        Ok(observed) => Some(observed),
        Err(crate::core_client::security::Error::NotFound) => None,
        Err(_) => return Err(unavailable()),
    };
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/api"))
        .await
        .map_err(storage)?;
    let lock = fence::lock(&mut tx, owner, deadline).await.map_err(storage)?;
    let current = match &observed {
        Some(observed) => match fence::target(&mut tx, &lock, observed, deadline).await {
            Ok(current) => current,
            Err(_) => return Err(unavailable()),
        },
        None => None,
    };
    let clock_started = tokio::time::Instant::now();
    let db_now = sql::fresh_now(&mut tx).await.map_err(storage)?;
    if !admission.current(Action::MfaReset, tenant, Target::User { user_id: owner }, db_now) {
        return Err(unavailable());
    }
    admission
        .bind_deadline(&mut tx, db_now, clock_started)
        .map_err(storage)?;
    if !admission.permits_protection(current.as_ref().is_some_and(|c| c.protected)) {
        return Err(Failure::Forbidden.object());
    }
    let Some(done) = reset_locked(state, &mut tx, &lock, current.as_ref(), id, db_now)
        .await
        .map_err(storage)?
    else {
        return Err(not_found());
    };
    let acting = Acting::caller(tenant, admission.actor());
    let event = acting
        .on(events::mfa_reset(owner, done.sessions))
        .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
        .build()
        .map_err(storage)?;
    let mut staged = Staged::new();
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
    done.revocations
        .commit_audited(&state.outbox, tx, done.wakes, staged, &state.audit)
        .await
        .map_err(storage)?;
    log_reset(tenant, owner, done.sessions);
    Ok(())
}

/// A reset under the user lock, not yet committed.
pub struct ResetDone {
    /// The revocations to commit.
    pub revocations: Revocations,
    /// The notice to wake.
    pub wakes: Vec<kn_outbox::PendingReceipt>,
    /// The live sessions it ended.
    pub sessions: u32,
}

/// The reset of factor `id` of the locked user (C11 → Success), shared with the break-glass
/// runner: the factor deleted (its codes cascade), the user's grants revoked and sessions purged
/// (`mfa-reset`), and `user.mfa_reset` staged when `current` admits a notice. `None` when the
/// factor is not the locked user's.
///
/// # Errors
///
/// The database, KV or the outbox.
pub async fn reset_locked(
    state: &Identity,
    tx: &mut kn_db::TenantTx<'_>,
    lock: &UserLock,
    current: Option<&fence::Current>,
    id: Uuid,
    now: Timestamp,
) -> Result<Option<ResetDone>, ResetError> {
    if !store::delete_factor(tx, lock, id).await? {
        return Ok(None);
    }
    let mut revocations = Revocations::new();
    revocations
        .revoke(&state.outbox, tx, lock, Selector::User, Reason::MfaReset)
        .await
        .map_err(|_| ResetError)?;
    let sessions = crate::password::forced::end_sessions(state, tx, lock)
        .await
        .ok_or(ResetError)?;
    let mut wakes = Vec::new();
    if let Some(current) = current.filter(|c| c.active_password_user()) {
        let notice = notices::enqueue(state, tx, lock, current, notices::Transition::MfaReset(now))
            .await
            .map_err(|_| ResetError)?;
        wakes.push(notice);
    }
    Ok(Some(ResetDone {
        revocations,
        wakes,
        sessions: u32::try_from(sessions).unwrap_or(u32::MAX),
    }))
}

/// A reset that could not run: the transaction rolls back.
#[derive(Debug, thiserror::Error)]
#[error("the reset could not run")]
pub struct ResetError;

impl From<sqlx::Error> for ResetError {
    fn from(_: sqlx::Error) -> Self {
        Self
    }
}

/// The `security` line and the metric of a committed reset.
pub fn log_reset(tenant: Uuid, user: Uuid, sessions: u32) {
    tracing::info!(
        target: "security",
        action = "mfa.reset",
        tenant_id = %tenant,
        user_id = %user,
        sessions,
        "second factor reset"
    );
    if sessions > 0 {
        crate::metrics::sessions_ended(Reason::MfaReset.as_str(), sessions as usize);
    }
}
