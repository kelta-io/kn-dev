//! Device sessions (kn-dev spec p8/03 R20–R23): where a user is signed in, and the sign-out of
//! one session or of all of them. JSON:API like `I/app-consents`.
//!
//! - `GET I/device-sessions`, `GET`/`DELETE I/device-sessions/{id}`: the live grants with a
//!   refresh family of first-party clients (the web shell, the CLI, the native app, the watch).
//!   The caller is a user's code-flow token on a `credential-issuance` route, so the edge signs
//!   the token's `jti` and `current` marks the caller's own grant. `filter[user]` (and another
//!   user's session) needs core's `DEVICE_SESSIONS` admission, else `404`, never `403`.
//! - Every other-user branch (another `filter[user]`, a session that is not the caller's or none,
//!   another user's sign-out) first needs a credential bound at the tenant's root, else `403`
//!   `ORG_NODE_NOT_ENFORCED` (kn-dev spec p9/07 C9, until slice p9/07).
//! - The delete: in one `TenantTx` under the owner's lock, the revoke procedure on the grant
//!   (`user-revoke`, or `admin-revoke` for another user's), and for a web grant its browser session
//!   purged, so the shell cannot mint a new grant from it. `device-session.revoked` is staged.
//! - `POST I/user-sign-outs`: every grant of the user (the caller's own kept unless
//!   `includeCurrent`), every browser session purged, `user.signed-out-everywhere` staged.

#![allow(clippy::result_large_err)]

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorObject, QueryParams, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::Credential;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit::{Staged, events};
use crate::connected_apps::routes::{DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE, cursor_links};
use crate::core_client::security::{Action, AdmissionRequest, Resource as Target};
use crate::delivery::commands::{Failure, code_flow_caller};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, device::DeviceSession};
use crate::web::{AppState, Identity, TenantCtx, api_created, api_error, cors, resolve};

/// The resource type of a session.
pub const TYPE: &str = "device-sessions";

/// The resource type of a sign-out everywhere.
pub const SIGN_OUT_TYPE: &str = "user-sign-outs";

/// The only sort.
const SORT: &str = "-lastUsedAt";

fn error(status: StatusCode, code: &str, detail: &str) -> ErrorObject {
    ErrorObject::new(status, code, detail)
}

fn unavailable() -> ErrorObject {
    Failure::Unavailable.object()
}

fn storage<E>(_: E) -> ErrorObject {
    unavailable()
}

fn not_found() -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found")
}

fn internal() -> ErrorObject {
    error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error")
}

fn parameter_error(detail: &str, parameter: &str) -> ErrorObject {
    error(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// The caller: a user's code-flow token, and its grant when the edge signed the `jti`.
struct Caller {
    user: Uuid,
    jti: Option<Uuid>,
}

fn caller(ctx: &TenantCtx) -> Result<Caller, ErrorObject> {
    code_flow_caller(&ctx.assertion).map_err(Failure::object)?;
    let user = ctx.assertion.subject.ok_or_else(|| Failure::Unauthorized.object())?;
    let jti = match ctx.assertion.credential.as_ref() {
        Some(Credential::AccessToken { jti, .. }) => Uuid::parse_str(jti).ok(),
        _ => None,
    };
    Ok(Caller { user, jti })
}

/// The caller's own grant, if its token is one of a grant of `user`.
async fn current_grant(tx: &mut kn_db::TenantTx<'_>, caller: &Caller) -> Result<Option<Uuid>, ErrorObject> {
    let Some(jti) = caller.jti else {
        return Ok(None);
    };
    Ok(sql::live_grant_of_access(tx, jti, caller.user)
        .await
        .map_err(storage)?
        .map(|g| g.id))
}

/// Core's `DEVICE_SESSIONS` admission on `target` for a caller who is not `target`. Every
/// refusal but an outage is `404`: another user's sessions are not disclosed (R21).
async fn admit(state: &Identity, ctx: &TenantCtx, target: Uuid) -> Result<(), ErrorObject> {
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    let resource = Target::User { user_id: target };
    let request =
        AdmissionRequest::for_context(ctx, Action::DeviceSessions, ctx.id(), resource).map_err(|_| not_found())?;
    match state.core.security_admit(request, deadline).await {
        Ok(admission) if admission.current(Action::DeviceSessions, ctx.id(), resource, state.clock.now()) => Ok(()),
        Ok(_) | Err(crate::core_client::security::Error::Unavailable) => Err(unavailable()),
        Err(_) => Err(not_found()),
    }
}

/// The cursor text of a row: `<lastUsedAt µs>.<id>`.
fn cursor_text(row: &DeviceSession) -> String {
    format!("{}.{}", row.last_used_at.as_microsecond(), row.id)
}

fn cursor_of(text: &str) -> Option<(Timestamp, Uuid)> {
    let (micros, id) = text.split_once('.')?;
    let at = Timestamp::from_microsecond(micros.parse().ok()?).ok()?;
    Some((at, Uuid::parse_str(id).ok()?))
}

fn page_of(params: &QueryParams) -> Result<(Option<(Timestamp, Uuid)>, u64), ErrorObject> {
    let size = match params.page_size() {
        None => DEFAULT_PAGE_SIZE,
        Some(text) => text
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=MAX_PAGE_SIZE).contains(n))
            .ok_or_else(|| parameter_error(&format!("page[size] is 1 to {MAX_PAGE_SIZE}"), "page[size]"))?,
    };
    let after = match params.page_after() {
        None => None,
        Some(text) => Some(
            cursor_of(text).ok_or_else(|| parameter_error("page[after] is a cursor from links.next", "page[after]"))?,
        ),
    };
    Ok((after, size))
}

