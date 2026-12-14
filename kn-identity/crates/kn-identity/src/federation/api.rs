//! `GET` and `DELETE I/federated-identities` (kn-dev spec p5/06 C14), JSON:API like
//! `I/connected-app-grants`.
//!
//! - `GET I/federated-identities?filter[user]=<id>`: the caller's own links, or another user's
//!   with core's `FEDERATED_IDENTITY` admission (kn-dev spec p9/07 R24, R25: at the root
//!   `MANAGE_USERS` or a platform admin, below it an owned user only); a refusal lists nothing
//!   (`200`, an empty list). `filter[user]` is required (`400`). `subject` is never served.
//! - `DELETE I/federated-identities/{id}`: the caller's own, or another user's with the same
//!   admission (a refusal `404`), except a grant holder's (`Principal.platform_admin`), which only
//!   that user or a platform admin removes (`403`). Under the user's lock it deletes the row, ends the sessions
//!   the identity opened (purged, with the edge's markers) and stages
//!   `federated-identity.unlinked`. `204`.
//!
//! A signed-in session (`amr` `oidc`) or a PAT; a service, delegated or app caller is `403`.
//! Another tenant's id, or one the caller may not see, is `404`. Core is read before any
//! transaction opens (rule 8).

#![allow(clippy::result_large_err)]

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_jsonapi::{Document, ErrorObject, Identifier, QueryParams, Relationship, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::Amr;
use serde_json::Value;
use uuid::Uuid;

use crate::audit::{Staged, events};
use crate::core_client::security::{self, Action};
use crate::core_client::{CoreError, Principal};
use crate::session;
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, federation as links};
use crate::web::{AppState, Identity, TenantCtx, api_error, cors, resolve};

/// The resource type.
pub const TYPE: &str = "federated-identities";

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

fn forbidden(detail: &str) -> ErrorObject {
    error(StatusCode::FORBIDDEN, "FORBIDDEN", detail)
}

/// The caller's principal: a signed-in session or a PAT of this tenant.
async fn caller(state: &Identity, ctx: &TenantCtx) -> Result<Principal, ErrorObject> {
    let Some(user) = ctx.assertion.subject else {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Authentication required",
        ));
    };
    if !matches!(ctx.assertion.amr, Some(Amr::Oidc | Amr::Pat)) {
        return Err(forbidden("A signed-in session or a personal access token is required"));
    }
    // Kn-dev spec p9/02 C14: the caller's permissions are its credential's assignment's.
    match crate::authority::bound(state.core.as_ref(), &ctx.assertion, ctx.id(), user).await {
        Ok(p) if p.tenant_id == ctx.id() && p.user_id == user && p.status == "ACTIVE" => Ok(p),
        Ok(_) | Err(CoreError::NotFound) => Err(forbidden("The caller is not an active user")),
        Err(CoreError::Unavailable(_)) => Err(unavailable()),
    }
}

/// Kn-dev spec p9/07 R25: core's `FEDERATED_IDENTITY` admission on another user, root or not.
/// `Ok(true)` admitted, `Ok(false)` refused (the route's unknown-user answer), `Err` an outage.
async fn admitted(state: &Identity, ctx: &TenantCtx, user: Uuid) -> Result<bool, ErrorObject> {
    match crate::authority::other_user(state, ctx, Action::FederatedIdentity, user).await {
        Ok(()) => Ok(true),
        Err(security::Error::Unavailable) => Err(unavailable()),
        Err(_) => Ok(false),
    }
}

/// `filter[user]`, required: a user id. Another filter is `400`.
fn user_filter(params: &QueryParams) -> Result<Option<Uuid>, ErrorObject> {
    let mut user = None;
    for (raw, value) in params.filters() {
        let parameter = format!("filter{raw}");
        if raw != "[user]" && raw != "[user][eq]" {
            return Err(error(StatusCode::BAD_REQUEST, "INVALID_QUERY", "Unknown filter")
                .with_source(Source::Parameter(parameter)));
        }
        if user.is_some() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY",
                "The filter is given more than once",
            )
            .with_source(Source::Parameter(parameter)));
        }
        // An id that is no user's lists nothing (it is never another tenant's).
        user = Some(Uuid::parse_str(value).ok());
    }
    match user {
        Some(user) => Ok(user),
        None => Err(error(StatusCode::BAD_REQUEST, "required", "filter[user] is required")
            .with_source(Source::Parameter("filter[user]".to_owned()))),
    }
}

