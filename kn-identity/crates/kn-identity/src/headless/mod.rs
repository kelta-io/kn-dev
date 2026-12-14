//! The headless portal (kn-dev spec p5/11): a tenant's own frontend signs its portal users in and
//! up through JSON:API, with no kn-identity page in between.
//!
//! - `POST I/sign-in-links` ([`sign_in_links`]): the headless request. Steps 1–3 decide on the
//!   request alone (shape, the portal app, the bot challenge) and look up no user; from step 4 the
//!   answer is one `202` for every address, at the failure floor. An eligible portal user gets a
//!   **link-code**: a `MAGIC_LINK` claim link, `ksl_` and 43 base64url characters, minted with the
//!   headless request stored on its row and mailed as the request's redirect URI with
//!   `#code=…&state=…&iss=…`.
//! - `POST I/portal-signups` ([`signup`]): the same steps 1–3 (the challenge always), the same
//!   `202` at the floor, and the work detached on a bounded pool: core creates or resets a pending
//!   signup user, and a `PORTAL_SIGNUP` link-code is mailed with `user.portal_signup`.
//! - The link-code is redeemed only at `POST I/oauth2/token` with PKCE ([`token`]).
//!
//! No refusal reason reaches an answer, a log line at `INFO` or above, or a metric label.

// An error object is the refusal path's value (as in kn-jsonapi).
#![allow(clippy::result_large_err)]

pub mod core;
pub mod signup;
pub mod store;
pub mod token;

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::TenantId;
use kn_jsonapi::{ErrorObject, Source};
use kn_service::RequestId;
use serde_json::{Map, Value};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::attempt::{Attempt, Decided, detach};
use crate::audit::coalesce::{self, CHALLENGE_FAILED, Extra, Observation};
use crate::audit::links::{self, Acting};
use crate::audit::outcome::{Failure, Purpose as Outcome, Reason, settle};
use crate::bot_challenge::{self, ChallengeKey, Verdict};
use crate::core_client::ConnectedApp;
use crate::core_client::security;
use crate::delivery::crypto::{FrozenRequest, Identity as IntentIdentity, Purpose};
use crate::delivery::fence;
use crate::settings::Values;
use crate::store::sql::{self, UserLock};
use crate::web::{AppState, Identity, TenantCtx, api_error, create_attributes, field_error, resolve};

/// `POST I/sign-in-links`.
pub const SIGN_IN_LINKS: &str = "/sign-in-links";
/// `POST I/portal-signups`.
pub const PORTAL_SIGNUPS: &str = "/portal-signups";
/// The longest name a signup takes (each of `firstName`, `lastName`).
pub const MAX_NAME_CHARS: usize = 100;
/// The scopes a headless request may ask for (p5/08 C1).
pub const SCOPES: [&str; 4] = ["openid", "profile", "email", "api"];

