//! Portal sign-in by mailed link (kn-dev spec p5/10): the request `POST I/magic-link`, the landing
//! `GET I/magic-link/continue` and the redemption `POST I/magic-link/redeem`. A sign-in link is a
//! claim link of purpose `MAGIC_LINK` (asked for on the sign-in page) or `PORTAL_INVITE` (mailed
//! by an admin's invite, `delivery::commands`, or the automatic invite, `delivery::automatic`):
//! only its token's SHA-256 is stored, the token travels in the URL's fragment, and redeeming one
//! starts a session and sets no password.
//!
//! - **The request** answers the same "Check your email" page for every address, no sooner than
//!   `identity.sign-in.min-failure-ms` after the post arrived; only an eligible portal user under
//!   the window's limit gets a link, minted with its mail intent in one transaction under the
//!   user's lock. No refusal reason reaches the browser or a log line at `INFO` or above.
//! - **The landing** never redeems: it sets the landing cookie (`<session cookie>-ml`,
//!   `SameSite=Strict`) and answers a Continue form whose `csrf` is that cookie's SHA-256.
//! - **The redemption** checks the cookie, the link (in the issuer path's tenant), the user's
//!   eligibility under the user's lock, and in another browser the account confirmation (login
//!   CSRF, C8); then it redeems the link, revokes the user's other open links, replaces the
//!   browser's session with a new one and redirects (C7).
//!
//! `cleanup` is the background task `sign-in link cleanup` (Retention); `store` the SQL.

pub mod cleanup;
pub mod store;

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::TenantId;
use kn_service::RequestId;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::attempt::{Attempt, detach};
use crate::audit::events;
use crate::audit::links::{self, Acting};
use crate::audit::outcome::{Failure, Purpose as Outcome, Reason, Refused, settle, settle_redeem};
use crate::core_client::security;
use crate::core_client::sign_in::{SignInData, SignInMethod};
use crate::delivery::crypto::{FrozenRequest, Identity as IntentIdentity, Purpose};
use crate::delivery::fence;
use crate::oidc::signin::{NO_REQUEST, OTHER_BROWSER, cookie_spec, form_data, origin_of, restart_sign_in};
use crate::oidc::{Pending, pending_key};
use crate::pages::branding::with_node;
use crate::pages::read::{tenant_pages, tenant_pages_at};
use crate::pages::{Branding, MagicLinkNotice, Pages, SignInForm, branding_node, restart_location};
use crate::session::{self, CookieSpec, CookieValue, Session};
use crate::settings::Values;
use crate::store::kv::Bucket;
use crate::store::sql::{self, UserLock};
use crate::util::{random_token, sha256, sha256_hex};
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, set_cookie, single};

/// The request's path below `I`.
pub const REQUEST: &str = "/magic-link";
/// The landing's path below `I`: the mailed link, `I/magic-link/continue#<token>`.
pub const CONTINUE: &str = "/magic-link/continue";
/// The redemption's path below `I`.
pub const REDEEM: &str = "/magic-link/redeem";
/// The longest address the request reads (core's user email rule).
pub const MAX_EMAIL_CHARS: usize = 320;
/// The landing cookie's lifetime.
pub const LANDING_MAX_AGE: Duration = Duration::from_secs(600);
/// How long the other-browser confirmation lasts (redeem step 4).
pub const CONFIRM_TTL: Duration = Duration::from_secs(300);

/// The mailed link of `token`: `I/magic-link/continue#<token>`. The token is in the fragment, so
/// no server, log or proxy sees it.
pub fn url(issuer: &str, token: &Secret<String>) -> Secret<String> {
    Secret::new(format!("{issuer}{CONTINUE}#{}", token.expose()))
}

/// The landing cookie's name: the session cookie's plus `-ml` (on https
/// `__Host-<name>-<tenant id>-ml`, one per tenant).
pub fn landing_cookie_name(spec: &CookieSpec) -> String {
    format!("{}-ml", spec.name)
}

/// `Set-Cookie` of the landing cookie: `HttpOnly`, `SameSite=Strict`, `Path=/`, no `Domain`,
/// `Secure` on https.
pub fn set_landing_cookie(spec: &CookieSpec, value: &str, max_age: Duration) -> String {
    let mut out = format!(
        "{}={value}; Path=/; Max-Age={}; HttpOnly; SameSite=Strict",
        landing_cookie_name(spec),
        max_age.as_secs()
    );
    if spec.secure {
        out.push_str("; Secure");
    }
    out
}

/// `Set-Cookie` that clears the landing cookie.
pub fn clear_landing_cookie(spec: &CookieSpec) -> String {
    set_landing_cookie(spec, "", Duration::ZERO)
}

/// The address as stored: trimmed and lower-cased (core's email rule). `None` when it is empty,
/// longer than [`MAX_EMAIL_CHARS`] or has no `@` (the request's step 3).
pub fn normalize_email(raw: &str) -> Option<String> {
    let email = raw.trim().to_lowercase();
    (!email.is_empty() && email.chars().count() <= MAX_EMAIL_CHARS && email.contains('@')).then_some(email)
}

