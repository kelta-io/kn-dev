//! The route table (spec p1/10 → Route registry contract; startup task 4).
//!
//! Core serves the whole table on `GET /internal/edge-routes`. The edge compiles each fetched
//! table and refuses it whole when any entry fails: the JSON Schema, kn-routes' validator (the
//! same function `kn migrate` runs) and the edge's own address check (an upstream named by a
//! route has an address; `kn-shell` is optional). A refused table is logged with its route ids
//! and counted; the current table stays. The table loads once at startup and afterwards changes
//! only in the `edge-routes` config handler (rule 3). A lower fetched `version` is ignored. The
//! swap is atomic: a request runs entirely on the table it started with.

use std::sync::Arc;

use arc_swap::ArcSwapOption;
use kn_nats::config::ConfigDelivery;
use kn_routes::{ApiPrefixes, Base, CustomHosts, Method, Pattern, Problem, Refused, Route, Service, Target, validate};
use serde_json::Value;

use crate::bootstrap::{UpstreamUrl, Upstreams};
use crate::clients::{CallError, CoreApi};
use crate::metrics::metrics;

/// The config resource of the route table (`kn.config.edge-routes.changed`).
pub const EDGE_ROUTES: &str = "edge-routes";

/// One compiled route.
#[derive(Clone, Debug)]
pub struct CompiledRoute {
    /// The route as served.
    pub route: Route,
    /// Its parsed path.
    pub pattern: Pattern,
}

/// The compiled, validated, immutable route table.
#[derive(Clone, Debug)]
pub struct CompiledTable {
    version: i64,
    routes: Vec<CompiledRoute>,
}

/// The result of route matching (Matching 5 and 7).
#[derive(Debug)]
pub enum Found<'a> {
    /// The most specific route that allows the method.
    Route(&'a CompiledRoute),
    /// Patterns matched, none allows the method: `405` with this `Allow` list.
    MethodNotAllowed(Vec<Method>),
    /// No pattern matched: `404`.
    NotFound,
}

fn problem(id: &str, reason: impl Into<String>) -> Problem {
    Problem {
        routes: vec![id.to_owned()],
        reason: reason.into(),
    }
}

/// The address of `service`, if the deployment has one.
pub fn address(upstreams: &Upstreams, service: Service) -> Option<&UpstreamUrl> {
    match service {
        Service::Core => upstreams.core.as_ref(),
        Service::Identity => upstreams.identity.as_ref(),
        Service::Shell => upstreams.shell.as_ref(),
        Service::Notify => upstreams.notify.as_ref(),
        Service::Cli => upstreams.cli.as_ref(),
    }
}

impl CompiledTable {
    /// Compiles the body of `GET /internal/edge-routes`. Every problem is reported, each naming
    /// its route ids.
    pub fn compile(feed: &Value, upstreams: &Upstreams) -> Result<Self, Refused> {
        let mut problems = Vec::new();
        let Some(object) = feed.as_object() else {
            return Err(Refused(vec![problem("<table>", "the feed is not a JSON object")]));
        };
        if let Some(field) = object.keys().find(|k| *k != "version" && *k != "routes") {
            problems.push(problem("<table>", format!("unknown field {field}")));
        }
        let version = object.get("version").and_then(Value::as_i64);
        if version.is_none() {
            problems.push(problem("<table>", "version is missing or not an integer"));
        }
        let mut routes = Vec::new();
        match object.get("routes").and_then(Value::as_array) {
            None => problems.push(problem("<table>", "routes is missing or not an array")),
            Some(entries) => {
                for (index, entry) in entries.iter().enumerate() {
                    match serde_json::from_value::<Route>(entry.clone()) {
                        Ok(route) => routes.push(route),
                        Err(e) => {
                            let id = entry
                                .get("id")
                                .and_then(Value::as_str)
                                .map_or_else(|| format!("<entry {index}>"), str::to_owned);
                            problems.push(problem(&id, format!("does not match the schema: {e}")));
                        }
                    }
                }
            }
        }
        if !problems.is_empty() {
            return Err(Refused(problems));
        }
        Self::from_routes(version.unwrap_or_default(), routes, upstreams)
    }