fn resource(ctx: &TenantCtx, link: &links::Link) -> Resource {
    Resource::new(TYPE, link.id.to_string())
        .attribute("provider", link.provider.clone())
        .attribute("issuer", link.issuer.clone())
        .attribute("linkedVia", link.linked_via.clone())
        .attribute("emailAtLink", link.email_at_link.clone())
        .attribute("createdAt", link.created_at.to_string())
        .attribute(
            "lastSignInAt",
            link.last_sign_in_at
                .map_or(Value::Null, |t| Value::String(t.to_string())),
        )
        .relationship(
            "user",
            Relationship::to_one(Some(Identifier::new("users", link.user_id.to_string()))),
        )
        .self_link(ctx.url(&format!("/{TYPE}/{}", link.id)))
}

fn finish(state: &Identity, headers: &HeaderMap, mut response: Response) -> Response {
    crate::pages::security_headers(response.headers_mut());
    cors(headers, &state.settings.platform().cors_origins(), false, &mut response);
    response
}

/// `GET I/federated-identities?filter[user]=<id>`.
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
        let caller = caller(&state, &ctx).await?;
        let user = user_filter(&params)?;
        let shown = match user {
            Some(user) if user == caller.user_id => Some(user),
            Some(user) if admitted(&state, &ctx, user).await? => Some(user),
            _ => None,
        };
        let rows = match shown {
            Some(user) => {
                let scope = ctx.scope().ok_or_else(unavailable)?;
                let mut tx = state
                    .db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/api"))
                    .await
                    .map_err(storage)?;
                let rows = links::of_user(&mut tx, user).await.map_err(storage)?;
                tx.commit().await.map_err(storage)?;
                rows
            }
            None => Vec::new(),
        };
        let built: Result<Vec<Value>, _> = rows.iter().map(|row| resource(&ctx, row).build()).collect();
        built
            .map(Document::collection)
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error"))
    }
    .await;
    let response = match answer {
        Ok(document) => document.render(StatusCode::OK).into_response(),
        Err(error) => api_error(&request_id, uri.path(), error),
    };
    finish(&state, &headers, response)
}

/// `DELETE I/federated-identities/{id}`.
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
    let response = match unlink(&state, &ctx, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => api_error(&request_id, uri.path(), error),
    };
    finish(&state, &headers, response)
}

async fn unlink(state: &Identity, ctx: &TenantCtx, id: &str) -> Result<(), ErrorObject> {
    let caller = caller(state, ctx).await?;
    let id = Uuid::parse_str(id).map_err(|_| not_found())?;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let row = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/api"))
            .await
            .map_err(storage)?;
        let row = links::by_id(&mut tx, id).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        row
    };
    let row = row.ok_or_else(not_found)?;
    let own = row.user_id == caller.user_id;
    if !own {
        if !admitted(state, ctx, row.user_id).await? {
            return Err(not_found());
        }
        // A grant holder's link: only that user or a platform admin (spec p1/06 finding 1).
        let holder = match state
            .core
            .principal_at(ctx.id(), row.user_id, crate::core_client::At::Root)
            .await
        {
            Ok(p) => p.tenant_id == ctx.id() && p.platform_admin,
            Err(CoreError::NotFound) => false,
            Err(CoreError::Unavailable(_)) => return Err(unavailable()),
        };
        if holder && !caller.platform_admin {
            return Err(forbidden("Only the user or a platform admin removes this identity"));
        }
    }
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/api"))
        .await
        .map_err(storage)?;
    let lock = sql::lock_user(&mut tx, row.user_id).await.map_err(storage)?;
    if !links::delete(&mut tx, &lock, id).await.map_err(storage)? {
        // A concurrent unlink committed first: the identity is gone either way.
        tx.commit().await.map_err(storage)?;
        return Ok(());
    }
    let now = state.clock.now();
    let listed = session::list(&state.kv, ctx.id(), row.user_id, now)
        .await
        .map_err(storage)?;
    let mut revocations = Revocations::new();
    let mut keys = Vec::new();
    for listed in listed {
        if let Some(found) = listed.value.filter(|s| s.federated_identity == Some(id)) {
            revocations
                .revoke(
                    &state.outbox,
                    &mut tx,
                    &lock,
                    Selector::Session(found.public_sid),
                    Reason::IdentityUnlinked,
                )
                .await
                .map_err(storage)?;
            keys.push(listed.key);
        }
    }
    let mut staged = Staged::new();
    let event = events::federated_identity_unlinked(
        caller.user_id,
        row.user_id,
        id,
        &row.provider,
        u32::try_from(keys.len()).unwrap_or(u32::MAX),
    )
    .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
    .build()
    .map_err(storage)?;
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
    for key in &keys {
        session::purge(&state.kv, &tx, &lock, key).await.map_err(storage)?;
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(storage)?;
    crate::metrics::federated_identities_unlinked(if own { "self" } else { "admin" }, 1);
    if !keys.is_empty() {
        crate::metrics::sessions_ended(Reason::IdentityUnlinked.as_str(), keys.len());
    }
    Ok(())
}