/// `j•••@example.com`: the local part's first character, then the domain (redeem step 4).
pub fn mask(email: &str) -> String {
    let (local, domain) = email.rsplit_once('@').unwrap_or((email, ""));
    let first: String = local.chars().take(1).collect();
    format!("{first}\u{2022}\u{2022}\u{2022}@{domain}")
}

/// The tenant's shell sign-in, `<platform.ui-base-url or platform.public-base-url>/<slug>/login`
/// (redeem step 6, the claim page's base).
fn shell_sign_in(values: &Values, ctx: &TenantCtx) -> Option<String> {
    values
        .ui_base_url()
        .map(|base| format!("{}/{}/login", base.trim_end_matches('/'), ctx.tenant.slug))
}

/// A dependency failed: the `503` page.
#[derive(Clone, Copy, Debug)]
struct Unavailable;

impl From<sqlx::Error> for Unavailable {
    fn from(_: sqlx::Error) -> Self {
        Self
    }
}
impl From<kn_db::DbError> for Unavailable {
    fn from(_: kn_db::DbError) -> Self {
        Self
    }
}
impl From<fence::Error> for Unavailable {
    fn from(_: fence::Error) -> Self {
        Self
    }
}
impl From<crate::delivery::store::Error> for Unavailable {
    fn from(_: crate::delivery::store::Error) -> Self {
        Self
    }
}

// -------------------------------------------------------------------------------------------
// The request
// -------------------------------------------------------------------------------------------

/// `POST I/magic-link`: one attempt, detached from the request, under p2/11's pre-authentication
/// admission like a password post.
pub async fn request(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = tokio::time::Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| request_attempt(task, attempt, ctx, headers, body),
    )
    .await
}

/// What the request decided (step 5).
enum Requested {
    /// A link was minted and its mail committed.
    Minted,
    /// No link: the reason `sign-in.failed` records, and the user when one was found.
    Refused(Option<Uuid>, Reason),
}

async fn request_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
) -> Response {
    let unavailable = || state.pages.for_tenant(&ctx.tenant.name).unavailable();
    if !attempt.admit(&ctx, &headers).await {
        return unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return unavailable();
    };
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (auth_request, authorize_url) = (field("auth_request"), field("authorize_url"));
    let (method_name, typed) = (field("method"), field("email"));
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        attempt.pad().await;
        return unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        attempt.pad().await;
        return unavailable();
    };
    attempt.set_floor(tenant_values.min_failure());
    let spec = cookie_spec(&state, &ctx, &values);
    // Step 1: the pending request, bound to this browser (09a C5).
    let pending = if auth_request.is_empty() {
        None
    } else {
        match state
            .kv
            .read::<Pending>(Bucket::Pending, &pending_key(&auth_request), state.clock.now())
            .await
        {
            Ok(read) => read.filter(|r| r.value.tenant_id == ctx.id()).map(|r| r.value),
            Err(_) => return unavailable(),
        }
    };
    let Some(pending) = pending else {
        return restart_sign_in(&state, &ctx, &headers, &spec, &authorize_url).await;
    };
    let cookie = session::read_cookie(&headers, &spec.name);
    let binding = cookie.as_deref().map(session::binding);
    if binding.as_deref() != Some(pending.binding.as_str()) {
        return tenant_pages(&state, &ctx, &headers).await.sign_in_error(OTHER_BROWSER);
    }
    // Step 2: the sign-in data (fail closed) and the method.
    let Some(data) = form_data(&state, &ctx, &headers, pending.branding()).await else {
        return unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let forgot = crate::recovery::forgot_url(&ctx, &tenant_values, &auth_request, data.org_node_id);
    let render =
        |notice: MagicLinkNotice| render_sign_in(&pages, &ctx, &data, &auth_request, &pending, &forgot, notice);
    let login = normalize_email(&typed).unwrap_or_default();
    let outcome = |user: Option<Uuid>, auth_method: Option<String>| Outcome::SignIn {
        login: login.clone(),
        user,
        client_id: Some(pending.grant.client_id.clone()),
        auth_method,
        federation: None,
    };
    let Some(method) = data.magic_link_method(&method_name).cloned() else {
        let failure = Failure::Other(Reason::MethodNotOffered);
        return if settle(&attempt, decided, outcome(None, None), failure, &tenant_values).await {
            render(MagicLinkNotice::Failed)
        } else {
            pages.unavailable()
        };
    };
    // Step 3: a malformed address records nothing.
    if login.is_empty() {
        return render(MagicLinkNotice::Invalid);
    }
    // Steps 4 and 5: one answer for every address, at the floor.
    let request = Request {
        state: &state,
        ctx: &ctx,
        tenant: tenant_id,
        values: &tenant_values,
        method: &method,
        email: &login,
        pending_key: pending_key(&auth_request),
        binding_hash: sha256_hex(pending.binding.as_bytes()),
    };
    let answered = match request.decide().await {
        Ok(Requested::Minted) => {
            if Instant::now() > attempt.floor() {
                crate::metrics::magic_link_floor_overrun();
            }
            attempt.pad().await;
            true
        }
        Ok(Requested::Refused(user, reason)) => {
            let failure = Failure::Other(reason);
            settle(
                &attempt,
                decided,
                outcome(user, Some(method.name.clone())),
                failure,
                &tenant_values,
            )
            .await
        }
        Err(Unavailable) => {
            attempt.pad().await;
            false
        }
    };
    if !answered {
        return pages.unavailable();
    }
    let back = format!(
        "{}?auth_request={}",
        ctx.path("/login"),
        form_urlencoded::byte_serialize(auth_request.as_bytes()).collect::<String>()
    );
    let minutes = tenant_values.magic_link_ttl().as_secs().div_ceil(60);
    pages.magic_link_sent(typed.trim(), minutes, Some(&back))
}

