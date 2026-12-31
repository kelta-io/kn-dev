//! The connected-app secret and grant routes on the issuer base (kn-dev spec p5/08 C6, C7, C20,
//! C21), JSON:API like `I/claim-links`.
//!
//! - `POST I/connected-app-secrets`, `GET I/connected-app-secrets?filter[connectedApp]=<id>`,
//!   `GET` and `DELETE I/connected-app-secrets/{id}`.
//! - `GET I/connected-app-grants?filter[connectedApp]=<id>`, `GET` and
//!   `DELETE I/connected-app-grants/{id}`.
//!
//! Every route is session-only (`amr` `oidc`; the edge's `pat-no-credential-issuance` policy
//! refuses a PAT first) and needs `MANAGE_CONNECTED_APPS` in the tenant, read from core's
//! principal (spec p1/09a Q5). The two grant reads also admit a delegated token (kn-dev spec
//! p8/06 R5(c)), decided on core's via-keyed principal read (`crate::authority`): the caller and
//! the install must both hold `MANAGE_CONNECTED_APPS`, the install's read-only grant included. A
//! delegated revoke is refused before the handler (`OPERATION_NEEDS_APPROVAL`,
//! `crate::operation_plans`). An app is read from core at the call (C4's one-row read), so a
//! secret can be minted right after the app's create. Another tenant's app, secret or grant, and a
//! grant of a platform client, are `404`. No answer holds a secret (but the mint's), a verifier, a
//! token, a `jti` or a hash.
//!
//! The grants list pages by cursor: `page[after]` (the last row's `<createdAt µs>.<id>`, as
//! `links.next` carries it) and `page[size]` (1–100, default 25), newest first by `createdAt`
//! then id; `page[number]` is refused (kn-jsonapi's cursor family).

// An error object is the refusal path's value, built once per refused request (as in
// kn-jsonapi and `web::create_attributes`); boxing it would only move the allocation.
#![allow(clippy::result_large_err)]

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorObject, Identifier, LinkBuilder, QueryParams, Relationship, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::Amr;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{MANAGE, audit, secret};
use crate::audit::Staged;
use crate::clients::ClientType;
use crate::core_client::{ConnectedApp, CoreError};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, apps};
use crate::web::{AppState, Identity, TenantCtx, api_error, cors, create_attributes, field_error, resolve};
use crate::wire;

/// The resource type of a secret.
pub const SECRETS: &str = "connected-app-secrets";
/// The resource type of a grant.
pub const GRANTS: &str = "connected-app-grants";
/// The type an app is named by.
pub const APPS: &str = "connected-apps";

/// The grants list's default page size.
pub const DEFAULT_PAGE_SIZE: u64 = 25;
/// The grants list's largest page size.
pub const MAX_PAGE_SIZE: u64 = 100;

/// One refusal of these routes, as a JSON:API error object.
fn error(status: StatusCode, code: &str, detail: &str) -> ErrorObject {
    ErrorObject::new(status, code, detail)
}

fn not_found() -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found")
}

fn unavailable() -> ErrorObject {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "The service is temporarily unavailable",
    )
}

fn storage<E>(_: E) -> ErrorObject {
    unavailable()
}

fn parameter_error(code: &str, detail: &str, parameter: &str) -> ErrorObject {
    error(StatusCode::BAD_REQUEST, code, detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// Who a route admits (kn-dev spec p8/06 R5(c)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    /// A signed-in OIDC session only: the secrets and the revoke.
    Session,
    /// A signed-in OIDC session or a delegated token, decided two-sided through the via-keyed
    /// principal read with a read's intent: the grant reads (`routes::DELEGATED_READS`).
    Read,
}

/// The caller: a signed-in OIDC session (`401`, `403`), or for [`Access::Read`] a delegated
/// request too, holding `MANAGE_CONNECTED_APPS` in the tenant (for a delegated request, on the
/// install's grant set too, its read-only set included), or a platform admin (never a delegated
/// request) (`403`).
async fn caller(state: &Identity, ctx: &TenantCtx, access: Access) -> Result<Uuid, ErrorObject> {
    let Some(user) = ctx.assertion.subject else {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Authentication required",
        ));
    };
    let delegated_read = access == Access::Read && crate::authority::is_delegated(&ctx.assertion);
    if ctx.assertion.amr != Some(Amr::Oidc) && !delegated_read {
        return Err(error(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "A signed-in OIDC session is required",
        ));
    }
    let intent = match access {
        Access::Session => crate::authority::Intent::Write,
        Access::Read => crate::authority::Intent::Read,
    };
    let authority = match crate::authority::read(state.core.as_ref(), &ctx.assertion, ctx.id(), user).await {
        Ok(authority) => authority,
        Err(CoreError::NotFound) => return Err(forbidden()),
        Err(CoreError::Unavailable(_)) => return Err(unavailable()),
    };
    if authority.principal.tenant_id != ctx.id()
        || authority.principal.user_id != user
        || !(authority.platform_admin() || authority.holds(MANAGE, intent))
    {
        return Err(forbidden());
    }
    Ok(user)
}

