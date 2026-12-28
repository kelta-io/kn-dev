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
//!   included by default, its `collections` record and `fields` records. A `503` before the
//!   commit (a replica converging) runs the attempt again; once the commit ran, the definition
//!   is answered and never written again.
//! - `GET /api/collection-definitions/{name}` (Schema endpoint contract, R23): the same
//!   resource for any signed-in caller (metadata reads need no permission), `included` only
//!   with `include`, each type's sparse fieldset (`fields[collection-definitions]`,
//!   `fields[collections]`, `fields[fields]`; spec p2/40 rule 2); `404` `COLLECTION_NOT_FOUND` when no active collection has that name.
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
use crate::runtime::CallerDefinitions;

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
pub(crate) async fn converging<T, F, Fut>(settings: &kn_settings::Settings, mut attempt: F) -> Result<T, ApiError>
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
    // Only a refusal before the commit runs the attempt again: that attempt rolled back. Once
    // the commit ran, its answer is final, so a busy read after it never writes the definition
    // a second time (which answered `400 unique` for a create that succeeded).
    converging(&state.settings, || {
        define_once(state.clone(), head.clone(), slug.clone(), bytes.clone())
    })
    .await?
}

/// One attempt of [`define`]. `Err` is a refusal before the commit: nothing was written, and a
/// `503` is retried. `Ok` is the answer of an attempt whose commit ran, which is never retried.
async fn define_once(
    state: AuthzState,
    head: RequestHead,
    slug: String,
    bytes: Bytes,
) -> Result<Result<Response, ApiError>, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let Some(collections) = state.pipeline.registry().get(COLLECTIONS) else {
        return Err(ApiError::internal(&"the collections collection is missing"));
    };
    let allowed = if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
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
        via: None,
        credential: Default::default(),
    };
    let registry = state.pipeline.registry();
    let (Some(collections_type), Some(fields_type)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:collections"),
        )
        .await?;
    // The access stage's entries for both collections, and P6: this write bumps the revision, so
    // it compares under its exclusive lock, before the write.
    let admissions = match &state.authorization {
        Some(authorization) => {
            let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
                .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
            let stamp = evidence.authorization_version();
            // The export footprint precedes the metadata lock (p2/20).
            tx.export_write_guard(kn_db::ExportGuardMode::RowExclusive).await?;
            tx.security_metadata_exclusive(caller.tenant.id).await?;
            if crate::runtime::write_fence(&mut tx, stamp).await.is_err() {
                return Err(ApiError::busy(&"authorization revision changed"));
            }
            authorization
                .admissions_of(&caller.principal, stamp, &[collections_type, fields_type])
                .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?
        }
        None => core_metadata::Admissions::from_access_stage(None, None)
            .with(COLLECTIONS, crate::field_access::FieldAccess::default().admission(true))
            .with(FIELDS, crate::field_access::FieldAccess::default().admission(true)),
    };
    let request = Request::caller(&actor, &admissions, None, None);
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
    // R11: the response is projected through the caller's `collections` and `fields` scopes,
    // read before the commit. The commit bumps the revision and closes the bundle until the
    // rebuild, so a read after it can find none; and only these two scopes are read, which do
    // not depend on the new collection the pre-commit bundle does not know yet.
    let scopes = match caller_view(&state, &caller, &name) {
        Ok(view) => Scopes::of(view),
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    };
    let receipts = match state.pipeline.emitter().outbox().commit(tx, defined.pending).await {
        Ok(receipts) => receipts,
        // Whether it committed is unknown: answered, never retried.
        Err(error) => return Ok(Err(ApiError::internal(&error))),
    };
    // The writing pod serves the new definition at once; other pods apply the broadcast.
    state.echo(&receipts).await;
    Ok(defined_answer(
        &state,
        &slug,
        schema,
        &defined.collection,
        &defined.fields,
        &scopes,
    ))
}

