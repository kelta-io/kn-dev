//! The broker flow (kn-dev spec p5/06 → The broker flow): the start, the callback and the
//! confirmation. Each runs as a detached attempt (like the password post), so every refusal waits
//! for `identity.sign-in.min-failure-ms` and writes `sign-in.failed` through its window.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_service::RequestId;
use tokio::time::Instant;
use url::Url;

use super::link::{self, Claimed, Plan, Resolved, Stop};
use super::provision::{self, Identified, Refused};
use super::{FedState, LinkRequest, STATE_MAX_BYTES, idtoken, jwks, reasons, token};
use crate::audit::Staged;
use crate::audit::attempt::{self, Attempt, detach};
use crate::audit::coalesce::Extra;
use crate::audit::events;
use crate::audit::outcome::{self, Federation, FederationRefusal};
use crate::core_client::LoginMatch;
use crate::core_client::provisioning::{Outcome, Provisioned};
use crate::core_client::sign_in::{OidcProvider, SignInData, SignInMethod};
use crate::oidc::signin::{
    self, Checked, FEDERATION, NO_REQUEST, OTHER_BROWSER, Proven, SignInHow, cookie_spec, form_data, origin_of,
    restart_sign_in,
};
use crate::oidc::{Pending, pending_key};
use crate::pages::read::tenant_pages;
use crate::pages::{ConfirmForm, Pages, SignInForm};
use crate::session::{self, CookieSpec, Session};
use crate::settings::Values;
use crate::store::kv::{Bucket, KvError, Read};
use crate::store::sql;
use crate::util::random_token;
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, set_cookie, single};

/// `I/federation/start`.
pub const START: &str = "/federation/start";
/// `I/federation/confirm`.
pub const CONFIRM: &str = "/federation/confirm";
/// `I/federation/callback/<provider name>`.
pub const CALLBACK: &str = "/federation/callback/";

/// RFC 6749 §4.1.2.1's error codes: any other `error` is recorded as `other`.
const IDP_ERRORS: [&str; 7] = [
    "invalid_request",
    "unauthorized_client",
    "access_denied",
    "unsupported_response_type",
    "invalid_scope",
    "server_error",
    "temporarily_unavailable",
];

fn extra(provider: &str, method: &str) -> Extra {
    Extra {
        provider: Some(provider.to_owned()),
        auth_method: (!method.is_empty()).then(|| method.to_owned()),
        ..Extra::default()
    }
}

/// Records a refusal at the floor. `false`: the write failed (the caller answers `503`).
pub(super) async fn refused(
    attempt: &Attempt,
    values: &Values,
    reason: &'static str,
    user: Option<uuid::Uuid>,
    client_id: Option<&str>,
    extra: Extra,
) -> bool {
    crate::metrics::federated_sign_in(reason);
    let Ok(decided) = attempt.decide() else {
        return false;
    };
    let refusal = FederationRefusal {
        reason,
        user,
        client_id: client_id.map(str::to_owned),
        extra,
    };
    outcome::settle_federation(attempt, decided, refusal, values).await
}

/// The sign-in page of `pending` with `#federation-failed` for `method`, or with
/// `#federation-pending` when `notice` (kn-dev spec p5/07 → Pending activation); status `200`.
fn failed_page(
    ctx: &TenantCtx,
    pages: &Pages,
    data: &SignInData,
    auth_request: &str,
    pending: &Pending,
    method: &str,
    notice: bool,
) -> Response {
    let action = ctx.path("/login");
    let start = ctx.path(START);
    let magic_link_action = ctx.path(crate::magic_link::REQUEST);
    let form = SignInForm {
        action: &action,
        auth_request,
        authorize_url: &pending.authorize_url,
        login_hint: "",
        failed: false,
        expired: false,
        start_action: &start,
        federation_failed: (!notice).then_some(method),
        federation_pending: notice,
        forgot_url: "",
        password_reset: false,
        magic_link_action: &magic_link_action,
        magic_link: crate::pages::MagicLinkNotice::None,
        changed: false,
        home_realm_action: &crate::federation::discover::action(ctx, data),
        home_realm_none: false,
    };
    pages.sign_in_data(data, &form, &origin_of(&pending.grant.redirect_uri))
}

/// The redirect URI of `provider` at `ctx`'s issuer.
pub fn redirect_uri(ctx: &TenantCtx, provider: &str) -> String {
    ctx.url(&format!("{CALLBACK}{provider}"))
}

