//! The device authorization grant (kn-dev spec p8/03 R16–R19, RFC 8628): a device with no
//! browser (the watch) gets its own DPoP-bound refresh family, approved by its user on a phone or
//! in the web.
//!
//! - `POST I/oauth2/device_authorization` (R16): a `deviceGrant` client's `device_code` and
//!   `user_code`, both stored only as SHA-256 in `KN_IDENTITY_PENDING`: `dc.<sha256(device_code)>`
//!   holds the authorization ([`DeviceCode`]), `uc.<sha256(normalized user code)>` points at it
//!   ([`UserCode`]). The user code is 8 characters of [`USER_CODE_ALPHABET`], shown `XXXX-XXXX`.
//! - `POST I/device-approvals` (R17, JSON:API): a user's code-flow token of a first-party client
//!   approves or denies a pending code, by compare-and-swap; failures count per user
//!   ([`Failures`], `da.<tenant>.<user>`).
//! - The token endpoint's `urn:ietf:params:oauth:grant-type:device_code` (R18): the RFC 8628
//!   §3.5 answers while the code is undecided, one redemption by compare-and-swap after an
//!   approval, a new grant under the user lock (`grant_type` `device_code`, no browser session,
//!   bound to the authorization's DPoP key); a second redemption revokes it (`device-code-reuse`).

#![allow(clippy::result_large_err)]

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_config::Secret;
use kn_jsonapi::{ErrorObject, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::Credential;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::claims::{Issue, issue};
use super::refresh;
use super::token::{TokenError, authenticated_client, dpop_proof};
use crate::audit::Staged;
use crate::audit::events;
use crate::clients::Client;
use crate::core_client::CoreError;
use crate::delivery::commands::{Failure, code_flow_caller};
use crate::store::kv::{Bucket, Expires, KvError, Read};
use crate::store::revoke::{Reason, Selector};
use crate::store::sql::{self, DeviceFields, GrantInsertError, NewGrant, NewRefresh};
use crate::util::{b64url, random_below, random_bytes, sha256_hex};
use crate::web::{AppState, Identity, TenantCtx, api_created, api_error, json_no_store, pairs, resolve, single};

/// The grant type (RFC 8628 §3.4).
pub const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// RFC 8628 §6.1's base-20 set: no vowels, no digits.
pub const USER_CODE_ALPHABET: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";

/// The user code's length, without the dash.
pub const USER_CODE_LENGTH: usize = 8;

/// `slow_down` grows the interval by this much (RFC 8628 §3.5).
const SLOW_DOWN_STEP: u64 = 5;

/// The largest stored entry.
const MAX_BYTES: usize = 8 * 1024;

/// Draws of a user code before the endpoint gives up on collisions.
const USER_CODE_DRAWS: usize = 5;

/// The JSON:API type of an approval.
pub const APPROVAL_TYPE: &str = "device-approvals";

/// Where a code stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    /// Waiting for the user.
    Pending,
    /// The user approved it.
    Approved,
    /// The user denied it.
    Denied,
    /// Its tokens were issued.
    Redeemed,
}

/// The approving user's sign-in, carried to the grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    /// The user.
    pub user_id: Uuid,
    /// The approving token's grant's `auth_time`.
    pub auth_time: Timestamp,
    /// Its `amr`.
    pub amr: Vec<String>,
    /// When the user decided (the database clock).
    pub decided_at: Timestamp,
    /// The approving token's grant's binding (kn-dev spec p9/02 R15): the redemption re-reads it
    /// under the user lock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<crate::assignments::Bound>,
    /// That grant's sign-in method (R20), carried to the device's grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_method: Option<String>,
    /// (kn-dev spec p9/09 R34) Its id and node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_method_id: Option<crate::session::MethodId>,
}