/// The sign-in page again, with a magic-link notice.
fn render_sign_in(
    pages: &Pages,
    ctx: &TenantCtx,
    data: &SignInData,
    auth_request: &str,
    pending: &Pending,
    forgot: &str,
    notice: MagicLinkNotice,
) -> Response {
    let action = ctx.path("/login");
    let start = ctx.path(crate::federation::flow::START);
    let magic_link_action = ctx.path(REQUEST);
    let form = SignInForm {
        action: &action,
        auth_request,
        authorize_url: &pending.authorize_url,
        login_hint: "",
        failed: false,
        expired: false,
        start_action: &start,
        federation_failed: None,
        federation_pending: false,
        magic_link_action: &magic_link_action,
        magic_link: notice,
        forgot_url: forgot,
        password_reset: pending.password_reset,
        changed: false,
        home_realm_action: &crate::federation::discover::action(ctx, data),
        home_realm_none: false,
    };
    pages.sign_in_data(data, &form, &origin_of(&pending.grant.redirect_uri))
}

/// One request's step 5.
struct Request<'a> {
    state: &'a Identity,
    ctx: &'a TenantCtx,
    tenant: TenantId,
    values: &'a Values,
    method: &'a SignInMethod,
    email: &'a str,
    /// The pending request's KV key (`p.<hex>`); the link keeps the hex.
    pending_key: String,
    /// `sha256(binding)` of the browser that asked.
    binding_hash: String,
}