/// Start steps 3–5 for `pending` (`auth_request`) and the offered `method`: the state, the cookie
/// and the `303` to the provider. `None`: KV could not take the state (the `503` page).
pub(super) async fn begin(
    state: &Identity,
    ctx: &TenantCtx,
    tenant_values: &Values,
    auth_request: &str,
    pending: &Pending,
    method: &SignInMethod,
    provider: &OidcProvider,
) -> Option<Response> {
    let name = method.provider.as_deref()?;
    let now = state.clock.now();
    let federation = tenant_values.federation();
    let left = std::time::Duration::try_from(pending.expires_at.duration_since(now)).unwrap_or_default();
    let ttl = federation.state_ttl.min(left).max(std::time::Duration::from_secs(1));
    let (state_token, nonce, verifier, binding) = (random_token(), random_token(), random_token(), random_token());
    let fresh_auth_after = if pending.prompt_login {
        Some(now)
    } else {
        pending
            .max_age
            .map(|max| now - jiff::SignedDuration::from_secs(i64::try_from(max).unwrap_or(i64::MAX).min(i64::MAX / 4)))
    };
    let record = FedState {
        tenant_id: ctx.id(),
        method: method.name.clone(),
        provider: name.to_owned(),
        issuer: provider.issuer.clone(),
        client_id: provider.client_id.clone(),
        auth_request: auth_request.to_owned(),
        binding: session::binding(&binding),
        nonce: nonce.clone(),
        verifier: verifier.clone(),
        fresh_auth_after,
        created_at: now,
        expires_at: now + ttl,
    };
    state
        .kv
        .create(
            Bucket::Pending,
            &super::state_key(&state_token),
            &record,
            ttl,
            STATE_MAX_BYTES,
        )
        .await
        .ok()?;
    let mut location = Url::parse(&provider.authorization_endpoint).ok()?;
    {
        let verifier = Secret::new(verifier);
        let mut query = location.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", &provider.client_id)
            .append_pair("redirect_uri", &redirect_uri(ctx, name))
            .append_pair("scope", &provider.scopes.join(" "))
            .append_pair("state", &state_token)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &super::challenge(&verifier))
            .append_pair("code_challenge_method", "S256");
        if pending.prompt_login {
            query.append_pair("prompt", "login");
        }
        if let Some(max) = pending.max_age {
            query.append_pair("max_age", &max.to_string());
        }
        // Kn-dev spec p10/14 R15: a constant of the provider, never the pending request's own.
        if !provider.acr_values.is_empty() {
            query.append_pair("acr_values", &provider.acr_values.join(" "));
        }
    }
    let values = state.settings.platform();
    let spec = cookie_spec(state, ctx, &values);
    let mut response = redirect(StatusCode::SEE_OTHER, location.as_str());
    set_cookie(&mut response, &super::set_cookie(&spec, &binding, ttl));
    Some(response)
}

/// `idp_hint` on authorize: the started method's `303`, or `None` (the page renders) when the
/// hint names no ready, offered method or the start could not be stored.
pub async fn hinted(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    auth_request: &str,
    pending: &Pending,
    hint: &str,
) -> Option<Response> {
    let data = form_data(state, ctx, headers, pending.branding()).await?;
    let (method, provider) = data.oidc_method(hint)?;
    let tenant_values = state.settings.tenant(ctx.tenant_id()?).await.ok()?;
    begin(state, ctx, &tenant_values, auth_request, pending, method, provider).await
}

/// The pending request `auth_request` of this browser (the session cookie's binding, 09a C5).
pub(super) enum Found {
    Open(Box<Read<Pending>>),
    /// Unknown, expired or another tenant's: restart.
    Gone,
    /// Another browser's.
    Other,
    Unavailable,
}

pub(super) async fn pending_of(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    spec: &CookieSpec,
    id: &str,
) -> Found {
    if id.is_empty() {
        return Found::Gone;
    }
    let now = state.clock.now();
    match state.kv.read::<Pending>(Bucket::Pending, &pending_key(id), now).await {
        Ok(Some(read)) if read.value.tenant_id == ctx.id() => {
            let cookie = session::read_cookie(headers, &spec.name);
            if cookie.as_deref().map(session::binding).as_deref() == Some(read.value.binding.as_str()) {
                Found::Open(Box::new(read))
            } else {
                Found::Other
            }
        }
        Ok(_) => Found::Gone,
        Err(_) => Found::Unavailable,
    }
}

// -----------------------------------------------------------------------------------------------
// 1. Start
// -----------------------------------------------------------------------------------------------

/// `POST I/federation/start` (form `auth_request`, `authorize_url`, `method`).
pub async fn start(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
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
        move |attempt| start_attempt(task, attempt, ctx, headers, body),
    )
    .await
}

async fn start_attempt(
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
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (auth_request, authorize_url, name) = (field("auth_request"), field("authorize_url"), field("method"));
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return unavailable();
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let pending = match pending_of(&state, &ctx, &headers, &spec, &auth_request).await {
        Found::Open(read) => read.value,
        Found::Gone => return restart_sign_in(&state, &ctx, &headers, &spec, &authorize_url).await,
        Found::Other => return tenant_pages(&state, &ctx, &headers).await.sign_in_error(OTHER_BROWSER),
        Found::Unavailable => return unavailable(),
    };
    let Some(data) = form_data(&state, &ctx, &headers, pending.branding()).await else {
        return unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    if let Some((method, provider)) = data.oidc_method(&name) {
        return begin(&state, &ctx, &tenant_values, &auth_request, &pending, method, provider)
            .await
            .unwrap_or_else(|| pages.unavailable());
    }
    let provider = data
        .methods
        .iter()
        .find(|m| m.name == name)
        .and_then(|m| m.provider.clone())
        .unwrap_or_default();
    if !refused(
        &attempt,
        &tenant_values,
        reasons::NOT_OFFERED,
        None,
        Some(&pending.grant.client_id),
        Extra {
            provider: (!provider.is_empty()).then_some(provider),
            auth_method: (!name.is_empty()).then(|| name.clone()),
            ..Extra::default()
        },
    )
    .await
    {
        return pages.unavailable();
    }
    failed_page(&ctx, &pages, &data, &auth_request, &pending, &name, false)
}

// -----------------------------------------------------------------------------------------------
// 2. Callback
// -----------------------------------------------------------------------------------------------

/// `GET I/federation/callback/<provider name>?code|error, state, iss`.
pub async fn callback(
    State(state): State<AppState>,
    Path((slug, provider)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    let query = uri.query().unwrap_or_default().to_owned();
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| callback_attempt(task, attempt, ctx, headers, query, provider),
    )
    .await
}

/// What the callback found once the state was taken: what a refusal renders and records.
struct Taken<'a> {
    state: &'a Identity,
    attempt: &'a Attempt,
    ctx: &'a TenantCtx,
    headers: &'a HeaderMap,
    tenant_values: &'a Values,
    spec: &'a CookieSpec,
    fed: &'a FedState,
    pending: Option<&'a Read<Pending>>,
}