fn forbidden() -> ErrorObject {
    error(StatusCode::FORBIDDEN, "FORBIDDEN", "MANAGE_CONNECTED_APPS is required")
}

/// The tenant's app `id` from core; another tenant's or none is `404`.
async fn app_of(
    state: &Identity,
    ctx: &TenantCtx,
    id: Uuid,
    caller: Option<Uuid>,
) -> Result<ConnectedApp, ErrorObject> {
    match state.core.connected_app(ctx.id(), id, caller).await {
        Ok(app) if app.tenant_id == ctx.id() && app.app_id == id => Ok(app),
        Ok(_) | Err(CoreError::NotFound) => Err(not_found()),
        Err(CoreError::Unavailable(_)) => Err(unavailable()),
    }
}

/// `filter[connectedApp]`, required: an app id.
fn app_filter(params: &QueryParams, allowed: &[&str]) -> Result<(Uuid, Vec<(String, String)>), ErrorObject> {
    let mut app = None;
    let mut rest = Vec::new();
    for (raw, value) in params.filters() {
        let parameter = format!("filter{raw}");
        // `[name]` or `[name][eq]`: these filters are equality only.
        let name = raw
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .filter(|(_, op)| op.is_empty() || *op == "[eq]")
            .map(|(name, _)| name.to_owned())
            .ok_or_else(|| parameter_error("INVALID_QUERY", "These filters are equality only", &parameter))?;
        if name == "connectedApp" {
            if app.is_some() {
                return Err(parameter_error(
                    "INVALID_QUERY",
                    "The filter is given more than once",
                    &parameter,
                ));
            }
            app = Some(wire::stored(wire::CONNECTED_APP, value).ok_or_else(not_found)?);
        } else if allowed.contains(&name.as_str()) {
            rest.push((name, value.to_owned()));
        } else {
            return Err(parameter_error(
                "INVALID_QUERY",
                &format!("Unknown filter '{name}'"),
                &parameter,
            ));
        }
    }
    let app =
        app.ok_or_else(|| parameter_error("required", "filter[connectedApp] is required", "filter[connectedApp]"))?;
    Ok((app, rest))
}

fn timestamp(at: Option<Timestamp>) -> Value {
    at.map_or(Value::Null, |t| Value::String(t.to_string()))
}

/// The linkage to an app: its wire id, the one core serves (kn-dev specs p10/09 R40, p8/06 R18a).
pub(crate) fn app_identifier(app: Uuid) -> Identifier {
    Identifier::new(APPS, wire::wire(wire::CONNECTED_APP, app))
}

fn secret_resource(ctx: &TenantCtx, row: &apps::SecretRow) -> Resource {
    Resource::new(SECRETS, row.id.to_string())
        .attribute("hint", row.hint.clone().map_or(Value::Null, Value::String))
        .attribute("createdAt", row.created_at.to_string())
        .attribute("expiresAt", timestamp(row.expires_at))
        .attribute("lastUsedAt", timestamp(row.last_used_at))
        .relationship("connectedApp", Relationship::to_one(Some(app_identifier(row.app_id))))
        .self_link(ctx.url(&format!("/{SECRETS}/{}", row.id)))
}

