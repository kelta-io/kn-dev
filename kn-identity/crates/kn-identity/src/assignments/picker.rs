//! The pick (kn-dev spec p9/02 R11 to R14, R33) and the picker (R12).
//!
//! - [`pick`]: run by [`crate::consent::step`] before consent, for every interactive path. It
//!   reads the user's live assignments (core's lookup, `user-lookup.v1` `assignments`) and the
//!   session's sign-in method, then binds (a) the picker's choice, (b) the last used, or (c) the
//!   one the method allows; else the picker. No live assignment the method allows is R13's
//!   `access_denied` "No active assignment"; `prompt=none` that needs the picker is R14's
//!   `account_selection_required`. A pick whose profile needs a second factor the session lacks
//!   (R33) signs in again for that assignment: a new pending request with `orgAssignment`, whose
//!   MFA step is judged on its profile.
//! - **The request** ([`AssignmentRequest`]): `a.<sha256(id)>` in `KN_IDENTITY_PENDING`, bound
//!   to the session cookie as a consent request is (spec p5/09 C5), single use.
//! - **The page** (`GET I/assignment-picker?request=<id>`) and **the post**
//!   (`POST I/assignment-picker`, form `assignment_request`, `org_assignment`): the post
//!   re-reads the live assignments; an id that is not one the method allows, another browser's
//!   request or an expired one answers the page's `400` and spends nothing; a used one answers
//!   `400`. Then the step again with the choice.
//! - **Another way** (`GET I/assignment-picker/other?request=<id>&assignment=<id>`, kn-dev spec
//!   p9/09 R28): a disabled row's link. Bound to the browser as the page is; the sign-in page
//!   for the same authorization with the browser's session set aside (as `prompt=login`), the
//!   assignment's node as the discovery node when it is a live assignment of the request's user
//!   (else the root). It purges nothing and changes no grant.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Chosen, allowed, default_pick, needs_step_up};
use crate::clients::Client;
use crate::consent::{BoundTo, Refused, StepError, StepInput, browser_session, from_the_page, refused};
use crate::core_client::sign_in::SignInMethod;
use crate::core_client::{CoreError, LiveAssignment, LoginMatch};
use crate::oidc::authorize::redirect_with;
use crate::oidc::claims::Subject;
use crate::oidc::{Grant, PENDING_OVERHEAD_BYTES, Pending, pending_key};

use crate::pages::{PickerForm, PickerRow};
use crate::session::{self, Session};
use crate::store::kv::{Bucket, Expires, KvError};
use crate::util::{random_token, sha256_hex};
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, single};

/// The page's path under the issuer.
pub const PAGE: &str = "/assignment-picker";
/// Kn-dev spec p9/09 R28: a disabled row's "Sign in another way to use this" link.
pub const OTHER: &str = "/assignment-picker/other";
/// R13's `error_description`.
pub const NO_ACTIVE_ASSIGNMENT: &str = "No active assignment";

/// Room for a picker request's fixed fields beyond the grant.
const REQUEST_OVERHEAD_BYTES: usize = 2048;

/// The KV key of a picker request id.
pub fn request_key(id: &str) -> String {
    format!("a.{}", sha256_hex(id.as_bytes()))
}

/// A picker request in `KN_IDENTITY_PENDING` (`a.<sha256(id)>`, R12): what the step needs to run
/// again with the choice. It holds no token and no code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentRequest {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The signed-in user.
    pub user_id: Uuid,
    /// The KV key of the session the request came from.
    pub session_key: String,
    /// That session's public id.
    pub public_sid: Uuid,
    /// The request's `max_age`.
    pub max_age: Option<u64>,
    /// The SHA-256 of the session cookie value `{user}.{id}`.
    pub binding: String,
    /// The checked grant.
    pub grant: Grant,
    /// `prompt=consent` was asked.
    pub prompt_consent: bool,
    /// The original authorization request.
    pub authorize_url: String,
    /// The end.
    pub expires_at: Timestamp,
}

