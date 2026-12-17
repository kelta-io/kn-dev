//! The token endpoint (spec p1/09a → Token endpoint): the `authorization_code` grant with client
//! authentication, PKCE and redemption under the user lock (spec 09b → Code redemption).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use kn_config::Secret;
use uuid::Uuid;

use super::authorize::{UserCheck, user_check};
use super::claims::{Issue, issue};
use super::{CODE_MAX_BYTES, Code, CodeState, code_key};
use crate::clients::{AuthMethod, Client, ClientType};
use crate::core_client::CoreError;
use crate::oidc::refresh;
use crate::session;
use crate::store::kv::{Bucket, KvError, Read};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, GrantInsertError, NewGrant, NewRefresh};
use crate::util::{b64url, ct_eq, hmac_sha256, sha256};
use crate::web::{
    AppState, Identity, TenantCtx, json_no_store, oauth_error, pairs, resolve, single, take_secret,
    temporarily_unavailable,
};

/// A token-endpoint failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// `400` with an RFC 6749 error.
    BadRequest(&'static str, &'static str),
    /// `400` with the RFC 6749 error code alone (kn-dev spec p5/08 C11: no detail beyond the code).
    Code(&'static str),
    /// `401` `invalid_client` with `WWW-Authenticate: Basic`.
    InvalidClient,
    /// `503` `temporarily_unavailable`.
    Unavailable,
}

