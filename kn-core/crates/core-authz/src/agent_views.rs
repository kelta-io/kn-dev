//! Agent views (kn-dev spec p8/10 R3–R8, R18; kn-protocol `openapi/core/agent-views.yaml`; a
//! security path, rule 10): the saved views an admin offers to agents and a collection's record
//! page, for a module acting as the caller and for every other signed-in member alike.
//!
//! - `GET /{slug}/api/agent-views`: the offered views the caller may open, without definitions;
//! - `GET /{slug}/api/agent-views/{name}`: one, with its definition, `params` and `routes`;
//! - `GET /{slug}/api/agent-record-pages/{collection}`: the caller's record page of a collection.
//!
//! Each answer is one [`AgentSession`]: the render's fences, observation and proof, then every
//! read of the answer on the same transaction (R4). `renderUiView` stays the shell's and keeps
//! refusing a delegated request (K3).
//!
//! **The delegated subject (R5).** For `amr` `delegated` the platform-admin grant is `false`
//! ([`Views::admit_for_agent`]) and the setup bit is never read; `API_ACCESS`, the user's status
//! and a view's `requiredPermission` are the caller's own profile's, read by the proof statement,
//! because `offeredToAgents` is the admin's consent for that view (spec p8/10 §5 Q1). This is the
//! one read of a delegated caller's own profile outside the meet that `delegated`'s source scan
//! admits by name. A view holds no data: every source is read on the meet through the relay.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use core_api::ui_manifest;
use core_metadata::store::{self, Record, Tx};
use core_model::components::COMPONENTS;
use core_model::ui_routes::UI_ROUTES;
use core_settings::api::RequestHead;
use kn_jsonapi::{ErrorObject, INVALID_QUERY, LinkBuilder, Policy, QueryParams, Source};
use serde_json::{Value, json};
use sqlx::Row;
use tokio::time::Instant;

use crate::access::Action;
use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document};
use crate::views::{AgentAdmitted, AgentDefinition, AgentRule, AgentSession, BUDGET, no_store, subject};

/// The resource type of an offered view.
pub const AGENT_VIEWS: &str = "agent-views";
/// The resource type of a record page.
pub const AGENT_RECORD_PAGES: &str = "agent-record-pages";
/// The seeded route whose target params the default record page reads (R8).
pub const RECORD_ROUTE: &str = "core.app.record";
/// The record page's block.
const RECORD_DETAIL: &str = "kn.record-detail";
/// The page block that holds it.
const PAGE: &str = "kn.page";
/// The target params of [`RECORD_ROUTE`] the default page keeps (R8).
const RECORD_PARAMS: [&str; 3] = ["routes", "actions", "slots"];
/// `page[size]`'s default and bounds (R7).
pub const DEFAULT_PAGE_SIZE: usize = 50;
/// The most views of one page.
pub const MAX_PAGE_SIZE: usize = 200;
/// The component versions the default page names, from the tenant's catalog (never copied).
const COMPONENT_VERSIONS: &str = "SELECT key, version FROM component WHERE tenant_id = $1 AND key = ANY($2)";

/// The list's query: cursor pages only (R7).
pub(crate) const LIST: Policy = Policy::new().cursor();
/// A view and a record page admit no query parameter (R6, R8).
pub(crate) const NONE: Policy = Policy::NONE;

fn broken(what: &str) -> ApiError {
    ApiError::busy(&format!("agent view: {what}"))
}

fn view_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "VIEW_NOT_FOUND", "View not found")
}

fn collection_not_found(collection: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        core_metadata::collection_schema::COLLECTION_NOT_FOUND,
        format!("No collection named '{collection}'"),
    )
}

fn invalid(parameter: &str, detail: &str) -> ApiError {
    ApiError::from(
        ErrorObject::new(StatusCode::BAD_REQUEST, INVALID_QUERY, detail)
            .with_source(Source::Parameter(parameter.to_owned())),
    )
}

/// Every answer, errors included, is `private, no-store` (R6–R8).
fn answer(result: Result<Response, ApiError>) -> Response {
    no_store(
        result.unwrap_or_else(|error| error.into_response()),
        "private, no-store",
    )
}

/// The caller, then the agent session (R4, R5).
async fn open<'s>(
    state: &'s AuthzState,
    head: &RequestHead,
    slug: &str,
) -> Result<(Caller, AgentSession<'s>), ApiError> {
    let deadline = Instant::now() + BUDGET;
    let caller = state.auth.signed_in(head).await?;
    let delegated = caller.principal.delegation.is_some();
    let views = state.views.as_ref().ok_or_else(|| broken("not wired"))?;
    let session = views
        .admit_for_agent(&subject(&caller, slug.to_owned()), delegated, deadline)
        .await?;
    Ok((caller, session))
}