fn grant_resource(ctx: &TenantCtx, app: Option<Uuid>, row: &apps::AppGrantRow) -> Resource {
    Resource::new(GRANTS, row.id.to_string())
        .attribute("grantType", row.grant_type.clone())
        .attribute("scope", json!(row.scope))
        .attribute("createdAt", row.created_at.to_string())
        .attribute("lastIssuedAt", timestamp(row.last_issued_at))
        .attribute("expiresAt", row.expires_at.to_string())
        .attribute("revokedAt", timestamp(row.revoked_at))
        .attribute(
            "revokeReason",
            row.revoke_reason.clone().map_or(Value::Null, Value::String),
        )
        .relationship("connectedApp", Relationship::to_one(app.map(app_identifier)))
        .relationship(
            "user",
            Relationship::to_one(Some(Identifier::new("users", row.user_id.to_string()))),
        )
        .self_link(ctx.url(&format!("/{GRANTS}/{}", row.id)))
}

/// A resource or collection document at `status`.
fn document(
    request_id: &RequestId,
    path: &str,
    status: StatusCode,
    document: Result<Document, ErrorObject>,
) -> Response {
    match document {
        Ok(document) => document.render(status).into_response(),
        Err(error) => api_error(request_id, path, error),
    }
}

fn one(resource: Resource) -> Result<Document, ErrorObject> {
    resource.build().map(Document::resource).map_err(|error| {
        tracing::error!(%error, "a connected-app resource breaks the JSON:API rules");
        error_internal()
    })
}

fn many(resources: Vec<Resource>) -> Result<Document, ErrorObject> {
    let built: Result<Vec<Value>, _> = resources.into_iter().map(Resource::build).collect();
    built.map(Document::collection).map_err(|error| {
        tracing::error!(%error, "a connected-app resource breaks the JSON:API rules");
        error_internal()
    })
}

fn error_internal() -> ErrorObject {
    error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error")
}

/// The headers of every answer: `no-store`, `nosniff`, `no-referrer`, and CORS for a listed origin.
fn finish(state: &Identity, headers: &HeaderMap, mut response: Response) -> Response {
    crate::pages::security_headers(response.headers_mut());
    cors(headers, &state.settings.platform().cors_origins(), false, &mut response);
    response
}

/// Resolves the tenant, then runs `body` and answers its document or error.
macro_rules! handle {
    ($state:expr, $headers:expr, $method:expr, $uri:expr, $slug:expr, $request_id:expr, |$ctx:ident| $body:expr) => {{
        let $ctx = match resolve(&$state, &$headers, &$method, &$uri, &$slug) {
            Ok(ctx) => ctx,
            Err(refusal) => return refusal.into_response(),
        };
        let response: Response = match $body {
            Ok(response) => response,
            Err(error) => api_error(&$request_id, $uri.path(), error),
        };
        finish(&$state, &$headers, response)
    }};
}

// -----------------------------------------------------------------------------------------------
// Secrets (C6, C7)
// -----------------------------------------------------------------------------------------------

/// `POST I/connected-app-secrets` (C6).
pub async fn create_secret(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| mint(
        &state,
        &ctx,
        &body,
        &request_id,
        uri.path()
    )
    .await)
}

/// The mint body: optional `expiresAt` and the relationship `connectedApp`.
#[derive(Debug)]
struct MintBody {
    app: Uuid,
    expires_at: Option<String>,
}

// An error object is the refusal path's value (as in kn-jsonapi).
#[allow(clippy::result_large_err)]
fn mint_body(body: &str) -> Result<MintBody, ErrorObject> {
    let attributes = create_attributes(body, SECRETS)?;
    let mut expires_at = None;
    for (name, value) in attributes {
        match (name.as_str(), value) {
            ("expiresAt", Value::String(text)) => expires_at = Some(text),
            ("expiresAt", Value::Null) => {}
            ("expiresAt", _) => {
                return Err(field_error(
                    "invalid",
                    "expiresAt is a date-time",
                    "/data/attributes/expiresAt",
                ));
            }
            (other, _) => {
                return Err(field_error(
                    "unknown",
                    format!("Unknown attribute '{other}'"),
                    &format!("/data/attributes/{other}"),
                ));
            }
        }
    }
    let pointer = "/data/relationships/connectedApp";
    let document: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let linkage = document
        .pointer("/data/relationships/connectedApp/data")
        .ok_or_else(|| field_error("required", crate::web::REQUIRED, pointer))?;
    if linkage.get("type").and_then(Value::as_str) != Some(APPS) {
        return Err(field_error(
            "invalid",
            "connectedApp names a connected-apps resource",
            pointer,
        ));
    }
    let app = linkage
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| wire::stored(wire::CONNECTED_APP, id))
        .ok_or_else(|| field_error("invalid", "connectedApp names a connected-apps resource", pointer))?;
    Ok(MintBody { app, expires_at })
}

