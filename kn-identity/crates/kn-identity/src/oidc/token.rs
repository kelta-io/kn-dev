//! The token endpoint (spec p1/09a → Token endpoint): the `authorization_code` grant with client
//! authentication, PKCE and redemption under the user lock (spec 09b → Code redemption).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use kn_config::Secret;
use serde_json::json;
use uuid::Uuid;

use super::authorize::{UserCheck, user_check};
use super::claims::{Issue, issue};
use super::{CODE_MAX_BYTES, Code, CodeState, code_key};
use crate::clients::{AuthMethod, Client, ClientType};
use crate::core_client::CoreError;
use crate::session::Session;
use crate::store::kv::{Bucket, KvError, Read};
use crate::store::sql::{self, GrantInsertError, NewGrant};
use crate::util::{b64url, ct_eq, hmac_sha256, sha256};
use crate::web::{
    AppState, Identity, TenantCtx, cors, json_no_store, oauth_error, pairs, resolve, single, temporarily_unavailable,
};

/// A token-endpoint failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// `400` with an RFC 6749 error.
    BadRequest(&'static str, &'static str),
    /// `401` `invalid_client` with `WWW-Authenticate: Basic`.
    InvalidClient,
    /// `503` `temporarily_unavailable`.
    Unavailable,
}

impl TokenError {
    fn into_response(self) -> Response {
        match self {
            Self::BadRequest(error, description) => oauth_error(StatusCode::BAD_REQUEST, error, description),
            Self::InvalidClient => {
                let mut response = oauth_error(
                    StatusCode::UNAUTHORIZED,
                    "invalid_client",
                    "Client authentication failed.",
                );
                response
                    .headers_mut()
                    .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic"));
                response
            }
            Self::Unavailable => temporarily_unavailable(),
        }
    }
}

const INVALID_GRANT: TokenError = TokenError::BadRequest("invalid_grant", "The code is not valid.");

/// How the client authenticated.
#[derive(Debug, PartialEq, Eq)]
pub struct ClientAuth {
    /// The client id.
    pub client_id: String,
    /// The method and the presented secret.
    pub method: Option<(AuthMethod, String)>,
}

fn form_decode(text: &str) -> Option<String> {
    let pairs: Vec<(String, String)> = form_urlencoded::parse(format!("x={text}").as_bytes())
        .into_owned()
        .collect();
    pairs.into_iter().next().map(|(_, v)| v)
}

/// Reads the client's credentials: `client_secret_basic` (form-decoded id and secret),
/// `client_secret_post`, or `none`; two methods at once → `invalid_request`; a body `client_id`
/// other than the authenticated one → `invalid_client`.
pub fn client_auth(headers: &HeaderMap, form: &[(String, String)]) -> Result<ClientAuth, TokenError> {
    let invalid = TokenError::BadRequest("invalid_request", "The request is not valid.");
    let body_id = single(form, "client_id")
        .map_err(|_| invalid.clone())?
        .filter(|v| !v.is_empty());
    let body_secret = single(form, "client_secret").map_err(|_| invalid.clone())?;
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "));
    match (basic, body_secret) {
        (Some(_), Some(_)) => Err(invalid),
        (Some(encoded), None) => {
            let decoded = STANDARD.decode(encoded.trim()).map_err(|_| TokenError::InvalidClient)?;
            let text = String::from_utf8(decoded).map_err(|_| TokenError::InvalidClient)?;
            let (id, secret) = text.split_once(':').ok_or(TokenError::InvalidClient)?;
            let (id, secret) = (
                form_decode(id).ok_or(TokenError::InvalidClient)?,
                form_decode(secret).ok_or(TokenError::InvalidClient)?,
            );
            if body_id.is_some_and(|b| b != id) {
                return Err(TokenError::InvalidClient);
            }
            Ok(ClientAuth {
                client_id: id,
                method: Some((AuthMethod::ClientSecretBasic, secret)),
            })
        }
        (None, Some(secret)) => Ok(ClientAuth {
            client_id: body_id.ok_or(TokenError::InvalidClient)?.to_owned(),
            method: Some((AuthMethod::ClientSecretPost, secret.to_owned())),
        }),
        (None, None) => Ok(ClientAuth {
            client_id: body_id.ok_or(TokenError::InvalidClient)?.to_owned(),
            method: None,
        }),
    }
}

/// The stored hash of a client secret: HMAC-SHA-256 under `KN_IDENTITY_HASH_KEY`.
pub fn secret_hash(key: &Secret<Vec<u8>>, secret: &str) -> Secret<[u8; 32]> {
    Secret::new(hmac_sha256(key.expose(), secret.as_bytes()))
}