impl Request<'_> {
    async fn decide(&self) -> Result<Requested, Unavailable> {
        let deadline = Instant::now() + self.state.settings.platform().delivery().decision_deadline;
        timeout_at(deadline, self.run(deadline))
            .await
            .map_err(|_| Unavailable)?
    }

    async fn run(&self, deadline: Instant) -> Result<Requested, Unavailable> {
        let scope = crate::store::scope(self.tenant);
        let found = {
            let mut tx = self
                .state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:magic_link"))
                .await?;
            let found = core_identity_data::signin::by_email(&mut tx, self.email).await?;
            tx.commit().await?;
            found
        };
        let Some((found, status)) = found else {
            return Ok(Requested::Refused(None, Reason::UnknownLogin));
        };
        let user = found.user_id;
        if status != "ACTIVE" {
            return Ok(Requested::Refused(Some(user), Reason::InactiveUser));
        }
        // Kn-dev spec p9/02 R33: the method allows at least one of the user's live assignments.
        let live = crate::assignments::live_of(self.state, self.tenant.as_uuid(), user, Some(self.email))
            .await
            .map_err(|_| Unavailable)?;
        if !crate::assignments::allows_any(self.method, &found.user_type, &live) {
            return Ok(Requested::Refused(Some(user), Reason::MethodNotOffered));
        }
        loop {
            let observation = match self
                .state
                .core
                .security_subject(self.tenant.as_uuid(), user, deadline)
                .await
            {
                Ok(observation) => observation,
                Err(security::Error::NotFound) => return Ok(Requested::Refused(Some(user), Reason::InactiveUser)),
                Err(_) => return Err(Unavailable),
            };
            // A grant holder gets no link (C11), whoever asks.
            if observation.platform_admin() {
                return Ok(Requested::Refused(Some(user), Reason::MethodNotOffered));
            }
            let mut tx = self
                .state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:magic_link"))
                .await?;
            let lock = fence::lock(&mut tx, user, deadline).await?;
            let current = match fence::target(&mut tx, &lock, &observation, deadline).await {
                Ok(Some(current)) => current,
                Ok(None) => {
                    tx.rollback().await?;
                    return Ok(Requested::Refused(Some(user), Reason::InactiveUser));
                }
                Err(fence::Error::Replan) => {
                    tx.rollback().await?;
                    continue;
                }
                Err(fence::Error::Unavailable) => return Err(Unavailable),
            };
            if !(current.row.tenant_active && current.row.status == "ACTIVE") || current.recipient() != Some(self.email)
            {
                tx.rollback().await?;
                return Ok(Requested::Refused(Some(user), Reason::InactiveUser));
            }
            if current.protected {
                tx.rollback().await?;
                return Ok(Requested::Refused(Some(user), Reason::MethodNotOffered));
            }
            // The offer again, on the locked row: the type may have changed (the assignments are
            // the ones read above; a later change reaches the grant through the sweeps, R29, R30).
            let fresh = core_identity_data::signin::by_id(&mut tx, user).await?;
            let offered = fresh
                .as_ref()
                .is_some_and(|(row, _)| crate::assignments::allows_any(self.method, &row.user_type, &live));
            if !offered {
                tx.rollback().await?;
                return Ok(Requested::Refused(Some(user), Reason::MethodNotOffered));
            }
            // Under the lock, so parallel requests count in turn (finding 2).
            let created = store::created_within(&mut tx, &lock, self.values.magic_link_window()).await?;
            if created >= self.values.magic_link_max_per_window() {
                tx.rollback().await?;
                return Ok(Requested::Refused(Some(user), Reason::Throttled));
            }
            self.mint(tx, lock, &current).await?;
            return Ok(Requested::Minted);
        }
    }

    /// Mints the link and commits its mail intent, in the transaction that holds `lock`.
    async fn mint(
        &self,
        mut tx: kn_db::TenantTx<'_>,
        lock: UserLock,
        current: &fence::Current,
    ) -> Result<(), Unavailable> {
        use crate::delivery::store as delivery;
        use std::collections::BTreeMap;
        let user = lock.user();
        let tenant = self.tenant.as_uuid();
        let recipient = current.recipient().ok_or(Unavailable)?;
        let epoch = delivery::credential_epoch(&mut tx, &lock).await?;
        let token = crate::claim::new_token();
        let link = Uuid::now_v7();
        let intent = Uuid::now_v7();
        let expires_at = current.now + self.values.magic_link_ttl();
        let identity =
            IntentIdentity::new(tenant, intent, user, Some(link), Purpose::MagicLink).map_err(|_| Unavailable)?;
        // Kn-dev spec p9/08 R17, C8: the recipient's node, never the sign-in page's.
        let node = crate::delivery::node::of_recipient(&mut tx, &lock).await?;
        let action = crate::delivery::node::link(url(&self.ctx.issuer, &token.token), node);
        let expires = expires_at.to_string();
        let mut variables = BTreeMap::from([("actionUrl", action.expose().as_str()), ("expiresAt", expires.as_str())]);
        if let Some(name) = current.row.first_name.as_deref().filter(|name| !name.trim().is_empty()) {
            variables.insert("firstName", name);
        }
        let limit = self.state.settings.platform().delivery().max_request_bytes;
        let request = FrozenRequest::freeze(identity, recipient, variables, node, limit).map_err(|_| Unavailable)?;
        let envelope = self
            .state
            .delivery_key
            .seal(identity, &request)
            .map_err(|_| Unavailable)?;
        let pending_hex = self.pending_key.strip_prefix("p.").unwrap_or(&self.pending_key);
        let revoked = delivery::insert_link(
            &mut tx,
            &lock,
            delivery::NewLink {
                id: link,
                row: sql::NewLink {
                    user_id: user,
                    token_hash: &token.hash,
                    login: recipient,
                    expires_at,
                    created_by_tenant_id: None,
                    created_by_user_id: None,
                    minted_by_platform_admin: false,
                },
                purpose: Purpose::MagicLink,
                generation: &current.generation,
                credential_epoch: epoch,
                resume: Some((pending_hex, &self.binding_hash)),
                headless: None,
                activates: false,
            },
        )
        .await?;
        delivery::insert_intent(
            &mut tx,
            &lock,
            delivery::NewIntent {
                identity,
                work: None,
                generation: &current.generation,
                credential_epoch: epoch,
                protected: current.protected,
                envelope: &envelope,
                expires_at: Some(expires_at),
                org_node: node,
            },
        )
        .await?;
        let wake = crate::delivery::queue::wake(
            &self.state.outbox,
            &mut tx,
            &lock,
            intent,
            &kn_nats::EventContext::default(),
        )
        .await?;
        let mut staged = Staged::new();
        links::stage_minted(
            &self.state.audit,
            &mut tx,
            &mut staged,
            &Acting::system(),
            user,
            link,
            expires_at,
            Purpose::MagicLink,
        )
        .await
        .map_err(|_| Unavailable)?;
        crate::store::revoke::Revocations::new()
            .commit_audited(&self.state.outbox, tx, vec![wake], staged, &self.state.audit)
            .await
            .map_err(|_| Unavailable)?;
        for old in revoked {
            crate::claim::audit("claim_link.revoked", old, tenant, user, None, Some("superseded"));
        }
        crate::claim::audit("claim_link.minted", link, tenant, user, None, None);
        Ok(())
    }
}

// -------------------------------------------------------------------------------------------
// The landing
// -------------------------------------------------------------------------------------------

/// `GET I/magic-link/continue`: the Continue form and the landing cookie. A `GET` never redeems
/// (C8), so a mail scanner that fetches the link spends nothing.
pub async fn landing(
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
    // Kn-dev spec p9/08 R15 (c): the mailed link's `kn_org_node` brands the landing and its post.
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    let pages = tenant_pages_at(&state, &ctx, &headers, node).await;
    let values = state.settings.platform();
    let spec = cookie_spec(&state, &ctx, &values);
    let tenant_values = match ctx.tenant_id() {
        Some(id) => state.settings.tenant(id).await.ok(),
        None => None,
    };
    let Some(tenant_values) = tenant_values else {
        return pages.unavailable();
    };
    let value = random_token();
    let csrf = sha256_hex(value.as_bytes());
    let action = with_node(&ctx.path(REDEEM), pages.node());
    let mut response = pages.magic_link_continue(&action, &csrf, &redirect_origins(&tenant_values, &ctx));
    set_cookie(&mut response, &set_landing_cookie(&spec, &value, LANDING_MAX_AGE));
    response
}

