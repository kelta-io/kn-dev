//! Consent for third-party apps (kn-dev spec p5/09).
//!
//! - **The step** ([`step`], C3): the only function that issues a code. Every path that ends in a
//!   code calls it: the authorization endpoint's session branch and every sign-in completion
//!   (`oidc::signin::finish_sign_in`, which the password form, federation, the forced change and
//!   MFA end in; a magic link resumes the authorization request, so it reaches the session
//!   branch). For a client with `consent: true` it reads the user's consent row and asks when
//!   there is none, the request widens it, `prompt=consent` was asked, or the client is a public
//!   app whose redirect URI is not `https` (RFC 8252 §8.6). Else it issues the code.
//! - **The consent request** ([`ConsentRequest`], C5): `c.<sha256(id)>` in `KN_IDENTITY_PENDING`,
//!   bound to the session cookie value, with the checked grant and no token or code.
//! - **The page** (`GET I/consent?request=<id>`, C6, C7) and **the decision**
//!   (`POST I/consent`, C8): every check of the request again, then the approval's upsert under
//!   the user lock before the code, or the denial's `access_denied`.
//! - [`api`]: the user's consents (`GET`/`DELETE I/app-consents`, C11, C12); [`audit`]: the
//!   `consent.*` entries (C13).

pub mod api;
pub mod audit;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::clients::{self, Client, ClientType};
use crate::core_client::CoreError;
use crate::oidc::authorize::{NOT_VALID, UserCheck, redirect_with, subject_of, user_check};
use crate::oidc::claims::Subject;
use crate::oidc::{CODE_MAX_BYTES, CODE_TTL, Code, CodeState, Grant, code_key};
use crate::pages::read::tenant_pages;
use crate::pages::{ConsentForm, ConsentScope, Pages};
use crate::session::{self, CookieValue, Session};
use crate::store::kv::{Bucket, Expires, KvError, Read};
use crate::store::sql;
use crate::util::{random_token, sha256_hex};
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, single};

/// The page's path under the issuer.
pub const PAGE: &str = "/consent";

/// Room for a consent request's fixed fields beyond the grant.
const REQUEST_OVERHEAD_BYTES: usize = 2048;

/// The KV key of a consent request id (C5).
pub fn request_key(id: &str) -> String {
    format!("c.{}", sha256_hex(id.as_bytes()))
}

/// A consent request in `KN_IDENTITY_PENDING` (`c.<sha256(id)>`, C5). It holds no token and no
/// code: the session it names is read again at every use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentRequest {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The signed-in user.
    pub user_id: Uuid,
    /// The KV key of the session the request came from (a digest, never the session id).
    pub session_key: String,
    /// That session's public id.
    pub public_sid: Uuid,
    /// The session's sign-in time.
    pub auth_time: Timestamp,
    /// The request's `max_age`.
    pub max_age: Option<u64>,
    /// The SHA-256 of the session cookie value `{user}.{id}`.
    pub binding: String,
    /// The checked grant.
    pub grant: Grant,
    /// The requested scopes the user approved before.
    pub approved: Vec<String>,
    /// `prompt=consent` was asked.
    pub prompted: bool,
    /// The assignment the code will be bound to (kn-dev spec p9/02 R11: the pick comes before
    /// consent).
    pub assignment: crate::assignments::Chosen,
    /// The end.
    pub expires_at: Timestamp,
}

impl Expires for ConsentRequest {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// Whether `client` cannot prove who sends its requests (C3, D7): a public client whose redirect
/// URI is not `https` (loopback `http` or a private-use scheme). A stored consent never skips the
/// page for it.
pub fn native_public(client: &Client, redirect_uri: &str) -> bool {
    client.client_type == ClientType::Public && !redirect_uri.starts_with("https://")
}

/// What the step decides for a request (C3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Issue the code.
    Issue,
    /// Show the page; the requested scopes approved before.
    Ask(Vec<String>),
}

/// Whether `user` holds a consent for `client_id` covering every scope of `scope` (C9: the token
/// endpoint's re-check at a code's redemption and at every refresh, in the caller's transaction,
/// under the user lock).
///
/// # Errors
///
/// The database.
pub async fn consented(
    tx: &mut kn_db::TenantTx<'_>,
    user: Uuid,
    client_id: &str,
    scope: &[String],
    resource: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let stored = sql::consent::of(tx, user, client_id).await?;
    Ok(stored.is_some_and(|c| {
        scope.iter().all(|s| c.scopes.contains(s)) && resource.is_none_or(|r| c.resources.iter().any(|x| x == r))
    }))
}