#[allow(clippy::result_large_err)]
fn expiry(requested: Option<&str>, now: Timestamp, default_days: u64, max_days: u64) -> Result<Timestamp, ErrorObject> {
    let pointer = "/data/attributes/expiresAt";
    let days = |n: u64| {
        now.checked_add(jiff::SignedDuration::from_hours(
            i64::try_from(n.saturating_mul(24)).unwrap_or(i64::MAX),
        ))
    };
    let latest = days(max_days).map_err(|_| field_error("invalid", "expiresAt is out of range", pointer))?;
    let Some(text) = requested else {
        return days(default_days.min(max_days))
            .map_err(|_| field_error("invalid", "expiresAt is out of range", pointer));
    };
    let at: Timestamp = text
        .parse()
        .map_err(|_| field_error("invalid", "expiresAt is a date-time", pointer))?;
    if at <= now {
        return Err(field_error("invalid", "expiresAt must be in the future", pointer));
    }
    if at > latest {
        return Err(field_error(
            "invalid",
            format!("expiresAt is at most {max_days} days ahead"),
            pointer,
        ));
    }
    Ok(at)
}

async fn mint(
    state: &Identity,
    ctx: &TenantCtx,
    body: &str,
    request_id: &RequestId,
    path: &str,
) -> Result<Response, ErrorObject> {
    let caller = caller(state, ctx, Access::Session).await?;
    let request = mint_body(body)?;
    let app = app_of(state, ctx, request.app, Some(caller)).await?;
    if app.client_type == ClientType::Public {
        return Err(error(
            StatusCode::CONFLICT,
            "PUBLIC_CLIENT",
            "A public app has no secret",
        ));
    }
    if app.caller_covers != Some(true) {
        return Err(error(
            StatusCode::FORBIDDEN,
            "CONSENT_EXCEEDS_CALLER",
            "The app holds grants the caller does not hold",
        ));
    }
    let tenant = ctx.tenant_id().ok_or_else(unavailable)?;
    let values = state.settings.tenant(tenant).await.map_err(storage)?;
    let now = state.clock.now();
    let expires_at = expiry(
        request.expires_at.as_deref(),
        now,
        values.app_secret_default_days(),
        values.app_secret_max_days(),
    )?;
    let limit = || {
        error(
            StatusCode::CONFLICT,
            "SECRET_LIMIT_REACHED",
            "The app already has two live secrets",
        )
    };
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
        .await
        .map_err(storage)?;
    let mut staged = Staged::new();
    let rows = apps::secrets_of_client(&mut tx, &app.client_id)
        .await
        .map_err(storage)?;
    let live = |row: &apps::SecretRow| row.expires_at.is_none_or(|end| end > now);
    if rows.iter().filter(|r| live(r)).count() >= usize::try_from(secret::MAX_SECRETS).unwrap_or(2) {
        return Err(limit());
    }
    // A free slot, or the slot of an expired secret, which the mint deletes (C7: an expired
    // secret is listed until it is deleted or replaced).
    let free = (1..=secret::MAX_SECRETS).find(|slot| !rows.iter().any(|r| r.slot == *slot));
    let slot = match free {
        Some(slot) => slot,
        None => {
            let expired = rows.iter().find(|r| !live(r)).ok_or_else(limit)?;
            if let Some(deleted) = apps::delete_secret(&mut tx, expired.id).await.map_err(storage)? {
                audit::secret_deleted(
                    &state.audit,
                    &mut tx,
                    &mut staged,
                    Some(caller),
                    &deleted,
                    Some(app.name.clone()),
                )
                .await
                .map_err(storage)?;
            }
            expired.slot
        }
    };
    let value = secret::generate();
    let verifier = secret::verifier(&state.hash_key, value.expose());
    let hint = secret::hint(value.expose());
    let id = Uuid::now_v7();
    let created_at = match apps::insert_secret(
        &mut tx,
        &apps::NewSecret {
            id,
            app_id: app.app_id,
            client_id: &app.client_id,
            slot,
            verifier: &verifier,
            hint: &hint,
            created_by: caller,
            expires_at,
        },
    )
    .await
    {
        Ok(at) => at,
        Err(apps::SecretInsertError::SlotTaken) => return Err(limit()),
        Err(apps::SecretInsertError::Db(_)) => return Err(unavailable()),
    };
    let row = apps::SecretRow {
        id,
        app_id: app.app_id,
        client_id: app.client_id.clone(),
        slot,
        scheme: apps::SCHEME_HMAC.to_owned(),
        verifier: kn_config::Secret::new(verifier.expose().to_vec()),
        hint: Some(hint),
        created_at,
        created_by: Some(caller),
        expires_at: Some(expires_at),
        last_used_at: None,
    };
    audit::secret_created(&state.audit, &mut tx, &mut staged, caller, &row, Some(app.name.clone()))
        .await
        .map_err(storage)?;
    staged.commit(&state.audit, tx).await.map_err(storage)?;
    // The one answer that shows the secret (rule 5: it leaves its `Secret` only here).
    let resource = secret_resource(ctx, &row).attribute("secret", value.expose().clone());
    drop(value);
    let location = ctx.url(&format!("/{SECRETS}/{id}"));
    let mut response = document(request_id, path, StatusCode::CREATED, one(resource));
    if let Ok(location) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// `GET I/connected-app-secrets?filter[connectedApp]=<id>` (C7): oldest first.
pub async fn list_secrets(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    params: QueryParams,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| async {
        let caller = caller(&state, &ctx, Access::Session).await?;
        let (app, _) = app_filter(&params, &[])?;
        let app = app_of(&state, &ctx, app, Some(caller)).await?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
            .await
            .map_err(storage)?;
        let rows = apps::secrets_of_app(&mut tx, app.app_id).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let resources = rows.iter().map(|row| secret_resource(&ctx, row)).collect();
        Ok(document(&request_id, uri.path(), StatusCode::OK, many(resources)))
    }
    .await)
}