impl TokenError {
    /// The answer.
    pub fn into_response(self) -> Response {
        match self {
            Self::BadRequest(error, description) => oauth_error(StatusCode::BAD_REQUEST, error, description),
            Self::Code(error) => json_no_store(StatusCode::BAD_REQUEST, &serde_json::json!({ "error": error })),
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

    /// The `outcome` label of `identity_refresh_total` for this failure.
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::BadRequest(error, _) | Self::Code(error) => error,
            Self::InvalidClient => "invalid_client",
            Self::Unavailable => "unavailable",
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
    let mut response = match grant(&state, &ctx, &headers, body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    crate::web::portal_cors(&state, ctx.id(), &headers, true, &mut response);
    response
}

/// Client authentication at the token and revocation endpoints: the named client and whether
/// it authenticated with a secret (a confidential client). A platform client is found first; a
/// `kca_` client is one of `ctx`'s connected apps (kn-dev spec p5/08 C9), its secret checked
/// against the app's live secrets in a `TenantTx` ([`crate::connected_apps::secret::check`]). An
/// unknown, inactive or public app's secret read and HMAC run all the same (C11 (1)).
///
/// # Errors
///
/// `401` `invalid_client` for a missing or unknown client or a wrong secret, `400` for a
/// repeated `client_id`, `503` when the stored secret cannot be read.
pub async fn authenticated_client(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    form: &[(String, String)],
) -> Result<(Client, bool), TokenError> {
    let auth = client_auth(headers, form)?;
    let values = state.settings.platform();
    if let Some(client) = values.client(&auth.client_id) {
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
        let with_secret = auth.method.is_some();
        return Ok((client, with_secret));
    }
    if crate::clients::url::is_url_client(&auth.client_id) {
        return url_client(state, ctx, &auth, true).await.map(|client| (client, false));
    }
    if !crate::connected_apps::is_app_client(&auth.client_id) {
        return Err(TokenError::InvalidClient);
    }
    let client = state.connected_apps.client(ctx.id(), &auth.client_id);
    match (client, &auth.method) {
        (Some(client), None) if client.client_type == ClientType::Public => Ok((client, false)),
        (client, Some((method, secret))) => {
            let known = client
                .as_ref()
                .is_some_and(|c| c.client_type == ClientType::Confidential && c.allows(*method));
            let scope = ctx.scope().ok_or(TokenError::Unavailable)?;
            let mut tx = state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/token"))
                .await
                .map_err(|_| TokenError::Unavailable)?;
            let presented = Secret::new(secret.clone());
            let checked = crate::connected_apps::secret::check(state, &mut tx, &auth.client_id, &presented, known)
                .await
                .map_err(|_| TokenError::Unavailable)?;
            drop(presented);
            match (checked, client) {
                (crate::connected_apps::secret::Checked::Matched(_), Some(client)) => {
                    tx.commit().await.map_err(|_| TokenError::Unavailable)?;
                    Ok((client, true))
                }
                (crate::connected_apps::secret::Checked::Busy, _) => Err(TokenError::Unavailable),
                _ => Err(TokenError::InvalidClient),
            }
        }
        _ => Err(TokenError::InvalidClient),
    }
}

/// Kn-dev spec p8/07 C7, C13: a URL client at the token and revocation endpoints: a public client
/// (no secret), on when the tenant's setting is and its host passes both lists; never fetched.
/// Its name is its host here: nothing at these endpoints shows it. `strict` false (a refresh)
/// checks the shape only.
async fn url_client(state: &Identity, ctx: &TenantCtx, auth: &ClientAuth, strict: bool) -> Result<Client, TokenError> {
    if auth.method.is_some() {
        return Err(TokenError::InvalidClient);
    }
    if !strict {
        let host = crate::clients::url::shape(&auth.client_id).ok_or(TokenError::InvalidClient)?;
        let tenant = ctx.tenant_id().ok_or(TokenError::Unavailable)?;
        let ttl = state
            .settings
            .tenant(tenant)
            .await
            .map_err(|_| TokenError::Unavailable)?
            .resource_token_ttl();
        let document = crate::clients::url::Document {
            client_id: auth.client_id.clone(),
            client_name: host.clone(),
            redirect_uris: Vec::new(),
            client_uri: None,
        };
        return Ok(crate::clients::url::client_of(&document, &host, ttl));
    }
    let tenant = ctx.tenant_id().ok_or(TokenError::Unavailable)?;
    let values = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let host = crate::clients::url::admit(
        &auth.client_id,
        values.url_clients_enabled(),
        &state.settings.platform().url_client_hosts(),
        &values.url_client_hosts(),
    )
    .map_err(|_| TokenError::InvalidClient)?;
    let document = crate::clients::url::Document {
        client_id: auth.client_id.clone(),
        client_name: host.clone(),
        redirect_uris: Vec::new(),
        client_uri: None,
    };
    Ok(crate::clients::url::client_of(
        &document,
        &host,
        values.resource_token_ttl(),
    ))
}

/// Client authentication, then a cookie client's Origin: a cookie client's request carries a
/// listed Origin, or nothing is read, redeemed or spent (spec 09b → Refresh cookie).
async fn checked_client(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    form: &[(String, String)],
) -> Result<Client, TokenError> {
    let (client, _) = authenticated_client(state, ctx, headers, form).await?;
    if client.refresh_token_cookie && !refresh::origin_allowed(state, ctx, headers) {
        return Err(TokenError::BadRequest(
            "invalid_request",
            "The request's Origin is not allowed for this client.",
        ));
    }
    Ok(client)
}

async fn grant(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, body: String) -> Result<Response, TokenError> {
    let mut form = pairs(&body);
    drop(body);
    // `refresh_token` leaves the parsed form as a `Secret` (spec 09b, review finding 6); a repeat
    // is refused after client authentication, like every other parameter.
    let refresh_token = take_secret(&mut form, "refresh_token");
    let field = |name: &str| {
        single(&form, name).map_err(|_| TokenError::BadRequest("invalid_request", "A parameter is repeated."))
    };
    let refresh = match field("grant_type")? {
        Some("authorization_code") => false,
        Some("refresh_token") => true,
        Some(crate::connected_apps::CLIENT_CREDENTIALS) => {
            return crate::connected_apps::token::grant(state, ctx, headers, &form).await;
        }
        // kn-dev spec p8/03 R18.
        Some(crate::oidc::device::DEVICE_CODE_GRANT) => {
            return super::device::grant(state, ctx, headers, &form).await;
        }
        None => return Err(TokenError::BadRequest("invalid_request", "grant_type is required.")),
        Some(_) => {
            return Err(TokenError::BadRequest(
                "unsupported_grant_type",
                "Only authorization_code, refresh_token, client_credentials and device_code are supported.",
            ));
        }
    };
    // Kn-dev spec p8/07 C13: a URL client's refresh authenticates on its id's shape alone; the
    // refresh re-checks the setting and the hosts under the user lock and ends the family.
    let checked = match client_auth(headers, &form) {
        Ok(auth) if refresh && crate::clients::url::is_url_client(&auth.client_id) => {
            url_client(state, ctx, &auth, false).await
        }
        _ => checked_client(state, ctx, headers, &form).await,
    };
    if refresh {
        // Every refresh-grant answer counts in `identity_refresh_total`, the refusals before
        // step 2 included; `refresh::grant` counts its own.
        let parameters = checked.and_then(|client| {
            let token =
                refresh_token.map_err(|_| TokenError::BadRequest("invalid_request", "A parameter is repeated."))?;
            Ok((
                client,
                token,
                field("scope")?,
                resource_param(&form)?,
                field("org_assignment")?,
            ))
        });
        return match parameters {
            Ok((client, token, scope, resource, org_assignment)) => {
                let asked = refresh::Asked {
                    scope,
                    resource: resource.as_deref(),
                    org_assignment,
                };
                Ok(refresh::grant(state, ctx, headers, &client, token, asked).await)
            }
            Err(error) => {
                crate::metrics::refresh(error.outcome());
                Err(error)
            }
        };
    }
    let client = checked?;

    let Some(code_value) = field("code")?.filter(|c| !c.is_empty()) else {
        return Err(TokenError::BadRequest("invalid_request", "code is required."));
    };
    // A link-code (kn-dev spec p5/11): redeemed against its stored headless request.
    if code_value.starts_with(crate::claim::LINK_CODE_PREFIX) {
        let presented = crate::headless::token::Presented {
            client: &client,
            redirect_uri: field("redirect_uri")?,
            verifier: field("code_verifier")?,
        };
        return crate::headless::token::grant(state, ctx, headers, code_value, presented).await;
    }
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
    // Kn-dev spec p8/07 C13: a `resource` sent here, normalized, must be the code's.
    if let Some(asked) = resource_param(&form)?
        && read.value.grant.resource.as_deref() != Some(asked.as_str())
    {
        return Err(TokenError::BadRequest(
            "invalid_target",
            "The resource is not the code's.",
        ));
    }
    // kn-dev spec p8/03 R6: a DPoP client's code redeems only with a proof by the key its
    // authorization request named. No proof or a bad one spends nothing; another key's proof
    // spends the code.
    let dpop_jkt = if client.require_dpop {
        let jkt = dpop_proof(state, ctx, headers).await?;
        if read.value.grant.dpop_jkt.as_deref() != Some(jkt.as_str()) {
            spend_code(state, &read, &key).await?;
            return Err(INVALID_GRANT);
        }
        Some(jkt)
    } else {
        None
    };
    let user_agent = sql::user_agent(headers);
    let device = sql::DeviceFields {
        dpop_jkt: dpop_jkt.as_deref(),
        user_agent: user_agent.as_deref(),
        device_code: false,
        resource: None,
    };
    redeem(state, ctx, &client, read, &key, &code_hash, device).await
}

/// The token request's `resource` (RFC 8707), normalized (kn-dev spec p8/07 C2): `None` when
/// absent; more than one is `invalid_target`.
///
/// # Errors
///
/// A repeated `resource`.
pub fn resource_param(form: &[(String, String)]) -> Result<Option<String>, TokenError> {
    let mut asked = form.iter().filter(|(k, _)| k == "resource").map(|(_, v)| v.as_str());
    let first = asked.next();
    if asked.next().is_some() {
        return Err(TokenError::BadRequest("invalid_target", "resource must be sent once."));
    }
    Ok(first.map(|r| kn_routes::module::normalize_resource(r).to_owned()))
}

/// The token endpoint's public URL, a DPoP proof's `htu` (kn-dev spec p8/03 R7).
pub fn token_endpoint(ctx: &TenantCtx) -> String {
    format!("{}/oauth2/token", ctx.issuer)
}

/// A valid, unseen DPoP proof for the token endpoint: its key's thumbprint (kn-dev spec p8/03 R7).
///
/// # Errors
///
/// `invalid_dpop_proof`, or `503` when the replay check cannot run.
pub async fn dpop_proof(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap) -> Result<String, TokenError> {
    let max_age = state.settings.platform().dpop_proof_max_age();
    super::dpop::verify(&state.kv, headers, &token_endpoint(ctx), state.clock.now(), max_age)
        .await
        .map_err(super::dpop::Refused::token_error)
}

/// Marks a code redeemed with no grant: a later redemption is reuse (kn-dev spec p8/03 R6).
async fn spend_code(state: &Identity, read: &Read<Code>, key: &str) -> Result<(), TokenError> {
    let spent = Code {
        state: CodeState::Redeemed,
        grant_id: None,
        ..read.value.clone()
    };
    let ttl = read
        .value
        .expires_at
        .duration_since(state.clock.now())
        .unsigned_abs()
        .max(std::time::Duration::from_secs(1));
    match state
        .kv
        .update(Bucket::Codes, key, &spent, read.revision, ttl, CODE_MAX_BYTES)
        .await
    {
        Ok(_) | Err(KvError::Conflict) => Ok(()),
        Err(_) => Err(TokenError::Unavailable),
    }
}

/// C13: a second use revokes the grant of the code, under the user lock.
async fn revoke_reused(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    code_hash: &Secret<[u8; 32]>,
) -> Result<(), TokenError> {
    // The revoke procedure: its access tokens (refreshed ones included) get markers, and
    // `grant.revoked` is logged after the commit.
    refresh::revoke_in_own_tx(state, ctx, user, Selector::Code(code_hash), Reason::CodeReuse)
        .await
        .map_err(|_| TokenError::Unavailable)
}

async fn redeem(
    state: &Identity,
    ctx: &TenantCtx,
    client: &Client,
    read: Read<Code>,
    key: &str,
    code_hash: &Secret<[u8; 32]>,
    device: sql::DeviceFields<'_>,
) -> Result<Response, TokenError> {
    let code = read.value;
    let user = code.subject.user_id;
    let scope = ctx.scope().ok_or(TokenError::Unavailable)?;
    let now = state.clock.now();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/token"))
        .await
        .map_err(|_| TokenError::Unavailable)?;
    // 1. The user lock.
    let lock = sql::lock_user(&mut tx, user)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    // 2. The session the code came from: present, before its `expiresAt` and inside its idle
    // window (the tenant's idle limit, read now), with the code's `publicSid`.
    let values = state
        .settings
        .tenant(ctx.tenant_id().ok_or(TokenError::Unavailable)?)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let session = match session::read(&state.kv, &code.session_key, now, values.session_idle()).await {
        Ok(Some(s)) if s.value.public_sid == code.public_sid => s.value,
        Ok(_) => return Err(INVALID_GRANT),
        Err(_) => return Err(TokenError::Unavailable),
    };
    // 3. The user check.
    match user_check(state, ctx, user, &session).await {
        Ok(UserCheck::Ok(_)) => {}
        Ok(UserCheck::Ended) => {
            // The dead session is purged under the lock held since step 1; the transaction
            // wrote nothing, so it ends with a rollback. A failed purge answers the same: the
            // session fails the user check again wherever it is used.
            let _ = session::purge(&state.kv, &tx, &lock, &code.session_key).await;
            drop(tx);
            return Err(INVALID_GRANT);
        }
        Err(CoreError::NotFound | CoreError::Unavailable(_)) => return Err(TokenError::Unavailable),
    }
    // 3b. Kn-dev spec p9/02 R17: the code's assignment, read again under the lock, is live and
    // was picked after its cutoff (R34); else nothing is issued.
    let pick = code.subject.binding.ok_or(INVALID_GRANT)?;
    match state
        .core
        .principal_at(ctx.id(), user, crate::core_client::At::Assignment(pick.assignment))
        .await
    {
        Ok(read) if crate::assignments::judge_principal(&read, pick.bound(), pick.at).is_ok() => {}
        Ok(_) | Err(CoreError::NotFound) => return Err(INVALID_GRANT),
        Err(CoreError::Unavailable(_)) => return Err(TokenError::Unavailable),
    }
    // 3a. Consent (kn-dev spec p5/09 C9): an app that requires it holds the user's consent for
    // every scope of the code, read under the lock, so a withdrawal before this point wins.
    // Kn-dev spec p8/07 C12: and for the code's resource.
    if client.consent
        && !crate::consent::consented(
            &mut tx,
            user,
            &client.client_id,
            &code.grant.scope,
            code.grant.resource.as_deref(),
        )
        .await
        .map_err(|_| TokenError::Unavailable)?
    {
        return Err(INVALID_GRANT);
    }
    // Kn-dev spec p8/07 C13: a URL client's code is a resource grant; any other is not.
    if client.url.is_some() != code.grant.resource.is_some() {
        return Err(INVALID_GRANT);
    }
    // 4. The grant and its generation-0 token, `iat` on the transaction's clock.
    let issued_at = sql::now(&mut tx).await.map_err(|_| TokenError::Unavailable)?;
    let refresh_token = if client.refresh_tokens {
        let (expires_at, family_expires_at) = refresh::lifetimes_for(&values, client, issued_at, None);
        // Kn-dev spec p10/14 R29: the provider's cap ends the family early, never later.
        let (expires_at, family_expires_at) = match code.refresh_cap_seconds {
            Some(cap) => {
                let capped = issued_at + std::time::Duration::from_secs(cap);
                (expires_at.min(capped), family_expires_at.min(capped))
            }
            None => (expires_at, family_expires_at),
        };
        Some((refresh::new_token(), expires_at, family_expires_at))
    } else {
        None
    };
    let request = Issue {
        issuer: &ctx.issuer,
        tenant_id: ctx.id(),
        client,
        scope: &code.grant.scope,
        subject: &code.subject,
        auth_time: code.auth_time,
        nonce: code.grant.nonce.as_deref(),
        sid: client.browser_session_bound.then_some(code.public_sid),
        acr: code.acr.as_deref(),
        amr: &code.amr,
        issued_at,
    };
    let tokens = match code.grant.resource.as_deref() {
        Some(resource) => super::claims::issue_resource(&state.keys, &request, resource),
        None => issue(&state.keys, &request),
    };
    // Kn-dev spec p8/07 C13: at most `max-live-grants-per-client` live grants of one URL client
    // per user; the oldest go first (`grant-limit`).
    let mut revocations = Revocations::new();
    if client.url.is_some() {
        let cap = usize::try_from(values.resource_max_live_grants().max(1)).unwrap_or(usize::MAX);
        let live = sql::live_user_grants(&mut tx, &lock, &client.client_id)
            .await
            .map_err(|_| TokenError::Unavailable)?;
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
                .map_err(|_| TokenError::Unavailable)?;
        }
    }
    let device = sql::DeviceFields {
        resource: code.grant.resource.as_deref(),
        ..device
    };
    let grant_id = Uuid::now_v7();
    let inserted = sql::insert_grant(
        &mut tx,
        &lock,
        &NewGrant {
            id: grant_id,
            client_id: &client.client_id,
            // kn-dev spec p8/03 R11: a native grant is not bound to the browser session.
            session_sid: client.browser_session_bound.then_some(code.public_sid),
            code_hash: Some(code_hash),
            scope: &code.grant.scope,
            auth_time: code.auth_time,
            acr: code.acr.as_deref(),
            amr: &code.amr,
            access_jti: tokens.access_jti,
            access_expires_at: tokens.access_expires_at,
            refresh: refresh_token
                .as_ref()
                .map(|(token, expires_at, family_expires_at)| NewRefresh {
                    hash: Secret::new(*token.hash.expose()),
                    expires_at: *expires_at,
                    family_expires_at: *family_expires_at,
                }),
            device,
            binding: pick.bound(),
            sign_in_method: code.sign_in_method.as_deref(),
            method: code.sign_in_method_id,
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
    // 6. Commit; a connected app's issue is audited in the same transaction (kn-dev spec p5/08
    // C22). A URL client's grant-limit revocations go out with it (kn-dev spec p8/07 C13).
    if client.url.is_some() {
        revocations
            .commit_audited(&state.outbox, tx, Vec::new(), crate::audit::Staged::new(), &state.audit)
            .await
            .map_err(|_| TokenError::Unavailable)?;
        // Kn-dev spec p9/02 R16.
        crate::assignments::record_use(state, ctx.id(), pick.assignment).await;
        return Ok(refresh::token_answer(
            client,
            &refresh::RefreshCookie::of(state, ctx),
            &tokens,
            &redeemed.grant.scope,
            refresh_token
                .as_ref()
                .map(|(token, expires_at, _)| (token, *expires_at)),
            issued_at,
        ));
    }
    crate::connected_apps::audit::commit_user_issue(
        &state.audit,
        tx,
        client,
        &crate::connected_apps::audit::UserIssue {
            grant_id,
            jti: tokens.access_jti,
            grant_type: "authorization_code",
            scope: &redeemed.grant.scope,
            exp: tokens.access_expires_at,
            subject: user,
        },
        values.app_audit_window(),
    )
    .await
    .map_err(|_| TokenError::Unavailable)?;
    if client.app.is_some() {
        crate::metrics::connected_app_token("authorization_code", "issued");
    }
    crate::assignments::record_use(state, ctx.id(), pick.assignment).await;
    Ok(refresh::token_answer(
        client,
        &refresh::RefreshCookie::of(state, ctx),
        &tokens,
        &redeemed.grant.scope,
        refresh_token
            .as_ref()
            .map(|(token, expires_at, _)| (token, *expires_at)),
        issued_at,
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use jiff::Timestamp;

    use super::super::Grant;
    use super::super::claims::tests::subject;
    use super::*;

    /// `identity_refresh_total` labels a refusal before step 2 by its error, as the spec lists
    /// the outcomes (`invalid_client`, `invalid_request`, `unavailable`).
    #[test]
    fn refusal_outcomes_are_the_error_names() {
        assert_eq!(TokenError::InvalidClient.outcome(), "invalid_client");
        assert_eq!(TokenError::Unavailable.outcome(), "unavailable");
        assert_eq!(
            TokenError::BadRequest("invalid_request", "A parameter is repeated.").outcome(),
            "invalid_request"
        );
    }

    fn code(challenge: Option<&str>) -> Code {
        Code {
            refresh_cap_seconds: None,
            tenant_id: Uuid::from_u128(1),
            grant: Grant {
                client_id: "spa".into(),
                redirect_uri: "https://app.test/acme/auth/callback".into(),
                scope: vec!["openid".into()],
                state: None,
                nonce: None,
                code_challenge: challenge.map(str::to_owned),
                acr_requested: false,
                dpop_jkt: None,
                resource: None,
                url_client: None,
                host_node: None,
                host_hint: None,
            },
            subject: subject(),
            auth_time: Timestamp::now(),
            public_sid: Uuid::now_v7(),
            acr: None,
            amr: Vec::new(),
            session_key: "u.x".into(),
            state: CodeState::Issued,
            grant_id: None,
            expires_at: Timestamp::now(),
            sign_in_method: None,
            sign_in_method_id: None,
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

    /// kn-dev spec p4/02 C19: the public token endpoint keeps `authorization_code`,
    /// `refresh_token` and (p5/08 C11) `client_credentials` only; a JWT bearer grant there is `unsupported_grant_type`, whatever it
    /// carries, before any client or key is read.
    #[tokio::test]
    async fn jwt_bearer_is_unsupported_on_the_public_endpoint() {
        use crate::testing::{INTERNAL_TOKEN, Served, harness, lazy_db};

        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let (key, _) = kn_jose::jws::SigningKey::generate().unwrap();
        h.core.serve_grant_keys(&[&key]);
        let assertion = kn_jose::grant::GrantClaims::new(
            &Uuid::now_v7().to_string(),
            &tenant.to_string(),
            &format!("{}/acme", crate::testing::ISSUER_BASE),
            h.state.clock.now().as_second(),
            Uuid::new_v4().to_string(),
        )
        .sign(&key)
        .unwrap();
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", kn_jose::grant::JWT_BEARER)
            .append_pair("assertion", &assertion)
            .finish();
        let form = || Some(("application/x-www-form-urlencoded", body.clone()));
        for headers in [Vec::new(), vec![("authorization", format!("Bearer {INTERNAL_TOKEN}"))]] {
            let (status, answer_headers, answer) = h
                .call_with(&served, tenant, "POST", "/acme/oauth2/token", &headers, form())
                .await;
            assert_eq!(status, 400, "{answer}");
            let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(answer["error"], "unsupported_grant_type");
            assert_eq!(answer_headers["cache-control"], "no-store");
        }
        assert_eq!(h.core.grant_key_fetches(), 0, "no grant key was read");
        served.stop().await;
    }

    /// kn-dev spec p4/02 C19, p5/08 C11: discovery advertises the three public grants and never the
    /// JWT bearer grant, which only the internal listener serves.
    #[tokio::test]
    async fn discovery_does_not_advertise_jwt_bearer() {
        use crate::testing::{Served, harness, lazy_db};

        let document = crate::oidc::discovery_document("https://auth.example.test/acme");
        assert_eq!(
            document["grant_types_supported"],
            json!([
                "authorization_code",
                "refresh_token",
                "client_credentials",
                crate::oidc::device::DEVICE_CODE_GRANT
            ])
        );
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let (status, _, body) = h
            .call(&served, tenant, "GET", "/acme/.well-known/openid-configuration", None)
            .await;
        assert_eq!(status, 200, "{body}");
        assert!(!body.contains(kn_jose::grant::JWT_BEARER), "{body}");
        assert!(!body.contains("jwt-bearer"), "{body}");
        let served_document: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            served_document["grant_types_supported"],
            json!([
                "authorization_code",
                "refresh_token",
                "client_credentials",
                crate::oidc::device::DEVICE_CODE_GRANT
            ])
        );
        served.stop().await;
    }
}