/// C3: whether `client` asks for `scope`, given the user's stored scopes (`None`: no row).
pub fn decide(
    client: &Client,
    redirect_uri: &str,
    stored: Option<&[String]>,
    scope: &[String],
    prompt: bool,
) -> Decision {
    if !client.consent {
        return Decision::Issue;
    }
    let stored = stored.unwrap_or_default();
    let approved: Vec<String> = scope.iter().filter(|s| stored.contains(s)).cloned().collect();
    let covered = !stored.is_empty() && approved.len() == scope.len();
    if covered && !prompt && !native_public(client, redirect_uri) {
        Decision::Issue
    } else {
        Decision::Ask(approved)
    }
}

/// Kn-dev spec p8/07 C12: whether a URL client asks for `resource`, given the user's stored
/// resources (`None`: no row). A loopback redirect URI asks every time ([`native_public`]).
pub fn decide_resource(
    client: &Client,
    redirect_uri: &str,
    stored: Option<&[String]>,
    resource: &str,
    prompt: bool,
) -> Decision {
    let covered = stored.is_some_and(|r| r.iter().any(|x| x == resource));
    if covered && !prompt && !native_public(client, redirect_uri) {
        Decision::Issue
    } else {
        Decision::Ask(Vec::new())
    }
}

/// What core says of a grant's resource (kn-dev spec p8/07 C11 step 4).
#[derive(Debug)]
pub enum ResourceRead {
    /// An active, flagged route; with a caller, one that holds its permission.
    Found(crate::core_client::OauthResource),
    /// No such route (`invalid_target`), or the caller lacks its permission (`access_denied`).
    Refused(&'static str),
    /// Core is down (`temporarily_unavailable`).
    Unavailable,
}

/// Core's read of `resource` in `ctx`'s tenant, for `caller` when given (C11 step 4; C13's
/// refresh and C21's delegation check read it without one).
pub async fn read_resource(state: &Identity, tenant: Uuid, resource: &str, caller: Option<Uuid>) -> ResourceRead {
    match state.core.oauth_resource(tenant, resource, caller).await {
        Ok(found) if caller.is_some() && found.caller_holds != Some(true) => ResourceRead::Refused("access_denied"),
        Ok(found) => ResourceRead::Found(found),
        Err(CoreError::NotFound) => ResourceRead::Refused("invalid_target"),
        Err(CoreError::Unavailable(_)) => ResourceRead::Unavailable,
    }
}

/// The client of `grant` at `ctx`'s issuer (kn-dev spec p8/07 C12): a URL client from the
/// grant's snapshot (never refetched) after C7's setting and host checks again; any other client
/// as [`client_of`] finds it. `Ok(None)` when it no longer resolves.
///
/// # Errors
///
/// The tenant's settings could not be read.
pub async fn client_for(state: &Identity, ctx: &TenantCtx, grant: &Grant) -> Result<Option<Client>, StepError> {
    if !clients::url::is_url_client(&grant.client_id) {
        return Ok(client_of(state, ctx, &grant.client_id));
    }
    let tenant = ctx.tenant_id().ok_or(StepError::Unavailable)?;
    let values = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|_| StepError::Unavailable)?;
    let platform = state.settings.platform();
    if clients::url::admit(
        &grant.client_id,
        values.url_clients_enabled(),
        &platform.url_client_hosts(),
        &values.url_client_hosts(),
    )
    .is_err()
    {
        return Ok(None);
    }
    Ok(grant.url_client(values.resource_token_ttl()))
}

/// What the step needs (C3).
#[derive(Clone, Copy, Debug)]
pub struct StepInput<'a> {
    /// The checked grant.
    pub grant: &'a Grant,
    /// `prompt=none`.
    pub prompt_none: bool,
    /// `prompt=consent`.
    pub prompt_consent: bool,
    /// `max_age`.
    pub max_age: Option<u64>,
    /// The session the code is issued from.
    pub session: &'a Session,
    /// Its KV key.
    pub session_key: &'a str,
    /// The session cookie value `{user}.{id}`: the one presented, or the one set on the
    /// completion's answer.
    pub cookie_value: &'a str,
    /// `prompt=select_account` (kn-dev spec p9/02 R11 (a)): the picker.
    pub select_account: bool,
    /// The assignment already picked (the picker's post, or a sign-in for a pick, R33).
    pub pick: Option<Uuid>,
    /// The original `<path of I>/oauth2/authorize?…`: the picker's request and a step-up's sign-in
    /// resume it.
    pub authorize_url: &'a str,
}

/// Why the step issued nothing.
#[derive(Debug, thiserror::Error)]
pub enum StepError {
    /// The client no longer resolves, or (kn-dev spec p8/07 C11) a URL client's request is
    /// refused before consent: the "Sign-in error" page, never the redirect URI.
    #[error("the client is unknown")]
    UnknownClient,
    /// KV or the database: the `503` page.
    #[error("storage")]
    Unavailable,
}