impl Taken<'_> {
    /// A refusal from step 4 on: the sign-in page of the open pending request with
    /// `#federation-failed`, else the "Sign-in error" page; the federation cookie cleared.
    async fn refuse(&self, stop: Stop, extra: Extra) -> Response {
        let (reason, user) = match stop {
            Stop::Refused(reason, user) => (reason, user),
            Stop::Unavailable => {
                return self.done(tenant_pages(self.state, self.ctx, self.headers).await.unavailable());
            }
        };
        let client = self.pending.map(|p| p.value.grant.client_id.as_str());
        let written = refused(self.attempt, self.tenant_values, reason, user, client, extra).await;
        let pages = tenant_pages(self.state, self.ctx, self.headers).await;
        if !written {
            return self.done(pages.unavailable());
        }
        let response = match self.pending {
            Some(pending) => match form_data(self.state, self.ctx, self.headers, pending.value.branding()).await {
                Some(data) => {
                    let pages = self.state.pages.for_data(&self.ctx.tenant.name, &data);
                    failed_page(
                        self.ctx,
                        &pages,
                        &data,
                        &self.fed.auth_request,
                        &pending.value,
                        &self.fed.method,
                        reason == reasons::PENDING_ACTIVATION,
                    )
                }
                None => pages.unavailable(),
            },
            None => pages.sign_in_error(NO_REQUEST),
        };
        self.done(response)
    }

    /// [`Self::refuse`] with a provisioning refusal's details.
    async fn refuse_with(&self, refused: Refused, base: Extra) -> Response {
        let extra = refused.extra(base);
        self.refuse(refused.stop, extra).await
    }

    fn done(&self, mut response: Response) -> Response {
        set_cookie(&mut response, &super::clear_cookie(self.spec));
        response
    }
}

