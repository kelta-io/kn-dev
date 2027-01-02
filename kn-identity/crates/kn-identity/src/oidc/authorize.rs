//! The authorization endpoint (spec p1/09a → Authorization endpoint), checks in spike e's
//! order: 0 the request size, 1 the client and its redirect URI (a `400` page until both hold),
//! 2 every other parameter (a redirect with `error`, `state` and `iss`), 3 the session.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use uuid::Uuid;

use super::claims::Subject;
use super::{Grant, PENDING_OVERHEAD_BYTES, Pending, pending_key};
use crate::clients::{self, Client};
use crate::core_client::{CoreError, Principal};
use crate::keys::Typ;
use crate::pages::copy::Key;
use crate::pages::read::tenant_pages;
use crate::session::{self, CookieSpec, CookieValue, Session};
use crate::settings::Values;
use crate::store::kv::{Bucket, KvError};
use crate::store::sql;
use crate::util::random_token;
use crate::web::{AppState, Identity, TenantCtx, found, pairs, resolve, set_cookie, single};

/// `prompt`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    /// `none`.
    pub none: bool,
    /// `login`: show the form.
    pub login: bool,
    /// `select_account`: the picker after the session or the sign-in (kn-dev spec p9/02 R11 (a),
    /// C11).
    pub select_account: bool,
    /// `consent`: the consent step asks even when the user approved before (kn-dev spec p5/09
    /// C3); ignored for a client that never asks.
    pub consent: bool,
}

/// A checked authorization request.
#[derive(Clone, Debug)]
pub struct AuthRequest {
    /// The client.
    pub client: Client,
    /// What it grants.
    pub grant: Grant,
    /// `prompt`.
    pub prompt: Prompt,
    /// `max_age`.
    pub max_age: Option<u64>,
    /// `id_token_hint`.
    pub id_token_hint: Option<String>,
    /// `login_hint`.
    pub login_hint: Option<String>,
}

/// Why a request was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// Steps 0 and 1: the "Sign-in error" page, status `400`.
    Page(Key),
    /// Step 2: a redirect with `error`, `error_description`, `state` and `iss`.
    Redirect {
        /// The checked redirect URI.
        redirect_uri: String,
        /// `state`, when one was sent once.
        state: Option<String>,
        /// The RFC 6749 error.
        error: &'static str,
        /// Its description.
        description: &'static str,
    },
}

pub(crate) const NOT_VALID: Key = Key("module.kn-identity.sign-in.request-invalid");

/// `redirect_uri` plus `params` in its query.
pub fn redirect_with(redirect_uri: &str, params: &[(&str, &str)]) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        query.append_pair(k, v);
    }
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    format!("{redirect_uri}{sep}{}", query.finish())
}

