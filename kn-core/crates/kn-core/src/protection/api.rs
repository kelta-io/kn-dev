//! The data-key admin API (spec p10/18 R26-R32): `GET /{slug}/api/admin/data-keys[/{id}]`, the
//! read-only collection of the URL tenant's data keys, and `/{slug}/api/admin/data-key-actions`,
//! the log collection whose `POST` runs an action (`revoke`, `restore`, `rotate`, `destroy`,
//! `rewrap-keys`) and answers `201` with the finished row. **Security path** (spec p10/18 R43).
//!
//! - A platform admin on a signed-in session only (R31): core refuses a PAT, a delegated, a
//!   service or an app token with `403` after the edge's `session-only` policy refused it too.
//!   The routes are `root-only` (spec p9/04) and agent tier `never`.
//! - Thin wrappers over [`DbDirectory`]'s methods: the action's state change and its audit entry
//!   commit together there (R34); this module adds the log row, the refusal codes and the
//!   documents. `destroy` asks [`super::keys_in_use`] first (R26).
//! - No key byte, wrapped value or context is ever read here: the views carry ids, states,
//!   dates, counts and the `kekRef`.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_authz::Caller;
use core_authz::error::{ApiError, created, document};
use core_catalogs::FieldTypeCatalog;
use core_protection::{DekId, FieldKeys, Owner, PURPOSES};
use core_settings::api::RequestHead;
use kn_db::Db;
use kn_jsonapi::{LinkBuilder, QueryParams, page_meta};
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::keys::{ACTING, Acting, ActionError, ActionRow, DbDirectory, KeyView};

/// The resource type of a data key.
pub const KEYS: &str = "data-keys";
/// The resource type of an action's log row.
pub const ACTIONS: &str = "data-key-actions";
/// The collection of keys (R32).
pub const KEYS_PATH: &str = "/{slug}/api/admin/data-keys";
/// See [`KEYS_PATH`].
pub const KEY_PATH: &str = "/{slug}/api/admin/data-keys/{id}";
/// The actions log (R28).
pub const ACTIONS_PATH: &str = "/{slug}/api/admin/data-key-actions";
/// See [`ACTIONS_PATH`].
pub const ACTION_PATH: &str = "/{slug}/api/admin/data-key-actions/{id}";

/// The detail of a PAT, a service token or a missing `amr` (R31).
pub const SESSION_REQUIRED: &str = "Data key actions need a signed-in session";

/// The actions (R28).
const ACTION_NAMES: [&str; 5] = ["revoke", "restore", "rotate", "destroy", "rewrap-keys"];

/// The state of the data-key routes.
#[derive(Clone)]
pub struct DataKeysState {
    authz: core_authz::AuthzState,
    settings: Settings,
    /// `serve`'s directory; a test service has none and answers `503 KEY_UNAVAILABLE`.
    directory: Option<Arc<DbDirectory>>,
    db: Db,
    catalog: Arc<FieldTypeCatalog>,
    keys: Arc<FieldKeys>,
}

impl DataKeysState {
    /// The state over `directory`.
    pub fn new(
        authz: core_authz::AuthzState,
        settings: Settings,
        directory: Option<Arc<DbDirectory>>,
        db: Db,
        catalog: Arc<FieldTypeCatalog>,
        keys: Arc<FieldKeys>,
    ) -> Self {
        Self {
            authz,
            settings,
            directory,
            db,
            catalog,
            keys,
        }
    }
}

impl std::fmt::Debug for DataKeysState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataKeysState").finish_non_exhaustive()
    }
}

/// Adds the routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    DataKeysState: axum::extract::FromRef<S>,
{
    routes
        .get_api(
            KEYS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(list_keys),
        )
        .get_api(
            KEY_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(get_key),
        )
        .get_api(
            ACTIONS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(list_actions),
        )
        .post_api(
            ACTIONS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(create_action),
        )
        .get_api(
            ACTION_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(get_action),
        )
}

/// A platform admin on a session (R31).
async fn admin(state: &DataKeysState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.authz.platform_admin(head).await?;
    if caller.amr != Some(Amr::Oidc) {
        return Err(ApiError::forbidden(SESSION_REQUIRED));
    }
    Ok(caller)
}

fn directory(state: &DataKeysState) -> Result<&Arc<DbDirectory>, ApiError> {
    state.directory.as_ref().ok_or_else(unavailable)
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "KEY_UNAVAILABLE",
        "The encryption key service did not answer; nothing was written",
    )
    .with_retry_after(5)
}

fn instant(micros: Option<i64>) -> Value {
    micros
        .and_then(|m| jiff::Timestamp::from_microsecond(m).ok())
        .map_or(Value::Null, |t| Value::String(t.to_string()))
}