#[allow(clippy::too_many_lines)]
async fn callback_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    query: String,
    provider_name: String,
) -> Response {
    let unavailable = || state.pages.for_tenant(&ctx.tenant.name).unavailable();
    if !attempt.admit(&ctx, &headers).await {
        return unavailable();
    }
    let query = pairs(&query);
    let param = |name: &str| single(&query, name).ok().flatten();
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return unavailable();
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let now = state.clock.now();
    let invalid = |stop_user: Option<uuid::Uuid>, extra: Extra| {
        let (attempt, tenant_values, state, ctx, headers) = (&attempt, &tenant_values, &state, &ctx, &headers);
        async move {
            if !refused(attempt, tenant_values, reasons::STATE_INVALID, stop_user, None, extra).await {
                return tenant_pages(state, ctx, headers).await.unavailable();
            }
            tenant_pages(state, ctx, headers).await.sign_in_error(NO_REQUEST)
        }
    };
    // Step 1.
    let Some(state_token) = param("state").filter(|s| !s.is_empty()) else {
        return invalid(None, Extra::default()).await;
    };
    let key = super::state_key(state_token);
    let read = match state.kv.read::<FedState>(Bucket::Pending, &key, now).await {
        Ok(Some(read)) => read,
        Ok(None) => return invalid(None, Extra::default()).await,
        Err(_) => return unavailable(),
    };
    let fed = read.value.clone();
    // Step 2: not taken on a mismatch.
    let cookie = session::read_cookie(&headers, &super::cookie_name(&spec));
    if fed.tenant_id != ctx.id()
        || fed.provider != provider_name
        || cookie.as_deref().map(session::binding).as_deref() != Some(fed.binding.as_str())
    {
        return invalid(None, extra(&provider_name, "")).await;
    }
    // Step 3.
    match state.kv.take(Bucket::Pending, &key, read.revision).await {
        Ok(()) => {}
        Err(KvError::Conflict) => return invalid(None, extra(&fed.provider, &fed.method)).await,
        Err(_) => return unavailable(),
    }
    let pending = match state
        .kv
        .read::<Pending>(Bucket::Pending, &pending_key(&fed.auth_request), now)
        .await
    {
        Ok(found) => found.filter(|p| p.value.tenant_id == ctx.id()),
        Err(_) => return unavailable(),
    };
    let taken = Taken {
        state: &state,
        attempt: &attempt,
        ctx: &ctx,
        headers: &headers,
        tenant_values: &tenant_values,
        spec: &spec,
        fed: &fed,
        pending: pending.as_ref(),
    };
    let base = extra(&fed.provider, &fed.method);
    let refuse = |reason: &'static str| Stop::Refused(reason, None);
    // Step 4.
    let data = form_data(
        &state,
        &ctx,
        &headers,
        pending.as_ref().map(|p| p.value.branding()).unwrap_or_default(),
    )
    .await;
    let supported = data
        .as_ref()
        .and_then(|d| d.oidc_method(&fed.method))
        .is_some_and(|(_, p)| p.iss_parameter_supported);
    match param("iss") {
        Some(iss) if iss != fed.issuer => return taken.refuse(refuse(reasons::MIX_UP), base).await,
        None if supported => return taken.refuse(refuse(reasons::MIX_UP), base).await,
        _ => {}
    }
    // Step 5: `error_description` is never read.
    if let Some(error) = param("error") {
        let code = if IDP_ERRORS.contains(&error) { error } else { "other" };
        let extra = Extra {
            idp_error: Some(code.to_owned()),
            ..base
        };
        return taken.refuse(refuse(reasons::IDP_ERROR), extra).await;
    }
    // Step 6.
    let Some(data) = data else {
        return taken.refuse(Stop::Unavailable, base).await;
    };
    let offered = data.oidc_method(&fed.method).filter(|(m, p)| {
        m.provider.as_deref() == Some(fed.provider.as_str()) && p.issuer == fed.issuer && p.client_id == fed.client_id
    });
    let Some((method, provider)) = offered else {
        return taken.refuse(refuse(reasons::NOT_OFFERED), base).await;
    };
    let Some(pending) = pending.as_ref() else {
        return taken.refuse(refuse(reasons::STATE_INVALID), base).await;
    };
    let Some(code) = param("code").filter(|c| !c.is_empty()) else {
        return taken.refuse(refuse(reasons::TOKEN_REFUSED), base).await;
    };
    // Step 7: no transaction is open across the read, the token request or the JWKS fetch.
    let Ok(secret) = state.core.oidc_client_secret(ctx.id(), &fed.provider).await else {
        return taken.refuse(refuse(reasons::PROVIDER_UNAVAILABLE), base).await;
    };
    // Step 8.
    let federation = values.federation();
    let out = state
        .federation
        .outbound(values.egress_policy(), federation.timeout, federation.max_bytes);
    let verifier = Secret::new(fed.verifier.clone());
    let exchange = token::Exchange {
        code,
        redirect_uri: &redirect_uri(&ctx, &fed.provider),
        verifier: &verifier,
        secret,
    };
    let Some(id_token) = token::exchange(&out, provider, exchange).await else {
        return taken.refuse(refuse(reasons::TOKEN_REFUSED), base).await;
    };
    // Step 9.
    let invalid_token = |check: &str| Extra {
        check: Some(check.to_owned()),
        ..base.clone()
    };
    let parsed = match idtoken::parse(id_token.expose(), &provider.id_token_signing_algs) {
        Ok(parsed) => parsed,
        Err(check) => {
            return taken
                .refuse(refuse(reasons::ID_TOKEN_INVALID), invalid_token(check))
                .await;
        }
    };
    let Some(kty) = idtoken::kty_of(&parsed.alg) else {
        return taken
            .refuse(refuse(reasons::ID_TOKEN_INVALID), invalid_token("alg"))
            .await;
    };
    let ages = jwks::Ages {
        max_age: federation.jwks_max_age,
        min_refetch: federation.jwks_min_refetch,
    };
    let key = match state
        .federation
        .jwks
        .key(
            &out,
            ctx.id(),
            &provider.jwks_uri,
            parsed.kid.as_deref(),
            kty,
            &parsed.alg,
            now,
            ages,
        )
        .await
    {
        Ok(key) => key,
        Err(_) => return taken.refuse(refuse(reasons::PROVIDER_UNAVAILABLE), base).await,
    };
    let nonce = Secret::new(fed.nonce.clone());
    let expect = idtoken::Expect {
        issuer: &fed.issuer,
        client_id: &fed.client_id,
        nonce: &nonce,
        algs: &provider.id_token_signing_algs,
        fresh_auth_after: fed.fresh_auth_after,
        now,
        skew: federation.skew,
        max_age: federation.max_token_age,
    };
    let verified = match idtoken::check(parsed, key.as_ref(), &expect) {
        Ok(verified) => verified,
        Err(check) => {
            return taken
                .refuse(refuse(reasons::ID_TOKEN_INVALID), invalid_token(check))
                .await;
        }
    };
    // Steps 10, 11.
    let claimed = Claimed {
        provider: &fed.provider,
        issuer: &fed.issuer,
        subject: &verified.subject,
        email: verified.email.as_deref(),
        email_verified: verified.email_verified,
        claims: &verified.claims,
    };
    let resolved = match link::resolve(&state, &ctx, method, provider, &claimed).await {
        Ok(resolved) => resolved,
        Err(refused) => return taken.refuse_with(refused, base).await,
    };
    let auth_time = link::auth_time(verified.auth_time, now);
    // kn-dev spec p5/05 C3: the verified ID token's `amr`, when it is an array of strings.
    let idp_amr = amr_of(&verified.claims);
    let upstream = super::Upstream::of(&verified.claims, provider.session_max_age_seconds);
    let (user, plan, provisioned) = match resolved {
        Resolved::Linked {
            link,
            user,
            provisioned,
        } => (user, Plan::Existing(link), provisioned),
        Resolved::Provisioned(answer) => {
            match provisioned_user(&state, &attempt, &ctx, method, &claimed.identified(), &answer).await {
                Ok((user, link)) => {
                    let created = (answer.outcome == Outcome::Created).then_some(provision::CREATED);
                    (user, Plan::Existing(link), created)
                }
                Err(stop) => return taken.refuse(stop, base).await,
            }
        }
        Resolved::Link { user, provisioned } => (user, Plan::new_by_email(), provisioned),
        Resolved::Confirm { user } => {
            return confirm_page(
                &taken,
                pending,
                &data,
                method,
                &fed,
                &verified.subject,
                user,
                auth_time,
                idp_amr,
                upstream,
                cookie.as_deref(),
            )
            .await;
        }
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let who = Who {
        method: &fed.method,
        provider: &fed.provider,
        issuer: &fed.issuer,
        subject: &verified.subject,
        auth_time,
        auth_request: &fed.auth_request,
        provisioned,
        idp_amr: idp_amr.as_deref(),
        upstream: &upstream,
    };
    match sign_in(
        &state,
        &attempt,
        &ctx,
        &headers,
        &tenant_values,
        &spec,
        pending,
        method,
        &user,
        &plan,
        &who,
        &pages,
    )
    .await
    {
        Ok(response) => taken.done(response),
        Err(stop) => taken.refuse(stop, base).await,
    }
}

/// The identity a sign-in signs in with.
struct Who<'a> {
    method: &'a str,
    provider: &'a str,
    issuer: &'a str,
    subject: &'a Secret<String>,
    auth_time: jiff::Timestamp,
    /// The pending request's id, taken at the commit.
    auth_request: &'a str,
    /// `sign-in.succeeded`'s `provisioned` (kn-dev spec p5/07): `created` or `updated`.
    provisioned: Option<&'static str>,
    /// The ID token's `amr` (kn-dev spec p5/05 C3).
    idp_amr: Option<&'a [String]>,
    /// The ID token's `acr` and `sid` and the provider's cap (kn-dev spec p10/14).
    upstream: &'a super::Upstream,
}

