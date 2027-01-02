//! End-session, `GET` or `POST I/connect/logout` (OIDC RP-Initiated Logout 1.0; spec p1/09b →
//! End-session, R8–R11, C5–C8, Q12, Q19), and its sign-out confirmation (P4, C20).
//!
//! Every check runs before any effect: the request size, a repeated parameter, the
//! `id_token_hint` (it must verify with the provider's keys, have `iss` = `I` and no `typ`
//! header, so an access token is refused; expiry is ignored and a revoked grant does not matter),
//! `client_id` in the hint's `aud`, and the `post_logout_redirect_uri` against the client's
//! post-logout rule. A refusal is the 400 "Sign-out error" page, never a redirect.
//!
//! Then, in one `TenantTx` under the user lock of the hint's `sub`: revoke the grants of the
//! hint's `sid` and of the browser's own session when it is the same user's (`sign-out`), purge
//! those sessions' keys unconditionally, commit. The session cookie and the refresh cookie are
//! cleared only when the session cookie holds an anonymous id or a session of the hint's `sub`
//! (finding 12). The hint is a token: it is never logged.
//!
//! Without a hint nothing ends until the user confirms in this browser (RP-Initiated Logout §2):
//! [`ask`] checks the post-logout URI (it needs a `client_id`, §3), stores a sign-out ticket
//! `l.<sha256(ticket)>` in `KN_IDENTITY_TICKETS` bound to the browser's cookie (an anonymous id
//! first when it has none) and answers the confirmation page. [`confirm`] (`POST
//! I/connect/logout/confirm`) takes the ticket once, checks the binding and runs [`end`] for the
//! browser's own cookie session only. The ticket is a `Secret<String>` from parsing on and the
//! post's body is never logged.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::authorize::redirect_with;
use super::refresh::RefreshCookie;
use super::signin::origin_of;
use crate::audit::{Staged, events};
use crate::clients;
use crate::keys::Typ;
use crate::pages::copy::Key;
use crate::pages::read::tenant_pages;
use crate::pages::{SignOutForm, security_headers};
use crate::password::forced::TICKET_OVERHEAD_BYTES;
use crate::session::{self, CookieSpec, CookieValue};
use crate::settings::Values;
use crate::store::kv::{Bucket, Expires, KvError};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql;
use crate::util::{random_token, sha256_hex};
use crate::web::{AppState, Identity, TenantCtx, found, pairs, resolve, set_cookie, single, take_secret};

/// The error texts: fixed, never a request value.
pub(crate) const NOT_VALID: Key = Key("module.kn-identity.sign-out.error.request-invalid");
pub(crate) const BAD_HINT: Key = Key("module.kn-identity.sign-out.error.hint-invalid");
pub(crate) const BAD_CLIENT: Key = Key("module.kn-identity.sign-out.error.client-mismatch");
pub(crate) const BAD_REDIRECT: Key = Key("module.kn-identity.sign-out.error.redirect-not-allowed");
pub(crate) const NO_CLIENT: Key = Key("module.kn-identity.sign-out.error.client-required");
pub(crate) const CONFIRM_INVALID: Key = Key("module.kn-identity.sign-out.error.request-expired");
pub(crate) const OTHER_BROWSER: Key = Key("module.kn-identity.sign-out.error.other-browser");

/// A checked end-session request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The hint's `sub`; on a confirmation, the user of the browser's session cookie.
    pub user: Uuid,
    /// The hint's `sid`, when it names a browser session.
    pub sid: Option<Uuid>,
    /// The client: `client_id`, else the hint's `azp`.
    pub client_id: Option<String>,
    /// The checked `post_logout_redirect_uri`.
    pub redirect_uri: Option<String>,
    /// `state`.
    pub state: Option<String>,
    /// The user confirmed a request without a hint (P4, C20).
    pub confirmed: bool,
}

/// A sign-out ticket in `KN_IDENTITY_TICKETS` (`l.<sha256(ticket)>`; spec p1/09b → Sign-out
/// confirmation): a checked request without a hint, waiting for the user. The ticket itself is
/// never stored: only its hash names the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignOutTicket {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The SHA-256 of the browser's cookie: only that browser may confirm.
    pub binding: String,
    /// `client_id`, when sent.
    pub client_id: Option<String>,
    /// The checked `post_logout_redirect_uri`.
    pub post_logout_redirect_uri: Option<String>,
    /// `state`.
    pub state: Option<String>,
    /// The end.
    pub expires_at: Timestamp,
}

impl Expires for SignOutTicket {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// The key of a sign-out ticket: `l.<sha256(ticket)>`.
pub fn sign_out_key(ticket: &str) -> String {
    format!("l.{}", sha256_hex(ticket.as_bytes()))
}

/// A checked end-session request without a hint (P4, C20): what its sign-out ticket keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Unhinted {
    client_id: Option<String>,
    redirect_uri: Option<String>,
    state: Option<String>,
}

/// What a checked end-session request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Checked {
    /// A valid hint: sign out now.
    Hint(Request),
    /// No hint: ask the user first.
    Unhinted(Unhinted),
}

/// The hint's claims that end-session reads, once its signature, header and issuer checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// `sub`.
    pub sub: Uuid,
    /// `sid`.
    pub sid: Option<Uuid>,
    /// `aud`, a string or an array.
    pub aud: Vec<String>,
    /// `azp`.
    pub azp: Option<String>,
}

/// Verifies `hint` as an ID token of `issuer` (spec 09b step 3, Q19): the provider's keys, no
/// `typ` (an `at+jwt` access token is refused), `iss` = `issuer`, a UUID `sub`. Expiry is
/// ignored.
pub fn verify_hint(keys: &crate::keys::SigningKeys, issuer: &str, hint: &str) -> Option<Hint> {
    let claims = keys.verify(Typ::None, hint).ok()?;
    if claims.get("iss").and_then(Value::as_str) != Some(issuer) {
        return None;
    }
    let sub = claims
        .get("sub")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())?;
    let sid = match claims.get("sid") {
        None | Some(Value::Null) => None,
        Some(sid) => Some(sid.as_str().and_then(|s| Uuid::parse_str(s).ok())?),
    };
    let aud = match claims.get("aud") {
        Some(Value::String(a)) => vec![a.clone()],
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    let azp = claims.get("azp").and_then(Value::as_str).map(str::to_owned);
    Some(Hint { sub, sid, aud, azp })
}

