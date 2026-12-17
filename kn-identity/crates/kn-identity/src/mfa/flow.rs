//! The MFA step of an interactive sign-in (kn-dev spec p5/05 C6–C8): the ticket and its pages, and
//! the routes `POST I/mfa/challenge`, `I/mfa/recovery`, `I/mfa/enrol`, `I/mfa/continue` and
//! `I/mfa/cancel`.
//!
//! Every route checks the ticket first: an unknown, expired, other-tenant or taken ticket, or a
//! cookie that is not its binding, answers the "Sign-in error" page with nothing checked or counted.
//! Each code check and the completion run in one `TenantTx` under the user lock (the delivery
//! fence's, so a notice can be staged in it). The bodies are never logged: the ticket and every
//! code leave the parsed pairs at once as `Secret<String>` (C16).

use std::collections::HashMap;
use std::sync::Mutex;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use kn_service::RequestId;
use tokio::time::Instant;
use uuid::Uuid;

use super::seal::{factor_aad, ticket_aad};
use super::ticket::{self, Federated, MfaTicket, SealedSeed, Step};
use super::{SecondFactor, SecondFactorDone, recovery, store, totp};
use crate::audit::attempt::{Attempt, Refusal, detach, limited};
use crate::audit::{Staged, events};
use crate::core_client::sign_in::{SignInData, SignInMethod};
use crate::core_client::{CoreError, LoginMatch};
use crate::delivery::{fence, notices};
use crate::oidc::signin::{
    self, NO_REQUEST, OTHER_BROWSER, PASSWORD, cookie_spec, finish_sign_in, form_data, origin_of, start_session,
    start_session_with,
};
use crate::oidc::{PENDING_OVERHEAD_BYTES, Pending, pending_key};
use crate::pages::copy::Key;
use crate::pages::read::{tenant_pages, tenant_pages_at};
use crate::pages::{
    MFA_ENROL_TOO_MANY, MFA_LOCKED, MFA_RECOVERY_NONE, MFA_RECOVERY_WRONG, MFA_WRONG_CODE, MfaForm, Pages, SignInForm,
    restart_location,
};
use crate::session::{self, CookieSpec, CookieValue, Session};
use crate::settings::Values;
use crate::store::kv::{Bucket, KvError, Read};
use crate::store::revoke::Revocations;
use crate::store::sql;
use crate::util::random_token;
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, set_cookie, take_secret};

/// `POST I/mfa/challenge`.
pub const CHALLENGE: &str = "/mfa/challenge";
/// `POST I/mfa/recovery`.
pub const RECOVERY: &str = "/mfa/recovery";
/// `POST I/mfa/enrol`.
pub const ENROL: &str = "/mfa/enrol";
/// `POST I/mfa/continue`.
pub const CONTINUE: &str = "/mfa/continue";
/// `POST I/mfa/cancel`.
pub const CANCEL: &str = "/mfa/cancel";

/// The length of an enrolment seed (RFC 4226 §4: 160 bits).
const SEED_BYTES: usize = 20;

/// A sign-in whose method succeeded and whose step is a challenge or an enrolment.
pub struct Begin<'a> {
    /// The user.
    pub found: &'a LoginMatch,
    /// The method that succeeded.
    pub method: &'a SignInMethod,
    /// The user's factor (a challenge), or `None` (an enrolment).
    pub factor: Option<Uuid>,
    /// The password check's credential epoch (method `password`).
    pub credential_epoch: Option<i64>,
    /// A forced (`false`) or expired (`true`) change still due (C6 → Order).
    pub then_change: Option<bool>,
    /// A federated sign-in's identity and link (method `oidc`).
    pub federation: Option<Federated>,
}

/// Stores the MFA ticket of `begin` and answers the challenge or the enrolment page (C6). The
/// pending request is already taken; its contents move into the ticket. `cookie` is the browser's
/// cookie, whose hash is the pending request's binding: an anonymous one is set again for the
/// ticket's lifetime, as the forced change does.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start(
    state: &Identity,
    ctx: &TenantCtx,
    values: &Values,
    tenant_values: &Values,
    begin: Begin<'_>,
    pending: Pending,
    cookie: &str,
    pages: &Pages,
) -> Response {
    let now = state.clock.now();
    let ttl = values.pending_ttl();
    let token = random_token();
    let (step, seed) = match begin.factor {
        Some(_) => (Step::Challenge, None),
        None => {
            let plain = Secret::new(crate::util::random_bytes::<SEED_BYTES>().to_vec());
            let aad = ticket_aad(ctx.id(), begin.found.user_id, &ticket::hash(&token));
            let Ok(sealed) = state.seed_keys.seal(plain.expose(), &aad) else {
                return pages.unavailable();
            };
            (
                Step::Enrol,
                Some(SealedSeed {
                    bytes: sealed.bytes,
                    key_id: sealed.key_id,
                }),
            )
        }
    };
    let value = MfaTicket {
        tenant_id: ctx.id(),
        user_id: begin.found.user_id,
        login: begin.found.email.clone(),
        method: begin.method.name.clone(),
        method_kind: begin.method.kind.clone(),
        method_id: Some(begin.method.id),
        step,
        factor_id: begin.factor,
        seed,
        binding: pending.binding.clone(),
        pending,
        credential_epoch: begin.credential_epoch,
        then_change: begin.then_change,
        federation: begin.federation,
        failures: 0,
        expires_at: now + ttl,
    };
    if state
        .kv
        .create(
            Bucket::Tickets,
            &ticket::key(&token),
            &value,
            ttl,
            ticket::max_bytes(values),
        )
        .await
        .is_err()
    {
        return pages.unavailable();
    }
    let totp = match value.factor_id {
        Some(factor) => seed_readable(state, ctx, value.user_id, factor).await,
        None => true,
    };
    let mut response = render(state, ctx, pages, &token, &value, None, totp, false);
    if matches!(session::parse(cookie), Some(CookieValue::Anonymous(_))) {
        set_cookie(&mut response, &cookie_spec(state, ctx, tenant_values).set(cookie, ttl));
    }
    response
}