/// The client of `client_id` at `ctx`'s issuer: a platform client, else an active connected app.
pub fn client_of(state: &Identity, ctx: &TenantCtx, client_id: &str) -> Option<Client> {
    state
        .settings
        .platform()
        .client(client_id)
        .or_else(|| state.connected_apps.client(ctx.id(), client_id))
}

/// The consent step (C3): the location to answer, the client's redirect URI with a code, the
/// consent page, or (`prompt=none`) the redirect URI with `consent_required` (C4).
///
/// # Errors
///
/// [`StepError`].
pub async fn step(
    state: &Identity,
    ctx: &TenantCtx,
    subject: Subject,
    input: StepInput<'_>,
) -> Result<String, StepError> {
    let client = client_for(state, ctx, input.grant)
        .await?
        .ok_or(StepError::UnknownClient)?;
    let mut grant = input.grant.clone();
    // Kn-dev spec p8/07 C11 step 4: the resource route, with the user's permission, before any
    // consent page.
    if let Some(resource) = grant.resource.clone() {
        if client.url.is_none() {
            return Err(StepError::UnknownClient);
        }
        match read_resource(state, ctx.id(), &resource, Some(subject.user_id)).await {
            ResourceRead::Found(found) => {
                if let Some(snapshot) = grant.url_client.as_mut() {
                    snapshot.title = found.title;
                }
            }
            ResourceRead::Refused(error) => {
                tracing::info!(client = %clients::url::log_id(&grant.client_id), error, "URL client request refused");
                return Err(StepError::UnknownClient);
            }
            ResourceRead::Unavailable => return Err(StepError::Unavailable),
        }
    }
    let grant = &grant;
    // Kn-dev spec p9/02 R11: the assignment, before consent.
    let (subject, chosen) = match crate::assignments::picker::pick(state, ctx, &client, grant, subject, &input).await? {
        crate::assignments::picker::Picked::Bound(bound) => *bound,
        crate::assignments::picker::Picked::Answer(location) => return Ok(location),
    };
    let decision = if client.consent {
        let stored = stored_row(state, ctx, subject.user_id, &client.client_id).await?;
        match grant.resource.as_deref() {
            Some(resource) => decide_resource(
                &client,
                &grant.redirect_uri,
                stored.as_ref().map(|c| c.resources.as_slice()),
                resource,
                input.prompt_consent,
            ),
            None => decide(
                &client,
                &grant.redirect_uri,
                stored.as_ref().map(|c| c.scopes.as_slice()),
                &grant.scope,
                input.prompt_consent,
            ),
        }
    } else {
        Decision::Issue
    };
    let approved = match decision {
        Decision::Issue => {
            return issue_code(state, ctx, grant, subject, input.session, input.session_key.to_owned())
                .await
                .map_err(|_| StepError::Unavailable);
        }
        Decision::Ask(approved) => approved,
    };
    if input.prompt_none {
        // Kn-dev spec p8/07 C11: a URL client's `consent_required` is the error page.
        if client.url.is_some() {
            return Err(StepError::UnknownClient);
        }
        let mut params = vec![
            ("error", "consent_required"),
            ("error_description", "The user has not approved this app."),
        ];
        if let Some(s) = grant.state.as_deref() {
            params.push(("state", s));
        }
        params.push(("iss", ctx.issuer.as_str()));
        return Ok(redirect_with(&grant.redirect_uri, &params));
    }
    let values = state.settings.platform();
    let ttl = values.pending_ttl();
    let id = random_token();
    let request = ConsentRequest {
        tenant_id: ctx.id(),
        user_id: subject.user_id,
        session_key: input.session_key.to_owned(),
        public_sid: input.session.public_sid,
        auth_time: input.session.auth_time,
        max_age: input.max_age,
        binding: session::binding(input.cookie_value),
        grant: grant.clone(),
        approved,
        prompted: input.prompt_consent,
        assignment: chosen,
        expires_at: state.clock.now() + ttl,
    };
    let max_bytes = values.max_request_bytes() + REQUEST_OVERHEAD_BYTES;
    state
        .kv
        .create(Bucket::Pending, &request_key(&id), &request, ttl, max_bytes)
        .await
        .map_err(|_| StepError::Unavailable)?;
    Ok(redirect_with(&ctx.url(PAGE), &[("request", &id)]))
}

