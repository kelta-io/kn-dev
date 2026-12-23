//! The config read API (spec p2/08 → API; spec p2/40 S4–S6, S9; kn-protocol
//! `openapi/core/config.yaml` and `schemas/config/config-graph.v1.schema.json`), under the edge's
//! `/{slug}` prefix:
//!
//! - `GET /api/admin/config/types`: every config type, a `config-types` list sorted by name;
//! - `GET /api/admin/config/types/{type}`: one, with its JSON Schema in attribute `schema`;
//! - `GET /api/admin/config/types/{type}/items`: its items as `config-items`, sorted by key,
//!   paged (default 100, at most 1000), `filter[key]`, `filter[provenance]`, `filter[inTree]`;
//! - `GET /api/admin/config/graph`: the `config-graphs` singleton, `filter[type]`;
//! - `GET /api/admin/config/types/{type}/items/{key}/dependants` and `…/dependencies`: the
//!   items within `maxDepth` of one, each with `meta.distance` (and `meta.edges` at distance 1).
//! - `GET /api/admin/config/types/{type}/items/{key}/packaged` (spec p2/41 R25): the item's
//!   embedded package content in item form, a `packaged-config-items` resource; `404` when this
//!   binary holds none (an adopted, bundle or tenant row).
//!
//! Every route verifies the caller (`401`, `404 TENANT_NOT_FOUND`), refuses a portal user and a
//! caller without `VIEW_SETUP` (`403`), then reads. An unknown type is `404 NOT_FOUND`; a bad
//! parameter `400 INVALID_QUERY` with `source.parameter`. The answers hold what the caller reads
//! through the record API: values of `platform`-exposure settings only for a platform admin
//! (spec p1/04), their nodes and edges included.
//!
//! Kn-dev spec p5/15 C6: a delegated caller (a module acting for a user) also needs a type's
//! collection `readPermission` on the meet for that type's routes and the graph's `filter[type]`
//! (`403 FORBIDDEN`, [`TYPE_NOT_READABLE`]), and its graph leaves out unreadable types
//! ([`Reach::narrow`]). Every `config-types` resource serves the caller's `readable` and
//! `writable` ([`Reach`]).

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_metadata::config::{self, ConfigType, ConfigTypes, Item, Snapshot};
use core_metadata::graph::{Direction, Edge, Graph, NodeId};
use core_metadata::store::Tx;
use core_model::kernel::FIELDS;
use core_settings::api::RequestHead;
use core_settings::authz::VIEW_SETUP;
use kn_jsonapi::{INVALID_QUERY, LinkBuilder, Policy, QueryParams, Resource, Source, page_meta};
use kn_settings::Exposure;
use serde_json::{Map, Value, json};

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document};

/// The `config-types` resource type.
pub const CONFIG_TYPES: &str = "config-types";
/// The `config-items` resource type.
pub const CONFIG_ITEMS: &str = "config-items";
/// The `config-graphs` resource type (one resource, `current`).
pub const CONFIG_GRAPHS: &str = "config-graphs";
/// The `packaged-config-items` resource type (spec p2/41 R25).
pub const PACKAGED_CONFIG_ITEMS: &str = "packaged-config-items";

/// The `403` detail.
pub const VIEW_SETUP_REQUIRED: &str = "Reading the config needs the VIEW_SETUP permission";

/// The items page size when none is asked for, and the most a page holds.
const PAGE_DEFAULT: u64 = 100;
const PAGE_MAX: u64 = 1000;

/// The types list and one type: no parameter.
pub(crate) const NONE: Policy = Policy::NONE;
/// The items list: the filters and the page.
pub(crate) const ITEMS: Policy = Policy::new().filter().page();
/// The graph: `filter[type]`.
pub(crate) const GRAPH: Policy = Policy::new().filter();
/// Dependants and dependencies: `maxDepth`.
pub(crate) const IMPACT: Policy = Policy::new().params(&["maxDepth"]);

/// The config types of a registry, built once per process: the system registry never changes
/// while it runs.
#[derive(Clone, Default)]
pub(crate) struct TypesCell(Arc<OnceLock<Arc<ConfigTypes>>>);

impl TypesCell {
    pub(crate) fn get(&self, state: &AuthzState) -> Arc<ConfigTypes> {
        self.0
            .get_or_init(|| Arc::new(ConfigTypes::new(state.pipeline.registry_arc())))
            .clone()
    }
}