/// The page of `value`'s step, with `error`.
#[allow(clippy::too_many_arguments)]
fn render(
    state: &Identity,
    ctx: &TenantCtx,
    pages: &Pages,
    token: &str,
    value: &MfaTicket,
    error: Option<Key>,
    totp: bool,
    recovery_open: bool,
) -> Response {
    let origin = origin_of(&value.pending.grant.redirect_uri);
    let (challenge, recovery, enrol, cont, cancel) = (
        ctx.path(CHALLENGE),
        ctx.path(RECOVERY),
        ctx.path(ENROL),
        ctx.path(CONTINUE),
        ctx.path(CANCEL),
    );
    let action = match value.step {
        Step::Challenge => &challenge,
        Step::Enrol => &enrol,
        Step::Codes => &cont,
    };
    let form = MfaForm {
        action,
        recovery_action: &recovery,
        cancel_action: &cancel,
        mfa_request: token,
        error,
    };
    match value.step {
        Step::Challenge => pages.mfa_challenge(&form, totp, recovery_open, &origin),
        Step::Enrol => {
            let Some(seed) = enrolment_seed(state, value, token) else {
                return pages.unavailable();
            };
            let secret = totp::base32(seed.expose());
            let uri = otpauth_uri(&ctx.tenant.name, &value.login, &secret);
            pages.mfa_enrol(&form, &secret, &uri, &origin)
        }
        // The codes are shown once, by the enrolment's answer ([`enrol`]); a continuation never
        // renders them again.
        Step::Codes => pages.mfa_codes(&form, &[], &origin),
    }
}

/// The `otpauth` URI of an enrolment (C8, Key Uri Format): `issuer` the tenant's display name,
/// `label` `<issuer>:<email>`, both percent-encoded.
pub fn otpauth_uri(issuer: &str, email: &str, secret: &str) -> String {
    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
    format!(
        "otpauth://totp/{}:{}?secret={secret}&issuer={}&algorithm=SHA1&digits=6&period=30",
        enc(issuer),
        enc(email),
        enc(issuer)
    )
}

/// The enrolment ticket's seed, opened under its AAD.
fn enrolment_seed(state: &Identity, value: &MfaTicket, token: &str) -> Option<Secret<Vec<u8>>> {
    let sealed = value.seed.as_ref()?;
    let aad = ticket_aad(value.tenant_id, value.user_id, &ticket::hash(token));
    state
        .seed_keys
        .open(sealed.bytes.expose(), &sealed.key_id, &aad)
        .ok()
        .map(|o| o.seed)
}

/// Whether the factor's seed opens (C5): a factor whose seed does not gets only the recovery form.
async fn seed_readable(state: &Identity, ctx: &TenantCtx, user: Uuid, factor: Uuid) -> bool {
    let Some(scope) = ctx.scope() else {
        return true;
    };
    let read = async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/flow"))
            .await
            .ok()?;
        let found = store::factor_by_id(&mut tx, factor).await.ok()?;
        tx.commit().await.ok()?;
        found
    }
    .await;
    match read {
        Some(f) => open_seed(state, ctx.id(), user, &f).is_some(),
        None => true,
    }
}

/// The factor's seed, and whether it was sealed under the previous key (a rewrap is due). `None`
/// when it opens under neither key: `ERROR` `mfa.seed_unreadable`, once per factor per hour.
fn open_seed(state: &Identity, tenant: Uuid, user: Uuid, factor: &store::Factor) -> Option<super::seal::Opened> {
    let aad = factor_aad(tenant, user, factor.id);
    match state.seed_keys.open(factor.seed_sealed.expose(), &factor.key_id, &aad) {
        Ok(opened) => Some(opened),
        Err(_) => {
            if unreadable_due(factor.id) {
                tracing::error!(
                    target: "security",
                    action = "mfa.seed_unreadable",
                    tenant_id = %tenant,
                    factor_id = %factor.id,
                    "an MFA seed opens under no key"
                );
            }
            None
        }
    }
}

/// The hourly limit of `mfa.seed_unreadable` per factor.
fn unreadable_due(factor: Uuid) -> bool {
    static LAST: Mutex<Option<HashMap<Uuid, std::time::Instant>>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let Ok(mut last) = LAST.lock() else {
        return true;
    };
    let map = last.get_or_insert_with(HashMap::new);
    map.retain(|_, at| now.duration_since(*at) < std::time::Duration::from_secs(3600));
    if map.contains_key(&factor) {
        return false;
    }
    map.insert(factor, now);
    true
}

/// A route's parsed form: the ticket and the one code field, both secrets.
struct MfaPost {
    ticket: Secret<String>,
    code: Secret<String>,
}

impl MfaPost {
    fn parse(body: &str, code_field: Option<&str>) -> Option<Self> {
        let mut form = pairs(body);
        let ticket = take_secret(&mut form, "mfa_request").ok().flatten()?;
        let code = match code_field {
            Some(name) => take_secret(&mut form, name)
                .ok()
                .flatten()
                .unwrap_or_else(|| Secret::new(String::new())),
            None => Secret::new(String::new()),
        };
        Some(Self { ticket, code })
    }
}

/// Which route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Challenge,
    Recovery,
    Enrol,
    Continue,
    Cancel,
}

impl Route {
    fn code_field(self) -> Option<&'static str> {
        match self {
            Self::Challenge | Self::Enrol => Some("code"),
            Self::Recovery => Some("recovery_code"),
            Self::Continue | Self::Cancel => None,
        }
    }

    fn step(self) -> Option<Step> {
        match self {
            Self::Challenge | Self::Recovery => Some(Step::Challenge),
            Self::Enrol => Some(Step::Enrol),
            Self::Continue => Some(Step::Codes),
            Self::Cancel => None,
        }
    }
}

