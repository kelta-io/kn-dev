//! Explicit lifecycle wiring (rule 6): the native module behind kn-service's listener, its
//! tenant check, the config subscription, the module task and the shutdown step. Serve opens no
//! database (kn-dev spec p5/14 C20).
use crate::cache::{CONFIG_NAMES, CatalogCache, Follower, INVALIDATION_FILTERS};
use crate::config::Config;
use crate::settings::McpSettings;
use crate::transport::Mcp;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use futures::future::BoxFuture;
use http::StatusCode;
use kn_config::{Live, Secret};
use kn_module::Module;
use kn_module::installs::{KeyRefresh, KeyRefreshSender, TenantCheck, TenantCheckError};
use kn_nats::config::{ConfigDelivery, ConfigDispatcher};
use kn_nats::streams::KN_INVAL;
use kn_nats::{Broadcast, BroadcastSettings, Delivery, Nats};
use kn_service::{
    BackgroundTask, BoxError, HealthCheck, HealthStatus, Routes, ShutdownPhase, ShutdownStep,
    StartupTask, Timings,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tower::ServiceExt as _;
use url::Url;
use uuid::Uuid;

/// Where the module is mounted on the service's listener: the native address core calls is
/// `{listener}/modules/kn-mcp` (the `KN_NATIVE_MODULE_URLS` entry, spec p4/07 C16), and a route
/// call is `{native address}/routes{rest}` (spec C2).
pub const BASE_PATH: &str = "/modules/kn-mcp";
/// The route `mcp` (path `/`) with an empty rest: the public path `/{slug}/modules/kn-mcp`.
pub const ROUTE_PATH: &str = "/modules/kn-mcp/routes";
/// The route `mcp` with the rest `/`: the public path `/{slug}/modules/kn-mcp/`.
pub const MCP_PATH: &str = "/modules/kn-mcp/routes/";
/// The route `mcp-admin`: the public path `/{slug}/modules/kn-mcp/admin` (kn-dev spec p8/41 R14).
pub const ADMIN_PATH: &str = "/modules/kn-mcp/routes/admin";
/// The module protocol's health call (spec p4/04 C30).
pub const HEALTH_PATH: &str = "/modules/kn-mcp/health";
/// The `ConfigChanged` collection of core's module-call signing keys.
pub const KEYS_CONFIG: &str = "module-signing-keys";
/// The module's startup task.
pub const MODULE_TASK: &str = "mcp module";
/// The config subscription task.
pub const CONFIG_TASK: &str = "mcp settings events";

/// The catalog cache's config follower.
pub const CATALOG_CONFIG_TASK: &str = "mcp catalog config events";
/// The catalog cache's invalidation follower.
pub const CATALOG_TASK: &str = "mcp catalog invalidations";

/// The built module and its router, set once by [`MODULE_TASK`].
#[derive(Clone, Default)]
pub struct Slot(Arc<OnceLock<(Module, axum::Router)>>);

impl Slot {
    fn set(&self, module: Module) {
        let router = module.router();
        let _ = self.0.set((module, router));
    }

    /// The module's router, once built.
    pub fn router(&self) -> Option<axum::Router> {
        self.0.get().map(|(_, router)| router.clone())
    }

    /// Whether the module is built.
    pub fn is_built(&self) -> bool {
        self.0.get().is_some()
    }
}

/// The routes on kn-service's listener, each forwarded to the module router below
/// [`BASE_PATH`]: `GET` and `POST` of the routes `mcp` and `mcp-admin` (spec C6, C8), and health. A call before
/// the module is built builds it first ([`build_module`]: the issuer may be a setting set after
/// startup); `503` while it cannot be built.
pub fn routes(parts: Arc<ModuleParts>) -> Routes {
    Routes::new()
        .get(ROUTE_PATH, forward)
        .post(ROUTE_PATH, forward)
        .get(MCP_PATH, forward)
        .post(MCP_PATH, forward)
        .get(ADMIN_PATH, forward)
        .post(ADMIN_PATH, forward)
        .get(HEALTH_PATH, forward)
        .with_state(parts)
}

async fn forward(State(parts): State<Arc<ModuleParts>>, mut request: Request) -> Response {
    let router = match parts.slot.router() {
        Some(router) => router,
        None => match build_module(&parts).map(|()| parts.slot.router()) {
            Ok(Some(router)) => router,
            Ok(None) | Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        },
    };
    let path_and_query = request
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_owned())
        .unwrap_or_default();
    let Some(rest) = path_and_query.strip_prefix(BASE_PATH) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match rest.parse::<http::Uri>() {
        Ok(uri) => *request.uri_mut() = uri,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    }
    match router.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

/// Core's tenant read (`GET {core}/internal/tenants/{id}`): admitted when `ACTIVE`.
pub struct CoreTenants {
    http: reqwest::Client,
    core: Url,
    token: Secret<String>,
}

impl CoreTenants {
    /// The check against core at `core`.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(core: Url, token: Secret<String>) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()?,
            core,
            token,
        })
    }
}

