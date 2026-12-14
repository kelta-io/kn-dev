//! Password recovery and email verification (kn-dev spec p5/03).
//!
//! - `GET`/`POST I/forgot-password`: the request page and the request. The answer is the same
//!   page for every address, no sooner than the failure floor (C4); only a recoverable user's
//!   request mints a `PASSWORD_RESET` claim link and its `user.password_recovery` intent, in one
//!   `TenantTx` under the user lock taken with a bounded try. Every refusal is a coalesced
//!   `password-reset.refused` entry; no reason reaches the browser, a log line or a metric.
//! - The reset is the claim page ([`crate::claim`], [`crate::delivery::redeem`]); this module adds
//!   the recoverability check it re-runs ([`unrecoverable`]), the stamp after a mailed link's
//!   redemption ([`stamp_after_redeem`]) and the same-browser resume ([`resume_after_reset`]).
//! - `GET`/`POST I/verify-email`: the verification landing and its redemption: core's stamp
//!   first, then a conditional redeem.
//! - `POST I/email-verifications` is [`crate::delivery::commands::Command::Verify`].

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::{TenantId, TenantTx};
use kn_service::RequestId;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::attempt::{Attempt, Decided, detach};
use crate::audit::coalesce::{self, Extra, Observation, RESET_REFUSED};
use crate::audit::events;
use crate::audit::links::{self, Acting};
use crate::audit::outcome::{Refused, settle_redeem};
use crate::core_client::CoreError;
use crate::core_client::security::{self, Generation};
use crate::core_client::sign_in::SignInData;
use crate::delivery::crypto::{FrozenRequest, Identity as IntentIdentity, Purpose};
use crate::delivery::notify::Stamp;
use crate::delivery::{fence, store};
use crate::oidc::{PENDING_OVERHEAD_BYTES, Pending, pending_key};
use crate::pages::branding::with_node;
use crate::pages::read::{request_locales, sign_in_data_at, tenant_pages_at};
use crate::pages::{Branding, ForgotForm, branding_node};
use crate::settings::Values;
use crate::store::kv::{Bucket, Expires};
use crate::store::revoke::Revocations;
use crate::store::sql::{self, OpenLink, UserLock};
use crate::web::{AppState, Identity, TenantCtx, pairs, resolve, single};

/// The revoke reason and refusal reason of a user who may not recover by mail (Terms).
pub const NOT_RECOVERABLE: &str = "not-recoverable";
/// `via` of the events a reset records.
pub const VIA_PASSWORD_RESET: &str = "PASSWORD_RESET";
/// `I/forgot-password`.
pub const FORGOT_PATH: &str = "/forgot-password";
/// `I/verify-email`.
pub const VERIFY_PATH: &str = "/verify-email";
/// The longest address a request takes (request step 2).
pub const MAX_EMAIL_CHARS: usize = 320;
/// The refusal reasons of `password-reset.refused` (C15).
pub const UNKNOWN_LOGIN: &str = "unknown-login";
/// The user is not `ACTIVE`.
pub const INACTIVE_USER: &str = "inactive-user";
/// The lock was not taken in time, or a window is spent.
pub const THROTTLED: &str = "throttled";
/// An admin reset is open, or an invite while the user has a password.
pub const LINK_OPEN: &str = "link-open";
/// The pause between two tries of the user lock.
const LOCK_RETRY: Duration = Duration::from_millis(10);

/// The verification link `I/verify-email#<token>` (C2).
pub fn verify_url(issuer: &str, token: &Secret<String>) -> Secret<String> {
    Secret::new(format!("{issuer}{VERIFY_PATH}#{}", token.expose()))
}

/// The shell's sign-in, `<platform.ui-base-url or platform.public-base-url>/<slug>/login`.
pub fn shell_login(values: &Values, slug: &str) -> Option<String> {
    values.ui_base_url().map(|base| format!("{base}/{slug}/login"))
}

/// The shell's tokens page, for the reset's `#tokens-notice` (review finding 13).
pub fn shell_tokens(values: &Values, slug: &str) -> Option<String> {
    values.ui_base_url().map(|base| format!("{base}/{slug}/account/tokens"))
}

/// The `password` method is offered to an `INTERNAL` user holding these live assignments (Terms:
/// recoverable): it allows at least one of them (kn-dev spec p9/02 R33).
pub fn offers_password(data: &SignInData, user_type: &str, live: &[crate::core_client::LiveAssignment]) -> bool {
    user_type == "INTERNAL"
        && data
            .password_method()
            .is_some_and(|method| crate::assignments::allows_any(method, user_type, live))
}