macro_rules! route {
    ($name:ident, $route:expr) => {
        /// One MFA post, detached from the request (kn-dev spec p5/05 C6).
        pub async fn $name(
            State(state): State<AppState>,
            Path(slug): Path<String>,
            method: Method,
            uri: Uri,
            request_id: RequestId,
            headers: HeaderMap,
            body: String,
        ) -> Response {
            post(state, slug, method, uri, request_id, headers, body, $route).await
        }
    };
}

route!(challenge, Route::Challenge);
route!(recovery_post, Route::Recovery);
route!(enrol, Route::Enrol);
route!(continue_post, Route::Continue);
route!(cancel, Route::Cancel);

#[allow(clippy::too_many_arguments)]
async fn post(
    state: AppState,
    slug: String,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
    route: Route,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let parsed = MfaPost::parse(&body, route.code_field());
    drop(body);
    let deadline = started + state.settings.platform().delivery().decision_deadline;
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| async move {
            let tenant_name = ctx.tenant.name.clone();
            tokio::time::timeout_at(
                deadline,
                attempt_post(task.clone(), attempt, ctx, headers, parsed, route, deadline),
            )
            .await
            .unwrap_or_else(|_| task.pages.for_tenant(&tenant_name).unavailable())
        },
    )
    .await
}

/// What every route shares once the ticket is proven.
struct Proved<'a> {
    state: &'a AppState,
    attempt: &'a Attempt,
    ctx: &'a TenantCtx,
    headers: &'a HeaderMap,
    values: Values,
    tenant_values: Values,
    spec: CookieSpec,
    token: Secret<String>,
    key: String,
    read: Read<MfaTicket>,
    deadline: Instant,
}

async fn attempt_post(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    parsed: Option<MfaPost>,
    route: Route,
    deadline: Instant,
) -> Response {
    // The root's pages until the ticket is proven; then the ticket's request's (kn-dev spec p9/08
    // R15 (a), (b)).
    let root = || tenant_pages(&state, &ctx, &headers);
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return root().await.unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return root().await.unavailable();
    };
    let spec = cookie_spec(&state, &ctx, &values);
    // Before anything else: the ticket, its tenant, its step, its binding (C6 → Every MFA route).
    let Some(MfaPost { ticket: token, code }) = parsed else {
        return root().await.sign_in_error(NO_REQUEST);
    };
    let key = ticket::key(token.expose());
    let read = match state
        .kv
        .read::<MfaTicket>(Bucket::Tickets, &key, state.clock.now())
        .await
    {
        Ok(Some(read)) if read.value.tenant_id == ctx.id() && route.step().is_none_or(|s| s == read.value.step) => read,
        Ok(_) => return root().await.sign_in_error(NO_REQUEST),
        Err(_) => return root().await.unavailable(),
    };
    let cookie = session::read_cookie(&headers, &spec.name);
    if cookie.as_deref().map(session::binding).as_deref() != Some(read.value.binding.as_str()) {
        return root().await.sign_in_error(OTHER_BROWSER);
    }
    let pages = tenant_pages_at(&state, &ctx, &headers, read.value.pending.branding_node()).await;
    let proved = Proved {
        state: &state,
        attempt: &attempt,
        ctx: &ctx,
        headers: &headers,
        values,
        tenant_values,
        spec,
        token,
        key,
        read,
        deadline,
    };
    if route == Route::Cancel {
        return cancel_ticket(&proved, &pages).await;
    }
    // The ticket is proven, so a refused one holds no permit (spec p2/11 → Scope).
    if !attempt.admit(&ctx, &headers).await {
        return pages.unavailable();
    }
    match attempt.decide_member(proved.read.value.user_id) {
        Ok(_) => {}
        Err(Refusal::Closed) => return pages.unavailable(),
        Err(Refusal::Limited(retry_after)) => return limited(pages.unavailable(), retry_after),
    }
    match route {
        Route::Challenge => check_code(&proved, &pages, code, false).await,
        Route::Recovery => check_code(&proved, &pages, code, true).await,
        Route::Enrol => enrol_code(&proved, &pages, code).await,
        Route::Continue => continue_codes(&proved, &pages).await,
        Route::Cancel => pages.unavailable(),
    }
}

/// `POST I/mfa/cancel` (R9): the ticket taken, then `303` to the client's authorize URL.
async fn cancel_ticket(p: &Proved<'_>, pages: &Pages) -> Response {
    match p.state.kv.take(Bucket::Tickets, &p.key, p.read.revision).await {
        Ok(()) => {}
        Err(KvError::Conflict) => return pages.sign_in_error(NO_REQUEST),
        Err(_) => return pages.unavailable(),
    }
    match restart_location(&p.ctx.issuer, &p.ctx.issuer_path, &p.read.value.pending.authorize_url) {
        Some(location) => redirect(StatusCode::SEE_OTHER, &location),
        None => pages.sign_in_error(NO_REQUEST),
    }
}

/// Why a locked transaction did not go on.
enum Stop {
    /// The account, the method, the factor or the ticket changed: the sign-in form again (C6).
    Changed,
    /// The database, KV, core, the outbox or the audit lane failed.
    Unavailable,
    /// The member limit.
    Limited(std::time::Duration),
}

impl Stop {
    fn audit(error: kn_audit::AuditError) -> Self {
        match error {
            kn_audit::AuditError::MemberLimited { retry_after } => Self::Limited(retry_after),
            _ => Self::Unavailable,
        }
    }
}

/// The locked state of a check: the user (core's lookup), the sign-in data read again, the
/// transaction under the user lock, and the user's current row.
struct Locked<'t> {
    found: LoginMatch,
    data: SignInData,
    tx: TenantTx<'t>,
    lock: sql::UserLock,
    current: fence::Current,
}