impl TenantCheck for CoreTenants {
    fn active(&self, tenant_id: Uuid) -> BoxFuture<'_, Result<bool, TenantCheckError>> {
        Box::pin(async move {
            let mut url = self.core.clone();
            url.set_path(&format!("/internal/tenants/{tenant_id}"));
            let response = self
                .http
                .get(url)
                .bearer_auth(self.token.expose())
                .send()
                .await
                .map_err(|_| "core's tenant read is unavailable".to_owned())?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(false);
            }
            if !response.status().is_success() {
                return Err(format!(
                    "core's tenant read answered {}",
                    response.status().as_u16()
                ));
            }
            let tenant: serde_json::Value = response
                .json()
                .await
                .map_err(|_| "core's tenant read answered no tenant".to_owned())?;
            Ok(tenant.get("status").and_then(serde_json::Value::as_str) == Some("ACTIVE"))
        })
    }
}

/// Process timings from the shared `service.*` settings.
pub fn timings(settings: &McpSettings) -> Live<Timings> {
    let settings = settings.settings().clone();
    Live::from_fn(move || {
        let v = settings.platform();
        let d = Timings::default();
        Timings {
            drain_delay: v.millis_or("service.shutdown.drain-delay-ms", d.drain_delay),
            shutdown_deadline: v.millis_or("service.shutdown.deadline-ms", d.shutdown_deadline),
            health_check_timeout: v
                .millis_or("service.health.check-timeout-ms", d.health_check_timeout),
            backoff_initial: v.millis_or("service.startup.backoff-initial-ms", d.backoff_initial),
            backoff_max: v.millis_or("service.startup.backoff-max-ms", d.backoff_max),
        }
    })
}

fn telemetry(settings: &McpSettings) {
    if let Some(controls) = kn_telemetry::controls() {
        let values = settings.platform();
        let v = values.view();
        if let Ok(filter) = v.get::<String>("service.log-filter") {
            let _ = controls.set_log_filter(&filter);
        }
        if let Ok(ratio) = v.get::<f64>(crate::settings::SAMPLE_RATIO) {
            controls.set_sample_ratio(ratio);
        }
    }
}

/// One settings delivery (rule 3): the registry reloads.
///
/// # Errors
/// The registry could not be reloaded; the delivery is retried.
pub async fn on_settings(
    delivery: &ConfigDelivery,
    settings: &McpSettings,
) -> Result<(), BoxError> {
    settings.apply(delivery).await?;
    telemetry(settings);
    Ok(())
}

/// The dispatcher of [`config_task`] (rule 3): the settings, with the catalog cache's bounds, and
/// the module-call keys change in these handlers.
fn config_handlers(
    settings: &McpSettings,
    keys: KeyRefreshSender,
    cache: &CatalogCache,
) -> ConfigDispatcher {
    let mut dispatcher = ConfigDispatcher::new().on(KEYS_CONFIG, move |_delivery| {
        keys.refresh();
        async { Ok(()) }
    });
    for name in kn_settings::CONFIG_NAMES {
        let (settings, cache) = (settings.clone(), cache.clone());
        dispatcher = dispatcher.on(name, move |delivery| {
            let (settings, cache) = (settings.clone(), cache.clone());
            async move {
                on_settings(&delivery, &settings).await?;
                cache.on_limits();
                Ok(())
            }
        });
    }
    dispatcher
}

