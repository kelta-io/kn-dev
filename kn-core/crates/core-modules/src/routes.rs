//! The table `tenant_module_route` (kn-dev spec p4/06 C7): the derived routes of a tenant's
//! installs, one row per route of an install's `module-routes.json`. Only the routes contributor
//! ([`crate::contributors::routes`]) writes it, in the apply's `TenantTx`. Enable, disable and a
//! notice settle write nothing here: the **served set** is the rows whose install's `status` is
//! `active` (spec p4/03 C21), read in one query joined to `tenant_module` ([`served`] for the
//! edge's tenant document, [`served_of`] for one module's route calls).

use std::collections::BTreeMap;

use kn_db::TenantTx;
use kn_routes::Route;
use kn_routes::module::{Answer, InstalledRoutes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

const DELETE: &str = "DELETE FROM tenant_module_route WHERE tenant_id = $1 AND tenant_module_id = $2";
const INSERT: &str = "INSERT INTO tenant_module_route (tenant_id, tenant_module_id, module_id, route_key, definition, \
     answer, request_headers) VALUES ($1, $2, $3, $4, $5, $6, $7)";
const ALL: &str = "SELECT module_id, definition FROM tenant_module_route WHERE tenant_id = $1 \
     ORDER BY module_id COLLATE \"C\", route_key COLLATE \"C\"";
const SERVED_OF: &str = "SELECT m.id, m.version, m.base_url, m.principal_id, m.setting_defaults, m.settings, \
     r.route_key, r.definition, r.answer, r.request_headers \
     FROM tenant_module m \
     LEFT JOIN tenant_module_route r ON r.tenant_id = m.tenant_id AND r.tenant_module_id = m.id \
     WHERE m.tenant_id = $1 AND m.module_id = $2 AND m.status = 'active' \
     ORDER BY r.route_key COLLATE \"C\"";

/// Why a stored route cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum RouteStoreError {
    /// The database refused.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// A stored `definition` is not a kn-routes route. Only the contributor writes the table, so
    /// this is a row a newer release wrote.
    #[error("a stored module route is not a route: {0}")]
    Definition(String),
}

fn route(definition: Value) -> Result<Route, RouteStoreError> {
    serde_json::from_value(definition).map_err(|e| RouteStoreError::Definition(e.to_string()))
}

/// The key of a derived route: what follows `module.<moduleId>.` in its id.
pub fn key_of<'a>(module_id: &str, route: &'a Route) -> Option<&'a str> {
    route
        .id
        .strip_prefix("module.")?
        .strip_prefix(module_id)?
        .strip_prefix('.')
}

/// A route's declared answer as stored (kn-dev spec p4/12 C19): `{"kind": "redirect", "hosts"}`.
pub fn answer_json(answer: &Answer) -> Value {
    match answer {
        Answer::Redirect { hosts } => json!({"kind": "redirect", "hosts": hosts}),
    }
}

/// The hosts of a stored redirect answer; `None` for no answer or a kind this release lacks.
fn redirect_hosts(answer: Option<&Value>) -> Result<Option<Vec<String>>, RouteStoreError> {
    let Some(answer) = answer else {
        return Ok(None);
    };
    let hosts = (answer["kind"] == "redirect")
        .then(|| serde_json::from_value::<Vec<String>>(answer["hosts"].clone()).ok())
        .flatten()
        .filter(|hosts| !hosts.is_empty());
    // An answer kind a newer release wrote must not pass as the module's own bytes.
    hosts
        .map(Some)
        .ok_or_else(|| RouteStoreError::Definition("a stored route answer is not a redirect answer".to_owned()))
}

/// Makes the install's rows exactly `routes` (install and upgrade); `answers` holds each
/// declared answer by route key, and `request_headers` each route's declared `requestHeaders`
/// (kn-dev spec p5/14 C4).
///
/// # Errors
/// The database's refusal, or a route whose id is not `module.<moduleId>.<key>`.
pub async fn replace(
    tx: &mut TenantTx<'_>,
    install_id: Uuid,
    module_id: &str,
    routes: &[Route],
    answers: &BTreeMap<String, Value>,
    request_headers: &BTreeMap<String, Vec<String>>,
) -> Result<(), RouteStoreError> {
    delete(tx, install_id).await?;
    let tenant = tx.tenant().as_uuid();
    for route in routes {
        let key = key_of(module_id, route)
            .ok_or_else(|| RouteStoreError::Definition(format!("{} is not module {module_id}'s", route.id)))?;
        let definition = serde_json::to_value(route).map_err(|e| RouteStoreError::Definition(e.to_string()))?;
        sqlx::query(INSERT)
            .bind(tenant)
            .bind(install_id)
            .bind(module_id)
            .bind(key)
            .bind(definition)
            .bind(answers.get(key))
            .bind(request_headers.get(key).map_or(&[][..], Vec::as_slice))
            .execute(tx.conn())
            .await?;
    }
    Ok(())
}