/// Core's lookup and observation, the sign-in data (fail closed), then the transaction under the
/// user lock with the current row. Any change since the ticket is [`Stop::Changed`].
async fn lock_user<'a>(p: &'a Proved<'_>) -> Result<Locked<'a>, Stop> {
    let value = &p.read.value;
    let found = match p.state.core.lookup(p.ctx.id(), &value.login).await {
        Ok(found) if found.user_id == value.user_id => found,
        Ok(_) | Err(CoreError::NotFound) => return Err(Stop::Changed),
        Err(CoreError::Unavailable(_)) => return Err(Stop::Unavailable),
    };
    let observed = match p
        .state
        .core
        .security_subject(p.ctx.id(), value.user_id, p.deadline)
        .await
    {
        Ok(observed) => observed,
        Err(crate::core_client::security::Error::NotFound) => return Err(Stop::Changed),
        Err(_) => return Err(Stop::Unavailable),
    };
    let data = form_data(p.state, p.ctx, p.headers, value.pending.branding())
        .await
        .ok_or(Stop::Unavailable)?;
    let scope = p.ctx.scope().ok_or(Stop::Unavailable)?;
    let mut tx = p
        .state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/flow"))
        .await
        .map_err(|_| Stop::Unavailable)?;
    let lock = fence::lock(&mut tx, value.user_id, p.deadline)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let current = match fence::target(&mut tx, &lock, &observed, p.deadline).await {
        Ok(Some(current)) => current,
        Ok(None) | Err(fence::Error::Replan) => return Err(Stop::Changed),
        Err(fence::Error::Unavailable) => return Err(Stop::Unavailable),
    };
    Ok(Locked {
        found,
        data,
        tx,
        lock,
        current,
    })
}

/// C6's re-checks under the lock, before a completion or an enrolment: the user `ACTIVE` in an
/// active tenant, the credential epoch unchanged, the method still enabled and offered (it allows
/// one of the user's live assignments, kn-dev spec p9/02 R33). Answers the method.
async fn recheck<'d>(p: &Proved<'_>, locked: &'d mut Locked<'_>) -> Result<&'d SignInMethod, Stop> {
    let value = &p.read.value;
    if !(locked.current.row.tenant_active && locked.current.row.status == "ACTIVE") {
        return Err(Stop::Changed);
    }
    if let Some(epoch) = value.credential_epoch {
        let now = crate::delivery::store::credential_epoch(&mut locked.tx, &locked.lock)
            .await
            .map_err(|_| Stop::Unavailable)?;
        if now != epoch || epoch <= 0 {
            return Err(Stop::Changed);
        }
    }
    let found = &locked.found;
    let data = &locked.data;
    let method = data
        .methods
        .iter()
        .find(|m| {
            m.name == value.method
                && m.kind == value.method_kind
                && value.method_id.is_none_or(|id| m.id == id)
                && crate::assignments::allows_any(m, &found.user_type, &found.assignments)
        })
        .ok_or(Stop::Changed)?;
    // Kn-dev spec p9/09 R15: a federated ticket's domain rule again (the email is the user's:
    // an unlinked identity's matched it, p5/06 C11).
    if value.federation.is_some() {
        let speaks = data
            .oidc_method(&value.method)
            .is_some_and(|(_, provider)| crate::federation::link::domain_allows(method, provider, Some(&found.email)));
        if !speaks {
            return Err(Stop::Changed);
        }
    }
    Ok(method)
}

/// The sign-in form again with "Your account changed meanwhile. Sign in again." (C6): the ticket
/// taken, a new pending request of the same authorization request.
async fn changed(p: &Proved<'_>, pages: &Pages) -> Response {
    let _ = p.state.kv.take(Bucket::Tickets, &p.key, p.read.revision).await;
    let value = &p.read.value;
    let Some(data) = form_data(p.state, p.ctx, p.headers, value.pending.branding()).await else {
        return pages.unavailable();
    };
    let ttl = p.values.pending_ttl();
    let id = random_token();
    let pending = Pending {
        expires_at: p.state.clock.now() + ttl,
        ..value.pending.clone()
    };
    let max_bytes = p.values.max_request_bytes() + PENDING_OVERHEAD_BYTES;
    if p.state
        .kv
        .create(Bucket::Pending, &pending_key(&id), &pending, ttl, max_bytes)
        .await
        .is_err()
    {
        return pages.unavailable();
    }
    let action = p.ctx.path("/login");
    let start = p.ctx.path(crate::federation::flow::START);
    let forgot = crate::recovery::forgot_url(p.ctx, &p.tenant_values, &id, data.org_node_id);
    let magic_link_action = p.ctx.path(crate::magic_link::REQUEST);
    let form = SignInForm {
        action: &action,
        auth_request: &id,
        authorize_url: &pending.authorize_url,
        login_hint: "",
        failed: false,
        expired: false,
        start_action: &start,
        federation_failed: None,
        federation_pending: false,
        magic_link_action: &magic_link_action,
        magic_link: crate::pages::MagicLinkNotice::None,
        forgot_url: &forgot,
        password_reset: false,
        changed: true,
        home_realm_action: &crate::federation::discover::action(p.ctx, &data),
        home_realm_none: false,
    };
    p.state.pages.for_data(&p.ctx.tenant.name, &data).sign_in_data(
        &data,
        &form,
        &origin_of(&pending.grant.redirect_uri),
    )
}

/// A [`Stop`]'s answer.
async fn stopped(p: &Proved<'_>, pages: &Pages, stop: Stop) -> Response {
    match stop {
        Stop::Changed => changed(p, pages).await,
        Stop::Unavailable => pages.unavailable(),
        Stop::Limited(retry_after) => limited(pages.unavailable(), retry_after),
    }
}