/// Whether `client` may return to `uri` after a sign-out: a client of the issuer whose
/// post-logout rule allows it, or a first-party `origin-tenant-callback` client returning to the
/// platform's own address (kn-dev spec ops/dev-quickstart C3) or to a custom host of the issuer's
/// tenant (kn-dev spec p9/10 R27). No client refuses every URI.
fn post_logout_allowed(state: &Identity, ctx: &TenantCtx, client: Option<&str>, uri: &str) -> bool {
    let values = state.settings.platform();
    client.and_then(|id| values.client(id)).is_some_and(|c| {
        clients::post_logout_allowed(&c, uri)
            || super::redirect::platform_post_logout(&c, uri, values.platform_origin().as_deref())
            || host_node_of(state, ctx, &c, uri).is_some()
    })
}

/// The node of the custom host a checked post-logout `uri` names (kn-dev spec p9/10 R29): it
/// brands the sign-out pages. `None` for any other URI.
fn host_node_of(state: &Identity, ctx: &TenantCtx, client: &clients::Client, uri: &str) -> Option<Uuid> {
    let tenant = ctx.id();
    super::redirect::post_logout_node(client, uri, &|host| state.hosts.node_of(tenant, host))
}

/// The sign-out pages of a request whose checked post-logout URI is `uri` (kn-dev spec p9/10 R29):
/// branded by its custom host's node, else the root.
async fn sign_out_pages(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    client: Option<&str>,
    uri: Option<&str>,
) -> crate::pages::Pages {
    let node = match (client.and_then(|id| state.settings.platform().client(id)), uri) {
        (Some(client), Some(uri)) => host_node_of(state, ctx, &client, uri),
        _ => None,
    };
    let node = crate::pages::branding_node(ctx.id(), node.map(crate::pages::Branding::host).unwrap_or_default());
    crate::pages::read::tenant_pages_at(state, ctx, headers, node).await
}

/// The checks before any effect (spec 09b → End-session steps 1–5; without a hint, Sign-out
/// confirmation → Checks). `Err` is the error page's fixed text.
/// `id_token_hint` leaves the parsed form as a [`Secret`] (review finding 6).
fn check(state: &Identity, ctx: &TenantCtx, mut pairs: Vec<(String, String)>) -> Result<Checked, Key> {
    let mut names = BTreeSet::new();
    if !pairs.iter().all(|(name, _)| names.insert(name.as_str())) {
        return Err(NOT_VALID);
    }
    let hint = take_secret(&mut pairs, "id_token_hint").map_err(|_| NOT_VALID)?;
    let one = |name: &str| single(&pairs, name).map_err(|_| NOT_VALID);
    let client_id = one("client_id")?;
    let redirect_uri = one("post_logout_redirect_uri")?;
    let state_param = one("state")?;
    let Some(hint) = hint.filter(|h| !h.expose().is_empty()) else {
        // P4, C20: nothing but the URI ties the request to a client, so the URI needs a
        // `client_id` (RP-Initiated Logout §3). A `client_id` alone is not checked (§9 item 9).
        if let Some(uri) = redirect_uri {
            if client_id.is_none() {
                return Err(NO_CLIENT);
            }
            if !post_logout_allowed(state, ctx, client_id, uri) {
                return Err(BAD_REDIRECT);
            }
        }
        return Ok(Checked::Unhinted(Unhinted {
            client_id: client_id.map(str::to_owned),
            redirect_uri: redirect_uri.map(str::to_owned),
            state: state_param.map(str::to_owned),
        }));
    };
    let hint = verify_hint(&state.keys, &ctx.issuer, hint.expose()).ok_or(BAD_HINT)?;
    let client = match client_id {
        Some(id) if !hint.aud.iter().any(|a| a == id) => return Err(BAD_CLIENT),
        Some(id) => Some(id.to_owned()),
        None => hint.azp.clone(),
    };
    if let Some(uri) = redirect_uri
        && !post_logout_allowed(state, ctx, client.as_deref(), uri)
    {
        return Err(BAD_REDIRECT);
    }
    Ok(Checked::Hint(Request {
        user: hint.sub,
        sid: hint.sid,
        client_id: client,
        redirect_uri: redirect_uri.map(str::to_owned),
        state: state_param.map(str::to_owned),
        confirmed: false,
    }))
}

/// Whether end-session clears this browser's cookies: only when the session cookie holds an
/// anonymous id or a session of the hint's `sub` (finding 12). Another user's session cookie, an
/// unreadable one and none at all are left alone.
pub fn clears_cookies(cookie: Option<&CookieValue>, user: Uuid) -> bool {
    match cookie {
        Some(CookieValue::Anonymous(_)) => true,
        Some(CookieValue::Session { user: owner, .. }) => *owner == user,
        None => false,
    }
}

/// What a finished sign-out ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signed {
    /// The `sid`s whose grants were revoked.
    pub sids: Vec<Uuid>,
    /// Grants revoked now.
    pub grants: usize,
    /// Session keys purged that still held a value.
    pub sessions: usize,
}