/// The dispatcher of [`catalog_config_task`]: what each part of a caller's catalog is read from
/// (kn-dev spec p8/37 R11).
fn catalog_handlers(cache: &CatalogCache) -> ConfigDispatcher {
    CONFIG_NAMES
        .iter()
        .fold(ConfigDispatcher::new(), |dispatcher, name| {
            let cache = cache.clone();
            dispatcher.on(name, move |delivery| {
                cache.on_config(&delivery);
                async { Ok(()) }
            })
        })
}

/// The broadcast followers' timings, from the shared `events.*` settings.
fn broadcast_settings(settings: &McpSettings) -> Live<BroadcastSettings> {
    let view = settings.settings().clone();
    Live::from_fn(move || {
        let v = view.platform();
        let d = BroadcastSettings::default();
        BroadcastSettings {
            idle_heartbeat: v.millis_or("events.broadcast.idle-heartbeat-ms", d.idle_heartbeat),
            subscribe_retry: v.millis_or("events.subscribe.retry-ms", d.subscribe_retry),
        }
    })
}

/// The config follower: the platform settings and the module-call keys (spec C3, C20).
pub fn config_task(
    nats: Nats,
    settings: McpSettings,
    keys: KeyRefreshSender,
    loaded: Arc<AtomicBool>,
    cache: &CatalogCache,
) -> BackgroundTask {
    let dispatcher = config_handlers(&settings, keys, cache);
    let broadcast = broadcast_settings(&settings);
    let view = settings.settings().clone();
    let backstop = Live::from_fn(move || {
        view.platform()
            .seconds_or(kn_settings::BACKSTOP_KEY, kn_settings::BACKSTOP_DEFAULT)
    });
    BackgroundTask::restartable(CONFIG_TASK, move |cancel| {
        let (nats, dispatcher, broadcast, backstop, loaded, settings) = (
            nats.clone(),
            dispatcher.clone(),
            broadcast.clone(),
            backstop.clone(),
            loaded.clone(),
            settings.clone(),
        );
        async move {
            loaded.store(false, Ordering::Release);
            let subscription = dispatcher
                .subscribe(&nats, "kn-mcp-config", broadcast, &cancel)
                .await?
                .with_initial_reload()
                .with_backstop(backstop)
                .with_resynchronized(Arc::new(move || loaded.store(true, Ordering::Release)));
            settings.settings().load().await?;
            telemetry(&settings);
            subscription.run(cancel).await;
            Ok(())
        }
    })
}

/// Tells the cache a follower stopped, when dropped (kn-dev spec p8/37 R12).
struct Unheard(CatalogCache, Follower);

impl Drop for Unheard {
    fn drop(&mut self) {
        self.0.lost(self.1);
    }
}

/// The `KN_CONFIG` follower of the catalog cache (kn-dev spec p8/37 R11, R12), apart from
/// [`config_task`]: that one's backstop reloads while the connection is down too, and a cache that
/// took it for a resynchronization would keep parts whose changes it does not hear. Here a
/// `reloaded` delivery comes only from a subscription that is live again.
pub fn catalog_config_task(
    nats: Nats,
    settings: &McpSettings,
    cache: CatalogCache,
) -> BackgroundTask {
    let dispatcher = catalog_handlers(&cache);
    let broadcast = broadcast_settings(settings);
    BackgroundTask::restartable(CATALOG_CONFIG_TASK, move |cancel| {
        let (nats, dispatcher, broadcast, cache) = (
            nats.clone(),
            dispatcher.clone(),
            broadcast.clone(),
            cache.clone(),
        );
        async move {
            // Whatever ends this follower, the cache stops with it.
            let _stopped = Unheard(cache.clone(), Follower::Config);
            let (lost, discarded) = (cache.clone(), cache.clone());
            dispatcher
                .subscribe(&nats, "kn-mcp-catalog-config", broadcast, &cancel)
                .await?
                .with_initial_reload()
                .with_invalidation(Arc::new(move || lost.lost(Follower::Config)))
                .with_discarded(Arc::new(move || discarded.discarded()))
                .with_resynchronized(Arc::new(move || cache.synchronized(Follower::Config)))
                .run(cancel)
                .await;
            Ok(())
        }
    })
}

