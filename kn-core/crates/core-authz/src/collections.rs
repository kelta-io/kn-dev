//! Spec p1/07's collection definition routes as the `collection-definitions` resource (spec
//! p2/40 → Non-resource endpoints; kn-protocol `openapi/core/collections.yaml`), under the edge's
//! `/{slug}` prefix:
//!
//! - `POST /api/collection-definitions` (Wizard API contract, C20): a collection, its fields
//!   and its table in one `TenantTx`, all or nothing. The caller needs the `collections`
//!   collection's `writePermission` (spec p1/08 C34: data, checked before the body is parsed):
//!   `403` `Insufficient permissions for create on collections`. The nested writes check the
//!   same rule again in stage 1a ([`crate::records::CollectionPermission`]). The body's
//!   `data.type` must be `collection-definitions` (`409`) without an id (`403`). Answers `201`
//!   with `Location` `/{slug}/api/collection-definitions/<name>`, `data` the definition and,
//!   included by default, its `collections` record and `fields` records.
//! - `GET /api/collection-definitions/{name}` (Schema endpoint contract, R23): the same
//!   resource for any signed-in caller (metadata reads need no permission), `included` only
//!   with `include`; `404` `COLLECTION_NOT_FOUND` when no active collection has that name.
//!
//! The definition's attributes are kn-protocol `collection-schema.v1`'s members (its `fields`
//! array included); its relationships are `collection` (`collections`) and `fieldRecords`
//! (to-many `fields`: `fields` is already an attribute, and a name may not be both).
//!
//! Both verify the caller first ([`crate::Authenticator::signed_in`]: `401`, `404`
//! `TENANT_NOT_FOUND`).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::Operation;
use core_api::body::{Target, resource_object};
use core_metadata::collection_schema::{self, COLLECTION_NOT_FOUND};
use core_metadata::define::{self, RESOURCE_TYPE};
use core_metadata::resource::resource;
use core_metadata::store::Tx;
use core_metadata::{Actor, Request};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_settings::api::RequestHead;
use kn_jsonapi::{Document, Identifier, LinkBuilder, QueryParams, Relationship, Resource};
use serde_json::{Value, json};

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, created, document};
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

/// The `collection-definitions` resource of `schema` (collection-schema.v1), linked to its
/// `collections` record `collection_id` and its `fields` records.
fn definition_resource(
    schema: Value,
    collection_id: &str,
    field_ids: &[String],
    links: &LinkBuilder,
) -> Result<Value, ApiError> {
    let Value::Object(attributes) = schema else {
        return Err(ApiError::internal(&"a collection schema that is not an object"));
    };
    let name = attributes
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Resource::new(RESOURCE_TYPE, name.clone())
        .attributes(attributes)
        .relationship(
            "collection",
            Relationship::to_one(Some(Identifier::new(COLLECTIONS, collection_id))),
        )
        .relationship(
            "fieldRecords",
            Relationship::to_many(field_ids.iter().map(|id| Identifier::new(FIELDS, id.clone())).collect()),
        )
        .self_link(links.path(&[RESOURCE_TYPE, &name]))
        .build()
        .map_err(|e| ApiError::internal(&e))
}

fn id_of(record: &Value) -> String {
    match record.get("id") {
        Some(Value::String(id)) => id.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

/// The relationship paths `include` may name.
fn includes(params: &QueryParams) -> Result<(bool, bool), ApiError> {
    let mut wanted = (false, false);
    for path in params.include().unwrap_or_default() {
        match path {
            "collection" => wanted.0 = true,
            "fieldRecords" => wanted.1 = true,
            other => {
                return Err(ApiError::from(
                    kn_jsonapi::ErrorObject::new(
                        StatusCode::BAD_REQUEST,
                        kn_jsonapi::INVALID_QUERY,
                        format!("Relationship '{other}' cannot be included"),
                    )
                    .with_source(kn_jsonapi::Source::Parameter("include".into())),
                ));
            }
        }
    }
    Ok(wanted)
}

/// `POST /{slug}/api/collection-definitions`.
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
    resource_object(&bytes, Target::Create(RESOURCE_TYPE))?;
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
    let name = defined
        .collection
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let schema = match collection_schema::schema(&mut Tx::Tenant(&mut tx), state.pipeline.registry(), &name).await {
        Ok(Some(schema)) => schema,
        Ok(None) => {
            tx.rollback().await?;
            return Err(ApiError::internal(&"a defined collection has no schema"));
        }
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
    let links = LinkBuilder::new(&slug);
    let internal = |e: kn_jsonapi::DocumentError| ApiError::internal(&e);
    let collection = resource(collections, &defined.collection, &links).map_err(internal)?;
    let included = defined
        .fields
        .iter()
        .map(|f| resource(fields, f, &links))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    let field_ids: Vec<String> = included.iter().map(id_of).collect();
    let data = definition_resource(schema, &id_of(&collection), &field_ids, &links)?;
    let document_ = Document::resource(data).include(std::iter::once(collection).chain(included));
    Ok(created(document_.to_value()))
}

/// `GET /{slug}/api/collection-definitions/{name}`.
pub(crate) async fn definition(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name)): Path<(String, String)>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let (with_collection, with_fields) = includes(&params)?;
    let caller = state.auth.signed_in(&head).await?;
    let registry = state.pipeline.registry();
    let (Some(collections), Some(fields)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    let mut tx = state.db.begin_tenant(&caller.tenant.scope()).await?;
    let read = async {
        let Some(schema) = collection_schema::schema(&mut Tx::Tenant(&mut tx), registry, &name).await? else {
            return Ok(None);
        };
        let collection = core_metadata::store::find_by(&mut Tx::Tenant(&mut tx), collections, "name", &json!(name))
            .await?
            .into_iter()
            .next();
        let id = collection
            .as_ref()
            .and_then(|c| c.get("id").cloned())
            .unwrap_or(Value::Null);
        let rows = core_metadata::store::find_by(&mut Tx::Tenant(&mut tx), fields, "collectionId", &id).await?;
        Ok::<_, core_metadata::WriteError>(Some((schema, collection, rows)))
    }
    .await;
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let Some((schema, collection, rows)) = read else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            format!("Collection not found: {name}"),
        ));
    };
    let links = LinkBuilder::new(&slug);
    let internal = |e: kn_jsonapi::DocumentError| ApiError::internal(&e);
    let collection = collection
        .map(|c| resource(collections, &c, &links))
        .transpose()
        .map_err(internal)?;
    let schema_fields: Vec<&str> = schema
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| f.get("name").and_then(Value::as_str))
        .collect();
    // The active, served fields the schema lists, in its order.
    let field_resources = schema_fields
        .iter()
        .filter_map(|n| rows.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(*n)))
        .map(|r| resource(fields, r, &links))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    let field_ids: Vec<String> = field_resources.iter().map(id_of).collect();
    let collection_id = collection.as_ref().map(id_of).unwrap_or_default();
    let data = definition_resource(schema, &collection_id, &field_ids, &links)?;
    let mut document_ = Document::resource(data);
    if with_collection {
        document_ = document_.include(collection);
    }
    if with_fields {
        document_ = document_.include(field_resources);
    }
    Ok(document(StatusCode::OK, document_.to_value()))
}