/// The one answer of both routes from step 4 on.
pub fn accepted() -> Response {
    let body = serde_json::json!({"jsonapi": {"version": "1.1"}, "meta": {"status": "accepted"}});
    let mut response = (
        StatusCode::ACCEPTED,
        [(header::CONTENT_TYPE, crate::web::JSON_API)],
        body.to_string(),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The headless request's attributes, checked (step 1).
#[derive(Debug, Clone)]
pub struct Ask {
    /// Trimmed and lower-cased.
    pub email: String,
    /// The portal app's client id, as sent.
    pub client_id: String,
    /// The redirect URI, as sent.
    pub redirect_uri: String,
    /// The requested scope, split on spaces.
    pub scope: Vec<String>,
    /// The app's `state`, echoed in the link's fragment.
    pub state: Option<String>,
    /// The app's `nonce`, put in the ID token.
    pub nonce: Option<String>,
    /// BASE64URL(SHA-256(verifier)).
    pub code_challenge: String,
    /// The bot challenge's solution, if sent.
    pub bot_challenge: Option<String>,
    /// A signup's names, trimmed; `None` when absent or empty.
    pub first_name: Option<String>,
    /// See `first_name`.
    pub last_name: Option<String>,
}

fn at(name: &str) -> String {
    format!("/data/attributes/{name}")
}

fn invalid(name: &str, detail: &str) -> ErrorObject {
    field_error("INVALID_PAYLOAD", detail, &at(name))
}

/// `400` `INVALID_CLIENT` at `name`'s pointer (step 2): one answer for an unknown, inactive or
/// non-portal app.
pub fn invalid_client(name: &str) -> ErrorObject {
    ErrorObject::new(
        StatusCode::BAD_REQUEST,
        "INVALID_CLIENT",
        "The client is not valid for this request",
    )
    .with_title("Bad Request")
    .with_source(Source::Pointer(at(name)))
}

/// `400` `BOT_CHALLENGE_FAILED` (step 3), one answer for every reason.
pub fn challenge_failed() -> ErrorObject {
    ErrorObject::new(
        StatusCode::BAD_REQUEST,
        "BOT_CHALLENGE_FAILED",
        "The bot challenge failed",
    )
    .with_title("Bad Request")
    .with_source(Source::Pointer(at("botChallenge")))
}

fn string<'a>(attributes: &'a Map<String, Value>, name: &str) -> Result<Option<&'a str>, ErrorObject> {
    match attributes.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(invalid(name, "Must be a string")),
    }
}

fn printable(value: &str) -> bool {
    value.bytes().all(|b| (0x20..0x7f).contains(&b))
}

fn name(attributes: &Map<String, Value>, key: &str) -> Result<Option<String>, ErrorObject> {
    let Some(value) = string(attributes, key)? else {
        return Ok(None);
    };
    let value = value.trim();
    if value.chars().count() > MAX_NAME_CHARS || value.chars().any(char::is_control) {
        return Err(invalid(
            key,
            "Must be at most 100 characters, without control characters",
        ));
    }
    Ok((!value.is_empty()).then(|| value.to_owned()))
}

/// Step 1's attribute checks, each at its pointer. `signup` reads the names too.
pub fn parse(body: &str, kind: &str, signup: bool, max_parameter_bytes: usize) -> Result<Ask, ErrorObject> {
    let attributes = create_attributes(body, kind)?;
    let email = string(&attributes, "email")?
        .and_then(crate::magic_link::normalize_email)
        .ok_or_else(|| invalid("email", "Must be an email address"))?;
    let client_id = string(&attributes, "clientId")?
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("clientId", crate::web::REQUIRED))?
        .to_owned();
    let redirect_uri = string(&attributes, "redirectUri")?
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("redirectUri", crate::web::REQUIRED))?
        .to_owned();
    let scope: Vec<String> = string(&attributes, "scope")?
        .unwrap_or_default()
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if scope.is_empty() {
        return Err(invalid("scope", crate::web::REQUIRED));
    }
    let code_challenge = string(&attributes, "codeChallenge")?.unwrap_or_default();
    if code_challenge.len() != 43
        || !code_challenge
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid("codeChallenge", "Must be 43 base64url characters"));
    }
    match string(&attributes, "codeChallengeMethod")? {
        None | Some("S256") => {}
        Some(_) => return Err(invalid("codeChallengeMethod", "Must be S256")),
    }
    let bounded = |key: &str| -> Result<Option<String>, ErrorObject> {
        match string(&attributes, key)? {
            None => Ok(None),
            Some(value) if value.len() <= max_parameter_bytes && printable(value) => Ok(Some(value.to_owned())),
            Some(_) => Err(invalid(key, "Must be printable ASCII within the parameter limit")),
        }
    };
    let state = bounded("state")?;
    let nonce = bounded("nonce")?;
    let bot_challenge = string(&attributes, "botChallenge")?.map(str::to_owned);
    let (first_name, last_name) = if signup {
        (name(&attributes, "firstName")?, name(&attributes, "lastName")?)
    } else {
        (None, None)
    };
    Ok(Ask {
        email,
        client_id,
        redirect_uri,
        scope,
        state,
        nonce,
        code_challenge: code_challenge.to_owned(),
        bot_challenge,
        first_name,
        last_name,
    })
}

