//! The table `tenant_module_route` (kn-dev spec p4/06 C7): the derived routes of a tenant's
//! installs, one row per route of an install's `module-routes.json`. Only the routes contributor
//! ([`crate::contributors::routes`]) writes it, in the apply's `TenantTx`. Enable, disable and a
//! notice settle write nothing here: the **served set** is the rows whose install's `status` is
//! `active` (spec p4/03 C21), read in one query joined to `tenant_module` ([`served`] for the
//! edge's tenant document, [`served_of`] for one module's route calls).

use std::collections::{BTreeMap, BTreeSet};

use kn_db::TenantTx;
use kn_routes::Route;
use kn_routes::module::{Answer, InstalledRoutes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

const DELETE: &str = "DELETE FROM tenant_module_route WHERE tenant_id = $1 AND tenant_module_id = $2";
const INSERT: &str = "INSERT INTO tenant_module_route (tenant_id, tenant_module_id, module_id, route_key, definition, \
     answer, request_headers, principal, title) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
const ALL: &str = "SELECT module_id, definition FROM tenant_module_route WHERE tenant_id = $1 \
     ORDER BY module_id COLLATE \"C\", route_key COLLATE \"C\"";
const SERVED_OF: &str = "SELECT m.id, m.version, m.base_url, m.principal_id, m.setting_defaults, m.settings, \
     r.route_key, r.definition, r.answer, r.request_headers, r.principal, r.title \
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

/// Kn-dev spec p4/16: whether a derived route is a `responseMode: stream` download. The derived
/// route is all a platform module's call reads (its `edge_route` row), and
/// [`kn_routes::module::compile`] gives an `http` route an idle timeout only in that mode, so the
/// mode is read from it: an `http` route with `timeouts.idleMs`.
pub fn streams_answer(route: &Route) -> bool {
    route.kind == kn_routes::Kind::Http && route.timeouts.idle_ms.is_some()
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
/// declared answer by route key, `request_headers` each route's declared `requestHeaders`
/// (kn-dev spec p5/14 C4), `principals` the keys of the routes that declare `principal`
/// (kn-dev spec p5/01 C22), and `titles` each declared `title` (kn-dev spec p8/41 R27).
///
/// # Errors
/// The database's refusal, or a route whose id is not `module.<moduleId>.<key>`.
#[expect(clippy::too_many_arguments, reason = "one member per column")]
pub async fn replace(
    tx: &mut TenantTx<'_>,
    install_id: Uuid,
    module_id: &str,
    routes: &[Route],
    answers: &BTreeMap<String, Value>,
    request_headers: &BTreeMap<String, Vec<String>>,
    principals: &BTreeSet<String>,
    titles: &BTreeMap<String, String>,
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
            .bind(principals.contains(key))
            .bind(titles.get(key))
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
    /// Whether it declares `principal: true` (kn-dev spec p5/01 C22): its call carries the
    /// install's acting principal token beside the delegated token (C25). Read from the row for
    /// each call, never from a cached token (review finding 7).
    pub principal: bool,
    /// Its declared `title` (kn-dev spec p8/41 R27): what the consent page adds to the module's.
    pub title: Option<String>,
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
        Option<bool>,
        Option<String>,
    );
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Row> = sqlx::query_as(SERVED_OF)
        .bind(tenant)
        .bind(module_id)
        .fetch_all(tx.conn())
        .await?;
    let mut served: Option<Served> = None;
    for (
        install_id,
        version,
        base_url,
        principal_id,
        defaults,
        own,
        key,
        definition,
        answer,
        request_headers,
        principal,
        title,
    ) in rows
    {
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
                principal: principal.unwrap_or(false),
                title,
            });
        }
    }
    Ok(served)
}

/// The resource route a resource URI names (kn-dev spec p8/07 C11, C13, C21; kn-protocol
/// `schemas/internal/oauth-resource.v1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OauthResource {
    /// The resource URI, as built from the route row (C2).
    pub resource: String,
    /// The installed module.
    pub module_id: String,
    /// The install.
    pub install_id: Uuid,
    /// The install's service principal.
    pub principal_id: Uuid,
    /// The installed version's name, for the consent page, with the route's own title when it has
    /// one ([`resource_title`]).
    pub title: String,
    /// The route's permission.
    pub permission: String,
}