/// `sign-in.failed` of the step, staged in `tx`.
async fn stage_failed(p: &Proved<'_>, tx: &mut TenantTx<'_>, audit: &mut Staged, reason: &str) -> Result<(), Stop> {
    let value = &p.read.value;
    let event = p
        .attempt
        .stamp(events::mfa_failed(
            reason,
            value.user_id,
            Some(&value.pending.grant.client_id),
            &value.method,
        ))
        .build()
        .map_err(|_| Stop::Unavailable)?;
    audit.enqueue(&p.state.audit, tx, event).await.map_err(Stop::audit)
}

/// What a check decided under the lock.
enum Checked {
    /// The page again with this text; `totp`: the TOTP form is shown.
    Again(Key, bool),
    /// The step is done; the completion follows.
    Done(Box<SecondFactorDone>),
}

/// `POST I/mfa/challenge` (`recovery: false`) and `POST I/mfa/recovery` (C7).
async fn check_code(p: &Proved<'_>, pages: &Pages, code: Secret<String>, recovery: bool) -> Response {
    let mut locked = match lock_user(p).await {
        Ok(locked) => locked,
        Err(stop) => return stopped(p, pages, stop).await,
    };
    let decided = decide_code(p, &mut locked, code, recovery).await;
    match decided {
        Ok((Checked::Again(text, totp), audit, wakes)) => {
            let Locked { tx, .. } = locked;
            if Revocations::new()
                .commit_audited(&p.state.outbox, tx, wakes, audit, &p.state.audit)
                .await
                .is_err()
            {
                return pages.unavailable();
            }
            render(
                p.state,
                p.ctx,
                pages,
                p.token.expose(),
                &p.read.value,
                Some(text),
                totp,
                recovery,
            )
        }
        Ok((Checked::Done(done), audit, _)) => complete(p, pages, locked, audit, *done).await,
        Err(stop) => {
            drop(locked);
            stopped(p, pages, stop).await
        }
    }
}

/// The check of one code under the lock (C7 steps 1–5 and the lock).
async fn decide_code(
    p: &Proved<'_>,
    locked: &mut Locked<'_>,
    code: Secret<String>,
    recovery: bool,
) -> Result<(Checked, Staged, Vec<kn_outbox::PendingReceipt>), Stop> {
    let value = &p.read.value;
    let mfa = p.tenant_values.mfa();
    let mut audit = Staged::new();
    let factor = store::factor_for_update(&mut locked.tx, &locked.lock)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let Some(factor) = factor.filter(|f| Some(f.id) == value.factor_id) else {
        return Err(Stop::Changed);
    };
    let now = locked.current.now;
    let opened = open_seed(p.state, p.ctx.id(), value.user_id, &factor);
    let totp_shown = opened.is_some();
    // Step 1: locked refuses without checking, not counted.
    if factor.is_locked(now) {
        stage_failed(p, &mut locked.tx, &mut audit, "mfa-locked").await?;
        return Ok((Checked::Again(MFA_LOCKED, totp_shown), audit, Vec::new()));
    }
    let (accepted, reason) = if recovery {
        let left = store::codes_left(&mut locked.tx, factor.id)
            .await
            .map_err(|_| Stop::Unavailable)?;
        if left == 0 {
            // Review finding 18: nothing checked, nothing counted.
            stage_failed(p, &mut locked.tx, &mut audit, "mfa-recovery-none").await?;
            return Ok((Checked::Again(MFA_RECOVERY_NONE, totp_shown), audit, Vec::new()));
        }
        let spent = match recovery::normalize(code.expose()) {
            Some(normalized) => {
                let hash = recovery::hash(&p.state.hash_key, &normalized);
                store::spend_code(&mut locked.tx, &locked.lock, factor.id, &hash)
                    .await
                    .map_err(|_| Stop::Unavailable)?
            }
            None => false,
        };
        (spent.then_some(None), "mfa-recovery-wrong")
    } else {
        // An unreadable seed takes only a recovery code: the TOTP form is not shown.
        let Some(opened) = opened.as_ref() else {
            return Ok((Checked::Again(MFA_WRONG_CODE, false), audit, Vec::new()));
        };
        match totp::check(
            &opened.seed,
            code.expose(),
            now.as_second(),
            mfa.skew_steps,
            Some(factor.last_step),
        ) {
            totp::Verdict::Accepted(step) => (Some(Some(step)), ""),
            totp::Verdict::Replayed => (None, "mfa-replayed"),
            totp::Verdict::Wrong => (None, "mfa-wrong-code"),
        }
    };
    drop(code);
    if let Some(step) = accepted {
        // Step 4: the counts cleared, a lazy rewrap of a previous key's seed.
        let rewrapped = match opened.as_ref().filter(|o| o.stale) {
            Some(o) => p
                .state
                .seed_keys
                .seal(o.seed.expose(), &factor_aad(p.ctx.id(), value.user_id, factor.id))
                .ok(),
            None => None,
        };
        store::record_success(
            &mut locked.tx,
            &locked.lock,
            factor.id,
            step,
            rewrapped.as_ref().map(|s| (&s.bytes, s.key_id.as_str())),
        )
        .await
        .map_err(|_| Stop::Unavailable)?;
        let (second, left) = if recovery {
            let left = store::codes_left(&mut locked.tx, factor.id)
                .await
                .map_err(|_| Stop::Unavailable)?;
            (SecondFactor::RecoveryCode, Some(left))
        } else {
            (SecondFactor::Totp, None)
        };
        let done = SecondFactorDone::new(&value.method_kind, Some(second), &[], left);
        return Ok((Checked::Done(Box::new(done)), audit, Vec::new()));
    }
    // Step 5: counted; at the limit, the lock.
    let failed = store::record_failure(&mut locked.tx, &locked.lock, &factor, now, &mfa)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let mut wakes = Vec::new();
    let text = match failed.locked_until {
        Some(until) => {
            lock_factor(p, locked, &mut audit, &mut wakes, &factor, failed, until, &mfa).await?;
            stage_failed(p, &mut locked.tx, &mut audit, "mfa-locked").await?;
            MFA_LOCKED
        }
        None => {
            stage_failed(p, &mut locked.tx, &mut audit, reason).await?;
            if recovery { MFA_RECOVERY_WRONG } else { MFA_WRONG_CODE }
        }
    };
    Ok((Checked::Again(text, totp_shown), audit, wakes))
}

