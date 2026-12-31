//! Explicit lifecycle wiring (rule 6), as kn-observability's: the native module behind
//! kn-service's listener, its tenant check, the config follower (which also rebuilds the object
//! store, C3), the audit queue's partitions, relay and pending pass, the record-delete consumer
//! (C11) and the shutdown steps.
use crate::api::Api;
use crate::audit;
use crate::config::Config;
use crate::core::Core;
use crate::ops::Files;
use crate::settings::FilesSettings;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use futures::future::BoxFuture;
use http::StatusCode;
use kn_audit::pending::PassSource;
use kn_audit::receipts::{Lookup, LookupRequest};
use kn_audit::{AuditError, AuditQueue, CapacitySettings};
use kn_config::{Live, Secret};
use kn_db::{Db, TenantScope, TenantTx};
use kn_module::Module;
use kn_module::installs::{KeyRefresh, KeyRefreshSender, TenantCheck, TenantCheckError};
use kn_nats::config::{ConfigDelivery, ConfigDispatcher};
use kn_nats::{BroadcastSettings, Nats};
use kn_outbox::{Relay, RelaySettings};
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

/// Where the module is mounted on the service's listener: core's native address is
/// `{listener}/modules/kn-files` (`KN_NATIVE_MODULE_URLS`, spec p4/07 C16).
pub const BASE_PATH: &str = "/modules/kn-files";
/// `GET`, `POST /attachments`.
pub const ATTACHMENTS_PATH: &str = "/modules/kn-files/routes/attachments";
/// `GET`, `DELETE /attachments/{id}`.
pub const ATTACHMENT_PATH: &str = "/modules/kn-files/routes/attachments/{id}";
/// `POST /attachments/{id}/completions`.
pub const COMPLETIONS_PATH: &str = "/modules/kn-files/routes/attachments/{id}/completions";
/// `POST /attachments/{id}/download-links`.
pub const DOWNLOAD_LINKS_PATH: &str = "/modules/kn-files/routes/attachments/{id}/download-links";
/// `GET /attachments/{id}/content`: the bytes, streamed (kn-dev spec p4/16 C9).
pub const CONTENT_PATH: &str = "/modules/kn-files/routes/attachments/{id}/content";
/// The public-media intake and moderator list share the same path with different methods.
pub const MEDIA_UPLOADS_PATH: &str = "/modules/kn-files/routes/public-media-uploads";
/// Guest completion.
pub const MEDIA_COMPLETION_PATH: &str =
    "/modules/kn-files/routes/public-media-uploads/{id}/completions";
/// Guest gallery.
pub const MEDIA_LIST_PATH: &str = "/modules/kn-files/routes/public-media";
/// Guest derivative stream.
pub const MEDIA_CONTENT_PATH: &str = "/modules/kn-files/routes/public-media/{id}/content";
/// Member publication.
pub const MEDIA_PUBLICATION_PATH: &str = "/modules/kn-files/routes/public-media-publications";
/// Moderator original stream.
pub const MEDIA_REVIEW_CONTENT_PATH: &str =
    "/modules/kn-files/routes/public-media-uploads/{id}/content";
/// Moderator decision.
pub const MEDIA_APPROVAL_PATH: &str =
    "/modules/kn-files/routes/public-media-uploads/{id}/approvals";
