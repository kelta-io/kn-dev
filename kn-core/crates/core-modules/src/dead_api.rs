//! Replay and discard of a module delivery's dead letter through the API (kn-dev spec p4/05 C18):
//! `POST /{slug}/api/tenant-module-dead-letter-replays` (a created replay, not stored: `201` with
//! `deliveryId`, no `Location`) and `DELETE /{slug}/api/tenant-module-dead-letters/{id}` (`204`).
//! Both need `MANAGE_MODULES`; a personal access token may. Unknown, another tenant's and a row of
//! a consumer that is not an install are `404 NOT_FOUND`; a replay for an install that is not
//! `active` is `409 MODULE_NOT_ACTIVE` and keeps the row. Each audits
//! `tenant-module.dead-letter-replayed` or `.dead-letter-discarded` in the same transaction.
//!
//! The rows' `GET` routes stay the generic record routes of the read-only collection
//! `tenant-module-dead-letters`; this module answers the item path's `GET` through them, since
//! the item path is its own.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::routes::NONE;
use core_authz::error::{ApiError, document, enveloped};
use core_authz::package_apply;
use core_metadata::Actor;
use kn_service::{RequestId, Routes};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use crate::api::{self as versions, MANAGE_MODULES, ModulesState};
use crate::dead::{self, DeadError, DeadLetter};
use crate::health_api::related;
use crate::installs::store;
use crate::status::Status;

/// The resource type of a dead letter.
pub const DEAD_LETTERS: &str = "tenant-module-dead-letters";

/// The resource type of a replay.
pub const REPLAYS: &str = "tenant-module-dead-letter-replays";

/// The replay route.
pub const REPLAYS_PATH: &str = "/{slug}/api/tenant-module-dead-letter-replays";

/// The dead letter's item route.
pub const ITEM_PATH: &str = "/{slug}/api/tenant-module-dead-letters/{id}";

const REFUSAL: &str = "Replaying or discarding a dead letter needs MANAGE_MODULES";

/// Adds the routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes
        .post_api(REPLAYS_PATH, &NONE, enveloped(replay_route))
        .get_api(ITEM_PATH, &core_api::routes::GET, get_route)
        .delete_api(ITEM_PATH, &NONE, enveloped(discard_route))
}

/// The audit details of both entries.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    module_id: String,
    version: String,
    subscription: String,
    event_type: String,
    event_id: Option<Uuid>,
}

fn not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Dead letter '{id}' not found"))
}

fn refused(error: DeadError, id: &str) -> ApiError {
    match error {
        DeadError::NotFound => not_found(id),
        other => versions::internal(&other),
    }
}

async fn get_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    core_api::records::get(
        State(state.records.clone()),
        request_id,
        head,
        Path((slug, DEAD_LETTERS.to_owned(), id)),
    )
    .await
}

/// The signed-in caller, when it holds `MANAGE_MODULES`.
async fn manager(state: &ModulesState, head: &core_settings::api::RequestHead) -> Result<core_authz::Caller, ApiError> {
    let caller = package_apply::signed_in(&state.authz, head).await?;
    if caller.principal.user_type == "PORTAL" || !caller.principal.has(MANAGE_MODULES) {
        return Err(ApiError::forbidden(REFUSAL));
    }
    Ok(caller)
}

enum Act {
    Replay,
    Discard,
}

impl Act {
    fn audit(&self) -> &'static str {
        match self {
            Self::Replay => "tenant-module.dead-letter-replayed",
            Self::Discard => "tenant-module.dead-letter-discarded",
        }
    }
}

/// Replays or discards `raw` for `caller`; the replay's delivery id.
async fn act(
    state: &ModulesState,
    caller: &core_authz::Caller,
    request_id: &RequestId,
    raw: &str,
    act: Act,
) -> Result<Option<Uuid>, ApiError> {
    let id = state
        .records
        .stored_id(DEAD_LETTERS, raw)
        .or_else(|| Uuid::try_parse(raw).ok())
        .ok_or_else(|| not_found(raw))?;
    let mut tx = state
        .db()
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-modules:dead_api"),
        )
        .await?;
    let Some((letter, ..)) = dead::find(&mut tx, id).await? else {
        return Err(not_found(raw));
    };
    let install = store::get(&mut tx, letter.install, false)
        .await?
        .ok_or_else(|| not_found(raw))?;
    let mut pending = Vec::new();
    let (letter, delivery): (DeadLetter, Option<Uuid>) = match act {
        Act::Replay => {
            if install.status != Status::Active.as_str() {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "MODULE_NOT_ACTIVE",
                    "The module install is not active; enable it to replay its dead letters",
                ));
            }
            let replayed = dead::replay(&mut tx, state.emitter.outbox(), id)
                .await
                .map_err(|e| refused(e, raw))?;
            pending.push(replayed.receipt);
            (replayed.letter, Some(replayed.delivery_id))
        }
        Act::Discard => (dead::discard(&mut tx, id).await.map_err(|e| refused(e, raw))?, None),
    };
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let details = Details {
        module_id: install.module_id.clone(),
        version: install.version.clone(),
        subscription: letter.subscription.clone(),
        event_type: letter.event_type.clone(),
        event_id: letter.event_id,
    };
    let target = Some(kn_audit::Target::new(
        "tenant-module",
        install.id.to_string(),
        Some(format!("{}@{}", install.module_id, install.version)),
    ));
    let receipt = versions::tenant_audit(
        state,
        &mut tx,
        (&actor, caller.client.as_ref()),
        request_id,
        act.audit(),
        target,
        &details,
    )
    .await?;
    pending.push(receipt);
    versions::commit_tenant(state, tx, pending).await?;
    tracing::info!(
        target: "security",
        action = act.audit(),
        dead_letter = %letter.id,
        install = %letter.install,
        "module dead letter {}",
        if delivery.is_some() { "replayed" } else { "discarded" }
    );
    Ok(delivery)
}

/// `POST /{slug}/api/tenant-module-dead-letter-replays`.
async fn replay_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = manager(&state, &head).await?;
    let raw = related(&bytes, REPLAYS, "deadLetter", DEAD_LETTERS)?;
    let delivery = act(&state, &caller, &request_id, &raw, Act::Replay).await?;
    Ok(document(
        StatusCode::CREATED,
        json!({"data": {
            "type": REPLAYS,
            "id": Uuid::now_v7(),
            "attributes": {"deliveryId": delivery},
            "relationships": {"deadLetter": {"data": {"type": DEAD_LETTERS, "id": raw}}},
        }}),
    ))
}

/// `DELETE /{slug}/api/tenant-module-dead-letters/{id}`.
async fn discard_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = manager(&state, &head).await?;
    act(&state, &caller, &request_id, &id, Act::Discard).await?;
    Ok(axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT))
}