/// The lock (C7, review findings 3, 4, 17): the password flagged `force_change`, `mfa.locked`,
/// and the `user.mfa_locked` notice unless one was staged within the interval.
#[allow(clippy::too_many_arguments)]
async fn lock_factor(
    p: &Proved<'_>,
    locked: &mut Locked<'_>,
    audit: &mut Staged,
    wakes: &mut Vec<kn_outbox::PendingReceipt>,
    factor: &store::Factor,
    failed: store::Failed,
    until: Timestamp,
    mfa: &crate::settings::Mfa,
) -> Result<(), Stop> {
    let value = &p.read.value;
    let now = locked.current.now;
    sql::force_password_change(&mut locked.tx, &locked.lock)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let interval = jiff::SignedDuration::from_secs(mfa.lock_notice_interval_seconds);
    let due = factor
        .lock_notice_at
        .is_none_or(|at| at.checked_add(interval).is_ok_and(|end| end <= now));
    let notice_staged = due && locked.current.active_password_user();
    if notice_staged {
        let notice = notices::enqueue(
            p.state,
            &mut locked.tx,
            &locked.lock,
            &locked.current,
            notices::Transition::MfaLocked(now, until),
        )
        .await
        .map_err(|_| Stop::Unavailable)?;
        wakes.push(notice);
        store::lock_notice_staged(&mut locked.tx, &locked.lock, factor.id)
            .await
            .map_err(|_| Stop::Unavailable)?;
    }
    let event = p
        .attempt
        .stamp(events::mfa_locked(
            value.user_id,
            &value.pending.grant.client_id,
            u32::try_from(mfa.max_failures).unwrap_or(0),
            u32::try_from(failed.lock_count).unwrap_or(0),
            until.to_string(),
            notice_staged,
        ))
        .build()
        .map_err(|_| Stop::Unavailable)?;
    audit
        .enqueue(&p.state.audit, &mut locked.tx, event)
        .await
        .map_err(Stop::audit)?;
    tracing::info!(
        target: "security",
        action = "mfa.locked",
        tenant_id = %p.ctx.id(),
        user_id = %value.user_id,
        lock_count = failed.lock_count,
        "second factor locked"
    );
    Ok(())
}

/// `POST I/mfa/enrol` (C8).
async fn enrol_code(p: &Proved<'_>, pages: &Pages, code: Secret<String>) -> Response {
    let value = &p.read.value;
    let mfa = p.tenant_values.mfa();
    let Some(seed) = enrolment_seed(p.state, value, p.token.expose()) else {
        return pages.unavailable();
    };
    let verdict = totp::check(
        &seed,
        code.expose(),
        p.state.clock.now().as_second(),
        mfa.skew_steps,
        None,
    );
    drop(code);
    let totp::Verdict::Accepted(step) = verdict else {
        return enrol_failed(p, pages, &mfa).await;
    };
    let mut locked = match lock_user(p).await {
        Ok(locked) => locked,
        Err(stop) => return stopped(p, pages, stop).await,
    };
    let enrolled = enrol_locked(p, &mut locked, &seed, step, &mfa).await;
    let (codes, audit, wakes) = match enrolled {
        Ok(done) => done,
        Err(stop) => {
            drop(locked);
            return stopped(p, pages, stop).await;
        }
    };
    let Locked { tx, .. } = locked;
    if Revocations::new()
        .commit_audited(&p.state.outbox, tx, wakes, audit, &p.state.audit)
        .await
        .is_err()
    {
        return pages.unavailable();
    }
    tracing::info!(
        target: "security",
        action = "mfa.enrolled",
        tenant_id = %p.ctx.id(),
        user_id = %value.user_id,
        "second factor enrolled"
    );
    let origin = origin_of(&value.pending.grant.redirect_uri);
    let (cont, recovery, cancel) = (p.ctx.path(CONTINUE), p.ctx.path(RECOVERY), p.ctx.path(CANCEL));
    let form = MfaForm {
        action: &cont,
        recovery_action: &recovery,
        cancel_action: &cancel,
        mfa_request: p.token.expose(),
        error: None,
    };
    let shown: Vec<String> = codes.iter().map(|c| c.expose().clone()).collect();
    pages.mfa_codes(&form, &shown, &origin)
}

/// A wrong enrolment code (C8): counted on the ticket; at the limit the ticket is taken.
async fn enrol_failed(p: &Proved<'_>, pages: &Pages, mfa: &crate::settings::Mfa) -> Response {
    let value = &p.read.value;
    let failures = value.failures.saturating_add(1);
    let audited = async {
        let scope = p.ctx.scope()?;
        let mut tx = p
            .state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:mfa/flow"))
            .await
            .ok()?;
        let mut audit = Staged::new();
        stage_failed(p, &mut tx, &mut audit, "mfa-enrol-wrong").await.ok()?;
        audit.commit(&p.state.audit, tx).await.ok()
    }
    .await;
    if audited.is_none() {
        return pages.unavailable();
    }
    if i64::from(failures) >= i64::from(mfa.max_failures) {
        return match p.state.kv.take(Bucket::Tickets, &p.key, p.read.revision).await {
            Ok(()) | Err(KvError::Conflict) => pages.sign_in_error(MFA_ENROL_TOO_MANY),
            Err(_) => pages.unavailable(),
        };
    }
    let next = MfaTicket {
        failures,
        ..value.clone()
    };
    let ttl = remaining(p.state, value);
    match p
        .state
        .kv
        .update(
            Bucket::Tickets,
            &p.key,
            &next,
            p.read.revision,
            ttl,
            ticket::max_bytes(&p.values),
        )
        .await
    {
        Ok(_) => render(
            p.state,
            p.ctx,
            pages,
            p.token.expose(),
            &next,
            Some(MFA_WRONG_CODE),
            true,
            false,
        ),
        Err(KvError::Conflict) => pages.sign_in_error(NO_REQUEST),
        Err(_) => pages.unavailable(),
    }
}

