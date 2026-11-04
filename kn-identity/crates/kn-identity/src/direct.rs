//! Direct login, test only (spec p1/09a → Direct login): `POST I/auth/direct-login` exists only
//! when `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` and `identity.direct-login.enabled` is `true`;
//! otherwise it answers `404` with no body and does no lookup.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;
use uuid::Uuid;

use crate::oidc::claims::{Issue, issue};
use crate::oidc::signin::{Checked, Proven, check_password, subject_of_match};
use crate::password::pad_failure;
use crate::store::sql::{self, NewGrant};
use crate::web::{AppState, json_no_store, resolve, temporarily_unavailable};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    username: Option<String>,
    password: Option<String>,
    tenant_slug: Option<String>,
}

const SCOPE: [&str; 3] = ["openid", "profile", "email"];

/// Whether the route exists now: both keys on.
pub fn enabled(allowed: bool, setting: bool) -> bool {
    allowed && setting
}

/// `POST I/auth/direct-login`.
pub async fn direct_login(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let values = state.settings.platform();
    if !enabled(state.direct_login_allowed, values.direct_login_enabled()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let bad = |message: &str| json_no_store(StatusCode::BAD_REQUEST, &json!({ "error": message }));
    let Ok(body) = serde_json::from_str::<Body>(&body) else {
        return bad("username and password are required");
    };
    let (Some(username), Some(password)) = (
        body.username.filter(|u| !u.is_empty()),
        body.password.filter(|p| !p.is_empty()),
    ) else {
        return bad("username and password are required");
    };
    if body.tenant_slug.is_some_and(|s| s != ctx.tenant.slug) {
        return bad("tenantSlug does not match the issuer");
    }
    let Some(client) = values.client(&values.direct_login_client()) else {
        tracing::error!("identity.direct-login.client-id names no client");
        return temporarily_unavailable();
    };
    let Some(tenant_id) = ctx.tenant_id() else {
        return temporarily_unavailable();
    };
    let tenant_values = match state.settings.tenant(tenant_id).await {
        Ok(v) => v,
        Err(_) => return temporarily_unavailable(),
    };
    let (found, proven) = match check_password(&state, &ctx, &tenant_values, &username, Secret::new(password)).await {
        Checked::Ok(found, proven) => (found, proven),
        // Spec p1/09b C17: a flagged credential gets no token until its user changes it at the
        // sign-in form. The password was right, so this is not counted as a failure.
        Checked::MustChange(_, _) => {
            return json_no_store(
                StatusCode::FORBIDDEN,
                &json!({
                    "error": "credentials_expired",
                    "error_description": "Password must be changed before this account can authenticate",
                }),
            );
        }
        Checked::Unavailable => return temporarily_unavailable(),
        Checked::Failed => {
            pad_failure(started, tenant_values.min_failure()).await;
            return json_no_store(
                StatusCode::UNAUTHORIZED,
                &json!({ "error": "invalid_credentials", "error_description": "Authentication failed" }),
            );
        }
    };
    let scope: Vec<String> = SCOPE.iter().map(|s| (*s).to_owned()).collect();
    let subject = subject_of_match(&found);
    // The grant under the lock of the transaction that proved the password (review finding 7).
    let Proven {
        mut tx,
        lock,
        db_now: issued_at,
    } = *proven;
    let recorded = async {
        let tokens = issue(
            &state.keys,
            &Issue {
                issuer: &ctx.issuer,
                tenant_id: ctx.id(),
                client: &client,
                scope: &scope,
                subject: &subject,
                auth_time: issued_at,
                nonce: None,
                sid: None,
                acr: None,
                issued_at,
            },
        );
        sql::insert_grant(
            &mut tx,
            &lock,
            &NewGrant {
                id: Uuid::now_v7(),
                client_id: &client.client_id,
                session_sid: None,
                code_hash: None,
                scope: &scope,
                auth_time: issued_at,
                acr: None,
                access_jti: tokens.access_jti,
                access_expires_at: tokens.access_expires_at,
                refresh: None,
            },
        )
        .await
        .ok()?;
        tx.commit().await.ok()?;
        Some(tokens)
    }
    .await;
    let Some(tokens) = recorded else {
        return temporarily_unavailable();
    };
    if let Err(error) = state.core.record_login(ctx.id(), found.user_id).await {
        tracing::warn!(%error, "recording the login failed; the sign-in stands");
    }
    tracing::info!(
        target: "security",
        action = "direct_login.succeeded",
        tenant_id = %ctx.id(),
        user_id = %found.user_id,
        "direct login"
    );
    json_no_store(
        StatusCode::OK,
        &json!({
            "access_token": tokens.access_token,
            "id_token": tokens.id_token,
            "token_type": "Bearer",
            "expires_in": tokens.expires_in,
        }),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn needs_both_keys() {
        assert!(super::enabled(true, true));
        assert!(!super::enabled(true, false));
        assert!(!super::enabled(false, true));
    }
}