/// The user's consent row for `client_id`, `None` without one.
async fn stored_row(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    client_id: &str,
) -> Result<Option<sql::consent::Consent>, StepError> {
    let scope = ctx.scope().ok_or(StepError::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:consent"))
        .await
        .map_err(|_| StepError::Unavailable)?;
    let row = sql::consent::of(&mut tx, user, client_id)
        .await
        .map_err(|_| StepError::Unavailable)?;
    tx.commit().await.map_err(|_| StepError::Unavailable)?;
    Ok(row)
}

/// Issues a code for `grant` from `session` and answers the client's redirect URI with `code`,
/// `state` and `iss`. Private to the step: nothing else writes `Bucket::Codes` (C3).
async fn issue_code(
    state: &Identity,
    ctx: &TenantCtx,
    grant: &Grant,
    subject: Subject,
    session: &Session,
    session_key: String,
) -> Result<String, KvError> {
    let code = random_token();
    let value = Code {
        tenant_id: ctx.id(),
        grant: grant.clone(),
        subject,
        auth_time: session.auth_time,
        public_sid: session.public_sid,
        // The session's own `acr`: a federated session has none (kn-dev spec p5/06).
        acr: session.acr.clone().filter(|_| grant.acr_requested),
        amr: session.amr.clone(),
        session_key,
        sign_in_method: session.auth_method.clone(),
        sign_in_method_id: session.method_id(ctx.id()),
        refresh_cap_seconds: session.refresh_cap_seconds,
        state: CodeState::Issued,
        grant_id: None,
        expires_at: state.clock.now() + CODE_TTL,
    };
    state
        .kv
        .create(Bucket::Codes, &code_key(&code), &value, CODE_TTL, CODE_MAX_BYTES)
        .await?;
    let mut params = vec![("code", code.as_str())];
    if let Some(s) = grant.state.as_deref() {
        params.push(("state", s));
    }
    params.push(("iss", ctx.issuer.as_str()));
    Ok(redirect_with(&grant.redirect_uri, &params))
}

/// Where the browser goes back to, as the page shows it (C7): for `https` the scheme and the
/// ASCII (punycode) host; for loopback `http` "an app on this device" and its origin; for a
/// private-use scheme "an app on this device" and the scheme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// `https://<ascii host>`.
    Site(String),
    /// An app on this device, with what identifies it (`http://127.0.0.1:<port>` or `<scheme>:`).
    Device(String),
}

/// [`Destination`] of `redirect_uri`.
pub fn destination(redirect_uri: &str) -> Destination {
    match Url::parse(redirect_uri) {
        Ok(url) if url.scheme() == "https" => Destination::Site(format!(
            "https://{}{}",
            url.host_str().unwrap_or_default(),
            url.port().map(|p| format!(":{p}")).unwrap_or_default()
        )),
        Ok(url) if url.scheme() == "http" => Destination::Device(url.origin().ascii_serialization()),
        Ok(url) => Destination::Device(format!("{}:", url.scheme())),
        Err(_) => Destination::Device(String::new()),
    }
}

/// The `form-action` source of `redirect_uri` (C7): its origin, or `<scheme>:` for a private-use
/// scheme, whose origin is opaque.
pub fn form_target(redirect_uri: &str) -> String {
    match Url::parse(redirect_uri) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => url.origin().ascii_serialization(),
        Ok(url) => format!("{}:", url.scheme()),
        Err(_) => "'none'".to_owned(),
    }
}

/// The scopes as the page lists them: new ones first, each marked (C7).
pub fn page_scopes(scope: &[String], approved: &[String]) -> Vec<ConsentScope> {
    let (new, old): (Vec<&String>, Vec<&String>) = scope.iter().partition(|s| !approved.contains(s));
    new.into_iter()
        .map(|s| ConsentScope::new(s, true))
        .chain(old.into_iter().map(|s| ConsentScope::new(s, false)))
        .collect()
}

/// A request that passed every check of C6.
struct Checked {
    read: Read<ConsentRequest>,
    client: Client,
    session: Session,
}

/// Why a request failed C6.
pub(crate) enum Refused {
    /// The `400` page, no form.
    Page,
    /// KV: the `503` page.
    Unavailable,
}

/// C6: the request `id` read without taking it, and every check of it against this browser.
async fn check(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, id: &str) -> Result<Checked, Refused> {
    let now = state.clock.now();
    let read = match state
        .kv
        .read::<ConsentRequest>(Bucket::Pending, &request_key(id), now)
        .await
    {
        Ok(Some(read)) => read,
        Ok(None) => return Err(Refused::Page),
        Err(_) => return Err(Refused::Unavailable),
    };
    let request = &read.value;
    if request.tenant_id != ctx.id() {
        return Err(Refused::Page);
    }
    let session = browser_session(
        state,
        ctx,
        headers,
        &BoundTo {
            user: request.user_id,
            session_key: &request.session_key,
            public_sid: request.public_sid,
            binding: &request.binding,
            max_age: request.max_age,
        },
    )
    .await?;
    // The client still resolves, asks for consent, holds every scope and the redirect URI. A
    // URL client from the request's snapshot, its setting and hosts checked again (kn-dev spec
    // p8/07 C12).
    let client = match client_for(state, ctx, &request.grant).await {
        Ok(Some(client)) => client,
        Ok(None) => return Err(Refused::Page),
        Err(_) => return Err(Refused::Unavailable),
    };
    if !client.consent
        || !request.grant.scope.iter().all(|s| client.scopes.contains(s))
        || !clients::redirect_allowed(&client, &ctx.tenant.slug, &request.grant.redirect_uri)
    {
        return Err(Refused::Page);
    }
    // Kn-dev spec p8/07 C12: core's C11 read again.
    if let Some(resource) = request.grant.resource.as_deref() {
        match read_resource(state, ctx.id(), resource, Some(request.user_id)).await {
            ResourceRead::Found(_) => {}
            ResourceRead::Refused(_) => return Err(Refused::Page),
            ResourceRead::Unavailable => return Err(Refused::Unavailable),
        }
    }
    Ok(Checked { read, client, session })
}