impl Expires for AssignmentRequest {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// What the pick decided.
#[derive(Debug)]
pub enum Picked {
    /// The subject bound to the chosen assignment, with its profile.
    Bound(Box<(Subject, Chosen)>),
    /// A location to answer instead: the picker, a step-up sign-in, or the client's redirect URI
    /// with an error.
    Answer(String),
}

/// The sign-in method that signed a session or a grant in (R33): its `auth-methods` row, or the
/// password method for a password session. Kn-dev spec p9/09 R34: found by the id and node it
/// recorded, never again by name, so a method re-created under the same name (tenant-wide or at
/// another node) is not it; a session or grant older than the slice recorded no id and finds only
/// a tenant-wide method by its name. `None` when it is gone or no longer enabled: it allows
/// nothing.
pub(crate) async fn method_of(
    state: &Identity,
    ctx: &TenantCtx,
    recorded: crate::session::MethodRecord<'_>,
) -> Result<Option<SignInMethod>, StepError> {
    let data = crate::pages::read::sign_in_data(state, ctx, &[])
        .await
        .map_err(|_| StepError::Unavailable)?;
    Ok(recorded_in(&data, ctx.id(), recorded).cloned())
}

/// [`method_of`] in sign-in data already read.
pub(crate) fn recorded_in<'d>(
    data: &'d crate::core_client::sign_in::SignInData,
    tenant: Uuid,
    recorded: crate::session::MethodRecord<'_>,
) -> Option<&'d SignInMethod> {
    match (recorded.id, recorded.name) {
        (Some(id), _) => data.method_by_id(id),
        (None, Some(name)) => data.methods.iter().find(|m| m.name == name),
        (None, None) => data.password_method(),
    }
    .filter(|m| recorded.matches(tenant, m))
}

/// Core's lookup of `user` by `email`, with its live assignments. `None` when it names no active
/// user, or another one.
pub(crate) async fn live_of(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    email: Option<&str>,
) -> Result<Option<LoginMatch>, StepError> {
    let Some(email) = email else {
        return Ok(None);
    };
    match state.core.lookup(ctx.id(), email).await {
        Ok(found) if found.user_id == user => Ok(Some(found)),
        Ok(_) | Err(CoreError::NotFound) => Ok(None),
        Err(CoreError::Unavailable(_)) => Err(StepError::Unavailable),
    }
}

/// The nodes at or below the authorization's host node (kn-dev spec p9/10 R31), read from core;
/// `None` when the grant has no host node or its host node is the root (every node is below it).
pub(crate) async fn host_nodes(
    state: &Identity,
    ctx: &TenantCtx,
    grant: &Grant,
) -> Result<Option<std::collections::HashSet<Uuid>>, CoreError> {
    let Some(host) = grant.host_node.filter(|host| *host != ctx.id()) else {
        return Ok(None);
    };
    let nodes = state.core.org_node_subtree(ctx.id(), host).await?;
    let mut under: std::collections::HashSet<Uuid> = nodes.into_iter().map(|n| n.id).collect();
    under.insert(host);
    Ok(Some(under))
}

/// The client's redirect URI with `error` (R13, R14); a URL client's is the error page (kn-dev
/// spec p8/07 C11).
fn error_location(
    ctx: &TenantCtx,
    client: &Client,
    grant: &Grant,
    error: &str,
    description: &str,
) -> Result<Picked, StepError> {
    if client.url.is_some() {
        return Err(StepError::UnknownClient);
    }
    let mut params = vec![("error", error), ("error_description", description)];
    if let Some(s) = grant.state.as_deref() {
        params.push(("state", s));
    }
    params.push(("iss", ctx.issuer.as_str()));
    Ok(Picked::Answer(redirect_with(&grant.redirect_uri, &params)))
}

