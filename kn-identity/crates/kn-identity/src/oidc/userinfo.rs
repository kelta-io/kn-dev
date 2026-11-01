//! Userinfo (spec p1/09a → Userinfo): bearer verification (finding 1), the grant check in
//! Postgres (spec 09b X5), the lookup by email (C14) and the `statusChangedAt` rule.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::core_client::CoreError;
use crate::keys::{SigningKeys, Typ};
use crate::store::sql;
use crate::web::{AppState, Identity, TenantCtx, cors, json_no_store, pairs, resolve, single};

/// Why a bearer token is refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// `401` `invalid_token`.
    InvalidToken,
    /// `503`.
    Unavailable,
}

/// A verified access token's claims.
#[derive(Debug)]
pub struct Bearer {
    /// `sub`.
    pub user: Uuid,
    /// `jti`.
    pub jti: Uuid,
    /// `email`.
    pub email: String,
    /// `scope`.
    pub scope: Vec<String>,
}

/// Bearer verification (finding 1): `typ` `at+jwt`, `RS256`, a known `kid`, no `crit`, a valid
/// signature, `iss` = `issuer` and `exp` after `now`.
pub fn verify_bearer(keys: &SigningKeys, issuer: &str, token: &str, now: Timestamp) -> Result<Bearer, Refused> {
    let claims = keys
        .verify(Typ::AccessToken, token)
        .map_err(|_| Refused::InvalidToken)?;
    let str_of = |name: &str| claims.get(name).and_then(Value::as_str);
    if str_of("iss") != Some(issuer) {
        return Err(Refused::InvalidToken);
    }
    let exp = claims.get("exp").and_then(Value::as_i64).ok_or(Refused::InvalidToken)?;
    if exp <= now.as_second() {
        return Err(Refused::InvalidToken);
    }
    let uuid = |name: &str| {
        str_of(name)
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or(Refused::InvalidToken)
    };
    Ok(Bearer {
        user: uuid("sub")?,
        jti: uuid("jti")?,
        email: str_of("email").ok_or(Refused::InvalidToken)?.to_owned(),
        scope: claims
            .get("scope")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
    })
}

/// The bearer token of a request: the `Authorization` header, or `access_token` in a form body;
/// a token in the query string is ignored (finding 25).
pub fn bearer_of(headers: &HeaderMap, body: &str) -> Option<String> {
    if let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        return value.strip_prefix("Bearer ").map(str::to_owned);
    }
    let is_form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));
    if is_form {
        return single(&pairs(body), "access_token").ok().flatten().map(str::to_owned);
    }
    None
}