fn fields_of(params: &QueryParams) -> Option<BTreeSet<String>> {
    params
        .fields()
        .get(TYPE)
        .map(|set| set.iter().map(|s| (*s).to_owned()).collect())
}

/// `filter[user]`: the listed user, the caller by default.
fn user_filter(params: &QueryParams, caller: Uuid) -> Result<Uuid, ErrorObject> {
    match params.pairs().iter().find(|(k, _)| k == "filter[user]") {
        None => Ok(caller),
        Some((_, value)) => {
            Uuid::parse_str(value).map_err(|_| parameter_error("filter[user] is a user id", "filter[user]"))
        }
    }
}

/// The first-party client of a row, if it is one.
fn listed_client(state: &Identity, row: &DeviceSession) -> Option<crate::clients::Client> {
    state
        .settings
        .platform()
        .client(&row.client_id)
        .filter(|c| c.first_party)
}

fn resource(
    ctx: &TenantCtx,
    row: &DeviceSession,
    client_name: &str,
    current: bool,
    fields: Option<&BTreeSet<String>>,
) -> Resource {
    let wanted = |name: &str| fields.is_none_or(|f| f.contains(name));
    let mut resource = Resource::new(TYPE, row.id.to_string());
    let attributes: [(&str, Value); 7] = [
        ("clientId", Value::String(row.client_id.clone())),
        ("clientName", Value::String(client_name.to_owned())),
        ("userAgent", row.user_agent.clone().map_or(Value::Null, Value::String)),
        ("createdAt", Value::String(row.created_at.to_string())),
        ("lastUsedAt", Value::String(row.last_used_at.to_string())),
        ("expiresAt", Value::String(row.expires_at.to_string())),
        ("current", Value::Bool(current)),
    ];
    for (key, value) in attributes {
        if wanted(key) {
            resource = resource.attribute(key, value);
        }
    }
    resource.self_link(ctx.url(&format!("/{TYPE}/{}", row.id)))
}

fn finish(state: &Identity, headers: &HeaderMap, mut response: Response) -> Response {
    crate::pages::security_headers(response.headers_mut());
    cors(headers, &state.settings.platform().cors_origins(), false, &mut response);
    response
}

fn render(request_id: &RequestId, path: &str, answer: Result<Response, ErrorObject>) -> Response {
    match answer {
        Ok(response) => response,
        Err(error) => api_error(request_id, path, error),
    }
}

/// `GET I/device-sessions` (R21).
pub async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    params: QueryParams,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answer = async {
        let caller = caller(&ctx)?;
        if params.sort().is_some_and(|s| s != SORT) {
            return Err(parameter_error("The only sort is -lastUsedAt", "sort"));
        }
        let (after, size) = page_of(&params)?;
        let user = user_filter(&params, caller.user)?;
        if user != caller.user {
            crate::authority::other_user_at_root(&ctx.assertion, ctx.id())?;
            admit(&state, &ctx, user).await?;
        }
        let fields = fields_of(&params);
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:device_sessions"))
            .await
            .map_err(storage)?;
        let current = current_grant(&mut tx, &caller).await?;
        let mut rows = sql::device::page_of(&mut tx, user, after, i64::try_from(size + 1).unwrap_or(i64::MAX))
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let limit = usize::try_from(size).unwrap_or(usize::MAX);
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = rows.last().filter(|_| more).map(cursor_text);
        let built: Result<Vec<Value>, _> = rows
            .iter()
            .filter_map(|row| {
                let client = listed_client(&state, row)?;
                Some(resource(&ctx, row, &client.name, current == Some(row.id), fields.as_ref()).build())
            })
            .collect();
        let document = built.map(Document::collection).map_err(|_| internal())?;
        Ok(document
            .links(cursor_links(&ctx.url(&format!("/{TYPE}")), params.pairs(), size, next))
            .meta("page", json!({ "size": size }))
            .render(StatusCode::OK)
            .into_response())
    }
    .await;
    finish(&state, &headers, render(&request_id, uri.path(), answer))
}