    /// Validates and compiles `routes`.
    pub fn from_routes(version: i64, routes: Vec<Route>, upstreams: &Upstreams) -> Result<Self, Refused> {
        // Edge and migrate share the published ownership contract (p2/13).
        let mut problems = match validate(&routes, ApiPrefixes::contract()) {
            Ok(()) => Vec::new(),
            Err(Refused(problems)) => problems,
        };
        let mut compiled = Vec::with_capacity(routes.len());
        for route in routes {
            if let Target::Service(service) = route.target
                && service != Service::Shell
                && service != Service::Cli
                && address(upstreams, service).is_none()
            {
                problems.push(problem(
                    &route.id,
                    format!("the upstream {} has no address", service.as_str()),
                ));
            }
            match Pattern::parse(&route.path) {
                Ok(pattern) => compiled.push(CompiledRoute { route, pattern }),
                Err(e) => problems.push(problem(&route.id, e)),
            }
        }
        if problems.is_empty() {
            Ok(Self {
                version,
                routes: compiled,
            })
        } else {
            Err(Refused(problems))
        }
    }

    /// Compiles one tenant's derived module routes (kn-dev spec p4/06 C8). The caller ran
    /// `kn_routes::module::check_set` on them; this only parses the patterns. Every route is a
    /// tenant route of the root base, so [`Self::find`] is asked with `Base::Root`, `tenant`.
    pub fn of_module_routes(routes: Vec<Route>) -> Result<Self, Refused> {
        let mut problems = Vec::new();
        let mut compiled = Vec::with_capacity(routes.len());
        for route in routes {
            match Pattern::parse(&route.path) {
                Ok(pattern) => compiled.push(CompiledRoute { route, pattern }),
                Err(e) => problems.push(problem(&route.id, e)),
            }
        }
        if problems.is_empty() {
            Ok(Self {
                version: 0,
                routes: compiled,
            })
        } else {
            Err(Refused(problems))
        }
    }

    /// The table's version.
    pub fn version(&self) -> i64 {
        self.version
    }

    /// Every route.
    pub fn routes(&self) -> impl Iterator<Item = &CompiledRoute> {
        self.routes.iter()
    }

    fn in_scope(route: &Route, base: Base, tenant: bool, with_root: bool) -> bool {
        route.tenant == tenant && (route.base == base || (with_root && !tenant && route.base == Base::Root))
    }

    /// `true` when `segment` is the first literal segment of a route whose `customHosts` is
    /// `kind` (kn-dev spec p9/10 R21 step 3).
    pub fn is_custom_literal(&self, kind: CustomHosts, segment: &str) -> bool {
        self.routes
            .iter()
            .any(|r| r.route.custom_hosts() == kind && r.pattern.first_literal() == Some(segment))
    }

    /// `true` when `segment` is the first literal of a tenantless route of `base` (Matching 2).
    pub fn is_tenantless_literal(&self, base: Base, with_root: bool, segment: &str) -> bool {
        self.routes
            .iter()
            .filter(|r| Self::in_scope(&r.route, base, false, with_root))
            .any(|r| r.pattern.first_literal() == Some(segment))
    }

    /// Matches `rest` among the routes of `base` (tenant or tenantless) for `method`: among the
    /// matching patterns that allow the method, the most specific wins (more literals, then no
    /// `**`, then a method list, then the issuer base). Patterns that match without allowing
    /// the method give `405` with the union of their methods.
    pub fn find(&self, base: Base, tenant: bool, with_root: bool, rest: &[&str], method: Method) -> Found<'_> {
        self.find_kind(base, tenant, with_root, rest, method, None)
    }

    /// [`Self::find`] among the routes whose `customHosts` is `kind` only, when `kind` is set
    /// (a custom host, kn-dev spec p9/10 R21).
    pub fn find_kind(
        &self,
        base: Base,
        tenant: bool,
        with_root: bool,
        rest: &[&str],
        method: Method,
        kind: Option<CustomHosts>,
    ) -> Found<'_> {
        let matching: Vec<&CompiledRoute> = self
            .routes
            .iter()
            .filter(|r| Self::in_scope(&r.route, base, tenant, with_root) && r.pattern.matches(rest))
            .filter(|r| kind.is_none_or(|kind| r.route.custom_hosts() == kind))
            .collect();
        if matching.is_empty() {
            return Found::NotFound;
        }
        let best = matching.iter().filter(|r| r.route.allows(method)).max_by(|a, b| {
            a.pattern
                .specificity(&b.pattern)
                .then_with(|| a.route.methods.is_some().cmp(&b.route.methods.is_some()))
                .then_with(|| (a.route.base == Base::Issuer).cmp(&(b.route.base == Base::Issuer)))
                .then_with(|| b.route.id.cmp(&a.route.id))
        });
        match best {
            Some(route) => Found::Route(route),
            None => Found::MethodNotAllowed(
                Method::ALL
                    .into_iter()
                    .filter(|m| matching.iter().any(|r| r.route.allows(*m)))
                    .collect(),
            ),
        }
    }
}