/// The `KN_INVAL` follower of the catalog cache (kn-dev spec p8/37 R11, R12): a user's or an org
/// node's change drops the entries it touches. The cache holds nothing until both followers run,
/// so the service is ready without them.
pub fn catalog_task(nats: Nats, settings: &McpSettings, cache: CatalogCache) -> BackgroundTask {
    let broadcast = broadcast_settings(settings);
    BackgroundTask::restartable(CATALOG_TASK, move |cancel| {
        let (nats, broadcast, cache) = (nats.clone(), broadcast.clone(), cache.clone());
        async move {
            let _stopped = Unheard(cache.clone(), Follower::Invalidations);
            let (lost, discarded) = (cache.clone(), cache.clone());
            let follower = Broadcast::subscribe(
                &nats,
                KN_INVAL,
                INVALIDATION_FILTERS.map(str::to_owned).to_vec(),
                "kn-mcp-catalog-inval",
                broadcast,
                &cancel,
            )
            .await?
            .with_invalidation(Arc::new(move || lost.lost(Follower::Invalidations)))
            .with_discarded(Arc::new(move || discarded.discarded()));
            // The subscription is live and nothing is kept yet: a first reload needs no event.
            on_invalidation(&cache, &Delivery::Reloaded);
            follower
                .run(cancel, move |delivery| {
                    on_invalidation(&cache, &delivery);
                    async { Ok::<(), std::convert::Infallible>(()) }
                })
                .await;
            Ok(())
        }
    })
}

/// One `KN_INVAL` delivery: the cache drops what it touches, and a reload resynchronizes it.
fn on_invalidation(cache: &CatalogCache, delivery: &Delivery) {
    cache.on_invalidation(delivery);
    if matches!(delivery, Delivery::Reloaded) {
        cache.synchronized(Follower::Invalidations);
    }
}

/// What [`module_task`] builds the module from.
pub struct ModuleParts {
    /// The bootstrap values.
    pub config: Config,
    /// The internal token (the module-call JWKS).
    pub internal_token: Secret<String>,
    /// The settings (the issuer, when `KN_MODULE_ISSUER` is unset).
    pub settings: McpSettings,
    /// Set once the initial config reload completed.
    pub loaded: Arc<AtomicBool>,
    /// The MCP endpoint's handlers.
    pub mcp: Mcp,
    /// The tenant check.
    pub tenants: Arc<CoreTenants>,
    /// The key refresh receiver, taken by the build.
    pub refresh: Mutex<Option<KeyRefresh>>,
    /// Where the module goes.
    pub slot: Slot,
}

struct SharedTenants(Arc<CoreTenants>);

impl TenantCheck for SharedTenants {
    fn active(&self, tenant_id: Uuid) -> BoxFuture<'_, Result<bool, TenantCheckError>> {
        self.0.active(tenant_id)
    }
}

/// Why the module cannot be built yet.
#[derive(Debug)]
pub enum BuildError {
    /// The initial configuration reload has not completed.
    Pending,
    /// `KN_MODULE_ISSUER` is unset and so is `platform.public-base-url`: the module-call issuer
    /// is unknown until an operator sets it, which needs no restart.
    NoIssuer,
    /// The module configuration or build failed.
    Failed(BoxError),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pending => f.write_str("MCP initial configuration reload is pending"),
            Self::NoIssuer => f.write_str(
                "platform.public-base-url is not set: the module-call issuer is unknown",
            ),
            Self::Failed(error) => write!(f, "{error}"),
        }
    }
}

/// Builds the module once, when the settings loaded and its issuer is known. A second caller
/// waits for the first; a built module is kept.
///
/// # Errors
/// [`BuildError`]: nothing is built.
pub fn build_module(parts: &ModuleParts) -> Result<(), BuildError> {
    let mut refresh = parts
        .refresh
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if parts.slot.is_built() {
        return Ok(());
    }
    if !(parts.settings.settings().is_loaded() && parts.loaded.load(Ordering::Acquire)) {
        return Err(BuildError::Pending);
    }
    let issuer = if parts.config.has_issuer() {
        None
    } else {
        Some(
            parts
                .settings
                .platform()
                .module_issuer()
                .ok_or(BuildError::NoIssuer)?,
        )
    };
    let config = parts
        .config
        .module(issuer.as_deref(), &parts.internal_token)
        .map_err(|error| BuildError::Failed(BoxError::from(error.to_string())))?;
    let refresh = refresh.take().ok_or_else(|| {
        BuildError::Failed(BoxError::from("the module build was already attempted"))
    })?;
    let module = parts
        .mcp
        .clone()
        .register(Module::builder(config, crate::package::version_files()))
        .tenant_check(SharedTenants(parts.tenants.clone()))
        .key_refresh(refresh)
        .build()
        .map_err(|error| BuildError::Failed(BoxError::from(error.to_string())))?;
    parts.slot.set(module);
    Ok(())
}

