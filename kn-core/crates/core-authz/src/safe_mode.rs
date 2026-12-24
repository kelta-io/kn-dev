//! Safe mode (spec p2/41 → Recovery, R23, C10, Q3; **security path**): the setup screens rendered
//! from the embedded package's seeded admin rows instead of the tenant's, under the edge's
//! `/{slug}` prefix, one prefix, every answer `no-store`:
//!
//! - `GET /api/ui/safe/manifest`: the `ui-manifests` document, built by the same
//!   [`ui_manifest::document`] from `core_model`'s embedded package rows (modules included),
//!   without the view-target filter, which reads the tenant's `ui_view`. Setup access is computed
//!   over the embedded routes, because the tenant's may be the broken ones;
//! - `GET /api/ui/safe/views/{name}`: a `view-renders` document of the embedded view, under the
//!   render's own fences and ticket ([`crate::views::Views::render_packaged`]);
//! - `GET /api/ui/safe/messages`: the embedded `ui-messages` rows as a `ui-message-catalogs`
//!   document (an empty catalog while the type does not exist);
//! - `POST /api/ui/safe/entries`: a `ui-safe-entries` resource; writes the audit event
//!   `ui.safe-mode.entered` through the outbox. The shell enters only after it succeeds.
//!
//! **Eligible** (Q3): a caller with current `CUSTOMIZE_APPLICATION` or an effective platform-admin
//! grant in this tenant. Every other caller gets the same `404 NOT_FOUND`. Nothing here reads a
//! tenant `ui-*` row, and nothing here grants anything: every API call the screens make is
//! authorized as usual.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use core_api::body::{Target, resource_object_value};
use core_api::ui_manifest;
use core_metadata::menus::UI_MENUS;
use core_metadata::packaged;
use core_metadata::store::{self, Record, Tx};
use core_model::SystemCollectionRegistry;
use core_model::components::COMPONENTS;
use core_model::kernel::COLLECTIONS;
use core_model::ui_routes::{UI_ROUTES, UI_SETUP_CATEGORIES};
use core_settings::api::RequestHead;
use kn_jsonapi::{LinkBuilder, Policy, Resource};
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document};
use crate::views::UI_VIEWS;

/// The permission that makes a tenant admin eligible.
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";
/// The entry's resource type.
pub const UI_SAFE_ENTRIES: &str = "ui-safe-entries";
/// The catalog's resource type.
pub const UI_MESSAGE_CATALOGS: &str = "ui-message-catalogs";
/// The message collection, when this binary has it.
pub const UI_MESSAGES: &str = "ui-messages";
/// The audit event of an entry (kn-protocol `event-types.v1.yaml`).
pub const SAFE_MODE_ENTERED: &str = "ui.safe-mode.entered";
/// The locale of the packaged copy.
pub const PACKAGED_LOCALE: &str = "en";

/// The routes admit no query parameter.
pub(crate) const NONE: Policy = Policy::NONE;

/// Whether the caller may enter safe mode in its tenant (Q3).
pub fn eligible(caller: &Caller) -> bool {
    let principal = &caller.principal;
    principal.user_type == "INTERNAL"
        && principal.status == "ACTIVE"
        && (principal.has(CUSTOMIZE_APPLICATION) || principal.platform_admin)
}

fn not_found() -> ApiError {
    ApiError::not_found("Not found")
}

/// A signed-in eligible caller, or the uniform `404`. A credential bound below the root comes
/// this far only where the tree gate admitted it (kn-dev spec p9/04 R14).
async fn eligible_caller(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    if eligible(&caller) {
        Ok(caller)
    } else {
        Err(not_found())
    }
}

fn collection<'r>(registry: &'r SystemCollectionRegistry, name: &str) -> Result<&'r core_model::Collection, ApiError> {
    registry
        .get(name)
        .ok_or_else(|| ApiError::internal(&format!("the {name} collection is missing")))
}

/// The packaged rows of `name`; none when this binary has no such collection.
fn rows(registry: &SystemCollectionRegistry, name: &str) -> Vec<Record> {
    registry
        .get(name)
        .map(|c| packaged::rows(registry, c))
        .unwrap_or_default()
}