fn refused(error: Option<&'static str>) -> Response {
    let mut response = json_no_store(StatusCode::UNAUTHORIZED, &json!({}));
    let challenge = match error {
        Some(e) => format!(r#"Bearer error="{e}""#),
        None => "Bearer".to_owned(),
    };
    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The checks after verification: the grant is live, the user is still the token's, and
/// neither the user nor the tenant changed status after the grant.
pub async fn check(state: &Identity, ctx: &TenantCtx, bearer: &Bearer) -> Result<Value, Refused> {
    let scope = ctx.scope().ok_or(Refused::Unavailable)?;
    let created = async {
        let mut tx = state.db.begin_tenant(&scope).await.ok()?;
        let created = sql::live_grant_of_jti(&mut tx, bearer.jti).await.ok()?;
        tx.commit().await.ok()?;
        Some(created)
    }
    .await
    .ok_or(Refused::Unavailable)?;
    let Some(created) = created else {
        return Err(Refused::InvalidToken);
    };
    let user = match state.core.lookup(ctx.id(), &bearer.email).await {
        Ok(user) => user,
        Err(CoreError::NotFound) => return Err(Refused::InvalidToken),
        Err(CoreError::Unavailable(_)) => return Err(Refused::Unavailable),
    };
    let tenant_changed = state
        .tenants
        .by_id(ctx.id())
        .map_or(ctx.tenant.status_changed_at, |t| t.status_changed_at);
    if user.user_id != bearer.user || created < user.status_changed_at || created < tenant_changed {
        return Err(Refused::InvalidToken);
    }
    let mut answer = Map::new();
    answer.insert("sub".into(), json!(user.user_id));
    if bearer.scope.iter().any(|s| s == "email") {
        answer.insert("email".into(), json!(user.email));
    }
    if bearer.scope.iter().any(|s| s == "profile") {
        answer.insert("name".into(), json!(user.display_name));
        answer.insert("preferred_username".into(), json!(user.email));
    }
    Ok(Value::Object(answer))
}

/// `GET` and `POST I/userinfo`.
pub async fn userinfo(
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
    let mut response = match bearer_of(&headers, &body) {
        None => refused(None),
        Some(token) => match verify_bearer(&state.keys, &ctx.issuer, &token, state.clock.now()) {
            Err(_) => refused(Some("invalid_token")),
            Ok(bearer) => match check(&state, &ctx, &bearer).await {
                Ok(answer) => json_no_store(StatusCode::OK, &answer),
                Err(Refused::InvalidToken) => refused(Some("invalid_token")),
                Err(Refused::Unavailable) => crate::web::temporarily_unavailable(),
            },
        },
    };
    cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use super::*;
    use crate::keys::testing::jwk_set;
    use crate::oidc::claims::tests::{client, subject};
    use crate::oidc::claims::{Issue, issue};
    use crate::util::b64url;

    fn keys() -> SigningKeys {
        SigningKeys::from_jwk_set(&jwk_set()).unwrap()
    }

    fn tokens() -> (String, String) {
        let keys = keys();
        let c = client(true, &[]);
        let s = subject();
        let scope = vec!["openid".to_owned(), "email".to_owned()];
        let out = issue(
            &keys,
            &Issue {
                issuer: "https://auth.test/acme",
                tenant_id: Uuid::nil(),
                client: &c,
                scope: &scope,
                subject: &s,
                auth_time: Timestamp::now(),
                nonce: None,
                sid: None,
                acr: None,
                issued_at: Timestamp::now(),
            },
        );
        (out.access_token, out.id_token)
    }

    /// C28, Q12.
    #[test]
    fn id_token_is_not_a_bearer_token() {
        let (access, id) = tokens();
        let now = Timestamp::now();
        assert!(verify_bearer(&keys(), "https://auth.test/acme", &access, now).is_ok());
        assert_eq!(
            verify_bearer(&keys(), "https://auth.test/acme", &id, now).unwrap_err(),
            Refused::InvalidToken
        );
        assert_eq!(
            verify_bearer(&keys(), "https://auth.test/beta", &access, now).unwrap_err(),
            Refused::InvalidToken,
            "another tenant's issuer"
        );
    }

    #[test]
    fn alg_none_hs256_unknown_kid_crit_and_expired_are_401() {
        let (access, _) = tokens();
        let payload = access.split('.').nth(1).unwrap();
        let forged = |header: Value| format!("{}.{payload}.", b64url(header.to_string().as_bytes()));
        let now = Timestamp::now();
        for header in [
            json!({"alg": "none", "typ": "at+jwt", "kid": "test-a"}),
            json!({"alg": "HS256", "typ": "at+jwt", "kid": "test-a"}),
            json!({"alg": "RS256", "typ": "at+jwt", "kid": "unknown"}),
            json!({"alg": "RS256", "typ": "at+jwt", "kid": "test-a", "crit": ["x"]}),
        ] {
            assert_eq!(
                verify_bearer(&keys(), "https://auth.test/acme", &forged(header), now).unwrap_err(),
                Refused::InvalidToken
            );
        }
        let later = now + Duration::from_secs(100_000);
        assert_eq!(
            verify_bearer(&keys(), "https://auth.test/acme", &access, later).unwrap_err(),
            Refused::InvalidToken
        );
    }

    /// Finding 25: a token in the query is ignored; a form body counts.
    #[test]
    fn token_sources() {
        let mut headers = HeaderMap::new();
        assert_eq!(bearer_of(&headers, "access_token=x"), None, "no form content type");
        headers.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded".parse().unwrap(),
        );
        assert_eq!(bearer_of(&headers, "access_token=x").as_deref(), Some("x"));
        headers.insert(header::AUTHORIZATION, "Bearer y".parse().unwrap());
        assert_eq!(bearer_of(&headers, "").as_deref(), Some("y"));
    }
}