/// Step 2: the active portal app of this issuer's tenant that `ask` names, its redirect URI byte
/// for byte (no any-port rule: a mailed link matches exactly) and a subset of its scopes.
pub fn portal_app(state: &Identity, tenant: Uuid, ask: &Ask) -> Result<std::sync::Arc<ConnectedApp>, ErrorObject> {
    let app = state
        .connected_apps
        .portal_app(tenant, &ask.client_id)
        .ok_or_else(|| invalid_client("clientId"))?;
    if !app.redirect_uris.iter().any(|uri| uri == &ask.redirect_uri) {
        return Err(invalid_client("redirectUri"));
    }
    if !ask
        .scope
        .iter()
        .all(|s| SCOPES.contains(&s.as_str()) && app.scopes.contains(s))
    {
        return Err(invalid_client("scope"));
    }
    Ok(app)
}

/// The mailed link: the request's redirect URI with `#code=<link-code>&state=<state>&iss=<I>`
/// (`state` only when the request had one), built from the stored request, never a header.
pub fn mailed_link(redirect_uri: &str, code: &Secret<String>, state: Option<&str>, issuer: &str) -> Secret<String> {
    let mut fragment = form_urlencoded::Serializer::new(String::new());
    fragment.append_pair("code", code.expose());
    if let Some(state) = state {
        fragment.append_pair("state", state);
    }
    fragment.append_pair("iss", issuer);
    Secret::new(format!("{redirect_uri}#{}", fragment.finish()))
}

/// Shared by both routes: the shape, the body cap, the app and the challenge (steps 1–3), before
/// anything is detached or floored. Answers the checked request and its app, or the answer.
pub struct Checked {
    /// The request.
    pub ask: Ask,
    /// Its portal app.
    pub app: std::sync::Arc<ConnectedApp>,
    /// The tenant's values.
    pub values: Values,
}

/// What steps 1–3 answered instead of going on.
pub enum Early {
    /// A JSON:API error, at its own status.
    Error(ErrorObject),
    /// A `503`.
    Unavailable,
}

/// The route name of `identity_bot_challenge_total` and `bot-challenge.failed`.
fn route_name(path: &str) -> &'static str {
    if path == PORTAL_SIGNUPS {
        "portal-signups"
    } else {
        "sign-in-links"
    }
}

/// Steps 1–3. `challenge_always` is the signup's rule (no setting turns it off).
pub async fn check(
    state: &Identity,
    attempt: &Attempt,
    decided: &Decided,
    ctx: &TenantCtx,
    path: &'static str,
    body: &str,
    challenge_always: bool,
) -> Result<Checked, Early> {
    let tenant = ctx.tenant_id().ok_or(Early::Unavailable)?;
    let values = state.settings.tenant(tenant).await.map_err(|_| Early::Unavailable)?;
    attempt.set_floor(values.min_failure());
    if body.len() > values.max_request_bytes() {
        return Err(Early::Error(
            ErrorObject::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                format!("The request body is larger than {} bytes", values.max_request_bytes()),
            )
            .with_title("Payload Too Large"),
        ));
    }
    let kind = if path == PORTAL_SIGNUPS {
        "portal-signups"
    } else {
        "sign-in-links"
    };
    let ask = parse(body, kind, path == PORTAL_SIGNUPS, values.max_parameter_bytes()).map_err(Early::Error)?;
    let app = portal_app(state, ctx.id(), &ask).map_err(Early::Error)?;
    if challenge_always || values.bot_challenge_sign_in_links() {
        let key = ChallengeKey::derive(&state.hash_key);
        let now = jiff::Timestamp::now().as_second();
        let verdict = bot_challenge::verify(&state.kv, &key, ctx.id(), ask.bot_challenge.as_deref(), now).await;
        bot_challenge::count(route_name(path), verdict);
        match verdict {
            Verdict::Passed => {}
            Verdict::Unavailable => return Err(Early::Unavailable),
            Verdict::Failed(failed) => {
                // `bot-challenge.failed`, coalesced; a failed write still refuses the request.
                let extra = Extra {
                    client_id: Some(app.client_id.clone()),
                    route: Some(route_name(path).to_owned()),
                    ..Extra::default()
                };
                let _ = observe(
                    state,
                    attempt,
                    decided,
                    tenant,
                    CHALLENGE_FAILED,
                    failed.as_str(),
                    None,
                    None,
                    extra,
                    &values,
                )
                .await;
                return Err(Early::Error(challenge_failed()));
            }
        }
    }
    Ok(Checked { ask, app, values })
}