/// Reset step 3's facts that live outside kn-identity's tables: the switch, the user's type and
/// profile against the `password` method, and the grant-holder bit. `Some(reason)` revokes.
///
/// # Errors
///
/// Core, the settings or the sign-in data could not be read.
pub async fn unrecoverable(state: &Identity, tenant: TenantId, user: Uuid) -> Result<Option<&'static str>, CoreError> {
    let values = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|_| CoreError::Unavailable("settings".to_owned()))?;
    if !values.recovery().enabled {
        return Ok(Some(NOT_RECOVERABLE));
    }
    // Kn-dev spec p9/02 C14: the platform-admin flag needs the root read; R33: the method is judged
    // on the live assignments.
    let principal = match state
        .core
        .principal_at(tenant.as_uuid(), user, crate::core_client::At::Root)
        .await
    {
        Ok(principal) => principal,
        Err(CoreError::NotFound) => return Ok(Some("user-changed")),
        Err(error) => return Err(error),
    };
    let data = state
        .core
        .sign_in_data(tenant.as_uuid(), crate::core_client::sign_in::Query::default(), &[])
        .await
        .map_err(|_| CoreError::Unavailable("sign-in data".to_owned()))?;
    let live = crate::assignments::live_of(state, tenant.as_uuid(), user, principal.email.as_deref()).await?;
    let recoverable = !principal.platform_admin && offers_password(&data, &principal.user_type, &live);
    Ok((!recoverable).then_some(NOT_RECOVERABLE))
}

/// The same-browser resume (C5): written in `KN_IDENTITY_PENDING` as `r.<binding>` by a reset
/// redeemed in the browser of the request's pending sign-in, and taken by the next authorize in
/// that browser, which shows `#password-reset-notice` and the login (review finding 20).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetNotice {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The user's login, pre-filled.
    pub login: String,
    /// The pending request's end.
    pub expires_at: Timestamp,
}

impl Expires for ResetNotice {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// The KV key of a browser's reset notice.
pub fn notice_key(binding: &str) -> String {
    format!("r.{binding}")
}

/// The browser binding of this request: the SHA-256 of its session cookie, when it has one.
fn browser_binding(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap) -> Option<String> {
    let spec = crate::oidc::signin::cookie_spec(state, ctx, &state.settings.platform());
    crate::session::read_cookie(headers, &spec.name).map(|cookie| crate::session::binding(&cookie))
}

/// The authorize side of the resume: takes this browser's reset notice for `ctx`'s tenant.
pub async fn take_notice(state: &Identity, ctx: &TenantCtx, binding: &str) -> Option<String> {
    let key = notice_key(binding);
    let read = state
        .kv
        .read::<ResetNotice>(Bucket::Pending, &key, state.clock.now())
        .await
        .ok()
        .flatten()?;
    if read.value.tenant_id != ctx.id() {
        return None;
    }
    state.kv.take(Bucket::Pending, &key, read.revision).await.ok()?;
    Some(read.value.login)
}

/// A pending request of `ctx`'s tenant that is still open.
async fn open_pending(state: &Identity, ctx: &TenantCtx, id: &str) -> Option<Pending> {
    let read = state
        .kv
        .read::<Pending>(Bucket::Pending, &pending_key(id), state.clock.now())
        .await
        .ok()
        .flatten()?;
    (read.value.tenant_id == ctx.id()).then_some(read.value)
}

/// The reset's answer link (reset step 6): the issuer origin plus the pending request's
/// `authorize_url` when the link carries a pending request that is still open and bound to this
/// browser, after the notice for it was written; `None` otherwise.
pub async fn resume_after_reset(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    link: &OpenLink,
) -> Option<String> {
    let (Some(key), Some(bound)) = (link.pending_key.as_deref(), link.binding_hash.as_deref()) else {
        return None;
    };
    let binding = browser_binding(state, ctx, headers)?;
    let read = state
        .kv
        .read::<Pending>(Bucket::Pending, &format!("p.{key}"), state.clock.now())
        .await
        .ok()
        .flatten()?;
    let pending = read.value;
    if pending.tenant_id != ctx.id()
        || pending.binding != binding
        || crate::util::sha256_hex(binding.as_bytes()) != bound
    {
        return None;
    }
    let ttl = pending
        .expires_at
        .duration_since(state.clock.now())
        .try_into()
        .ok()
        .filter(|ttl: &Duration| !ttl.is_zero())?;
    let notice = ResetNotice {
        tenant_id: ctx.id(),
        login: link.login.clone(),
        expires_at: pending.expires_at,
    };
    let key = notice_key(&binding);
    let _ = state.kv.remove(Bucket::Pending, &key).await;
    state
        .kv
        .create(Bucket::Pending, &key, &notice, ttl, PENDING_OVERHEAD_BYTES)
        .await
        .ok()?;
    let url = ctx.url("");
    let origin = url.strip_suffix(ctx.path("").as_str()).unwrap_or(&url);
    Some(format!("{origin}{}", pending.authorize_url))
}

/// Reset step 5 and "Which links verify": after a mailed link's redemption committed, core
/// stamps the link's `login` verified; on `204` `email.verified` is recorded and the user's open
/// verification link is revoked (`superseded`, review finding 8). A failure is a `WARN` line and
/// `identity_email_verification_stamp_failed_total`; the redemption stands.
pub async fn stamp_after_redeem(state: &Identity, tenant: TenantId, user: Uuid, login: &str, purpose: Purpose) {
    let timeout = state.settings.platform().core_timeout();
    match state.notify.stamp_email(tenant.as_uuid(), user, login, timeout).await {
        Ok(Stamp::Stamped) => {
            if record_verified(state, tenant, user, purpose, None).await.is_err() {
                tracing::warn!(tenant_id = %tenant.as_uuid(), user_id = %user, "email verified, its audit entry failed");
            }
        }
        Ok(Stamp::Gone | Stamp::Changed) => {}
        Err(_) => {
            metrics_stamp_failed(tenant, user);
        }
    }
}

fn metrics_stamp_failed(tenant: TenantId, user: Uuid) {
    tracing::warn!(tenant_id = %tenant.as_uuid(), user_id = %user, "email verification stamp failed");
    crate::metrics::email_verification_stamp_failed();
}

/// `email.verified` (`via` the purpose) and, under the user lock, the open verification link
/// revoked `superseded`; with `redeem`, that link is redeemed first by a conditional update and
/// `false` means a parallel post won (verify step 4).
async fn record_verified(
    state: &Identity,
    tenant: TenantId,
    user: Uuid,
    purpose: Purpose,
    redeem: Option<Uuid>,
) -> Result<bool, ()> {
    let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
    tokio::time::timeout_at(deadline, async {
        let scope = crate::store::scope(tenant);
        let mut tx = state.db.begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:recovery")).await.map_err(drop)?;
        let lock = fence::lock(&mut tx, user, deadline).await.map_err(drop)?;
        if let Some(link) = redeem
            && !sql::redeem_link(&mut tx, link).await.map_err(drop)?
        {
            tx.rollback().await.map_err(drop)?;
            return Ok(false);
        }
        let revoked = sql::revoke_open_verification(&mut tx, &lock, "superseded")
            .await
            .map_err(drop)?;
        let mut staged = Staged::new();
        links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), user)
            .await
            .map_err(drop)?;
        let event = events::email_verified(user, purpose.as_str()).build().map_err(drop)?;
        staged.enqueue(&state.audit, &mut tx, event).await.map_err(drop)?;
        staged.commit(&state.audit, tx).await.map_err(drop)?;
        for old in revoked {
            crate::claim::audit("claim_link.revoked", old, tenant.as_uuid(), user, None, Some("superseded"));
        }
        tracing::info!(target: "security", action = "email.verified", tenant_id = %tenant.as_uuid(), user_id = %user, via = purpose.as_str(), "email verified");
        Ok(true)
    })
    .await
    .map_err(drop)?
}

