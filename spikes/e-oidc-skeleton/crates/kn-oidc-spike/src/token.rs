//! `/oauth2/token`: client authentication, `authorization_code` and `refresh_token` grants.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::claims::{id_token_extra, kelta_claims};
use crate::config::{AuthMethod, Client, GrantType};
use crate::secret::ct_eq;
use crate::store::{AccessRecord, Grant, Redeem, RefreshRecord, Rotate};
use crate::util::{Params, at_hash, is_valid_pkce_value, now, pkce_s256, random_token};
use crate::{AppState, is_form, oauth_error};

pub async fn token(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_form(&headers) {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the body must be application/x-www-form-urlencoded",
        );
    }
    let Ok(text) = std::str::from_utf8(&body) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "body is not UTF-8",
        );
    };
    let p = Params::parse(text);
    if let Some(d) = p.duplicates.first() {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &format!("parameter {d} is repeated"),
        );
    }
    let client = match authenticate(&st, &headers, &p) {
        Ok(c) => c,
        Err(resp) => return *resp,
    };
    let allowed = |g: GrantType| client.grant_types.contains(&g);
    match p.get("grant_type") {
        Some("authorization_code") if allowed(GrantType::AuthorizationCode) => {
            code_grant(&st, client, &p)
        }
        Some("refresh_token") if allowed(GrantType::RefreshToken) => refresh_grant(&st, client, &p),
        Some("authorization_code" | "refresh_token") => oauth_error(
            StatusCode::BAD_REQUEST,
            "unauthorized_client",
            "the client may not use this grant type",
        ),
        Some(_) => oauth_error(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "grant_type is not supported",
        ),
        None => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "grant_type is missing",
        ),
    }
}

/// RFC 6749 2.3.1. Exactly one method per request; the method must be one the client has.
fn authenticate<'a>(
    st: &'a AppState,
    headers: &HeaderMap,
    p: &Params,
) -> Result<&'a Client, Box<Response>> {
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
        .map(|(_, cred)| cred.trim());

    let invalid_client = |basic_attempted: bool| {
        let mut resp = oauth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "client authentication failed",
        );
        if basic_attempted {
            resp.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"oauth2\""),
            );
        }
        Box::new(resp)
    };

    match (basic, p.get("client_secret")) {
        (Some(_), Some(_)) => Err(Box::new(oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "more than one client authentication method",
        ))),
        (Some(cred), None) => {
            // The id and secret are form-urlencoded before base64 (RFC 6749 2.3.1).
            let decoded = STANDARD
                .decode(cred)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .ok_or_else(|| invalid_client(true))?;
            let (id, secret) = decoded
                .split_once(':')
                .ok_or_else(|| invalid_client(true))?;
            let id = form_decode(id);
            let secret = form_decode(secret);
            if p.get("client_id").is_some_and(|form_id| form_id != id) {
                return Err(invalid_client(true));
            }
            check_secret(st, &id, &secret, AuthMethod::ClientSecretBasic)
                .ok_or_else(|| invalid_client(true))
        }
        (None, Some(secret)) => {
            let id = p.get("client_id").ok_or_else(|| invalid_client(false))?;
            check_secret(st, id, secret, AuthMethod::ClientSecretPost)
                .ok_or_else(|| invalid_client(false))
        }
        (None, None) => {
            let id = p.get("client_id").ok_or_else(|| invalid_client(false))?;
            st.0.seed
                .client(id)
                .filter(|c| c.auth_methods.contains(&AuthMethod::None))
                .ok_or_else(|| invalid_client(false))
        }
    }
}

fn check_secret<'a>(
    st: &'a AppState,
    id: &str,
    secret: &str,
    method: AuthMethod,
) -> Option<&'a Client> {
    let client = st.0.seed.client(id);
    let expected = client
        .and_then(|c| c.client_secret.as_ref())
        .map_or("", |s| s.expose().as_str());
    // Always compare, so an unknown client id costs the same as a wrong secret.
    let ok = ct_eq(secret.as_bytes(), expected.as_bytes());
    client.filter(|c| ok && !expected.is_empty() && c.auth_methods.contains(&method))
}