/// Member revocation.
pub const MEDIA_REVOCATION_PATH: &str = "/modules/kn-files/routes/public-media-publications/{id}";
/// Every route of the package (`module-routes.json`), as the listener mounts it.
pub const ROUTE_PATHS: [&str; 13] = [
    ATTACHMENTS_PATH,
    ATTACHMENT_PATH,
    COMPLETIONS_PATH,
    DOWNLOAD_LINKS_PATH,
    CONTENT_PATH,
    MEDIA_UPLOADS_PATH,
    MEDIA_COMPLETION_PATH,
    MEDIA_LIST_PATH,
    MEDIA_CONTENT_PATH,
    MEDIA_PUBLICATION_PATH,
    MEDIA_REVIEW_CONTENT_PATH,
    MEDIA_APPROVAL_PATH,
    MEDIA_REVOCATION_PATH,
];
/// The port's operations (C9).
pub const PORT_PATH: &str = "/modules/kn-files/ports/kn-files.attachments/{op}";
/// The sweep job (C12).
pub const JOB_PATH: &str = "/modules/kn-files/jobs/sweep";
/// Core's exact private media proof job.
pub const MEDIA_PROOF_PATH: &str = "/modules/kn-files/jobs/public-media-proof";
/// The module protocol's health call.
pub const HEALTH_PATH: &str = "/modules/kn-files/health";
/// The `ConfigChanged` collection of core's module-call signing keys.
pub const KEYS_CONFIG: &str = "module-signing-keys";
/// The `ConfigChanged` collection of platform credentials: the store's key may have rotated.
pub const CREDENTIALS_CONFIG: &str = "platform-credentials";
/// The module's startup task.
pub const MODULE_TASK: &str = "files module";
/// The config subscription task.
pub const CONFIG_TASK: &str = "files settings events";
/// The schema check.
pub const SCHEMA_CHECK: &str = "files schema check";
/// The audit queue's partitions.
pub const AUDIT_PARTITIONS: &str = "files audit partitions";
/// The audit relay.
pub const AUDIT_RELAY: &str = "files audit relay";
/// The pending pass.
pub const PENDING_PASS: &str = "files audit pending pass";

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
/// [`BASE_PATH`]; `503` while the module cannot be built.
pub fn routes(parts: Arc<ModuleParts>) -> Routes {
    Routes::new()
        .get(ATTACHMENTS_PATH, forward)
        .post(ATTACHMENTS_PATH, forward)
        .get(ATTACHMENT_PATH, forward)
        .delete(ATTACHMENT_PATH, forward)
        .post(COMPLETIONS_PATH, forward)
        .post(DOWNLOAD_LINKS_PATH, forward)
        .get(CONTENT_PATH, forward)
        .post(MEDIA_UPLOADS_PATH, forward)
        .get(MEDIA_UPLOADS_PATH, forward)
        .post(MEDIA_COMPLETION_PATH, forward)
        .get(MEDIA_LIST_PATH, forward)
        .get(MEDIA_CONTENT_PATH, forward)
        .post(MEDIA_PUBLICATION_PATH, forward)
        .get(MEDIA_REVIEW_CONTENT_PATH, forward)
        .post(MEDIA_APPROVAL_PATH, forward)
        .delete(MEDIA_REVOCATION_PATH, forward)
        .post(MEDIA_PROOF_PATH, forward)
        .post(PORT_PATH, forward)
        .post(JOB_PATH, forward)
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
pub fn timings(settings: &FilesSettings) -> Live<Timings> {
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

/// The relay settings: the shared `events.outbox.relay.*` knobs, as kn-notify reads them.
pub fn relay_settings(settings: &FilesSettings) -> Live<RelaySettings> {
    let settings = settings.settings().clone();
    Live::from_fn(move || {
        let v = settings.platform();
        let d = RelaySettings::default();
        RelaySettings {
            tasks: v
                .get::<usize>("events.outbox.relay.tasks")
                .unwrap_or(d.tasks)
                .clamp(1, 64),
            batch_size: v
                .get::<u32>("events.outbox.relay.batch-size")
                .unwrap_or(d.batch_size)
                .max(1),
            poll: v.millis_or("events.outbox.relay.poll-ms", d.poll),
            ack_timeout: v.millis_or("events.outbox.relay.ack-timeout-ms", d.ack_timeout),
            idle_in_transaction_timeout: v.millis_or(
                "events.outbox.relay.idle-in-transaction-timeout-ms",
                d.idle_in_transaction_timeout,
            ),
            stats_interval: v.millis_or("events.outbox.stats-interval-ms", d.stats_interval),
        }
    })
}

/// One settings delivery (rule 3): the registry reloads, then the store is rebuilt when its
/// inputs changed (C3: a refused store answers `424` until fixed, never a restart).
///
/// # Errors
/// The registry could not be reloaded; the delivery is retried.
pub async fn on_settings(delivery: &ConfigDelivery, files: &Files) -> Result<(), BoxError> {
    files.settings().apply(delivery).await?;
    // The store is built from platform values only: a tenant's event cannot change it.
    if delivery.tenant().is_some() {
        return Ok(());
    }
    files
        .store_slot()
        .refresh(&files.settings().platform(), false)
        .await;
    Ok(())
}

/// The config follower: settings, platform credentials (the store's key), module-call keys.
pub fn config_task(
    nats: Nats,
    files: Files,
    keys: KeyRefreshSender,
    loaded: Arc<AtomicBool>,
) -> BackgroundTask {
    let rebuild = files.clone();
    let mut dispatcher = ConfigDispatcher::new()
        .on(KEYS_CONFIG, move |_delivery| {
            keys.refresh();
            async { Ok(()) }
        })
        .on(CREDENTIALS_CONFIG, move |_delivery| {
            let files = rebuild.clone();
            async move {
                files
                    .store_slot()
                    .refresh(&files.settings().platform(), true)
                    .await;
                Ok(())
            }
        });
    for name in kn_settings::CONFIG_NAMES {
        let files = files.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let files = files.clone();
            async move { on_settings(&delivery, &files).await }
        });
    }
    let view = files.settings().settings().clone();
    let broadcast = Live::from_fn(move || {
        let v = view.platform();
        let d = BroadcastSettings::default();
        BroadcastSettings {
            idle_heartbeat: v.millis_or("events.broadcast.idle-heartbeat-ms", d.idle_heartbeat),
            subscribe_retry: v.millis_or("events.subscribe.retry-ms", d.subscribe_retry),
        }
    });
    let view = files.settings().settings().clone();
    let backstop = Live::from_fn(move || {
        view.platform()
            .seconds_or(kn_settings::BACKSTOP_KEY, kn_settings::BACKSTOP_DEFAULT)
    });
    BackgroundTask::restartable(CONFIG_TASK, move |cancel| {
        let (nats, dispatcher, broadcast, backstop, loaded, files) = (
            nats.clone(),
            dispatcher.clone(),
            broadcast.clone(),
            backstop.clone(),
            loaded.clone(),
            files.clone(),
        );
        async move {
            loaded.store(false, Ordering::Release);
            let subscription = dispatcher
                .subscribe(&nats, "kn-files-config", broadcast, &cancel)
                .await?
                .with_initial_reload()
                .with_backstop(backstop)
                .with_resynchronized(Arc::new(move || loaded.store(true, Ordering::Release)));
            files.settings().settings().load().await?;
            files
                .store_slot()
                .refresh(&files.settings().platform(), true)
                .await;
            subscription.run(cancel).await;
            Ok(())
        }
    })
}