/// The origins a redeem may redirect to, which the landing's `form-action` lists (Chromium
/// applies `form-action` to every redirect of a form navigation, finding 15): the tenant's shell
/// and each usable client's redirect URIs (a resumed request ends at its client).
fn redirect_origins(values: &Values, ctx: &TenantCtx) -> String {
    let mut origins: Vec<String> = Vec::new();
    let candidates = shell_sign_in(values, ctx)
        .into_iter()
        .chain(values.clients().into_iter().flat_map(|c| c.redirect_uris));
    for uri in candidates {
        let origin = origin_of(&uri);
        if origin.starts_with("http") && !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    origins.join(" ")
}

// -------------------------------------------------------------------------------------------
// The redemption
// -------------------------------------------------------------------------------------------

/// `POST I/magic-link/redeem`: one attempt, detached, under the pre-authentication admission.
pub async fn redeem(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = tokio::time::Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    // R15 (c): the landing's action carries its node.
    let query = uri.query().map(str::to_owned);
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| redeem_attempt(task, attempt, ctx, headers, body, query),
    )
    .await
}

/// What the redemption decided under the user's lock.
enum Redeemed {
    /// The link no longer opens (redeemed, revoked or expired meanwhile).
    Expired,
    /// The user is no longer eligible: the link was revoked `ineligible`.
    Ineligible(Reason),
    /// Another browser: the confirmation page, with the one-time `confirm`.
    Confirm(String),
    /// The user has a second factor, which this landing cannot ask for (kn-dev spec p5/05 C1).
    MfaRequired,
    /// A session started: where to go.
    SignedIn {
        /// The absolute `Location`, or none for the "You are signed in" page.
        location: Option<String>,
        /// `Set-Cookie` of the new session.
        cookie: String,
    },
}