/// `GET I/connected-app-secrets/{id}` (C7).
pub async fn get_secret(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| async {
        caller(&state, &ctx, Access::Session).await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
            .await
            .map_err(storage)?;
        let row = apps::secret(&mut tx, id)
            .await
            .map_err(storage)?
            .ok_or_else(not_found)?;
        tx.commit().await.map_err(storage)?;
        Ok(document(
            &request_id,
            uri.path(),
            StatusCode::OK,
            one(secret_resource(&ctx, &row)),
        ))
    }
    .await)
}

/// `DELETE I/connected-app-secrets/{id}` (C7): `204`; the token endpoint refuses it at once.
pub async fn delete_secret(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| async {
        let caller = caller(&state, &ctx, Access::Session).await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
            .await
            .map_err(storage)?;
        let row = apps::delete_secret(&mut tx, id)
            .await
            .map_err(storage)?
            .ok_or_else(not_found)?;
        let name = state.connected_apps.app(ctx.id(), row.app_id).map(|a| a.name.clone());
        let mut staged = Staged::new();
        audit::secret_deleted(&state.audit, &mut tx, &mut staged, Some(caller), &row, name)
            .await
            .map_err(storage)?;
        staged.commit(&state.audit, tx).await.map_err(storage)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }
    .await)
}

// -----------------------------------------------------------------------------------------------
// Grants (C20, C21)
// -----------------------------------------------------------------------------------------------

/// A grants-list cursor as `links.next` carries it: `<createdAt µs>.<id>`.
pub fn cursor_text(cursor: apps::GrantCursor) -> String {
    format!("{}.{}", cursor.created_us, cursor.id)
}

/// The cursor of `text`, or `None` when it is not one [`cursor_text`] wrote.
pub fn cursor_of(text: &str) -> Option<apps::GrantCursor> {
    let (micros, id) = text.split_once('.')?;
    Some(apps::GrantCursor {
        created_us: micros.parse().ok()?,
        id: Uuid::parse_str(id).ok()?,
    })
}

