//! `GET I/app-consents`, `GET` and `DELETE I/app-consents/{id}` (kn-dev spec p5/09 C11, C12): the
//! caller's own consents, JSON:API like `I/connected-app-grants`.
//!
//! - The caller is a user's code-flow token (`delivery::commands::code_flow_caller`: a subject,
//!   `amr` `oidc`, no `act`); a PAT, a machine token, an app's user token and a delegated token
//!   are `403`, no caller `401`. Another user's consent, another tenant's or an unknown id is
//!   `404`.
//! - The list is newest first (`-updatedAt`, ties by `-id`), keyset pages on (`updated_at`, `id`):
//!   `page[size]` 1–100 (default 25), `page[after]` (`<updatedAt µs>.<id>`, as `links.next`
//!   carries it). `sort=-updatedAt` is the only sort; `include` is refused by the route's policy;
//!   `fields[app-consents]` is applied. A row whose client the registry does not know is not
//!   listed (nor read, nor withdrawn).
//! - The withdrawal: in one `TenantTx` under the user lock, the row deleted, the user's grants of
//!   that client revoked (`Selector::UserClient`, `consent-withdrawn`), `consent.withdrawn` staged
//!   with the count. `204`; a second delete is `404`.

#![allow(clippy::result_large_err)]

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorObject, Identifier, QueryParams, Relationship, Resource, Source};
use kn_service::RequestId;
use serde_json::{Value, json};
use uuid::Uuid;

use super::audit;
use crate::audit::Staged;
use crate::connected_apps::routes::{DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE, cursor_links};
use crate::core_client::ConnectedApp;
use crate::delivery::commands::{Failure, code_flow_caller};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, consent::Consent};
use crate::web::{AppState, Identity, TenantCtx, api_error, cors, resolve};

/// The resource type.
pub const TYPE: &str = "app-consents";

/// The only sort.
const SORT: &str = "-updatedAt";

fn error(status: StatusCode, code: &str, detail: &str) -> ErrorObject {
    ErrorObject::new(status, code, detail)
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

fn not_found() -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found")
}

fn internal() -> ErrorObject {
    error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error")
}