fn is_challenge(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether a `claims` parameter is well formed: a JSON object whose `id_token` and `userinfo`
/// members, when present, are objects. The parameter is not supported (Claims, Craig
/// 2026-11-01: `claims_parameter_supported: false`), so a well-formed one is ignored; a malformed
/// one is still `invalid_request` (step 2).
fn claims_well_formed(raw: &str) -> bool {
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    ["id_token", "userinfo"]
        .iter()
        .all(|member| object.get(*member).is_none_or(Value::is_object))
}

/// Steps 1 and 2: the request of `pairs` for tenant `slug`, for a platform client.
pub fn check(pairs: &[(String, String)], slug: &str, values: &Values) -> Result<AuthRequest, AuthError> {
    check_with(pairs, slug, values, &|_| None, &|_| None)
}

/// Steps 1 and 2: the request of `pairs` for tenant `slug`. `apps` resolves a `client_id` that is
/// not in `identity.clients` to one of the tenant's active connected apps (kn-dev spec p5/08 C9).
/// `hosts` answers the host node of an `ACTIVE` custom host of the issuer's tenant (kn-dev spec
/// p9/10 R27): a first-party `origin-tenant-callback` client may redirect to
/// `https://<host>/auth/callback` on one, and the grant keeps its node as `host_node` (R29). Such a
/// client may also redirect to the platform's own address (kn-dev spec ops/dev-quickstart C3).
pub fn check_with(
    pairs: &[(String, String)],
    slug: &str,
    values: &Values,
    apps: &dyn Fn(&str) -> Option<Client>,
    hosts: &dyn Fn(&str) -> Option<Uuid>,
) -> Result<AuthRequest, AuthError> {
    let page = |_| AuthError::Page(NOT_VALID);
    let client_id = single(pairs, "client_id").map_err(page)?.filter(|v| !v.is_empty());
    let redirect_uri = single(pairs, "redirect_uri").map_err(page)?.filter(|v| !v.is_empty());
    let (Some(client_id), Some(redirect_uri)) = (client_id, redirect_uri) else {
        return Err(AuthError::Page(NOT_VALID));
    };
    let Some(client) = values.client(client_id).or_else(|| apps(client_id)) else {
        return Err(AuthError::Page(NOT_VALID));
    };
    // Kn-dev spec p9/10 R27: a custom host's callback is judged before the client's own rule,
    // which can never match it (the shell's own callback carries the slug).
    let host_node = super::redirect::callback_node(&client, redirect_uri, hosts);
    if host_node.is_none()
        && !super::redirect::platform_callback(&client, slug, redirect_uri, values.platform_origin().as_deref())
        && !clients::redirect_allowed_in(&client, slug, redirect_uri, &values.native_schemes())
    {
        return Err(AuthError::Page(NOT_VALID));
    }

    // Step 2: every error from here on redirects, except a URL client's: only its document's
    // anonymous publisher vouches for its redirect URI, so each is the error page (kn-dev spec
    // p8/07 C11).
    let url_client = client.url.is_some();
    let mut state = None;
    let fail = |state: &Option<String>, error: &'static str, description: &'static str| {
        if url_client {
            AuthError::Page(NOT_VALID)
        } else {
            AuthError::Redirect {
                redirect_uri: redirect_uri.to_owned(),
                state: state.clone(),
                error,
                description,
            }
        }
    };
    let names: BTreeSet<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    if let Ok(Some(s)) = single(pairs, "state") {
        state = Some(s.to_owned());
    }
    for name in names.iter().filter(|n| **n != "resource") {
        if single(pairs, name).is_err() {
            return Err(fail(&state, "invalid_request", "A parameter is repeated."));
        }
    }
    let get = |name: &str| single(pairs, name).ok().flatten();
    if names.contains("request") {
        return Err(fail(
            &state,
            "request_not_supported",
            "Request objects are not supported.",
        ));
    }
    if names.contains("request_uri") {
        return Err(fail(
            &state,
            "request_uri_not_supported",
            "Request URIs are not supported.",
        ));
    }
    match get("response_type") {
        None | Some("") => return Err(fail(&state, "invalid_request", "response_type is required.")),
        Some("code") => {}
        Some(_) => {
            return Err(fail(
                &state,
                "unsupported_response_type",
                "Only response_type=code is supported.",
            ));
        }
    }
    if get("response_mode").is_some_and(|m| m != "query") {
        return Err(fail(
            &state,
            "invalid_request",
            "Only response_mode=query is supported.",
        ));
    }
    // Kn-dev spec p8/07 C11 step 2: `resource` (RFC 8707), at most once, normalized (C2): only a
    // URL client asks for one, and it must.
    let asked: Vec<&str> = pairs
        .iter()
        .filter(|(k, _)| k == "resource")
        .map(|(_, v)| v.as_str())
        .collect();
    if asked.len() > 1 {
        return Err(fail(&state, "invalid_target", "resource must be sent once."));
    }
    let resource = asked
        .first()
        .map(|r| kn_routes::module::normalize_resource(r).to_owned());
    match &resource {
        Some(_) if !url_client => {
            return Err(fail(&state, "invalid_target", "This client cannot ask for a resource."));
        }
        None if url_client => return Err(AuthError::Page(NOT_VALID)),
        Some(r) if !values.resource_shape_ok(slug, r) => {
            return Err(fail(
                &state,
                "invalid_target",
                "The resource is not one of this tenant's.",
            ));
        }
        _ => {}
    }
    // Kn-dev spec p8/07 C11 (amendment 2026-12-03): a request with `resource` (a URL client's)
    // ignores `scope`: never checked, stored, shown or granted. A resource token carries no scope
    // and its route's permission is the only gate, so a requested scope could widen nothing.
    let mut scope: Vec<String> = Vec::new();
    if resource.is_none() {
        let scope_text = get("scope").unwrap_or_default();
        for s in scope_text.split(' ').filter(|s| !s.is_empty()) {
            if !scope.iter().any(|x| x == s) {
                scope.push(s.to_owned());
            }
        }
        if !scope.iter().any(|s| s == "openid") || scope.iter().any(|s| !client.scopes.contains(s)) {
            return Err(fail(
                &state,
                "invalid_scope",
                "The scope must hold openid and only the client's scopes.",
            ));
        }
    }
    let challenge = get("code_challenge");
    let method = get("code_challenge_method");
    match (challenge, method) {
        (Some(_), None) => {
            return Err(fail(&state, "invalid_request", "code_challenge_method must be S256."));
        }
        (_, Some(m)) if m != "S256" => {
            return Err(fail(&state, "invalid_request", "code_challenge_method must be S256."));
        }
        (None, _) if client.require_pkce => {
            return Err(fail(&state, "invalid_request", "A code_challenge is required."));
        }
        _ => {}
    }
    if get("claims").is_some_and(|raw| !claims_well_formed(raw)) {
        return Err(fail(&state, "invalid_request", "The claims parameter is not valid."));
    }
    if challenge.is_some_and(|c| !is_challenge(c)) {
        return Err(fail(
            &state,
            "invalid_request",
            "code_challenge must be 43 base64url characters.",
        ));
    }
    // kn-dev spec p8/03 R4: a DPoP client names its key.
    let dpop_jkt = get("dpop_jkt");
    if client.require_dpop && !dpop_jkt.is_some_and(super::dpop::is_jkt) {
        return Err(fail(
            &state,
            "invalid_request",
            "dpop_jkt must be the 43-character thumbprint of the DPoP key.",
        ));
    }
    let limit = values.max_parameter_bytes();
    if pairs
        .iter()
        .any(|(k, v)| k != "claims" && k != "id_token_hint" && (v.len() > limit || k.len() > limit))
    {
        return Err(fail(&state, "invalid_request", "A parameter is too long."));
    }
    let mut prompt = Prompt::default();
    if let Some(raw) = get("prompt") {
        let values: Vec<&str> = raw.split(' ').filter(|s| !s.is_empty()).collect();
        for value in &values {
            match *value {
                "none" => prompt.none = true,
                "login" => prompt.login = true,
                "select_account" => prompt.select_account = true,
                "consent" => prompt.consent = true,
                _ => return Err(fail(&state, "invalid_request", "Unknown prompt value.")),
            }
        }
        if prompt.none && values.len() > 1 {
            return Err(fail(&state, "invalid_request", "prompt=none cannot be combined."));
        }
    }
    let max_age = match get("max_age") {
        None => None,
        Some(raw) => Some(
            raw.parse::<u64>()
                .map_err(|_| fail(&state, "invalid_request", "max_age is not a number."))?,
        ),
    };
    let acr_requested = get("acr_values").is_some_and(|v| v.split(' ').any(|a| a == "password"));
    Ok(AuthRequest {
        grant: Grant {
            client_id: client.client_id.clone(),
            redirect_uri: redirect_uri.to_owned(),
            scope,
            state,
            nonce: get("nonce").map(str::to_owned),
            code_challenge: challenge.map(str::to_owned),
            acr_requested,
            dpop_jkt: dpop_jkt.filter(|_| client.require_dpop).map(str::to_owned),
            resource,
            url_client: client.url.as_ref().map(|u| super::UrlSnapshot {
                client_name: u.name.clone(),
                host: u.host.clone(),
                title: String::new(),
            }),
            host_node,
            host_hint: None,
        },
        client,
        prompt,
        max_age,
        id_token_hint: get("id_token_hint").map(str::to_owned),
        login_hint: get("login_hint").map(str::to_owned),
    })
}

/// Kn-dev spec p9/10 R30 (b): the request's `kn_org_node` when the authorization has a host node
/// and the hint names it or a node below it (core's subtree of the host node, read once here);
/// otherwise `None`, and the host node brands the pages. A failed read is `None` too: the hint
/// only changes how a page looks, so the host's brand is the safe answer.
async fn host_hint(state: &Identity, tenant: Uuid, host_node: Option<Uuid>, raw: &str) -> Option<Uuid> {
    let host_node = host_node?;
    let hint = crate::pages::branding::hint(raw)?;
    if hint == host_node || host_node == tenant {
        return Some(hint);
    }
    match state.core.org_node_subtree(tenant, host_node).await {
        Ok(nodes) => nodes.iter().any(|n| n.id == hint).then_some(hint),
        Err(error) => {
            tracing::warn!(%error, "the host node's subtree could not be read; the host brands the request");
            None
        }
    }
}

/// The result of the user check (finding 3; spec 09b finding 2).
#[derive(Debug)]
pub enum UserCheck {
    /// The session's user may get a code; the snapshot comes from this principal.
    Ok(Box<Principal>),
    /// `404`, not `ACTIVE`, another `userType`, or a status change since the session began.
    Ended,
}

/// Reads the principal and decides whether `session` still stands for `user`.
pub async fn user_check(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    session: &Session,
) -> Result<UserCheck, CoreError> {
    let principal = match state.core.principal(ctx.id(), user).await {
        Ok(p) => p,
        Err(CoreError::NotFound) => return Ok(UserCheck::Ended),
        Err(e) => return Err(e),
    };
    let tenant_changed = state
        .tenants
        .by_id(ctx.id())
        .map_or(ctx.tenant.status_changed_at, |t| t.status_changed_at);
    if principal.status != "ACTIVE"
        || principal.user_type != session.user_type
        || session.created_at < principal.status_changed_at
        || session.created_at < tenant_changed
    {
        return Ok(UserCheck::Ended);
    }
    Ok(UserCheck::Ok(Box::new(principal)))
}

/// Purges `key`, a session of `user` that failed the user check, in a transaction of its own
/// under the user lock (`locking.md`). Only this rare branch of the authorization endpoint
/// opens a transaction; the session read and touch take no lock.
async fn purge_dead_session(state: &Identity, ctx: &TenantCtx, user: Uuid, key: &str) -> Result<(), ()> {
    let scope = ctx.scope().ok_or(())?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/authorize"))
        .await
        .map_err(drop)?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(drop)?;
    session::purge(&state.kv, &tx, &lock, key).await.map_err(drop)?;
    tx.commit().await.map_err(drop)
}

/// The token subject of a principal.
pub fn subject_of(principal: &Principal) -> Subject {
    Subject {
        user_id: principal.user_id,
        email: principal.email.clone(),
        profile_id: principal.profile_id,
        profile_name: principal.profile_name.clone(),
        user_type: principal.user_type.clone(),
        display_name: principal.name().to_owned(),
        email_verified: principal.email_verified,
        binding: None,
    }
}

/// `GET I/oauth2/authorize`.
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

/// `POST I/oauth2/authorize` (form body).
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

fn error_redirect(
    ctx: &TenantCtx,
    redirect_uri: &str,
    state: Option<&str>,
    error: &str,
    description: &str,
) -> Response {
    let mut params = vec![("error", error), ("error_description", description)];
    if let Some(s) = state {
        params.push(("state", s));
    }
    params.push(("iss", ctx.issuer.as_str()));
    found(&redirect_with(redirect_uri, &params))
}

/// Verifies an `id_token_hint` with the tenant's keys and issuer, expiry ignored: its `sub`.
fn hint_subject(state: &Identity, ctx: &TenantCtx, hint: &str) -> Option<Uuid> {
    let claims = state.keys.verify(Typ::None, hint).ok()?;
    if claims.get("iss").and_then(Value::as_str) != Some(ctx.issuer.as_str()) {
        return None;
    }
    claims
        .get("sub")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// Why a URL client was refused before the request's checks.
enum UrlRefusal {
    /// The error page.
    Page,
    /// The settings could not be read.
    Unavailable,
}

/// Kn-dev spec p8/07 C7–C9: the URL client `client_id` at `ctx`'s issuer: the tenant's setting
/// and both host lists, then its document through the per-replica cache and fetcher.
async fn resolve_url_client(state: &Identity, ctx: &TenantCtx, client_id: &str) -> Result<Client, UrlRefusal> {
    let tenant = ctx.tenant_id().ok_or(UrlRefusal::Unavailable)?;
    let values = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|_| UrlRefusal::Unavailable)?;
    let platform = state.settings.platform();
    let knobs = platform.document_fetch();
    let policy = platform.document_egress_policy(&knobs.private_hosts);
    state
        .client_documents
        .client(
            client_id,
            values.url_clients_enabled(),
            &platform.url_client_hosts(),
            &values.url_client_hosts(),
            &knobs,
            policy,
            values.resource_token_ttl(),
        )
        .await
        .map_err(|_| UrlRefusal::Page)
}

async fn run(state: &Identity, slug: &str, method: &Method, uri: &Uri, headers: &HeaderMap, raw: &str) -> Response {
    let ctx = match resolve(state, headers, method, uri, slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let values = state.settings.platform();
    // Step 0.
    if raw.len() > values.max_request_bytes() {
        return tenant_pages(state, &ctx, headers).await.sign_in_error(NOT_VALID);
    }
    let tenant = ctx.id();
    let raw_pairs = pairs(raw);
    // Kn-dev spec p8/07 C7, C8: a URL client is never looked up in `identity.clients` or among
    // connected apps; its document is fetched (or read from the cache) here, before any other
    // check, and every refusal is the error page.
    let url_client = match single(&raw_pairs, "client_id") {
        Ok(Some(id)) if clients::url::is_url_client(id) => match resolve_url_client(state, &ctx, id).await {
            Ok(client) => Some(client),
            Err(UrlRefusal::Page) => return tenant_pages(state, &ctx, headers).await.sign_in_error(NOT_VALID),
            Err(UrlRefusal::Unavailable) => return tenant_pages(state, &ctx, headers).await.unavailable(),
        },
        _ => None,
    };
    let apps = |id: &str| {
        if clients::url::is_url_client(id) {
            url_client.clone().filter(|c| c.client_id == id)
        } else {
            state.connected_apps.client(tenant, id)
        }
    };
    let hosts = |host: &str| state.hosts.node_of(tenant, host);
    let mut request = match check_with(&raw_pairs, &ctx.tenant.slug, &values, &apps, &hosts) {
        Ok(request) => request,
        Err(AuthError::Page(message)) => return tenant_pages(state, &ctx, headers).await.sign_in_error(message),
        Err(AuthError::Redirect {
            redirect_uri,
            state: s,
            error,
            description,
        }) => return error_redirect(&ctx, &redirect_uri, s.as_deref(), error, description),
    };
    request.grant.host_hint = host_hint(state, tenant, request.grant.host_node, raw).await;
    let spec = CookieSpec::new(
        &values.cookie_name(),
        ctx.id(),
        state.issuer.is_secure(),
        values.same_site(),
    );
    let cookie = session::read_cookie(headers, &spec.name);
    let now = state.clock.now();

    // Step 3: the session.
    let wants_form = request.prompt.login || request.max_age == Some(0);
    if let Some(CookieValue::Session { user, id }) = cookie.as_deref().and_then(session::parse)
        && !wants_form
    {
        let key = session::session_key(ctx.id(), user, &id);
        // The tenant's idle limit, read when the session is used (spec 09b finding 22).
        let Some(tenant_id) = ctx.tenant_id() else {
            return tenant_pages(state, &ctx, headers).await.unavailable();
        };
        let idle = match state.settings.tenant(tenant_id).await {
            Ok(values) => values.session_idle(),
            Err(_) => return tenant_pages(state, &ctx, headers).await.unavailable(),
        };
        let read = match session::read(&state.kv, &key, now, idle).await {
            Ok(read) => read,
            Err(_) => return tenant_pages(state, &ctx, headers).await.unavailable(),
        };
        if let Some(read) = read {
            let fresh = request.max_age.is_none_or(|max| {
                now.duration_since(read.value.auth_time).as_secs() <= i64::try_from(max).unwrap_or(i64::MAX)
            });
            let hint_matches = request
                .id_token_hint
                .as_deref()
                .is_none_or(|hint| hint_subject(state, &ctx, hint) == Some(user));
            if fresh && !hint_matches && request.prompt.none {
                if request.client.url.is_some() {
                    return tenant_pages(state, &ctx, headers).await.sign_in_error(NOT_VALID);
                }
                return error_redirect(
                    &ctx,
                    &request.grant.redirect_uri,
                    request.grant.state.as_deref(),
                    "login_required",
                    "The hint names another user.",
                );
            }
            if fresh && hint_matches {
                match user_check(state, &ctx, user, &read.value).await {
                    Err(_) => return tenant_pages(state, &ctx, headers).await.unavailable(),
                    Ok(UserCheck::Ended) => {
                        if purge_dead_session(state, &ctx, user, &key).await.is_err() {
                            return tenant_pages(state, &ctx, headers).await.unavailable();
                        }
                    }
                    Ok(UserCheck::Ok(principal)) => {
                        // The throttled touch (spec 09b → Touch); a key gone meanwhile is no
                        // session.
                        match session::touch(&state.kv, &key, read, now, idle).await {
                            Err(_) => return tenant_pages(state, &ctx, headers).await.unavailable(),
                            Ok(None) => {}
                            Ok(Some(session)) => {
                                let cookie_value = cookie.as_deref().unwrap_or_default();
                                let authorize_url = format!("{}?{raw}", ctx.path("/oauth2/authorize"));
                                let input = crate::consent::StepInput {
                                    grant: &request.grant,
                                    prompt_none: request.prompt.none,
                                    prompt_consent: request.prompt.consent,
                                    max_age: request.max_age,
                                    session: &session,
                                    session_key: &key,
                                    cookie_value,
                                    select_account: request.prompt.select_account,
                                    pick: None,
                                    authorize_url: &authorize_url,
                                };
                                return match crate::consent::step(state, &ctx, subject_of(&principal), input).await {
                                    Ok(location) => found(&location),
                                    Err(crate::consent::StepError::UnknownClient) => {
                                        tenant_pages(state, &ctx, headers).await.sign_in_error(NOT_VALID)
                                    }
                                    Err(crate::consent::StepError::Unavailable) => {
                                        tenant_pages(state, &ctx, headers).await.unavailable()
                                    }
                                };
                            }
                        }
                    }
                }
            }
        }
    }
    if request.prompt.none {
        if request.client.url.is_some() {
            return tenant_pages(state, &ctx, headers).await.sign_in_error(NOT_VALID);
        }
        return error_redirect(
            &ctx,
            &request.grant.redirect_uri,
            request.grant.state.as_deref(),
            "login_required",
            "No session.",
        );
    }

    // The sign-in form: a pending request bound to this browser.
    let pending_ttl = values.pending_ttl();
    let (cookie_value, new_cookie) = match cookie.filter(|v| session::parse(v).is_some()) {
        Some(value) => (value, None),
        None => {
            let id = random_token();
            let set = spec.set(&id, pending_ttl);
            (id, Some(set))
        }
    };
    let id = random_token();
    // kn-dev spec p5/03 C5: a reset redeemed in this browser for this tenant resumes here.
    let binding = session::binding(&cookie_value);
    let reset_login = match new_cookie {
        None => crate::recovery::take_notice(state, &ctx, &binding).await,
        Some(_) => None,
    };
    let pending = Pending {
        tenant_id: ctx.id(),
        grant: request.grant.clone(),
        password_reset: reset_login.is_some(),
        login_hint: reset_login.or_else(|| request.login_hint.clone()),
        binding,
        authorize_url: format!("{}?{raw}", ctx.path("/oauth2/authorize")),
        expires_at: now + pending_ttl,
        prompt_login: request.prompt.login,
        select_account: request.prompt.select_account,
        org_assignment: None,
        org_node: None,
        prompt_consent: request.prompt.consent,
        max_age: request.max_age,
        discovery_node: None,
    };
    let max_bytes = values.max_request_bytes() + PENDING_OVERHEAD_BYTES;
    match state
        .kv
        .create(Bucket::Pending, &pending_key(&id), &pending, pending_ttl, max_bytes)
        .await
    {
        Ok(_) => {}
        Err(KvError::TooLarge) => return tenant_pages(state, &ctx, headers).await.sign_in_error(NOT_VALID),
        Err(_) => return tenant_pages(state, &ctx, headers).await.unavailable(),
    }
    // `idp_hint` (kn-dev spec p5/06): a ready `oidc` method of that name skips the page. Any
    // other value is ignored, never an error and never echoed.
    // Kn-dev spec p9/09 R22: with no `idp_hint`, a `login_hint` at a discoverable email domain
    // starts that domain's method the same way (only its domain reaches core). A session already
    // signed in above, and `prompt=none` never gets here; a reset's resumption shows its page.
    let hinted = match single(&pairs(raw), "idp_hint") {
        Ok(Some(hint)) if !hint.is_empty() => {
            crate::federation::flow::hinted(state, &ctx, headers, &id, &pending, hint).await
        }
        Ok(None) if !pending.password_reset => match pending.login_hint.as_deref() {
            Some(hint) => crate::federation::discover::hinted(state, &ctx, headers, &id, &pending, hint).await,
            None => None,
        },
        _ => None,
    };
    let mut response = hinted.unwrap_or_else(|| found(&format!("{}?auth_request={id}", ctx.url("/login"))));
    if let Some(set) = new_cookie {
        set_cookie(&mut response, &set);
    }
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::settings::tests::values_with;

    fn spa() -> serde_json::Value {
        serde_json::json!([{
            "clientId": "spa", "name": "SPA", "type": "public",
            "redirectRule": "origin-tenant-callback",
            "redirectUris": ["https://app.test/auth/callback"],
            "scopes": ["openid", "profile", "email"],
            "accessTokenTtlSeconds": 3600, "idTokenTtlSeconds": 1800
        }])
    }

    fn ok_pairs() -> Vec<(String, String)> {
        [
            ("client_id", "spa"),
            ("redirect_uri", "https://app.test/acme/auth/callback"),
            ("response_type", "code"),
            ("scope", "openid email"),
            ("state", "s1"),
            ("code_challenge", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"),
            ("code_challenge_method", "S256"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
    }

    fn with(mut pairs: Vec<(String, String)>, name: &str, value: Option<&str>) -> Vec<(String, String)> {
        pairs.retain(|(k, _)| k != name);
        if let Some(v) = value {
            pairs.push((name.to_owned(), v.to_owned()));
        }
        pairs
    }

    fn error_of(result: Result<AuthRequest, AuthError>) -> &'static str {
        match result {
            Err(AuthError::Redirect { error, .. }) => error,
            Err(AuthError::Page(_)) => "page",
            Ok(_) => "ok",
        }
    }

    #[test]
    fn a_valid_request_passes() {
        let values = values_with(&[("identity.clients", spa())]);
        let request = check(&ok_pairs(), "acme", &values).unwrap();
        assert_eq!(request.grant.scope, ["openid", "email"]);
        assert_eq!(request.grant.state.as_deref(), Some("s1"));
    }

    /// R4, finding 4.
    #[test]
    fn missing_redirect_uri_is_a_400_page() {
        let values = values_with(&[("identity.clients", spa())]);
        assert_eq!(
            error_of(check(&with(ok_pairs(), "redirect_uri", None), "acme", &values)),
            "page"
        );
        assert_eq!(
            error_of(check(&with(ok_pairs(), "client_id", Some("other")), "acme", &values)),
            "page"
        );
        // C2: another tenant's callback.
        assert_eq!(error_of(check(&ok_pairs(), "beta", &values)), "page");
    }

    /// C10, C11.
    #[test]
    fn step_two_errors() {
        let values = values_with(&[("identity.clients", spa())]);
        let cases: Vec<(Vec<(String, String)>, &str)> = vec![
            (with(ok_pairs(), "request", Some("x")), "request_not_supported"),
            (with(ok_pairs(), "request_uri", Some("x")), "request_uri_not_supported"),
            (with(ok_pairs(), "response_type", None), "invalid_request"),
            (
                with(ok_pairs(), "response_type", Some("token")),
                "unsupported_response_type",
            ),
            (with(ok_pairs(), "response_mode", Some("fragment")), "invalid_request"),
            (with(ok_pairs(), "scope", Some("email")), "invalid_scope"),
            (with(ok_pairs(), "scope", Some("openid admin")), "invalid_scope"),
            (with(ok_pairs(), "code_challenge_method", None), "invalid_request"),
            (
                with(ok_pairs(), "code_challenge_method", Some("plain")),
                "invalid_request",
            ),
            (
                with(with(ok_pairs(), "code_challenge", None), "code_challenge_method", None),
                "invalid_request",
            ),
            (with(ok_pairs(), "claims", Some("not json")), "invalid_request"),
        ];
        for (pairs, expected) in cases {
            assert_eq!(error_of(check(&pairs, "acme", &values)), expected, "{pairs:?}");
        }
        let mut repeated = ok_pairs();
        repeated.push(("scope".into(), "openid".into()));
        assert_eq!(error_of(check(&repeated, "acme", &values)), "invalid_request");
    }

    #[test]
    fn challenge_must_be_43_base64url() {
        let values = values_with(&[("identity.clients", spa())]);
        for bad in ["short", &"a".repeat(44), &format!("{}+", "a".repeat(42))] {
            assert_eq!(
                error_of(check(&with(ok_pairs(), "code_challenge", Some(bad)), "acme", &values)),
                "invalid_request"
            );
        }
    }

    #[test]
    fn oversized_parameters_are_refused() {
        let values = values_with(&[("identity.clients", spa())]);
        let long = "a".repeat(513);
        assert_eq!(
            error_of(check(&with(ok_pairs(), "nonce", Some(&long)), "acme", &values)),
            "invalid_request"
        );
        // `claims` and `id_token_hint` are bounded by step 0 only.
        let claims = format!(r#"{{"id_token":{{"acr":null}},"x":"{long}"}}"#);
        assert_eq!(
            error_of(check(&with(ok_pairs(), "claims", Some(&claims)), "acme", &values)),
            "ok"
        );
    }

    #[test]
    fn prompt_values() {
        let values = values_with(&[("identity.clients", spa())]);
        let p = |v: &str| check(&with(ok_pairs(), "prompt", Some(v)), "acme", &values);
        assert!(p("none").unwrap().prompt.none);
        assert!(p("login").unwrap().prompt.login);
        let select = p("select_account").unwrap().prompt;
        assert!(select.select_account && !select.login);
        assert!(p("consent").unwrap().prompt.consent);
        assert!(!p("login").unwrap().prompt.consent);
        assert_eq!(error_of(p("none login")), "invalid_request");
        assert_eq!(error_of(p("bogus")), "invalid_request");
    }

    /// Claims (Craig 2026-11-01): `acr` follows `acr_values` only; the `claims` parameter is
    /// not supported, so asking for `acr` (or anything) there changes nothing.
    #[test]
    fn acr_is_asked_by_acr_values_only() {
        let values = values_with(&[("identity.clients", spa())]);
        assert!(
            check(&with(ok_pairs(), "acr_values", Some("password")), "acme", &values)
                .unwrap()
                .grant
                .acr_requested
        );
        assert!(
            !check(&with(ok_pairs(), "acr_values", Some("mfa")), "acme", &values)
                .unwrap()
                .grant
                .acr_requested
        );
        for claims in [
            r#"{"id_token":{"acr":{"essential":true}}}"#,
            r#"{"userinfo":{"acr":null,"name":{"essential":true}}}"#,
        ] {
            let checked = check(&with(ok_pairs(), "claims", Some(claims)), "acme", &values).unwrap();
            assert!(!checked.grant.acr_requested, "{claims}");
        }
        assert!(!check(&ok_pairs(), "acme", &values).unwrap().grant.acr_requested);
    }

    /// Step 2: the unsupported `claims` parameter is still checked for form.
    #[test]
    fn malformed_claims_parameter_is_invalid_request() {
        let values = values_with(&[("identity.clients", spa())]);
        for bad in [
            "not json",
            "[]",
            "\"x\"",
            r#"{"id_token":[]}"#,
            r#"{"userinfo":"name"}"#,
        ] {
            assert_eq!(
                error_of(check(&with(ok_pairs(), "claims", Some(bad)), "acme", &values)),
                "invalid_request",
                "{bad}"
            );
        }
        for good in ["{}", r#"{"id_token":{}}"#, r#"{"other":1}"#] {
            assert_eq!(
                error_of(check(&with(ok_pairs(), "claims", Some(good)), "acme", &values)),
                "ok",
                "{good}"
            );
        }
    }

    #[test]
    fn redirect_keeps_an_existing_query() {
        assert_eq!(
            redirect_with("https://a.test/cb?x=1", &[("code", "c d")]),
            "https://a.test/cb?x=1&code=c+d"
        );
        assert_eq!(
            redirect_with("https://a.test/cb", &[("code", "c")]),
            "https://a.test/cb?code=c"
        );
    }

    /// Finding 3: the session user check: `404`, not `ACTIVE`, another `userType` and a status
    /// change after the session end it; a core timeout is an error (the `503` page).
    #[tokio::test]
    async fn session_user_check() {
        use std::time::Duration;

        use jiff::{SignedDuration, Timestamp};

        use crate::session::Session;
        use crate::testing::{harness, lazy_db};

        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let ctx = h.ctx(tenant, "acme");
        let user = h.core.add_user(tenant, "ada@example.test").user_id;
        let now = Timestamp::now();
        let session = |created: Timestamp, user_type: &str| {
            Session::new(now, created, user_type.to_owned(), Duration::from_secs(600))
        };
        let live = session(now, "INTERNAL");
        assert!(matches!(
            user_check(&h.state, &ctx, user, &live).await.unwrap(),
            UserCheck::Ok(_)
        ));
        assert!(matches!(
            user_check(&h.state, &ctx, Uuid::now_v7(), &live).await.unwrap(),
            UserCheck::Ended
        ));
        assert!(matches!(
            user_check(&h.state, &ctx, user, &session(now, "PORTAL")).await.unwrap(),
            UserCheck::Ended
        ));
        let old = session(now - SignedDuration::from_hours(2), "INTERNAL");
        assert!(matches!(
            user_check(&h.state, &ctx, user, &old).await.unwrap(),
            UserCheck::Ended
        ));
        h.core
            .change_principal(tenant, user, |p| p.status = "INACTIVE".to_owned());
        let after = session(Timestamp::now() + SignedDuration::from_secs(1), "INTERNAL");
        assert!(matches!(
            user_check(&h.state, &ctx, user, &after).await.unwrap(),
            UserCheck::Ended
        ));
        h.core.set_failing(true);
        assert!(user_check(&h.state, &ctx, user, &after).await.is_err());
    }
}