/// A signed-in caller who may read the config: not a portal user, holding `VIEW_SETUP`.
pub(crate) async fn reader(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    if caller.principal.user_type == "PORTAL" || !caller.principal.has(VIEW_SETUP) {
        return Err(ApiError::forbidden(VIEW_SETUP_REQUIRED));
    }
    Ok(caller)
}

/// The detail of a delegated read of a type the caller cannot read (kn-dev spec p5/15 C6).
pub const TYPE_NOT_READABLE: &str = "Reading this config type needs its read permission";

/// What the caller may do with each config type (kn-dev spec p5/15 C6): `readable` and
/// `writable` as `GET /api/admin/config/types` serves them. A caller who is not delegated reads
/// every type (spec p2/08's `VIEW_SETUP` rule); a delegated caller reads a type whose collection
/// `readPermission` the meet holds, as the record API decides. A type is writable when it is not
/// `readOnly`, the caller's write decision on its collection holds, and, for a delegated caller,
/// it is not one [`crate::delegated::REFUSED_TYPES`] names.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reach {
    delegated: bool,
    readable: BTreeSet<String>,
    writable: BTreeSet<String>,
}

impl Reach {
    /// The reach of `inputs` (the caller's access inputs, the meet for a delegated caller).
    pub(crate) fn of(inputs: &crate::access::Inputs, types: &ConfigTypes, delegated: bool) -> Self {
        use crate::access::{Action, allowed};
        let mut reach = Self {
            delegated,
            ..Self::default()
        };
        for t in types.iter() {
            let Some(access) = inputs.collections.iter().find(|c| c.name == t.name) else {
                continue;
            };
            if !delegated || allowed(&inputs.grants, &inputs.catalog, access, Action::Read) {
                reach.readable.insert(t.name.clone());
            }
            let refused = delegated && crate::delegated::REFUSED_TYPES.contains(&t.name.as_str());
            let read_only = types.collection(&t.name).is_none_or(|c| c.spec.read_only);
            if !read_only && !refused && allowed(&inputs.grants, &inputs.catalog, access, Action::Edit) {
                reach.writable.insert(t.name.clone());
            }
        }
        reach
    }

    /// Whether the caller reads `name`'s items.
    pub(crate) fn reads(&self, name: &str) -> bool {
        !self.delegated || self.readable.contains(name)
    }

    /// Whether the caller writes `name`.
    pub(crate) fn writes(&self, name: &str) -> bool {
        self.writable.contains(name)
    }

    /// `403` when the caller may not read `name`.
    fn check(&self, name: &str) -> Result<(), ApiError> {
        if self.reads(name) {
            Ok(())
        } else {
            Err(ApiError::forbidden(TYPE_NOT_READABLE))
        }
    }

    /// The snapshot without the items, nodes and edges of a type the caller cannot read.
    fn narrow(&self, mut snapshot: Snapshot) -> Snapshot {
        if !self.delegated {
            return snapshot;
        }
        snapshot.items.retain(|node, _| self.readable.contains(&node.kind));
        snapshot.graph = snapshot.graph.retain(&|node| self.readable.contains(&node.kind));
        snapshot
    }
}

/// The caller's [`Reach`], read in `tx`.
async fn reach_in(
    state: &AuthzState,
    tx: &mut kn_db::TenantTx<'_>,
    caller: &Caller,
    types: &ConfigTypes,
) -> Result<Reach, ApiError> {
    let inputs = crate::access::load(tx, state.pipeline.registry(), &caller.principal).await?;
    Ok(Reach::of(&inputs, types, caller.principal.delegation.is_some()))
}