/// A ticket's TTL left (at least one second).
fn remaining(state: &Identity, value: &MfaTicket) -> std::time::Duration {
    let left = value.expires_at.as_second() - state.clock.now().as_second();
    std::time::Duration::from_secs(u64::try_from(left).unwrap_or(0).max(1))
}

/// A correct enrolment code under the lock (C8): C6's checks (the user still has no factor), the
/// factor and its codes, `user.mfa_enrolled`, `mfa.enrolled`, and the ticket replaced by its
/// continuation. Answers the codes.
async fn enrol_locked(
    p: &Proved<'_>,
    locked: &mut Locked<'_>,
    seed: &Secret<Vec<u8>>,
    step: i64,
    mfa: &crate::settings::Mfa,
) -> Result<(Vec<Secret<String>>, Staged, Vec<kn_outbox::PendingReceipt>), Stop> {
    let value = &p.read.value;
    recheck(p, locked).await?;
    if store::factor_for_update(&mut locked.tx, &locked.lock)
        .await
        .map_err(|_| Stop::Unavailable)?
        .is_some()
    {
        return Err(Stop::Changed);
    }
    let factor_id = Uuid::now_v7();
    let sealed = p
        .state
        .seed_keys
        .seal(seed.expose(), &factor_aad(p.ctx.id(), value.user_id, factor_id))
        .map_err(|_| Stop::Unavailable)?;
    let codes: Vec<Secret<String>> = (0..mfa.recovery_codes).map(|_| recovery::generate()).collect();
    let hashes: Vec<Secret<[u8; 32]>> = codes
        .iter()
        .filter_map(|c| recovery::normalize(c.expose()))
        .map(|n| recovery::hash(&p.state.hash_key, &n))
        .collect();
    if hashes.len() != codes.len() {
        return Err(Stop::Unavailable);
    }
    if !store::insert_factor(
        &mut locked.tx,
        &locked.lock,
        factor_id,
        &sealed.bytes,
        &sealed.key_id,
        step,
        &hashes,
    )
    .await
    .map_err(|_| Stop::Unavailable)?
    {
        return Err(Stop::Changed);
    }
    let mut wakes = Vec::new();
    if locked.current.active_password_user() {
        let notice = notices::enqueue(
            p.state,
            &mut locked.tx,
            &locked.lock,
            &locked.current,
            notices::Transition::MfaEnrolled(locked.current.now),
        )
        .await
        .map_err(|_| Stop::Unavailable)?;
        wakes.push(notice);
    }
    let mut audit = Staged::new();
    let event = p
        .attempt
        .stamp(events::mfa_enrolled(
            value.user_id,
            &value.pending.grant.client_id,
            u32::try_from(codes.len()).unwrap_or(u32::MAX),
            &value.method,
        ))
        .build()
        .map_err(|_| Stop::Unavailable)?;
    audit
        .enqueue(&p.state.audit, &mut locked.tx, event)
        .await
        .map_err(Stop::audit)?;
    let next = MfaTicket {
        step: Step::Codes,
        factor_id: Some(factor_id),
        seed: None,
        ..value.clone()
    };
    let ttl = remaining(p.state, value);
    match p
        .state
        .kv
        .update(
            Bucket::Tickets,
            &p.key,
            &next,
            p.read.revision,
            ttl,
            ticket::max_bytes(&p.values),
        )
        .await
    {
        Ok(_) => {}
        Err(KvError::Conflict) => return Err(Stop::Changed),
        Err(_) => return Err(Stop::Unavailable),
    }
    Ok((codes, audit, wakes))
}

/// `POST I/mfa/continue` (C8): the continuation completes the sign-in with `enrolled`.
async fn continue_codes(p: &Proved<'_>, pages: &Pages) -> Response {
    let mut locked = match lock_user(p).await {
        Ok(locked) => locked,
        Err(stop) => return stopped(p, pages, stop).await,
    };
    let value = &p.read.value;
    let factor = store::factor_for_update(&mut locked.tx, &locked.lock).await;
    match factor {
        Ok(Some(f)) if Some(f.id) == value.factor_id => {}
        Ok(_) => {
            drop(locked);
            return changed(p, pages).await;
        }
        Err(_) => return pages.unavailable(),
    }
    let done = SecondFactorDone::new(&value.method_kind, Some(SecondFactor::Enrolled), &[], None);
    complete(p, pages, locked, Staged::new(), done).await
}

/// C6's completion, under the lock the check took: the re-checks, the ticket taken, then the
/// forced change (`then_change`), or the session (and a federated sign-in's link), the commit and
/// 09a's end.
async fn complete(
    p: &Proved<'_>,
    pages: &Pages,
    locked: Locked<'_>,
    audit: Staged,
    done: SecondFactorDone,
) -> Response {
    let mut done = done;
    match complete_locked(p, locked, audit, &mut done).await {
        Ok((Completed::Change(epoch, expired), found)) => {
            let value = &p.read.value;
            let cookie = session::read_cookie(p.headers, &p.spec.name).unwrap_or_default();
            crate::password::forced::start(
                p.state,
                p.ctx,
                &p.values,
                &found,
                value.pending.clone(),
                &cookie,
                epoch,
                expired.then(|| value.method.clone()),
                &done,
                pages,
            )
            .await
        }
        Ok((Completed::Session(started), found)) => {
            tracing::info!(
                target: "security",
                action = "mfa.completed",
                tenant_id = %p.ctx.id(),
                user_id = %p.read.value.user_id,
                second_factor = done.second_factor().map_or("", SecondFactor::as_str),
                "second factor completed"
            );
            finish_sign_in(
                p.state,
                p.ctx,
                &p.tenant_values,
                &p.spec,
                &p.read.value.pending,
                &found,
                *started,
                pages,
            )
            .await
        }
        Err(Stop::Changed) => changed(p, pages).await,
        Err(stop) => stopped(p, pages, stop).await,
    }
}