// --- The request -------------------------------------------------------------------------------

/// `GET I/forgot-password` (`auth_request` optional): the request page, or `404` while the switch
/// is off. The sign-in data is read fail closed.
pub async fn forgot_page(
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
    // Kn-dev spec p9/08 R15 (c): the page's own `kn_org_node` brands it.
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    let Ok(data) = sign_in_data_at(&state, &ctx, node, &request_locales(&headers, None)).await else {
        return state.pages.for_tenant(&ctx.tenant.name).unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let (Some(tenant), query) = (ctx.tenant_id(), pairs(uri.query().unwrap_or_default())) else {
        return pages.unavailable();
    };
    let Ok(values) = state.settings.tenant(tenant).await else {
        return pages.unavailable();
    };
    if !values.recovery().enabled {
        return pages.not_found();
    }
    let requested = single(&query, "auth_request").ok().flatten().unwrap_or_default();
    let pending = if requested.is_empty() {
        None
    } else {
        open_pending(&state, &ctx, requested).await.map(|_| requested)
    };
    let action = with_node(&ctx.path(FORGOT_PATH), data.org_node_id);
    let back = back_link(&ctx, &values, pending);
    let form = ForgotForm {
        action: &action,
        auth_request: pending,
        email: "",
        invalid: false,
        back: back.as_deref(),
    };
    no_store(pages.forgot(&form, None))
}

/// `#forgot-password`'s target for the pending request `id`, or `""` while recovery is off.
pub fn forgot_url(ctx: &TenantCtx, values: &Values, id: &str, node: Option<Uuid>) -> String {
    if values.recovery().enabled {
        // Kn-dev spec p9/08 R15 (c): the page keeps the sign-in form's brand.
        crate::pages::branding::with_node(&format!("{}?auth_request={id}", ctx.path(FORGOT_PATH)), node)
    } else {
        String::new()
    }
}

fn back_link(ctx: &TenantCtx, values: &Values, pending: Option<&str>) -> Option<String> {
    match pending {
        Some(id) => Some(format!("{}?auth_request={id}", ctx.path("/login"))),
        None => shell_login(values, &ctx.tenant.slug),
    }
}

fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    headers.insert(
        axum::http::header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    response
}

/// `POST I/forgot-password`: one attempt detached from the request, under the pre-authentication
/// admission.
pub async fn forgot_submit(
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
    let correlation = request_id.as_str().to_owned();
    // R15 (c): the form's action carries the page's node; it brands only the answer page, never
    // the mail (C8: the mail follows the recipient).
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| forgot_attempt(task, attempt, ctx, headers, body, correlation, node),
    )
    .await
}