/// The caller's [`Reach`] in a read transaction of its own.
async fn reach(state: &AuthzState, caller: &Caller, types: &ConfigTypes) -> Result<Reach, ApiError> {
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:config_api"),
        )
        .await?;
    let read = reach_in(state, &mut tx, caller, types).await;
    match read {
        Ok(reach) => {
            tx.commit().await?;
            Ok(reach)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

fn type_not_found(name: &str) -> ApiError {
    ApiError::not_found(format!("Config type '{name}' not found"))
}

pub(crate) fn invalid_query(parameter: &str, detail: impl Into<String>) -> ApiError {
    ApiError::from(
        kn_jsonapi::ErrorObject::new(StatusCode::BAD_REQUEST, INVALID_QUERY, detail)
            .with_source(Source::Parameter(parameter.to_owned())),
    )
}

fn internal(e: &kn_jsonapi::DocumentError) -> ApiError {
    ApiError::internal(e)
}

/// The value of `filter[<name>]` or `filter[<name>][eq]`; any other filter is `400`.
pub(crate) fn filters<'q>(query: &'q QueryParams, allowed: &[&str]) -> Result<Vec<(&'q str, &'q str)>, ApiError> {
    let mut found = Vec::new();
    for (name, value) in query.filters() {
        let field = name
            .strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .map(|r| r.strip_suffix("][eq").unwrap_or(r))
            .filter(|f| allowed.contains(f));
        match field {
            Some(field) => found.push((field, value)),
            None => {
                let parameter = format!("filter{name}");
                return Err(invalid_query(
                    &parameter,
                    format!("Query parameter '{parameter}' is not supported by this endpoint"),
                ));
            }
        }
    }
    Ok(found)
}

/// The tenant's config snapshot, as the caller may read it.
async fn snapshot(state: &AuthzState, caller: &Caller, types: &ConfigTypes) -> Result<Snapshot, ApiError> {
    let platform = core_settings::definitions::DefinitionRows::new(state.settings.clone());
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:config_api"),
        )
        .await?;
    let loaded = config::load(&mut Tx::Tenant(&mut tx), types, state.pipeline.hooks(), &platform).await;
    let loaded = match loaded {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    let reach = match reach_in(state, &mut tx, caller, types).await {
        Ok(reach) => reach,
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    };
    tx.commit().await?;
    field_visible(state, caller, visible(state, caller, reach.narrow(loaded)))
}

/// The snapshot as the caller's field grants allow (spec p2/24 D4): item attributes under the
/// type's scope, `fields` items as D3, and no edge through a hidden reference. Field values of
/// data rows never reach config. The governance tier sees complete items.
fn field_visible(state: &AuthzState, caller: &Caller, mut snapshot: Snapshot) -> Result<Snapshot, ApiError> {
    let Some(authorization) = &state.authorization else {
        return Ok(snapshot);
    };
    let unavailable = || ApiError::busy(&"authorization snapshot unavailable");
    let hidden = authorization
        .hidden_by_collection(&caller.principal)
        .ok_or_else(unavailable)?;
    let view = authorization
        .definition_view(&caller.principal, FIELDS)
        .ok_or_else(unavailable)?;
    if view.complete {
        return Ok(snapshot);
    }
    let removed: BTreeSet<NodeId> = snapshot
        .of_type(FIELDS)
        .filter(|item| view.removed_rows.contains(&item.id))
        .map(|item| item.node.clone())
        .collect();
    snapshot.items.retain(|node, _| !removed.contains(node));
    snapshot.graph = snapshot.graph.retain(&|node| !removed.contains(node));
    for item in snapshot.items.values_mut() {
        for name in hidden.get(&item.node.kind).into_iter().flatten() {
            item.record.remove(name);
            item.content.remove(name);
        }
    }
    snapshot.graph = snapshot.graph.without_edges(&|edge| {
        let field = edge.path.trim_start_matches('/').split('/').next().unwrap_or_default();
        hidden
            .get(&edge.from.kind)
            .is_some_and(|names| names.iter().any(|name| name == field))
    });
    Ok(snapshot)
}

/// A type whose natural key is hidden from the caller is closed `403` (spec p2/24 D4): an item is
/// addressed by that key, so no item of it can be shown.
fn closed_type(state: &AuthzState, caller: &Caller, collection: &core_model::Collection) -> Result<(), ApiError> {
    let Some(authorization) = &state.authorization else {
        return Ok(());
    };
    let hidden = authorization
        .hidden_by_collection(&caller.principal)
        .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
    let names = hidden.get(collection.name());
    let closed = collection
        .natural_key()
        .iter()
        .any(|key| names.is_some_and(|names| names.iter().any(|name| name == key)));
    if closed {
        return Err(ApiError::forbidden(VIEW_SETUP_REQUIRED));
    }
    Ok(())
}

/// The snapshot without what the record API hides from `caller`: values of settings whose
/// definition has `platform` exposure, unless the caller is a platform admin (spec p1/04).
fn visible(state: &AuthzState, caller: &Caller, mut snapshot: Snapshot) -> Snapshot {
    let registry = state.settings.registry();
    let hidden: BTreeSet<NodeId> = snapshot
        .of_type(kn_settings::SETTING_VALUES)
        .filter(|item| {
            item.record
                .get("key")
                .and_then(Value::as_str)
                .and_then(|key| registry.definition(key))
                .is_some_and(|definition| definition.exposure == Exposure::Platform && !caller.principal.platform_admin)
        })
        .map(|item| item.node.clone())
        .collect();
    if hidden.is_empty() {
        return snapshot;
    }
    snapshot.items.retain(|node, _| !hidden.contains(node));
    snapshot.graph = snapshot.graph.retain(&|node| !hidden.contains(node));
    snapshot
}

fn type_resource(
    collection: &core_model::Collection,
    t: &ConfigType,
    links: &LinkBuilder,
    with_schema: bool,
    reach: &Reach,
) -> Result<Value, ApiError> {
    let spec = &collection.spec;
    let mut resource = Resource::new(CONFIG_TYPES, t.name.as_str())
        .attribute("name", json!(t.name))
        .attribute("displayName", json!(spec.display_name))
        .attribute("description", json!(spec.description))
        .attribute("package", json!(t.package))
        .attribute("readOnly", json!(spec.read_only))
        .attribute("naturalKey", json!(collection.natural_key()))
        .attribute("naturalKeySeparator", json!(spec.natural_key_separator()))
        .attribute("displayField", json!(spec.display_field))
        .attribute("personalField", json!(spec.personal_field))
        .attribute("schemaId", json!(t.schema_id))
        .attribute("schemaHash", json!(t.schema_hash))
        // Kn-dev spec p5/15 C6: the caller's own, outside any hash.
        .attribute("readable", json!(reach.reads(&t.name)))
        .attribute("writable", json!(reach.writes(&t.name)));
    if with_schema {
        resource = resource.attribute("schema", t.schema.clone());
    }
    resource
        .self_link(links.path(&["admin", "config", "types", t.name.as_str()]))
        .build()
        .map_err(|e| internal(&e))
}

/// An item's `links.self`: the items list filtered to its key (the API serves no single item).
fn item_link(links: &LinkBuilder, node: &NodeId) -> String {
    LinkBuilder::with_query(
        &links.path(&["admin", "config", "types", node.kind.as_str(), "items"]),
        &[("filter[key]", node.key.as_str())],
    )
}

/// `ownership` (kn-dev spec p4/09 C15): a package row's `package_resource` ownership as `created`
/// or `adopted`, `null` for a row no package holds.
fn ownership_value(ownership: Option<config::Ownership>) -> Value {
    match ownership {
        Some(config::Ownership::Created) => json!("created"),
        Some(config::Ownership::Adopted) => json!("adopted"),
        None => Value::Null,
    }
}

fn item_resource(
    item: &Item,
    prefixes: &core_model::Prefixes,
    links: &LinkBuilder,
    meta: Option<Map<String, Value>>,
) -> Result<Value, ApiError> {
    let node = &item.node;
    let mut resource = Resource::new(CONFIG_ITEMS, format!("{}/{}", node.kind, node.key))
        .attribute("configType", json!(node.kind))
        .attribute("key", json!(node.key))
        .attribute("provenance", json!(item.provenance))
        .attribute("modified", json!(item.modified))
        .attribute("packageUpdate", json!(item.package_update))
        .attribute("deleted", json!(false))
        .attribute("ownership", ownership_value(item.ownership))
        // The row's id in its collection (kn-dev spec p4/09 C12: a page links an item to its
        // record screen, whose route takes the record id, not the natural key), as the record API
        // serves it (spec p10/09 R14).
        .attribute("recordId", json!(prefixes.wire(&node.kind, &item.id.to_string())))
        .attribute("personal", json!(item.personal))
        .attribute("inTree", json!(item.in_tree))
        .attribute("content", Value::Object(item.content.clone()))
        .self_link(item_link(links, node));
    for (key, value) in meta.into_iter().flatten() {
        resource = resource.meta(key, value);
    }
    resource.build().map_err(|e| internal(&e))
}

/// One row of an items list: a live item, or a package row the tenant deleted.
enum Listed<'a> {
    Live(&'a Item),
    Deleted(&'a core_metadata::reset::Deleted),
}

impl Listed<'_> {
    fn node(&self) -> &NodeId {
        match self {
            Listed::Live(item) => &item.node,
            Listed::Deleted(row) => &row.node,
        }
    }

    fn provenance(&self) -> &str {
        match self {
            Listed::Live(item) => &item.provenance,
            Listed::Deleted(row) => &row.provenance,
        }
    }

    fn in_tree(&self) -> bool {
        match self {
            Listed::Live(item) => item.in_tree,
            Listed::Deleted(_) => false,
        }
    }
}

/// [`snapshot`], and the package rows of `name` the tenant deleted that this binary can re-create
/// (spec p2/41 → Recovery), both read in one tenant transaction before the caller's filters, so a
/// row hidden from the caller never reads as deleted.
async fn snapshot_with_deleted(
    state: &AuthzState,
    caller: &Caller,
    types: &ConfigTypes,
    name: &str,
) -> Result<(Snapshot, Vec<core_metadata::reset::Deleted>), ApiError> {
    let platform = core_settings::definitions::DefinitionRows::new(state.settings.clone());
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:config_api"),
        )
        .await?;
    let read = async {
        let loaded = config::load(&mut Tx::Tenant(&mut tx), types, state.pipeline.hooks(), &platform).await?;
        let deleted = if state.pipeline.registry().get(name).is_some() {
            core_metadata::reset::deleted_rows(&mut Tx::Tenant(&mut tx), state.pipeline.registry(), &loaded, name)
                .await?
        } else {
            Vec::new()
        };
        Ok::<_, core_metadata::WriteError>((loaded, deleted))
    }
    .await;
    let (loaded, deleted) = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    Ok((field_visible(state, caller, visible(state, caller, loaded))?, deleted))
}