/// The names of the packaged views of area `setup` (any area but exactly `app`).
fn setup_views(registry: &SystemCollectionRegistry) -> Vec<String> {
    rows(registry, UI_VIEWS)
        .into_iter()
        .filter(|row| row.get("area").and_then(Value::as_str) != Some("app"))
        .filter_map(|row| row.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// The packaged copy: key → text of the packaged locale (spec p2/41 → Copy). Setup copy is
/// included: every eligible caller has setup access.
fn messages(registry: &SystemCollectionRegistry) -> Map<String, Value> {
    rows(registry, UI_MESSAGES)
        .into_iter()
        .filter(|row| {
            row.get("locale")
                .and_then(Value::as_str)
                .is_some_and(|l| l.eq_ignore_ascii_case(PACKAGED_LOCALE))
        })
        .filter_map(|row| Some((row.get("key")?.as_str()?.to_owned(), row.get("text")?.clone())))
        .collect()
}

/// The catalog's version: SHA-256 of the canonical JSON of `messages` (`ui-manifest.v1`'s
/// `messagesVersion`).
fn messages_version(messages: &Map<String, Value>) -> String {
    let value = Value::Object(messages.clone());
    core_model::canonical::sha256_hex(core_model::canonical::to_canonical_string(&value).as_bytes())
}

/// The packaged routes the caller may receive (`visible_routes` over the packaged catalog keys).
fn routes_for(caller: &Caller, registry: &SystemCollectionRegistry, components: &[Record]) -> Vec<Record> {
    let names = setup_views(registry);
    let routes = ui_manifest::visible_routes(
        rows(registry, UI_ROUTES),
        &caller.principal.user_type,
        &ui_manifest::setup_keys(components),
        &names.iter().map(String::as_str).collect(),
        |name| registry.is_setup_grade(name),
    );
    // Kn-dev spec p9/07 R35: below the root, the node-admin area's setup routes only.
    ui_manifest::at_binding(routes, caller.binding.is_root(caller.principal.tenant_id.as_uuid()))
}

/// `GET /{slug}/api/ui/safe/manifest`.
pub(crate) async fn manifest(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let caller = eligible_caller(&state, &head).await?;
    let registry = state.pipeline.registry();
    let (definitions, components) = (collection(registry, COLLECTIONS)?, collection(registry, COMPONENTS)?);
    // The tenant's collections and component catalog (not `ui-*` rows) and the caller's access.
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:safe_mode"))
        .await?;
    let read = async {
        let collection_rows = store::list(&mut Tx::Tenant(&mut tx), definitions).await?;
        let component_rows = store::list(&mut Tx::Tenant(&mut tx), components).await?;
        let inputs = crate::access::load(&mut tx, registry, &caller.principal)
            .await
            .map_err(core_metadata::WriteError::Database)?;
        Ok::<_, core_metadata::WriteError>((collection_rows, component_rows, inputs))
    }
    .await;
    let (collection_rows, component_rows, inputs) = match read {
        Ok(rows) => rows,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let body = safe_document(&slug, &caller, registry, &collection_rows, &component_rows, &|name| {
        inputs
            .collections
            .iter()
            .any(|c| c.name == name && crate::access::crud(&inputs.grants, &inputs.catalog, c).read)
    })
    .map_err(|e| ApiError::internal(&e))?;
    Ok(crate::views::no_store(document(StatusCode::OK, body), "no-store"))
}

/// The safe manifest of `caller` from the packaged `ui-*` rows of `registry` and the tenant's
/// `collections` and `components` rows. It takes no tenant `ui-*` row at all.
pub(crate) fn safe_document(
    slug: &str,
    caller: &Caller,
    registry: &SystemCollectionRegistry,
    collection_rows: &[Record],
    component_rows: &[Record],
    readable: &dyn Fn(&str) -> bool,
) -> Result<Value, kn_jsonapi::DocumentError> {
    let held = |name: &str| caller.principal.has(name);
    let route_rows = routes_for(caller, registry, component_rows);
    let slot_rows = ui_manifest::applicable(
        rows(registry, ui_manifest::UI_SLOT_ASSIGNMENTS),
        caller.principal.profile_name.as_deref(),
        ui_manifest::opens_setup(&route_rows, held),
    );
    let slot_rows = ui_manifest::resolve(slot_rows);
    let menu_rows: Vec<Record> = rows(registry, UI_MENUS)
        .into_iter()
        .filter(|row| row.get("ownerId").is_none_or(Value::is_null))
        .collect();
    let menus = ui_manifest::MenuRows {
        shared: &menu_rows,
        favorites: None,
        collections: collection_rows,
        components: component_rows,
        readable,
    };
    let mut body = ui_manifest::document(
        slug,
        caller.principal.user_id,
        &route_rows,
        &rows(registry, UI_SETUP_CATEGORIES),
        &menus,
        &slot_rows,
        &[],
        None,
        held,
    )?;
    ui_manifest::wire_ids(&mut body, registry.prefixes());
    let mut extra = Map::new();
    extra.insert("messagesVersion".into(), json!(messages_version(&messages(registry))));
    extra.insert("safeModeAvailable".into(), json!(true));
    Ok(ui_manifest::with_attributes(body, extra))
}

/// `GET /{slug}/api/ui/safe/views/{name}`.
pub(crate) async fn view(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name)): Path<(String, String)>,
) -> Response {
    let answer = render(&state, &head, slug, &name).await;
    crate::views::no_store(answer.unwrap_or_else(|e| e.into_response()), "private, no-store")
}

async fn render(state: &AuthzState, head: &RequestHead, slug: String, name: &str) -> Result<Response, ApiError> {
    let deadline = Instant::now() + crate::views::BUDGET;
    let caller = eligible_caller(state, head).await?;
    let registry = state.pipeline.registry();
    let refused = || ApiError::new(StatusCode::NOT_FOUND, "VIEW_NOT_FOUND", "View not found");
    let row = rows(registry, UI_VIEWS)
        .into_iter()
        .find(|row| row.get("name").and_then(Value::as_str) == Some(name))
        .ok_or_else(refused)?;
    let held = |permission: &str| caller.principal.has(permission);
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:safe_mode"))
        .await?;
    let components = store::list(&mut Tx::Tenant(&mut tx), collection(registry, COMPONENTS)?).await;
    tx.commit().await?;
    let setup_access = ui_manifest::opens_setup(&routes_for(&caller, registry, &components?), held);
    let views = state
        .views
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"view admission: not wired"))?;
    let links = LinkBuilder::new(&slug);
    let rendered = views
        .render_packaged(
            &crate::views::subject(&caller, slug),
            name,
            &row,
            setup_access,
            deadline,
        )
        .await?;
    let mut body = rendered.body;
    body["data"]["links"] = json!({"self": links.path(&["ui", "safe", "views", name])});
    Ok(document(StatusCode::OK, body))
}