/// R11: the assignment of the code `step` is about to issue.
///
/// # Errors
///
/// [`StepError`].
pub async fn pick(
    state: &Identity,
    ctx: &TenantCtx,
    client: &Client,
    grant: &Grant,
    subject: Subject,
    input: &StepInput<'_>,
) -> Result<Picked, StepError> {
    let at = state.clock.now();
    let found = live_of(state, ctx, subject.user_id, subject.email.as_deref()).await?;
    // R13 (kn-dev spec p9/09 R18): no live assignment at all.
    let Some(found) = found.filter(|found| !found.assignments.is_empty()) else {
        return error_location(ctx, client, grant, "access_denied", NO_ACTIVE_ASSIGNMENT);
    };
    // Kn-dev spec p9/09 R34: the session's method by the id and node it recorded. One that no
    // longer names a method allows nothing: the session is set aside and the sign-in page shows
    // (`prompt=none`: `login_required`).
    let Some(method) = method_of(state, ctx, input.session.method_record()).await? else {
        if input.prompt_none {
            return error_location(ctx, client, grant, "login_required", "Sign in again.");
        }
        return sign_in_again(state, ctx, grant, input, subject.email.clone(), None, None)
            .await
            .map(Picked::Answer);
    };
    let allows = |a: &LiveAssignment| allowed(&method, &found.user_type, a);
    // Kn-dev spec p9/09 R18, R28: live assignments, none the session's method allows: the picker
    // shows each disabled with its "Sign in another way" link (`prompt=none`: `login_required`).
    if !found.assignments.iter().any(allows) {
        if input.prompt_none {
            return error_location(ctx, client, grant, "login_required", "Sign in another way.");
        }
        return picker_request(state, ctx, grant, input).await.map(Picked::Answer);
    }
    // Kn-dev spec p9/10 R31: on a custom host, R11 (b) and (c) consider only the live assignments
    // at or below its node; none there is the picker. The picker's own choice may be any row.
    let under = match input.pick {
        Some(_) => None,
        None => host_nodes(state, ctx, grant)
            .await
            .map_err(|_| StepError::Unavailable)?,
    };
    let preferred = |a: &LiveAssignment| allows(a) && under.as_ref().is_none_or(|u| u.contains(&a.org_node_id));
    let chosen = match input.pick {
        Some(id) => found.assignments.iter().find(|a| a.id == id && allows(a)),
        None if input.select_account => None,
        None => default_pick(&found.assignments, preferred, true),
    };
    let Some(chosen) = chosen else {
        // R14.
        if input.prompt_none {
            return error_location(
                ctx,
                client,
                grant,
                "account_selection_required",
                "Choose where to work.",
            );
        }
        return picker_request(state, ctx, grant, input).await.map(Picked::Answer);
    };
    // R33: a profile whose MFA rule the session has not met signs in again for it; kn-dev spec
    // p9/09 R27, R28: and a node that requires a factor.
    if needs_step_up(
        &method,
        crate::mfa::rule::Target::assignment(chosen),
        &input.session.amr,
    ) {
        if input.prompt_none {
            return error_location(
                ctx,
                client,
                grant,
                "interaction_required",
                "A second factor is required.",
            );
        }
        return step_up(state, ctx, grant, &subject, input, chosen)
            .await
            .map(Picked::Answer);
    }
    let chosen = Chosen::of(chosen, at);
    let subject = subject.bound(chosen.pick, Some(chosen.profile_id), Some(chosen.profile_name.clone()));
    Ok(Picked::Bound(Box::new((subject, chosen))))
}