fn key_resource(view: &KeyView, ttl: u64, links: &LinkBuilder) -> Value {
    let id = view.id.0.to_string();
    json!({
        "type": KEYS,
        "id": id,
        "attributes": {
            "purpose": view.purpose,
            "state": view.state,
            "provider": view.provider,
            "kekRef": view.kek_ref,
            "createdAt": instant(view.created_at),
            "activatedAt": instant(view.activated_at),
            "revokedAt": instant(view.revoked_at),
            "destroyAfter": instant(view.destroy_after),
            "sealCount": view.seal_count,
            "cacheTtlSeconds": ttl,
        },
        "links": { "self": links.path(&["admin", KEYS, &id]) },
    })
}

fn action_resource(row: &ActionRow, links: &LinkBuilder) -> Value {
    let id = row.id.to_string();
    json!({
        "type": ACTIONS,
        "id": id,
        "attributes": {
            "action": row.action,
            "purpose": row.purpose,
            "tenant": row.tenant.to_string(),
            "status": row.status,
            "errorCode": row.error_code,
            "detail": row.detail,
            "keysChanged": row.keys_changed,
            "actor": row.actor.map(|a| a.to_string()),
            "createdAt": instant(Some(row.created_at)),
        },
        "links": { "self": links.path(&["admin", ACTIONS, &id]) },
    })
}

fn invalid_filter(name: &str, filter: &str) -> ApiError {
    ApiError::from(
        kn_jsonapi::ErrorObject::new(
            StatusCode::BAD_REQUEST,
            kn_jsonapi::INVALID_QUERY,
            format!("Only filter[{name}] is supported"),
        )
        .with_source(kn_jsonapi::Source::Parameter(format!("filter{filter}"))),
    )
}

fn paged(
    links: &LinkBuilder,
    resource: &str,
    query: &QueryParams,
    page: &core_authz::api::Page,
    total: u64,
    data: Vec<Value>,
) -> Response {
    let pages = total.div_ceil(page.size.max(1));
    let path = links.path(&["admin", resource]);
    let page_links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": page_links,
        }),
    )
}

fn page_of(state: &DataKeysState, query: &QueryParams) -> core_authz::api::Page {
    let platform = state.settings.platform();
    core_authz::api::page(
        query,
        platform.u64_or(core_authz::api::PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(core_authz::api::PAGE_SIZE_MAX, 200),
    )
}

fn slice<T: Clone>(rows: &[T], page: &core_authz::api::Page) -> Vec<T> {
    let offset = usize::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(usize::MAX);
    let size = usize::try_from(page.size).unwrap_or(usize::MAX);
    rows.iter().skip(offset).take(size).cloned().collect()
}

/// `GET /{slug}/api/admin/data-keys`: the URL tenant's keys, filtered by `purpose` and `state`.
async fn list_keys(
    State(state): State<DataKeysState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let (mut purpose, mut key_state) = (None, None);
    for (filter, value) in query.filters() {
        match filter {
            "[purpose]" | "[purpose][eq]" => purpose = Some(value.to_owned()),
            "[state]" | "[state][eq]" => key_state = Some(value.to_owned()),
            _ => return Err(invalid_filter("purpose] or filter[state", filter)),
        }
    }
    let caller = admin(&state, &head).await?;
    let directory = directory(&state)?;
    let mut views = directory
        .views(caller.tenant.id.as_uuid())
        .await
        .map_err(|_| unavailable())?;
    views.retain(|v| {
        purpose.as_deref().is_none_or(|p| v.purpose == p) && key_state.as_deref().is_none_or(|s| v.state == s)
    });
    let page = page_of(&state, &query);
    let ttl = directory.cache_ttl_seconds();
    let links = LinkBuilder::new(&slug);
    let total = views.len() as u64;
    let data = slice(&views, &page)
        .iter()
        .map(|view| key_resource(view, ttl, &links))
        .collect();
    Ok(paged(&links, KEYS, &query, &page, total, data))
}

/// `GET /{slug}/api/admin/data-keys/{id}`.
async fn get_key(
    State(state): State<DataKeysState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let directory = directory(&state)?;
    let missing = || ApiError::not_found(format!("Data key '{id}' not found"));
    let uuid = Uuid::try_parse(&id).map_err(|_| missing())?;
    let views = directory
        .views(caller.tenant.id.as_uuid())
        .await
        .map_err(|_| unavailable())?;
    let view = views.iter().find(|v| v.id.0 == uuid).ok_or_else(missing)?;
    let resource = key_resource(view, directory.cache_ttl_seconds(), &LinkBuilder::new(&slug));
    Ok(document(StatusCode::OK, json!({ "data": resource })))
}

/// `GET /{slug}/api/admin/data-key-actions`: the URL tenant's actions log, newest first.
async fn list_actions(
    State(state): State<DataKeysState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    if let Some((filter, _)) = query.filters().next() {
        return Err(invalid_filter("(none)", filter));
    }
    let caller = admin(&state, &head).await?;
    let rows = directory(&state)?
        .actions(caller.tenant.id.as_uuid())
        .await
        .map_err(|_| unavailable())?;
    let page = page_of(&state, &query);
    let links = LinkBuilder::new(&slug);
    let total = rows.len() as u64;
    let data = slice(&rows, &page)
        .iter()
        .map(|row| action_resource(row, &links))
        .collect();
    Ok(paged(&links, ACTIONS, &query, &page, total, data))
}

/// `GET /{slug}/api/admin/data-key-actions/{id}`.
async fn get_action(
    State(state): State<DataKeysState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let missing = || ApiError::not_found(format!("Data key action '{id}' not found"));
    let uuid = Uuid::try_parse(&id).map_err(|_| missing())?;
    let rows = directory(&state)?
        .actions(caller.tenant.id.as_uuid())
        .await
        .map_err(|_| unavailable())?;
    let row = rows.iter().find(|r| r.id == uuid).ok_or_else(missing)?;
    Ok(document(
        StatusCode::OK,
        json!({ "data": action_resource(row, &LinkBuilder::new(&slug)) }),
    ))
}

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail.to_owned(), pointer)
}