/// `GET /{slug}/api/ui/safe/messages`.
pub(crate) async fn catalog(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    eligible_caller(&state, &head).await?;
    let links = LinkBuilder::new(&slug);
    let data = Resource::new(UI_MESSAGE_CATALOGS, PACKAGED_LOCALE)
        .attribute("locale", json!(PACKAGED_LOCALE))
        .attribute("messages", Value::Object(messages(state.pipeline.registry())))
        .self_link(links.path(&["ui", "safe", "messages"]))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    Ok(crate::views::no_store(
        document(StatusCode::OK, json!({ "data": data })),
        "no-store",
    ))
}

/// `POST /{slug}/api/ui/safe/entries`: the body is a `ui-safe-entries` resource with no
/// attributes; the answer carries `enteredAt`. The audit event commits with nothing else.
pub(crate) async fn enter(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let caller = eligible_caller(&state, &head).await?;
    let parsed: Value = serde_json::from_slice(&body).map_err(|_| ApiError::invalid("The body is not JSON"))?;
    // A foreign type is `409 TYPE_CONFLICT`, as on every create (spec p2/40).
    resource_object_value(parsed.clone(), Target::Create(UI_SAFE_ENTRIES))?;
    if parsed["data"]["attributes"]
        .as_object()
        .is_some_and(|attributes| !attributes.is_empty())
    {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            "A safe-mode entry has no attributes",
            "/data/attributes",
        ));
    }
    let actor = core_metadata::Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let queue = state
        .pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"this action needs the audit queue"))?;
    let event = core_metadata::audit::builder(SAFE_MODE_ENTERED, &actor, None, caller.client.as_ref())
        .details(&json!({}))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:safe_mode"))
        .await?;
    let pending = match core_metadata::audit::record(queue, &mut Tx::Tenant(&mut tx), event).await {
        Ok(pending) => pending,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let entered = jiff::Timestamp::now().to_string();
    let id = uuid::Uuid::now_v7().to_string();
    let _ = slug;
    let data = Resource::new(UI_SAFE_ENTRIES, id)
        .attribute("enteredAt", json!(entered))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    // `x-kn-no-location`: an entry has no GET.
    Ok(crate::views::no_store(
        document(StatusCode::CREATED, json!({ "data": data })),
        "no-store",
    ))
}

/// The keys of every packaged `ui-*` collection safe mode reads, for the test that proves it reads
/// no tenant row of them.
pub const PACKAGED_TYPES: [&str; 6] = [
    UI_ROUTES,
    UI_SETUP_CATEGORIES,
    UI_MENUS,
    ui_manifest::UI_SLOT_ASSIGNMENTS,
    UI_VIEWS,
    UI_MESSAGES,
];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;

    fn registry() -> SystemCollectionRegistry {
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
        SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    }

    #[test]
    fn the_packaged_setup_views_include_the_seeded_ones() {
        let registry = registry();
        let names: BTreeSet<String> = setup_views(&registry).into_iter().collect();
        assert!(names.contains("core.views"), "{names:?}");
    }
}