/// R18: the name and path of every enabled route of `area` the caller's manifest lists, sorted by
/// name: the manifest's route filter (`conforming`, `visible_routes`, then `opened_routes`), with
/// each view target admitted as a page (R4 without the offer), on the caller's meet.
async fn routes(
    state: &AuthzState,
    caller: &Caller,
    session: &mut AgentSession<'_>,
    area: &str,
) -> Result<Vec<Value>, ApiError> {
    let registry = state.pipeline.registry();
    let (Some(route_collection), Some(component_collection)) = (registry.get(UI_ROUTES), registry.get(COMPONENTS))
    else {
        return Err(broken("a collection of the manifest is missing"));
    };
    let read = |e: core_metadata::WriteError| ApiError::busy(&e);
    let route_rows = store::list(&mut Tx::Tenant(session.tx()), route_collection)
        .await
        .map_err(read)?;
    let component_rows = store::list_fields(
        &mut Tx::Tenant(session.tx()),
        component_collection,
        ui_manifest::COMPONENT_FIELDS,
    )
    .await
    .map_err(read)?;
    let setup_views = crate::views::setup_views(session.tx()).await.map_err(read)?;
    let schemas = crate::api::manifest_schemas(registry);
    let route_rows = ui_manifest::conforming(UI_ROUTES, route_rows, &schemas.routes);
    let route_rows = ui_manifest::visible_routes(
        route_rows,
        &caller.principal.user_type,
        &ui_manifest::setup_keys(&component_rows),
        &setup_views.iter().map(String::as_str).collect(),
        |name| registry.is_setup_grade(name),
    );
    let route_rows = ui_manifest::opened_routes(route_rows, area, |name| caller.principal.has(name));
    let targets: BTreeSet<&str> = route_rows.iter().filter_map(view_target).collect();
    let admitted: BTreeSet<String> = if targets.is_empty() {
        BTreeSet::new()
    } else {
        let names: Vec<&str> = targets.into_iter().collect();
        session
            .admit(&names, false, AgentRule::Page)
            .await?
            .into_iter()
            .map(|view| view.name)
            .collect()
    };
    let mut listed: Vec<(String, String)> = route_rows
        .iter()
        .filter(|row| view_target(row).is_none_or(|name| admitted.contains(name)))
        .filter_map(|row| {
            let name = row.get("name")?.as_str()?;
            let path = row.get("path")?.as_str()?;
            Some((name.to_owned(), path.to_owned()))
        })
        .collect();
    listed.sort();
    listed.dedup();
    Ok(listed
        .into_iter()
        .map(|(name, path)| json!({"name": name, "path": path}))
        .collect())
}

/// A route's or slot's view target, if it names one.
fn view_target(row: &Record) -> Option<&str> {
    let target = row.get("target")?;
    if target.get("kind")?.as_str()? != "view" {
        return None;
    }
    target.get("ref")?.as_str()
}

/// R7's query: `page[size]` (1–200, default 50) and `page[after]`; anything else is `400`.
fn list_query(query: &QueryParams) -> Result<(usize, Option<String>), ApiError> {
    let mut size = DEFAULT_PAGE_SIZE;
    let mut after = None;
    for (name, value) in query.pairs() {
        match name.as_str() {
            "page[size]" => {
                size = value
                    .parse::<usize>()
                    .ok()
                    .filter(|size| (1..=MAX_PAGE_SIZE).contains(size))
                    .ok_or_else(|| invalid(name, "page[size] is an integer from 1 to 200"))?;
            }
            "page[after]" => after = Some(value.clone()),
            _ => return Err(invalid(name, "This parameter is not supported here")),
        }
    }
    Ok((size, after))
}

/// `GET /{slug}/api/agent-views` (R7).
pub(crate) async fn list(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Response {
    answer(list_views(&state, &head, &slug, &query).await)
}

async fn list_views(
    state: &AuthzState,
    head: &RequestHead,
    slug: &str,
    query: &QueryParams,
) -> Result<Response, ApiError> {
    let (size, after) = list_query(query)?;
    let (_caller, mut session) = open(state, head, slug).await?;
    let admitted = session.admit(&[], true, AgentRule::Offered).await?;
    let mut rows = session.definitions(&admitted).await?;
    session.finish().await?;
    rows.sort_by(|a, b| {
        a.display_name
            .cmp(&b.display_name)
            .then_with(|| a.admitted.name.cmp(&b.admitted.name))
    });
    let start = match &after {
        None => 0,
        Some(after) => {
            rows.iter()
                .position(|row| &row.admitted.name == after)
                .ok_or_else(|| invalid("page[after]", "page[after] names no listed view"))?
                + 1
        }
    };
    let links = LinkBuilder::new(slug);
    let page: Vec<&AgentDefinition> = rows.iter().skip(start).take(size).collect();
    let more = rows.len() > start + page.len();
    let data: Vec<Value> = page
        .iter()
        .map(|row| {
            json!({
                "type": AGENT_VIEWS,
                "id": row.admitted.name,
                "attributes": {
                    "displayName": row.display_name,
                    "description": row.description,
                    "params": core_views::route_params(&row.definition),
                },
                "links": {"self": links.path(&["agent-views", &row.admitted.name])},
            })
        })
        .collect();
    let base = links.path(&["agent-views"]);
    let next = match (more, page.last()) {
        (true, Some(last)) => Value::String(format!("{base}?page[size]={size}&page[after]={}", last.admitted.name)),
        _ => Value::Null,
    };
    let body = json!({"data": data, "links": {"self": base, "next": next}});
    Ok(document(StatusCode::OK, body))
}

/// `GET /{slug}/api/agent-views/{name}` (R6).
pub(crate) async fn one(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name)): Path<(String, String)>,
) -> Response {
    answer(one_view(&state, &head, &slug, &name).await)
}

