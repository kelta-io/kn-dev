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
//! - `GET /api/collection-definitions` (spec p2/10 K5): every active collection's resource,
//!   sorted by name (`sort` `name` or `-name`), paged (default 100, at most 1000),
//!   `filter[name]` (`[eq]`, `[in]`), `fields[collection-definitions]`, `include`.
//!
//! Each resource carries `schema` and `schemaHash` (spec p2/10 K1: the generator's JSON Schema
//! of the collection and the SHA-256 of its canonical form), which `@kn/sdk` generates record
//! types from.
//!
//! The definition's attributes are kn-protocol `collection-schema.v1`'s members (its `fields`
//! array included); its relationships are `collection` (`collections`) and `fieldRecords`
//! (to-many `fields`: `fields` is already an attribute, and a name may not be both).
//!
//! Both verify the caller first ([`crate::Authenticator::signed_in`]: `401`, `404`
//! `TENANT_NOT_FOUND`).

use std::collections::BTreeSet;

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
use kn_jsonapi::{Document, Identifier, LinkBuilder, QueryParams, Relationship, Resource, page_meta};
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

/// The caller's decision on `collections` at the bundle their evidence names: `403` when the
/// compiled decision is a stable no, `503` while the bundle is not the one the collection was
/// resolved against (a replica converging after a config change).
fn decided(
    authorization: &crate::runtime::TenantAuthorization,
    principal: &core_identity_data::me::Principal,
    stamp: core_model::AuthorizationVersion,
    collections: &core_model::Collection,
    action: crate::access::Action,
    word: &str,
) -> Result<(), ApiError> {
    match authorization.decision(principal, stamp, collections, action) {
        Some(true) => Ok(()),
        Some(false) => Err(ApiError::forbidden(&forbidden_detail(word, COLLECTIONS))),
        None => Err(ApiError::busy(&"authorization is converging")),
    }
}

/// Runs `attempt` again while it answers `503` (a replica converging after a config change:
/// the attempt rolled back, its evidence is read afresh) within `api.authz-refresh-wait-ms`.
async fn converging<T, F, Fut>(settings: &kn_settings::Settings, mut attempt: F) -> Result<T, ApiError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, ApiError>>,
{
    let until = tokio::time::Instant::now()
        + settings.platform().millis_or(
            core_api::records::AUTHZ_REFRESH_WAIT,
            std::time::Duration::from_millis(5000),
        );
    loop {
        match attempt().await {
            Err(error) if error.status() == StatusCode::SERVICE_UNAVAILABLE && tokio::time::Instant::now() < until => {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            other => return other,
        }
    }
}

/// `POST /{slug}/api/collection-definitions`.
pub(crate) async fn define(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    converging(&state.settings, || {
        define_once(state.clone(), head.clone(), slug.clone(), bytes.clone())
    })
    .await
}

async fn define_once(state: AuthzState, head: RequestHead, slug: String, bytes: Bytes) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let Some(collections) = state.pipeline.registry().get(COLLECTIONS) else {
        return Err(ApiError::internal(&"the collections collection is missing"));
    };
    let allowed = if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal)
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
        decided(
            authorization,
            &caller.principal,
            evidence.authorization_version(),
            collections,
            crate::access::Action::Create,
            "create",
        )?;
        true
    } else {
        may_define(collections, &caller)
    };
    if !allowed {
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
        client: None,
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
    let schema =
        match collection_schema::schema_of_defined(&mut Tx::Tenant(&mut tx), state.pipeline.registry(), &name).await {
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
    converging(&state.settings, || {
        definition_once(state.clone(), head.clone(), slug.clone(), name.clone(), params.clone())
    })
    .await
}

async fn definition_once(
    state: AuthzState,
    head: RequestHead,
    slug: String,
    name: String,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let (with_collection, with_fields) = includes(&params)?;
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let registry = state.pipeline.registry();
    let (Some(collections), Some(fields)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal)
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
        decided(
            authorization,
            &caller.principal,
            evidence.authorization_version(),
            collections,
            crate::access::Action::Read,
            "read",
        )?;
    }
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
        let related = collection_schema::related_lists(&mut Tx::Tenant(&mut tx), registry, &name).await?;
        Ok::<_, core_metadata::WriteError>(Some((schema, collection, rows, related)))
    }
    .await;
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    let inputs = match crate::access::load(&mut tx, registry, &caller.principal).await {
        Ok(inputs) => inputs,
        Err(error) => {
            tx.rollback().await?;
            return Err(ApiError::busy(&error));
        }
    };
    tx.commit().await?;
    let Some((mut schema, collection, rows, related)) = read else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            format!("Collection not found: {name}"),
        ));
    };
    if let Value::Object(attributes) = &mut schema {
        attributes.insert("relatedLists".to_owned(), readable_related(&inputs, related));
    }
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