/// Deletes the install's rows (uninstall); how many there were.
pub async fn delete(tx: &mut TenantTx<'_>, install_id: Uuid) -> Result<u64, RouteStoreError> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query(DELETE)
        .bind(tenant)
        .bind(install_id)
        .execute(tx.conn())
        .await?
        .rows_affected())
}

/// Every install's derived routes, served or not, by module id: what `check_set` reads (C4).
pub async fn all(tx: &mut TenantTx<'_>) -> Result<Vec<(String, Vec<Route>)>, RouteStoreError> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(String, Value)> = sqlx::query_as(ALL).bind(tenant).fetch_all(tx.conn()).await?;
    let mut out: Vec<(String, Vec<Route>)> = Vec::new();
    for (module_id, definition) in rows {
        let route = route(definition)?;
        match out.last_mut() {
            Some((last, routes)) if *last == module_id => routes.push(route),
            _ => out.push((module_id, vec![route])),
        }
    }
    Ok(out)
}

/// Runs kn-routes' `check_set` on the tenant's whole set of derived routes (C4), as the edge
/// runs it on each tenant document, so a set the edge refuses cannot commit.
///
/// # Errors
/// The store's refusal, or the first reasons the set is refused.
pub async fn check_set(tx: &mut TenantTx<'_>) -> Result<(), String> {
    let installs = all(tx).await.map_err(|e| e.to_string())?;
    let installs: Vec<InstalledRoutes<'_>> = installs
        .iter()
        .map(|(module_id, routes)| InstalledRoutes { module_id, routes })
        .collect();
    kn_routes::module::check_set(&installs, kn_routes::ApiPrefixes::contract())
        .map_err(|refused| format!("the tenant's module routes are refused: {refused}"))
}

/// The routes of `file` a view may read (kn-dev spec p4/16 G1): each `auth: required` `http`
/// route that takes `GET`, by key, with the count of `*` segments of its path, which a
/// `module-route` source fills from its `params`.
pub fn readable(file: &kn_routes::module::ModuleRoutesFile) -> std::collections::BTreeMap<String, usize> {
    file.routes
        .iter()
        .filter(|route| {
            route.permission().is_some()
                && route.kind == kn_routes::Kind::Http
                && route.methods.contains(&kn_routes::Method::Get)
        })
        .map(|route| {
            (
                route.key.clone(),
                route.path.split('/').filter(|segment| *segment == "*").count(),
            )
        })
        .collect()
}

/// The served set (C7): the derived routes of the tenant's `active` installs, sorted by route id.
/// The edge's tenant document carries exactly this as `moduleRoutes` (C8;
/// [`core_authz::loader::SERVED_MODULE_ROUTES`] is the one query).
pub async fn served(tx: &mut TenantTx<'_>) -> Result<Vec<Value>, RouteStoreError> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query_scalar(core_authz::loader::SERVED_MODULE_ROUTES)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?)
}

/// The resolved settings a route call signs (kn-dev spec p4/12 C33; spec p4/04 C21): each default
/// of the installed version's `module-settings.json` overlaid by the install's own value. `None`
/// when the version declares no setting, so its route claim carries none.
pub fn settings_of(defaults: &Value, own: &Value) -> Option<Map<String, Value>> {
    defaults
        .as_object()
        .is_some_and(|defaults| !defaults.is_empty())
        .then(|| crate::module_settings::resolve(defaults, own))
        .and_then(|resolved| resolved.as_object().cloned())
}

/// An `active` install and the routes it serves: what a route call reads (spec p4/06 C13 (4)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    /// The install.
    pub install_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The version it runs.
    pub version: String,
    /// The version's normalized base URL. A version with routes has one (C2).
    pub base_url: Option<String>,
    /// The install's service principal.
    pub principal_id: Uuid,
    /// The install's resolved settings (spec p4/04 C21), when the installed version declares
    /// any: the route claim's `settings` (kn-dev spec p4/12 C33).
    pub settings: Option<Map<String, Value>>,
    /// Its derived routes, by key.
    pub routes: Vec<ServedRoute>,
}