/// What a request kept in `KN_IDENTITY_PENDING` is bound to: the browser's session.
pub(crate) struct BoundTo<'a> {
    /// The signed-in user.
    pub user: Uuid,
    /// The session's KV key.
    pub session_key: &'a str,
    /// Its public id.
    pub public_sid: Uuid,
    /// The SHA-256 of the session cookie value.
    pub binding: &'a str,
    /// The request's `max_age`.
    pub max_age: Option<u64>,
}

/// C6's browser checks (kn-dev spec p9/02 R12 shares them): this browser's session cookie has
/// the request's binding and names its session, which still reads (idle and absolute limits), is
/// the request's, and is not older than `max_age`. Answers the session.
pub(crate) async fn browser_session(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    bound: &BoundTo<'_>,
) -> Result<Session, Refused> {
    let now = state.clock.now();
    let spec = crate::oidc::signin::cookie_spec(state, ctx, &state.settings.platform());
    let Some(cookie) = session::read_cookie(headers, &spec.name) else {
        return Err(Refused::Page);
    };
    let Some(CookieValue::Session { user, id: session_id }) = session::parse(&cookie) else {
        return Err(Refused::Page);
    };
    if session::binding(&cookie) != bound.binding
        || user != bound.user
        || session::session_key(ctx.id(), user, &session_id) != bound.session_key
    {
        return Err(Refused::Page);
    }
    let Some(tenant_id) = ctx.tenant_id() else {
        return Err(Refused::Unavailable);
    };
    let idle = match state.settings.tenant(tenant_id).await {
        Ok(values) => values.session_idle(),
        Err(_) => return Err(Refused::Unavailable),
    };
    let session = match session::read(&state.kv, bound.session_key, now, idle).await {
        Ok(Some(s)) if s.value.public_sid == bound.public_sid => s.value,
        Ok(_) => return Err(Refused::Page),
        Err(_) => return Err(Refused::Unavailable),
    };
    if let Some(max) = bound.max_age
        && now.duration_since(session.auth_time).as_secs() > i64::try_from(max).unwrap_or(i64::MAX)
    {
        return Err(Refused::Page);
    }
    Ok(session)
}

pub(crate) async fn refused(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, why: Refused) -> Response {
    let pages = tenant_pages(state, ctx, headers).await;
    match why {
        Refused::Page => pages.sign_in_error(NOT_VALID),
        Refused::Unavailable => pages.unavailable(),
    }
}

/// `GET I/consent?request=<id>` (C6, C7).
pub async fn page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let query = pairs(uri.query().unwrap_or_default());
    let Ok(Some(id)) = single(&query, "request") else {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    };
    let checked = match check(&state, &ctx, &headers, id).await {
        Ok(checked) => checked,
        Err(why) => return refused(&state, &ctx, &headers, why).await,
    };
    let principal = match state.core.principal(ctx.id(), checked.read.value.user_id).await {
        Ok(p) => p,
        Err(CoreError::NotFound) => return refused(&state, &ctx, &headers, Refused::Page).await,
        Err(CoreError::Unavailable(_)) => return refused(&state, &ctx, &headers, Refused::Unavailable).await,
    };
    // Kn-dev spec p9/08 R15 (a): the picked assignment's node brands the consent step.
    let picked = Some(checked.read.value.assignment.pick.node);
    let node = crate::pages::branding_node(
        ctx.id(),
        crate::pages::Branding {
            picked,
            ..crate::pages::Branding::default()
        },
    );
    let pages = crate::pages::read::tenant_pages_at(&state, &ctx, &headers, node).await;
    render(
        &pages,
        &ctx,
        &checked,
        id,
        principal.email.as_deref().unwrap_or_default(),
    )
}