fn form_decode(s: &str) -> String {
    form_urlencoded::parse(format!("x={s}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

fn code_grant(st: &AppState, client: &Client, p: &Params) -> Response {
    let invalid_grant = |d: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", d);
    let Some(code) = p.get("code") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "code is missing",
        );
    };
    let redirect_uri = p.get("redirect_uri");
    let verifier = p.get("code_verifier");
    let outcome = st.0.store.redeem_code(code, |rec| {
        if rec.grant.client_id != client.client_id {
            return Err("code was not issued to this client");
        }
        // OIDC always sends redirect_uri at the authorization endpoint, so it is required here.
        if redirect_uri != Some(rec.redirect_uri.as_str()) {
            return Err("redirect_uri does not match the authorization request");
        }
        match (&rec.code_challenge, verifier) {
            (Some(challenge), Some(v)) if is_valid_pkce_value(v) && pkce_s256(v) == *challenge => {
                Ok(())
            }
            (Some(_), Some(_)) => Err("code_verifier does not match code_challenge"),
            (Some(_), None) => Err("code_verifier is required"),
            (None, Some(_)) => Err("code_verifier sent but no code_challenge was"),
            (None, None) => Ok(()),
        }
    });
    match outcome {
        Redeem::Ok(rec) => {
            let with_refresh = client.grant_types.contains(&GrantType::RefreshToken);
            issue_tokens(st, client, rec.grant, rec.nonce.as_deref(), with_refresh)
        }
        Redeem::Missing | Redeem::Expired => invalid_grant("code is invalid or expired"),
        Redeem::Reused => invalid_grant("code was already used; tokens issued from it are revoked"),
        Redeem::Rejected(why) => invalid_grant(why),
    }
}

fn refresh_grant(st: &AppState, client: &Client, p: &Params) -> Response {
    let invalid_grant = |d: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", d);
    let Some(token) = p.get("refresh_token") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "refresh_token is missing",
        );
    };
    match st.0.store.rotate_refresh(token, &client.client_id) {
        Rotate::Ok(rec) => {
            let mut grant = rec.grant;
            if let Some(requested) = p.get("scope") {
                let requested: Vec<String> = requested
                    .split_ascii_whitespace()
                    .map(str::to_owned)
                    .collect();
                if requested.iter().any(|s| !grant.scope.contains(s)) {
                    return oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_scope",
                        "scope exceeds the original grant",
                    );
                }
                grant.scope = requested;
            }
            issue_tokens(st, client, grant, None, true)
        }
        Rotate::Missing | Rotate::Expired | Rotate::Revoked => {
            invalid_grant("refresh token is invalid, expired or revoked")
        }
        Rotate::Reused => invalid_grant("refresh token was already used; the grant is revoked"),
    }
}

/// Access token (RS256 JWT, as today), ID token, and a rotated refresh token.
fn issue_tokens(
    st: &AppState,
    client: &Client,
    grant: Grant,
    nonce: Option<&str>,
    with_refresh: bool,
) -> Response {
    let Some(user) = st.0.seed.user_by_sub(&grant.sub) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "the user no longer exists",
        );
    };
    let settings = st.settings();
    let t = now();
    let access_ttl = client.access_token_ttl.unwrap_or(settings.access_token_ttl);
    let issuer = st.issuer();

    // Access token: the claims today's KeltaTokenCustomizer adds to a user token.
    let jti = random_token();
    let mut at = Map::new();
    at.insert("iss".into(), json!(issuer));
    at.insert("sub".into(), json!(grant.sub));
    at.insert("aud".into(), json!(client.client_id));
    at.insert("nbf".into(), json!(t));
    at.insert("iat".into(), json!(t));
    at.insert("exp".into(), json!(t + access_ttl));
    at.insert("scope".into(), json!(grant.scope));
    at.insert("jti".into(), json!(jti));
    for c in ["email", "preferred_username"] {
        if let Some(v) = user.claims.get(c) {
            at.insert(c.into(), v.clone());
        }
    }
    kelta_claims(user, &mut at);
    at.insert("auth_method".into(), json!("internal"));
    let access_token = st.0.keys.sign(&Value::Object(at));
    st.0.store.put_access(
        &jti,
        AccessRecord {
            grant: grant.clone(),
            expires_at: t + access_ttl,
        },
    );

    let mut id = Map::new();
    id.insert("iss".into(), json!(issuer));
    id.insert("sub".into(), json!(grant.sub));
    id.insert("aud".into(), json!([client.client_id]));
    id.insert("azp".into(), json!(client.client_id));
    id.insert("iat".into(), json!(t));
    id.insert("exp".into(), json!(t + settings.id_token_ttl));
    id.insert("auth_time".into(), json!(grant.auth_time));
    if let Some(n) = nonce {
        id.insert("nonce".into(), json!(n));
    }
    id.insert("sid".into(), json!(grant.sid));
    id.insert("at_hash".into(), json!(at_hash(&access_token)));
    if let Some(acr) = &grant.acr {
        id.insert("acr".into(), json!(acr));
    }
    for (k, v) in id_token_extra(user, &grant.scope, &grant.claims, &client.id_token_claims) {
        id.insert(k, v);
    }
    let id_token = st.0.keys.sign(&Value::Object(id));

    let mut body = json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": access_ttl,
        "scope": grant.scope.join(" "),
        "id_token": id_token,
    });
    if with_refresh {
        let refresh_ttl = client
            .refresh_token_ttl
            .unwrap_or(settings.refresh_token_ttl);
        let refresh = st.0.store.put_refresh(RefreshRecord {
            grant,
            expires_at: t + refresh_ttl,
            used: false,
        });
        body["refresh_token"] = json!(refresh);
    }

    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::PRAGMA, "no-cache"),
        ],
        axum::Json(body),
    )
        .into_response()
}