/// A committed completion.
enum Completed {
    /// The forced or expired change follows: the epoch and `expired`.
    Change(i64, bool),
    /// The session.
    Session(Box<signin::StartedSession>),
}

async fn complete_locked(
    p: &Proved<'_>,
    mut locked: Locked<'_>,
    mut audit: Staged,
    done: &mut SecondFactorDone,
) -> Result<(Completed, LoginMatch), Stop> {
    let value = &p.read.value;
    let method = recheck(p, &mut locked).await?;
    // Kn-dev spec p9/09 R34: the session (or the forced change's ticket) records this row.
    done.set_method(crate::session::MethodId::of(method));
    let done = &*done;
    match p.state.kv.take(Bucket::Tickets, &p.key, p.read.revision).await {
        Ok(()) => {}
        Err(KvError::Conflict) => return Err(Stop::Changed),
        Err(_) => return Err(Stop::Unavailable),
    }
    let client_id = value.pending.grant.client_id.as_str();
    let second = events::second_of(done);
    let user = value.user_id;
    let db_now = sql::now(&mut locked.tx).await.map_err(|_| Stop::Unavailable)?;
    // The password sign-in reset nothing at its step (C6): the completion does.
    if value.method_kind == crate::core_client::sign_in::PASSWORD_KIND
        && let Some(credential) = sql::credential_for_update(&mut locked.tx, &locked.lock)
            .await
            .map_err(|_| Stop::Unavailable)?
    {
        sql::reset_failures(&mut locked.tx, credential.id)
            .await
            .map_err(|_| Stop::Unavailable)?;
    }
    if let Some(expired) = value.then_change {
        // A flagged credential's `sign-in.succeeded` is written now; an expired one's by the
        // completed change (kn-dev spec p5/04 C8).
        if !expired {
            let event = events::sign_in_succeeded(user, client_id, PASSWORD, &value.method, None, true, second);
            stage(p, &mut locked.tx, &mut audit, event).await?;
        }
        let epoch = crate::delivery::store::credential_epoch(&mut locked.tx, &locked.lock)
            .await
            .map_err(|_| Stop::Unavailable)?;
        let Locked { tx, found, .. } = locked;
        audit.commit(&p.state.audit, tx).await.map_err(|_| Stop::Unavailable)?;
        return Ok((Completed::Change(epoch, expired), found));
    }
    let started = match &value.federation {
        Some(fed) => {
            let plan = match (fed.link, fed.via.as_deref()) {
                (Some(link), _) => crate::federation::link::Plan::Existing(link),
                (None, Some(crate::store::sql::federation::VIA_CONFIRM_PASSWORD)) => {
                    crate::federation::link::Plan::new_by_password()
                }
                (None, Some(crate::store::sql::federation::VIA_VERIFIED_EMAIL)) => {
                    crate::federation::link::Plan::new_by_email()
                }
                (None, _) => return Err(Stop::Changed),
            };
            let subject = Secret::new(fed.subject.clone());
            let link_id = crate::federation::link::write(
                p.state,
                p.attempt,
                &mut locked.tx,
                &locked.lock,
                &mut audit,
                &plan,
                &fed.issuer,
                &subject,
                &fed.provider,
                &locked.found.email,
                // Kn-dev spec p9/09 R35: the link carries the method's node.
                done.method().and_then(|m| m.node),
            )
            .await
            .map_err(|stop| match stop {
                crate::federation::link::Stop::Unavailable => Stop::Unavailable,
                _ => Stop::Changed,
            })?;
            let event = events::federated_sign_in_succeeded(
                user,
                client_id,
                &value.method,
                &fed.provider,
                fed.provisioned.as_deref(),
                second,
                false,
            );
            stage(p, &mut locked.tx, &mut audit, event).await?;
            let new_session = Session::federated(
                p.state.clock.now(),
                fed.auth_time,
                db_now,
                locked.found.user_type.clone(),
                p.tenant_values.session_max_age(),
                &value.method,
                link_id,
            )
            .with_provider(fed.upstream.sid.as_deref(), fed.upstream.cap_seconds);
            start_session_with(
                p.state,
                p.ctx,
                &p.tenant_values,
                user,
                new_session,
                done,
                &locked.tx,
                &locked.lock,
            )
            .await
            .map_err(|_| Stop::Unavailable)?
        }
        None => {
            let event = events::sign_in_succeeded(user, client_id, PASSWORD, &value.method, None, false, second);
            stage(p, &mut locked.tx, &mut audit, event).await?;
            start_session(
                p.state,
                p.ctx,
                &p.tenant_values,
                &locked.found,
                done,
                &locked.tx,
                &locked.lock,
                db_now,
            )
            .await
            .map_err(|_| Stop::Unavailable)?
        }
    };
    let Locked { tx, found, .. } = locked;
    audit.commit(&p.state.audit, tx).await.map_err(|_| Stop::Unavailable)?;
    Ok((Completed::Session(Box::new(started)), found))
}

async fn stage(
    p: &Proved<'_>,
    tx: &mut TenantTx<'_>,
    audit: &mut Staged,
    event: kn_audit::AuditEventBuilder,
) -> Result<(), Stop> {
    let event = p.attempt.stamp(event).build().map_err(|_| Stop::Unavailable)?;
    audit.enqueue(&p.state.audit, tx, event).await.map_err(Stop::audit)
}