fn render(pages: &Pages, ctx: &TenantCtx, checked: &Checked, id: &str, email: &str) -> Response {
    let request = &checked.read.value;
    let app = checked.client.app.as_ref();
    let action = ctx.path(PAGE);
    let scopes = page_scopes(&request.grant.scope, &request.approved);
    let snapshot = request.grant.url_client.as_ref();
    let resource = snapshot
        .filter(|_| request.grant.resource.is_some())
        .map(|s| crate::pages::ConsentResource {
            title: s.title.clone(),
            tenant: ctx.tenant.slug.clone(),
        });
    let form = ConsentForm {
        action: &action,
        request: id,
        app_name: &checked.client.name,
        description: app.and_then(|a| a.description.as_deref()),
        email,
        destination: destination(&request.grant.redirect_uri),
        scopes: &scopes,
        publisher: snapshot.map(|s| s.host.as_str()),
        resource,
    };
    pages.consent(&form, &form_target(&request.grant.redirect_uri))
}

/// C8 (1): the decision was posted from the page. `Sec-Fetch-Site: same-origin`, or without that
/// header an `Origin` equal to the issuer's; anything else is refused.
pub fn from_the_page(headers: &HeaderMap, issuer: &str) -> bool {
    match headers.get("sec-fetch-site").map(|v| v.to_str().unwrap_or_default()) {
        Some(site) => site == "same-origin",
        None => headers
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|origin| origin != "null" && origin == crate::oidc::signin::origin_of(issuer)),
    }
}

/// `POST I/consent` (form body `request`, `decision`; C8).
pub async fn decide_post(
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
    // (1) From the page.
    if !from_the_page(&headers, &ctx.issuer) {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    }
    let form = pairs(&body);
    let (Ok(Some(id)), Ok(Some(decision))) = (single(&form, "request"), single(&form, "decision")) else {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    };
    let approve = match decision {
        "approve" => true,
        "deny" => false,
        _ => return refused(&state, &ctx, &headers, Refused::Page).await,
    };
    // (2) Every check of the page; a failure leaves the request as it is.
    let checked = match check(&state, &ctx, &headers, id).await {
        Ok(checked) => checked,
        Err(why) => return refused(&state, &ctx, &headers, why).await,
    };
    // (3) Taken at the revision read: two posts give one outcome.
    match state
        .kv
        .take(Bucket::Pending, &request_key(id), checked.read.revision)
        .await
    {
        Ok(()) => {}
        Err(KvError::Conflict) => return refused(&state, &ctx, &headers, Refused::Page).await,
        Err(_) => return refused(&state, &ctx, &headers, Refused::Unavailable).await,
    }
    let outcome = if approve {
        approved(&state, &ctx, &checked).await
    } else {
        denied(&state, &ctx, &checked).await
    };
    match outcome {
        Ok(location) => redirect(StatusCode::SEE_OTHER, &location),
        Err(why) => refused(&state, &ctx, &headers, why).await,
    }
}