/// The schema is at head (kn-files' own migrations).
pub fn schema_check(db: Db, command: &'static str) -> StartupTask {
    StartupTask::new(SCHEMA_CHECK, move || {
        let db = db.clone();
        async move {
            kn_db::migrate::check_schema(&db, &crate::migrate::migrations(), command).await?;
            Ok(())
        }
    })
}

/// The audit queue's partitions are loaded.
pub fn audit_partitions(db: Db, queue: AuditQueue) -> StartupTask {
    StartupTask::new(AUDIT_PARTITIONS, move || {
        let (db, queue) = (db.clone(), queue.clone());
        async move {
            queue.outbox().load(&db).await?;
            Ok(())
        }
    })
}

fn audit_relay_of(db: &Db, queue: &AuditQueue, nats: Nats, settings: &FilesSettings) -> Relay {
    Relay::new(
        db,
        queue.outbox().clone(),
        Arc::new(nats),
        relay_settings(settings),
    )
}

/// The relay over the audit queue (critical).
pub fn audit_relay(
    db: &Db,
    queue: &AuditQueue,
    nats: Nats,
    settings: &FilesSettings,
) -> BackgroundTask {
    let relay = Arc::new(audit_relay_of(db, queue, nats, settings));
    BackgroundTask::critical(AUDIT_RELAY, move |cancel| {
        let relay = relay.clone();
        async move { relay.run(cancel).await.map_err(BoxError::from) }
    })
}