/// Request step 2: trimmed and lower-cased; `None` when empty, too long or without `@`.
pub fn normalize_email(typed: &str) -> Option<String> {
    let email = typed.trim().to_lowercase();
    (!email.is_empty() && email.chars().count() <= MAX_EMAIL_CHARS && email.contains('@')).then_some(email)
}

async fn forgot_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
    correlation: String,
    node: Option<Uuid>,
) -> Response {
    let Ok(data) = sign_in_data_at(&state, &ctx, node, &request_locales(&headers, None)).await else {
        return state.pages.for_tenant(&ctx.tenant.name).unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let Some(tenant) = ctx.tenant_id() else {
        return pages.unavailable();
    };
    let Ok(values) = state.settings.tenant(tenant).await else {
        return pages.unavailable();
    };
    let recovery = values.recovery();
    if !recovery.enabled {
        return pages.not_found();
    }
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (typed, requested) = (field("email"), field("auth_request"));
    let pending = if requested.is_empty() {
        None
    } else {
        open_pending(&state, &ctx, &requested).await
    };
    let auth_request = pending.as_ref().map(|_| requested.as_str());
    let action = with_node(&ctx.path(FORGOT_PATH), data.org_node_id);
    let back = back_link(&ctx, &values, auth_request);
    let answer = |invalid: bool, sent: Option<(&str, u64)>| {
        let form = ForgotForm {
            action: &action,
            auth_request,
            email: typed.trim(),
            invalid,
            back: back.as_deref(),
        };
        no_store(pages.forgot(&form, sent))
    };
    let Some(email) = normalize_email(&typed) else {
        return answer(true, None);
    };
    if !attempt.admit(&ctx, &headers).await {
        return pages.unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return pages.unavailable();
    };
    attempt.set_floor(values.min_failure());
    // C5: the pending request rides on the link only when this browser is the request's.
    let resume = pending.and_then(|pending| {
        let binding = browser_binding(&state, &ctx, &headers)?;
        (binding == pending.binding).then(|| {
            let key = pending_key(&requested);
            let key = key.strip_prefix("p.").unwrap_or(&key).to_owned();
            (key, crate::util::sha256_hex(binding.as_bytes()))
        })
    });
    let request = Request {
        state: &state,
        attempt: &attempt,
        decided: &decided,
        ctx: &ctx,
        tenant,
        values: &values,
        data: &data,
        email: &email,
        resume,
        correlation,
    };
    if request.run().await.is_err() {
        attempt.pad().await;
        return pages.unavailable();
    }
    if Instant::now() > attempt.floor() {
        crate::metrics::password_reset_floor_overrun();
    }
    attempt.pad().await;
    let minutes = recovery.ttl.as_secs().div_ceil(60);
    answer(false, Some((typed.trim(), minutes)))
}

/// Request step 4's inputs.
struct Request<'a> {
    state: &'a Identity,
    attempt: &'a Attempt,
    decided: &'a Decided,
    ctx: &'a TenantCtx,
    tenant: TenantId,
    values: &'a Values,
    data: &'a SignInData,
    email: &'a str,
    resume: Option<(String, String)>,
    correlation: String,
}

/// The infrastructure failed; the answer is `503`, the same for every address.
#[derive(Debug)]
struct Failed;