/// What a caller reads of the `collections` and `fields` rows: `None` for every served field
/// (the governance tier's, or no bundle).
#[derive(Default)]
struct Scopes {
    collections: Option<BTreeSet<String>>,
    fields: Option<BTreeSet<String>>,
}

impl Scopes {
    fn of(view: Option<CallerDefinitions>) -> Self {
        view.map(|view| Self {
            collections: view.collections,
            fields: view.fields,
        })
        .unwrap_or_default()
    }
}

/// The `201` of a committed definition, its rows projected through `scopes`. It reads nothing
/// that can be busy: the write is done, and answering anything else would report it as failed.
fn defined_answer(
    state: &AuthzState,
    slug: &str,
    schema: Value,
    collection: &core_metadata::store::Record,
    fields: &[core_metadata::store::Record],
    scopes: &Scopes,
) -> Result<Response, ApiError> {
    let registry = state.pipeline.registry();
    let (Some(collections_type), Some(fields_type)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    let links = LinkBuilder::new(slug);
    let internal = |e: kn_jsonapi::DocumentError| ApiError::internal(&e);
    let collection =
        row_resource(collections_type, collection, scopes.collections.as_ref(), &links).map_err(internal)?;
    let included = fields
        .iter()
        .map(|f| row_resource(fields_type, f, scopes.fields.as_ref(), &links))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    let field_ids: Vec<String> = included.iter().map(id_of).collect();
    let data = definition_resource(schema, &id_of(&collection), &field_ids, &links)?;
    let document_ = Document::resource(data).include(std::iter::once(collection).chain(included));
    Ok(created(document_.to_value()))
}

/// A definition row as `readable` allows: `None` for every served field, the governance tier's.
fn row_resource(
    collection: &Collection,
    record: &core_metadata::store::Record,
    readable: Option<&BTreeSet<String>>,
    links: &LinkBuilder,
) -> Result<Value, kn_jsonapi::DocumentError> {
    match readable {
        Some(readable) => core_metadata::resource::resource_with(
            collection,
            links,
            |name| readable.contains(name),
            |name| record.get(name).cloned(),
        ),
        None => resource(collection, record, links),
    }
}

/// The tenant's `formula.time-zone`: the zone a form evaluates client rules in (spec p2/26).
async fn time_zone(state: &AuthzState, caller: &Caller) -> Result<String, ApiError> {
    let options = core_metadata::formulas::FormulaOptions::resolve(&state.settings, Some(caller.tenant.id)).await?;
    Ok(options.time_zone)
}

/// `caller`'s view of `name`'s definition (spec p2/24 D2): `None` when no bundle applies, which
/// is framework wiring and shows the complete definition.
fn caller_view(state: &AuthzState, caller: &Caller, name: &str) -> Result<Option<CallerDefinitions>, ApiError> {
    let Some(authorization) = &state.authorization else {
        return Ok(None);
    };
    let view = authorization
        .definition_view(&caller.principal, name)
        .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
    Ok((!view.complete).then_some(view))
}

/// Whether `row` of `fields` is one D3 removes from this view.
fn removed(view: Option<&CallerDefinitions>, row: &core_metadata::store::Record) -> bool {
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| uuid::Uuid::try_parse(id).ok());
    view.zip(id).is_some_and(|(view, id)| view.removed_rows.contains(&id))
}

/// Whether `caller` is bound at the tenant's root (kn-dev spec p9/03 R1).
fn at_root(caller: &Caller) -> bool {
    caller.binding.is_root(caller.tenant.id.as_uuid())
}

/// Whether `name`'s definition is served at a binding (kn-dev spec p9/05 R23, amended by kn-dev
/// spec p9/13 R4): at the root every one; below it, every collection but a `root` one (every
/// system collection but `root-write` ones), except a `root` collection a node admin reads
/// through a literal operation of the tree table while `held` holds its read permission
/// ([`crate::node_admin::definition_served`]). The route's Cedar read of `collections` stays its
/// gate: it serves definitions, not `collections` rows, and a definition holds no record data.
fn defined_at(
    at_root: bool,
    registry: &core_model::SystemCollectionRegistry,
    name: &str,
    held: impl Fn(&str) -> bool,
) -> bool {
    at_root
        || registry.get(name).is_none_or(|collection| {
            collection.tree.scope != core_model::TreeScope::Root || crate::node_admin::definition_served(name, held)
        })
}