async fn one_view(state: &AuthzState, head: &RequestHead, slug: &str, name: &str) -> Result<Response, ApiError> {
    let (caller, mut session) = open(state, head, slug).await?;
    let admitted = session.admit(&[name], false, AgentRule::Offered).await?;
    let Some(view) = admitted.into_iter().find(|view| view.name == name) else {
        return Err(view_not_found());
    };
    let area = view.area;
    let row = session
        .definitions(std::slice::from_ref(&view))
        .await?
        .pop()
        .ok_or_else(|| broken("the admitted view has no row"))?;
    let routes = routes(state, &caller, &mut session, area).await?;
    session.finish().await?;
    let links = LinkBuilder::new(slug);
    let body = json!({"data": {
        "type": AGENT_VIEWS,
        "id": name,
        "attributes": {
            "contractVersion": 1,
            "displayName": row.display_name,
            "description": row.description,
            "area": area,
            "viewVersion": row.admitted.version,
            "contentHash": row.content_hash,
            "params": core_views::route_params(&row.definition),
            "definition": row.definition,
            "routes": routes,
        },
        "links": {"self": links.path(&["agent-views", name])},
    }});
    Ok(document(StatusCode::OK, body))
}

/// `GET /{slug}/api/agent-record-pages/{collection}` (R8).
pub(crate) async fn record_page(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, collection)): Path<(String, String)>,
) -> Response {
    answer(one_record_page(&state, &head, &slug, &collection).await)
}

async fn one_record_page(
    state: &AuthzState,
    head: &RequestHead,
    slug: &str,
    collection: &str,
) -> Result<Response, ApiError> {
    let (caller, mut session) = open(state, head, slug).await?;
    let registry = state.pipeline.registry();
    // As `getRecord` decides it: a non-system collection the caller reads on the meet. The read
    // is the compiled bundle's decision, the record gate's and `/api/me/permissions`'s, so a
    // delegated caller keeps a read its user has through a held permission (`VIEW_ALL_DATA`).
    // Only without the bundle does the access model decide.
    let inputs = crate::access::load(session.tx(), registry, &caller.principal)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let bundled = state
        .authorization
        .as_ref()
        .and_then(|authorization| authorization.allows(&caller.principal, collection, Action::Read));
    let readable = inputs.collections.iter().any(|c| {
        c.name == collection
            && !c.system
            && registry.get(collection).is_none()
            && bundled.unwrap_or_else(|| crate::access::crud(&inputs.grants, &inputs.catalog, c).read)
    });
    if !readable {
        return Err(collection_not_found(collection));
    }
    let slots = registry
        .get(ui_manifest::UI_SLOT_ASSIGNMENTS)
        .ok_or_else(|| broken("ui-slot-assignments is missing"))?;
    let slot_rows = store::list(&mut Tx::Tenant(session.tx()), slots)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let candidates =
        ui_manifest::record_page_candidates(slot_rows, caller.principal.profile_name.as_deref(), collection);
    let names: Vec<&str> = candidates
        .iter()
        .filter_map(view_target)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let admitted: Vec<AgentAdmitted> = if names.is_empty() {
        Vec::new()
    } else {
        session.admit(&names, false, AgentRule::Page).await?
    };
    let admitted_names: BTreeSet<&str> = admitted.iter().map(|view| view.name.as_str()).collect();
    let winner = ui_manifest::record_page_winner(
        candidates
            .into_iter()
            .filter(|row| view_target(row).is_some_and(|name| admitted_names.contains(name)))
            .collect(),
    );
    let winner = winner.as_ref().and_then(view_target).map(str::to_owned);
    let mut attributes = match winner.and_then(|name| admitted.iter().find(|view| view.name == name).cloned()) {
        Some(view) => {
            let row = session
                .definitions(std::slice::from_ref(&view))
                .await?
                .pop()
                .ok_or_else(|| broken("the admitted page has no row"))?;
            json!({
                "page": "assigned",
                "view": view.name,
                "viewVersion": row.admitted.version,
                "contentHash": row.content_hash,
                "definition": row.definition,
            })
        }
        None => {
            let definition = default_page(state, &mut session, collection).await?;
            json!({"page": "default", "view": null, "definition": definition})
        }
    };
    attributes["params"] = json!(["id"]);
    attributes["routes"] = Value::Array(routes(state, &caller, &mut session, "app").await?);
    session.finish().await?;
    let links = LinkBuilder::new(slug);
    let body = json!({"data": {
        "type": AGENT_RECORD_PAGES,
        "id": collection,
        "attributes": attributes,
        "links": {"self": links.path(&["agent-record-pages", collection])},
    }});
    Ok(document(StatusCode::OK, body))
}