impl Request<'_> {
    /// Step 4: the first rule that holds decides, and only the last one mints.
    async fn run(&self) -> Result<(), Failed> {
        let deadline = Instant::now() + self.state.settings.platform().delivery().decision_deadline;
        let found = match self.state.core.lookup_any(self.ctx.id(), self.email).await {
            Ok(found) => found,
            Err(CoreError::NotFound) => return self.refuse_alone(UNKNOWN_LOGIN, None).await,
            Err(CoreError::Unavailable(_)) => return Err(Failed),
        };
        let user = found.matched.user_id;
        if found.status != "ACTIVE" {
            return self.refuse_alone(INACTIVE_USER, Some(user)).await;
        }
        if !offers_password(self.data, &found.matched.user_type, &found.matched.assignments) {
            return self.refuse_alone(NOT_RECOVERABLE, Some(user)).await;
        }
        let scope = crate::store::scope(self.tenant);
        loop {
            if Instant::now() >= deadline {
                return Err(Failed);
            }
            let observed = match self.state.core.security_subject(self.ctx.id(), user, deadline).await {
                Ok(observed) => Some(observed),
                Err(security::Error::NotFound) => None,
                Err(_) => return Err(Failed),
            };
            let mut tx = tokio::time::timeout_at(
                deadline,
                self.state
                    .db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:recovery")),
            )
            .await
            .map_err(|_| Failed)?
            .map_err(|_| Failed)?;
            tx.bound_security_deadline(deadline).map_err(|_| Failed)?;
            let Some(lock) = self.try_lock(&mut tx, user).await? else {
                return self.refuse(tx, THROTTLED, Some(user)).await;
            };
            let Some(observed) = observed else {
                return self.refuse(tx, UNKNOWN_LOGIN, Some(user)).await;
            };
            let current = match fence::target(&mut tx, &lock, &observed, deadline).await {
                Ok(Some(current)) => current,
                Ok(None) => return self.refuse(tx, UNKNOWN_LOGIN, Some(user)).await,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Failed)?;
                    continue;
                }
                Err(fence::Error::Unavailable) => return Err(Failed),
            };
            return self.decide(tx, lock, current).await;
        }
    }

    /// Steps 4's lock: a bounded try (`identity.password-reset.lock-wait-ms`, review finding 3).
    async fn try_lock(&self, tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<UserLock>, Failed> {
        let tenant = tx.tenant();
        tx.security_metadata_shared(tenant).await.map_err(|_| Failed)?;
        let until = Instant::now() + self.values.recovery().lock_wait;
        loop {
            if let Some(lock) = sql::try_lock_user(tx, user).await.map_err(|_| Failed)? {
                return Ok(Some(lock));
            }
            if Instant::now() + LOCK_RETRY > until {
                return Ok(None);
            }
            tokio::time::sleep(LOCK_RETRY).await;
        }
    }

    async fn decide(&self, mut tx: TenantTx<'_>, lock: UserLock, current: fence::Current) -> Result<(), Failed> {
        let user = lock.user();
        if !(current.row.tenant_active && current.row.status == "ACTIVE") {
            return self.refuse(tx, INACTIVE_USER, Some(user)).await;
        }
        let Some(recipient) = current.recipient().map(str::to_owned) else {
            return self.refuse(tx, NOT_RECOVERABLE, Some(user)).await;
        };
        if !current.active_internal() || current.protected {
            return self.refuse(tx, NOT_RECOVERABLE, Some(user)).await;
        }
        let recovery = self.values.recovery();
        let reset = Purpose::PasswordReset.as_str();
        let (mine, _) = sql::links_since(&mut tx, Some(user), reset, recovery.window)
            .await
            .map_err(|_| Failed)?;
        let (all, _) = sql::links_since(&mut tx, None, reset, Duration::from_secs(3600))
            .await
            .map_err(|_| Failed)?;
        if u64::try_from(mine).unwrap_or(u64::MAX) >= recovery.max_per_window
            || u64::try_from(all).unwrap_or(u64::MAX) >= recovery.tenant_max_per_hour
        {
            return self.refuse(tx, THROTTLED, Some(user)).await;
        }
        // An open admin reset is never superseded. An open invite is superseded only while the
        // user has no password: the reset link goes to the same address, so someone who knows only
        // the address gains nothing, and a lost invite mail is recovered (C6, p6/03 C2).
        let has_password = sql::has_credential(&mut tx, user).await.map_err(|_| Failed)?;
        let blocking: &[&str] = if has_password {
            &[Purpose::FirstPassword.as_str(), Purpose::AdminReset.as_str()]
        } else {
            &[Purpose::AdminReset.as_str()]
        };
        if sql::has_open_link(&mut tx, user, blocking).await.map_err(|_| Failed)? {
            return self.refuse(tx, LINK_OPEN, Some(user)).await;
        }
        if !has_password
            && !sql::federation::of_user(&mut tx, user)
                .await
                .map_err(|_| Failed)?
                .is_empty()
        {
            return self.refuse(tx, NOT_RECOVERABLE, Some(user)).await;
        }
        self.mint(tx, lock, current, &recipient).await
    }

    /// The last rule: the `PASSWORD_RESET` link and its intent, committed together (p2/17 R10).
    async fn mint(
        &self,
        mut tx: TenantTx<'_>,
        lock: UserLock,
        current: fence::Current,
        recipient: &str,
    ) -> Result<(), Failed> {
        let user = lock.user();
        let tenant = self.ctx.id();
        let controls = self.state.settings.platform().delivery();
        let epoch = store::credential_epoch(&mut tx, &lock).await.map_err(|_| Failed)?;
        let token = crate::claim::new_token();
        let (link, id) = (Uuid::now_v7(), Uuid::now_v7());
        let expires_at = current.now + self.values.recovery().ttl;
        let identity = IntentIdentity::new(tenant, id, user, Some(link), Purpose::PasswordReset).map_err(|_| Failed)?;
        let issuer = self.state.issuer.tenant_issuer(&self.ctx.tenant.slug);
        // Kn-dev spec p9/08 R17, C8: the recipient's node, never the forgot-password page's.
        let node = crate::delivery::node::of_recipient(&mut tx, &lock)
            .await
            .map_err(|_| Failed)?;
        let action = crate::delivery::node::link(crate::claim::url(&issuer, &token.token), node);
        let expires = expires_at.to_string();
        let mut variables = std::collections::BTreeMap::from([
            ("actionUrl", action.expose().as_str()),
            ("expiresAt", expires.as_str()),
        ]);
        if let Some(name) = current.row.first_name.as_deref().filter(|name| !name.trim().is_empty()) {
            variables.insert("firstName", name);
        }
        let request = FrozenRequest::freeze(identity, recipient, variables, node, controls.max_request_bytes)
            .map_err(|_| Failed)?;
        let envelope = self.state.delivery_key.seal(identity, &request).map_err(|_| Failed)?;
        let revoked = store::insert_link(
            &mut tx,
            &lock,
            store::NewLink {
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
                purpose: Purpose::PasswordReset,
                generation: &current.generation,
                credential_epoch: epoch,
                resume: self.resume.as_ref().map(|(key, hash)| (key.as_str(), hash.as_str())),
                headless: None,
                activates: false,
            },
        )
        .await
        .map_err(|_| Failed)?;
        store::insert_intent(
            &mut tx,
            &lock,
            store::NewIntent {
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
        .await
        .map_err(|_| Failed)?;
        let context = kn_nats::EventContext {
            correlation_id: Some(self.correlation.clone()),
            user_id: None,
            org_node: None,
        };
        let wake = crate::delivery::queue::wake(&self.state.outbox, &mut tx, &lock, id, &context)
            .await
            .map_err(|_| Failed)?;
        let mut staged = Staged::new();
        links::stage_minted(
            &self.state.audit,
            &mut tx,
            &mut staged,
            &Acting::system(),
            user,
            link,
            expires_at,
            Purpose::PasswordReset,
        )
        .await
        .map_err(|_| Failed)?;
        Revocations::new()
            .commit_audited(&self.state.outbox, tx, vec![wake], staged, &self.state.audit)
            .await
            .map_err(|_| Failed)?;
        for old in revoked {
            crate::claim::audit("claim_link.revoked", old, tenant, user, None, Some("superseded"));
        }
        crate::claim::audit("claim_link.minted", link, tenant, user, None, None);
        Ok(())
    }

    /// A refusal before any transaction: its own one, for the coalesced entry.
    async fn refuse_alone(&self, reason: &'static str, user: Option<Uuid>) -> Result<(), Failed> {
        let scope = crate::store::scope(self.tenant);
        let tx = self
            .state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:recovery"))
            .await
            .map_err(|_| Failed)?;
        self.refuse(tx, reason, user).await
    }

    /// `password-reset.refused`, coalesced like `sign-in.failed`, committed in `tx`. The reason
    /// goes only to the audit entry (step 5).
    async fn refuse(&self, mut tx: TenantTx<'_>, reason: &'static str, user: Option<Uuid>) -> Result<(), Failed> {
        let observation = Observation {
            event_type: RESET_REFUSED,
            reason,
            login: Some(self.email.to_owned()),
            user,
            target: None,
            ip: self.attempt.client_ip(),
            extra: Extra::default(),
        };
        let mut staged = Staged::new();
        coalesce::observe(
            self.attempt,
            self.decided,
            &mut tx,
            &mut staged,
            &observation,
            self.values,
        )
        .await
        .map_err(|_| Failed)?;
        staged.commit(&self.state.audit, tx).await.map_err(|_| Failed)?;
        Ok(())
    }
}

// --- Verification ------------------------------------------------------------------------------

/// `GET I/verify-email`: the landing; it never redeems and never submits itself (finding 16).
pub async fn verify_page(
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
    // Kn-dev spec p9/08 R15 (c): the mailed link's `kn_org_node` brands the page and its post.
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    let pages = tenant_pages_at(&state, &ctx, &headers, node).await;
    no_store(pages.verify_email(&with_node(&ctx.path(VERIFY_PATH), pages.node()), ""))
}

/// `POST I/verify-email`: one attempt detached from the request, under the pre-authentication
/// admission.
pub async fn verify_submit(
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
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| async move { no_store(verify_attempt(task, attempt, ctx, headers, body, node).await) },
    )
    .await
}

/// What step 2 found.
enum Checked {
    /// The user is the link's.
    Current,
    /// The link was revoked (`user-changed`).
    Revoked,
}

async fn verify_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
    node: Option<Uuid>,
) -> Response {
    let pages = tenant_pages_at(&state, &ctx, &headers, node).await;
    if !attempt.admit(&ctx, &headers).await {
        return pages.unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return pages.unavailable();
    };
    let (Some(scope), Some(tenant)) = (ctx.scope(), ctx.tenant_id()) else {
        attempt.pad().await;
        return pages.unavailable();
    };
    let Ok(values) = state.settings.tenant(tenant).await else {
        attempt.pad().await;
        return pages.unavailable();
    };
    attempt.set_floor(values.min_failure());
    let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
    let form = pairs(&body);
    let token = single(&form, "token").ok().flatten().unwrap_or_default().to_owned();
    // Step 1: an open link of this purpose; any other is neither spent nor revoked.
    let Some(hash) = crate::claim::hash_of(&token) else {
        return expired(&attempt, decided, Refused::Malformed, &values, &pages).await;
    };
    let link = tokio::time::timeout_at(deadline, async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:recovery"))
            .await
            .ok()?;
        tx.bound_security_deadline(deadline).ok()?;
        let link = sql::open_link(&mut tx, &hash, false).await.ok()?;
        tx.commit().await.ok()?;
        Some(link)
    })
    .await
    .ok()
    .flatten();
    let Some(link) = link else {
        attempt.pad().await;
        return pages.unavailable();
    };
    let copy = Secret::new(*hash.expose());
    let Some(link) = link.filter(|link| link.purpose == Purpose::EmailVerification.as_str()) else {
        return expired(&attempt, decided, Refused::Token(copy), &values, &pages).await;
    };
    // Step 2: the user is re-checked under the lock.
    match check_user(&state, tenant, &link, deadline).await {
        Err(Failed) => {
            attempt.pad().await;
            return pages.unavailable();
        }
        Ok(Checked::Revoked) => return expired(&attempt, decided, Refused::Token(copy), &values, &pages).await,
        Ok(Checked::Current) => {}
    }
    // Step 3: core's write with the link's login, outside every transaction.
    let timeout = state.settings.platform().core_timeout();
    match state
        .notify
        .stamp_email(tenant.as_uuid(), link.user_id, &link.login, timeout)
        .await
    {
        Ok(Stamp::Stamped) => {}
        Ok(Stamp::Gone | Stamp::Changed) => {
            if revoke(&state, tenant, &link, "user-changed", deadline).await.is_err() {
                attempt.pad().await;
                return pages.unavailable();
            }
            return expired(&attempt, decided, Refused::Token(copy), &values, &pages).await;
        }
        Err(_) => {
            attempt.pad().await;
            return pages.unavailable();
        }
    }
    // Step 4: the conditional redeem and `email.verified` in one transaction.
    match record_verified(&state, tenant, link.user_id, Purpose::EmailVerification, Some(link.id)).await {
        Ok(true) => {
            crate::claim::audit("claim_link.redeemed", link.id, ctx.id(), link.user_id, None, None);
            pages.email_verified(shell_login(&values, &ctx.tenant.slug).as_deref())
        }
        Ok(false) => expired(&attempt, decided, Refused::Token(copy), &values, &pages).await,
        Err(()) => {
            attempt.pad().await;
            pages.unavailable()
        }
    }
}