/// What a `POST` asks for: `action`, the optional `purpose` and, for `destroy`, `confirmDekIds`.
struct Input {
    action: &'static str,
    purpose: Option<String>,
    confirm: Vec<DekId>,
}

fn input(bytes: &[u8]) -> Result<Input, ApiError> {
    let document: Value =
        serde_json::from_slice(bytes).map_err(|_| malformed("/data", "Malformed data-key-actions document"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data", "Malformed data-key-actions document"))?;
    if data.get("type").and_then(Value::as_str) != Some(ACTIONS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource type must be data-key-actions",
            "/data/type",
        ));
    }
    if data.contains_key("id") {
        return Err(ApiError::at(
            StatusCode::FORBIDDEN,
            "CLIENT_ID_UNSUPPORTED",
            "An action's id is assigned by the server",
            "/data/id",
        ));
    }
    let empty = Map::new();
    let attributes = match data.get("attributes") {
        None => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err(malformed("/data/attributes", "attributes must be an object")),
    };
    if let Some(unknown) = attributes
        .keys()
        .find(|name| !matches!(name.as_str(), "action" | "purpose" | "confirmDekIds"))
    {
        return Err(malformed(
            &format!("/data/attributes/{unknown}"),
            "Only action, purpose and confirmDekIds are accepted",
        ));
    }
    let action = attributes
        .get("action")
        .and_then(Value::as_str)
        .and_then(|name| ACTION_NAMES.iter().find(|candidate| **candidate == name).copied())
        .ok_or_else(|| {
            malformed(
                "/data/attributes/action",
                "action must be revoke, restore, rotate, destroy or rewrap-keys",
            )
        })?;
    let purpose = match attributes.get("purpose") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) if PURPOSES.contains(&name.as_str()) => Some(name.clone()),
        Some(_) => return Err(malformed("/data/attributes/purpose", "purpose is not a key purpose")),
    };
    let confirm = match attributes.get("confirmDekIds") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(ids)) if ids.len() <= 64 => ids
            .iter()
            .map(|id| id.as_str().and_then(|text| Uuid::try_parse(text).ok()).map(DekId))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| malformed("/data/attributes/confirmDekIds", "confirmDekIds must be ids"))?,
        Some(_) => {
            return Err(malformed(
                "/data/attributes/confirmDekIds",
                "confirmDekIds must be an array of at most 64 ids",
            ));
        }
    };
    if action == "destroy" && purpose.is_some() {
        return Err(malformed(
            "/data/attributes/purpose",
            "destroy names its keys by confirmDekIds, not a purpose",
        ));
    }
    Ok(Input {
        action,
        purpose,
        confirm,
    })
}