/// The effect (spec 09b → End-session): one `TenantTx` of the issuer's tenant under the user lock
/// of the hint's `sub`. The sessions to end are the hint's `sid` session (found by listing the
/// user's keys, so a cross-site `POST` without the cookie still ends it) and the browser's own
/// session when it is the same user's. Their grants are revoked (`sign-out`), their keys purged
/// unconditionally before the commit (Q12, finding 7). A confirmation (C20) has no `sid`: it
/// ends the cookie session only.
///
/// # Errors
///
/// A database, KV or outbox failure: nothing is revoked, and a retry with the same hint finishes
/// it.
pub async fn end(
    state: &Identity,
    ctx: &TenantCtx,
    request: &Request,
    cookie: Option<&CookieValue>,
) -> Result<Signed, String> {
    let scope = ctx.scope().ok_or("no tenant scope")?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/logout"))
        .await
        .map_err(|e| e.to_string())?;
    let lock = sql::lock_user(&mut tx, request.user).await.map_err(|e| e.to_string())?;
    let cookie_key = match cookie {
        Some(CookieValue::Session { user, id }) if *user == request.user => {
            Some(session::session_key(ctx.id(), *user, id))
        }
        _ => None,
    };
    let now = state.clock.now();
    let listed = session::list(&state.kv, ctx.id(), request.user, now)
        .await
        .map_err(|e| e.to_string())?;
    let mut sids: BTreeSet<Uuid> = request.sid.into_iter().collect();
    let mut keys: Vec<String> = Vec::new();
    let mut sessions = 0;
    for entry in &listed {
        let sid = entry.value.as_ref().map(|v| v.public_sid);
        let is_hint = sid.is_some() && sid == request.sid;
        let is_cookie = cookie_key.as_deref() == Some(entry.key.as_str());
        if is_hint || is_cookie {
            keys.push(entry.key.clone());
            sids.extend(sid);
            sessions += usize::from(sid.is_some());
        }
    }
    if let Some(key) = cookie_key
        && !keys.contains(&key)
    {
        // Not listed (gone, or written after the listing): purge it anyway.
        keys.push(key);
    }
    let mut revocations = Revocations::new();
    for sid in &sids {
        revocations
            .revoke(&state.outbox, &mut tx, &lock, Selector::Session(*sid), Reason::SignOut)
            .await
            .map_err(|e| e.to_string())?;
    }
    // Only a sign-out that ended something is one: a replayed hint emits nothing. The event comes
    // before the purge, which cannot roll back.
    let mut audit = Staged::new();
    let revoked = revocations.grants().len();
    if sessions > 0 || revoked > 0 {
        let event = events::session_ended(
            request.user,
            request.client_id.as_deref(),
            u32::try_from(sessions).unwrap_or(u32::MAX),
            u32::try_from(revoked).unwrap_or(u32::MAX),
        )
        .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
        .build()
        .map_err(|e| e.to_string())?;
        audit
            .enqueue(&state.audit, &mut tx, event)
            .await
            .map_err(|e| e.to_string())?;
    }
    for key in &keys {
        session::purge(&state.kv, &tx, &lock, key)
            .await
            .map_err(|e| e.to_string())?;
    }
    let grants = revocations
        .commit_audited(&state.outbox, tx, Vec::new(), audit, &state.audit)
        .await
        .map_err(|e| e.to_string())?
        .len();
    let sids: Vec<Uuid> = sids.into_iter().collect();
    tracing::info!(
        target: "security",
        action = "end_session.completed",
        tenant_id = %ctx.id(),
        user_id = %request.user,
        client_id = request.client_id.as_deref().unwrap_or_default(),
        sids = ?sids,
        grants,
        confirmed = request.confirmed,
        "end-session completed"
    );
    if sessions > 0 {
        crate::metrics::sessions_ended(Reason::SignOut.as_str(), sessions);
    }
    Ok(Signed { sids, grants, sessions })
}

/// `GET I/connect/logout`.
pub async fn get(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let raw = uri.query().unwrap_or_default().to_owned();
    run(&state, &slug, &method, &uri, &headers, &raw).await
}

/// `POST I/connect/logout` (form body; kn-shell signs out this way, finding 17).
pub async fn post(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    run(&state, &slug, &method, &uri, &headers, &body).await
}

fn cookie_spec(state: &Identity, ctx: &TenantCtx, values: &Values) -> CookieSpec {
    CookieSpec::new(
        &values.cookie_name(),
        ctx.id(),
        state.issuer.is_secure(),
        values.same_site(),
    )
}