/// Kn-dev spec p9/13 R4, 07 R17: below the root a definition whose members a node admin reads
/// through an allow-list ([`crate::node_admin::member_fields`], `users`) lists only those.
fn node_admin_projection(at_root: bool, schema: &mut Value, name: &str) {
    if at_root {
        return;
    }
    let Some(members) = crate::node_admin::member_fields(name) else {
        return;
    };
    let hidden: BTreeSet<String> = schema
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| f.get("name").and_then(Value::as_str))
        .filter(|n| !members.contains(n))
        .map(str::to_owned)
        .collect();
    let view = core_metadata::collection_schema::DefinitionView {
        hidden,
        ..Default::default()
    };
    core_metadata::collection_schema::project(schema, &view);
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
    // Spec p2/40 rule 2 (kn-dev spec p5/21 C9 reads one definition with a sparse fieldset).
    let wanted = definition_fields(&params)?;
    let other_fields = included_fields(&params);
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let registry = state.pipeline.registry();
    let (Some(collections), Some(_)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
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
    // Kn-dev spec p9/05 R23: below the root a `root` collection is answered as an unknown one.
    if !defined_at(at_root(&caller), registry, &name, |p| caller.principal.has(p)) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            format!("Collection not found: {name}"),
        ));
    }
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:collections"),
        )
        .await?;
    let read = async {
        let Some(definition) = collection_schema::get(&mut Tx::Tenant(&mut tx), registry, &name).await? else {
            return Ok(None);
        };
        let related = collection_schema::related_lists(&mut Tx::Tenant(&mut tx), registry, &name).await?;
        Ok::<_, core_metadata::WriteError>(Some((definition, related)))
    }
    .await;
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    // The access model decides which related lists show; with none, it is not read.
    let wanted_access = read.as_ref().is_some_and(|(_, related)| !related.is_empty());
    let inputs = match access_for(&mut tx, registry, &caller, wanted_access).await {
        Ok(inputs) => inputs,
        Err(error) => {
            tx.rollback().await?;
            return Err(ApiError::busy(&error));
        }
    };
    tx.commit().await?;
    let Some((definition, related)) = read else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            format!("Collection not found: {name}"),
        ));
    };
    let links = LinkBuilder::new(&slug);
    let zone = time_zone(&state, &caller).await?;
    let (data, collection, field_resources) = served_definition(
        &state,
        &caller,
        definition,
        related,
        inputs.as_ref(),
        &zone,
        &links,
        wanted.as_ref(),
    )?;
    let mut included = Vec::new();
    if with_collection {
        included.push(collection);
    }
    if with_fields {
        included.extend(field_resources);
    }
    let document_ = Document::resource(data).include(sparse_included(included, &other_fields));
    Ok(crate::error::metadata_document(&head, document_.to_value()))
}

