//! Userinfo (spec p1/09a → Userinfo): bearer verification (finding 1), the grant check in
//! Postgres (spec 09b X5), the lookup by email (C14), the `statusChangedAt` rule, and the
//! scope's claims (claim decisions, Craig 2026-11-01).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::core_client::{CoreError, LoginMatch};
use crate::keys::{SigningKeys, Typ};
use crate::store::sql;
use crate::web::{AppState, Identity, TenantCtx, json_no_store, pairs, resolve, single};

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
/// signature, `iss` = `issuer`, `exp` after `now`, and `auth_method` `internal`. The one bearer
/// check of every kn-identity route that takes a bearer token: a `service` or `delegated` token
/// (kn-dev spec p4/02 C21, p5/01 C12) never authenticates here, whatever it holds
/// (`routes::tests::no_bearer_route_admits_delegated`).
pub fn verify_bearer(keys: &SigningKeys, issuer: &str, token: &str, now: Timestamp) -> Result<Bearer, Refused> {
    verify_bearer_of(keys, issuer, token, now, false)
}

/// [`verify_bearer`], and with `admit_app` also a connected app's user token (`auth_method`
/// `app`, kn-dev spec p5/08 C17): only userinfo admits one; the password change and the claim
/// links never do.
pub fn verify_bearer_of(
    keys: &SigningKeys,
    issuer: &str,
    token: &str,
    now: Timestamp,
    admit_app: bool,
) -> Result<Bearer, Refused> {
    let claims = keys
        .verify(Typ::AccessToken, token)
        .map_err(|_| Refused::InvalidToken)?;
    let str_of = |name: &str| claims.get(name).and_then(Value::as_str);
    if str_of("iss") != Some(issuer) {
        return Err(Refused::InvalidToken);
    }
    let user_token = match str_of("auth_method") {
        Some(crate::oidc::claims::AUTH_METHOD_INTERNAL) => true,
        Some(crate::oidc::claims::AUTH_METHOD_APP) => admit_app,
        _ => false,
    };
    if !user_token || claims.get("act").is_some() {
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
    // Kn-dev spec p9/02 R25: a user token without its binding is refused; nothing of the tree
    // is read here.
    uuid("org_node")?;
    uuid("org_assignment")?;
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
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/userinfo"))
            .await
            .ok()?;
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
    Ok(answer(&bearer.scope, &user))
}

/// The userinfo answer for `scope` (claim decisions, Craig 2026-11-01): `sub`; for `email`,
/// `email` and `email_verified` (the user's `emailVerifiedAt` is set, kn-dev spec p5/03 C9); for `profile`, the
/// claims Kelta holds: `name`, `given_name` and `family_name` when set, `preferred_username` and
/// `updated_at` (epoch seconds). No other claim, whatever the request asked.
pub fn answer(scope: &[String], user: &LoginMatch) -> Value {
    let has = |name: &str| scope.iter().any(|s| s == name);
    let mut answer = Map::new();
    answer.insert("sub".into(), json!(user.user_id));
    if has("email") {
        answer.insert("email".into(), json!(user.email));
        answer.insert("email_verified".into(), json!(user.email_verified));
    }
    if has("profile") {
        answer.insert("name".into(), json!(user.display_name));
        let held = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        if let Some(given) = held(&user.first_name) {
            answer.insert("given_name".into(), json!(given));
        }
        if let Some(family) = held(&user.last_name) {
            answer.insert("family_name".into(), json!(family));
        }
        answer.insert("preferred_username".into(), json!(user.email));
        if let Some(updated) = user.updated_at {
            answer.insert("updated_at".into(), json!(updated.as_second()));
        }
    }
    Value::Object(answer)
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
        Some(token) => match verify_bearer_of(&state.keys, &ctx.issuer, &token, state.clock.now(), true) {
            Err(_) => refused(Some("invalid_token")),
            Ok(bearer) => match check(&state, &ctx, &bearer).await {
                Ok(answer) => json_no_store(StatusCode::OK, &answer),
                Err(Refused::InvalidToken) => refused(Some("invalid_token")),
                Err(Refused::Unavailable) => crate::web::temporarily_unavailable(),
            },
        },
    };
    crate::web::portal_cors(&state, ctx.id(), &headers, false, &mut response);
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
                amr: &[],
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

    fn user(first: Option<&str>, last: Option<&str>, updated: Option<Timestamp>) -> LoginMatch {
        LoginMatch {
            user_id: Uuid::from_u128(7),
            email: "ada@example.test".into(),
            profile_id: None,
            profile_name: None,
            user_type: "INTERNAL".into(),
            display_name: "Ada Lovelace".into(),
            first_name: first.map(str::to_owned),
            last_name: last.map(str::to_owned),
            updated_at: updated,
            status_changed_at: Timestamp::UNIX_EPOCH,
            email_verified: false,
            assignments: Vec::new(),
        }
    }

    fn scope(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    fn keys_of(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        keys
    }

    /// Claim decisions 1 and 4: `email` gives `email_verified` (`false`); `profile` gives the
    /// claims Kelta holds, and no other standard `profile` claim.
    #[test]
    fn answer_has_the_scopes_claims_kelta_holds() {
        let updated: Timestamp = "2026-11-01T09:30:00.5Z".parse().unwrap();
        let ada = user(Some("Ada"), Some("Lovelace"), Some(updated));
        let all = answer(&scope(&["openid", "profile", "email"]), &ada);
        assert_eq!(
            all,
            json!({
                "sub": Uuid::from_u128(7),
                "email": "ada@example.test",
                "email_verified": false,
                "name": "Ada Lovelace",
                "given_name": "Ada",
                "family_name": "Lovelace",
                "preferred_username": "ada@example.test",
                "updated_at": updated.as_second(),
            })
        );
        assert_eq!(
            keys_of(&answer(&scope(&["openid", "email"]), &ada)),
            ["email", "email_verified", "sub"]
        );
        assert_eq!(
            keys_of(&answer(&scope(&["openid", "profile"]), &ada)),
            [
                "family_name",
                "given_name",
                "name",
                "preferred_username",
                "sub",
                "updated_at"
            ]
        );
        assert_eq!(keys_of(&answer(&scope(&["openid"]), &ada)), ["sub"]);
    }

    /// `given_name` and `family_name` only when held; `updated_at` only when core sends it.
    #[test]
    fn names_not_held_are_absent() {
        for (first, last) in [(None, None), (Some(""), Some("  "))] {
            let plain = answer(&scope(&["openid", "profile"]), &user(first, last, None));
            assert_eq!(
                keys_of(&plain),
                ["name", "preferred_username", "sub"],
                "{first:?} {last:?}"
            );
        }
        let family_only = answer(&scope(&["openid", "profile"]), &user(None, Some("Lovelace"), None));
        assert_eq!(family_only["family_name"], "Lovelace");
        assert!(family_only.get("given_name").is_none());
    }

    /// The lookup answer's new fields are optional: an older core's answer still reads.
    #[test]
    fn lookup_answer_without_the_name_fields_reads() {
        let old: LoginMatch = serde_json::from_value(json!({
            "userId": Uuid::from_u128(7),
            "email": "ada@example.test",
            "profileId": null,
            "profileName": null,
            "userType": "INTERNAL",
            "displayName": "Ada Lovelace",
            "statusChangedAt": "2026-11-01T09:30:00.123456Z",
        }))
        .unwrap();
        assert_eq!((old.first_name, old.last_name, old.updated_at), (None, None, None));
        let new: LoginMatch = serde_json::from_value(json!({
            "userId": Uuid::from_u128(7),
            "email": "ada@example.test",
            "profileId": null,
            "profileName": null,
            "userType": "INTERNAL",
            "displayName": "Ada Lovelace",
            "firstName": "Ada",
            "lastName": null,
            "updatedAt": "2026-11-01T09:30:00.123456Z",
            "statusChangedAt": "2026-11-01T09:30:00.123456Z",
        }))
        .unwrap();
        assert_eq!(new.first_name.as_deref(), Some("Ada"));
        assert_eq!(new.last_name, None);
        assert!(new.updated_at.is_some());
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