/// The answer of [`Early`].
pub fn early(request_id: &RequestId, path: &str, early: Early) -> Response {
    match early {
        Early::Error(error) => api_error(request_id, path, error),
        Early::Unavailable => bot_challenge::unavailable(request_id, path),
    }
}

// -------------------------------------------------------------------------------------------
// The headless request
// -------------------------------------------------------------------------------------------

/// `POST I/sign-in-links`: one attempt, detached, under p2/11's pre-authentication admission.
pub async fn sign_in_links(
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
    let tenant = ctx.id();
    let task = state.clone();
    let id = request_id.clone();
    let lost_id = request_id.clone();
    let forwarded = headers.clone();
    let mut response = detach(
        &state,
        started,
        &request_id,
        move || bot_challenge::unavailable(&lost_id, SIGN_IN_LINKS),
        move |attempt| request_attempt(task, attempt, ctx, forwarded, body, id),
    )
    .await;
    crate::web::portal_cors(&state, tenant, &headers, false, &mut response);
    response
}

async fn request_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
    request_id: RequestId,
) -> Response {
    let unavailable = || bot_challenge::unavailable(&request_id, SIGN_IN_LINKS);
    if !attempt.admit(&ctx, &headers).await {
        return unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return unavailable();
    };
    let checked = match check(&state, &attempt, &decided, &ctx, SIGN_IN_LINKS, &body, false).await {
        Ok(checked) => checked,
        Err(answer) => return early(&request_id, SIGN_IN_LINKS, answer),
    };
    // Steps 4 and 5: one answer for every address, at the floor.
    match sign_in(&state, &attempt, &ctx, &checked).await {
        Ok(Requested::Minted) => {
            if Instant::now() > attempt.floor() {
                crate::metrics::magic_link_floor_overrun();
            }
            attempt.pad().await;
            accepted()
        }
        Ok(Requested::Refused(user, reason, auth_method)) => {
            let outcome = Outcome::SignIn {
                login: checked.ask.email.clone(),
                user,
                client_id: Some(checked.app.client_id.clone()),
                auth_method,
                federation: None,
            };
            if settle(&attempt, decided, outcome, Failure::Other(reason), &checked.values).await {
                accepted()
            } else {
                unavailable()
            }
        }
        Err(Unavailable) => {
            attempt.pad().await;
            unavailable()
        }
    }
}

/// A dependency failed.
#[derive(Clone, Copy, Debug)]
pub struct Unavailable;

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

/// What a sign-in request decided (step 5).
pub enum Requested {
    /// A link-code was minted and its mail committed.
    Minted,
    /// No link-code: the reason `sign-in.failed` records, the user when found, and the method.
    Refused(Option<Uuid>, Reason, Option<String>),
}

/// Step 5 of `POST I/sign-in-links` (and signup step 6's sign-in branch): the user by email, then
/// p5/10's checks, the MFA rule and the window under the user's lock, then the mint.
pub async fn sign_in(
    state: &Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    checked: &Checked,
) -> Result<Requested, Unavailable> {
    let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
    timeout_at(deadline, sign_in_run(state, attempt, ctx, checked, deadline))
        .await
        .map_err(|_| Unavailable)?
}