/// One served route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServedRoute {
    /// The route's key in `module-routes.json`: the `route` claim's `key`.
    pub key: String,
    /// The derived route, as the edge matched it.
    pub route: Route,
    /// The hosts of its declared redirect answer (kn-dev spec p4/12 C19); `None`: the module's
    /// own bytes.
    pub redirect_hosts: Option<Vec<String>>,
    /// Its declared `requestHeaders` (kn-dev spec p5/14 C4): what the call forwards beside spec
    /// p4/06 C14's allowlist. Empty when it lists none.
    pub request_headers: Vec<String>,
}

/// The `active` install of `module_id` and its routes, in one read (C7's query); `None` when the
/// tenant has no install of the module, or it is `pending`, `failed` or `disabled`.
pub async fn served_of(tx: &mut TenantTx<'_>, module_id: &str) -> Result<Option<Served>, RouteStoreError> {
    type Row = (
        Uuid,
        String,
        Option<String>,
        Uuid,
        Value,
        Value,
        Option<String>,
        Option<Value>,
        Option<Value>,
        Option<Vec<String>>,
    );
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Row> = sqlx::query_as(SERVED_OF)
        .bind(tenant)
        .bind(module_id)
        .fetch_all(tx.conn())
        .await?;
    let mut served: Option<Served> = None;
    for (install_id, version, base_url, principal_id, defaults, own, key, definition, answer, request_headers) in rows {
        let entry = served.get_or_insert_with(|| Served {
            install_id,
            module_id: module_id.to_owned(),
            version,
            base_url,
            principal_id,
            settings: settings_of(&defaults, &own),
            routes: Vec::new(),
        });
        if let (Some(key), Some(definition)) = (key, definition) {
            entry.routes.push(ServedRoute {
                key,
                route: route(definition)?,
                redirect_hosts: redirect_hosts(answer.as_ref())?,
                request_headers: request_headers.unwrap_or_default(),
            });
        }
    }
    Ok(served)
}

/// The platform rows of a module's derived routes (kn-dev spec p5/17 C20): `edge_route` rows of
/// owner `module:<moduleId>`, which only the seed writes.
const PLATFORM_ROUTES: &str = "SELECT route FROM edge_route WHERE owner = $1 ORDER BY route_id COLLATE \"C\"";

/// A distribution platform module's routes: what a route call of a module no tenant installs
/// reads (kn-dev spec p5/17 C20; spec p4/06 C13 (4)'s platform branch).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformServed {
    /// The non-withdrawn distribution version's registry row.
    pub version_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The version.
    pub version: String,
    /// Its platform routes, by key.
    pub routes: Vec<ServedRoute>,
}

/// The non-withdrawn distribution version of `module_id` that serves every tenant
/// ([`crate::seed::serves_every_tenant`]: tier `platform`, every capability native) and its
/// platform routes, read in `tx` at the moment of the call; `None` for any other module, a
/// withdrawn one, or one with no route.
///
/// # Errors
/// The database's refusal, or a stored route that is not one.
pub async fn platform_served(
    tx: &mut kn_db::PlatformTx<'_>,
    module_id: &str,
) -> Result<Option<PlatformServed>, RouteStoreError> {
    let Some(version) = crate::store::platform::distribution_of(tx, module_id).await? else {
        return Ok(None);
    };
    if !crate::seed::version_serves_every_tenant(&version) {
        return Ok(None);
    }
    let rows: Vec<Value> = sqlx::query_scalar(PLATFORM_ROUTES)
        .bind(kn_routes::module::owner(module_id))
        .fetch_all(tx.conn())
        .await?;
    let mut routes = Vec::with_capacity(rows.len());
    for definition in rows {
        let route = route(definition)?;
        let key = key_of(module_id, &route)
            .ok_or_else(|| RouteStoreError::Definition(format!("{} is not module {module_id}'s", route.id)))?
            .to_owned();
        routes.push(ServedRoute {
            key,
            route,
            redirect_hosts: None,
            // A platform route's row is the edge's: it lists no request header.
            request_headers: Vec::new(),
        });
    }
    if routes.is_empty() {
        return Ok(None);
    }
    Ok(Some(PlatformServed {
        version_id: version.id,
        module_id: module_id.to_owned(),
        version: version.version,
        routes,
    }))
}