/// A deleted package row (`KEEP_DELETED`): `deleted: true`, and its packaged item form as
/// `content` (package data the caller may read through `…/packaged`, without the fields the
/// caller's grants hide), so a client filters it like any item. It counts as `modified` (the
/// tenant changed it), is in no tree, and reset re-creates it.
fn deleted_resource(
    row: &core_metadata::reset::Deleted,
    hidden: &[String],
    links: &LinkBuilder,
) -> Result<Value, ApiError> {
    let node = &row.node;
    let mut content = row.content.clone();
    for field in hidden {
        content.remove(field);
    }
    Resource::new(CONFIG_ITEMS, format!("{}/{}", node.kind, node.key))
        .attribute("configType", json!(node.kind))
        .attribute("key", json!(node.key))
        .attribute("provenance", json!(row.provenance))
        .attribute("modified", json!(true))
        .attribute("packageUpdate", json!(false))
        .attribute("deleted", json!(true))
        // Only a row recorded `CREATED` is listed as deleted (`reset::deleted`).
        .attribute("ownership", ownership_value(Some(config::Ownership::Created)))
        .attribute("recordId", Value::Null)
        .attribute("personal", json!(false))
        .attribute("inTree", json!(false))
        .attribute("content", Value::Object(content))
        .self_link(item_link(links, node))
        .build()
        .map_err(|e| internal(&e))
}