/// The definitions list's default and largest page size (spec p2/10 K5): the generator reads
/// every definition in a few pages.
const LIST_PAGE_DEFAULT: u64 = 100;
const LIST_PAGE_MAX: u64 = 1000;

/// The relationship names of a `collection-definitions` resource.
const RELATIONSHIPS: [&str; 2] = ["collection", "fieldRecords"];

fn invalid_query(parameter: &str, detail: impl Into<String>) -> ApiError {
    ApiError::from(
        kn_jsonapi::ErrorObject::new(StatusCode::BAD_REQUEST, kn_jsonapi::INVALID_QUERY, detail)
            .with_source(kn_jsonapi::Source::Parameter(parameter.to_owned())),
    )
}

/// `filter[name]`, `filter[name][eq]` and `filter[name][in]`: the names each one admits (all
/// must hold). Any other filter is `400`.
fn name_filters(params: &QueryParams) -> Result<Vec<BTreeSet<String>>, ApiError> {
    let mut sets = Vec::new();
    for (name, value) in params.filters() {
        let names: BTreeSet<String> = match name {
            "[name]" | "[name][eq]" => std::iter::once(value.to_owned()).collect(),
            "[name][in]" => value.split(',').filter(|v| !v.is_empty()).map(str::to_owned).collect(),
            _ => {
                let parameter = format!("filter{name}");
                return Err(invalid_query(
                    &parameter,
                    format!("Query parameter '{parameter}' is not supported by this endpoint"),
                ));
            }
        };
        sets.push(names);
    }
    Ok(sets)
}

/// `sort`: `name` or `-name` (the default is `name`). Whether the order is descending.
fn descending(params: &QueryParams) -> Result<bool, ApiError> {
    match params.sort() {
        None | Some("name") => Ok(false),
        Some("-name") => Ok(true),
        Some(other) => Err(invalid_query(
            "sort",
            format!("Sort by '{other}' is not supported: sort by name or -name"),
        )),
    }
}

fn list_page_number(params: &QueryParams) -> Result<u64, ApiError> {
    match params.page_number() {
        None => Ok(1),
        Some(v) => v
            .parse::<u64>()
            .ok()
            .filter(|n| *n >= 1)
            .ok_or_else(|| invalid_query("page[number]", "page[number] must be a positive integer")),
    }
}

/// The page size, clamped to 1–[`LIST_PAGE_MAX`] (with the asked size when it was clamped down).
fn list_page_size(params: &QueryParams) -> Result<(u64, Option<u64>), ApiError> {
    match params.page_size() {
        None => Ok((LIST_PAGE_DEFAULT, None)),
        Some(v) => {
            let n = v
                .parse::<u64>()
                .map_err(|_| invalid_query("page[size]", "page[size] must be a positive integer"))?;
            Ok(if n > LIST_PAGE_MAX {
                (LIST_PAGE_MAX, Some(n))
            } else {
                (n.max(1), None)
            })
        }
    }
}

/// `fields[collection-definitions]`, checked against the resource's attributes and
/// relationships (`400` on an unknown name).
fn definition_fields(params: &QueryParams) -> Result<Option<BTreeSet<String>>, ApiError> {
    let parameter = format!("fields[{RESOURCE_TYPE}]");
    let Some(names) = params.fields().get(RESOURCE_TYPE).cloned() else {
        return Ok(None);
    };
    for name in &names {
        if !ATTRIBUTES.contains(name) && !RELATIONSHIPS.contains(name) {
            return Err(invalid_query(
                &parameter,
                format!("Field '{name}' is not a field of {RESOURCE_TYPE}"),
            ));
        }
    }
    Ok(Some(names.into_iter().map(str::to_owned).collect()))
}

/// The reverse references the caller may read (spec p2/34 R2): read on the child, and its reference
/// field not hidden. Anything the access model does not list stays out.
fn readable_related(inputs: &crate::access::Inputs, related: Vec<collection_schema::RelatedList>) -> Value {
    let readable = |item: &collection_schema::RelatedList| {
        inputs.collections.iter().any(|collection| {
            collection.name == item.collection
                && crate::access::allowed(&inputs.grants, &inputs.catalog, collection, crate::access::Action::Read)
        }) && crate::access::visibility(&inputs.grants, &item.collection, &item.field)
            != crate::access::Visibility::Hidden
    };
    Value::Array(
        related
            .iter()
            .filter(|item| readable(item))
            .map(|item| json!({"collection": item.collection, "displayName": item.display_name, "field": item.field}))
            .collect(),
    )
}

