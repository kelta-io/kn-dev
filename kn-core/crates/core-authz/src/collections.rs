//! Spec p1/07's collection definition routes (kn-protocol `openapi/core/collections.yaml`), under
//! the edge's `/{slug}` prefix:
//!
//! - `POST /api/collections/_define` (Wizard API contract, C20): a collection, its fields and
//!   its table in one `TenantTx`, all or nothing. The caller needs the `collections`
//!   collection's `writePermission` (spec p1/08 C34: data, checked before the body is parsed):
//!   `403` `Insufficient permissions for create on collections`. The nested writes check the
//!   same rule again in stage 1a ([`crate::records::CollectionPermission`]). Answers `201` with
//!   `Location`, `data` (the `collections` resource) and `included` (its `fields` resources in
//!   field order, audit fields first).
//! - `GET /api/collections/{name}/schema` (Schema endpoint contract, R23): today's plain-JSON
//!   shape for any signed-in caller (metadata reads need no permission); `404`
//!   `COLLECTION_NOT_FOUND` when no active collection has that name.
//!
//! Both verify the caller first ([`crate::Authenticator::signed_in`]: `401`, `404`
//! `TENANT_NOT_FOUND`).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::Operation;
use core_metadata::collection_schema::{self, COLLECTION_NOT_FOUND};
use core_metadata::define;
use core_metadata::resource::resource;
use core_metadata::store::Tx;
use core_metadata::{Actor, Request};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_settings::api::RequestHead;
use serde_json::{Value, json};

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document, json};
use crate::records::{admits, forbidden_detail, needed};

/// The detail of a body that is not JSON (spec p1/08 R20).
pub const NOT_JSON: &str = "Request body is missing or could not be parsed as JSON";

/// Whether `caller` may define collections: the `collections` collection's `writePermission`
/// (spec p1/08 C34).
pub fn may_define(collections: &Collection, caller: &Caller) -> bool {
    admits(needed(collections, Operation::Create), |name| {
        caller.principal.has(name)
    })
}

/// `POST /{slug}/api/collections/_define`.
pub(crate) async fn define(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let Some(collections) = state.pipeline.registry().get(COLLECTIONS) else {
        return Err(ApiError::internal(&"the collections collection is missing"));
    };
    if !may_define(collections, &caller) {
        return Err(ApiError::forbidden(&forbidden_detail("create", COLLECTIONS)));
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| ApiError::invalid(NOT_JSON))?;
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
    };
    let request = Request {
        actor: &actor,
        correlation_id: None,
    };
    let mut tx = state.db.begin_tenant(&caller.tenant.scope()).await?;
    let defined = match define::define(&state.pipeline, &mut Tx::Tenant(&mut tx), &request, &body).await {
        Ok(defined) => defined,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, defined.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    // The writing pod serves the new definition at once; other pods apply the broadcast.
    state.echo(&receipts).await;

    let registry = state.pipeline.registry();
    let (Some(collections), Some(fields)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    let data = resource(collections, &defined.collection);
    let included: Vec<Value> = defined.fields.iter().map(|f| resource(fields, f)).collect();
    let id = data["id"].as_str().unwrap_or_default().to_owned();
    let mut response = document(StatusCode::CREATED, json!({ "data": data, "included": included }));
    let location =
        HeaderValue::from_str(&format!("/{slug}/api/collections/{id}")).map_err(|e| ApiError::internal(&e))?;
    response.headers_mut().insert(header::LOCATION, location);
    Ok(response)
}

/// `GET /{slug}/api/collections/{name}/schema`.
pub(crate) async fn schema(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let mut tx = state.db.begin_tenant(&caller.tenant.scope()).await?;
    let read = match collection_schema::schema(&mut Tx::Tenant(&mut tx), state.pipeline.registry(), &name).await {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    match read {
        Some(schema) => Ok(json(StatusCode::OK, schema)),
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            format!("Collection not found: {name}"),
        )),
    }
}