/// R8's default page: one `kn.page` holding one `kn.record-detail` of `collection`, `id` bound to
/// the route, with [`RECORD_ROUTE`]'s `routes`, `actions` and `slots` read from that route row
/// and the component versions from the tenant's catalog, so it is the shell's default page.
async fn default_page(state: &AuthzState, session: &mut AgentSession<'_>, collection: &str) -> Result<Value, ApiError> {
    let registry = state.pipeline.registry();
    let routes = registry.get(UI_ROUTES).ok_or_else(|| broken("ui-routes is missing"))?;
    let rows = store::find_by(
        &mut Tx::Tenant(session.tx()),
        routes,
        "name",
        &Value::String(RECORD_ROUTE.to_owned()),
    )
    .await
    .map_err(|e| ApiError::busy(&e))?;
    let params = rows
        .first()
        .and_then(|row| row.get("target"))
        .and_then(|target| target.get("params"))
        .cloned()
        .unwrap_or(Value::Null);
    let tenant = session.tx().tenant().as_uuid();
    let versions: Vec<(String, String)> = sqlx::query(COMPONENT_VERSIONS)
        .bind(tenant)
        .bind([PAGE, RECORD_DETAIL])
        .fetch_all(session.tx().conn())
        .await
        .map_err(|e| ApiError::busy(&e))?
        .into_iter()
        .map(|row| Ok((row.try_get("key")?, row.try_get("version")?)))
        .collect::<Result<_, sqlx::Error>>()
        .map_err(|e| ApiError::busy(&e))?;
    let version = |key: &str| {
        versions
            .iter()
            .find(|(found, _)| found == key)
            .map(|(_, version)| version.clone())
            .ok_or_else(|| broken("a record page block is not in the catalog"))
    };
    Ok(default_definition(
        collection,
        &params,
        &version(PAGE)?,
        &version(RECORD_DETAIL)?,
    ))
}

/// The default page's definition, given the route's target params and the two versions.
pub fn default_definition(collection: &str, route_params: &Value, page_version: &str, detail_version: &str) -> Value {
    let mut props = json!({"collection": collection, "id": {"$route": "id"}});
    for key in RECORD_PARAMS {
        if let Some(value) = route_params.get(key) {
            props[key] = value.clone();
        }
    }
    json!({
        "schemaVersion": 1,
        "state": {},
        "sources": {},
        "actions": {},
        "nodes": [{
            "kind": "component",
            "id": "page",
            "type": PAGE,
            "componentVersion": page_version,
            "props": {},
            "slots": {"children": [{
                "kind": "component",
                "id": "record",
                "type": RECORD_DETAIL,
                "componentVersion": detail_version,
                "props": props,
                "slots": {},
                "events": {},
            }]},
            "events": {},
        }],
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::default_definition;

    /// R8: the default page keeps the route's `routes`, `actions` and `slots` and nothing else,
    /// with the collection literal and `id` bound to the route.
    #[test]
    fn the_default_page_reads_the_record_routes_params() {
        let params = json!({
            "collection": {"$route": "collection"},
            "id": {"$route": "id"},
            "routes": {"detail": "core.app.record"},
            "actions": ["core.approvals.submit"],
            "slots": true,
            "other": 1,
        });
        let definition = default_definition("orders", &params, "1.1.0", "1.5.0");
        let detail = &definition["nodes"][0]["slots"]["children"][0];
        assert_eq!(detail["type"], "kn.record-detail");
        assert_eq!(
            detail["props"],
            json!({
                "collection": "orders",
                "id": {"$route": "id"},
                "routes": {"detail": "core.app.record"},
                "actions": ["core.approvals.submit"],
                "slots": true,
            })
        );
        assert_eq!(core_views::route_params(&definition), ["id"]);
    }
}