async fn expired(
    attempt: &Attempt,
    decided: Decided,
    refused: Refused,
    values: &Values,
    pages: &crate::pages::Pages,
) -> Response {
    if settle_redeem(attempt, decided, refused, values).await {
        pages.verify_expired()
    } else {
        pages.unavailable()
    }
}

/// Verify step 2: `ACTIVE`, the stored email and the subject generation unchanged; a failure
/// revokes the link (`user-changed`).
async fn check_user(state: &Identity, tenant: TenantId, link: &OpenLink, deadline: Instant) -> Result<Checked, Failed> {
    let encoded = link.subject_generation.as_deref().ok_or(Failed)?;
    let generation = Generation::parse(encoded, tenant.as_uuid(), link.user_id).map_err(|_| Failed)?;
    let scope = crate::store::scope(tenant);
    loop {
        if Instant::now() >= deadline {
            return Err(Failed);
        }
        let observed = match state
            .core
            .security_subject(tenant.as_uuid(), link.user_id, deadline)
            .await
        {
            Ok(observed) => Some(observed),
            Err(security::Error::NotFound) => None,
            Err(_) => return Err(Failed),
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:recovery"))
            .await
            .map_err(|_| Failed)?;
        let lock = fence::lock(&mut tx, link.user_id, deadline).await.map_err(|_| Failed)?;
        let current = match observed {
            Some(observed) => match fence::target(&mut tx, &lock, &observed, deadline).await {
                Ok(current) => current,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Failed)?;
                    continue;
                }
                Err(fence::Error::Unavailable) => return Err(Failed),
            },
            None => None,
        };
        let same = current.as_ref().is_some_and(|current| {
            current.row.tenant_active
                && current.row.status == "ACTIVE"
                && current.generation == generation
                && current.recipient() == Some(link.login.as_str())
        });
        if same {
            tx.rollback().await.map_err(|_| Failed)?;
            return Ok(Checked::Current);
        }
        revoke_in(state, tx, &lock, link, "user-changed").await?;
        return Ok(Checked::Revoked);
    }
}

