//! Direct login, test only (spec p1/09a → Direct login): `POST I/auth/direct-login` exists only
//! when `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` and `identity.direct-login.enabled` is `true`;
//! otherwise it answers `404` with no body and does no lookup.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_service::RequestId;
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;
use uuid::Uuid;

use crate::audit::attempt::{Attempt, detach, limited};
use crate::oidc::claims::{Issue, issue};
use crate::oidc::signin::{Checked, DIRECT_LOGIN, Proven, SignInHow, check_password, subject_of_match};
use crate::pages::read::{request_locales, sign_in_data};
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
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let task = state.clone();
    detach(&state, started, &request_id, temporarily_unavailable, move |attempt| {
        attempt_login(task, attempt, slug, method, uri, headers, body)
    })
    .await
}

async fn attempt_login(
    state: AppState,
    attempt: Attempt,
    slug: String,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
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
    if !attempt.admit(&ctx, &headers).await {
        return temporarily_unavailable();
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
    // Before any password work; a failed read answers 503, never a guess (kn-dev spec p5/02 C7).
    let locales = request_locales(&headers, None);
    let data = match sign_in_data(&state, &ctx, &locales).await {
        Ok(data) if data.seeded => data,
        _ => return temporarily_unavailable(),
    };
    let how = SignInHow {
        client_id: &client.client_id,
        method: DIRECT_LOGIN,
        password_method: data.password_method(),
        federation: None,
        assignment: None,
    };
    let checked = check_password(
        &state,
        &attempt,
        &ctx,
        &tenant_values,
        &username,
        Secret::new(password),
        how,
    )
    .await;
    let (found, proven) = match checked {
        Checked::Ok(found, proven) => (found, proven),
        // kn-dev spec p5/05 C9: no page to show the step; wins over a flagged or expired credential
        // (the check decides the step first). `sign-in.failed` `mfa-required` is written.
        Checked::Step(..) => {
            return json_no_store(
                StatusCode::UNAUTHORIZED,
                &json!({
                    "error": "mfa_required",
                    "error_description": "This account requires multi-factor authentication; use the browser sign-in",
                }),
            );
        }
        // Spec p1/09b C17: a flagged credential gets no token until its user changes it at the
        // sign-in form. The password was right, so this is not counted as a failure.
        Checked::MustChange(..) => {
            return json_no_store(
                StatusCode::FORBIDDEN,
                &json!({
                    "error": "credentials_expired",
                    "error_description": "Password must be changed before this account can authenticate",
                }),
            );
        }
        Checked::Unavailable => return temporarily_unavailable(),
        Checked::Limited(retry_after) => {
            let body = json!({
                "error": "audit_limit_exceeded",
                "error_description": "Too many requests",
            });
            return limited(json_no_store(StatusCode::TOO_MANY_REQUESTS, &body), retry_after);
        }
        // A method the tenant does not offer fails like any failure (C12).
        Checked::Failed | Checked::NotOffered => {
            return json_no_store(
                StatusCode::UNAUTHORIZED,
                &json!({ "error": "invalid_credentials", "error_description": "Authentication failed" }),
            );
        }
    };
    let scope: Vec<String> = SCOPE.iter().map(|s| (*s).to_owned()).collect();
    // Kn-dev spec p9/02 R15: the default rule, without a picker; R33: the password method's
    // `profiles` and MFA rule judged on the pick.
    let Some(method) = data.password_method() else {
        return temporarily_unavailable();
    };
    let Some(chosen) = crate::assignments::non_interactive(&found, method, state.clock.now()) else {
        return json_no_store(
            StatusCode::FORBIDDEN,
            &json!({ "error": "access_denied", "error_description": crate::assignments::picker::NO_ACTIVE_ASSIGNMENT }),
        );
    };
    let subject =
        subject_of_match(&found).bound(chosen.pick, Some(chosen.profile_id), Some(chosen.profile_name.clone()));
    // The grant under the lock of the transaction that proved the password (review finding 7).
    let Proven {
        mut tx,
        lock,
        db_now: issued_at,
        audit,
        done,
    } = *proven;
    // Every token mint for a user takes the step's proof (kn-dev spec p5/05 C6).
    let Some(done) = done else {
        return temporarily_unavailable();
    };
    // Kn-dev spec p9/09 R27: a node that requires a factor refuses as the method's rule does.
    if crate::assignments::needs_step_up(
        method,
        crate::assignments::target_of(&found.assignments, &chosen),
        done.amr(),
    ) {
        drop(tx);
        return json_no_store(
            StatusCode::UNAUTHORIZED,
            &json!({
                "error": "mfa_required",
                "error_description": "This account requires multi-factor authentication; use the browser sign-in",
            }),
        );
    }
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
                amr: done.amr(),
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
                amr: done.amr(),
                access_jti: tokens.access_jti,
                access_expires_at: tokens.access_expires_at,
                device: Default::default(),
                refresh: None,
                binding: chosen.pick.bound(),
                sign_in_method: None,
                // Kn-dev spec p9/09 R34: the password method, by id and node.
                method: Some(crate::session::MethodId::of(method)),
            },
        )
        .await
        .ok()?;
        audit.commit(&state.audit, tx).await.ok()?;
        Some(tokens)
    }
    .await;
    let Some(tokens) = recorded else {
        return temporarily_unavailable();
    };
    crate::assignments::record_use(&state, ctx.id(), chosen.pick.assignment).await;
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