/// The session `id` the caller may see: its own, or another user's with the admission.
async fn visible(
    state: &Identity,
    ctx: &TenantCtx,
    caller: &Caller,
    id: &str,
) -> Result<(DeviceSession, crate::clients::Client, Option<Uuid>), ErrorObject> {
    let id = Uuid::parse_str(id).map_err(|_| not_found())?;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:device_sessions"))
        .await
        .map_err(storage)?;
    let row = sql::device::by_id(&mut tx, id).await.map_err(storage)?;
    let current = current_grant(&mut tx, caller).await?;
    tx.commit().await.map_err(storage)?;
    // Kn-dev spec p9/07 C9: a session that is not the caller's, known or not, only from the root.
    if row.as_ref().is_none_or(|row| row.user_id != caller.user) {
        crate::authority::other_user_at_root(&ctx.assertion, ctx.id())?;
    }
    let row = row.ok_or_else(not_found)?;
    let client = listed_client(state, &row).ok_or_else(not_found)?;
    if row.user_id != caller.user {
        admit(state, ctx, row.user_id).await?;
    }
    Ok((row, client, current))
}

/// `GET I/device-sessions/{id}` (R21).
pub async fn get(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    params: QueryParams,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answer = async {
        let caller = caller(&ctx)?;
        let (row, client, current) = visible(&state, &ctx, &caller, &id).await?;
        let fields = fields_of(&params);
        let built = resource(&ctx, &row, &client.name, current == Some(row.id), fields.as_ref())
            .build()
            .map_err(|_| internal())?;
        Ok(Document::resource(built).render(StatusCode::OK).into_response())
    }
    .await;
    finish(&state, &headers, render(&request_id, uri.path(), answer))
}

/// `DELETE I/device-sessions/{id}` (R22).
pub async fn delete(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answer = end_one(&state, &ctx, &id)
        .await
        .map(|()| StatusCode::NO_CONTENT.into_response());
    finish(&state, &headers, render(&request_id, uri.path(), answer))
}

async fn end_one(state: &Identity, ctx: &TenantCtx, id: &str) -> Result<(), ErrorObject> {
    let caller = caller(ctx)?;
    let (row, _, _) = visible(state, ctx, &caller, id).await?;
    let owner = row.user_id;
    let by_admin = owner != caller.user;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:device_sessions"))
        .await
        .map_err(storage)?;
    let lock = sql::lock_user(&mut tx, owner).await.map_err(storage)?;
    // Read again under the lock: a revoke that committed first wins, and the delete is `404`.
    let row = sql::device::by_id(&mut tx, row.id)
        .await
        .map_err(storage)?
        .filter(|r| r.user_id == owner)
        .ok_or_else(not_found)?;
    let reason = if by_admin {
        Reason::AdminRevoke
    } else {
        Reason::UserRevoke
    };
    let mut revocations = Revocations::new();
    revocations
        .revoke(&state.outbox, &mut tx, &lock, Selector::Grant(row.id), reason)
        .await
        .map_err(storage)?;
    let mut staged = Staged::new();
    let event = events::device_session_revoked(
        kn_audit::Actor::user(caller.user),
        owner,
        row.id,
        &row.client_id,
        by_admin,
    )
    .build()
    .map_err(storage)?;
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
    // A web grant's browser session ends with it (R22).
    let mut ended = 0;
    if let Some(sid) = row.session_sid {
        let listed = session_list(state, &tx, &lock).await?;
        for entry in listed {
            if entry.value.as_ref().is_some_and(|s| s.public_sid == sid) {
                crate::session::purge(&state.kv, &tx, &lock, &entry.key)
                    .await
                    .map_err(storage)?;
                ended += 1;
            }
        }
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(storage)?;
    crate::metrics::sessions_ended(reason.as_str(), ended);
    tracing::info!(
        target: "security",
        action = "device_session.revoked",
        tenant_id = %ctx.id(),
        user_id = %owner,
        by_admin,
        "device session ended"
    );
    Ok(())
}

async fn session_list(
    state: &Identity,
    tx: &kn_db::TenantTx<'_>,
    lock: &sql::UserLock,
) -> Result<Vec<crate::session::Listed>, ErrorObject> {
    crate::session::list(&state.kv, tx.tenant().as_uuid(), lock.user(), state.clock.now())
        .await
        .map_err(storage)
}

/// The sign-out's input: the user and `includeCurrent`.
fn parse_sign_out(body: &str) -> Result<(Uuid, bool), ErrorObject> {
    let attributes = crate::web::create_attributes(body, SIGN_OUT_TYPE)?;
    let invalid = |name: &str, detail: &str| {
        error(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail)
            .with_source(Source::Pointer(format!("/data/attributes/{name}")))
    };
    let user = attributes
        .get("userId")
        .and_then(Value::as_str)
        .and_then(|text| Uuid::parse_str(text).ok())
        .ok_or_else(|| invalid("userId", "userId is a user id"))?;
    let include_current = match attributes.get("includeCurrent") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(invalid("includeCurrent", "includeCurrent is a boolean")),
    };
    if let Some(name) = attributes
        .keys()
        .find(|name| !matches!(name.as_str(), "userId" | "includeCurrent"))
    {
        return Err(invalid(name, "Unknown attribute"));
    }
    Ok((user, include_current))
}