/// Builds the module once the settings loaded (its issuer may be a setting), then serves it.
/// Without an issuer the process still becomes ready: the module's routes answer `503` and the
/// first call after `platform.public-base-url` is set builds it ([`routes`]).
pub fn module_task(parts: Arc<ModuleParts>) -> StartupTask {
    StartupTask::new(MODULE_TASK, move || {
        let parts = parts.clone();
        async move {
            match build_module(&parts) {
                Ok(()) => Ok(()),
                Err(BuildError::NoIssuer) => {
                    tracing::warn!(
                        "platform.public-base-url is not set: kn-mcp's routes answer 503 until it is"
                    );
                    Ok(())
                }
                Err(error) => Err(BoxError::from(error.to_string())),
            }
        }
    })
}

/// Health: the broker connection.
pub fn health(nats: Nats) -> HealthCheck {
    HealthCheck::new("nats", move || {
        let up = nats.is_connected();
        async move {
            if up {
                HealthStatus::Up
            } else {
                HealthStatus::OutOfService
            }
        }
    })
}

/// The split binary's health listener on `address`: kn-service's health routes only.
pub fn health_listener(address: std::net::SocketAddr) -> kn_service::Intake {
    kn_service::Intake::new("mcp health listener", move |ctx| async move {
        let listener = tokio::net::TcpListener::bind(address).await?;
        axum::serve(listener, ctx.health)
            .with_graceful_shutdown(ctx.stop.cancelled_owned())
            .await
            .map_err(BoxError::from)
    })
}

/// Drain the broker. There is no database pool to close.
pub fn shutdown(nats: Nats) -> ShutdownStep {
    ShutdownStep::with_deadline(
        "mcp nats",
        ShutdownPhase::Messaging,
        move |deadline| async move {
            let _ = nats
                .drain(deadline.saturating_duration_since(tokio::time::Instant::now()))
                .await;
        },
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Kn-dev spec p8/37 R11, rule 3: the catalog cache changes only in the NATS followers'
    /// handlers: no other file calls what drops, synchronizes or bounds it, and the config
    /// follower's handlers are exactly the names the cache follows.
    #[tokio::test]
    async fn the_cache_mutates_only_in_its_handlers() {
        const HANDLERS: [&str; 7] = [
            ".on_config(",
            ".on_invalidation(",
            ".on_limits(",
            ".discarded(",
            ".lost(",
            ".synchronized(",
            ".reloading(",
        ];
        let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in std::fs::read_dir(sources).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if ["cache.rs", "wiring.rs", "fixture.rs"].contains(&name.as_str()) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for handler in HANDLERS {
                assert!(!text.contains(handler), "{name} calls {handler}");
            }
        }

        let cache = crate::fixture::cache_of(crate::settings::CacheLimits::default());
        let handlers = catalog_handlers(&cache);
        let mut followed: Vec<&str> = handlers.collections().collect();
        followed.sort_unstable();
        let mut names = CONFIG_NAMES.to_vec();
        names.sort_unstable();
        assert_eq!(followed, names);
        let kept = crate::fixture::kept(&cache);
        let tenant = crate::fixture::Tenant::new(crate::fixture::rows());
        let metrics = crate::metrics::Metrics::global();
        for name in CONFIG_NAMES {
            let source = crate::parts::Source::new(
                &tenant,
                crate::catalog::tests::bounds(),
                crate::tree::Reach::ROOT,
                &metrics,
            )
            .with_cache(Some(&kept), None);
            source.read(crate::parts::Needs::LIST, None).await.unwrap();
            assert!(cache.bytes() > 0);
            handlers
                .deliver(kn_nats::testing::requested_reload_delivery(name, None))
                .await
                .unwrap();
            assert_eq!(cache.bytes(), 0, "{name}");
        }
    }
}