/// The grants list's page: the cursor `page[after]`, if any, and `page[size]` 1–100.
fn page_of(params: &QueryParams) -> Result<(Option<apps::GrantCursor>, u64), ErrorObject> {
    let size = match params.page_size() {
        None => DEFAULT_PAGE_SIZE,
        Some(text) => text
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=MAX_PAGE_SIZE).contains(n))
            .ok_or_else(|| {
                parameter_error(
                    "INVALID_QUERY",
                    &format!("page[size] is 1 to {MAX_PAGE_SIZE}"),
                    "page[size]",
                )
            })?,
    };
    let after = match params.page_after() {
        None => None,
        Some(text) => Some(cursor_of(text).ok_or_else(|| {
            parameter_error(
                "INVALID_QUERY",
                "page[after] is a cursor from links.next",
                "page[after]",
            )
        })?),
    };
    Ok((after, size))
}

/// The cursor-page links of the grants list at `path`: `self` (this request), `first` (no
/// cursor) and `next` (the last row's cursor, `null` on the last page). Each repeats every other
/// parameter of `params` in order.
pub(crate) fn cursor_links(
    path: &str,
    params: &[(String, String)],
    size: u64,
    next: Option<String>,
) -> serde_json::Map<String, Value> {
    let others: Vec<(&str, String)> = params
        .iter()
        .filter(|(k, _)| k != "page[after]" && k != "page[size]")
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    let link = |after: Option<&str>| {
        let mut all = others.clone();
        if let Some(after) = after {
            all.push(("page[after]", after.to_owned()));
        }
        all.push(("page[size]", size.to_string()));
        Value::String(LinkBuilder::with_query(path, &all))
    };
    let current = params.iter().find(|(k, _)| k == "page[after]").map(|(_, v)| v.as_str());
    let mut links = serde_json::Map::new();
    links.insert("self".into(), link(current));
    links.insert("first".into(), link(None));
    links.insert("next".into(), next.as_deref().map_or(Value::Null, |n| link(Some(n))));
    links
}

/// `GET I/connected-app-grants?filter[connectedApp]=<id>` (C20): newest first.
pub async fn list_grants(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    params: QueryParams,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| async {
        let caller = caller(&state, &ctx, Access::Read).await?;
        let (app, filters) = app_filter(&params, &["active"])?;
        let active = match filters.iter().find(|(n, _)| n == "active").map(|(_, v)| v.as_str()) {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => {
                return Err(parameter_error(
                    "INVALID_QUERY",
                    "filter[active] is true or false",
                    "filter[active]",
                ));
            }
        };
        if params.sort().is_some_and(|s| s != "-createdAt") {
            return Err(parameter_error("INVALID_QUERY", "The only sort is -createdAt", "sort"));
        }
        let (after, size) = page_of(&params)?;
        let app = app_of(&state, &ctx, app, Some(caller)).await?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
            .await
            .map_err(storage)?;
        // One row more than the page tells whether there is a next page.
        let mut rows = apps::app_grants(
            &mut tx,
            &app.client_id,
            active,
            after,
            i64::try_from(size + 1).unwrap_or(i64::MAX),
        )
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let more = rows.len() > usize::try_from(size).unwrap_or(usize::MAX);
        rows.truncate(usize::try_from(size).unwrap_or(usize::MAX));
        let next = rows.last().filter(|_| more).map(|row| {
            cursor_text(apps::GrantCursor {
                created_us: row.created_at.as_microsecond(),
                id: row.id,
            })
        });
        let resources = rows
            .iter()
            .map(|row| grant_resource(&ctx, Some(app.app_id), row))
            .collect();
        let collection = many(resources).map(|document| {
            document
                .links(cursor_links(
                    &ctx.url(&format!("/{GRANTS}")),
                    params.pairs(),
                    size,
                    next,
                ))
                .meta("page", json!({ "size": size }))
        });
        Ok(document(&request_id, uri.path(), StatusCode::OK, collection))
    }
    .await)
}

/// `GET I/connected-app-grants/{id}` (C20).
pub async fn get_grant(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| async {
        caller(&state, &ctx, Access::Read).await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
            .await
            .map_err(storage)?;
        let row = apps::app_grant(&mut tx, id)
            .await
            .map_err(storage)?
            .ok_or_else(not_found)?;
        tx.commit().await.map_err(storage)?;
        let app = state
            .connected_apps
            .app_by_client(ctx.id(), &row.client_id)
            .map(|a| a.app_id);
        Ok(document(
            &request_id,
            uri.path(),
            StatusCode::OK,
            one(grant_resource(&ctx, app, &row)),
        ))
    }
    .await)
}