/// Why a load or a handler failed. The handler's error makes the dispatcher redeliver
/// `reloaded` (finding 19).
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    /// Core gave no usable answer.
    #[error("route table fetch failed: {0}")]
    Fetch(#[from] CallError),
    /// The table was refused; the current one stays.
    #[error("route table refused: {0}")]
    Refused(Refused),
}

/// The route registry.
#[derive(Clone)]
pub struct RouteRegistry {
    core: Arc<dyn CoreApi>,
    upstreams: Upstreams,
    current: Arc<ArcSwapOption<CompiledTable>>,
    apply: Arc<tokio::sync::Mutex<()>>,
}

impl std::fmt::Debug for RouteRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteRegistry")
            .field("version", &self.current().map(|t| t.version()))
            .finish_non_exhaustive()
    }
}

/// Every route id a refusal names, once each.
pub fn refused_ids(refused: &Refused) -> String {
    let mut ids: Vec<&str> = refused
        .0
        .iter()
        .flat_map(|p| p.routes.iter().map(String::as_str))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.join(", ")
}

impl RouteRegistry {
    /// An empty registry over `core`; `upstreams` are the addresses of the address check.
    pub fn new(core: Arc<dyn CoreApi>, upstreams: Upstreams) -> Self {
        Self {
            core,
            upstreams,
            current: Arc::new(ArcSwapOption::empty()),
            apply: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// The current table (`None` before the first load).
    pub fn current(&self) -> Option<Arc<CompiledTable>> {
        self.current.load_full()
    }

    /// Whether the first load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.current.load().is_some()
    }

    async fn fetch(&self) -> Result<CompiledTable, RegistryError> {
        let feed = self.core.edge_routes().await?;
        CompiledTable::compile(&feed, &self.upstreams).map_err(|refused| {
            tracing::error!(
                routes = %refused_ids(&refused),
                problems = %refused,
                "route table refused; the current table is kept"
            );
            metrics().route_table_rejected();
            RegistryError::Refused(refused)
        })
    }

    /// The startup load (startup task 4). It builds the table once; afterwards only
    /// [`RouteRegistry::apply`] changes it.
    pub async fn load(&self) -> Result<(), RegistryError> {
        let _apply = self.apply.lock().await;
        if self.current.load().is_some() {
            return Ok(());
        }
        let table = self.fetch().await?;
        tracing::info!(
            version = table.version(),
            routes = table.routes.len(),
            "route table loaded"
        );
        self.current.store(Some(Arc::new(table)));
        Ok(())
    }

    /// The `edge-routes` handler (rule 3): refetches the whole table on a change or `reloaded`.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), RegistryError> {
        if !delivery.is_reloaded() && delivery.collection() != Some(EDGE_ROUTES) {
            return Ok(());
        }
        let _apply = self.apply.lock().await;
        let Some(current) = self.current.load_full() else {
            // Not loaded yet: the startup load reads the change.
            return Ok(());
        };
        let table = self.fetch().await?;
        if table.version() < current.version() {
            tracing::info!(
                fetched = table.version(),
                held = current.version(),
                "older route table ignored"
            );
            return Ok(());
        }
        if table.version() != current.version() {
            tracing::info!(
                version = table.version(),
                routes = table.routes.len(),
                "route table replaced"
            );
        }
        self.current.store(Some(Arc::new(table)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::StatusCode;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};
    use kn_routes::{Auth, top_level_segments};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, FakeCore};

    fn upstreams() -> Upstreams {
        testing::upstreams()
    }

    fn changed() -> ConfigDelivery {
        config_delivery(EDGE_ROUTES, None, Uuid::now_v7(), ConfigChange::Updated)
    }

    fn refused(feed: Value) -> Refused {
        CompiledTable::compile(&feed, &upstreams()).unwrap_err()
    }

    fn with(route: Value) -> Value {
        let mut feed = testing::route_feed(1);
        feed["routes"].as_array_mut().unwrap().push(route);
        feed
    }

    #[test]
    fn table_from_feed_compiles() {
        let table = CompiledTable::compile(&testing::route_feed(7), &upstreams()).unwrap();
        assert_eq!(table.version(), 7);
        assert!(table.routes().any(|r| r.route.id == "core.api"));
        assert!(table.routes().any(|r| r.route.id == "edge.robots"));
    }

    #[test]
    fn notify_contract_requires_its_own_address_and_never_falls_back_to_core() {
        let feed = testing::notify_route_feed(8);
        let addresses = upstreams();
        let table = CompiledTable::compile(&feed, &addresses).unwrap();
        // kn-notify's package routes, by id: the JSON:API routes need a credential; the
        // unsubscribe page and the SES feedback route (kn-dev spec p5/13 C8, C14) are public.
        let mut owned: Vec<_> = table
            .routes()
            .filter(|r| r.route.owner == "kn-notify")
            .map(|r| (r.route.id.as_str(), r.route.auth))
            .collect();
        owned.sort_unstable_by_key(|(id, _)| *id);
        assert_eq!(
            owned,
            [
                ("notify.api", Auth::Required),
                ("notify.channel-usage.list", Auth::Required),
                ("notify.email-messages.get", Auth::Required),
                ("notify.email-messages.list", Auth::Required),
                ("notify.email-messages.send", Auth::Required),
                ("notify.notifications.send", Auth::Required),
                ("notify.push-devices.list", Auth::Required),
                ("notify.push-devices.register", Auth::Required),
                ("notify.push-messages.get", Auth::Required),
                ("notify.push-messages.send", Auth::Required),
                ("notify.ses-feedback", Auth::Public),
                ("notify.unsubscribe", Auth::Public),
            ]
        );
        assert!(
            table
                .routes()
                .filter(|r| r.route.owner == "kn-notify")
                .all(|r| r.route.target == Target::Service(Service::Notify))
        );
        // The public pages match their own routes, never core's.
        for (rest, method, id) in [
            (&["notify", "unsubscribe"][..], Method::Get, "notify.unsubscribe"),
            (&["notify", "unsubscribe"][..], Method::Head, "notify.unsubscribe"),
            (&["notify", "unsubscribe"][..], Method::Post, "notify.unsubscribe"),
            (&["notify", "ses-feedback"][..], Method::Post, "notify.ses-feedback"),
        ] {
            match table.find(Base::Root, true, false, rest, method) {
                Found::Route(route) => {
                    assert_eq!(route.route.id, id);
                    assert_eq!(route.route.target, Target::Service(Service::Notify));
                }
                _ => panic!("{rest:?} {method:?} did not match {id}"),
            }
        }
        assert_eq!(
            address(&addresses, Service::Notify).unwrap().authority(),
            "127.0.0.1:18084"
        );
        let mut missing = addresses;
        missing.notify = None;
        let refused = CompiledTable::compile(&feed, &missing).unwrap_err();
        assert!(refused.to_string().contains("kn-notify has no address"));
        assert!(address(&missing, Service::Core).is_some());
    }

    /// kn-dev spec p8/06 R5(d): kn-identity's package splits the grant row, so a delegated read of
    /// a grant (`GET`) carries no `session-only` tag while its revoke (`DELETE`) keeps it, and the
    /// grants list (`GET` only) drops it. Read from kn-identity's package in place.
    #[test]
    fn connected_app_grant_get_and_delete_are_split() {
        let package: Value = serde_json::from_str(include_str!(
            "../../../../kn-protocol/modules/kn-identity/package/routes.json"
        ))
        .unwrap();
        let mut feed = testing::route_feed(9);
        let routes = feed["routes"].as_array_mut().unwrap();
        routes.retain(|r| r["owner"] != "kn-identity");
        for route in package["routes"].as_array().unwrap() {
            let mut route = route.clone();
            route["owner"] = package["owner"].clone();
            routes.push(route);
        }
        let table = CompiledTable::compile(&feed, &upstreams()).unwrap();
        let tags = |rest: &[&str], method: Method| match table.find(Base::Issuer, true, false, rest, method) {
            Found::Route(route) => (route.route.id.clone(), route.route.tags.clone()),
            _ => panic!("{rest:?} {method:?} matched no route"),
        };
        let session_only = |tags: &[String]| tags.iter().any(|t| t == "session-only");
        let id = "019a7a10-0000-7000-8000-000000000001";
        let (get, get_tags) = tags(&["connected-app-grants", id], Method::Get);
        let (delete, delete_tags) = tags(&["connected-app-grants", id], Method::Delete);
        let (list, list_tags) = tags(&["connected-app-grants"], Method::Get);
        assert_ne!(get, delete, "GET and DELETE are two rows");
        assert!(!session_only(&get_tags), "{get}: {get_tags:?}");
        assert!(session_only(&delete_tags), "{delete}: {delete_tags:?}");
        assert!(!session_only(&list_tags), "{list}: {list_tags:?}");
        // The secrets stay session-only on every method.
        for method in [Method::Get, Method::Delete] {
            let (secret, secret_tags) = tags(&["connected-app-secrets", id], method);
            assert!(session_only(&secret_tags), "{secret}: {secret_tags:?}");
        }
    }

    #[test]
    fn conflict_is_refused() {
        let refused = refused(with(json!({
            "id": "other.api", "owner": "other", "base": "root", "tenant": true, "path": "/api/**",
            "target": {"service": "kn-core"}, "auth": "required", "permission": "API_ACCESS"
        })));
        assert!(refused_ids(&refused).contains("core.api"));
        assert!(refused_ids(&refused).contains("other.api"));
    }

    #[test]
    fn unknown_upstream_is_refused() {
        // Not in the schema's enum.
        let refused = refused(with(json!({
            "id": "x.files", "owner": "x", "base": "root", "tenant": true, "path": "/files/**",
            "target": {"service": "kn-files"}, "auth": "required"
        })));
        assert_eq!(refused_ids(&refused), "x.files");
        // In the enum, without an address.
        let mut no_identity = upstreams();
        no_identity.identity = None;
        let refused = CompiledTable::compile(&testing::route_feed(1), &no_identity).unwrap_err();
        assert!(refused.to_string().contains("kn-identity has no address"), "{refused}");
        // kn-shell is optional.
        let mut no_shell = upstreams();
        no_shell.shell = None;
        assert!(CompiledTable::compile(&testing::route_feed(1), &no_shell).is_ok());
        // kn-cli is optional.
        let mut no_cli = upstreams();
        no_cli.cli = None;
        assert!(CompiledTable::compile(&testing::route_feed(1), &no_cli).is_ok());
    }

    #[test]
    fn internal_or_actuator_after_slug_is_refused() {
        for path in ["/internal/**", "/actuator/health"] {
            let refused = refused(with(json!({
                "id": "x.leak", "owner": "x", "base": "root", "tenant": true, "path": path,
                "target": {"service": "kn-core"}, "auth": "public"
            })));
            assert_eq!(refused_ids(&refused), "x.leak", "{path}");
        }
    }

    #[test]
    fn api_prefix_not_in_the_contract_list_is_refused() {
        let refused = refused(with(json!({
            "id": "identity.api", "owner": "kn-identity", "base": "root", "tenant": true,
            "path": "/api/sessions/**", "target": {"service": "kn-identity"}, "auth": "required"
        })));
        assert_eq!(refused_ids(&refused), "identity.api");
    }

    #[test]
    fn public_with_permission_is_refused() {
        let refused = refused(with(json!({
            "id": "x.public", "owner": "x", "base": "root", "tenant": true, "path": "/open/**",
            "target": {"service": "kn-core"}, "auth": "public", "permission": "API_ACCESS"
        })));
        assert_eq!(refused_ids(&refused), "x.public");
        let refused = refused_ids(&refused_with_forward_credentials());
        assert_eq!(refused, "x.forward");
    }

    fn refused_with_forward_credentials() -> Refused {
        refused(with(json!({
            "id": "x.forward", "owner": "x", "base": "root", "tenant": true, "path": "/open/**",
            "target": {"service": "kn-core"}, "auth": "required", "forwardCredentials": true
        })))
    }

    /// kn-dev spec p2/02 E1: a `ws` route is accepted when it is GET-only, targets a service,
    /// needs auth and keeps CORS at the edge; anything else refuses the table.
    #[test]
    fn ws_route_is_accepted() {
        let table = CompiledTable::compile(&testing::route_feed(1), &upstreams()).unwrap();
        let socket = table.routes().find(|r| r.route.id == "realtime.socket").unwrap();
        assert_eq!(socket.route.kind, kn_routes::Kind::Ws);
        let ws = |change: Value| {
            let mut route = json!({
                "id": "x.socket", "owner": "x", "base": "root", "tenant": true, "path": "/socket",
                "methods": ["GET"], "target": {"service": "kn-core"}, "auth": "required", "kind": "ws"
            });
            for (key, value) in change.as_object().unwrap() {
                route[key] = value.clone();
            }
            with(route)
        };
        assert!(CompiledTable::compile(&ws(json!({})), &upstreams()).is_ok());
        for bad in [
            json!({"methods": ["GET", "POST"]}),
            json!({"methods": null}),
            json!({"auth": "optional"}),
            json!({"cors": "upstream"}),
            json!({"target": {"handler": "not-found"}}),
        ] {
            assert_eq!(refused_ids(&refused(ws(bad.clone()))), "x.socket", "{bad}");
        }
    }

    fn table(routes: Value) -> CompiledTable {
        CompiledTable::compile(&json!({"version": 1, "routes": routes}), &upstreams()).unwrap()
    }

    fn route(id: &str, path: &str, methods: Option<&[&str]>) -> Value {
        let mut route = json!({
            "id": id, "owner": "x", "base": "root", "tenant": true, "path": path,
            "target": {"service": "kn-core"}, "auth": "required"
        });
        if let Some(methods) = methods {
            route["methods"] = json!(methods);
        }
        route
    }

    fn found_id(table: &CompiledTable, rest: &[&str], method: Method) -> String {
        match table.find(Base::Root, true, false, rest, method) {
            Found::Route(r) => r.route.id.clone(),
            Found::MethodNotAllowed(allow) => format!("405 {allow:?}"),
            Found::NotFound => "404".into(),
        }
    }

    #[test]
    fn specificity_not_order_decides() {
        let routes = vec![
            route("a.rest", "/api/**", None),
            route("b.admin", "/api/admin/**", None),
            route("c.one", "/api/tenants/*", Some(&["GET", "HEAD"])),
            route("d.any", "/api/*/x", None),
        ];
        let mut reversed = routes.clone();
        reversed.reverse();
        for routes in [routes, reversed] {
            let table = table(Value::Array(routes));
            assert_eq!(found_id(&table, &["api", "users"], Method::Get), "a.rest");
            assert_eq!(found_id(&table, &["api", "admin", "tenants"], Method::Get), "b.admin");
            assert_eq!(found_id(&table, &["api", "tenants", "t1"], Method::Get), "c.one");
            // The method decides between matching patterns: POST falls to the catch-all.
            assert_eq!(found_id(&table, &["api", "tenants", "t1"], Method::Post), "a.rest");
            // No `**` beats `**` at equal literals.
            assert_eq!(found_id(&table, &["api", "y", "x"], Method::Get), "d.any");
            assert_eq!(found_id(&table, &["other"], Method::Get), "404");
        }
        // A pattern that matches but lists other methods is 405 with the union.
        let table = table(json!([route("c.one", "/api/tenants/*", Some(&["GET", "HEAD"]))]));
        assert_eq!(
            found_id(&table, &["api", "tenants", "t1"], Method::Delete),
            "405 [Get, Head]"
        );
    }

    #[tokio::test]
    async fn invalid_table_is_refused_whole_and_old_kept() {
        let core = Arc::new(FakeCore::default());
        let registry = RouteRegistry::new(core.clone(), upstreams());
        core.set_routes(testing::route_feed(1));
        registry.load().await.unwrap();
        let mut bad = with(json!({"id": "x.bad", "owner": "x", "base": "root", "tenant": true,
            "path": "/x", "target": {"service": "kn-core"}, "auth": "public", "kind": "ws"}));
        bad["version"] = json!(2);
        core.set_routes(bad);
        let logs = testing::capture_logs_async(registry.apply(&changed())).await;
        assert!(matches!(logs.0, Err(RegistryError::Refused(_))));
        assert!(logs.1.contains("x.bad"), "{}", logs.1);
        assert_eq!(registry.current().unwrap().version(), 1);
    }

    #[tokio::test]
    async fn older_version_is_ignored() {
        let core = Arc::new(FakeCore::default());
        let registry = RouteRegistry::new(core.clone(), upstreams());
        core.set_routes(testing::route_feed(5));
        registry.load().await.unwrap();
        core.set_routes(testing::route_feed(4));
        registry.apply(&changed()).await.unwrap();
        assert_eq!(registry.current().unwrap().version(), 5);
        core.set_routes(testing::route_feed(6));
        registry.apply(&changed()).await.unwrap();
        assert_eq!(registry.current().unwrap().version(), 6);
        // Another collection's delivery does not refetch.
        let calls = core.route_calls();
        registry
            .apply(&config_delivery("tenants", None, Uuid::now_v7(), ConfigChange::Updated))
            .await
            .unwrap();
        assert_eq!(core.route_calls(), calls);
    }

    #[tokio::test]
    async fn swap_is_atomic_for_in_flight_requests() {
        let core = Arc::new(FakeCore::default());
        let registry = RouteRegistry::new(core.clone(), upstreams());
        core.set_routes(testing::route_feed(1));
        registry.load().await.unwrap();
        let held = registry.current().unwrap();
        let mut next = testing::route_feed(2);
        next["routes"]
            .as_array_mut()
            .unwrap()
            .retain(|r| r["id"] != "core.api.admin");
        core.set_routes(next);
        registry.apply(&changed()).await.unwrap();
        // The request that started on version 1 still sees all of version 1.
        assert_eq!(held.version(), 1);
        assert!(held.routes().any(|r| r.route.id == "core.api.admin"));
        let now = registry.current().unwrap();
        assert_eq!(now.version(), 2);
        assert!(!now.routes().any(|r| r.route.id == "core.api.admin"));
    }

    #[tokio::test]
    async fn reloaded_refetches() {
        let core = Arc::new(FakeCore::default());
        let registry = RouteRegistry::new(core.clone(), upstreams());
        core.set_routes(testing::route_feed(1));
        registry.load().await.unwrap();
        core.set_routes(testing::route_feed(3));
        registry.apply(&reloaded_delivery()).await.unwrap();
        assert_eq!(registry.current().unwrap().version(), 3);
    }

    #[tokio::test]
    async fn failed_fetch_in_handler_is_retried_via_reloaded() {
        let core = Arc::new(FakeCore::default());
        let registry = RouteRegistry::new(core.clone(), upstreams());
        core.set_routes(testing::route_feed(1));
        registry.load().await.unwrap();
        core.set_routes(testing::route_feed(2));
        core.fail_calls(true);
        // The handler returns the error: the dispatcher then delivers `reloaded`.
        let dispatcher = kn_nats::config::ConfigDispatcher::new().on(EDGE_ROUTES, {
            let registry = registry.clone();
            move |delivery| {
                let registry = registry.clone();
                async move { registry.apply(&delivery).await.map_err(Into::into) }
            }
        });
        assert!(dispatcher.deliver(changed()).await.is_err());
        assert_eq!(registry.current().unwrap().version(), 1);
        core.fail_calls(false);
        dispatcher.deliver(reloaded_delivery()).await.unwrap();
        assert_eq!(registry.current().unwrap().version(), 2);
    }

    #[tokio::test]
    async fn shell_routes_without_an_address_answer_503() {
        let edge = testing::EdgeBuilder::new().without_shell().build_loaded().await;
        for path in ["/", "/ui/shell/app.js", "/acme/home"] {
            let Decision::Reply(reply) = edge.decide(&testing::head("GET", path, &[]), Phase::Ready).await else {
                panic!("{path} forwarded");
            };
            assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        }
        // With an address they forward to kn-shell.
        let edge = testing::EdgeBuilder::new().build_loaded().await;
        let Decision::Forward(plan) = edge.decide(&testing::head("GET", "/", &[]), Phase::Ready).await else {
            panic!("/ not forwarded");
        };
        assert_eq!(plan.service, Service::Shell);
    }

    /// Every top-level segment the edge serves is in the reserved set core refuses as a slug
    /// (spec 06 C6), and the table's shape is the one this snapshot records.
    #[test]
    fn route_table_snapshot() {
        let table = CompiledTable::compile(&testing::route_feed(1), &upstreams()).unwrap();
        let routes: Vec<Route> = table.routes().map(|r| r.route.clone()).collect();
        let reserved = top_level_segments(&routes, Some("/auth"));
        for route in table.routes().filter(|r| !r.route.tenant && r.route.base == Base::Root) {
            if let Some(first) = route.pattern.first_literal() {
                assert!(reserved.contains(first), "{} serves /{first}", route.route.id);
            }
        }
        assert_eq!(
            reserved.iter().map(String::as_str).collect::<Vec<_>>(),
            [".well-known", "actuator", "api", "auth", "internal", "robots.txt", "ui"]
        );
        let mut lines: Vec<String> = table
            .routes()
            .map(|r| {
                let route = &r.route;
                let methods = route.methods.as_ref().map_or_else(
                    || "*".to_owned(),
                    |m| m.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(","),
                );
                let target = match route.target {
                    Target::Service(s) => s.as_str().to_owned(),
                    Target::Handler(h) => format!("{h:?}"),
                };
                format!(
                    "{} {:?} tenant={} {} {} -> {} {:?} {} custom-hosts={}",
                    route.id,
                    route.base,
                    route.tenant,
                    route.path,
                    methods,
                    target,
                    route.auth,
                    route.response_headers,
                    route.custom_hosts().as_str()
                )
            })
            .collect();
        lines.sort();
        let expected = [
            "core.api Root tenant=true /api/** * -> kn-core Required api custom-hosts=tenant",
            "core.api.admin Root tenant=true /api/admin/** * -> kn-core Required api custom-hosts=tenant",
            "core.api.me.tokens.mint Root tenant=true /api/me/tokens POST -> kn-core Required api custom-hosts=tenant",
            "core.api.tenants Root tenant=true /api/tenants GET,HEAD -> kn-core Optional api custom-hosts=tenant",
            "core.api.tenants.one Root tenant=true /api/tenants/* GET,HEAD -> kn-core Optional api custom-hosts=tenant",
            "core.bulk-jobs.create Root tenant=true /api/bulk-jobs POST -> kn-core Required api custom-hosts=tenant",
            "core.modules.routes Root tenant=true /modules/** * -> ModuleRoutes Public api custom-hosts=tenant",
            "edge.actuator Root tenant=false /actuator/** * -> NotFound Public api custom-hosts=none",
            "edge.api Root tenant=false /api/** * -> NotFound Public api custom-hosts=none",
            "edge.apple-app-site-association Root tenant=false /.well-known/apple-app-site-association GET,HEAD -> AppleAppSiteAssociation Public cacheable custom-hosts=none",
            "edge.custom-host Root tenant=false /ui/shell/host.json GET,HEAD -> CustomHost Public api custom-hosts=shared",
            "edge.internal Root tenant=false /internal/** * -> NotFound Public api custom-hosts=none",
            "edge.oauth-protected-resource Root tenant=false /.well-known/oauth-protected-resource/** GET -> ProtectedResourceMetadata Public module custom-hosts=none",
            "edge.robots Root tenant=false /robots.txt GET,HEAD -> Robots Public api custom-hosts=shared",
            "identity.claim-links Issuer tenant=true /claim-links POST,OPTIONS -> kn-identity Required identity custom-hosts=none",
            "identity.email-verifications Issuer tenant=true /email-verifications POST,OPTIONS -> kn-identity Required identity custom-hosts=none",
            "identity.revoke Issuer tenant=true /oauth2/revoke POST -> kn-identity Public identity custom-hosts=refresh",
            "identity.tenant Issuer tenant=true /** * -> kn-identity Public identity custom-hosts=none",
            "identity.token Issuer tenant=true /oauth2/token POST -> kn-identity Public identity custom-hosts=refresh",
            "realtime.socket Root tenant=true /ws/realtime GET -> kn-core Required api custom-hosts=tenant",
            "shell.assets Root tenant=false /ui/shell/** GET,HEAD -> kn-shell Public shell custom-hosts=shared",
            "shell.pages Root tenant=true /** GET,HEAD -> kn-shell Public shell custom-hosts=tenant",
            "shell.root Root tenant=false / GET,HEAD -> kn-shell Public shell custom-hosts=none",
        ];
        assert_eq!(lines, expected);
    }
}