#[allow(clippy::too_many_lines, reason = "the redeem's steps, in order")]
async fn redeem_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
    query: Option<String>,
) -> Response {
    let branding = Branding::page(query.as_deref());
    let pages = tenant_pages_at(&state, &ctx, &headers, branding_node(ctx.id(), branding)).await;
    if !attempt.admit(&ctx, &headers).await {
        return pages.unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return pages.unavailable();
    };
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (token, csrf, confirm) = (field("token"), field("csrf"), field("confirm"));
    let values = state.settings.platform();
    let (Some(scope), Some(tenant_id)) = (ctx.scope(), ctx.tenant_id()) else {
        attempt.pad().await;
        return pages.unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        attempt.pad().await;
        return pages.unavailable();
    };
    attempt.set_floor(tenant_values.min_failure());
    let spec = cookie_spec(&state, &ctx, &values);
    let shell = shell_sign_in(&tenant_values, &ctx);
    let expired = |pages: &Pages| {
        let mut response = pages.magic_link_expired(shell.as_deref());
        set_cookie(&mut response, &clear_landing_cookie(&spec));
        response
    };
    // Step 1: the landing cookie (C8). The link is not looked up.
    let landing = session::read_cookie(&headers, &landing_cookie_name(&spec));
    if csrf.is_empty() || landing.as_deref().map(|value| sha256_hex(value.as_bytes())).as_deref() != Some(csrf.as_str())
    {
        let outcome = Outcome::SignIn {
            login: String::new(),
            user: None,
            client_id: None,
            auth_method: None,
            federation: None,
        };
        return if settle(
            &attempt,
            decided,
            outcome,
            Failure::Other(Reason::MagicLinkInvalid),
            &tenant_values,
        )
        .await
        {
            pages.sign_in_error(NO_REQUEST)
        } else {
            pages.unavailable()
        };
    }
    // Step 2: the link, in the issuer path's tenant.
    let Some(hash) = crate::claim::hash_of(&token) else {
        return if settle_redeem(&attempt, decided, Refused::Malformed, &tenant_values).await {
            expired(&pages)
        } else {
            pages.unavailable()
        };
    };
    let deadline = Instant::now() + values.delivery().decision_deadline;
    let found = timeout_at(deadline, async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:magic_link"))
            .await
            .ok()?;
        tx.bound_security_deadline(deadline).ok()?;
        let link = sql::open_link(&mut tx, &hash, false).await.ok()?;
        let columns = match &link {
            Some(link) => store::columns(&mut tx, link.id, false).await.ok()?,
            None => None,
        };
        tx.commit().await.ok()?;
        Some(link.zip(columns))
    })
    .await
    .ok()
    .flatten();
    let Some(found) = found else {
        attempt.pad().await;
        return pages.unavailable();
    };
    let copy = Secret::new(*hash.expose());
    let Some((link, columns)) = found.filter(|(link, _)| {
        // A link-code (kn-dev spec p5/11) is redeemed only at the token endpoint: here it is
        // an expired link, neither spent nor revoked.
        matches!(link.purpose.as_str(), "MAGIC_LINK" | "PORTAL_INVITE") && link.client_id.is_none()
    }) else {
        return if settle_redeem(&attempt, decided, Refused::Token(copy), &tenant_values).await {
            expired(&pages)
        } else {
            pages.unavailable()
        };
    };
    // Step 3: the sign-in data (fail closed).
    let Some(data) = form_data(&state, &ctx, &headers, branding).await else {
        attempt.pad().await;
        return state.pages.for_tenant(&ctx.tenant.name).unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    // Step 4's question, asked outside every lock: does this browser hold the request that asked?
    let cookie = session::read_cookie(&headers, &spec.name);
    let resumed = match (&columns.pending_key, &columns.binding_hash, cookie.as_deref()) {
        (Some(key), Some(binding_hash), Some(cookie)) => {
            let binding = session::binding(cookie);
            match state
                .kv
                .read::<Pending>(Bucket::Pending, &format!("p.{key}"), state.clock.now())
                .await
            {
                Ok(Some(read))
                    if read.value.tenant_id == ctx.id()
                        && read.value.binding == binding
                        && sha256_hex(binding.as_bytes()) == *binding_hash =>
                {
                    Some(read.value)
                }
                Ok(_) => None,
                Err(_) => {
                    attempt.pad().await;
                    return pages.unavailable();
                }
            }
        }
        _ => None,
    };
    let redemption = Redemption {
        state: &state,
        attempt: &attempt,
        ctx: &ctx,
        tenant: tenant_id,
        values: &tenant_values,
        data: &data,
        link: &link,
        hash: &hash,
        confirm: &confirm,
        resumed: resumed.as_ref(),
        shell: shell.as_deref(),
        browser: cookie.as_deref().and_then(session::parse),
    };
    let outcome = timeout_at(deadline, redemption.run(deadline))
        .await
        .map_err(|_| Unavailable)
        .and_then(|outcome| outcome);
    match outcome {
        Err(Unavailable) => {
            attempt.pad().await;
            pages.unavailable()
        }
        Ok(Redeemed::Expired) => {
            if settle_redeem(&attempt, decided, Refused::Token(copy), &tenant_values).await {
                expired(&pages)
            } else {
                pages.unavailable()
            }
        }
        Ok(Redeemed::MfaRequired) => {
            let outcome = Outcome::SignIn {
                login: link.login.clone(),
                user: Some(link.user_id),
                client_id: None,
                auth_method: None,
                federation: None,
            };
            if settle(
                &attempt,
                decided,
                outcome,
                Failure::Other(Reason::MfaRequired),
                &tenant_values,
            )
            .await
            {
                expired(&pages)
            } else {
                pages.unavailable()
            }
        }
        Ok(Redeemed::Ineligible(reason)) => {
            let outcome = Outcome::SignIn {
                login: link.login.clone(),
                user: Some(link.user_id),
                client_id: None,
                auth_method: None,
                federation: None,
            };
            if settle(&attempt, decided, outcome, Failure::Other(reason), &tenant_values).await {
                expired(&pages)
            } else {
                pages.unavailable()
            }
        }
        Ok(Redeemed::Confirm(value)) => {
            attempt.pad().await;
            pages.magic_link_confirm(
                &with_node(&ctx.path(REDEEM), pages.node()),
                &token,
                &csrf,
                &value,
                &mask(&link.login),
                shell.as_deref().map(origin_of).as_deref(),
            )
        }
        Ok(Redeemed::SignedIn { location, cookie }) => {
            if let Err(error) = state.core.record_login(ctx.id(), link.user_id).await {
                tracing::warn!(%error, "recording the login failed; the sign-in stands");
            }
            crate::claim::audit("claim_link.redeemed", link.id, ctx.id(), link.user_id, None, None);
            tracing::info!(
                target: "security",
                action = "sign_in.succeeded",
                tenant_id = %ctx.id(),
                user_id = %link.user_id,
                "sign-in"
            );
            let mut response = match location {
                Some(location) => redirect(StatusCode::SEE_OTHER, &location),
                None => pages.magic_link_signed_in(),
            };
            set_cookie(&mut response, &cookie);
            set_cookie(&mut response, &clear_landing_cookie(&spec));
            response
        }
    }
}

/// One redemption's steps 3 to 6, under the user's lock.
struct Redemption<'a> {
    state: &'a Identity,
    attempt: &'a Attempt,
    ctx: &'a TenantCtx,
    tenant: TenantId,
    values: &'a Values,
    data: &'a SignInData,
    link: &'a sql::OpenLink,
    hash: &'a Secret<[u8; 32]>,
    confirm: &'a str,
    /// The pending request this browser holds, when it is the one that asked for the link.
    resumed: Option<&'a Pending>,
    shell: Option<&'a str>,
    /// The browser's session cookie, when it names a session.
    browser: Option<CookieValue>,
}