fn item_ref(node: &NodeId) -> Value {
    json!({"type": node.kind, "key": node.key})
}

fn node_value(snapshot: &Snapshot, node: &NodeId) -> Value {
    let item = snapshot.items.get(node);
    json!({
        "type": node.kind,
        "key": node.key,
        "provenance": item.map_or(config::TENANT, |i| i.provenance.as_str()),
        "modified": item.is_some_and(|i| i.modified),
        "personal": item.is_some_and(|i| i.personal),
        "inTree": item.is_some_and(|i| i.in_tree),
    })
}

fn edge_value(edge: &Edge) -> Value {
    json!({
        "from": item_ref(&edge.from),
        "to": {
            "type": edge.to.kind,
            "key": edge.to.key,
            "scope": if edge.platform { "platform" } else { "tenant" },
        },
        "path": edge.path,
        "onDelete": edge.on_delete.as_str(),
        "required": edge.required,
        "missing": edge.missing,
    })
}

/// The `config-graphs` attributes of `graph`.
fn graph_attributes(snapshot: &Snapshot, graph: &Graph) -> Value {
    let nodes: Vec<Value> = graph.nodes().map(|n| node_value(snapshot, n)).collect();
    let edges: Vec<Value> = graph.edges().iter().map(edge_value).collect();
    let order: Vec<Value> = graph.order().iter().map(item_ref).collect();
    let deferred: Vec<Value> = graph.deferred().into_iter().map(edge_value).collect();
    let cycles: Vec<Value> = graph
        .cycles()
        .iter()
        .map(|c| Value::Array(c.iter().map(item_ref).collect()))
        .collect();
    json!({
        "nodeCount": nodes.len(),
        "edgeCount": edges.len(),
        "hasCycle": !cycles.is_empty(),
        "nodes": nodes,
        "edges": edges,
        "order": order,
        "deferred": deferred,
        "cycles": cycles,
    })
}