/// `dc.<sha256(device_code)>` in `KN_IDENTITY_PENDING`. It holds no code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCode {
    /// The issuer's tenant.
    pub tenant_id: Uuid,
    /// The device's client.
    pub client_id: String,
    /// The granted scopes.
    pub scope: Vec<String>,
    /// The DPoP key the device holds.
    pub dpop_jkt: String,
    /// Where it stands.
    pub state: DeviceState,
    /// The user-code entry's key, removed at the decision.
    pub user_code_key: String,
    /// The polling interval, grown by `slow_down`.
    pub interval_seconds: u64,
    /// The last poll.
    pub last_poll_at: Option<Timestamp>,
    /// The decision's user, once approved.
    pub approval: Option<Approval>,
    /// The grant, once redeemed.
    pub grant_id: Option<Uuid>,
    /// `expires_in` from the issue: after it, `expired_token`.
    pub expires_at: Timestamp,
    /// How long the entry is kept: past `expires_at`, so a late poll is `expired_token` and a
    /// second redemption is seen.
    pub kept_until: Timestamp,
}

impl Expires for DeviceCode {
    // The KV entry outlives the code (`kept_until`), so a late poll is still answered.
    #[allow(clippy::misnamed_getters)]
    fn expires_at(&self) -> Timestamp {
        self.kept_until
    }
}

/// `uc.<sha256(normalized user code)>`: the device code's key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserCode {
    /// The issuer's tenant.
    pub tenant_id: Uuid,
    /// `dc.<…>`.
    pub device_key: String,
    /// The device code's `expires_at`.
    pub expires_at: Timestamp,
}

impl Expires for UserCode {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// `da.<tenant>.<user>`: a user's failed approvals in the current window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Failures {
    /// Failures in the window.
    pub count: u64,
    /// The window's end.
    pub expires_at: Timestamp,
}

impl Expires for Failures {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// The key of a device code.
pub fn device_key(device_code: &str) -> String {
    format!("dc.{}", sha256_hex(device_code.as_bytes()))
}

/// The key of a normalized user code.
pub fn user_code_key(normalized: &str) -> String {
    format!("uc.{}", sha256_hex(normalized.as_bytes()))
}

fn failures_key(tenant: Uuid, user: Uuid) -> String {
    format!("da.{tenant}.{user}")
}

/// A fresh user code, normalized (8 letters, no dash).
pub fn new_user_code() -> String {
    (0..USER_CODE_LENGTH)
        .map(|_| {
            let i = usize::try_from(random_below(USER_CODE_ALPHABET.len() as u64)).unwrap_or(0);
            char::from(USER_CODE_ALPHABET[i])
        })
        .collect()
}

/// `XXXX-XXXX`.
pub fn display(normalized: &str) -> String {
    let (left, right) = normalized.split_at(normalized.len().min(USER_CODE_LENGTH / 2));
    format!("{left}-{right}")
}

/// A typed code as stored: upper case, the dash and spaces dropped; `None` unless it is 8
/// characters of the set.
pub fn normalize(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == USER_CODE_LENGTH && code.bytes().all(|b| USER_CODE_ALPHABET.contains(&b))).then_some(code)
}

fn bad(error: &'static str, description: &'static str) -> TokenError {
    TokenError::BadRequest(error, description)
}