/// What the pending pass reads from kn-files: core's tenants, the `audit.*` settings, the receipt
/// lookup through core.
pub struct PendingSource {
    files: Files,
}

fn source_error(what: &str) -> AuditError {
    AuditError::Source(what.to_owned())
}

/// The capacity settings of `values` (core's `audit.*` keys, their seeded values until named).
pub fn capacity(values: &crate::settings::Values) -> CapacitySettings {
    let seeded = CapacitySettings::default();
    CapacitySettings {
        ordinary_bytes: values
            .core_u64("audit.pending.max-bytes")
            .unwrap_or(seeded.ordinary_bytes),
        containment_bytes: values
            .core_u64("audit.pending.containment-bytes")
            .unwrap_or(seeded.containment_bytes),
        intake_bytes: seeded.intake_bytes,
        member_per_minute: values
            .core_u64("audit.member.max-per-minute")
            .unwrap_or(seeded.member_per_minute),
        charge_bytes: values
            .core_u64("audit.event.charge-bytes")
            .unwrap_or(seeded.charge_bytes),
        republish: values
            .core_u64("audit.pending.republish-seconds")
            .map_or(seeded.republish, Duration::from_secs),
        refresh: values
            .core_u64("audit.capacity.refresh-ms")
            .map_or(seeded.refresh, Duration::from_millis),
    }
}

impl PassSource for PendingSource {
    fn tenants(&self) -> BoxFuture<'_, kn_audit::Result<Vec<TenantScope>>> {
        Box::pin(async {
            let ids = self
                .files
                .core()
                .tenants()
                .await
                .map_err(|_| source_error("core's tenants"))?;
            ids.into_iter()
                .map(|id| {
                    kn_db::TenantId::from_uuid(id)
                        .map(crate::ops::scope)
                        .map_err(|_| source_error("a tenant id"))
                })
                .collect()
        })
    }

    fn settings<'a>(
        &'a self,
        tenant: &'a TenantScope,
    ) -> BoxFuture<'a, kn_audit::Result<CapacitySettings>> {
        Box::pin(async {
            let values = self
                .files
                .settings()
                .tenant(tenant.id())
                .await
                .map_err(|_| source_error("the tenant's settings"))?;
            Ok(capacity(&values))
        })
    }

    fn lookup<'a>(
        &'a self,
        _tenant: &'a TenantScope,
        request: LookupRequest,
    ) -> BoxFuture<'a, kn_audit::Result<Lookup>> {
        Box::pin(async move {
            self.files
                .core()
                .audit_receipts(&request)
                .await
                .map_err(|_| source_error("the receipt lookup"))
        })
    }

    fn extra_ordinary<'a, 'tx>(
        &'a self,
        _tx: &'a mut TenantTx<'tx>,
        _settings: CapacitySettings,
    ) -> BoxFuture<'a, kn_audit::Result<u64>>
    where
        'tx: 'a,
    {
        Box::pin(async { Ok(0) })
    }
}

/// The pending pass over the audit queue (restartable).
pub fn pending_pass(db: &Db, files: &Files, nats: Nats) -> BackgroundTask {
    let (db, files) = (db.clone(), files.clone());
    BackgroundTask::restartable(PENDING_PASS, move |cancel| {
        let relay = audit_relay_of(&db, files.queue(), nats.clone(), files.settings());
        let pass = kn_audit::pending::PendingPass::new(
            db.clone(),
            files.queue().clone(),
            relay,
            Arc::new(PendingSource {
                files: files.clone(),
            }),
        );
        async move {
            pass.run(cancel).await;
            Ok(())
        }
    })
}