async fn revoke(
    state: &Identity,
    tenant: TenantId,
    link: &OpenLink,
    reason: &str,
    deadline: Instant,
) -> Result<(), Failed> {
    let scope = crate::store::scope(tenant);
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:recovery"))
        .await
        .map_err(|_| Failed)?;
    let lock = fence::lock(&mut tx, link.user_id, deadline).await.map_err(|_| Failed)?;
    revoke_in(state, tx, &lock, link, reason).await
}

/// Revokes `link`, cancels its unsent intent and records `claim-link.revoked`; commits `tx`.
async fn revoke_in(
    state: &Identity,
    mut tx: TenantTx<'_>,
    lock: &UserLock,
    link: &OpenLink,
    reason: &str,
) -> Result<(), Failed> {
    let tenant = tx.tenant().as_uuid();
    sql::revoke_link(&mut tx, link.id, reason).await.map_err(|_| Failed)?;
    sql::cancel_link_intent(&mut tx, lock, link.id)
        .await
        .map_err(|_| Failed)?;
    let mut staged = Staged::new();
    links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), link.user_id)
        .await
        .map_err(|_| Failed)?;
    staged.commit(&state.audit, tx).await.map_err(|_| Failed)?;
    crate::claim::audit("claim_link.refused", link.id, tenant, link.user_id, None, Some(reason));
    Ok(())
}