/// The attribute names of a `collection-definitions` resource (collection-schema.v1).
const ATTRIBUTES: [&str; 11] = [
    "name",
    "displayName",
    "systemCollection",
    "readOnly",
    "displayField",
    "kind",
    "tenancy",
    "fields",
    "schema",
    "schemaHash",
    "relatedLists",
];

/// `resource` limited to the fields `names` (spec p2/40 rule 9): `type`, `id`, `links` and
/// `meta` stay; an emptied `attributes` or `relationships` member is left out.
fn sparse(mut resource: Value, names: &BTreeSet<String>) -> Value {
    if let Value::Object(map) = &mut resource {
        for member in ["attributes", "relationships"] {
            let empty = match map.get_mut(member) {
                Some(Value::Object(fields)) => {
                    fields.retain(|k, _| names.contains(k));
                    fields.is_empty()
                }
                _ => false,
            };
            if empty {
                map.remove(member);
            }
        }
    }
    resource
}

/// `GET /{slug}/api/collection-definitions` (spec p2/10 K5): the active collections, each with
/// its `schema` and `schemaHash`, sorted by name, paged.
pub(crate) async fn definitions(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    converging(&state.settings, || {
        definitions_once(state.clone(), head.clone(), slug.clone(), params.clone())
    })
    .await
}

async fn definitions_once(
    state: AuthzState,
    head: RequestHead,
    slug: String,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let (with_collection, with_fields) = includes(&params)?;
    let names = name_filters(&params)?;
    let descending = descending(&params)?;
    let number = list_page_number(&params)?;
    let (size, requested) = list_page_size(&params)?;
    let wanted = definition_fields(&params)?;
    let other_fields: Vec<(String, BTreeSet<String>)> = params
        .fields()
        .into_iter()
        .filter(|(kind, _)| *kind != RESOURCE_TYPE)
        .map(|(kind, set)| (kind.to_owned(), set.into_iter().map(str::to_owned).collect()))
        .collect();
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let registry = state.pipeline.registry();
    let (Some(collections), Some(fields)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal)
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
        decided(
            authorization,
            &caller.principal,
            evidence.authorization_version(),
            collections,
            crate::access::Action::Read,
            "read",
        )?;
    }
    let mut tx = state.db.begin_tenant(&caller.tenant.scope()).await?;
    let read = collection_schema::all(&mut Tx::Tenant(&mut tx), registry).await;
    let mut all = match read {
        Ok(all) => all,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    all.retain(|d| names.iter().all(|set| set.contains(d.name())));
    if descending {
        all.reverse();
    }
    let total = u64::try_from(all.len()).unwrap_or(u64::MAX);
    let pages = total.div_ceil(size);
    let skip = usize::try_from(number.saturating_sub(1).saturating_mul(size)).unwrap_or(usize::MAX);
    let take = usize::try_from(size).unwrap_or(usize::MAX);
    let links = LinkBuilder::new(&slug);
    let internal = |e: kn_jsonapi::DocumentError| ApiError::internal(&e);
    let mut data = Vec::new();
    let mut included = Vec::new();
    for definition in all.into_iter().skip(skip).take(take) {
        let collection = resource(collections, &definition.collection, &links).map_err(internal)?;
        let field_resources = definition
            .fields
            .iter()
            .map(|r| resource(fields, r, &links))
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        let field_ids: Vec<String> = field_resources.iter().map(id_of).collect();
        let resource_ = definition_resource(definition.attributes, &id_of(&collection), &field_ids, &links)?;
        data.push(match &wanted {
            Some(names) => sparse(resource_, names),
            None => resource_,
        });
        if with_collection {
            included.push(collection);
        }
        if with_fields {
            included.extend(field_resources);
        }
    }
    let included = included.into_iter().map(|r| {
        let kind = r.get("type").and_then(Value::as_str).unwrap_or_default().to_owned();
        match other_fields.iter().find(|(k, _)| *k == kind) {
            Some((_, names)) => sparse(r, names),
            None => r,
        }
    });
    let path = links.path(&[RESOURCE_TYPE]);
    let page_links = LinkBuilder::page_links(&path, params.pairs(), number, size, pages);
    let document_ = Document::collection(data)
        .include(included)
        .meta("page", page_meta(number, size, total, pages, requested))
        .links(page_links);
    Ok(document(StatusCode::OK, document_.to_value()))
}