/// `POST I/user-sign-outs` (R23).
pub async fn sign_out_everywhere(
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
    let response = match everywhere(&state, &ctx, &body).await {
        Ok(resource) => api_created(&request_id, &path, resource),
        Err(error) => api_error(&request_id, &path, error),
    };
    finish(&state, &headers, response)
}

async fn everywhere(state: &Identity, ctx: &TenantCtx, body: &str) -> Result<Resource, ErrorObject> {
    let caller = caller(ctx)?;
    let (user, include_current) = parse_sign_out(body)?;
    let by_admin = user != caller.user;
    if by_admin {
        crate::authority::other_user_at_root(&ctx.assertion, ctx.id())?;
        admit(state, ctx, user).await?;
    }
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:device_sessions"))
        .await
        .map_err(storage)?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(storage)?;
    // Self-service keeps the caller's own grant unless asked (as a password change does).
    let keep = if by_admin || include_current {
        None
    } else {
        current_grant(&mut tx, &caller).await?
    };
    let selector = keep.map_or(Selector::User, Selector::UserExcept);
    let mut revocations = Revocations::new();
    let revoked = revocations
        .revoke(&state.outbox, &mut tx, &lock, selector, Reason::SignedOutEverywhere)
        .await
        .map_err(storage)?;
    let listed = session_list(state, &tx, &lock).await?;
    let sessions = listed.iter().filter(|entry| entry.value.is_some()).count();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let event = events::signed_out_everywhere(
        kn_audit::Actor::user(caller.user),
        user,
        count(revoked),
        count(sessions),
        by_admin,
    )
    .build()
    .map_err(storage)?;
    let mut staged = Staged::new();
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
    // The event before the purge, which cannot roll back.
    for entry in listed {
        crate::session::purge(&state.kv, &tx, &lock, &entry.key)
            .await
            .map_err(storage)?;
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(storage)?;
    crate::metrics::sessions_ended(Reason::SignedOutEverywhere.as_str(), sessions);
    tracing::info!(
        target: "security",
        action = "user.signed_out_everywhere",
        tenant_id = %ctx.id(),
        user_id = %user,
        grants = revoked,
        sessions,
        by_admin,
        "signed out everywhere"
    );
    Ok(Resource::new(SIGN_OUT_TYPE, Uuid::now_v7().to_string())
        .attribute("userId", Value::String(user.to_string()))
        .attribute("grantsRevoked", json!(revoked))
        .attribute("sessionsEnded", json!(sessions)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R21: the cursor is the row's `<lastUsedAt µs>.<id>` and reads back.
    #[test]
    fn cursor_round_trips() {
        let at = Timestamp::from_microsecond(1_700_000_000_000_001).unwrap();
        let row = DeviceSession {
            id: Uuid::now_v7(),
            user_id: Uuid::now_v7(),
            client_id: "kelta-native".into(),
            session_sid: None,
            user_agent: None,
            created_at: at,
            last_used_at: at,
            expires_at: at,
        };
        assert_eq!(cursor_of(&cursor_text(&row)), Some((row.last_used_at, row.id)));
        assert_eq!(cursor_of("nope"), None);
    }

    /// R23: the sign-out's attributes.
    #[test]
    fn sign_out_body() {
        let user = Uuid::now_v7();
        let body = |attrs: Value| json!({"data": {"type": SIGN_OUT_TYPE, "attributes": attrs}}).to_string();
        assert_eq!(parse_sign_out(&body(json!({"userId": user}))).unwrap(), (user, false));
        assert_eq!(
            parse_sign_out(&body(json!({"userId": user, "includeCurrent": true}))).unwrap(),
            (user, true)
        );
        assert!(parse_sign_out(&body(json!({"userId": "x"}))).is_err());
        assert!(parse_sign_out(&body(json!({"userId": user, "includeCurrent": "yes"}))).is_err());
        assert!(parse_sign_out(&body(json!({"userId": user, "other": 1}))).is_err());
    }
}