/// The module id a resource URI of the tenant `slug` names: the segment after
/// `{public base}/{slug}/modules/` (C2's builder); `None` when `resource` is not below it.
fn resource_module<'a>(public_base: &str, slug: &str, resource: &'a str) -> Option<&'a str> {
    // The builder with a one-letter module id gives the prefix every resource URI shares.
    let probe = kn_routes::module::resource_uri(public_base, slug, "x", "/")?;
    let prefix = probe.strip_suffix('x')?;
    let rest = resource.strip_prefix(prefix)?;
    let module_id = rest.split('/').next()?;
    kn_routes::module::is_module_id(module_id).then_some(module_id)
}

/// The most characters of a resource's title (`oauth-resource.v1`).
const MAX_RESOURCE_TITLE: usize = 200;

/// What the consent page calls a resource (kn-dev spec p8/41 R27): the module's title, or its id
/// when it has none, then the route's own. The module's always comes first, so a route cannot pose
/// as something else, and is the one cut when both do not fit.
fn resource_title(module: &str, module_id: &str, route: Option<&str>) -> String {
    let module = if module.trim().is_empty() { module_id } else { module };
    let after = route.map(|route| format!(": {route}")).unwrap_or_default();
    let room = MAX_RESOURCE_TITLE.saturating_sub(after.chars().count());
    let mut title: String = module.chars().take(room).collect();
    title.push_str(&after);
    title
}

