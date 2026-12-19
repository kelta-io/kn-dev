//! Explicit lifecycle wiring (rule 6): the native module behind kn-service's listener, its
//! tenant check, the config subscription, the startup tasks and the shutdown steps.
use crate::backends::credential::{self, CredentialReader};
use crate::config::Config;
use crate::routes::Api;
use crate::settings::ObservabilitySettings;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use futures::future::BoxFuture;
use http::StatusCode;
use kn_config::{Live, Secret};
use kn_db::Db;
use kn_module::Module;
use kn_module::installs::{KeyRefresh, KeyRefreshSender, TenantCheck, TenantCheckError};
use kn_nats::config::{ConfigDelivery, ConfigDispatcher};
use kn_nats::{BroadcastSettings, Nats};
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
/// `{listener}/modules/kn-observability` (the `KN_NATIVE_MODULE_URLS` entry, spec p4/07 C16), and
/// a route call is `{native address}/routes{rest}` (spec p5/17 C20).
pub const BASE_PATH: &str = "/modules/kn-observability";
/// `GET /requests`.
pub const REQUESTS_PATH: &str = "/modules/kn-observability/routes/requests";
/// `GET /requests/{traceId}`.
pub const REQUEST_PATH: &str = "/modules/kn-observability/routes/requests/{trace}";
/// `GET /logs`.
pub const LOGS_PATH: &str = "/modules/kn-observability/routes/logs";
/// `GET /metrics/summary` (spec p5/17 C8).
pub const METRICS_SUMMARY_PATH: &str = "/modules/kn-observability/routes/metrics/summary";
/// `GET /metrics/series`.
pub const METRICS_SERIES_PATH: &str = "/modules/kn-observability/routes/metrics/series";
/// `GET /metrics/endpoints`.
pub const METRICS_ENDPOINTS_PATH: &str = "/modules/kn-observability/routes/metrics/endpoints";
/// `GET /requests/{traceId}/spans` (kn-dev spec p4/16 C10).
pub const REQUEST_SPANS_PATH: &str = "/modules/kn-observability/routes/requests/{trace}/spans";
/// `GET /requests/{traceId}/spans/{spanId}`.
pub const REQUEST_SPAN_PATH: &str =
    "/modules/kn-observability/routes/requests/{trace}/spans/{span}";