/// The record-delete consumer (C11, critical).
pub fn record_deletes(nats: &Nats, files: &Files) -> BackgroundTask {
    let work = Arc::new(crate::consumer::work(
        nats,
        Arc::new(crate::consumer::RecordDeletes::new(files.clone())),
    ));
    BackgroundTask::critical(crate::consumer::LABEL, move |cancel| {
        let work = work.clone();
        async move { work.run(cancel).await.map_err(BoxError::from) }
    })
}

/// What [`module_task`] builds the module from.
pub struct ModuleParts {
    /// The bootstrap values.
    pub config: Config,
    /// The internal token (the module-call JWKS).
    pub internal_token: Secret<String>,
    /// The shared state.
    pub files: Files,
    /// Set once the initial config reload completed.
    pub loaded: Arc<AtomicBool>,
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
    /// `KN_MODULE_ISSUER` is unset and so is `platform.public-base-url`.
    NoIssuer,
    /// The module configuration or build failed.
    Failed(BoxError),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pending => f.write_str("Files initial configuration reload is pending"),
            Self::NoIssuer => f.write_str(
                "platform.public-base-url is not set: the module-call issuer is unknown",
            ),
            Self::Failed(error) => write!(f, "{error}"),
        }
    }
}

/// Builds the module once, when the settings loaded and its issuer is known.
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
    if !(parts.files.settings().settings().is_loaded() && parts.loaded.load(Ordering::Acquire)) {
        return Err(BuildError::Pending);
    }
    let issuer = if parts.config.has_issuer() {
        None
    } else {
        Some(
            parts
                .files
                .settings()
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
    let builder = Module::builder(config, crate::package::version_files());
    let builder = Api::new(parts.files.clone()).register(builder);
    let builder = crate::public_media_api::Api::new(parts.files.clone()).register(builder);
    let builder = crate::public_media_state::register_proof(parts.files.clone(), builder);
    let builder = crate::ports::register(parts.files.clone(), builder);
    let builder = crate::sweep::register(parts.files.clone(), builder);
    let module = builder
        .tenant_check(SharedTenants(parts.tenants.clone()))
        .key_refresh(refresh)
        .build()
        .map_err(|error| BuildError::Failed(BoxError::from(error.to_string())))?;
    parts.slot.set(module);
    Ok(())
}

/// Builds the module once the settings loaded, then serves it. Without an issuer the process
/// still becomes ready: the routes answer `503` until `platform.public-base-url` is set.
pub fn module_task(parts: Arc<ModuleParts>) -> StartupTask {
    StartupTask::new(MODULE_TASK, move || {
        let parts = parts.clone();
        async move {
            match build_module(&parts) {
                Ok(()) => Ok(()),
                Err(BuildError::NoIssuer) => {
                    tracing::warn!(
                        "platform.public-base-url is not set: kn-files' routes answer 503 until it is"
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
    kn_service::Intake::new("files health listener", move |ctx| async move {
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
            "files nats",
            ShutdownPhase::Messaging,
            move |deadline| async move {
                let _ = nats
                    .drain(deadline.saturating_duration_since(tokio::time::Instant::now()))
                    .await;
            },
        ),
        ShutdownStep::new(
            "files database",
            ShutdownPhase::Storage,
            move || async move {
                db.close().await;
            },
        ),
    ]
}

/// The core client of `config`.
///
/// # Errors
/// The HTTP client cannot be built.
pub fn core(config: &Config, token: Secret<String>) -> Result<Core, reqwest::Error> {
    Core::new(config.core_url.clone(), token)
}

/// The audit queue of a new process.
pub fn audit_queue() -> AuditQueue {
    audit::queue(audit::capacity_view())
}