fn parameter_error(detail: &str, parameter: &str) -> ErrorObject {
    error(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// The caller's user id: a user's code-flow token only (C11).
fn caller(ctx: &TenantCtx) -> Result<Uuid, ErrorObject> {
    code_flow_caller(&ctx.assertion).map_err(Failure::object)?;
    ctx.assertion.subject.ok_or_else(|| Failure::Unauthorized.object())
}

/// The cursor text of a row: `<updatedAt µs>.<id>`.
fn cursor_text(row: &Consent) -> String {
    format!("{}.{}", row.updated_at.as_microsecond(), row.id)
}

fn cursor_of(text: &str) -> Option<(Timestamp, Uuid)> {
    let (micros, id) = text.split_once('.')?;
    let at = Timestamp::from_microsecond(micros.parse().ok()?).ok()?;
    Some((at, Uuid::parse_str(id).ok()?))
}

/// `page[size]` 1–100 (default 25) and `page[after]`, if any.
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

/// `fields[app-consents]`: the members to serve, or every member.
fn fields_of(params: &QueryParams) -> Option<BTreeSet<String>> {
    params
        .fields()
        .get(TYPE)
        .map(|set| set.iter().map(|s| (*s).to_owned()).collect())
}

/// Whose a consent row is: a connected app the registry knows, or a URL client (kn-dev spec
/// p8/07 C12: listed although no registry knows it).
enum Owner {
    App(std::sync::Arc<ConnectedApp>),
    Url { name: String, host: String },
}

impl Owner {
    fn name(&self) -> String {
        match self {
            Self::App(app) => app.display_name.clone().unwrap_or_else(|| app.name.clone()),
            Self::Url { name, .. } => name.clone(),
        }
    }

    fn audit(&self) -> (audit::Subject, String) {
        match self {
            Self::App(app) => (audit::Subject::App(app.app_id), app.name.clone()),
            Self::Url { name, host } => (audit::Subject::Url { host: host.clone() }, name.clone()),
        }
    }
}

/// The owner of `row` in `tenant`, `None` when it is neither (C11: not listed, read or withdrawn).
fn owner_of(state: &Identity, tenant: Uuid, row: &Consent) -> Option<Owner> {
    if crate::clients::url::is_url_client(&row.client_id) {
        let host = crate::clients::url::shape(&row.client_id)?;
        let name = row.client_name.clone().unwrap_or_else(|| host.clone());
        return Some(Owner::Url { name, host });
    }
    state
        .connected_apps
        .app_by_client(tenant, &row.client_id)
        .map(Owner::App)
}

fn resource(ctx: &TenantCtx, row: &Consent, owner: &Owner, fields: Option<&BTreeSet<String>>) -> Resource {
    let wanted = |name: &str| fields.is_none_or(|f| f.contains(name));
    let mut resource = Resource::new(TYPE, row.id.to_string());
    let client_name = match owner {
        Owner::Url { name, .. } => Value::String(name.clone()),
        Owner::App(_) => Value::Null,
    };
    let attributes: [(&str, Value); 7] = [
        ("clientId", Value::String(row.client_id.clone())),
        ("appName", Value::String(owner.name())),
        ("clientName", client_name),
        ("resources", json!(row.resources)),
        ("scopes", json!(row.scopes)),
        ("grantedAt", Value::String(row.granted_at.to_string())),
        ("updatedAt", Value::String(row.updated_at.to_string())),
    ];
    for (key, value) in attributes {
        if wanted(key) {
            resource = resource.attribute(key, value);
        }
    }
    if wanted("connectedApp") {
        let linked = match owner {
            Owner::App(app) => Some(Identifier::new("connected-apps", app.app_id.to_string())),
            Owner::Url { .. } => None,
        };
        resource = resource.relationship("connectedApp", Relationship::to_one(linked));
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

/// `GET I/app-consents` (C11).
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
        let user = caller(&ctx)?;
        if params.sort().is_some_and(|s| s != SORT) {
            return Err(parameter_error("The only sort is -updatedAt", "sort"));
        }
        let (after, size) = page_of(&params)?;
        let fields = fields_of(&params);
        let tenant = ctx.id();
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:consent/api"))
            .await
            .map_err(storage)?;
        // One row more than the page tells whether there is a next page.
        let mut rows = sql::consent::page_of(&mut tx, user, after, i64::try_from(size + 1).unwrap_or(i64::MAX))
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
                let owner = owner_of(&state, tenant, row)?;
                Some(resource(&ctx, row, &owner, fields.as_ref()).build())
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

/// `GET I/app-consents/{id}` (C11).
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
        let user = caller(&ctx)?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:consent/api"))
            .await
            .map_err(storage)?;
        let row = sql::consent::by_id(&mut tx, id).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let row = row.filter(|r| r.user_id == user).ok_or_else(not_found)?;
        let owner = owner_of(&state, ctx.id(), &row).ok_or_else(not_found)?;
        let fields = fields_of(&params);
        let built = resource(&ctx, &row, &owner, fields.as_ref())
            .build()
            .map_err(|_| internal())?;
        Ok(Document::resource(built).render(StatusCode::OK).into_response())
    }
    .await;
    finish(&state, &headers, render(&request_id, uri.path(), answer))
}

/// `DELETE I/app-consents/{id}` (C12): the withdrawal.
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
    let answer = withdraw(&state, &ctx, &id)
        .await
        .map(|()| StatusCode::NO_CONTENT.into_response());
    finish(&state, &headers, render(&request_id, uri.path(), answer))
}

async fn withdraw(state: &Identity, ctx: &TenantCtx, id: &str) -> Result<(), ErrorObject> {
    let user = caller(ctx)?;
    let id = Uuid::parse_str(id).map_err(|_| not_found())?;
    let tenant = ctx.id();
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:consent/api"))
        .await
        .map_err(storage)?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(storage)?;
    // The row is read under the lock: a row the registry does not know is not the user's to
    // withdraw (the reconcile deletes it).
    let row = sql::consent::by_id(&mut tx, id)
        .await
        .map_err(storage)?
        .filter(|r| r.user_id == user)
        .ok_or_else(not_found)?;
    let owner = owner_of(state, tenant, &row).ok_or_else(not_found)?;
    let Some(row) = sql::consent::delete(&mut tx, &lock, id).await.map_err(storage)? else {
        return Err(not_found());
    };
    let mut revocations = Revocations::new();
    let revoked = revocations
        .revoke(
            &state.outbox,
            &mut tx,
            &lock,
            Selector::UserClient(&row.client_id),
            Reason::ConsentWithdrawn,
        )
        .await
        .map_err(storage)?;
    let mut staged = Staged::new();
    audit::withdrawn(
        &state.audit,
        &mut tx,
        &mut staged,
        ctx,
        owner.audit(),
        &row.client_id,
        user,
        &row.scopes,
        &row.resources,
        u64::try_from(revoked).unwrap_or(u64::MAX),
    )
    .await
    .map_err(storage)?;
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(storage)?;
    tracing::info!(
        target: "security",
        action = "consent.withdrawn",
        tenant_id = %tenant,
        user_id = %user,
        client_id = %crate::clients::url::log_id(&row.client_id),
        grants = revoked,
        "consent withdrawn"
    );
    if revoked > 0 {
        crate::metrics::connected_app_revocation(Reason::ConsentWithdrawn.as_str());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// C11: the cursor is the row's `<updatedAt µs>.<id>` and reads back.
    #[test]
    fn cursor_round_trips() {
        let row = Consent {
            id: Uuid::now_v7(),
            user_id: Uuid::now_v7(),
            client_id: "kca_x".into(),
            scopes: vec!["openid".into()],
            resources: Vec::new(),
            client_name: None,
            granted_at: Timestamp::from_microsecond(1_700_000_000_000_001).unwrap(),
            updated_at: Timestamp::from_microsecond(1_700_000_000_000_002).unwrap(),
        };
        assert_eq!(cursor_of(&cursor_text(&row)), Some((row.updated_at, row.id)));
        assert_eq!(cursor_of("nope"), None);
        assert_eq!(cursor_of("1.not-a-uuid"), None);
    }
}