/// Every route of the module's package (`module-routes.json`), as the listener mounts it.
pub const ROUTE_PATHS: [&str; 9] = [
    REQUESTS_PATH,
    REQUEST_PATH,
    REQUEST_SPANS_PATH,
    REQUEST_SPAN_PATH,
    LOGS_PATH,
    METRICS_SUMMARY_PATH,
    METRICS_SERIES_PATH,
    METRICS_ENDPOINTS_PATH,
    "/modules/kn-observability/routes/analytics/health",
];
/// The module protocol's health call (spec p4/04 C30).
pub const HEALTH_PATH: &str = "/modules/kn-observability/health";
/// The `ConfigChanged` collection of core's module-call signing keys.
pub const KEYS_CONFIG: &str = "module-signing-keys";
/// The module's startup task.
pub const MODULE_TASK: &str = "observability module";
/// The config subscription task.
pub const CONFIG_TASK: &str = "observability settings events";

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
/// [`BASE_PATH`]. A call before the module is built builds it first ([`build_module`]: the
/// issuer may be a setting set after startup); `503` while it cannot be built.
pub fn routes(parts: Arc<ModuleParts>) -> Routes {
    // Every package route, so core's forward of a declared route never meets the listener's
    // `404` (kn-dev Phase 5 gate diagnostic 1, P9).
    ROUTE_PATHS
        .into_iter()
        .fold(Routes::new(), |routes, path| routes.get(path, forward))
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
pub fn timings(settings: &ObservabilitySettings) -> Live<Timings> {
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

fn telemetry(settings: &ObservabilitySettings) {
    if let Some(controls) = kn_telemetry::controls() {
        let v = settings.settings().platform();
        if let Ok(filter) = v.get::<String>("service.log-filter") {
            let _ = controls.set_log_filter(&filter);
        }
        if let Ok(ratio) = v.get::<f64>(crate::settings::SAMPLE_RATIO) {
            controls.set_sample_ratio(ratio);
        }
    }
}

/// One settings delivery (rule 3): the registry reloads, and the cached backend credential is
/// dropped, since the setting naming it or the backends may have changed.
///
/// # Errors
/// The registry could not be reloaded; the delivery is retried.
pub async fn on_settings(
    delivery: &ConfigDelivery,
    settings: &ObservabilitySettings,
    credentials: &CredentialReader,
) -> Result<(), BoxError> {
    settings.apply(delivery).await?;
    credentials.invalidate();
    telemetry(settings);
    Ok(())
}

/// The config follower: settings, platform credentials, module-call keys.
pub fn config_task(
    nats: Nats,
    settings: ObservabilitySettings,
    credentials: Arc<CredentialReader>,
    keys: KeyRefreshSender,
    loaded: Arc<AtomicBool>,
) -> BackgroundTask {
    let vault = credentials.clone();
    let mut dispatcher = ConfigDispatcher::new()
        .on(KEYS_CONFIG, move |_delivery| {
            keys.refresh();
            async { Ok(()) }
        })
        .on(credential::CONFIG_NAME, move |_delivery| {
            vault.invalidate();
            async { Ok(()) }
        });
    for name in kn_settings::CONFIG_NAMES {
        let (settings, credentials) = (settings.clone(), credentials.clone());
        dispatcher = dispatcher.on(name, move |delivery| {
            let (settings, credentials) = (settings.clone(), credentials.clone());
            async move { on_settings(&delivery, &settings, &credentials).await }
        });
    }
    let view = settings.settings().clone();
    let broadcast = Live::from_fn(move || {
        let v = view.platform();
        let d = BroadcastSettings::default();
        BroadcastSettings {
            idle_heartbeat: v.millis_or("events.broadcast.idle-heartbeat-ms", d.idle_heartbeat),
            subscribe_retry: v.millis_or("events.subscribe.retry-ms", d.subscribe_retry),
        }
    });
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
                .subscribe(&nats, "kn-observability-config", broadcast, &cancel)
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

/// What [`module_task`] builds the module from.
pub struct ModuleParts {
    /// The bootstrap values.
    pub config: Config,
    /// The internal token (the module-call JWKS).
    pub internal_token: Secret<String>,
    /// The settings (the issuer, when `KN_MODULE_ISSUER` is unset).
    pub settings: ObservabilitySettings,
    /// Set once the initial config reload completed.
    pub loaded: Arc<AtomicBool>,
    /// The route handlers.
    pub api: Api,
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
            Self::Pending => f.write_str("Observability initial configuration reload is pending"),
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
        .api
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
                        "platform.public-base-url is not set: kn-observability's routes answer 503 until it is"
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
    kn_service::Intake::new("observability health listener", move |ctx| async move {
        let listener = tokio::net::TcpListener::bind(address).await?;
        axum::serve(listener, ctx.health)
            .with_graceful_shutdown(ctx.stop.cancelled_owned())
            .await
            .map_err(BoxError::from)
    })
}

/// Drain the broker, then close the database pool.
pub fn shutdown(db: Db, nats: Nats) -> [ShutdownStep; 2] {
    [
        ShutdownStep::with_deadline(
            "observability nats",
            ShutdownPhase::Messaging,
            move |deadline| async move {
                let _ = nats
                    .drain(deadline.saturating_duration_since(tokio::time::Instant::now()))
                    .await;
            },
        ),
        ShutdownStep::new(
            "observability database",
            ShutdownPhase::Storage,
            move || async move {
                db.close().await;
            },
        ),
    ]
}