/// The refusal as the contract names it (R26-R30): the code, the status and a static detail.
fn refusal(error: &ActionError) -> ApiError {
    let (status, code, detail) = match error {
        ActionError::ConfirmationMismatch => (
            StatusCode::CONFLICT,
            "CONFIRMATION_MISMATCH",
            "The confirmation does not match the keys to destroy",
        ),
        ActionError::TooSoon(_) => (
            StatusCode::CONFLICT,
            "CONFIRMATION_MISMATCH",
            "The keys were revoked too recently to destroy",
        ),
        ActionError::InUse => (
            StatusCode::CONFLICT,
            "DATA_KEY_IN_USE",
            "A value is still sealed under this data key",
        ),
        ActionError::Destroyed => (StatusCode::CONFLICT, "DATA_KEY_DESTROYED", "The data key was destroyed"),
        ActionError::ProviderRefuses => (
            StatusCode::CONFLICT,
            "KEY_PROVIDER_REFUSES",
            "The key provider no longer allows this key-encryption key",
        ),
        ActionError::State(_) => (
            StatusCode::CONFLICT,
            "CONFLICT",
            "The data keys are not in a state this action applies to",
        ),
        ActionError::Unavailable => return unavailable(),
    };
    ApiError::new(status, code, detail)
}

/// The error code a log row records for `error`.
fn code_of(error: &ActionError) -> &'static str {
    match error {
        ActionError::ConfirmationMismatch | ActionError::TooSoon(_) => "CONFIRMATION_MISMATCH",
        ActionError::InUse => "DATA_KEY_IN_USE",
        ActionError::Destroyed => "DATA_KEY_DESTROYED",
        ActionError::ProviderRefuses => "KEY_PROVIDER_REFUSES",
        ActionError::State(_) => "CONFLICT",
        ActionError::Unavailable => "KEY_UNAVAILABLE",
    }
}

/// `POST /{slug}/api/admin/data-key-actions` (R27, R28, R30): runs the action, logs it and
/// answers `201` with the finished row. A refusal is its `409` (or `503`), logged `FAILED`.
async fn create_action(
    State(state): State<DataKeysState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let directory = directory(&state)?;
    let Input {
        action,
        purpose,
        confirm,
    } = input(&bytes)?;
    let tenant = caller.tenant.id.as_uuid();
    let owner = Owner::Tenant(tenant);
    let acting = Acting {
        admin: Some((caller.principal.tenant_id.as_uuid(), caller.principal.user_id)),
        correlation: Some(request_id.as_str().to_owned()),
    };
    let result = ACTING
        .scope(
            acting,
            run(&state, directory, owner, tenant, action, purpose.as_deref(), &confirm),
        )
        .await;
    let (status, code, changed, detail) = match &result {
        Ok(changed) => (
            "DONE",
            None,
            *changed,
            (action == "destroy").then_some("irreversible: every value sealed under these keys is unrecoverable"),
        ),
        Err(error) => ("FAILED", Some(code_of(error)), 0, None),
    };
    tracing::warn!(target: "security", action, tenant = %tenant, status, code, changed, "a data key action ran");
    let row = directory
        .log_action(
            tenant,
            action,
            purpose.as_deref(),
            status,
            code,
            changed,
            Some(caller.principal.user_id),
            detail,
        )
        .await
        .map_err(|_| unavailable())?;
    match result {
        Ok(_) => Ok(created(
            json!({ "data": action_resource(&row, &LinkBuilder::new(&slug)) }),
        )),
        Err(error) => Err(refusal(&error)),
    }
}

/// The action itself: the number of keys it changed.
async fn run(
    state: &DataKeysState,
    directory: &DbDirectory,
    owner: Owner,
    tenant: Uuid,
    action: &str,
    purpose: Option<&str>,
    confirm: &[DekId],
) -> Result<u32, ActionError> {
    let count = |ids: Vec<DekId>| u32::try_from(ids.len()).unwrap_or(u32::MAX);
    match action {
        "revoke" => directory.revoke_purpose(owner, purpose).await.map(count),
        "restore" => {
            directory.check_provider(owner).await?;
            let restored = directory.restore_purpose(owner, purpose).await?;
            if restored.is_empty() {
                // A tenant whose keys were all destroyed has nothing to restore, and says why.
                let rows = directory.rows(owner).await?;
                if !rows.is_empty() && rows.iter().all(|r| r.state == core_protection::DekState::Destroyed) {
                    return Err(ActionError::Destroyed);
                }
            }
            Ok(count(restored))
        }
        "rotate" => {
            let purposes: Vec<&str> = purpose.map_or_else(|| PURPOSES.to_vec(), |p| vec![p]);
            let held = directory.rows(owner).await?;
            let mut changed = 0;
            for purpose in purposes {
                if held.iter().any(|row| row.purpose == purpose) {
                    directory.rotate(owner, purpose).await?;
                    changed += 1;
                }
            }
            Ok(changed)
        }
        "destroy" => {
            // R26: a key with a row still sealed under it is in use.
            let in_use = super::keys_in_use(&state.db, &state.catalog, &state.keys, tenant, confirm)
                .await
                .map_err(|_| ActionError::Unavailable)?;
            directory.destroy(owner, confirm, &in_use).await.map(count)
        }
        _ => directory.rewrap_keys(owner).await,
    }
}
