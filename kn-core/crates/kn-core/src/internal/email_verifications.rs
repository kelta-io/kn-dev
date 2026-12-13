//! `POST /internal/users/{userId}/email-verifications` (kn-dev spec p5/03 C9): kn-identity stamps a
//! user's `emailVerifiedAt` after a mailed link's redemption proved the user reads mail at the
//! link's address. **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! The caller is kn-identity alone: `KN_INTERNAL_TOKEN` opens the route and names no one (the edge
//! and kn-notify hold it too), so the request also carries a `Kn-System-Call` signed with
//! kn-identity's access-token ring, verified as `POST /internal/port-calls` verifies it (the same
//! keys, the same single-use `jti` map). The call's `body_sha256` binds this exact body, and its
//! `tenant_id` must equal the body's `tenantId`.
//!
//! Checks, in order: the token (`401`, no body); the system call (`403`, no body: missing, failing
//! S1–S9, a `sub` other than `kn-identity`; `503` while kn-identity's keys cannot be read or the
//! replay map is full); the path and the body (`400 INVALID_PAYLOAD`: `{tenantId, email}`, no other
//! member); the body's `tenantId` is the call's `tenant_id` (`403`); the tenant is `ACTIVE` (`404
//! TENANT_NOT_FOUND`). Then, in the tenant's `TenantTx`, one narrow update of the system-maintained
//! field, as the logins stamp: no history, no record-change event, `updatedAt` unchanged. `204`
//! when the user is `ACTIVE`, not `SERVICE` and its stored email is the body's (an earlier time is
//! kept); `404 NOT_FOUND` when the user is missing or not `ACTIVE`; `409 EMAIL_CHANGED` when its
//! email is another address. No body or email is logged.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::ApiError;
use core_identity_data::signin::{self, EmailVerification};
use kn_db::TenantId;
use kn_service::is_internal_caller;
use serde::Deserialize;
use uuid::Uuid;

use super::{InternalCalls, SystemCallFailure, TENANT_NOT_FOUND};

/// The route.
pub const PATH: &str = "/internal/users/{userId}/email-verifications";

/// The one system module that may call it.
pub const CALLER: &str = "kn-identity";

/// `409`: the user's stored email is not the body's.
pub const EMAIL_CHANGED: &str = "EMAIL_CHANGED";

/// `400`: the path or the body is malformed.
pub const INVALID_PAYLOAD: &str = "INVALID_PAYLOAD";

/// The largest body the route reads.
pub const MAX_BODY_BYTES: usize = 4 * 1024;

/// The body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Body {
    tenant_id: Uuid,
    email: String,
}

fn invalid(detail: &str, pointer: &str) -> Response {
    ApiError::at(StatusCode::BAD_REQUEST, INVALID_PAYLOAD, detail, pointer).into_response()
}

/// `POST /internal/users/{userId}/email-verifications`.
pub(crate) async fn post(
    State(state): State<InternalCalls>,
    headers: HeaderMap,
    Path(user): Path<String>,
    body: Bytes,
) -> Response {
    // (1) The token: it opens the route and names no one.
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    // (2) The system call names kn-identity: any other caller is `403`.
    let verified = match state.system_call(&headers, &body).await {
        Ok(verified) => verified,
        Err(SystemCallFailure::Refused) => return StatusCode::FORBIDDEN.into_response(),
        Err(SystemCallFailure::Unavailable) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    if verified.sub != CALLER {
        tracing::info!(target: "security", caller = %verified.sub, "an email verification came from another module");
        return StatusCode::FORBIDDEN.into_response();
    }

    // (3) The path and the body.
    let Ok(user) = Uuid::parse_str(&user) else {
        return invalid("userId is not a UUID", "");
    };
    if body.len() > MAX_BODY_BYTES {
        return invalid("The body is too large", "");
    }
    let Ok(request) = serde_json::from_slice::<Body>(&body) else {
        return invalid("The body is {tenantId, email}", "");
    };
    let email = request.email.trim().to_lowercase();
    if !(3..=320).contains(&email.chars().count()) {
        return invalid("The email is 3 to 320 characters", "/email");
    }

    // (4) The tenant is the system call's, and ACTIVE.
    if request.tenant_id.to_string() != verified.tenant_id {
        tracing::info!(target: "security", "an email verification named another tenant than its system call");
        return StatusCode::FORBIDDEN.into_response();
    }
    let tenant = TenantId::from_uuid(request.tenant_id)
        .ok()
        .and_then(|id| state.tenants.get(id))
        .filter(|tenant| tenant.is_routable());
    let Some(tenant) = tenant else {
        return ApiError::new(StatusCode::NOT_FOUND, TENANT_NOT_FOUND, "The tenant is not active").into_response();
    };
    // Checked: the token, kn-identity's verified system call and an ACTIVE tenant (kn-dev spec
    // p5/17 C5).
    kn_telemetry::tenant::record(&tracing::Span::current(), tenant.id.as_uuid());

    // (5) The narrow update.
    match stamp(&state, &tenant.scope(), user, &email).await {
        Ok(EmailVerification::Stamped) => StatusCode::NO_CONTENT.into_response(),
        Ok(EmailVerification::NoUser) => ApiError::not_found("User not found").into_response(),
        Ok(EmailVerification::OtherEmail) => ApiError::new(
            StatusCode::CONFLICT,
            EMAIL_CHANGED,
            "The user's email is another address",
        )
        .into_response(),
        Err(error) => error.into_response(),
    }
}

async fn stamp(
    state: &InternalCalls,
    scope: &kn_db::TenantScope,
    user: Uuid,
    email: &str,
) -> Result<EmailVerification, ApiError> {
    let mut tx = state
        .records
        .db()
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:internal/email_verifications"))
        .await?;
    let done = signin::verify_email(&mut tx, user, email)
        .await
        .map_err(kn_db::DbError::from)?;
    tx.commit().await?;
    Ok(done)
}