/// (4) approve: under the user lock, the principal re-read, the row upserted and
/// `consent.granted` staged; committed; only then the code.
async fn approved(state: &Identity, ctx: &TenantCtx, checked: &Checked) -> Result<String, Refused> {
    let request = &checked.read.value;
    let user = request.user_id;
    let scope = ctx.scope().ok_or(Refused::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:consent"))
        .await
        .map_err(|_| Refused::Unavailable)?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(|_| Refused::Unavailable)?;
    let principal = match user_check(state, ctx, user, &checked.session).await {
        Ok(UserCheck::Ok(principal)) => principal,
        Ok(UserCheck::Ended) => return Err(Refused::Page),
        Err(_) => return Err(Refused::Unavailable),
    };
    let resources: Vec<String> = request.grant.resource.iter().cloned().collect();
    let approval = sql::consent::Approval {
        scopes: &request.grant.scope,
        resources: &resources,
        client_name: checked.client.url.as_ref().map(|u| u.name.as_str()),
    };
    let (row, added, added_resources) = sql::consent::upsert(&mut tx, &lock, &checked.client.client_id, approval)
        .await
        .map_err(|_| Refused::Unavailable)?;
    let window = state
        .settings
        .tenant(ctx.tenant_id().ok_or(Refused::Unavailable)?)
        .await
        .map_err(|_| Refused::Unavailable)?
        .app_audit_window();
    let mut staged = crate::audit::Staged::new();
    if let Some((subject, name)) = audit_subject(&checked.client) {
        let mut added = added;
        added.extend(added_resources);
        let granted = audit::Granted {
            subject,
            name,
            client_id: checked.client.client_id.clone(),
            user,
            scope: row.scopes.clone(),
            added,
            prompted: request.prompted,
            resource: request.grant.resource.clone(),
        };
        audit::observe_granted(&state.audit, &mut tx, &mut staged, ctx, &granted, window)
            .await
            .map_err(|_| Refused::Unavailable)?;
    }
    staged
        .commit(&state.audit, tx)
        .await
        .map_err(|_| Refused::Unavailable)?;
    tracing::info!(
        target: "security",
        action = "consent.granted",
        tenant_id = %ctx.id(),
        user_id = %user,
        client_id = %crate::clients::url::log_id(&checked.client.client_id),
        "consent granted"
    );
    let chosen = &request.assignment;
    let subject = subject_of(&principal).bound(chosen.pick, Some(chosen.profile_id), Some(chosen.profile_name.clone()));
    issue_code(
        state,
        ctx,
        &request.grant,
        subject,
        &checked.session,
        request.session_key.clone(),
    )
    .await
    .map_err(|_| Refused::Unavailable)
}

/// Who the `consent.*` entries name: a connected app, or a URL client by its host (kn-dev spec
/// p8/07 C15); a platform client is never audited here.
fn audit_subject(client: &Client) -> Option<(audit::Subject, String)> {
    if let Some(app) = &client.app {
        return Some((audit::Subject::App(app.app_id), app.name.clone()));
    }
    client
        .url
        .as_ref()
        .map(|u| (audit::Subject::Url { host: u.host.clone() }, u.name.clone()))
}

/// (4) deny: nothing stored, `consent.denied` in its own transaction, `access_denied`.
async fn denied(state: &Identity, ctx: &TenantCtx, checked: &Checked) -> Result<String, Refused> {
    let request = &checked.read.value;
    if let Some((subject, name)) = audit_subject(&checked.client) {
        let scope = ctx.scope().ok_or(Refused::Unavailable)?;
        let window = state
            .settings
            .tenant(ctx.tenant_id().ok_or(Refused::Unavailable)?)
            .await
            .map_err(|_| Refused::Unavailable)?
            .app_audit_window();
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:consent"))
            .await
            .map_err(|_| Refused::Unavailable)?;
        let mut staged = crate::audit::Staged::new();
        let denial = audit::Denied {
            subject,
            name,
            client_id: checked.client.client_id.clone(),
            user: request.user_id,
            scope: request.grant.scope.clone(),
            resource: request.grant.resource.clone(),
        };
        audit::observe_denied(&state.audit, &mut tx, &mut staged, ctx, &denial, window)
            .await
            .map_err(|_| Refused::Unavailable)?;
        staged
            .commit(&state.audit, tx)
            .await
            .map_err(|_| Refused::Unavailable)?;
    }
    let mut params = vec![
        ("error", "access_denied"),
        ("error_description", "The user denied the request."),
    ];
    if let Some(s) = request.grant.state.as_deref() {
        params.push(("state", s));
    }
    params.push(("iss", ctx.issuer.as_str()));
    Ok(redirect_with(&request.grant.redirect_uri, &params))
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::clients::{AppLink, AuthMethod, RedirectRule};

    pub(crate) fn app_client(kind: ClientType, consent: bool) -> Client {
        Client {
            client_id: "kca_0123456789abcdefghjkmnpqrs".into(),
            name: "Acme".into(),
            client_type: kind,
            token_endpoint_auth_methods: vec![AuthMethod::ClientSecretBasic],
            redirect_rule: RedirectRule::Exact,
            redirect_uris: vec!["https://app.test/cb".into()],
            scopes: vec!["openid".into(), "api".into()],
            require_pkce: true,
            access_token_ttl_seconds: 900,
            id_token_ttl_seconds: 900,
            api_access: false,
            id_token_claims: Vec::new(),
            refresh_tokens: true,
            post_logout_redirect_rule: None,
            post_logout_redirect_uris: Vec::new(),
            refresh_token_cookie: false,
            first_party: false,
            require_dpop: false,
            device_grant: false,
            browser_session_bound: true,
            app: Some(AppLink {
                app_id: Uuid::now_v7(),
                tenant_id: Uuid::now_v7(),
                name: "acme".into(),
                principal_id: None,
                grant_types: vec!["authorization_code".into()],
                loopback_any_port: false,
                description: None,
                refresh_idle_seconds: None,
                refresh_max_age_seconds: None,
            }),
            consent,
            url: None,
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    /// C3: asks without a row, for a wider scope and for `prompt=consent`; a covered request
    /// issues.
    #[test]
    fn asks_when_missing_wider_or_prompted() {
        let client = app_client(ClientType::Confidential, true);
        let uri = "https://app.test/cb";
        assert_eq!(
            decide(&client, uri, None, &s(&["openid"]), false),
            Decision::Ask(vec![])
        );
        assert_eq!(
            decide(&client, uri, Some(&s(&["openid"])), &s(&["openid", "api"]), false),
            Decision::Ask(s(&["openid"]))
        );
        assert_eq!(
            decide(&client, uri, Some(&s(&["openid", "api"])), &s(&["openid"]), true),
            Decision::Ask(s(&["openid"]))
        );
        assert_eq!(
            decide(&client, uri, Some(&s(&["openid", "api"])), &s(&["openid"]), false),
            Decision::Issue
        );
    }

    /// C3, R5: a client with `consent: false` never asks, `prompt=consent` included.
    #[test]
    fn never_for_consent_false() {
        let client = app_client(ClientType::Public, false);
        assert_eq!(
            decide(&client, "http://127.0.0.1:1/cb", None, &s(&["openid"]), true),
            Decision::Issue
        );
    }

    /// C3, D7: a public app whose redirect URI is not `https` asks even with a stored consent; an
    /// `https` public app and a confidential loopback app do not.
    #[test]
    fn public_non_https_always_asks() {
        let public = app_client(ClientType::Public, true);
        let stored = s(&["openid"]);
        for uri in ["http://127.0.0.1:5000/cb", "com.example.app:/cb"] {
            assert_eq!(
                decide(&public, uri, Some(&stored), &stored, false),
                Decision::Ask(stored.clone()),
                "{uri}"
            );
        }
        assert_eq!(
            decide(&public, "https://app.test/cb", Some(&stored), &stored, false),
            Decision::Issue
        );
        let confidential = app_client(ClientType::Confidential, true);
        assert_eq!(
            decide(&confidential, "http://127.0.0.1:5000/cb", Some(&stored), &stored, false),
            Decision::Issue
        );
    }

    /// C5: the request holds the grant and the binding, never a token, a code or a session id.
    #[test]
    fn request_holds_no_token() {
        let request = ConsentRequest {
            tenant_id: Uuid::now_v7(),
            user_id: Uuid::now_v7(),
            session_key: "u.t.u.0f".into(),
            public_sid: Uuid::now_v7(),
            auth_time: Timestamp::now(),
            max_age: None,
            binding: "ab".into(),
            grant: Grant {
                client_id: "kca_x".into(),
                redirect_uri: "https://app.test/cb".into(),
                scope: s(&["openid"]),
                state: Some("st".into()),
                nonce: None,
                code_challenge: Some("c".repeat(43)),
                acr_requested: false,
                dpop_jkt: None,
                resource: None,
                url_client: None,
                host_node: None,
                host_hint: None,
            },
            approved: Vec::new(),
            prompted: false,
            assignment: crate::assignments::Chosen {
                pick: crate::assignments::Pick {
                    assignment: Uuid::now_v7(),
                    node: Uuid::now_v7(),
                    at: Timestamp::now(),
                },
                profile_id: Uuid::now_v7(),
                profile_name: "Standard".into(),
            },
            expires_at: Timestamp::now(),
        };
        let json = serde_json::to_value(&request).unwrap();
        let keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        for forbidden in ["code", "token", "accessToken", "refreshToken", "sessionId", "cookie"] {
            assert!(!keys.contains(&forbidden), "{forbidden}");
        }
        assert_eq!(request_key("x").len(), 2 + 64);
        assert!(request_key("x").starts_with("c."));
    }

    /// C7: where the browser goes back to, and the `form-action` source.
    #[test]
    fn destinations() {
        assert_eq!(
            destination("https://bücher.example/cb"),
            Destination::Site("https://xn--bcher-kva.example".into())
        );
        assert_eq!(
            destination("http://127.0.0.1:53682/cb"),
            Destination::Device("http://127.0.0.1:53682".into())
        );
        assert_eq!(
            destination("com.example.app:/cb"),
            Destination::Device("com.example.app:".into())
        );
        assert_eq!(form_target("http://127.0.0.1:53682/cb"), "http://127.0.0.1:53682");
        assert_eq!(form_target("com.example.app:/cb"), "com.example.app:");
    }

    /// C8 (1): only a same-origin post, or an `Origin` equal to the issuer's without
    /// `Sec-Fetch-Site`.
    #[test]
    fn cross_origin_post_is_refused() {
        let issuer = "https://auth.test/acme";
        let with = |pairs: &[(&'static str, &'static str)]| {
            let mut headers = HeaderMap::new();
            for (k, v) in pairs {
                headers.insert(*k, v.parse().unwrap());
            }
            from_the_page(&headers, issuer)
        };
        assert!(with(&[("sec-fetch-site", "same-origin")]));
        for site in ["same-site", "cross-site", "none"] {
            assert!(
                !with(&[("sec-fetch-site", site), ("origin", "https://auth.test")]),
                "{site}"
            );
        }
        assert!(with(&[("origin", "https://auth.test")]));
        assert!(!with(&[("origin", "null")]));
        assert!(!with(&[("origin", "https://evil.test")]));
        assert!(!with(&[]));
    }
}
