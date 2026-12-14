//! The revocation endpoint, `POST I/oauth2/revoke` (RFC 7009; spec p1/09b → Revocation
//! endpoint). Revoking a token revokes its whole grant (Q6), under the user lock, through the
//! revoke procedure, so its access tokens get markers.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse as _, Response};
use kn_config::Secret;
use serde_json::Value;
use uuid::Uuid;

use crate::clients::Client;
use crate::keys::Typ;
use crate::oidc::refresh::{self, RefreshCookie, with_cookie};
use crate::oidc::token::{TokenError, authenticated_client};
use crate::store::revoke::{Reason, Selector};
use crate::store::sql::{self, GrantRow};
use crate::web::{AppState, Identity, TenantCtx, pairs, resolve, take_secret};

/// `POST I/oauth2/revoke`.
pub async fn revoke(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let mut response = match run(&state, &ctx, &headers, body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    crate::web::portal_cors(&state, ctx.id(), &headers, true, &mut response);
    response
}

/// `200`, empty body, `Cache-Control: no-store` (RFC 7009 §2.2).
fn revoked_ok() -> Response {
    let mut response = (StatusCode::OK, Body::empty()).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A value of three dot-separated parts is read as an access token; anything else as a refresh
/// token. The two shapes cannot be confused, so `token_type_hint` is ignored.
fn is_jwt_shape(token: &str) -> bool {
    token.split('.').count() == 3
}

enum Presented {
    Access(Secret<String>),
    Refresh(Secret<String>),
}

async fn run(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, body: String) -> Result<Response, TokenError> {
    let mut form = pairs(&body);
    drop(body);
    // `token` leaves the parsed form as a `Secret` (review finding 6); a repeat is refused after
    // client authentication.
    let token = take_secret(&mut form, "token");
    // 1. Client authentication.
    let (client, with_secret) = authenticated_client(state, ctx, headers, &form).await?;
    let token = token.map_err(|_| TokenError::BadRequest("invalid_request", "A parameter is repeated."))?;
    // 2. The token; for a cookie client, the Origin rule and the cookie.
    let presented = if client.refresh_token_cookie {
        if !refresh::origin_allowed(state, ctx, headers) {
            return Err(TokenError::BadRequest(
                "invalid_request",
                "The request's Origin is not allowed for this client.",
            ));
        }
        match token {
            None => {
                // The cookie is read: whatever the revocation answers from here, `Err` included,
                // it clears the cookie (step 6).
                let cookie = RefreshCookie::of(state, ctx);
                let presented = cookie.read(headers).map(Presented::Refresh);
                let response = match revoke_presented(state, ctx, &client, with_secret, presented).await {
                    Ok(()) => revoked_ok(),
                    Err(error) => error.into_response(),
                };
                return Ok(with_cookie(response, &cookie.clear()));
            }
            Some(t) if is_jwt_shape(t.expose()) => Presented::Access(t),
            Some(_) => {
                return Err(TokenError::BadRequest(
                    "invalid_request",
                    "This client's refresh token is a cookie, never a parameter.",
                ));
            }
        }
    } else {
        match token.filter(|t| !t.expose().is_empty()) {
            None => return Err(TokenError::BadRequest("invalid_request", "token is required.")),
            Some(t) if is_jwt_shape(t.expose()) => Presented::Access(t),
            Some(t) => Presented::Refresh(t),
        }
    };
    revoke_presented(state, ctx, &client, with_secret, Some(presented)).await?;
    Ok(revoked_ok())
}

/// Steps 3–6: `Ok` answers `200` with an empty body.
async fn revoke_presented(
    state: &Identity,
    ctx: &TenantCtx,
    client: &Client,
    with_secret: bool,
    presented: Option<Presented>,
) -> Result<(), TokenError> {
    // 3. Its grant. 4. Not found, unverifiable, an ID token or already revoked: 200.
    let Some(presented) = presented else {
        return Ok(());
    };
    let Some(grant) = grant_of(state, ctx, presented).await? else {
        return Ok(());
    };
    if grant.revoked_at.is_some() {
        return Ok(());
    }
    // 5. Another client's token: nothing revoked; a public caller learns nothing (finding 11).
    if grant.client_id != client.client_id {
        tracing::info!(target: "security", action = "revocation.foreign_client", tenant_id = %ctx.id(), user_id = %grant.user_id, client_id = %crate::clients::url::log_id(&client.client_id), grant_id = %grant.id, "a client tried to revoke another client's token");
        if with_secret {
            return Err(TokenError::BadRequest(
                "invalid_request",
                "The token was issued to another client.",
            ));
        }
        return Ok(());
    }
    // 6. Revoke the whole grant.
    refresh::revoke_in_own_tx(
        state,
        ctx,
        grant.user_id,
        Selector::Grant(grant.id),
        Reason::ClientRevoke,
    )
    .await
    .map_err(|_| TokenError::Unavailable)
}

/// The grant of a presented token: an access token of this issuer (`typ` `at+jwt`, a published
/// key, `iss` = `I`, expiry ignored) by its `jti`, or a refresh token by its hash.
async fn grant_of(state: &Identity, ctx: &TenantCtx, presented: Presented) -> Result<Option<GrantRow>, TokenError> {
    let scope = ctx.scope().ok_or(TokenError::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/revocation"))
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let grant = match presented {
        Presented::Access(token) => {
            let Some(jti) = access_jti(state, ctx, &token) else {
                return Ok(None);
            };
            sql::grant_of_jti(&mut tx, jti)
                .await
                .map_err(|_| TokenError::Unavailable)?
        }
        Presented::Refresh(token) => sql::refresh_token(&mut tx, &refresh::hash_of(&token))
            .await
            .map_err(|_| TokenError::Unavailable)?
            .map(|row| row.grant),
    };
    tx.commit().await.map_err(|_| TokenError::Unavailable)?;
    Ok(grant)
}

fn access_jti(state: &Identity, ctx: &TenantCtx, token: &Secret<String>) -> Option<Uuid> {
    let claims = state.keys.verify(Typ::AccessToken, token.expose()).ok()?;
    if claims.get("iss").and_then(Value::as_str) != Some(ctx.issuer.as_str()) {
        return None;
    }
    claims
        .get("jti")
        .and_then(Value::as_str)
        .and_then(|v| Uuid::parse_str(v).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_told_apart() {
        assert!(is_jwt_shape("a.b.c"));
        assert!(!is_jwt_shape("dGhpcyBpcyBhIHJlZnJlc2ggdG9rZW4"));
        assert!(!is_jwt_shape("a.b"));
    }
}