impl Redemption<'_> {
    #[allow(clippy::too_many_lines, reason = "the redeem's steps under one lock")]
    async fn run(&self, deadline: Instant) -> Result<Redeemed, Unavailable> {
        let user = self.link.user_id;
        let scope = crate::store::scope(self.tenant);
        let generation = self.link.subject_generation.as_deref().ok_or(Unavailable)?;
        // Kn-dev spec p9/02 R33: the user's live assignments, read before the lock (no core call
        // under it); the method must allow one, and MFA is judged on the one the grant will bind.
        let looked_up =
            crate::assignments::live_of(self.state, self.tenant.as_uuid(), user, Some(self.link.login.as_str()))
                .await
                .map_err(|_| Unavailable)?;
        loop {
            let mut live = looked_up.clone();
            let observation = match self
                .state
                .core
                .security_subject(self.tenant.as_uuid(), user, deadline)
                .await
            {
                Ok(value) => Some(value),
                Err(security::Error::NotFound) => None,
                Err(_) => return Err(Unavailable),
            };
            let mut tx = self
                .state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:magic_link"))
                .await?;
            let lock = fence::lock_activating(&mut tx, user, deadline, self.link.activates_user).await?;
            let current = match &observation {
                Some(observation) => match fence::target(&mut tx, &lock, observation, deadline).await {
                    Ok(value) => value,
                    Err(fence::Error::Replan) => {
                        tx.rollback().await?;
                        continue;
                    }
                    Err(fence::Error::Unavailable) => return Err(Unavailable),
                },
                None => None,
            };
            // The link again, locked: it may have been spent meanwhile.
            let Some(open) = sql::open_link(&mut tx, self.hash, true).await? else {
                tx.rollback().await?;
                return Ok(Redeemed::Expired);
            };
            let Some(columns) = store::columns(&mut tx, open.id, true).await? else {
                tx.rollback().await?;
                return Ok(Redeemed::Expired);
            };
            if open.id != self.link.id
                || open.user_id != user
                || open.purpose != self.link.purpose
                || open.activates_user != self.link.activates_user
            {
                tx.rollback().await?;
                return Ok(Redeemed::Expired);
            }
            // Kn-dev spec p9/07 R22 (decided 2026-12-13): an invitation's portal invite activates
            // the `PORTAL` user it created, which is `PENDING_ACTIVATION` until then; its
            // assignments are read here, under the lock (core's lookup answers only an `ACTIVE`
            // user's).
            let activating = self.link.activates_user
                && self.link.purpose == "PORTAL_INVITE"
                && current
                    .as_ref()
                    .is_some_and(|current| current.invitee_pending() && current.row.user_type == "PORTAL");
            if activating {
                live = crate::delivery::node::invitee_live(&mut tx, &lock)
                    .await
                    .map_err(|_| Unavailable)?;
            }
            // Eligibility: ACTIVE (or the invitee this link activates), unchanged since the mint,
            // offered, not a grant holder.
            let fresh = core_identity_data::signin::by_id(&mut tx, user).await?;
            let refusal = match (&current, &fresh) {
                (Some(current), Some((row, _))) => {
                    if !(current.row.tenant_active && (current.row.status == "ACTIVE" || activating))
                        || current.generation.as_str() != generation
                        || current.recipient() != Some(self.link.login.as_str())
                    {
                        Some(Reason::InactiveUser)
                    } else if current.protected || self.data.magic_link_allowing(&row.user_type, &live).is_none() {
                        Some(Reason::MethodNotOffered)
                    } else {
                        None
                    }
                }
                _ => Some(Reason::InactiveUser),
            };
            if let Some(reason) = refusal {
                store::revoke_ineligible(&mut tx, &lock, self.link.id).await?;
                let mut staged = Staged::new();
                links::stage_revoked(&self.state.audit, &mut tx, &mut staged, &Acting::system(), user)
                    .await
                    .map_err(|_| Unavailable)?;
                staged.commit(&self.state.audit, tx).await.map_err(|_| Unavailable)?;
                crate::claim::audit(
                    "claim_link.revoked",
                    self.link.id,
                    self.tenant.as_uuid(),
                    user,
                    None,
                    Some("ineligible"),
                );
                return Ok(Redeemed::Ineligible(reason));
            }
            let (Some(current), Some((row, _))) = (current, fresh) else {
                return Err(Unavailable);
            };
            let Some(method) = self.data.magic_link_allowing(&row.user_type, &live) else {
                return Err(Unavailable);
            };
            let profile = crate::assignments::mfa_profile(
                method,
                &row.user_type,
                &live,
                self.resumed.and_then(|pending| pending.org_assignment),
                true,
                row.profile_name.as_deref(),
            );
            // kn-dev spec p5/05 C1: the second factor follows a magic link too. A `magic-link` row
            // serves only the rule `never`, so only an enrolled user has a step; this landing has no
            // page for it yet, so it fails closed: nothing is redeemed or started (spec §10).
            let done =
                match crate::mfa::decide(&mut tx, &lock, method, profile, crate::mfa::rule::Idp::default()).await? {
                    crate::mfa::Decision::Done(done) => done,
                    crate::mfa::Decision::Step(_) => {
                        tx.rollback().await?;
                        return Ok(Redeemed::MfaRequired);
                    }
                };
            // Step 4: another browser confirms the account first (login CSRF, C8).
            let confirmed = !self.confirm.is_empty()
                && columns.confirm_hash.as_ref().map(|h| *h.expose()) == Some(sha256(self.confirm.as_bytes()))
                && columns.confirm_expires_at.is_some_and(|end| end > current.now);
            if self.resumed.is_none() && !confirmed {
                let value = random_token();
                let digest = Secret::new(sha256(value.as_bytes()));
                store::set_confirm(&mut tx, &lock, self.link.id, &digest, CONFIRM_TTL).await?;
                tx.commit().await?;
                return Ok(Redeemed::Confirm(value));
            }
            // Step 5: redeem, revoke the other open links, replace the session.
            if !sql::redeem_link(&mut tx, self.link.id).await? {
                tx.rollback().await?;
                return Ok(Redeemed::Expired);
            }
            // The invitee becomes `ACTIVE` with the session the link starts, in this transaction:
            // a refused activation (the row changed under the lock's reads) starts nothing.
            if activating && !core_identity_data::signin::activate_invitee(&mut tx, user).await? {
                tx.rollback().await?;
                return Ok(Redeemed::Expired);
            }
            let superseded = sql::supersede_credential_links(&mut tx, user).await?;
            store::cancel_mail(&mut tx, &lock, &superseded).await?;
            store::cancel_mail(&mut tx, &lock, &[self.link.id]).await?;
            let mut other_session = None;
            if let Some(CookieValue::Session { user: holder, id }) = &self.browser {
                let key = session::session_key(self.ctx.id(), *holder, id);
                if *holder == user {
                    session::purge(&self.state.kv, &tx, &lock, &key)
                        .await
                        .map_err(|_| Unavailable)?;
                } else {
                    other_session = Some((*holder, key));
                }
            }
            let mut new_session = Session::new(
                self.state.clock.now(),
                current.now,
                row.user_type.clone(),
                self.values.session_max_age(),
            );
            new_session.acr = None;
            new_session.auth_method = Some(method.name.clone());
            let started = crate::oidc::signin::start_session_with(
                self.state,
                self.ctx,
                self.values,
                user,
                new_session,
                &done,
                &tx,
                &lock,
            )
            .await
            .map_err(|_| Unavailable)?;
            let client_id = self.resumed.map(|pending| pending.grant.client_id.clone());
            let mut audit = Staged::new();
            let activated = activating.then(|| events::invitee_activated(user));
            for builder in [
                events::sign_in_link_succeeded(user, client_id.as_deref(), &method.name, &self.link.purpose),
                events::claim_link_redeemed(user, self.link.id, &self.link.purpose),
            ]
            .into_iter()
            .chain(activated)
            {
                let event = self.attempt.stamp(builder).build().map_err(|_| Unavailable)?;
                audit
                    .enqueue(&self.state.audit, &mut tx, event)
                    .await
                    .map_err(|_| Unavailable)?;
            }
            links::stage_revoked(&self.state.audit, &mut tx, &mut audit, &Acting::user(user), user)
                .await
                .map_err(|_| Unavailable)?;
            audit.commit(&self.state.audit, tx).await.map_err(|_| Unavailable)?;
            for old in &superseded {
                crate::claim::audit(
                    "claim_link.revoked",
                    *old,
                    self.tenant.as_uuid(),
                    user,
                    None,
                    Some("superseded"),
                );
            }
            if let Some((holder, key)) = other_session {
                self.purge_other(holder, &key, deadline).await;
            }
            // Step 6: where it goes. Every `Location` is absolute.
            let location = match self.resumed {
                Some(pending) => restart_location(&self.ctx.issuer, &self.ctx.issuer_path, &pending.authorize_url),
                // Kn-dev spec p5/11 → Invites land on the frontend: a portal user goes to the
                // landing app's `initiateLoginUri` with `iss` (OIDC Core §4).
                None if row.user_type == "PORTAL" => landing_app(self.state, self.ctx, self.values),
                None => None,
            }
            .or_else(|| self.shell.map(str::to_owned));
            let cookie = cookie_spec(self.state, self.ctx, &self.state.settings.platform())
                .set(&format!("{user}.{}", started.id), self.values.session_max_age());
            return Ok(Redeemed::SignedIn { location, cookie });
        }
    }

    /// Ends the browser's session of another user (09b), under that user's lock in a transaction
    /// of its own. Best effort: the new cookie replaces it, and its record expires.
    async fn purge_other(&self, holder: Uuid, key: &str, deadline: Instant) {
        let scope = crate::store::scope(self.tenant);
        let purged = async {
            let mut tx = self
                .state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:magic_link"))
                .await
                .ok()?;
            let lock = fence::lock(&mut tx, holder, deadline).await.ok()?;
            session::purge(&self.state.kv, &tx, &lock, key).await.ok()?;
            tx.commit().await.ok()
        }
        .await;
        if purged.is_none() {
            tracing::warn!("the browser's previous session could not be purged; its record expires");
        }
    }
}

/// The `initiateLoginUri` of the active app `identity.portal.landing-app` names, with `iss=<I>`
/// appended; `None` when the setting is unset or the app is unknown, inactive or has none.
pub fn landing_app(state: &Identity, ctx: &TenantCtx, values: &Values) -> Option<String> {
    let name = values.portal_landing_app()?;
    let app = state.connected_apps.app_named(ctx.id(), &name)?;
    if !app.active {
        return None;
    }
    let mut uri = url::Url::parse(app.initiate_login_uri.as_deref()?).ok()?;
    uri.query_pairs_mut().append_pair("iss", &ctx.issuer);
    Some(uri.into())
}

#[cfg(test)]
mod tests;