/// `POST I/oauth2/device_authorization` (R16).
pub async fn authorization(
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
    match issue_codes(&state, &ctx, &headers, &body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn issue_codes(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    body: &str,
) -> Result<Response, TokenError> {
    let form = pairs(body);
    let field = |name: &str| single(&form, name).map_err(|_| bad("invalid_request", "A parameter is repeated."));
    let (client, _) = authenticated_client(state, ctx, headers, &form).await?;
    if !client.device_grant {
        return Err(TokenError::InvalidClient);
    }
    let scope = match field("scope")? {
        None => client.scopes.clone(),
        Some(text) => {
            let asked: Vec<String> = text.split(' ').filter(|s| !s.is_empty()).map(str::to_owned).collect();
            if asked.is_empty() || asked.iter().any(|s| !client.scopes.contains(s)) {
                return Err(bad("invalid_scope", "The scope is not allowed for this client."));
            }
            asked
        }
    };
    let dpop_jkt = match field("dpop_jkt")? {
        Some(jkt) if super::dpop::is_jkt(jkt) => jkt.to_owned(),
        _ => {
            return Err(bad(
                "invalid_request",
                "dpop_jkt must be the 43-character thumbprint of the DPoP key.",
            ));
        }
    };
    let platform = state.settings.platform();
    let Some(base) = platform.ui_base_url() else {
        return Err(TokenError::Unavailable);
    };
    let values = state
        .settings
        .tenant(ctx.tenant_id().ok_or(TokenError::Unavailable)?)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let ttl = values.device_code_ttl();
    let interval = platform.device_code_interval().as_secs().max(1);
    let now = state.clock.now();
    let expires_at = now + ttl;
    let kept = (ttl * 2).min(Bucket::Pending.max_age());
    let device_code = b64url(&random_bytes::<32>());
    let key = device_key(&device_code);
    // The user code first: a collision draws again.
    let mut user_code = None;
    for _ in 0..USER_CODE_DRAWS {
        let code = new_user_code();
        let entry = UserCode {
            tenant_id: ctx.id(),
            device_key: key.clone(),
            expires_at,
        };
        match state
            .kv
            .create(Bucket::Pending, &user_code_key(&code), &entry, ttl, MAX_BYTES)
            .await
        {
            Ok(_) => {
                user_code = Some(code);
                break;
            }
            Err(KvError::Exists) => {}
            Err(_) => return Err(TokenError::Unavailable),
        }
    }
    let Some(user_code) = user_code else {
        return Err(TokenError::Unavailable);
    };
    let entry = DeviceCode {
        tenant_id: ctx.id(),
        client_id: client.client_id.clone(),
        scope,
        dpop_jkt,
        state: DeviceState::Pending,
        user_code_key: user_code_key(&user_code),
        interval_seconds: interval,
        last_poll_at: None,
        approval: None,
        grant_id: None,
        expires_at,
        kept_until: now + kept,
    };
    if state
        .kv
        .create(Bucket::Pending, &key, &entry, kept, MAX_BYTES)
        .await
        .is_err()
    {
        return Err(TokenError::Unavailable);
    }
    crate::metrics::device_code("issued");
    let verification_uri = format!(
        "{}/{}/account/devices/approve",
        base.trim_end_matches('/'),
        ctx.tenant.slug
    );
    let shown = display(&user_code);
    Ok(json_no_store(
        StatusCode::OK,
        &json!({
            "device_code": device_code,
            "user_code": shown,
            "verification_uri": verification_uri,
            "verification_uri_complete": format!("{verification_uri}?code={shown}"),
            "expires_in": ttl.as_secs(),
            "interval": interval,
        }),
    ))
}

/// The token endpoint's device grant (R18). `form` is the parsed body.
///
/// # Errors
///
/// RFC 8628 §3.5's errors, `invalid_dpop_proof`, `invalid_grant`, or `503`.
pub async fn grant(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    form: &[(String, String)],
) -> Result<Response, TokenError> {
    let field = |name: &str| single(form, name).map_err(|_| bad("invalid_request", "A parameter is repeated."));
    let (client, _) = authenticated_client(state, ctx, headers, form).await?;
    // R19: the device grant is only for `deviceGrant` clients.
    if !client.device_grant {
        return Err(bad("unauthorized_client", "This client may not use the device grant."));
    }
    let Some(code) = field("device_code")?.filter(|c| !c.is_empty()) else {
        return Err(bad("invalid_request", "device_code is required."));
    };
    let key = device_key(code);
    let now = state.clock.now();
    let read: Read<DeviceCode> = match state.kv.read(Bucket::Pending, &key, now).await {
        Ok(Some(read)) => read,
        Ok(None) => return Err(invalid_grant()),
        Err(_) => return Err(TokenError::Unavailable),
    };
    if read.value.tenant_id != ctx.id() || read.value.client_id != client.client_id {
        return Err(invalid_grant());
    }
    let jkt = dpop_proof(state, ctx, headers).await?;
    if !crate::util::ct_eq(jkt.as_bytes(), read.value.dpop_jkt.as_bytes()) {
        return Err(invalid_grant());
    }
    match read.value.state {
        DeviceState::Redeemed => {
            reused(state, ctx, &read.value).await?;
            Err(invalid_grant())
        }
        _ if now >= read.value.expires_at => {
            crate::metrics::device_code("expired");
            Err(bad("expired_token", "The device code has expired."))
        }
        DeviceState::Denied => Err(bad("access_denied", "The user denied the request.")),
        DeviceState::Pending => poll(state, &key, read, now).await,
        DeviceState::Approved => redeem(state, ctx, headers, &client, &key, read).await,
    }
}

fn invalid_grant() -> TokenError {
    bad("invalid_grant", "The device code is not valid.")
}

fn kept_ttl(entry: &DeviceCode, now: Timestamp) -> Duration {
    entry
        .kept_until
        .duration_since(now)
        .unsigned_abs()
        .max(Duration::from_secs(1))
}

/// A poll of an undecided code: `slow_down` sooner than the interval (which then grows by 5 s),
/// else `authorization_pending`.
async fn poll(state: &Identity, key: &str, read: Read<DeviceCode>, now: Timestamp) -> Result<Response, TokenError> {
    let mut entry = read.value;
    let early = entry
        .last_poll_at
        .is_some_and(|last| now < last + Duration::from_secs(entry.interval_seconds));
    if early {
        entry.interval_seconds += SLOW_DOWN_STEP;
    }
    entry.last_poll_at = Some(now);
    let ttl = kept_ttl(&entry, now);
    match state
        .kv
        .update(Bucket::Pending, key, &entry, read.revision, ttl, MAX_BYTES)
        .await
    {
        Ok(_) => {}
        // Another poll won the write: two polls inside one interval.
        Err(KvError::Conflict) => return Err(slow_down()),
        Err(_) => return Err(TokenError::Unavailable),
    }
    if early {
        Err(slow_down())
    } else {
        Err(bad("authorization_pending", "The user has not decided yet."))
    }
}

fn slow_down() -> TokenError {
    bad("slow_down", "Poll less often.")
}

/// A second redemption: the code's grant is revoked (`device-code-reuse`).
async fn reused(state: &Identity, ctx: &TenantCtx, entry: &DeviceCode) -> Result<(), TokenError> {
    let (Some(approval), Some(grant)) = (&entry.approval, entry.grant_id) else {
        return Ok(());
    };
    refresh::revoke_in_own_tx(
        state,
        ctx,
        approval.user_id,
        Selector::Grant(grant),
        Reason::DeviceCodeReuse,
    )
    .await
    .map_err(|_| TokenError::Unavailable)
}

async fn redeem(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    client: &Client,
    key: &str,
    read: Read<DeviceCode>,
) -> Result<Response, TokenError> {
    let Some(approval) = read.value.approval.clone() else {
        return Err(TokenError::Unavailable);
    };
    let user = approval.user_id;
    // The user check against core: `ACTIVE`, no status change since the approval, the tenant's
    // either.
    let subject = match refresh::current_user(state, ctx, user, approval.decided_at).await {
        Ok(Ok(subject)) => subject,
        Ok(Err(_)) => return Err(invalid_grant()),
        Err(()) => return Err(TokenError::Unavailable),
    };
    // Kn-dev spec p9/02 R15: the approver's binding; an approval from before this slice has none.
    let Some(binding) = approval.binding else {
        return Err(invalid_grant());
    };
    // One redemption: `approved` → `redeemed`, by compare-and-swap.
    let now = state.clock.now();
    let grant_id = Uuid::now_v7();
    let redeemed = DeviceCode {
        state: DeviceState::Redeemed,
        grant_id: Some(grant_id),
        ..read.value.clone()
    };
    match state
        .kv
        .update(
            Bucket::Pending,
            key,
            &redeemed,
            read.revision,
            kept_ttl(&redeemed, now),
            MAX_BYTES,
        )
        .await
    {
        Ok(_) => {}
        Err(KvError::Conflict) => return Err(invalid_grant()),
        Err(_) => return Err(TokenError::Unavailable),
    }
    let values = state
        .settings
        .tenant(ctx.tenant_id().ok_or(TokenError::Unavailable)?)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let scope = ctx.scope().ok_or(TokenError::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/device"))
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let lock = sql::lock_user(&mut tx, user)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    // R15, R34: the approver's assignment, re-read under the lock, is live and the approval was
    // made after its cutoff.
    let read = match state
        .core
        .principal_at(ctx.id(), user, crate::core_client::At::Assignment(binding.assignment))
        .await
    {
        Ok(read) => read,
        Err(CoreError::NotFound) => return Err(invalid_grant()),
        Err(CoreError::Unavailable(_)) => return Err(TokenError::Unavailable),
    };
    if crate::assignments::judge_principal(&read, binding, approval.decided_at).is_err() {
        return Err(invalid_grant());
    }
    let issued_at = sql::now(&mut tx).await.map_err(|_| TokenError::Unavailable)?;
    let subject = subject.bound(
        crate::assignments::Pick {
            assignment: binding.assignment,
            node: binding.node,
            at: issued_at,
        },
        read.profile_id,
        read.profile_name.clone(),
    );
    let (expires_at, family_expires_at) = refresh::lifetimes(&values, issued_at, None);
    let token = refresh::new_token();
    let tokens = issue(
        &state.keys,
        &Issue {
            issuer: &ctx.issuer,
            tenant_id: ctx.id(),
            client,
            scope: &redeemed.scope,
            subject: &subject,
            auth_time: approval.auth_time,
            nonce: None,
            sid: None,
            acr: None,
            amr: &approval.amr,
            issued_at,
        },
    );
    let user_agent = sql::user_agent(headers);
    let inserted = sql::insert_grant(
        &mut tx,
        &lock,
        &NewGrant {
            id: grant_id,
            client_id: &client.client_id,
            session_sid: None,
            code_hash: None,
            scope: &redeemed.scope,
            auth_time: approval.auth_time,
            acr: None,
            amr: &approval.amr,
            access_jti: tokens.access_jti,
            access_expires_at: tokens.access_expires_at,
            refresh: Some(NewRefresh {
                hash: Secret::new(*token.hash.expose()),
                expires_at,
                family_expires_at,
            }),
            device: DeviceFields {
                dpop_jkt: Some(&redeemed.dpop_jkt),
                user_agent: user_agent.as_deref(),
                device_code: true,
                resource: None,
            },
            binding,
            sign_in_method: approval.sign_in_method.as_deref(),
            method: approval.sign_in_method_id,
        },
    )
    .await;
    match inserted {
        Ok(()) => {}
        Err(GrantInsertError::CodeReused) => return Err(invalid_grant()),
        Err(GrantInsertError::Db(_)) => return Err(TokenError::Unavailable),
    }
    crate::connected_apps::audit::commit_user_issue(
        &state.audit,
        tx,
        client,
        &crate::connected_apps::audit::UserIssue {
            grant_id,
            jti: tokens.access_jti,
            grant_type: "device_code",
            scope: &redeemed.scope,
            exp: tokens.access_expires_at,
            subject: user,
        },
        values.app_audit_window(),
    )
    .await
    .map_err(|_| TokenError::Unavailable)?;
    crate::metrics::device_code("redeemed");
    crate::assignments::record_use(state, ctx.id(), binding.assignment).await;
    tracing::info!(
        target: "security",
        action = "device_code.redeemed",
        tenant_id = %ctx.id(),
        user_id = %user,
        client_id = %crate::clients::url::log_id(&client.client_id),
        "device grant issued"
    );
    Ok(refresh::token_answer(
        client,
        &refresh::RefreshCookie::of(state, ctx),
        &tokens,
        &redeemed.scope,
        Some((&token, expires_at)),
        issued_at,
    ))
}

// ---- approvals (R17) ----

fn error(status: StatusCode, code: &str, detail: &str) -> ErrorObject {
    ErrorObject::new(status, code, detail)
}

fn unavailable() -> ErrorObject {
    Failure::Unavailable.object()
}

fn not_found() -> ErrorObject {
    error(
        StatusCode::NOT_FOUND,
        "DEVICE_CODE_NOT_FOUND",
        "The code is unknown, expired or already decided",
    )
}

/// What [`approve`] answers with, before rendering.
enum Refusal {
    Object(ErrorObject),
    Limited(u64),
}

impl From<ErrorObject> for Refusal {
    fn from(error: ErrorObject) -> Self {
        Self::Object(error)
    }
}

/// The approving caller: a user's code-flow token of a first-party client, and its grant's
/// `auth_time` and `amr`.
struct Caller {
    user: Uuid,
    auth_time: Timestamp,
    amr: Vec<String>,
    binding: crate::assignments::Bound,
    sign_in_method: Option<String>,
    sign_in_method_id: Option<crate::session::MethodId>,
}

async fn caller(state: &Identity, ctx: &TenantCtx) -> Result<Caller, ErrorObject> {
    code_flow_caller(&ctx.assertion).map_err(Failure::object)?;
    let user = ctx.assertion.subject.ok_or_else(|| Failure::Unauthorized.object())?;
    let Some(Credential::AccessToken { jti, .. }) = ctx.assertion.credential.as_ref() else {
        return Err(Failure::Forbidden.object());
    };
    let jti = Uuid::parse_str(jti).map_err(|_| Failure::Forbidden.object())?;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/device"))
        .await
        .map_err(|_| unavailable())?;
    let grant = sql::grant_of_jti(&mut tx, jti).await.map_err(|_| unavailable())?;
    // Kn-dev spec p9/02 R21: a token a switch revoked approves nothing.
    let live = sql::live_grant_of_jti(&mut tx, jti)
        .await
        .map_err(|_| unavailable())?
        .is_some();
    tx.commit().await.map_err(|_| unavailable())?;
    let grant = grant.filter(|_| live);
    let Some(grant) = grant.filter(|g| g.user_id == user && g.revoked_at.is_none()) else {
        return Err(Failure::Unauthorized.object());
    };
    let first_party = state
        .settings
        .platform()
        .client(&grant.client_id)
        .is_some_and(|c| c.first_party);
    if !first_party {
        return Err(Failure::Forbidden.object());
    }
    let sign_in_method_id = grant.method_id(ctx.id());
    Ok(Caller {
        user,
        auth_time: grant.auth_time,
        amr: grant.amr,
        binding: grant.binding,
        sign_in_method_id,
        sign_in_method: grant.sign_in_method,
    })
}

/// `POST I/device-approvals` (R17).
pub async fn approvals(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let path = uri.path().to_owned();
    let mut response = match approve(&state, &ctx, &body).await {
        Ok(resource) => api_created(&request_id, &path, resource),
        Err(Refusal::Object(error)) => api_error(&request_id, &path, error),
        Err(Refusal::Limited(seconds)) => {
            let mut response = api_error(
                &request_id,
                &path,
                error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "RATE_LIMIT_EXCEEDED",
                    "Too many failed approvals; try again later",
                ),
            );
            if let Ok(value) = HeaderValue::from_str(&seconds.max(1).to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
            response
        }
    };
    crate::pages::security_headers(response.headers_mut());
    crate::web::cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

/// The decision's input.
fn parse(body: &str) -> Result<(String, bool), ErrorObject> {
    let attributes = crate::web::create_attributes(body, APPROVAL_TYPE)?;
    let pointer = |name: &str| Source::Pointer(format!("/data/attributes/{name}"));
    let invalid =
        |name: &str, detail: &str| error(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(pointer(name));
    let code = match attributes.get("userCode") {
        Some(Value::String(code)) => code.clone(),
        _ => return Err(invalid("userCode", "userCode is required")),
    };
    let approved = match attributes.get("decision").and_then(Value::as_str) {
        Some("approve") => true,
        Some("deny") => false,
        _ => return Err(invalid("decision", "decision is approve or deny")),
    };
    if let Some(name) = attributes
        .keys()
        .find(|name| !matches!(name.as_str(), "userCode" | "decision"))
    {
        return Err(invalid(name, "Unknown attribute"));
    }
    Ok((code, approved))
}

async fn approve(state: &Identity, ctx: &TenantCtx, body: &str) -> Result<Resource, Refusal> {
    let caller = caller(state, ctx).await?;
    let (typed, approved) = parse(body)?;
    let now = state.clock.now();
    let limits = state.settings.platform().device_approval_failures();
    let failures = failures_key(ctx.id(), caller.user);
    let counted = state
        .kv
        .read::<Failures>(Bucket::Pending, &failures, now)
        .await
        .map_err(|_| unavailable())?;
    if let Some(read) = &counted
        && read.value.count >= limits.0
    {
        return Err(Refusal::Limited(
            read.value.expires_at.duration_since(now).unsigned_abs().as_secs(),
        ));
    }
    let found = match normalize(&typed) {
        Some(code) => {
            let key = user_code_key(&code);
            let entry = state
                .kv
                .read::<UserCode>(Bucket::Pending, &key, now)
                .await
                .map_err(|_| unavailable())?
                .filter(|r| r.value.tenant_id == ctx.id());
            match entry {
                Some(entry) => state
                    .kv
                    .read::<DeviceCode>(Bucket::Pending, &entry.value.device_key, now)
                    .await
                    .map_err(|_| unavailable())?
                    .filter(|r| {
                        r.value.tenant_id == ctx.id()
                            && r.value.state == DeviceState::Pending
                            && now < r.value.expires_at
                    })
                    .map(|r| (entry.value.device_key, r)),
                None => None,
            }
        }
        None => None,
    };
    let Some((device_key, read)) = found else {
        count_failure(state, &failures, counted, limits.1, now).await?;
        return Err(not_found().into());
    };
    let client_name = state
        .settings
        .platform()
        .client(&read.value.client_id)
        .map_or_else(|| read.value.client_id.clone(), |c| c.name);
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/device"))
        .await
        .map_err(|_| unavailable())?;
    let decided_at = sql::now(&mut tx).await.map_err(|_| unavailable())?;
    let decided = DeviceCode {
        state: if approved {
            DeviceState::Approved
        } else {
            DeviceState::Denied
        },
        approval: approved.then(|| Approval {
            user_id: caller.user,
            auth_time: caller.auth_time,
            amr: caller.amr.clone(),
            decided_at,
            binding: Some(caller.binding),
            sign_in_method: caller.sign_in_method.clone(),
            sign_in_method_id: caller.sign_in_method_id,
        }),
        ..read.value.clone()
    };
    match state
        .kv
        .update(
            Bucket::Pending,
            &device_key,
            &decided,
            read.revision,
            kept_ttl(&decided, now),
            MAX_BYTES,
        )
        .await
    {
        Ok(_) => {}
        Err(KvError::Conflict) => return Err(not_found().into()),
        Err(_) => return Err(unavailable().into()),
    }
    // A decided code is found no more.
    let _ = state.kv.remove(Bucket::Pending, &read.value.user_code_key).await;
    let event = events::device_authorization(
        kn_audit::Actor::user(caller.user),
        caller.user,
        &read.value.client_id,
        &client_name,
        approved,
    )
    .build()
    .map_err(|_| unavailable())?;
    let mut staged = Staged::new();
    staged
        .enqueue(&state.audit, &mut tx, event)
        .await
        .map_err(|_| unavailable())?;
    staged.commit(&state.audit, tx).await.map_err(|_| unavailable())?;
    let decision = if approved { "approved" } else { "denied" };
    crate::metrics::device_code(decision);
    tracing::info!(
        target: "security",
        action = "device_code.decided",
        tenant_id = %ctx.id(),
        user_id = %caller.user,
        client_id = %crate::clients::url::log_id(&read.value.client_id),
        decision,
        "device code decided"
    );
    Ok(Resource::new(APPROVAL_TYPE, Uuid::now_v7().to_string())
        .attribute("clientName", Value::String(client_name))
        .attribute(
            "decision",
            Value::String(if approved { "approve" } else { "deny" }.to_owned()),
        )
        .attribute("decidedAt", Value::String(decided_at.to_string())))
}

/// One more failure in the caller's window.
async fn count_failure(
    state: &Identity,
    key: &str,
    counted: Option<Read<Failures>>,
    window: Duration,
    now: Timestamp,
) -> Result<(), ErrorObject> {
    let written = match counted {
        Some(read) => {
            let next = Failures {
                count: read.value.count + 1,
                ..read.value
            };
            let ttl = next
                .expires_at
                .duration_since(now)
                .unsigned_abs()
                .max(Duration::from_secs(1));
            state
                .kv
                .update(Bucket::Pending, key, &next, read.revision, ttl, MAX_BYTES)
                .await
        }
        None => {
            let first = Failures {
                count: 1,
                expires_at: now + window,
            };
            state.kv.create(Bucket::Pending, key, &first, window, MAX_BYTES).await
        }
    };
    match written {
        // A concurrent failure counted first: one of the two is enough for the limit.
        Ok(_) | Err(KvError::Conflict | KvError::Exists) => Ok(()),
        Err(_) => Err(unavailable()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R16: 8 characters of the base-20 set, shown `XXXX-XXXX`, and read back from any spelling.
    #[test]
    fn user_codes_are_base_20() {
        for _ in 0..200 {
            let code = new_user_code();
            assert_eq!(code.len(), USER_CODE_LENGTH);
            assert!(code.bytes().all(|b| USER_CODE_ALPHABET.contains(&b)));
            let shown = display(&code);
            assert_eq!(shown.len(), 9);
            assert_eq!(&shown[4..5], "-");
            assert_eq!(normalize(&shown).as_deref(), Some(code.as_str()));
            assert_eq!(normalize(&shown.to_lowercase()).as_deref(), Some(code.as_str()));
        }
        assert_eq!(normalize("BCDF GHJK").as_deref(), Some("BCDFGHJK"));
        assert_eq!(normalize("BCDF-GHJ"), None);
        assert_eq!(normalize("ABCD-EFGH"), None, "vowels are not in the set");
        assert_eq!(normalize("BCDF-GHJ1"), None);
    }

    /// R16: the stored keys hold only digests.
    #[test]
    fn keys_hold_digests_only() {
        let code = "device-code-value";
        let key = device_key(code);
        assert!(key.starts_with("dc.") && !key.contains(code));
        assert_eq!(key.len(), 3 + 64);
        let user = user_code_key("BCDFGHJK");
        assert!(user.starts_with("uc.") && !user.contains("BCDFGHJK"));
    }

    /// R17: the approval's attributes, nothing else.
    #[test]
    fn approval_body() {
        let body = |attrs: Value| json!({"data": {"type": APPROVAL_TYPE, "attributes": attrs}}).to_string();
        assert_eq!(
            parse(&body(json!({"userCode": "BCDF-GHJK", "decision": "approve"}))).unwrap(),
            ("BCDF-GHJK".to_owned(), true)
        );
        assert!(!parse(&body(json!({"userCode": "x", "decision": "deny"}))).unwrap().1);
        assert!(parse(&body(json!({"userCode": "x", "decision": "maybe"}))).is_err());
        assert!(parse(&body(json!({"decision": "deny"}))).is_err());
        assert!(parse(&body(json!({"userCode": "x", "decision": "deny", "userId": "y"}))).is_err());
    }
}