async fn sign_in_run(
    state: &Identity,
    _attempt: &Attempt,
    ctx: &TenantCtx,
    checked: &Checked,
    deadline: Instant,
) -> Result<Requested, Unavailable> {
    let tenant = ctx.tenant_id().ok_or(Unavailable)?;
    let scope = crate::store::scope(tenant);
    let email = checked.ask.email.as_str();
    let found = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless"))
            .await?;
        let found = core_identity_data::signin::by_email(&mut tx, email).await?;
        tx.commit().await?;
        found
    };
    let Some((found, status)) = found else {
        return Ok(Requested::Refused(None, Reason::UnknownLogin, None));
    };
    let user = found.user_id;
    if status != "ACTIVE" {
        return Ok(Requested::Refused(Some(user), Reason::InactiveUser, None));
    }
    let data = crate::pages::read::sign_in_data(state, ctx, &[])
        .await
        .map_err(|_| Unavailable)?;
    // Kn-dev spec p9/02 R33: the method allows one of the user's live assignments.
    let live = crate::assignments::live_of(state, tenant.as_uuid(), user, Some(email))
        .await
        .map_err(|_| Unavailable)?;
    let profiles = || live.iter().map(|a| a.profile_name.as_str());
    let Some(method) = data.magic_link_allowing(&found.user_type, profiles()).cloned() else {
        return Ok(Requested::Refused(Some(user), Reason::MethodNotOffered, None));
    };
    let refused = |reason| Ok(Requested::Refused(Some(user), reason, Some(method.name.clone())));
    loop {
        let observation = match state.core.security_subject(tenant.as_uuid(), user, deadline).await {
            Ok(observation) => observation,
            Err(security::Error::NotFound) => return refused(Reason::InactiveUser),
            Err(_) => return Err(Unavailable),
        };
        // A grant holder never gets a link-code (C12).
        if observation.platform_admin() {
            return refused(Reason::MethodNotOffered);
        }
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless"))
            .await?;
        let lock = fence::lock(&mut tx, user, deadline).await?;
        let current = match fence::target(&mut tx, &lock, &observation, deadline).await {
            Ok(Some(current)) => current,
            Ok(None) => {
                tx.rollback().await?;
                return refused(Reason::InactiveUser);
            }
            Err(fence::Error::Replan) => {
                tx.rollback().await?;
                continue;
            }
            Err(fence::Error::Unavailable) => return Err(Unavailable),
        };
        if !current.admits(Purpose::MagicLink) || current.recipient() != Some(email) {
            tx.rollback().await?;
            return refused(Reason::InactiveUser);
        }
        if current.protected {
            tx.rollback().await?;
            return refused(Reason::MethodNotOffered);
        }
        // The offer again, on the locked row: the type may have changed.
        let fresh = core_identity_data::signin::by_id(&mut tx, user).await?;
        let Some((row, method)) = fresh
            .as_ref()
            .and_then(|(row, _)| Some((row, data.magic_link_allowing(&row.user_type, profiles())?)))
        else {
            tx.rollback().await?;
            return refused(Reason::MethodNotOffered);
        };
        // Headless sign-in has no MFA step: a user whose rule asks for a factor gets nothing. The
        // rule is judged on the assignment the link code will bind (R15's non-interactive pick).
        let profile =
            crate::assignments::mfa_profile(method, &row.user_type, &live, None, false, row.profile_name.as_deref());
        if let crate::mfa::Decision::Step(_) = crate::mfa::decide(&mut tx, &lock, method, profile, None).await? {
            tx.rollback().await?;
            return refused(Reason::MfaRequired);
        }
        // p5/10's window, hosted and headless together, under the lock.
        let created =
            crate::magic_link::store::created_within(&mut tx, &lock, checked.values.magic_link_window()).await?;
        if created >= checked.values.magic_link_max_per_window() {
            tx.rollback().await?;
            return refused(Reason::Throttled);
        }
        let expires_at = current.now + checked.values.sign_in_links_ttl();
        mint(
            state,
            ctx,
            tx,
            lock,
            &current,
            &checked.ask,
            Purpose::MagicLink,
            expires_at,
        )
        .await?;
        return Ok(Requested::Minted);
    }
}