// --- Retention ---------------------------------------------------------------------------------

/// How many ended links one tenant's pass deletes at most.
const CLEANUP_BATCH: i64 = 1000;

/// One cleanup pass (C16): every tenant's ended `PASSWORD_RESET` and `EMAIL_VERIFICATION` links
/// older than `identity.sign-in-link.retention-days` (the claim link retention), with their final
/// intents, one `TenantTx` each. A failed tenant is logged and left for the next pass.
pub async fn cleanup(state: &Identity) -> u64 {
    let mut deleted = 0;
    for tenant in state.tenants.all().into_iter().map(|doc| doc.id) {
        let Ok(id) = TenantId::from_uuid(tenant) else {
            continue;
        };
        let Ok(values) = state.settings.tenant(id).await else {
            continue;
        };
        let retention = values.recovery_retention();
        let pass = async {
            let mut tx = state
                .db
                .begin_tenant(
                    &crate::store::scope(id),
                    kn_db::NodeBinding::root("kn-identity:recovery"),
                )
                .await
                .map_err(|error| error.to_string())?;
            let n = sql::delete_ended_recovery_links(&mut tx, retention, CLEANUP_BATCH)
                .await
                .map_err(|error| error.to_string())?;
            tx.commit().await.map_err(|error| error.to_string())?;
            Ok::<u64, String>(n)
        };
        match pass.await {
            Ok(n) => deleted += n,
            Err(error) => tracing::warn!(tenant_id = %tenant, error = %error, "recovery link cleanup failed"),
        }
    }
    deleted
}

/// The background task `recovery link cleanup`: at start, then hourly.
pub async fn run_cleanup(state: AppState, cancel: tokio_util::sync::CancellationToken) {
    loop {
        cleanup(&state).await;
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(Duration::from_secs(3600)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_trimmed_lowered_and_bounded() {
        assert_eq!(
            normalize_email("  Ada@Example.COM ").as_deref(),
            Some("ada@example.com")
        );
        assert_eq!(normalize_email(""), None);
        assert_eq!(normalize_email("no-at-sign"), None);
        let long = format!("{}@x.io", "a".repeat(MAX_EMAIL_CHARS));
        assert_eq!(normalize_email(&long), None);
    }

    #[test]
    fn the_verification_url_keeps_the_token_in_the_fragment() {
        let url = verify_url("https://id.example/acme", &Secret::new("tok".to_owned()));
        assert_eq!(url.expose(), "https://id.example/acme/verify-email#tok");
    }
}