/// Checks the method against the client (finding 20) and the secret against `stored` in
/// constant time (finding 6).
pub fn authenticate(
    client: &Client,
    auth: &ClientAuth,
    key: &Secret<Vec<u8>>,
    stored: Option<&Secret<[u8; 32]>>,
) -> Result<(), TokenError> {
    match (&client.client_type, &auth.method) {
        (ClientType::Public, None) => Ok(()),
        (ClientType::Public, Some(_)) | (ClientType::Confidential, None) => Err(TokenError::InvalidClient),
        (ClientType::Confidential, Some((method, secret))) => {
            if !client.allows(*method) {
                return Err(TokenError::InvalidClient);
            }
            let presented = secret_hash(key, secret);
            match stored {
                Some(stored) if ct_eq(presented.expose(), stored.expose()) => Ok(()),
                _ => Err(TokenError::InvalidClient),
            }
        }
    }
}

fn is_verifier(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// The code checks that need no store: client, tenant, redirect URI and PKCE (RFC 9700 §2.1.1).
pub fn check_code(
    code: &Code,
    tenant: Uuid,
    client_id: &str,
    redirect_uri: Option<&str>,
    verifier: Option<&str>,
) -> Result<(), TokenError> {
    if verifier.is_some_and(|v| !is_verifier(v)) {
        return Err(TokenError::BadRequest("invalid_request", "code_verifier is not valid."));
    }
    if code.tenant_id != tenant
        || code.grant.client_id != client_id
        || redirect_uri != Some(code.grant.redirect_uri.as_str())
    {
        return Err(INVALID_GRANT);
    }
    match (&code.grant.code_challenge, verifier) {
        (Some(challenge), Some(verifier)) => {
            if b64url(&sha256(verifier.as_bytes())) == *challenge {
                Ok(())
            } else {
                Err(INVALID_GRANT)
            }
        }
        (None, None) => Ok(()),
        _ => Err(INVALID_GRANT),
    }
}

/// `POST I/oauth2/token`.
pub async fn token(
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
    let mut response = match grant(&state, &ctx, &headers, &body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    cors(&headers, &state.settings.platform().cors_origins(), true, &mut response);
    response
}

async fn grant(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, body: &str) -> Result<Response, TokenError> {
    let form = pairs(body);
    let field = |name: &str| {
        single(&form, name).map_err(|_| TokenError::BadRequest("invalid_request", "A parameter is repeated."))
    };
    match field("grant_type")? {
        Some("authorization_code") => {}
        None => return Err(TokenError::BadRequest("invalid_request", "grant_type is required.")),
        Some(_) => {
            return Err(TokenError::BadRequest(
                "unsupported_grant_type",
                "Only authorization_code is supported.",
            ));
        }
    }
    let auth = client_auth(headers, &form)?;
    let values = state.settings.platform();
    let client = values.client(&auth.client_id).ok_or(TokenError::InvalidClient)?;
    let stored = if client.client_type == ClientType::Confidential {
        let mut tx = state
            .db
            .begin_platform("identity client secret")
            .await
            .map_err(|_| TokenError::Unavailable)?;
        let stored = sql::client_secret_hash(&mut tx, &client.client_id)
            .await
            .map_err(|_| TokenError::Unavailable)?;
        tx.commit().await.map_err(|_| TokenError::Unavailable)?;
        stored
    } else {
        None
    };
    authenticate(&client, &auth, &state.hash_key, stored.as_ref())?;

    let Some(code_value) = field("code")?.filter(|c| !c.is_empty()) else {
        return Err(TokenError::BadRequest("invalid_request", "code is required."));
    };
    let key = code_key(code_value);
    let now = state.clock.now();
    let read: Read<Code> = match state.kv.read::<Code>(Bucket::Codes, &key, now).await {
        Ok(Some(read)) => read,
        Ok(None) => return Err(INVALID_GRANT),
        Err(_) => return Err(TokenError::Unavailable),
    };
    let code_hash = Secret::new(sha256(code_value.as_bytes()));
    if read.value.state == CodeState::Redeemed {
        if read.value.tenant_id == ctx.id() {
            revoke_reused(state, ctx, read.value.subject.user_id, &code_hash).await?;
        }
        return Err(INVALID_GRANT);
    }
    check_code(
        &read.value,
        ctx.id(),
        &client.client_id,
        field("redirect_uri")?,
        field("code_verifier")?,
    )?;
    redeem(state, ctx, &client, read, &key, &code_hash).await
}

/// C13: a second use revokes the grant of the code, under the user lock.
async fn revoke_reused(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    code_hash: &Secret<[u8; 32]>,
) -> Result<(), TokenError> {
    let scope = ctx.scope().ok_or(TokenError::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let lock = sql::lock_user(&mut tx, user)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let revoked = sql::revoke_grant_by_code(&mut tx, &lock, code_hash)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    tx.commit().await.map_err(|_| TokenError::Unavailable)?;
    if revoked {
        tracing::info!(target: "security", action = "grant.revoked", reason = "code-reuse", tenant_id = %ctx.id(), user_id = %user, "a reused code revoked its grant");
    }
    Ok(())
}

async fn redeem(
    state: &Identity,
    ctx: &TenantCtx,
    client: &Client,
    read: Read<Code>,
    key: &str,
    code_hash: &Secret<[u8; 32]>,
) -> Result<Response, TokenError> {
    let code = read.value;
    let user = code.subject.user_id;
    let scope = ctx.scope().ok_or(TokenError::Unavailable)?;
    let now = state.clock.now();
    let mut tx = state
        .db
        .begin_tenant(&scope)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    // 1. The user lock.
    let lock = sql::lock_user(&mut tx, user)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    // 2. The session the code came from.
    let session = match state.kv.read::<Session>(Bucket::Sessions, &code.session_key, now).await {
        Ok(Some(s)) if s.value.public_sid == code.public_sid => s.value,
        Ok(_) => return Err(INVALID_GRANT),
        Err(_) => return Err(TokenError::Unavailable),
    };
    // 3. The user check.
    match user_check(state, ctx, user, &session).await {
        Ok(UserCheck::Ok(_)) => {}
        Ok(UserCheck::Ended) => {
            drop(tx);
            let _ = state.kv.remove(Bucket::Sessions, &code.session_key).await;
            return Err(INVALID_GRANT);
        }
        Err(CoreError::NotFound | CoreError::Unavailable(_)) => return Err(TokenError::Unavailable),
    }
    // 4. The grant and its generation-0 token, `iat` on the transaction's clock.
    let issued_at = sql::now(&mut tx).await.map_err(|_| TokenError::Unavailable)?;
    let tokens = issue(
        &state.keys,
        &Issue {
            issuer: &ctx.issuer,
            tenant_id: ctx.id(),
            client,
            scope: &code.grant.scope,
            subject: &code.subject,
            auth_time: code.auth_time,
            nonce: code.grant.nonce.as_deref(),
            sid: Some(code.public_sid),
            acr: code.acr.as_deref(),
            issued_at,
        },
    );
    let grant_id = Uuid::now_v7();
    let inserted = sql::insert_grant(
        &mut tx,
        &lock,
        &NewGrant {
            id: grant_id,
            client_id: &client.client_id,
            session_sid: Some(code.public_sid),
            code_hash: Some(code_hash),
            scope: &code.grant.scope,
            auth_time: code.auth_time,
            acr: code.acr.as_deref(),
            access_jti: tokens.access_jti,
            access_expires_at: tokens.access_expires_at,
        },
    )
    .await;
    match inserted {
        Ok(()) => {}
        Err(GrantInsertError::CodeReused) => {
            drop(tx);
            revoke_reused(state, ctx, user, code_hash).await?;
            return Err(INVALID_GRANT);
        }
        Err(GrantInsertError::Db(_)) => return Err(TokenError::Unavailable),
    }
    // 5. The code becomes redeemed (compare-and-swap at the revision read).
    let redeemed = Code {
        state: CodeState::Redeemed,
        grant_id: Some(grant_id),
        expires_at: now + std::time::Duration::from_secs(client.longest_token_ttl()),
        ..code
    };
    let ttl = std::time::Duration::from_secs(client.longest_token_ttl());
    match state
        .kv
        .update(Bucket::Codes, key, &redeemed, read.revision, ttl, CODE_MAX_BYTES)
        .await
    {
        Ok(_) => {}
        Err(KvError::Conflict) => {
            drop(tx);
            revoke_reused(state, ctx, user, code_hash).await?;
            return Err(INVALID_GRANT);
        }
        Err(_) => return Err(TokenError::Unavailable),
    }
    // 6. Commit.
    tx.commit().await.map_err(|_| TokenError::Unavailable)?;
    Ok(json_no_store(
        StatusCode::OK,
        &json!({
            "access_token": tokens.access_token,
            "token_type": "Bearer",
            "expires_in": tokens.expires_in,
            "id_token": tokens.id_token,
            "scope": redeemed.grant.scope.join(" "),
        }),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use jiff::Timestamp;

    use super::super::Grant;
    use super::super::claims::tests::subject;
    use super::*;

    fn code(challenge: Option<&str>) -> Code {
        Code {
            tenant_id: Uuid::from_u128(1),
            grant: Grant {
                client_id: "spa".into(),
                redirect_uri: "https://app.test/acme/auth/callback".into(),
                scope: vec!["openid".into()],
                state: None,
                nonce: None,
                code_challenge: challenge.map(str::to_owned),
                acr_requested: false,
            },
            subject: subject(),
            auth_time: Timestamp::now(),
            public_sid: Uuid::now_v7(),
            acr: None,
            session_key: "u.x".into(),
            state: CodeState::Issued,
            grant_id: None,
            expires_at: Timestamp::now(),
        }
    }

    const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    const REDIRECT: &str = "https://app.test/acme/auth/callback";

    #[test]
    fn rfc_7636_vector() {
        assert_eq!(b64url(&sha256(VERIFIER.as_bytes())), CHALLENGE);
        assert!(
            check_code(
                &code(Some(CHALLENGE)),
                Uuid::from_u128(1),
                "spa",
                Some(REDIRECT),
                Some(VERIFIER)
            )
            .is_ok()
        );
    }

    #[test]
    fn verifier_without_challenge_is_invalid_grant() {
        assert_eq!(
            check_code(&code(None), Uuid::from_u128(1), "spa", Some(REDIRECT), Some(VERIFIER)),
            Err(INVALID_GRANT)
        );
    }

    #[test]
    fn challenge_without_verifier_is_invalid_grant() {
        assert_eq!(
            check_code(&code(Some(CHALLENGE)), Uuid::from_u128(1), "spa", Some(REDIRECT), None),
            Err(INVALID_GRANT)
        );
    }

    #[test]
    fn verifier_format() {
        for bad in ["short", &"a".repeat(129), &format!("{}!", "a".repeat(42))] {
            assert_eq!(
                check_code(
                    &code(Some(CHALLENGE)),
                    Uuid::from_u128(1),
                    "spa",
                    Some(REDIRECT),
                    Some(bad)
                ),
                Err(TokenError::BadRequest("invalid_request", "code_verifier is not valid."))
            );
        }
    }

    #[test]
    fn redirect_uri_is_compared_exactly() {
        for other in [
            None,
            Some("https://app.test/acme/auth/callback/"),
            Some("https://APP.test/acme/auth/callback"),
        ] {
            assert_eq!(
                check_code(&code(Some(CHALLENGE)), Uuid::from_u128(1), "spa", other, Some(VERIFIER)),
                Err(INVALID_GRANT)
            );
        }
        assert_eq!(
            check_code(
                &code(Some(CHALLENGE)),
                Uuid::from_u128(2),
                "spa",
                Some(REDIRECT),
                Some(VERIFIER)
            ),
            Err(INVALID_GRANT),
            "another tenant's code"
        );
        assert_eq!(
            check_code(
                &code(Some(CHALLENGE)),
                Uuid::from_u128(1),
                "cli",
                Some(REDIRECT),
                Some(VERIFIER)
            ),
            Err(INVALID_GRANT),
            "another client's code"
        );
    }

    fn confidential() -> Client {
        serde_json::from_value(json!({
            "clientId": "conf", "name": "C", "type": "confidential",
            "tokenEndpointAuthMethods": ["client_secret_basic", "client_secret_post"],
            "redirectRule": "exact", "redirectUris": ["https://rp.test/cb"],
            "scopes": ["openid"], "accessTokenTtlSeconds": 300, "idTokenTtlSeconds": 300
        }))
        .unwrap()
    }

    fn headers_basic(id: &str, secret: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let value = format!("Basic {}", STANDARD.encode(format!("{id}:{secret}")));
        headers.insert(header::AUTHORIZATION, value.parse().unwrap());
        headers
    }

    fn form(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn client_secret_basic_and_post() {
        let key = Secret::new(vec![7_u8; 32]);
        let stored = secret_hash(&key, "s3cret");
        let basic = client_auth(&headers_basic("conf", "s3cret"), &[]).unwrap();
        assert!(authenticate(&confidential(), &basic, &key, Some(&stored)).is_ok());
        let post = client_auth(
            &HeaderMap::new(),
            &form(&[("client_id", "conf"), ("client_secret", "s3cret")]),
        )
        .unwrap();
        assert!(authenticate(&confidential(), &post, &key, Some(&stored)).is_ok());
        // Form-decoded: `%3A` in a Basic id is a colon.
        let encoded = client_auth(&headers_basic("co%6Ef", "s3cret"), &[]).unwrap();
        assert_eq!(encoded.client_id, "conf");
    }

    #[test]
    fn two_auth_methods_is_invalid_request() {
        let result = client_auth(&headers_basic("conf", "a"), &form(&[("client_secret", "a")]));
        assert!(matches!(result, Err(TokenError::BadRequest("invalid_request", _))));
    }

    #[test]
    fn bad_secret_is_401_with_www_authenticate() {
        let key = Secret::new(vec![7_u8; 32]);
        let stored = secret_hash(&key, "right");
        let auth = client_auth(&headers_basic("conf", "wrong"), &[]).unwrap();
        let error = authenticate(&confidential(), &auth, &key, Some(&stored)).unwrap_err();
        assert_eq!(error, TokenError::InvalidClient);
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Basic");
    }

    #[test]
    fn unlisted_method_public_secret_or_other_client_id_is_invalid_client() {
        let key = Secret::new(vec![7_u8; 32]);
        let stored = secret_hash(&key, "s");
        let mut basic_only = confidential();
        basic_only.token_endpoint_auth_methods = vec![AuthMethod::ClientSecretBasic];
        let post = client_auth(
            &HeaderMap::new(),
            &form(&[("client_id", "conf"), ("client_secret", "s")]),
        )
        .unwrap();
        assert_eq!(
            authenticate(&basic_only, &post, &key, Some(&stored)),
            Err(TokenError::InvalidClient)
        );
        let public = super::super::claims::tests::client(true, &[]);
        assert_eq!(
            authenticate(&public, &post, &key, Some(&stored)),
            Err(TokenError::InvalidClient)
        );
        assert_eq!(
            client_auth(&headers_basic("conf", "s"), &form(&[("client_id", "other")])),
            Err(TokenError::InvalidClient)
        );
    }

    /// Finding 6: an HMAC under the hash key, compared in constant time.
    #[test]
    fn client_secret_check_is_a_constant_time_hmac() {
        let key = Secret::new(vec![1_u8; 32]);
        let other_key = Secret::new(vec![2_u8; 32]);
        assert_eq!(secret_hash(&key, "s").expose(), &hmac_sha256(&[1_u8; 32], b"s"));
        assert_ne!(secret_hash(&key, "s").expose(), secret_hash(&other_key, "s").expose());
        assert!(ct_eq(b"abc", b"abc") && !ct_eq(b"abc", b"abd"));
    }

    /// R7 (finding 25): a code is refused 301 s after it was issued (test clock); at 299 s it is
    /// still accepted (the redemption then needs the database, which this test has not).
    #[tokio::test]
    async fn code_at_301_s_is_refused() {
        use std::time::Duration;

        use crate::oidc::{CODE_MAX_BYTES, CODE_TTL, code_key};
        use crate::store::kv::Bucket;
        use crate::testing::{Served, harness, lazy_db};

        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let mut issued = code(Some(CHALLENGE));
        issued.tenant_id = tenant;
        issued.grant.client_id = "kelta-platform".into();
        issued.grant.redirect_uri = "http://localhost:5173/acme/auth/callback".into();
        issued.expires_at = h.state.clock.now() + CODE_TTL;
        h.state
            .kv
            .create(Bucket::Codes, &code_key("the-code"), &issued, CODE_TTL, CODE_MAX_BYTES)
            .await
            .unwrap();
        let served = Served::start(h.state.clone()).await;
        let body = "grant_type=authorization_code&code=the-code&client_id=kelta-platform\
            &redirect_uri=http%3A%2F%2Flocalhost%3A5173%2Facme%2Fauth%2Fcallback\
            &code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let form = || Some(("application/x-www-form-urlencoded", body.to_owned()));
        h.clock.advance(Duration::from_secs(299));
        let (status, _, answer) = h.call(&served, tenant, "POST", "/acme/oauth2/token", form()).await;
        assert_eq!(status, 503, "{answer}");
        assert!(!answer.contains("invalid_grant"), "{answer}");
        h.clock.advance(Duration::from_secs(2));
        let (status, _, answer) = h.call(&served, tenant, "POST", "/acme/oauth2/token", form()).await;
        assert_eq!(status, 400);
        assert!(answer.contains("invalid_grant"), "{answer}");
        served.stop().await;
    }
}