/// The picker: a request bound to this browser, and the page's location.
async fn picker_request(
    state: &Identity,
    ctx: &TenantCtx,
    grant: &Grant,
    input: &StepInput<'_>,
) -> Result<String, StepError> {
    let values = state.settings.platform();
    let ttl = values.pending_ttl();
    let id = random_token();
    let user = match session::parse(input.cookie_value) {
        Some(session::CookieValue::Session { user, .. }) => user,
        _ => return Err(StepError::Unavailable),
    };
    let request = AssignmentRequest {
        tenant_id: ctx.id(),
        user_id: user,
        session_key: input.session_key.to_owned(),
        public_sid: input.session.public_sid,
        max_age: input.max_age,
        binding: session::binding(input.cookie_value),
        grant: grant.clone(),
        prompt_consent: input.prompt_consent,
        authorize_url: input.authorize_url.to_owned(),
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

/// R33: the sign-in form again, for `assignment`: a pending request bound to this browser whose
/// MFA step is judged on that assignment's profile, and whose step binds it.
async fn step_up(
    state: &Identity,
    ctx: &TenantCtx,
    grant: &Grant,
    subject: &Subject,
    input: &StepInput<'_>,
    assignment: &LiveAssignment,
) -> Result<String, StepError> {
    sign_in_again(state, ctx, grant, input, subject.email.clone(), Some(assignment), None).await
}

/// The sign-in form again with the browser's session set aside, as `prompt=login` does: a new
/// pending request bound to this browser, for `assignment` when one is named (R33: its MFA step
/// is judged on its profile and its step binds it), discovering at `discovery` (kn-dev spec p9/09
/// R20, R28). It purges nothing; a new sign-in replaces the session.
async fn sign_in_again(
    state: &Identity,
    ctx: &TenantCtx,
    grant: &Grant,
    input: &StepInput<'_>,
    login_hint: Option<String>,
    assignment: Option<&LiveAssignment>,
    discovery: Option<Uuid>,
) -> Result<String, StepError> {
    let values = state.settings.platform();
    let ttl = values.pending_ttl();
    let id = random_token();
    let pending = Pending {
        tenant_id: ctx.id(),
        grant: grant.clone(),
        login_hint,
        binding: session::binding(input.cookie_value),
        authorize_url: input.authorize_url.to_owned(),
        expires_at: state.clock.now() + ttl,
        prompt_login: true,
        select_account: false,
        org_assignment: assignment.map(|a| a.id),
        // Kn-dev spec p9/08 R15 (a): the picked node brands the sign-in for it.
        org_node: assignment.map(|a| a.org_node_id),
        max_age: input.max_age,
        prompt_consent: input.prompt_consent,
        password_reset: false,
        discovery_node: discovery,
    };
    let max_bytes = values.max_request_bytes() + PENDING_OVERHEAD_BYTES;
    match state
        .kv
        .create(Bucket::Pending, &pending_key(&id), &pending, ttl, max_bytes)
        .await
    {
        Ok(_) => Ok(format!("{}?auth_request={id}", ctx.url("/login"))),
        Err(_) => Err(StepError::Unavailable),
    }
}

/// A request that passed every browser check, and its session.
struct Checked {
    read: crate::store::kv::Read<AssignmentRequest>,
    session: Session,
}

async fn check(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, id: &str) -> Result<Checked, Refused> {
    let read = match state
        .kv
        .read::<AssignmentRequest>(Bucket::Pending, &request_key(id), state.clock.now())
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
    Ok(Checked { read, session })
}

/// The user's live assignments and the session's method, read again.
async fn current(state: &Identity, ctx: &TenantCtx, checked: &Checked) -> Result<(LoginMatch, SignInMethod), Refused> {
    let user = checked.read.value.user_id;
    let principal = match state.core.principal(ctx.id(), user).await {
        Ok(p) if p.status == "ACTIVE" => p,
        Ok(_) | Err(CoreError::NotFound) => return Err(Refused::Page),
        Err(CoreError::Unavailable(_)) => return Err(Refused::Unavailable),
    };
    let unavailable = |_| Refused::Unavailable;
    let found = live_of(state, ctx, user, principal.email.as_deref())
        .await
        .map_err(unavailable)?
        .ok_or(Refused::Page)?;
    let method = method_of(state, ctx, checked.session.method_record())
        .await
        .map_err(unavailable)?
        .ok_or(Refused::Page)?;
    Ok((found, method))
}

/// `GET I/assignment-picker?request=<id>` (R12).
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
    let (found, method) = match current(&state, &ctx, &checked).await {
        Ok(current) => current,
        Err(why) => return refused(&state, &ctx, &headers, why).await,
    };
    // Kn-dev spec p9/10 R31: on a custom host, the rows at or below its node first, then R12's
    // order (a stable sort keeps it within each part).
    let under = match host_nodes(&state, &ctx, &checked.read.value.grant).await {
        Ok(under) => under,
        Err(_) => return refused(&state, &ctx, &headers, Refused::Unavailable).await,
    };
    let mut ordered: Vec<&LiveAssignment> = found.assignments.iter().collect();
    if let Some(under) = &under {
        ordered.sort_by_key(|a| !under.contains(&a.org_node_id));
    }
    let rows: Vec<PickerRow> = ordered
        .into_iter()
        .map(|a| PickerRow {
            id: a.id.to_string(),
            node: a.org_node_name.clone(),
            node_type: a.org_node_type_display_name.clone(),
            profile: a.profile_name.clone(),
            allowed: allowed(&method, &found.user_type, a),
            other: redirect_with(&ctx.path(OTHER), &[("request", id), ("assignment", &a.id.to_string())]),
        })
        .collect();
    let action = ctx.path(PAGE);
    // Kn-dev spec p9/08 R15 (b), p9/10 R30: the request's `kn_org_node` (judged against the host
    // node), else the host node. It brands the page only: it preselects no row (R16).
    let branding =
        crate::pages::Branding::request(&checked.read.value.authorize_url, None).of_grant(&checked.read.value.grant);
    let node = crate::pages::branding_node(ctx.id(), branding);
    let pages = crate::pages::read::tenant_pages_at(&state, &ctx, &headers, node).await;
    pages.assignment_picker(&PickerForm {
        action: &action,
        request: id,
        email: &found.email,
        rows: &rows,
        redirect_target: &crate::consent::form_target(&checked.read.value.grant.redirect_uri),
    })
}

/// `POST I/assignment-picker` (form body `assignment_request`, `org_assignment`; R12).
pub async fn choose(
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
    if !from_the_page(&headers, &ctx.issuer) {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    }
    let form = pairs(&body);
    let (Ok(Some(id)), Ok(Some(choice))) = (single(&form, "assignment_request"), single(&form, "org_assignment"))
    else {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    };
    let Ok(choice) = Uuid::parse_str(choice) else {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    };
    let checked = match check(&state, &ctx, &headers, id).await {
        Ok(checked) => checked,
        Err(why) => return refused(&state, &ctx, &headers, why).await,
    };
    // The live assignments again: a choice that is not one the method allows spends nothing.
    let (found, method) = match current(&state, &ctx, &checked).await {
        Ok(current) => current,
        Err(why) => return refused(&state, &ctx, &headers, why).await,
    };
    if !found
        .assignments
        .iter()
        .any(|a| a.id == choice && allowed(&method, &found.user_type, a))
    {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    }
    // Taken at the revision read: two posts give one outcome.
    match state
        .kv
        .take(Bucket::Pending, &request_key(id), checked.read.revision)
        .await
    {
        Ok(()) => {}
        Err(KvError::Conflict) => return refused(&state, &ctx, &headers, Refused::Page).await,
        Err(_) => return refused(&state, &ctx, &headers, Refused::Unavailable).await,
    }
    let request = &checked.read.value;
    let spec = crate::oidc::signin::cookie_spec(&state, &ctx, &state.settings.platform());
    let cookie_value = session::read_cookie(&headers, &spec.name).unwrap_or_default();
    let input = StepInput {
        grant: &request.grant,
        prompt_none: false,
        prompt_consent: request.prompt_consent,
        max_age: request.max_age,
        session: &checked.session,
        session_key: &request.session_key,
        cookie_value: &cookie_value,
        select_account: false,
        pick: Some(choice),
        authorize_url: &request.authorize_url,
    };
    let subject = crate::oidc::signin::subject_of_match(&found);
    match crate::consent::step(&state, &ctx, subject, input).await {
        Ok(location) => redirect(StatusCode::SEE_OTHER, &location),
        Err(StepError::UnknownClient) => refused(&state, &ctx, &headers, Refused::Page).await,
        Err(StepError::Unavailable) => refused(&state, &ctx, &headers, Refused::Unavailable).await,
    }
}

/// `GET I/assignment-picker/other?request=<id>&assignment=<id>` (kn-dev spec p9/09 R28).
pub async fn other(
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
    let Ok(assignment) = single(&query, "assignment") else {
        return refused(&state, &ctx, &headers, Refused::Page).await;
    };
    let assignment = assignment.and_then(|a| Uuid::parse_str(a).ok());
    let checked = match check(&state, &ctx, &headers, id).await {
        Ok(checked) => checked,
        Err(why) => return refused(&state, &ctx, &headers, why).await,
    };
    let request = &checked.read.value;
    let principal = match state.core.principal(ctx.id(), request.user_id).await {
        Ok(p) if p.status == "ACTIVE" => p,
        Ok(_) | Err(CoreError::NotFound) => return refused(&state, &ctx, &headers, Refused::Page).await,
        Err(CoreError::Unavailable(_)) => return refused(&state, &ctx, &headers, Refused::Unavailable).await,
    };
    let found = match live_of(&state, &ctx, request.user_id, principal.email.as_deref()).await {
        Ok(found) => found,
        Err(_) => return refused(&state, &ctx, &headers, Refused::Unavailable).await,
    };
    // Only a live assignment of the request's user names the node; anything else is the root.
    let live = found
        .as_ref()
        .and_then(|found| found.assignments.iter().find(|a| Some(a.id) == assignment));
    let spec = crate::oidc::signin::cookie_spec(&state, &ctx, &state.settings.platform());
    let cookie_value = session::read_cookie(&headers, &spec.name).unwrap_or_default();
    let input = StepInput {
        grant: &request.grant,
        prompt_none: false,
        prompt_consent: request.prompt_consent,
        max_age: request.max_age,
        session: &checked.session,
        session_key: &request.session_key,
        cookie_value: &cookie_value,
        select_account: false,
        pick: None,
        authorize_url: &request.authorize_url,
    };
    let login_hint = found.as_ref().map(|found| found.email.clone());
    match sign_in_again(
        &state,
        &ctx,
        &request.grant,
        &input,
        login_hint,
        live,
        live.map(|a| a.org_node_id),
    )
    .await
    {
        Ok(location) => redirect(StatusCode::SEE_OTHER, &location),
        Err(_) => refused(&state, &ctx, &headers, Refused::Unavailable).await,
    }
}