/// Mints a link-code of `purpose` with the headless request `ask`, its sealed mail intent and its
/// wake in the transaction that holds `lock`, then commits with `claim-link.created`. It
/// supersedes the user's open credential-class link (p5/03 C6).
#[allow(clippy::too_many_arguments, reason = "one mint's inputs")]
pub async fn mint(
    state: &Identity,
    ctx: &TenantCtx,
    mut tx: kn_db::TenantTx<'_>,
    lock: UserLock,
    current: &fence::Current,
    ask: &Ask,
    purpose: Purpose,
    expires_at: jiff::Timestamp,
) -> Result<(), Unavailable> {
    use crate::delivery::store as delivery;
    let user = lock.user();
    let tenant = ctx.id();
    let recipient = current.recipient().ok_or(Unavailable)?.to_owned();
    let epoch = delivery::credential_epoch(&mut tx, &lock).await?;
    let code = crate::claim::new_link_code();
    let link = Uuid::now_v7();
    let intent = Uuid::now_v7();
    let identity = IntentIdentity::new(tenant, intent, user, Some(link), purpose).map_err(|_| Unavailable)?;
    // Kn-dev spec p9/08 R17: the mail carries the recipient's node; its link opens the app, not
    // an identity page, so it carries no `kn_org_node`.
    let node = crate::delivery::node::of_recipient(&mut tx, &lock).await?;
    let action = mailed_link(&ask.redirect_uri, &code.token, ask.state.as_deref(), &ctx.issuer);
    let expires = expires_at.to_string();
    let mut variables = BTreeMap::from([("actionUrl", action.expose().as_str()), ("expiresAt", expires.as_str())]);
    // A sign-in link carries the user's stored name; a signup mail carries no name at all (the
    // names are the requester's text, finding 7).
    if purpose == Purpose::MagicLink
        && let Some(name) = current.row.first_name.as_deref().filter(|name| !name.trim().is_empty())
    {
        variables.insert("firstName", name);
    }
    let limit = state.settings.platform().delivery().max_request_bytes;
    let request = FrozenRequest::freeze(identity, &recipient, variables, node, limit).map_err(|_| Unavailable)?;
    let envelope = state.delivery_key.seal(identity, &request).map_err(|_| Unavailable)?;
    let revoked = delivery::insert_link(
        &mut tx,
        &lock,
        delivery::NewLink {
            id: link,
            row: sql::NewLink {
                user_id: user,
                token_hash: &code.hash,
                login: &recipient,
                expires_at,
                created_by_tenant_id: None,
                created_by_user_id: None,
                minted_by_platform_admin: false,
            },
            purpose,
            generation: &current.generation,
            credential_epoch: epoch,
            resume: None,
            headless: Some(delivery::Headless {
                client_id: &ask.client_id,
                redirect_uri: &ask.redirect_uri,
                scope: &ask.scope,
                state: ask.state.as_deref(),
                nonce: ask.nonce.as_deref(),
                code_challenge: &ask.code_challenge,
            }),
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
    let wake =
        crate::delivery::queue::wake(&state.outbox, &mut tx, &lock, intent, &kn_nats::EventContext::default()).await?;
    let mut staged = Staged::new();
    links::stage_minted_for(
        &state.audit,
        &mut tx,
        &mut staged,
        &Acting::system(),
        user,
        link,
        expires_at,
        purpose,
        Some(&ask.client_id),
    )
    .await
    .map_err(|_| Unavailable)?;
    crate::store::revoke::Revocations::new()
        .commit_audited(&state.outbox, tx, vec![wake], staged, &state.audit)
        .await
        .map_err(|_| Unavailable)?;
    for old in revoked {
        crate::claim::audit("claim_link.revoked", old, tenant, user, None, Some("superseded"));
    }
    crate::claim::audit("claim_link.minted", link, tenant, user, None, None);
    Ok(())
}

/// Writes one coalesced refusal (`portal-signup.refused`, `bot-challenge.failed`) in its own
/// `TenantTx`; the reason goes only to the audit entry.
#[allow(clippy::too_many_arguments, reason = "one observation's fields")]
pub async fn observe(
    state: &Identity,
    attempt: &Attempt,
    decided: &Decided,
    tenant: TenantId,
    event_type: &'static str,
    reason: &'static str,
    login: Option<String>,
    user: Option<Uuid>,
    extra: Extra,
    values: &Values,
) -> Result<(), Unavailable> {
    let scope = crate::store::scope(tenant);
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless"))
        .await?;
    let observation = Observation {
        event_type,
        reason,
        login,
        user,
        target: None,
        ip: attempt.client_ip(),
        extra,
    };
    let mut staged = Staged::new();
    coalesce::observe(attempt, decided, &mut tx, &mut staged, &observation, values)
        .await
        .map_err(|_| Unavailable)?;
    staged.commit(&state.audit, tx).await.map_err(|_| Unavailable)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn body(attributes: serde_json::Value) -> String {
        serde_json::json!({"data": {"type": "sign-in-links", "attributes": attributes}}).to_string()
    }

    fn good() -> serde_json::Value {
        serde_json::json!({
            "email": " Pat@Example.com ", "clientId": "kca_0123456789abcdefghjkmnpqrs",
            "redirectUri": "https://portal.example.com/cb", "scope": "openid email",
            "state": "s1", "nonce": "n1",
            "codeChallenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
        })
    }

    #[test]
    fn step_one_checks_each_attribute_at_its_pointer() {
        let ask = parse(&body(good()), "sign-in-links", false, 4096).unwrap();
        assert_eq!(ask.email, "pat@example.com");
        assert_eq!(ask.scope, ["openid", "email"]);
        for (key, value, pointer) in [
            ("email", serde_json::json!("nobody"), "/data/attributes/email"),
            (
                "codeChallenge",
                serde_json::json!("short"),
                "/data/attributes/codeChallenge",
            ),
            (
                "codeChallengeMethod",
                serde_json::json!("plain"),
                "/data/attributes/codeChallengeMethod",
            ),
            ("state", serde_json::json!("tab\there"), "/data/attributes/state"),
            ("scope", serde_json::json!(""), "/data/attributes/scope"),
        ] {
            let mut attributes = good();
            attributes[key] = value;
            let error = parse(&body(attributes), "sign-in-links", false, 4096).unwrap_err();
            assert_eq!(error.code(), "INVALID_PAYLOAD", "{key}");
            assert_eq!(error.source(), Some(&Source::Pointer(pointer.into())), "{key}");
        }
        let wrong_type = serde_json::json!({"data": {"type": "portal-signups", "attributes": good()}}).to_string();
        assert_eq!(
            parse(&wrong_type, "sign-in-links", false, 4096).unwrap_err().code(),
            "TYPE_CONFLICT"
        );
    }

    #[test]
    fn signup_names_are_trimmed_and_bounded() {
        let mut attributes = good();
        attributes["firstName"] = " Ada ".into();
        attributes["lastName"] = "".into();
        let ask = parse(
            &serde_json::json!({"data": {"type": "portal-signups", "attributes": attributes}}).to_string(),
            "portal-signups",
            true,
            4096,
        )
        .unwrap();
        assert_eq!(ask.first_name.as_deref(), Some("Ada"));
        assert_eq!(ask.last_name, None);
        let mut attributes = good();
        attributes["firstName"] = "a\u{7}b".into();
        assert!(
            parse(
                &serde_json::json!({"data": {"type": "portal-signups", "attributes": attributes}}).to_string(),
                "portal-signups",
                true,
                4096,
            )
            .is_err()
        );
    }

    #[test]
    fn the_mailed_link_carries_code_state_and_iss_in_the_fragment() {
        let code = Secret::new("ksl_abc".to_owned());
        let link = mailed_link("https://p.example/cb", &code, Some("s 1"), "https://auth.example/acme");
        assert_eq!(
            link.expose(),
            "https://p.example/cb#code=ksl_abc&state=s+1&iss=https%3A%2F%2Fauth.example%2Facme"
        );
        let bare = mailed_link("https://p.example/cb", &code, None, "https://a/x");
        assert_eq!(
            bare.expose(),
            "https://p.example/cb#code=ksl_abc&iss=https%3A%2F%2Fa%2Fx"
        );
    }
}