/// The `amr` claim of a verified ID token: `None` unless it is an array of strings.
fn amr_of(claims: &serde_json::Map<String, serde_json::Value>) -> Option<Vec<String>> {
    claims
        .get("amr")?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// Kn-dev spec p5/07 → Create, steps 2 and 3: the `jit` link of the user core answered, written
/// whatever its status, then the user checks (`pending-activation` for a `PENDING_ACTIVATION`
/// user) and the offer check. The user and the link's id.
async fn provisioned_user(
    state: &Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    method: &SignInMethod,
    who: &Identified<'_>,
    answer: &Provisioned,
) -> Result<(LoginMatch, uuid::Uuid), Stop> {
    // Kn-dev spec p9/09 R35: the link carries the provider's node.
    let link = provision::link(state, attempt, ctx, who, &answer.user, method.org_node_id).await?;
    let (principal, assignments) = link::admit_user(state, ctx, method, answer.user.user_id).await?;
    let user = LoginMatch {
        profile_id: principal.profile_id,
        profile_name: principal.profile_name.clone(),
        user_type: principal.user_type.clone(),
        assignments,
        ..answer.user.login_match()
    };
    Ok((user, link))
}

/// The success path (spec p5/06 → Success): one `TenantTx` under the user's lock that re-reads
/// the link and writes the link, `federated-identity.linked`, the session, `sign-in.succeeded`
/// and `lastSignInAt`, and takes the pending request; then 09a's end of a sign-in.
#[allow(clippy::too_many_arguments)]
async fn sign_in(
    state: &Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    tenant_values: &Values,
    spec: &CookieSpec,
    pending: &Read<Pending>,
    method: &SignInMethod,
    user: &LoginMatch,
    plan: &Plan,
    who: &Who<'_>,
    pages: &Pages,
) -> Result<Response, Stop> {
    let scope = ctx.scope().ok_or(Stop::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/flow"))
        .await
        .map_err(|_| Stop::Unavailable)?;
    let lock = sql::lock_user(&mut tx, user.user_id)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let mut staged = Staged::new();
    complete(
        state,
        attempt,
        ctx,
        headers,
        tenant_values,
        spec,
        pending,
        method,
        user,
        plan,
        who,
        pages,
        Proven {
            tx,
            lock,
            db_now: jiff::Timestamp::UNIX_EPOCH,
            audit: std::mem::take(&mut staged),
            done: None,
        },
    )
    .await
}

/// The part of [`sign_in`] a confirmation shares: under `proven`'s lock, the MFA step (kn-dev spec
/// p5/05 C4, C6), then the link, the session, `sign-in.succeeded`, the pending request taken, the
/// commit, then 09a's end. A step due writes nothing: the link waits in the MFA ticket.
#[allow(clippy::too_many_arguments)]
async fn complete(
    state: &Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    tenant_values: &Values,
    spec: &CookieSpec,
    pending: &Read<Pending>,
    method: &SignInMethod,
    user: &LoginMatch,
    plan: &Plan,
    who: &Who<'_>,
    pages: &Pages,
    proven: Proven<'_>,
) -> Result<Response, Stop> {
    let Proven {
        mut tx,
        lock,
        audit: staged,
        ..
    } = proven;
    // Kn-dev spec p9/02 R33: the rule of the assignment the grant will be bound to.
    let profile = crate::assignments::mfa_profile(
        method,
        &user.user_type,
        &user.assignments,
        pending.value.org_assignment,
        true,
        user.profile_name.as_deref(),
    );
    let decision = crate::mfa::decide(
        &mut tx,
        &lock,
        method,
        profile,
        crate::mfa::rule::Idp {
            amr: who.idp_amr,
            acr: who.upstream.acr.as_deref(),
        },
    )
    .await
    .map_err(|_| Stop::Unavailable)?;
    let done = match decision {
        crate::mfa::Decision::Done(done) => done,
        crate::mfa::Decision::Step(factor) => {
            drop(staged);
            drop(tx);
            match state
                .kv
                .take(Bucket::Pending, &pending_key(who.auth_request), pending.revision)
                .await
            {
                Ok(()) => {}
                Err(KvError::Conflict) => return Err(Stop::Refused(reasons::STATE_INVALID, Some(user.user_id))),
                Err(_) => return Err(Stop::Unavailable),
            }
            let (link, via) = match plan {
                Plan::Existing(id) => (Some(*id), None),
                Plan::New(via) => (None, Some((*via).to_owned())),
            };
            let federated = crate::mfa::ticket::Federated {
                provider: who.provider.to_owned(),
                issuer: who.issuer.to_owned(),
                subject: who.subject.expose().clone(),
                auth_time: who.auth_time,
                provisioned: who.provisioned.map(str::to_owned),
                link,
                via,
                upstream: who.upstream.clone(),
            };
            let begin = crate::mfa::flow::Begin {
                found: user,
                method,
                factor,
                credential_epoch: None,
                then_change: None,
                federation: Some(federated),
            };
            let cookie = session::read_cookie(headers, &spec.name).unwrap_or_default();
            let values = state.settings.platform();
            return Ok(crate::mfa::flow::start(
                state,
                ctx,
                &values,
                tenant_values,
                begin,
                pending.value.clone(),
                &cookie,
                pages,
            )
            .await);
        }
    };
    let mut staged = staged;
    let link_id = link::write(
        state,
        attempt,
        &mut tx,
        &lock,
        &mut staged,
        plan,
        who.issuer,
        who.subject,
        who.provider,
        &user.email,
        method.org_node_id,
    )
    .await?;
    let db_now = sql::now(&mut tx).await.map_err(|_| Stop::Unavailable)?;
    let event = attempt
        .stamp(events::federated_sign_in_succeeded(
            user.user_id,
            &pending.value.grant.client_id,
            who.method,
            who.provider,
            who.provisioned,
            events::second_of(&done),
            done.idp_acr_matched(),
        ))
        .build()
        .map_err(|_| Stop::Unavailable)?;
    staged
        .enqueue(&state.audit, &mut tx, event)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let now = state.clock.now();
    let new_session = Session::federated(
        now,
        who.auth_time,
        db_now,
        user.user_type.clone(),
        tenant_values.session_max_age(),
        who.method,
        link_id,
    )
    .with_provider(who.upstream.sid.as_deref(), who.upstream.cap_seconds);
    let started = signin::start_session_with(state, ctx, tenant_values, user.user_id, new_session, &done, &tx, &lock)
        .await
        .map_err(|_| Stop::Unavailable)?;
    match state
        .kv
        .take(Bucket::Pending, &pending_key(who.auth_request), pending.revision)
        .await
    {
        Ok(()) => {}
        Err(KvError::Conflict) => return Err(Stop::Refused(reasons::STATE_INVALID, Some(user.user_id))),
        Err(_) => return Err(Stop::Unavailable),
    }
    staged.commit(&state.audit, tx).await.map_err(|_| Stop::Unavailable)?;
    crate::metrics::federated_sign_in(if who.provisioned.is_some() {
        "provisioned"
    } else {
        "succeeded"
    });
    Ok(signin::finish_sign_in(state, ctx, tenant_values, spec, &pending.value, user, started, pages).await)
}

/// C12: a link request and the confirmation page; the federation cookie kept for it (its
/// `Max-Age` the request's TTL).
#[allow(clippy::too_many_arguments)]
async fn confirm_page(
    taken: &Taken<'_>,
    pending: &Read<Pending>,
    data: &SignInData,
    method: &SignInMethod,
    fed: &FedState,
    subject: &Secret<String>,
    user: LoginMatch,
    auth_time: jiff::Timestamp,
    amr: Option<Vec<String>>,
    upstream: super::Upstream,
    cookie: Option<&str>,
) -> Response {
    let (state, ctx) = (taken.state, taken.ctx);
    let base = extra(&fed.provider, &fed.method);
    // The password kind must be offered to the user (else `method-not-offered`): it allows one of
    // the user's live assignments (kn-dev spec p9/02 R33; at none of their nodes,
    // `method-not-allowed`, kn-dev spec p9/09 R18, R26).
    let Some(password) = data.password_method() else {
        return taken
            .refuse(Stop::Refused(reasons::NOT_OFFERED, Some(user.user_id)), base)
            .await;
    };
    if let Err(stop) = link::method_check(password, &user.user_type, &user.assignments, user.user_id) {
        return taken.refuse(stop, base).await;
    }
    match link::has_issuer_link(state, ctx, user.user_id, &fed.issuer).await {
        Ok(false) => {}
        Ok(true) => {
            return taken
                .refuse(Stop::Refused(reasons::ALREADY_LINKED, Some(user.user_id)), base)
                .await;
        }
        Err(stop) => return taken.refuse(stop, base).await,
    }
    let now = state.clock.now();
    let ttl = taken.tenant_values.federation().link_ttl;
    let request = LinkRequest {
        tenant_id: ctx.id(),
        method: method.name.clone(),
        provider: fed.provider.clone(),
        issuer: fed.issuer.clone(),
        subject: subject.expose().clone(),
        user_id: user.user_id,
        email: user.email.clone(),
        auth_request: fed.auth_request.clone(),
        binding: fed.binding.clone(),
        auth_time,
        expires_at: now + ttl,
        amr,
        upstream,
    };
    let pages = state.pages.for_data(&ctx.tenant.name, data);
    match link_page(state, ctx, &pages, &request, false, cookie, &pending.value).await {
        Some(response) => response,
        None => taken.done(pages.unavailable()),
    }
}

/// Stores `request` under a new id and renders the confirmation page for it.
async fn link_page(
    state: &Identity,
    ctx: &TenantCtx,
    pages: &Pages,
    request: &LinkRequest,
    failed: bool,
    cookie: Option<&str>,
    pending: &Pending,
) -> Option<Response> {
    let now = state.clock.now();
    let ttl = std::time::Duration::try_from(request.expires_at.duration_since(now)).ok()?;
    if ttl.is_zero() {
        return None;
    }
    let id = random_token();
    state
        .kv
        .create(Bucket::Pending, &super::link_key(&id), request, ttl, STATE_MAX_BYTES)
        .await
        .ok()?;
    let action = ctx.path(CONFIRM);
    let email = link::masked(&request.email);
    let form = ConfirmForm {
        action: &action,
        link_request: &id,
        email: &email,
        failed,
    };
    let mut response = pages.federation_confirm(&form, &origin_of(&pending.grant.redirect_uri));
    let values = state.settings.platform();
    let spec = cookie_spec(state, ctx, &values);
    set_cookie(&mut response, &super::set_cookie(&spec, cookie?, ttl));
    Some(response)
}

// -----------------------------------------------------------------------------------------------
// 3. Confirmation
// -----------------------------------------------------------------------------------------------

/// `POST I/federation/confirm` (form `link_request`, `password`; C12).
pub async fn confirm(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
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
        move |attempt| confirm_attempt(task, attempt, ctx, headers, body),
    )
    .await
}

#[allow(clippy::too_many_lines)]
async fn confirm_attempt(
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
    let mut form = pairs(&body);
    let id = single(&form, "link_request")
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_owned();
    let Ok(Some(password)) = crate::web::take_secret(&mut form, "password") else {
        return tenant_pages(&state, &ctx, &headers).await.sign_in_error(NO_REQUEST);
    };
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return unavailable();
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let now = state.clock.now();
    let invalid = |extra: Extra| {
        let (attempt, tenant_values, state, ctx, headers) = (&attempt, &tenant_values, &state, &ctx, &headers);
        async move {
            if !refused(attempt, tenant_values, reasons::STATE_INVALID, None, None, extra).await {
                return tenant_pages(state, ctx, headers).await.unavailable();
            }
            tenant_pages(state, ctx, headers).await.sign_in_error(NO_REQUEST)
        }
    };
    // Steps 1–3.
    if id.is_empty() {
        return invalid(Extra::default()).await;
    }
    let key = super::link_key(&id);
    let read = match state.kv.read::<LinkRequest>(Bucket::Pending, &key, now).await {
        Ok(Some(read)) => read,
        Ok(None) => return invalid(Extra::default()).await,
        Err(_) => return unavailable(),
    };
    let request = read.value.clone();
    let cookie = session::read_cookie(&headers, &super::cookie_name(&spec));
    if request.tenant_id != ctx.id()
        || cookie.as_deref().map(session::binding).as_deref() != Some(request.binding.as_str())
    {
        return invalid(extra(&request.provider, "")).await;
    }
    match state.kv.take(Bucket::Pending, &key, read.revision).await {
        Ok(()) => {}
        Err(KvError::Conflict) => return invalid(extra(&request.provider, &request.method)).await,
        Err(_) => return unavailable(),
    }
    let pending = match state
        .kv
        .read::<Pending>(Bucket::Pending, &pending_key(&request.auth_request), now)
        .await
    {
        Ok(found) => found.filter(|p| p.value.tenant_id == ctx.id()),
        Err(_) => return unavailable(),
    };
    let fed = FedState {
        tenant_id: request.tenant_id,
        method: request.method.clone(),
        provider: request.provider.clone(),
        issuer: request.issuer.clone(),
        client_id: String::new(),
        auth_request: request.auth_request.clone(),
        binding: request.binding.clone(),
        nonce: String::new(),
        verifier: String::new(),
        fresh_auth_after: None,
        created_at: now,
        expires_at: request.expires_at,
    };
    let taken = Taken {
        state: &state,
        attempt: &attempt,
        ctx: &ctx,
        headers: &headers,
        tenant_values: &tenant_values,
        spec: &spec,
        fed: &fed,
        pending: pending.as_ref(),
    };
    let base = extra(&request.provider, &request.method);
    let Some(pending) = pending.as_ref() else {
        return taken
            .refuse(Stop::Refused(reasons::STATE_INVALID, Some(request.user_id)), base)
            .await;
    };
    let Some(data) = form_data(&state, &ctx, &headers, pending.value.branding()).await else {
        return taken.done(unavailable());
    };
    let offered = data
        .oidc_method(&request.method)
        .filter(|(m, p)| m.provider.as_deref() == Some(request.provider.as_str()) && p.issuer == request.issuer);
    let Some((method, provider)) = offered else {
        return taken
            .refuse(Stop::Refused(reasons::NOT_OFFERED, Some(request.user_id)), base)
            .await;
    };
    // Kn-dev spec p9/09 R15: judged again at the post (the user's email is the ID token's, C11).
    if let Err(stop) = link::domain_rule(method, provider, Some(&request.email), Some(request.user_id)) {
        return taken.refuse(stop, base).await;
    }
    // The user checks before the password (no transaction is open across a core call).
    if let Err(stop) = link::admit_user(&state, &ctx, method, request.user_id).await {
        return taken.refuse(stop, base).await;
    }
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let federation = Federation {
        provider: request.provider.clone(),
        auth_method: request.method.clone(),
    };
    let how = SignInHow {
        client_id: &pending.value.grant.client_id,
        method: FEDERATION,
        password_method: data.password_method(),
        federation: Some(&federation),
        assignment: None,
    };
    // Step 3: the password path of p5/02 and 09a, exactly.
    let checked = signin::check_password(&state, &attempt, &ctx, &tenant_values, &request.email, password, how).await;
    let (found, proven) = match checked {
        Checked::Unavailable => return taken.done(pages.unavailable()),
        Checked::Limited(retry_after) => return taken.done(attempt::limited(pages.unavailable(), retry_after)),
        // A confirmation decides its MFA step in `complete` (never `Step` here).
        Checked::NotOffered | Checked::MustChange(..) | Checked::Step(..) => {
            crate::metrics::federated_sign_in(reasons::NOT_OFFERED);
            return taken.done(failed_page(
                &ctx,
                &pages,
                &data,
                &request.auth_request,
                &pending.value,
                &request.method,
                false,
            ));
        }
        Checked::Failed => {
            crate::metrics::federated_sign_in("link-confirm-failed");
            // Step 4: a new request until the account locks.
            let locked = match state
                .db
                .begin_tenant(
                    &crate::store::scope(tenant_id),
                    kn_db::NodeBinding::root("kn-identity:federation/flow"),
                )
                .await
            {
                Ok(mut tx) => {
                    let credential = sql::credential(&mut tx, request.user_id).await.ok().flatten();
                    let _ = tx.commit().await;
                    credential.is_some_and(|c| c.is_locked(state.clock.now()))
                }
                Err(_) => return taken.done(pages.unavailable()),
            };
            if !locked
                && let Some(response) =
                    link_page(&state, &ctx, &pages, &request, true, cookie.as_deref(), &pending.value).await
            {
                return response;
            }
            return taken.done(failed_page(
                &ctx,
                &pages,
                &data,
                &request.auth_request,
                &pending.value,
                &request.method,
                false,
            ));
        }
        Checked::Ok(found, proven) => (found, proven),
    };
    if found.user_id != request.user_id {
        drop(proven);
        return taken
            .refuse(Stop::Refused(reasons::NO_ACCOUNT, Some(request.user_id)), base)
            .await;
    }
    let subject = Secret::new(request.subject.clone());
    let who = Who {
        method: &request.method,
        provider: &request.provider,
        issuer: &request.issuer,
        subject: &subject,
        auth_time: request.auth_time,
        auth_request: &request.auth_request,
        provisioned: None,
        idp_amr: request.amr.as_deref(),
        upstream: &request.upstream,
    };
    // Step 5.
    let plan = Plan::new_by_password();
    match complete(
        &state,
        &attempt,
        &ctx,
        &headers,
        &tenant_values,
        &spec,
        pending,
        method,
        &found,
        &plan,
        &who,
        &pages,
        *proven,
    )
    .await
    {
        Ok(response) => taken.done(response),
        Err(stop) => taken.refuse(stop, base).await,
    }
}