/// `DELETE I/connected-app-grants/{id}` (C21): the revoke procedure under the user's lock, reason
/// `admin-revoke`; `204`, an already revoked grant too.
pub async fn delete_grant(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    handle!(state, headers, method, uri, slug, request_id, |ctx| async {
        let caller = caller(&state, &ctx, Access::Session).await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/routes"))
            .await
            .map_err(storage)?;
        let row = apps::app_grant(&mut tx, id)
            .await
            .map_err(storage)?
            .ok_or_else(not_found)?;
        if row.revoked_at.is_some() {
            tx.commit().await.map_err(storage)?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let lock = sql::lock_user(&mut tx, row.user_id).await.map_err(storage)?;
        let mut revocations = Revocations::new();
        let revoked = revocations
            .revoke(&state.outbox, &mut tx, &lock, Selector::Grant(id), Reason::AdminRevoke)
            .await
            .map_err(storage)?;
        let mut staged = Staged::new();
        if revoked > 0 {
            let app = state
                .connected_apps
                .app_by_client(ctx.id(), &row.client_id)
                .map_or(Uuid::nil(), |a| a.app_id);
            audit::grant_revoked(&state.audit, &mut tx, &mut staged, caller, app, id, row.user_id)
                .await
                .map_err(storage)?;
        }
        revocations
            .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
            .await
            .map_err(storage)?;
        if revoked > 0 {
            crate::metrics::connected_app_revocation(Reason::AdminRevoke.as_str());
        }
        Ok(StatusCode::NO_CONTENT.into_response())
    }
    .await)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    /// C6: `expiresAt` defaults to the default days, must be in the future and at most the max.
    #[test]
    fn expires_at_bounds() {
        let now = ts("2026-11-17T12:00:00Z");
        assert_eq!(expiry(None, now, 90, 365).unwrap(), ts("2027-02-15T12:00:00Z"));
        assert_eq!(expiry(None, now, 900, 365).unwrap(), ts("2027-11-17T12:00:00Z"));
        assert_eq!(
            expiry(Some("2026-12-01T00:00:00Z"), now, 90, 365).unwrap(),
            ts("2026-12-01T00:00:00Z")
        );
        for bad in [
            "2026-11-17T12:00:00Z",
            "2020-01-01T00:00:00Z",
            "2027-11-17T12:00:01Z",
            "soon",
        ] {
            let refused = expiry(Some(bad), now, 90, 365).unwrap_err();
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{bad}");
            assert_eq!(
                refused.source(),
                Some(&Source::Pointer("/data/attributes/expiresAt".into())),
                "{bad}"
            );
        }
    }

    #[test]
    fn mint_body_needs_the_app_relationship() {
        let app = Uuid::now_v7();
        let body = json!({"data": {"type": SECRETS, "attributes": {"expiresAt": "2027-01-01T00:00:00Z"},
            "relationships": {"connectedApp": {"data": {"type": APPS, "id": wire::wire(wire::CONNECTED_APP, app)}}}}})
        .to_string();
        let parsed = mint_body(&body).unwrap();
        assert_eq!(parsed.app, app);
        assert_eq!(parsed.expires_at.as_deref(), Some("2027-01-01T00:00:00Z"));
        let missing = json!({"data": {"type": SECRETS}}).to_string();
        assert_eq!(
            mint_body(&missing).unwrap_err().source(),
            Some(&Source::Pointer("/data/relationships/connectedApp".into()))
        );
        let unknown = json!({"data": {"type": SECRETS, "attributes": {"secret": "kcs_x"},
            "relationships": {"connectedApp": {"data": {"type": APPS, "id": wire::wire(wire::CONNECTED_APP, app)}}}}})
        .to_string();
        assert_eq!(mint_body(&unknown).unwrap_err().status(), StatusCode::BAD_REQUEST);
        // The app's wire id only: a bare UUID and another type's id name no app.
        for id in [app.to_string(), wire::wire(wire::USER, app)] {
            let body = json!({"data": {"type": SECRETS,
                "relationships": {"connectedApp": {"data": {"type": APPS, "id": id}}}}})
            .to_string();
            let refused = mint_body(&body).unwrap_err();
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{id}");
            assert_eq!(
                refused.source(),
                Some(&Source::Pointer("/data/relationships/connectedApp".into()))
            );
        }
    }
}