/// Kn-dev spec p8/07 C11: the resource route of an `active` install of this tenant whose resource
/// URI ([`kn_routes::module::route_resource_uri`] from `public_base` and `slug`) equals `resource`
/// after [`kn_routes::module::normalize_resource`], and whose row carries `oauthResource: true`;
/// read in `tx`, nothing written. `None` for anything else.
///
/// # Errors
/// The database's refusal, or a stored route that is not one.
pub async fn oauth_resource(
    tx: &mut TenantTx<'_>,
    public_base: &str,
    slug: &str,
    resource: &str,
) -> Result<Option<OauthResource>, RouteStoreError> {
    let resource = kn_routes::module::normalize_resource(resource);
    let Some(module_id) = resource_module(public_base, slug, resource) else {
        return Ok(None);
    };
    let Some(served) = served_of(tx, module_id).await? else {
        return Ok(None);
    };
    let Some((uri, permission, route_title)) = served.routes.iter().find_map(|found| {
        let route = &found.route;
        if !route.oauth_resource || route.acts_for.is_none() {
            return None;
        }
        let uri = kn_routes::module::route_resource_uri(public_base, slug, route)?;
        (uri == resource).then(|| (uri, route.permission.clone(), found.title.clone()))
    }) else {
        return Ok(None);
    };
    let Some(install) = crate::installs::store::by_module(tx, module_id, false).await? else {
        return Ok(None);
    };
    let title = resource_title(&install.name, module_id, route_title.as_deref());
    Ok(Some(OauthResource {
        resource: uri,
        module_id: module_id.to_owned(),
        install_id: served.install_id,
        principal_id: served.principal_id,
        title,
        permission: permission.unwrap_or_else(|| "API_ACCESS".to_owned()),
    }))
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
        // A stored route is never sufficient for the native capability. Recheck the current
        // distribution manifest in the same registry read used by the route proxy.
        if module_id == kn_jose::guest_media::MODULE
            && kn_jose::guest_media::GuestMediaAdmission::for_key(&key).is_some()
            && (!version.manifest.as_ref().is_some_and(|manifest| {
                manifest.get("publicMedia").and_then(Value::as_bool) == Some(true)
                    && crate::manifest::source_problems(manifest, crate::manifest::Source::Seed).is_empty()
            }) || kn_routes::guest_media_operation(&route).is_none())
        {
            continue;
        }
        routes.push(ServedRoute {
            key,
            route,
            redirect_hosts: None,
            // A platform route's row is the edge's: it lists no request header.
            request_headers: Vec::new(),
            // A platform module's own call carries no token at all (kn-dev spec p5/01 C25 (4)).
            principal: false,
            title: None,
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

/// The routes distribution platform modules serve every tenant ([`platform_served`]), for the
/// view checks and the UI manifest's `moduleRoutes` (kn-dev spec p4/16): one source, so the
/// client and the server agree. Each read opens its own labelled `PlatformTx`: `edge_route` and
/// `module_version` have no tenant policy.
#[derive(Clone, Debug)]
pub struct PlatformRoutes {
    db: kn_db::Db,
}

impl PlatformRoutes {
    /// The provider over `db`.
    #[must_use]
    pub fn new(db: kn_db::Db) -> Self {
        Self { db }
    }

    async fn read(&self, modules: Option<&[String]>) -> Result<Vec<core_authz::views::PlatformRoute>, String> {
        let distribution: Vec<String> = match modules {
            Some(modules) => modules.to_vec(),
            None => crate::seed::distribution()
                .map(|set| set.iter().map(|m| m.id.clone()).collect())
                .unwrap_or_default(),
        };
        let mut ptx = self
            .db
            .begin_platform_read(crate::store::REGISTRY_READ)
            .await
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for module in &distribution {
            let Some(served) = platform_served(&mut ptx, module).await.map_err(|e| e.to_string())? else {
                continue;
            };
            for route in served.routes {
                let definition = serde_json::to_value(&route.route).map_err(|e| e.to_string())?;
                out.push((served.module_id.clone(), route.key, definition));
            }
        }
        ptx.commit().await.map_err(|e| e.to_string())?;
        Ok(out)
    }
}

impl core_authz::views::PlatformModuleRoutes for PlatformRoutes {
    fn served<'a>(
        &'a self,
        modules: Option<&'a [String]>,
    ) -> futures::future::BoxFuture<'a, Result<Vec<core_authz::views::PlatformRoute>, String>> {
        Box::pin(self.read(modules))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Kn-dev spec p8/07 C2, C11: the module id a resource URI names, from the one builder; a
    /// URI of another base, slug or shape names none.
    #[test]
    fn resource_module_reads_the_builders_prefix() {
        let base = "https://Kelta.example.com:443/";
        assert_eq!(
            resource_module(base, "acme", "https://kelta.example.com/acme/modules/kn-mcp"),
            Some("kn-mcp")
        );
        assert_eq!(
            resource_module(base, "acme", "https://kelta.example.com/acme/modules/kn-mcp/mcp"),
            Some("kn-mcp")
        );
        for other in [
            "https://kelta.example.com/other/modules/kn-mcp",
            "https://KELTA.example.com/acme/modules/kn-mcp",
            "https://kelta.example.com:443/acme/modules/kn-mcp",
            "https://kelta.example.com/acme/modules/",
            "https://kelta.example.com/acme/api/kn-mcp",
            "https://kelta.example.com/acme/modules/Kn_Mcp",
        ] {
            assert_eq!(resource_module(base, "acme", other), None, "{other}");
        }
        assert_eq!(
            resource_module("not a base", "acme", "https://kelta.example.com/acme/modules/kn-mcp"),
            None
        );
    }

    /// Kn-dev spec p8/41 R27: the module's title stays in front, and is cut so that both fit.
    #[test]
    fn resource_title_names_the_route_after_the_module() {
        assert_eq!(resource_title("Kelta MCP", "kn-mcp", None), "Kelta MCP");
        assert_eq!(
            resource_title("Kelta MCP", "kn-mcp", Some("workspace setup")),
            "Kelta MCP: workspace setup"
        );
        assert_eq!(
            resource_title(" ", "kn-mcp", Some("workspace setup")),
            "kn-mcp: workspace setup"
        );
        assert_eq!(resource_title(&"é".repeat(300), "kn-mcp", None), "é".repeat(200));
        let route = "x".repeat(kn_routes::module::MAX_TITLE_CHARS);
        let both = resource_title(&"é".repeat(300), "kn-mcp", Some(&route));
        assert_eq!(both, format!("{}: {route}", "é".repeat(118)));
        assert_eq!(both.chars().count(), 200);
    }

    /// Kn-dev spec p4/16: a `responseMode: stream` route's derived route streams its answer; a
    /// buffered `http` route and an `sse` route do not.
    #[test]
    fn stream_mode_is_read_from_the_derived_route() {
        let file = |mode: Option<&str>, kind: &str| {
            let mut route = json!({"key": "content", "path": "/content", "methods": ["GET"],
                "auth": "required", "permission": "API_ACCESS", "kind": kind});
            if let Some(mode) = mode {
                route["responseMode"] = json!(mode);
            }
            let bytes = serde_json::to_vec(&json!({"formatVersion": 1, "routes": [route]})).unwrap();
            kn_routes::module::compile("acc-x", &kn_routes::module::check(&bytes).unwrap())
        };
        assert!(streams_answer(&file(Some("stream"), "http")[0]));
        assert!(!streams_answer(&file(Some("buffered"), "http")[0]));
        assert!(!streams_answer(&file(None, "http")[0]));
        assert!(!streams_answer(&file(None, "sse")[0]));
    }
}