/// One definition as `caller` is served it: its `collection-definitions` resource (with the
/// related lists the caller may read, its D2 projection and `formulaTimeZone`), its `collections`
/// resource and its served `fields` resources, in field order. The single read and every list
/// item are this one shape (spec p2/10 K5).
#[allow(clippy::too_many_arguments)]
fn served_definition(
    state: &AuthzState,
    caller: &Caller,
    definition: collection_schema::Definition,
    related: Vec<collection_schema::RelatedList>,
    inputs: Option<&crate::access::Inputs>,
    zone: &str,
    links: &LinkBuilder,
    wanted: Option<&BTreeSet<String>>,
) -> Result<(Value, Value, Vec<Value>), ApiError> {
    let registry = state.pipeline.registry();
    let (Some(collections), Some(fields)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    let collection_schema::Definition {
        attributes: mut schema,
        collection,
        fields: rows,
    } = definition;
    let name = name_of_definition(&collection);
    if let Value::Object(attributes) = &mut schema {
        let bundled = state.authorization.as_ref().and_then(|authorization| {
            let items: Vec<(&str, Option<&str>)> = related
                .iter()
                .map(|item| (item.collection.as_str(), Some(item.field.as_str())))
                .collect();
            authorization.read_fields(&caller.principal, &items, crate::access::Action::Read)
        });
        attributes.insert("relatedLists".to_owned(), readable_related(inputs, bundled, related));
    }
    let internal = |e: kn_jsonapi::DocumentError| ApiError::internal(&e);
    // Kn-dev spec p6/09 C18: a record extension's write-only create inputs, before the caller's
    // projection hashes the schema again.
    if let Some(records) = &state.records {
        core_metadata::collection_schema::serve_inputs(&mut schema, records.served_inputs(&name));
    }
    let view = caller_view(state, caller, &name)?;
    if let Some(view) = &view {
        core_metadata::collection_schema::project(&mut schema, &view.view);
    }
    node_admin_projection(at_root(caller), &mut schema, &name);
    schema["formulaTimeZone"] = json!(zone);
    let collection_scope = view.as_ref().and_then(|view| view.collections.as_ref());
    let field_scope = view.as_ref().and_then(|view| view.fields.as_ref());
    let collection = row_resource(collections, &collection, collection_scope, links).map_err(internal)?;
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
        .filter(|r| !removed(view.as_ref(), r))
        .map(|r| row_resource(fields, r, field_scope, links))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    let field_ids: Vec<String> = field_resources.iter().map(id_of).collect();
    let collection_id = id_of(&collection);
    let data = definition_resource(schema, &collection_id, &field_ids, links)?;
    let data = match wanted {
        Some(names) => sparse(data, names),
        None => data,
    };
    Ok((data, collection, field_resources))
}

/// The `name` of a `collections` row.
fn name_of_definition(collection: &core_metadata::store::Record) -> String {
    collection
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Every `fields[<type>]` but `collection-definitions`'s own: the included types' fieldsets.
fn included_fields(params: &QueryParams) -> Vec<(String, BTreeSet<String>)> {
    params
        .fields()
        .into_iter()
        .filter(|(kind, _)| *kind != RESOURCE_TYPE)
        .map(|(kind, set)| (kind.to_owned(), set.into_iter().map(str::to_owned).collect()))
        .collect()
}

/// `included` with each resource limited to its type's fieldset, if one is named.
fn sparse_included(included: Vec<Value>, fieldsets: &[(String, BTreeSet<String>)]) -> Vec<Value> {
    included
        .into_iter()
        .map(|r| {
            let kind = r.get("type").and_then(Value::as_str).unwrap_or_default().to_owned();
            match fieldsets.iter().find(|(k, _)| *k == kind) {
                Some((_, names)) => sparse(r, names),
                None => r,
            }
        })
        .collect()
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

/// The caller's access model when `wanted`, read in the request's transaction.
async fn access_for(
    tx: &mut kn_db::TenantTx<'_>,
    registry: &core_model::SystemCollectionRegistry,
    caller: &Caller,
    wanted: bool,
) -> Result<Option<crate::access::Inputs>, sqlx::Error> {
    if !wanted {
        return Ok(None);
    }
    crate::access::load(tx, registry, &caller.principal).await.map(Some)
}

/// The reverse references the caller may read (spec p2/34 R2): read on the child, and its reference
/// field not hidden. Anything the access model does not list stays out.
/// Without the access model (`None`: read only when there is a related list) none shows.
/// The related lists the caller may read: the compiled bundle's answer for each (`bundled`, in
/// `related`'s order), the record gate's and `/api/me/permissions`'s, so a delegated caller keeps
/// a read its user has through a held permission; only without a bundle the access model's.
fn readable_related(
    inputs: Option<&crate::access::Inputs>,
    bundled: Option<Vec<bool>>,
    related: Vec<collection_schema::RelatedList>,
) -> Value {
    let modelled = |item: &collection_schema::RelatedList| {
        inputs.is_some_and(|inputs| {
            inputs.collections.iter().any(|collection| {
                collection.name == item.collection
                    && crate::access::allowed(&inputs.grants, &inputs.catalog, collection, crate::access::Action::Read)
            }) && crate::access::visibility(&inputs.grants, &item.collection, &item.field)
                != crate::access::Visibility::Hidden
        })
    };
    Value::Array(
        related
            .iter()
            .enumerate()
            .filter(|(at, item)| match &bundled {
                Some(answers) => answers.get(*at).copied().unwrap_or(false),
                None => modelled(item),
            })
            .map(|(_, item)| {
                // Kn-dev spec p8/23 R3: the entry's members as stored, then the resolved ones.
                let mut entry = item.options.clone();
                entry.insert("collection".to_owned(), json!(item.collection));
                entry.insert("displayName".to_owned(), json!(item.display_name));
                entry.insert("field".to_owned(), json!(item.field));
                Value::Object(entry)
            })
            .collect(),
    )
}

/// The attribute names of a `collection-definitions` resource (collection-schema.v1).
const ATTRIBUTES: [&str; 20] = [
    "name",
    "idPrefix",
    "displayName",
    "systemCollection",
    "readOnly",
    "icon",
    "deprecated",
    "inNewMenu",
    "displayField",
    "kind",
    "tenancy",
    "treeScope",
    "treeReads",
    "rangeKeys",
    "keyFields",
    "composer",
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
    let other_fields = included_fields(&params);
    // Kn-dev spec p8/37 R6: a fieldset the `collections` rows alone answer reads nothing else.
    let index = wanted
        .as_ref()
        .filter(|names| !with_collection && !with_fields && index_only(names));
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let registry = state.pipeline.registry();
    let (Some(collections), Some(_)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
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
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:collections"),
        )
        .await?;
    // Filter and page on the names, then read and build only the page: a request for ten names
    // must not read or build every collection's definition.
    let read = async {
        let active = collection_schema::active_collections(&mut Tx::Tenant(&mut tx), registry).await?;
        // Kn-dev spec p9/05 R23: below the root the `root` collections are left out.
        let at_root = at_root(&caller);
        let mut listed: Vec<String> = active
            .names()
            .filter(|name| defined_at(at_root, registry, name, |p| caller.principal.has(p)))
            .filter(|name| names.iter().all(|set| set.contains(*name)))
            .map(str::to_owned)
            .collect();
        if descending {
            listed.reverse();
        }
        let total = u64::try_from(listed.len()).unwrap_or(u64::MAX);
        let skip = usize::try_from(number.saturating_sub(1).saturating_mul(size)).unwrap_or(usize::MAX);
        let take = usize::try_from(size).unwrap_or(usize::MAX);
        let page: Vec<String> = listed.into_iter().skip(skip).take(take).collect();
        let read = if index.is_some() {
            Page::Index(page.iter().filter_map(|name| active.index(name)).collect())
        } else {
            Page::Definitions(Box::new(active.load(&mut Tx::Tenant(&mut tx), registry, &page).await?))
        };
        Ok::<_, core_metadata::WriteError>((total, page, read))
    }
    .await;
    let (total, page, read) = match read {
        Ok((total, _, Page::Index(rows))) => {
            tx.commit().await?;
            let links = LinkBuilder::new(&slug);
            let mut data = Vec::with_capacity(rows.len());
            for attributes in rows {
                let item = definition_resource(Value::Object(attributes), "", &[], &links)?;
                data.push(match index {
                    Some(names) => sparse(item, names),
                    None => item,
                });
            }
            let page = (number, size, requested);
            return Ok(definitions_page(&links, &params, page, total, data, Vec::new()));
        }
        Ok((total, page, Page::Definitions(read))) => (total, page, read),
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    // One read of the access model for the whole page (the related lists each item may show),
    // none when no item has one.
    let wanted_access = page.iter().any(|name| !read.related_lists(name).is_empty());
    let inputs = match access_for(&mut tx, registry, &caller, wanted_access).await {
        Ok(inputs) => inputs,
        Err(error) => {
            tx.rollback().await?;
            return Err(ApiError::busy(&error));
        }
    };
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let zone = time_zone(&state, &caller).await?;
    let mut data = Vec::new();
    let mut included = Vec::new();
    for name in &page {
        let Some(definition) = read.build(registry, name)? else {
            continue;
        };
        let related = read.related_lists(name);
        let (resource_, collection, field_resources) = served_definition(
            &state,
            &caller,
            definition,
            related,
            inputs.as_ref(),
            &zone,
            &links,
            wanted.as_ref(),
        )?;
        data.push(resource_);
        if with_collection {
            included.push(collection);
        }
        if with_fields {
            included.extend(field_resources);
        }
    }
    let included = sparse_included(included, &other_fields);
    let page = (number, size, requested);
    Ok(definitions_page(&links, &params, page, total, data, included))
}

/// What one page of the definitions list read: its index rows alone (kn-dev spec p8/37 R6), or
/// what builds each definition.
enum Page {
    Index(Vec<serde_json::Map<String, Value>>),
    Definitions(Box<collection_schema::Definitions>),
}

/// Whether the `collections` rows alone answer the fieldset `names` (kn-dev spec p8/37 R6).
fn index_only(names: &BTreeSet<String>) -> bool {
    names
        .iter()
        .all(|name| collection_schema::INDEX_ATTRIBUTES.contains(&name.as_str()))
}

/// The definitions list's document; `page` is its number, its size and the size the caller asked.
fn definitions_page(
    links: &LinkBuilder,
    params: &QueryParams,
    page: (u64, u64, Option<u64>),
    total: u64,
    data: Vec<Value>,
    included: Vec<Value>,
) -> Response {
    let (number, size, requested) = page;
    let pages = total.div_ceil(size);
    let path = links.path(&[RESOURCE_TYPE]);
    let page_links = LinkBuilder::page_links(&path, params.pairs(), number, size, pages);
    let document_ = Document::collection(data)
        .include(included)
        .meta("page", page_meta(number, size, total, pages, requested))
        .links(page_links);
    document(StatusCode::OK, document_.to_value())
}

/// `generated/app-surface.json` (kn-protocol): the operations an app calls, the error codes and the
/// contract major, regenerated by `node scripts/app-surface.mjs` (kn-dev spec p10/15 R20 c).
const APP_SURFACE: &str = include_str!("../app-surface.json");

/// `GET /{slug}/api/openapi.json` (kn-dev spec p10/15 R19-R25): the tenant's OpenAPI 3.1 document,
/// built from the same served definitions as `collection-definitions`, so the two cannot disagree.
pub(crate) async fn openapi(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(_slug): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    converging(&state.settings, || {
        openapi_once(state.clone(), head.clone(), params.clone())
    })
    .await
}

async fn openapi_once(state: AuthzState, head: RequestHead, params: QueryParams) -> Result<Response, ApiError> {
    use axum::http::{HeaderValue, header};
    use axum::response::IntoResponse;
    let wanted: BTreeSet<String> = params
        .pairs()
        .iter()
        .filter(|(key, _)| key == "collection")
        .flat_map(|(_, value)| value.split(',').map(str::to_owned).collect::<Vec<_>>())
        .collect();
    let caller = state.auth.signed_in(&head).await?;
    let state = state.for_caller(&caller)?;
    let registry = state.pipeline.registry();
    let (Some(collections), Some(_)) = (registry.get(COLLECTIONS), registry.get(FIELDS)) else {
        return Err(ApiError::internal(&"the collections or fields collection is missing"));
    };
    if let Some(authorization) = &state.authorization {
        let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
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
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:collections"),
        )
        .await?;
    let read = async {
        let active = collection_schema::active_collections(&mut Tx::Tenant(&mut tx), registry).await?;
        let at_root = at_root(&caller);
        let listed: Vec<String> = active
            .names()
            .filter(|name| defined_at(at_root, registry, name, |p| caller.principal.has(p)))
            .filter(|name| wanted.is_empty() || wanted.contains(*name))
            .map(str::to_owned)
            .collect();
        let read = active.load(&mut Tx::Tenant(&mut tx), registry, &listed).await?;
        Ok::<_, core_metadata::WriteError>((listed, read))
    }
    .await;
    let (listed, read) = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    if let Some(missing) = wanted.iter().find(|name| !listed.contains(name)) {
        tx.rollback().await?;
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            format!("Collection not found: {missing}"),
        ));
    }
    let wanted_access = listed.iter().any(|name| !read.related_lists(name).is_empty());
    let inputs = match access_for(&mut tx, registry, &caller, wanted_access).await {
        Ok(inputs) => inputs,
        Err(error) => {
            tx.rollback().await?;
            return Err(ApiError::busy(&error));
        }
    };
    tx.commit().await?;
    let links = LinkBuilder::new("");
    let zone = time_zone(&state, &caller).await?;
    let mut served = Vec::new();
    for name in &listed {
        let Some(definition) = read.build(registry, name)? else {
            continue;
        };
        let related = read.related_lists(name);
        let (data, _, _) = served_definition(
            &state,
            &caller,
            definition,
            related,
            inputs.as_ref(),
            &zone,
            &links,
            None,
        )?;
        let attributes = data.get("attributes").cloned().unwrap_or(Value::Null);
        served.push(core_api::openapi::Served {
            name: name.clone(),
            attributes,
        });
    }
    let surface: Value = serde_json::from_str(APP_SURFACE).map_err(|e| ApiError::internal(&e))?;
    let major = surface.get("contractMajor").and_then(Value::as_u64).unwrap_or(2);
    let codes: Vec<String> = surface
        .get("errorCodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    let described: Vec<core_api::openapi::Served> = served
        .into_iter()
        .filter(|one| core_api::openapi::describes(&one.attributes))
        .collect();
    // The version covers exactly the collections the document describes (R21).
    let version = core_api::openapi::definition_version(&described);
    let tag = format!("\"{version}\"");
    let matches = head
        .headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|v| v == "*" || v.trim_start_matches("W/") == tag);
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let body = core_api::openapi::document(&core_api::openapi::Input {
            contract_major: major,
            served: &described,
            app_surface: &surface,
            error_codes: &codes,
        });
        let bytes = serde_json::to_vec(&body).map_err(|e| ApiError::internal(&e))?;
        let cap = state.settings.platform().u64_or("api.openapi-max-bytes", 8_388_608);
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > cap {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "OPENAPI_TOO_LARGE",
                "The OpenAPI document is over the platform cap; request one collection with ?collection=<name>",
            ));
        }
        let mut ok = (StatusCode::OK, bytes).into_response();
        ok.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(core_api::openapi::MEDIA_TYPE),
        );
        ok
    };
    let headers = response.headers_mut();
    if let Ok(etag) = HeaderValue::from_str(&tag) {
        headers.insert(header::ETAG, etag);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=0, must-revalidate"),
    );
    headers.append(header::VARY, HeaderValue::from_static("Authorization, Cookie"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// Kn-dev spec p9/05 R23: below the root the definitions leave out every `root` collection
    /// (its `{name}` is `404 COLLECTION_NOT_FOUND`, as an unknown one); a `root-write` system
    /// collection and every user collection (not in the registry) stay. The root serves all (R28).
    fn registry() -> core_model::SystemCollectionRegistry {
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    }

    #[test]
    fn definitions_drop_root_collections_off_root() {
        let registry = registry();
        let none = |_: &str| false;
        let all = |_: &str| true;
        for name in ["users", "profiles", "org-nodes", "collections", "fields"] {
            assert!(
                !defined_at(false, &registry, name, none),
                "{name} served below the root"
            );
            assert!(defined_at(true, &registry, name, none), "{name} not served at the root");
        }
        assert!(
            defined_at(false, &registry, "list-views", none),
            "a root-write collection is served"
        );
        assert!(
            defined_at(false, &registry, "ui-hierarchies", none),
            "hierarchies are root-write (kn-dev spec p9/13 R3)"
        );
        assert!(
            defined_at(false, &registry, "customer_orders", none),
            "a user collection is served"
        );
        assert!(defined_at(true, &registry, "customer_orders", all));
    }

    /// Kn-dev spec p9/13 R4: below the root a `root` collection's definition is served when the
    /// tree table holds a `subtree-admin` `GET /api/<name>` of core's and the caller holds its
    /// read permission (07 R10, R13, R16); `users` lists only 07 R17's members. Every other
    /// `root` collection stays `404`, whatever the caller holds.
    #[test]
    fn definitions_follow_the_tree_table() {
        let registry = registry();
        let held = |names: &'static [&'static str]| move |p: &str| names.contains(&p);
        assert!(defined_at(false, &registry, "org-nodes", held(&["MANAGE_ORG_TREE"])));
        assert!(defined_at(false, &registry, "org-nodes", held(&["VIEW_SETUP"])));
        assert!(defined_at(
            false,
            &registry,
            "org-node-types",
            held(&["MANAGE_ORG_TREE"])
        ));
        assert!(!defined_at(false, &registry, "org-node-types", held(&["VIEW_SETUP"])));
        assert!(defined_at(false, &registry, "users", held(&["MANAGE_USERS"])));
        assert!(!defined_at(false, &registry, "users", held(&["MANAGE_ORG_TREE"])));
        assert!(!defined_at(false, &registry, "org-nodes", held(&["MANAGE_USERS"])));
        for name in ["profiles", "collections", "fields", "permissions", "ui-views"] {
            assert!(
                !defined_at(false, &registry, name, |_| true),
                "{name} has no subtree-admin read: not served below the root"
            );
        }
        // Exactly the table's subtree-admin `GET /api/<name>` collections are opened.
        let mut opened: Vec<&str> = registry
            .collections()
            .iter()
            .filter(|c| c.tree.scope == core_model::TreeScope::Root)
            .map(|c| c.name())
            .filter(|name| defined_at(false, &registry, name, |_| true))
            .collect();
        opened.sort_unstable();
        assert_eq!(opened, ["org-node-templates", "org-node-types", "org-nodes", "users"]);

        let mut schema = json!({
            "fields": [{"name": "email"}, {"name": "profileId"}, {"name": "firstName"}],
            "schema": {"type": "object", "properties": {"email": {}, "profileId": {}, "firstName": {}},
                       "required": ["email", "profileId"]},
        });
        node_admin_projection(true, &mut schema, "users");
        assert_eq!(
            schema["fields"].as_array().unwrap().len(),
            3,
            "the root sees every member"
        );
        node_admin_projection(false, &mut schema, "users");
        assert_eq!(schema["fields"], json!([{"name": "email"}, {"name": "firstName"}]));
        assert_eq!(schema["schema"]["required"], json!(["email"]));
        assert!(schema["schema"]["properties"].get("profileId").is_none());
        let mut nodes = json!({"fields": [{"name": "name"}, {"name": "externalKey"}]});
        node_admin_projection(false, &mut nodes, "org-nodes");
        assert_eq!(
            nodes["fields"].as_array().unwrap().len(),
            2,
            "org-nodes keeps its members"
        );
    }
}