/// `GET /{slug}/api/admin/config/types`.
pub(crate) async fn list_types(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let types = state.config_types.get(&state);
    let reach = reach(&state, &caller, &types).await?;
    let links = LinkBuilder::new(&slug);
    let data = types
        .iter()
        .filter_map(|t| types.collection(&t.name).map(|c| (c, t)))
        .map(|(c, t)| type_resource(c, t, &links, false, &reach))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(document(
        StatusCode::OK,
        json!({"data": data, "links": {"self": links.path(&["admin", "config", "types"])}}),
    ))
}

/// `GET /{slug}/api/admin/config/types/{type}`.
pub(crate) async fn get_type(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let types = state.config_types.get(&state);
    let (Some(t), Some(collection)) = (types.get(&name), types.collection(&name)) else {
        return Err(type_not_found(&name));
    };
    let reach = reach(&state, &caller, &types).await?;
    reach.check(&name)?;
    let data = type_resource(collection, t, &LinkBuilder::new(&slug), true, &reach)?;
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

pub(crate) fn page_number(query: &QueryParams) -> Result<u64, ApiError> {
    match query.page_number() {
        None => Ok(1),
        Some(v) => v
            .parse::<u64>()
            .ok()
            .filter(|n| *n >= 1)
            .ok_or_else(|| invalid_query("page[number]", "page[number] must be a positive integer")),
    }
}

/// The page size: the default, or the one asked for clamped to 1–1000 (with the asked size when
/// it was clamped down).
pub(crate) fn page_size(query: &QueryParams) -> Result<(u64, Option<u64>), ApiError> {
    match query.page_size() {
        None => Ok((PAGE_DEFAULT, None)),
        Some(v) => {
            let n = v
                .parse::<u64>()
                .map_err(|_| invalid_query("page[size]", "page[size] must be a positive integer"))?;
            Ok(if n > PAGE_MAX {
                (PAGE_MAX, Some(n))
            } else {
                (n.max(1), None)
            })
        }
    }
}

/// `GET /{slug}/api/admin/config/types/{type}/items`.
pub(crate) async fn list_items(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name)): Path<(String, String)>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let types = state.config_types.get(&state);
    if types.get(&name).is_none() {
        return Err(type_not_found(&name));
    }
    if let Some(collection) = state.pipeline.registry().get(&name) {
        closed_type(&state, &caller, collection)?;
    }
    reach(&state, &caller, &types).await?.check(&name)?;
    let wanted = filters(&query, &["key", "provenance", "inTree"])?;
    let mut in_tree = None;
    for (field, value) in &wanted {
        if *field == "inTree" {
            in_tree = Some(match *value {
                "true" => true,
                "false" => false,
                _ => return Err(invalid_query("filter[inTree]", "filter[inTree] must be true or false")),
            });
        }
    }
    let number = page_number(&query)?;
    let (size, requested) = page_size(&query)?;
    let (snapshot, deleted) = snapshot_with_deleted(&state, &caller, &types, &name).await?;
    let mut matching: Vec<Listed<'_>> = snapshot
        .of_type(&name)
        .map(Listed::Live)
        .chain(deleted.iter().map(Listed::Deleted))
        .filter(|row| {
            wanted.iter().all(|(field, value)| match *field {
                "key" => row.node().key == *value,
                "provenance" => row.provenance() == *value,
                _ => true,
            })
        })
        .filter(|row| in_tree.is_none_or(|t| row.in_tree() == t))
        .collect();
    matching.sort_by(|a, b| a.node().key.cmp(&b.node().key));
    let total = u64::try_from(matching.len()).unwrap_or(u64::MAX);
    let pages = total.div_ceil(size);
    let skip = usize::try_from(number.saturating_sub(1).saturating_mul(size)).unwrap_or(usize::MAX);
    let take = usize::try_from(size).unwrap_or(usize::MAX);
    let links = LinkBuilder::new(&slug);
    let hidden: Vec<String> = match &state.authorization {
        Some(authorization) => authorization
            .hidden_by_collection(&caller.principal)
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?
            .get(&name)
            .cloned()
            .into_iter()
            .flatten()
            .collect(),
        None => Vec::new(),
    };
    let data = matching
        .into_iter()
        .skip(skip)
        .take(take)
        .map(|row| match row {
            Listed::Live(item) => item_resource(item, state.pipeline.registry().prefixes(), &links, None),
            Listed::Deleted(row) => deleted_resource(row, &hidden, &links),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let path = links.path(&["admin", "config", "types", name.as_str(), "items"]);
    let page_links = LinkBuilder::page_links(&path, query.pairs(), number, size, pages);
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(number, size, total, pages, requested) },
            "links": page_links,
        }),
    ))
}