async fn run(state: &Identity, slug: &str, method: &Method, uri: &Uri, headers: &HeaderMap, raw: &str) -> Response {
    let ctx = match resolve(state, headers, method, uri, slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let values = state.settings.platform();
    if raw.len() > values.max_request_bytes() {
        return tenant_pages(state, &ctx, headers).await.sign_out_error(NOT_VALID);
    }
    let checked = match check(state, &ctx, pairs(raw)) {
        Ok(checked) => checked,
        Err(message) => return tenant_pages(state, &ctx, headers).await.sign_out_error(message),
    };
    let spec = cookie_spec(state, &ctx, &values);
    let raw_cookie = session::read_cookie(headers, &spec.name);
    let request = match checked {
        Checked::Hint(request) => request,
        Checked::Unhinted(request) => return ask(state, &ctx, headers, &values, &spec, raw_cookie, request).await,
    };
    let cookie = raw_cookie.as_deref().and_then(session::parse);
    if let Err(error) = end(state, &ctx, &request, cookie.as_ref()).await {
        tracing::warn!(tenant_id = %ctx.id(), user_id = %request.user, %error, "end-session did not finish");
        return sign_out_pages(
            state,
            &ctx,
            headers,
            request.client_id.as_deref(),
            request.redirect_uri.as_deref(),
        )
        .await
        .sign_out_unfinished();
    }
    let clear = clears_cookies(cookie.as_ref(), request.user);
    finished(
        state,
        &ctx,
        headers,
        &spec,
        request.redirect_uri.as_deref(),
        request.state.as_deref(),
        clear,
    )
    .await
}

/// The answer of a finished sign-out: `302` to the post-logout URI with `state` added when sent,
/// else the "Signed out" page; with `clear`, the session cookie and the refresh cookie are
/// cleared.
async fn finished(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    spec: &CookieSpec,
    redirect_uri: Option<&str>,
    state_param: Option<&str>,
    clear: bool,
) -> Response {
    let mut response = match redirect_uri {
        Some(target) => {
            let location = match state_param {
                Some(s) => redirect_with(target, &[("state", s)]),
                None => target.to_owned(),
            };
            let mut response = found(&location);
            security_headers(response.headers_mut());
            response
        }
        None => tenant_pages(state, ctx, headers).await.signed_out(),
    };
    if clear {
        set_cookie(&mut response, &spec.set("", Duration::ZERO));
        set_cookie(&mut response, &RefreshCookie::of(state, ctx).clear());
    }
    response
}

/// The sign-out confirmation (spec 09b → Sign-out confirmation, C20): stores the checked
/// `request` as a sign-out ticket bound to this browser's cookie, a new anonymous id when it has
/// none (as the sign-in form does), for the bucket's TTL, and answers the page. An anonymous
/// cookie is set again for the ticket's lifetime; a session cookie is left as it is. Nothing
/// ends here.
async fn ask(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    values: &Values,
    spec: &CookieSpec,
    cookie: Option<String>,
    request: Unhinted,
) -> Response {
    let ttl = values.pending_ttl();
    let (cookie_value, anonymous) = match cookie.filter(|v| session::parse(v).is_some()) {
        Some(value) => {
            let anonymous = matches!(session::parse(&value), Some(CookieValue::Anonymous(_)));
            (value, anonymous)
        }
        None => (random_token(), true),
    };
    let ticket = SignOutTicket {
        tenant_id: ctx.id(),
        binding: session::binding(&cookie_value),
        client_id: request.client_id,
        post_logout_redirect_uri: request.redirect_uri,
        state: request.state,
        expires_at: state.clock.now() + ttl,
    };
    let id = random_token();
    let max_bytes = values.max_request_bytes() + TICKET_OVERHEAD_BYTES;
    match state
        .kv
        .create(Bucket::Tickets, &sign_out_key(&id), &ticket, ttl, max_bytes)
        .await
    {
        Ok(_) => {}
        Err(KvError::TooLarge) => return tenant_pages(state, ctx, headers).await.sign_out_error(NOT_VALID),
        Err(_) => return tenant_pages(state, ctx, headers).await.sign_out_unfinished(),
    }
    let action = ctx.path("/connect/logout/confirm");
    let origin = ticket.post_logout_redirect_uri.as_deref().map(origin_of);
    let form = SignOutForm {
        action: &action,
        logout_request: &id,
    };
    let mut response = sign_out_pages(
        state,
        ctx,
        headers,
        ticket.client_id.as_deref(),
        ticket.post_logout_redirect_uri.as_deref(),
    )
    .await
    .sign_out_confirm(&form, origin.as_deref());
    if anonymous {
        set_cookie(&mut response, &spec.set(&cookie_value, ttl));
    }
    response
}

/// `POST I/connect/logout/confirm` (spec 09b → Sign-out confirmation, C20). An unknown, used or
/// expired ticket, or a browser whose cookie does not hash to the ticket's binding (a cross-site
/// post carries no `SameSite=Lax` cookie), is the 400 error page and ends nothing. Otherwise the
/// ticket is taken at the revision read, then [`end`] runs for the browser's own cookie session
/// only (an anonymous cookie ends nothing), and both cookies are cleared. A KV or commit failure
/// is `503`; the ticket is spent, so the user starts again.
pub async fn confirm(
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
    let values = state.settings.platform();
    if body.len() > values.max_request_bytes() {
        return tenant_pages(&state, &ctx, &headers).await.sign_out_error(NOT_VALID);
    }
    let mut fields = pairs(&body);
    drop(body);
    let ticket = take_secret(&mut fields, "logout_request");
    drop(fields);
    let key = match ticket {
        Ok(Some(ticket)) if !ticket.expose().is_empty() => sign_out_key(ticket.expose()),
        _ => {
            return tenant_pages(&state, &ctx, &headers)
                .await
                .sign_out_error(CONFIRM_INVALID);
        }
    };
    let read = match state
        .kv
        .read::<SignOutTicket>(Bucket::Tickets, &key, state.clock.now())
        .await
    {
        Ok(Some(read)) if read.value.tenant_id == ctx.id() => read,
        Ok(_) => {
            return tenant_pages(&state, &ctx, &headers)
                .await
                .sign_out_error(CONFIRM_INVALID);
        }
        Err(_) => return tenant_pages(&state, &ctx, &headers).await.sign_out_unfinished(),
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let raw_cookie = session::read_cookie(&headers, &spec.name);
    if raw_cookie.as_deref().map(session::binding).as_deref() != Some(read.value.binding.as_str()) {
        return tenant_pages(&state, &ctx, &headers).await.sign_out_error(OTHER_BROWSER);
    }
    match state.kv.take(Bucket::Tickets, &key, read.revision).await {
        Ok(()) => {}
        Err(KvError::Conflict) => {
            return tenant_pages(&state, &ctx, &headers)
                .await
                .sign_out_error(CONFIRM_INVALID);
        }
        Err(_) => return tenant_pages(&state, &ctx, &headers).await.sign_out_unfinished(),
    }
    let ticket = read.value;
    let cookie = raw_cookie.as_deref().and_then(session::parse);
    if let Some(CookieValue::Session { user, .. }) = &cookie {
        let request = Request {
            user: *user,
            sid: None,
            client_id: ticket.client_id.clone(),
            redirect_uri: ticket.post_logout_redirect_uri.clone(),
            state: ticket.state.clone(),
            confirmed: true,
        };
        if let Err(error) = end(&state, &ctx, &request, cookie.as_ref()).await {
            tracing::warn!(tenant_id = %ctx.id(), user_id = %user, %error, "end-session did not finish");
            return sign_out_pages(
                &state,
                &ctx,
                &headers,
                ticket.client_id.as_deref(),
                ticket.post_logout_redirect_uri.as_deref(),
            )
            .await
            .sign_out_unfinished();
        }
    } else {
        // An anonymous cookie: no session to end.
        tracing::info!(
            target: "security",
            action = "end_session.completed",
            tenant_id = %ctx.id(),
            client_id = ticket.client_id.as_deref().unwrap_or_default(),
            grants = 0_usize,
            confirmed = true,
            "end-session completed"
        );
    }
    finished(
        &state,
        &ctx,
        &headers,
        &spec,
        ticket.post_logout_redirect_uri.as_deref(),
        ticket.state.as_deref(),
        true,
    )
    .await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::clients::{Client, PostLogoutRule, RedirectRule};
    use crate::keys::SigningKeys;
    use crate::keys::testing::jwk_set;
    use crate::testing::{Served, harness, lazy_db};

    const ISSUER: &str = "https://auth.test/acme";

    fn keys() -> SigningKeys {
        SigningKeys::from_jwk_set(&jwk_set()).unwrap()
    }

    fn id_token(keys: &SigningKeys, exp_offset: i64) -> (String, Uuid, Uuid) {
        let (sub, sid) = (Uuid::now_v7(), Uuid::now_v7());
        let now = jiff::Timestamp::now().as_second();
        let token = keys.sign(
            Typ::None,
            &json!({
                "iss": ISSUER, "sub": sub.to_string(), "aud": ["spa"], "azp": "spa",
                "iat": now - 3600, "exp": now + exp_offset, "sid": sid,
            }),
        );
        (token, sub, sid)
    }

    /// R10, Q19: an expired hint still names its user and session.
    #[test]
    fn expired_hint_is_accepted() {
        let keys = keys();
        let (token, sub, sid) = id_token(&keys, -60);
        let hint = verify_hint(&keys, ISSUER, &token).unwrap();
        assert_eq!((hint.sub, hint.sid), (sub, Some(sid)));
        assert_eq!(hint.aud, ["spa"]);
        assert_eq!(hint.azp.as_deref(), Some("spa"));
        assert!(
            verify_hint(&keys, "https://auth.test/other", &token).is_none(),
            "another issuer"
        );
    }

    /// R10: a changed signature or payload is refused.
    #[test]
    fn modified_hint_is_refused() {
        let keys = keys();
        let (token, ..) = id_token(&keys, 600);
        let (head, rest) = token.split_once('.').unwrap();
        let (body, signature) = rest.split_once('.').unwrap();
        let flipped = format!(
            "{head}.{body}.{}{}",
            &signature[..signature.len() - 2],
            if signature.ends_with("AA") { "BB" } else { "AA" }
        );
        assert!(verify_hint(&keys, ISSUER, &flipped).is_none());
        let other_body =
            crate::util::b64url(br#"{"iss":"https://auth.test/acme","sub":"00000000-0000-0000-0000-000000000001"}"#);
        assert!(verify_hint(&keys, ISSUER, &format!("{head}.{other_body}.{signature}")).is_none());
        assert!(verify_hint(&keys, ISSUER, "not.a.token").is_none());
    }

    /// R10, Q19: an access token (`typ` `at+jwt`) is not a hint.
    #[test]
    fn access_token_hint_is_refused() {
        let keys = keys();
        let token = keys.sign(
            Typ::AccessToken,
            &json!({ "iss": ISSUER, "sub": Uuid::now_v7().to_string(), "aud": ["spa"] }),
        );
        assert!(verify_hint(&keys, ISSUER, &token).is_none());
    }

    fn client(rule: Option<PostLogoutRule>, post_logout: &[&str]) -> Client {
        let mut client: Client = serde_json::from_value(json!({
            "clientId": "spa", "name": "SPA", "type": "public", "redirectRule": RedirectRule::OriginTenantCallback,
            "redirectUris": ["https://app.test/acme/auth/callback"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
        }))
        .unwrap();
        client.post_logout_redirect_rule = rule;
        client.post_logout_redirect_uris = post_logout.iter().map(|u| (*u).to_owned()).collect();
        client
    }

    /// R11: `redirect-origin` takes any path and query on the origin of a redirect or
    /// post-logout URI, nothing on another origin.
    #[test]
    fn redirect_origin_rule() {
        let c = client(Some(PostLogoutRule::RedirectOrigin), &["https://bye.test/done"]);
        for ok in [
            "https://app.test/acme/login",
            "https://app.test/",
            "https://app.test",
            "https://app.test/x?y=1",
            "https://bye.test/elsewhere",
        ] {
            assert!(clients::post_logout_allowed(&c, ok), "{ok}");
        }
        for bad in [
            "https://evil.test/acme/login",
            "http://app.test/acme/login",
            "https://app.test:8443/",
            "https://app.test.evil.test/",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
    }

    /// R11: `exact` compares the raw strings; no rule refuses every URI (C8).
    #[test]
    fn exact_rule() {
        let c = client(Some(PostLogoutRule::Exact), &["https://app.test/bye"]);
        assert!(clients::post_logout_allowed(&c, "https://app.test/bye"));
        for bad in [
            "https://app.test/bye/",
            "https://app.test/bye?x=1",
            "https://app.test/acme/login",
            "https://app.test/Bye",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
        let none = client(None, &["https://app.test/bye"]);
        assert!(!clients::post_logout_allowed(&none, "https://app.test/bye"));
        assert!(!clients::post_logout_allowed(
            &none,
            "https://app.test/acme/auth/callback"
        ));
    }

    /// R11: absolute `http(s)` only, with no userinfo and no fragment.
    #[test]
    fn refuses_userinfo_fragment_and_relative() {
        let c = client(Some(PostLogoutRule::RedirectOrigin), &[]);
        for bad in [
            "https://user@app.test/",
            "https://user:pw@app.test/",
            "https://app.test/#x",
            "https://app.test/acme#",
            "/acme/login",
            "//app.test/acme",
            "app.test/acme",
            "javascript:alert(1)",
            "ftp://app.test/",
            "",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
    }

    /// Finding 16: 09a's refusal list, refused rather than normalized.
    #[test]
    fn refuses_ambiguous_spellings() {
        let c = client(Some(PostLogoutRule::RedirectOrigin), &[]);
        for bad in [
            "HTTPS://app.test/",
            "https://APP.test/",
            "https://app.test:443/",
            "https://app.test./",
            "https://app.test\\@evil.test/",
            "https://app.test/a%2Fb",
            "https://app.test/a%5cb",
            "https://app.test/a/../b",
            "https://app.test/./b",
            "https://app.test/a/%2e%2e/b",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
    }

    /// C6, finding 12: another user's session cookie is kept (no `Set-Cookie`); this user's and
    /// an anonymous one are cleared; with no cookie nothing is set.
    #[test]
    fn cookie_session_of_another_user_is_kept() {
        let (me, other) = (Uuid::now_v7(), Uuid::now_v7());
        let id = crate::util::random_token();
        assert!(!clears_cookies(
            Some(&CookieValue::Session {
                user: other,
                id: id.clone()
            }),
            me
        ));
        assert!(clears_cookies(
            Some(&CookieValue::Session {
                user: me,
                id: id.clone()
            }),
            me
        ));
        assert!(clears_cookies(Some(&CookieValue::Anonymous(id)), me));
        assert!(!clears_cookies(None, me));
    }

    /// R10, R11, C7: every refusal is the 400 "Sign-out error" page with no `Location`, decided
    /// before any effect (the pool here never connects). A missing hint is no longer one (P4,
    /// C20) unless its post-logout URI has no `client_id`.
    #[tokio::test]
    async fn errors_are_pages_never_redirects() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let now = jiff::Timestamp::now().as_second();
        let issuer = format!("{}/acme", crate::testing::ISSUER_BASE);
        let sub = Uuid::now_v7().to_string();
        let hint = h.state.keys.sign(
            Typ::None,
            &json!({ "iss": issuer, "sub": sub, "aud": ["kelta-platform"], "azp": "kelta-platform",
                     "iat": now, "exp": now + 600, "sid": Uuid::now_v7() }),
        );
        let cli_hint = h.state.keys.sign(
            Typ::None,
            &json!({ "iss": issuer, "sub": sub, "aud": ["kelta-cli"], "azp": "kelta-cli",
                     "iat": now, "exp": now + 600 }),
        );
        let access = h.state.keys.sign(
            Typ::AccessToken,
            &json!({ "iss": issuer, "sub": sub, "aud": ["kelta-platform"], "iat": now, "exp": now + 600 }),
        );
        let target = "http://localhost:5173/acme/login";
        let query = |pairs: &[(&str, &str)]| {
            form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish()
        };
        let cases: Vec<(&str, String)> = vec![
            // P4: without a hint a post-logout URI needs a client_id (C20).
            ("no hint, no client_id", query(&[("post_logout_redirect_uri", target)])),
            (
                "access token",
                query(&[("id_token_hint", &access), ("post_logout_redirect_uri", target)]),
            ),
            (
                "garbage",
                query(&[("id_token_hint", "x.y.z"), ("post_logout_redirect_uri", target)]),
            ),
            (
                "client not in aud",
                query(&[
                    ("id_token_hint", &hint),
                    ("client_id", "kelta-cli"),
                    ("post_logout_redirect_uri", target),
                ]),
            ),
            (
                "repeated",
                query(&[("id_token_hint", &hint), ("state", "a"), ("state", "b")]),
            ),
            (
                "another origin",
                query(&[
                    ("id_token_hint", &hint),
                    ("post_logout_redirect_uri", "https://evil.test/acme/login"),
                ]),
            ),
            (
                "no rule",
                query(&[
                    ("id_token_hint", &cli_hint),
                    ("post_logout_redirect_uri", "http://127.0.0.1:8400/acme/auth/callback"),
                ]),
            ),
            (
                "too large",
                query(&[("id_token_hint", &hint), ("state", &"s".repeat(70_000))]),
            ),
        ];
        for (name, q) in &cases {
            for method in ["GET", "POST"] {
                if *name == "too large" && method == "GET" {
                    // The edge's assertion signs the path and query: no header can carry this one.
                    continue;
                }
                let (status, headers, body) = if method == "GET" {
                    h.call(&served, tenant, "GET", &format!("/acme/connect/logout?{q}"), None)
                        .await
                } else {
                    h.call(
                        &served,
                        tenant,
                        "POST",
                        "/acme/connect/logout",
                        Some(("application/x-www-form-urlencoded", q.clone())),
                    )
                    .await
                };
                assert_eq!(status, 400, "{name} {method}: {body}");
                assert!(headers.get("location").is_none(), "{name} {method}");
                assert!(headers.get("set-cookie").is_none(), "{name} {method}");
                assert!(body.contains("<title>Tenant acme</title>"), "{name} {method}");
                assert!(body.contains(r#"<p id="error">"#), "{name} {method}");
                assert!(
                    !body.contains(&hint) && !body.contains(&access),
                    "no request value on the page"
                );
            }
        }
        served.stop().await;
    }

    /// A case of a table test: its name or method, its parameters, and what it expects.
    type Case<'a> = (&'a str, Vec<(&'a str, &'a str)>, Key);

    fn encoded(pairs: &[(&str, &str)]) -> String {
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish()
    }

    fn set_cookies(headers: &axum::http::HeaderMap) -> Vec<String> {
        headers
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect()
    }

    /// The hidden `logout_request` of a confirmation page.
    fn ticket_of(body: &str) -> String {
        let marker = r#"name="logout_request" value=""#;
        let start = body.find(marker).unwrap() + marker.len();
        body[start..start + body[start..].find('"').unwrap()].to_owned()
    }

    /// End-session of `slug` by `method`, with `cookie` (`name=value`) when given.
    async fn end_session(
        h: &crate::testing::Harness,
        served: &Served,
        tenant: Uuid,
        method: &str,
        pairs: &[(&str, &str)],
        cookie: Option<&str>,
    ) -> (u16, axum::http::HeaderMap, String) {
        let headers: Vec<(&str, String)> = cookie.map(|c| ("cookie", c.to_owned())).into_iter().collect();
        if method == "GET" {
            let path = format!("/acme/connect/logout?{}", encoded(pairs));
            h.call_with(served, tenant, "GET", &path, &headers, None).await
        } else {
            let body = ("application/x-www-form-urlencoded", encoded(pairs));
            h.call_with(served, tenant, "POST", "/acme/connect/logout", &headers, Some(body))
                .await
        }
    }

    /// `POST <slug>/connect/logout/confirm` with `body`, and `cookie` when given.
    async fn confirm_with(
        h: &crate::testing::Harness,
        served: &Served,
        (tenant, slug): (Uuid, &str),
        body: String,
        cookie: Option<&str>,
    ) -> (u16, axum::http::HeaderMap, String) {
        let headers: Vec<(&str, String)> = cookie.map(|c| ("cookie", c.to_owned())).into_iter().collect();
        let path = format!("/{slug}/connect/logout/confirm");
        let body = ("application/x-www-form-urlencoded", body);
        h.call_with(served, tenant, "POST", &path, &headers, Some(body)).await
    }

    fn assert_error_page(answer: &(u16, axum::http::HeaderMap, String), text: Key, name: &str, tenant_name: &str) {
        let text = text.en();
        let (status, headers, body) = answer;
        assert_eq!(*status, 400, "{name}: {body}");
        assert!(headers.get("location").is_none(), "{name}");
        assert!(headers.get("set-cookie").is_none(), "{name}");
        assert!(body.contains(&format!("<title>{tenant_name}</title>")), "{name}");
        assert!(body.contains(&format!(r#"<p id="error">{text}</p>"#)), "{name}: {body}");
    }

    /// P4, C20: without a hint, end-session answers the confirmation: `200`, its title and
    /// question, one form posting the ticket to `I/connect/logout/confirm` and no cancel control.
    /// It carries 09a's security headers with `form-action 'self'` (plus the checked post-logout
    /// URI's origin when the confirmation redirects there, finding 15) and `frame-ancestors
    /// 'none'`. No request value reaches the page; the ticket keeps them, under `l.<sha256>`. A
    /// browser without the tenant's cookie gets an anonymous id for the ticket's lifetime.
    #[tokio::test]
    async fn confirmation_page_headers() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let target = "http://localhost:5173/acme/login";
        let state_marker = "marker-state-0909";
        let ttl = h.state.settings.platform().pending_ttl().as_secs();
        type CspCase<'a> = (&'a str, Vec<(&'a str, &'a str)>, &'a str);
        let cases: [CspCase<'_>; 3] = [
            ("GET", vec![], "form-action 'self'"),
            ("POST", vec![("state", state_marker)], "form-action 'self'"),
            (
                "GET",
                vec![
                    ("client_id", "kelta-platform"),
                    ("post_logout_redirect_uri", target),
                    ("state", state_marker),
                    ("ui_locales", "en"),
                    ("logout_hint", "ada"),
                ],
                "form-action 'self' http://localhost:5173",
            ),
        ];
        for (n, (method, pairs, form_action)) in cases.iter().enumerate() {
            let (status, headers, body) = end_session(&h, &served, tenant, method, pairs, None).await;
            assert_eq!(status, 200, "{method} {pairs:?}: {body}");
            let csp = headers["content-security-policy"].to_str().unwrap();
            assert!(csp.starts_with("default-src 'none';"), "{csp}");
            assert!(csp.ends_with(form_action), "{csp}");
            assert!(
                csp.contains("frame-ancestors 'none'") && csp.contains("base-uri 'none'"),
                "{csp}"
            );
            assert!(csp.contains("script-src 'none'"), "{csp}");
            assert_eq!(headers["x-content-type-options"], "nosniff");
            assert_eq!(headers["referrer-policy"], "no-referrer");
            assert_eq!(headers["cache-control"], "no-store");
            assert!(headers.get("location").is_none());
            for needle in [
                "<title>Tenant acme</title>",
                r#"<p id="message">Do you want to sign out?</p>"#,
                r#"<form method="post" action="&#x2f;acme&#x2f;connect&#x2f;logout&#x2f;confirm">"#,
                r#"<input type="hidden" name="logout_request" value=""#,
                r#"<button id="submit" type="submit" class="btn-primary">Sign out</button>"#,
            ] {
                assert!(body.contains(needle), "missing {needle}: {body}");
            }
            assert_eq!(body.matches("<form").count(), 1);
            assert_eq!(body.matches("<button").count(), 1, "no cancel control");
            assert!(!body.contains(state_marker) && !body.contains("localhost"), "{body}");

            let cookies = set_cookies(&headers);
            assert_eq!(cookies.len(), 1, "{cookies:?}");
            let (pair, attributes) = cookies[0].split_once(';').unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            assert_eq!(name, format!("__Host-kelta_auth_session-{tenant}"));
            assert!(
                matches!(session::parse(value), Some(CookieValue::Anonymous(_))),
                "{value}"
            );
            assert!(attributes.contains(&format!("Max-Age={ttl};")), "{attributes}");

            assert_eq!(h.kv.len(Bucket::Tickets), n + 1);
            let stored = h
                .state
                .kv
                .read::<SignOutTicket>(Bucket::Tickets, &sign_out_key(&ticket_of(&body)), h.state.clock.now())
                .await
                .unwrap()
                .unwrap()
                .value;
            assert_eq!(stored.tenant_id, tenant);
            assert_eq!(stored.binding, session::binding(value));
            let param = |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned());
            assert_eq!(stored.client_id, param("client_id"));
            assert_eq!(stored.post_logout_redirect_uri, param("post_logout_redirect_uri"));
            assert_eq!(stored.state, param("state"));
        }
        served.stop().await;
    }

    /// P4, C20: only the browser the page was answered to may confirm. No cookie (a cross-site
    /// post carries no `SameSite=Lax` cookie), another browser's cookie, an unknown ticket and
    /// another tenant's issuer are the 400 error page and spend nothing. The right cookie signs
    /// out (an anonymous one ends nothing) and clears both cookies; the ticket is single use. A
    /// browser that already has an anonymous id keeps it.
    #[tokio::test]
    async fn confirm_needs_the_browser_binding() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let beta = h.tenant("beta").await;
        let served = Served::start(h.state.clone()).await;
        let acme = (tenant, "acme");
        let name = format!("__Host-kelta_auth_session-{tenant}");
        let (status, headers, body) = end_session(&h, &served, tenant, "GET", &[], None).await;
        assert_eq!(status, 200, "{body}");
        let cookie = set_cookies(&headers)[0].split(';').next().unwrap().to_owned();
        let ticket = ticket_of(&body);
        let posted = || encoded(&[("logout_request", ticket.as_str())]);

        let other = format!("{name}={}", crate::util::random_token());
        for (case, answer, text, title) in [
            (
                "no cookie",
                confirm_with(&h, &served, acme, posted(), None).await,
                OTHER_BROWSER,
                "Tenant acme",
            ),
            (
                "another browser",
                confirm_with(&h, &served, acme, posted(), Some(&other)).await,
                OTHER_BROWSER,
                "Tenant acme",
            ),
            (
                "unknown ticket",
                confirm_with(
                    &h,
                    &served,
                    acme,
                    encoded(&[("logout_request", &crate::util::random_token())]),
                    Some(&cookie),
                )
                .await,
                CONFIRM_INVALID,
                "Tenant acme",
            ),
            (
                "no ticket",
                confirm_with(&h, &served, acme, String::new(), Some(&cookie)).await,
                CONFIRM_INVALID,
                "Tenant acme",
            ),
            (
                "repeated",
                confirm_with(
                    &h,
                    &served,
                    acme,
                    encoded(&[("logout_request", ticket.as_str()), ("logout_request", "x")]),
                    Some(&cookie),
                )
                .await,
                CONFIRM_INVALID,
                "Tenant acme",
            ),
            (
                "another tenant",
                confirm_with(&h, &served, (beta, "beta"), posted(), Some(&cookie)).await,
                CONFIRM_INVALID,
                "Tenant beta",
            ),
        ] {
            assert_error_page(&answer, text, case, title);
            assert!(!answer.2.contains(&ticket), "{case}: no request value on the page");
        }
        assert_eq!(h.kv.len(Bucket::Tickets), 1, "nothing spent");

        let (status, headers, body) = confirm_with(&h, &served, acme, posted(), Some(&cookie)).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("<title>Tenant acme</title>"));
        let cleared = set_cookies(&headers);
        assert_eq!(cleared.len(), 2, "{cleared:?}");
        assert!(cleared[0].starts_with(&format!("{name}=;")) && cleared[0].contains("Max-Age=0"));
        assert!(cleared[1].starts_with("__Secure-kn_rt=;") && cleared[1].contains("Max-Age=0"));
        assert_eq!(h.kv.len(Bucket::Tickets), 0);
        let again = confirm_with(&h, &served, acme, posted(), Some(&cookie)).await;
        assert_error_page(&again, CONFIRM_INVALID, "spent", "Tenant acme");

        // A browser with an anonymous id keeps it: the ticket binds that id, set again for the
        // ticket's lifetime.
        let (status, headers, body) = end_session(&h, &served, tenant, "POST", &[], Some(&cookie)).await;
        assert_eq!(status, 200, "{body}");
        let set = set_cookies(&headers);
        assert_eq!(set.len(), 1);
        assert!(set[0].starts_with(&format!("{cookie};")), "{set:?}");
        let ticket = ticket_of(&body);
        let (status, ..) = confirm_with(
            &h,
            &served,
            acme,
            encoded(&[("logout_request", &ticket)]),
            Some(&cookie),
        )
        .await;
        assert_eq!(status, 200);
        served.stop().await;
    }

    /// P4, C20 (RP-Initiated Logout §3): without a hint, a post-logout URI needs a `client_id` of
    /// a client whose post-logout rule allows it. Each refusal is the 400 page, stores no ticket
    /// and sets no cookie. A `client_id` alone is not checked. An allowed URI is where the
    /// confirmation returns, with `state`.
    #[tokio::test]
    async fn post_logout_uri_without_hint_needs_client_id() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let target = "http://localhost:5173/acme/login";
        let refused: [Case<'_>; 4] = [
            ("no client_id", vec![("post_logout_redirect_uri", target)], NO_CLIENT),
            (
                "unknown client",
                vec![("client_id", "nobody"), ("post_logout_redirect_uri", target)],
                BAD_REDIRECT,
            ),
            (
                "no rule",
                vec![
                    ("client_id", "kelta-cli"),
                    ("post_logout_redirect_uri", "http://127.0.0.1:8400/acme/auth/callback"),
                ],
                BAD_REDIRECT,
            ),
            (
                "another origin",
                vec![
                    ("client_id", "kelta-platform"),
                    ("post_logout_redirect_uri", "https://evil.test/acme/login"),
                    ("state", "s1"),
                ],
                BAD_REDIRECT,
            ),
        ];
        for (case, pairs, text) in &refused {
            for method in ["GET", "POST"] {
                let answer = end_session(&h, &served, tenant, method, pairs, None).await;
                assert_error_page(&answer, *text, &format!("{case} {method}"), "Tenant acme");
            }
        }
        assert_eq!(h.kv.len(Bucket::Tickets), 0, "no ticket for a refusal");

        let (status, _, body) = end_session(&h, &served, tenant, "GET", &[("client_id", "nobody")], None).await;
        assert_eq!(status, 200, "a client_id alone is not checked: {body}");
        assert!(body.contains("Do you want to sign out?"));

        let pairs = [
            ("client_id", "kelta-platform"),
            ("post_logout_redirect_uri", target),
            ("state", "s1"),
        ];
        let (status, headers, body) = end_session(&h, &served, tenant, "POST", &pairs, None).await;
        assert_eq!(status, 200, "{body}");
        let cookie = set_cookies(&headers)[0].split(';').next().unwrap().to_owned();
        let posted = encoded(&[("logout_request", &ticket_of(&body))]);
        let (status, headers, body) = confirm_with(&h, &served, (tenant, "acme"), posted, Some(&cookie)).await;
        assert_eq!(status, 302, "{body}");
        assert_eq!(headers["location"], format!("{target}?state=s1"));
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(set_cookies(&headers).len(), 2, "both cookies cleared");
        served.stop().await;
    }
}