/// `GET /{slug}/api/admin/config/graph`.
pub(crate) async fn graph(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let types = state.config_types.get(&state);
    let mut only: Option<BTreeSet<String>> = None;
    for (_, value) in filters(&query, &["type"])? {
        let named: BTreeSet<String> = value
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        if let Some(unknown) = named.iter().find(|t| types.get(t).is_none()) {
            return Err(invalid_query(
                "filter[type]",
                format!("Config type '{unknown}' not found"),
            ));
        }
        only = Some(match only {
            Some(before) => before.intersection(&named).cloned().collect(),
            None => named,
        });
    }
    // Kn-dev spec p5/15 C6: a delegated caller's `filter[type]` names only types it reads.
    if let Some(kinds) = &only {
        let reach = reach(&state, &caller, &types).await?;
        for kind in kinds {
            reach.check(kind)?;
        }
    }
    let snapshot = snapshot(&state, &caller, &types).await?;
    let graph = match &only {
        Some(kinds) => snapshot.graph.retain(&|node| kinds.contains(&node.kind)),
        None => snapshot.graph.clone(),
    };
    let links = LinkBuilder::new(&slug);
    let self_link = LinkBuilder::with_query(&links.path(&["admin", "config", "graph"]), query.pairs());
    let data = Resource::new(CONFIG_GRAPHS, "current")
        .attributes(
            graph_attributes(&snapshot, &graph)
                .as_object()
                .cloned()
                .unwrap_or_default(),
        )
        .self_link(self_link)
        .build()
        .map_err(|e| internal(&e))?;
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/admin/config/types/{type}/items/{key}/dependants`.
pub(crate) async fn dependants(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name, key)): Path<(String, String, String)>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    impact(state, head, (slug, name, key), query, Direction::Dependants).await
}

/// `GET /{slug}/api/admin/config/types/{type}/items/{key}/dependencies`.
pub(crate) async fn dependencies(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name, key)): Path<(String, String, String)>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    impact(state, head, (slug, name, key), query, Direction::Dependencies).await
}

/// `GET /{slug}/api/admin/config/types/{type}/items/{key}/packaged` (spec p2/41 R25): the embedded
/// item form for a diff. A present row reads the package its provenance names; a row the tenant
/// deleted reads the package that holds the key. The caller's field grants hide what they hide on
/// the item.
pub(crate) async fn packaged(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name, key)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let types = state.config_types.get(&state);
    let Some(collection) = types.collection(&name) else {
        return Err(type_not_found(&name));
    };
    closed_type(&state, &caller, collection)?;
    reach(&state, &caller, &types).await?.check(&name)?;
    let snapshot = snapshot(&state, &caller, &types).await?;
    let node = NodeId::new(&name, &key);
    let registry = state.pipeline.registry();
    let found = match snapshot.items.get(&node) {
        Some(item) if item.ownership == Some(config::Ownership::Adopted) => None,
        Some(item) => core_metadata::packaged::embedded(registry, &item.provenance, &node),
        None => registry
            .content_packages()
            .iter()
            .find_map(|p| core_metadata::packaged::embedded(registry, &config::package_provenance(p.key()), &node)),
    };
    let not_found = || ApiError::not_found(format!("Config item '{name}/{key}' has no packaged content"));
    let mut form = found.ok_or_else(not_found)?.form;
    if let Some(authorization) = &state.authorization {
        let hidden = authorization
            .hidden_by_collection(&caller.principal)
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
        for field in hidden.get(&name).into_iter().flatten() {
            form.remove(field);
        }
    }
    let links = LinkBuilder::new(&slug);
    let data = Resource::new(PACKAGED_CONFIG_ITEMS, format!("{name}/{key}"))
        .attribute("configType", json!(name))
        .attribute("key", json!(key))
        .attribute("item", Value::Object(form))
        .self_link(links.path(&[
            "admin",
            "config",
            "types",
            name.as_str(),
            "items",
            key.as_str(),
            "packaged",
        ]))
        .build()
        .map_err(|e| internal(&e))?;
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

async fn impact(
    state: AuthzState,
    head: RequestHead,
    (slug, name, key): (String, String, String),
    query: QueryParams,
    direction: Direction,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let types = state.config_types.get(&state);
    if types.get(&name).is_none() {
        return Err(type_not_found(&name));
    }
    let max_depth = match query.get("maxDepth") {
        None => None,
        Some(v) => Some(
            v.parse::<usize>()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or_else(|| invalid_query("maxDepth", "maxDepth must be an integer of at least 1"))?,
        ),
    };
    reach(&state, &caller, &types).await?.check(&name)?;
    let snapshot = snapshot(&state, &caller, &types).await?;
    let node = NodeId::new(&name, &key);
    let found = snapshot.items.contains_key(&node);
    let mut reached = if found {
        snapshot.graph.impact(&node, direction, max_depth)
    } else {
        Vec::new()
    };
    reached.sort_by(|(a, da), (b, db)| da.cmp(db).then_with(|| a.cmp(b)));
    let links = LinkBuilder::new(&slug);
    let mut data = Vec::with_capacity(reached.len());
    for (other, distance) in &reached {
        let Some(item) = snapshot.items.get(other) else {
            continue;
        };
        let mut meta = Map::new();
        meta.insert("distance".into(), json!(distance));
        if *distance == 1 {
            let edges: Vec<Value> = snapshot
                .graph
                .edges_between(&node, other)
                .filter(|e| match direction {
                    Direction::Dependants => e.from == *other,
                    Direction::Dependencies => e.from == node,
                })
                .map(|e| {
                    json!({
                        "path": e.path,
                        "onDelete": e.on_delete.as_str(),
                        "required": e.required,
                        "missing": e.missing,
                    })
                })
                .collect();
            meta.insert("edges".into(), Value::Array(edges));
        }
        data.push(item_resource(
            item,
            state.pipeline.registry().prefixes(),
            &links,
            Some(meta),
        )?);
    }
    let leaf = match direction {
        Direction::Dependants => "dependants",
        Direction::Dependencies => "dependencies",
    };
    let path = links.path(&["admin", "config", "types", name.as_str(), "items", key.as_str(), leaf]);
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "found": found, "transitiveCount": reached.len() },
            "links": { "self": LinkBuilder::with_query(&path, query.pairs()) },
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(provenance: &str, ownership: Option<config::Ownership>) -> Item {
        Item {
            node: NodeId::new("permissions", "ACME__VIEW"),
            id: uuid::Uuid::now_v7(),
            record: Map::new(),
            content: Map::new(),
            provenance: provenance.to_owned(),
            ownership,
            modified: false,
            package_update: false,
            personal: false,
            in_tree: true,
            found: Vec::new(),
        }
    }

    /// kn-dev spec p4/09 C15: a package row says whether its package created or adopted it; a
    /// tenant row says `null`; a deleted package row was created by its package.
    #[test]
    fn ownership_of_package_rows() {
        let links = LinkBuilder::new("acme");
        let prefixes = core_model::Prefixes::of([("permissions", "prm")]);
        for (provenance, ownership, expected) in [
            ("module:acme", Some(config::Ownership::Created), json!("created")),
            ("module:acme", Some(config::Ownership::Adopted), json!("adopted")),
            ("core", Some(config::Ownership::Created), json!("created")),
            (config::TENANT, None, Value::Null),
        ] {
            let item = item(provenance, ownership);
            let resource = item_resource(&item, &prefixes, &links, None).unwrap();
            let attributes = resource["attributes"].as_object().unwrap();
            assert!(attributes.contains_key("ownership"), "{provenance}");
            assert_eq!(attributes["ownership"], expected, "{provenance}");
            assert_eq!(attributes["provenance"], json!(provenance));
            // Spec p10/09 R14: the id the record API serves the row by.
            let record = attributes["recordId"].as_str().unwrap();
            assert_eq!(prefixes.stored("permissions", record).unwrap(), item.id);
        }
        let deleted = core_metadata::reset::Deleted {
            node: NodeId::new("permissions", "ACME__VIEW"),
            provenance: "module:acme".to_owned(),
            content: Map::new(),
        };
        let resource = deleted_resource(&deleted, &[], &links).unwrap();
        assert_eq!(resource["attributes"]["ownership"], json!("created"));
        assert_eq!(resource["attributes"]["deleted"], json!(true));
        assert_eq!(resource["attributes"]["recordId"], Value::Null);
    }
}
