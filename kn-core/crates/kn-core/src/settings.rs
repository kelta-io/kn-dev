//! The core service's settings wiring (spec p1/04), explicit and in one place: the pool reads
//! its timeouts from settings, the registries (the tenant registry of spec p1/06, then settings)
//! load in a startup task after the config subscription exists, a critical background task
//! applies `ConfigChanged` deliveries (and the backstop), and every live knob is a [`Live`]
//! closure over the platform layer.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::request::Parts;
use core_events::{ConfigDispatcher, ConfigSubscription};
use core_model::kernel::{COLLECTIONS, FIELD_TYPES, FIELDS};
use core_outbox::Emitter;
use core_settings::quota::Quotas;
use core_settings::{DbLayers, SettingsTimeouts};
use core_storage::UserCollections;
use core_tenancy::{TENANTS, TenantRegistry};
use kn_config::{Database, Live};
use kn_db::{Db, DbOptions};
use kn_nats::streams::StreamValues;
use kn_nats::{BroadcastSettings, Nats, StreamDecl};
use kn_outbox::{Outbox, Relay, RelaySettings};
use kn_service::{BackgroundTask, BodyLimit, BoxError, StartupTask, Timings};
use kn_settings::{BACKSTOP_DEFAULT, BACKSTOP_KEY, CONFIG_NAMES, Registry, Settings, View};
use tokio_util::sync::CancellationToken;

/// Name of the startup task that subscribes to config events and loads the registry.
pub const SETTINGS_LOAD: &str = "settings load";

/// Name of the background task that applies config events to the settings.
pub const SETTINGS_EVENTS: &str = "settings events";

/// The consumer name of core's config subscription.
pub const CONFIG_CONSUMER: &str = "core-config";

/// A generation-only consumer avoids waiting behind unrelated metadata handlers.
pub const AUTHZ_GENERATION_CONSUMER: &str = "core-authz-generations";

/// Settings changes bypass the ordinary metadata backlog (spec p1/04 R8).
const SETTINGS_CONSUMER: &str = "core-settings";

/// The pool on `database`, reading its timeouts from settings, the tenant registry over it (not
/// loaded yet) and the settings, whose tenant scopes come from that registry.
pub fn connect(database: &Database, options: DbOptions) -> Result<(Db, Settings, TenantRegistry), kn_db::DbError> {
    let timeouts = SettingsTimeouts::new(options.clone());
    let db = Db::connect(database, options)?.with_timeouts(Arc::new(timeouts.clone()));
    let tenants = TenantRegistry::new(db.clone());
    let settings = over(&db, &tenants);
    timeouts.bind(settings.clone());
    Ok((db, settings, tenants))
}

/// Bootstrap-only same-pool security preparation; ordinary Db clones receive no authority.
pub(crate) fn connect_security(
    database: &Database,
    options: DbOptions,
) -> Result<(Db, Settings, TenantRegistry, kn_db::SecurityPreparationAuthority), kn_db::DbError> {
    let timeouts = SettingsTimeouts::new(options.clone());
    let (db, authority) = Db::connect_with_security_preparation(database, options)?;
    let db = db.with_timeouts(Arc::new(timeouts.clone()));
    let authority = authority.with_timeouts(Arc::new(timeouts.clone()));
    let tenants = TenantRegistry::new(db.clone());
    let settings = over(&db, &tenants);
    timeouts.bind(settings.clone());
    Ok((db, settings, tenants, authority))
}

/// Settings loaded from `db`'s settings tables, starting from the embedded definitions; a
/// tenant's scope comes from `tenants` (spec p1/04 §9, spec p1/06).
pub fn over(db: &Db, tenants: &TenantRegistry) -> Settings {
    Settings::new(
        Arc::new(layers(db, tenants)),
        core_settings::definitions::fallback_registry(),
    )
}

/// The layer source over `db`'s settings tables, a tenant's scope from `tenants`: the settings'
/// loader, and what `/internal/settings/layers` reads (spec p1/04 §9).
pub fn layers(db: &Db, tenants: &TenantRegistry) -> DbLayers {
    DbLayers::new(db.clone(), Arc::new(tenants.clone()))
}

fn millis(view: &View, key: &str, fallback: Duration) -> Duration {
    view.millis_or(key, fallback)
}

/// `events.outbox.relay.*` and `events.outbox.stats-interval-ms`.
pub fn relay(settings: &Settings) -> Live<RelaySettings> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let view = settings.platform();
        let d = RelaySettings::default();
        RelaySettings {
            tasks: usize::try_from(view.u64_or("events.outbox.relay.tasks", d.tasks as u64)).unwrap_or(d.tasks),
            batch_size: u32::try_from(view.u64_or("events.outbox.relay.batch-size", u64::from(d.batch_size)))
                .unwrap_or(d.batch_size),
            poll: millis(&view, "events.outbox.relay.poll-ms", d.poll),
            ack_timeout: millis(&view, "events.outbox.relay.ack-timeout-ms", d.ack_timeout),
            idle_in_transaction_timeout: millis(
                &view,
                "events.outbox.relay.idle-in-transaction-timeout-ms",
                d.idle_in_transaction_timeout,
            ),
            stats_interval: millis(&view, "events.outbox.stats-interval-ms", d.stats_interval),
        }
    })
}

/// `events.broadcast.idle-heartbeat-ms` and `events.subscribe.retry-ms`.
pub fn broadcast(settings: &Settings) -> Live<BroadcastSettings> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let view = settings.platform();
        let d = BroadcastSettings::default();
        BroadcastSettings {
            idle_heartbeat: millis(&view, "events.broadcast.idle-heartbeat-ms", d.idle_heartbeat),
            subscribe_retry: millis(&view, "events.subscribe.retry-ms", d.subscribe_retry),
        }
    })
}

/// `service.shutdown.*`, `service.health.check-timeout-ms` and `service.startup.backoff-*`.
pub fn timings(settings: &Settings) -> Live<Timings> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let view = settings.platform();
        let d = Timings::default();
        Timings {
            drain_delay: millis(&view, "service.shutdown.drain-delay-ms", d.drain_delay),
            shutdown_deadline: millis(&view, "service.shutdown.deadline-ms", d.shutdown_deadline),
            health_check_timeout: millis(&view, "service.health.check-timeout-ms", d.health_check_timeout),
            backoff_initial: millis(&view, "service.startup.backoff-initial-ms", d.backoff_initial),
            backoff_max: millis(&view, "service.startup.backoff-max-ms", d.backoff_max),
        }
    })
}

/// `edge.request.max-body-bytes`, the edge's body limit (spec p1/10 X13).
pub const MAX_BODY_BYTES: &str = "edge.request.max-body-bytes";

/// Core's body limit (spec p1/10 X13): the setting the edge enforces, so core never refuses a
/// body the edge accepted and there is no second knob. A `/{slug}/…` request of a known
/// tenant reads that tenant's effective value (its tenant and tier values, as the edge does);
/// any other request, or a tenant whose settings cannot be read, the platform's. The compiled
/// default is the setting's seeded one. A route in [`ROUTE_BODY_CAPS`] reads its own setting.
pub fn body_limit(settings: &Settings, tenants: &TenantRegistry) -> BodyLimit {
    body_limit_with(settings, tenants, ROUTE_BODY_CAPS)
}

/// [`body_limit`] over `caps`. The cap is read before the body, from memory, like the limit.
fn body_limit_with(settings: &Settings, tenants: &TenantRegistry, caps: &'static [RouteBodyCap]) -> BodyLimit {
    let settings = settings.clone();
    let tenants = tenants.clone();
    BodyLimit::per_request(move |parts: &Parts| {
        let path = parts.uri.path();
        let tenant = tenant_slug(path)
            .and_then(|slug| tenants.by_slug(slug))
            .map(|tenant| tenant.id);
        let (key, derive) = limit_key(caps, path);
        let settings = settings.clone();
        async move {
            let fallback = kn_service::body_limit::MAX_BODY_BYTES;
            if let Some(tenant) = tenant {
                match settings.tenant(tenant).await {
                    Ok(view) => return derive(view.u64_or(key, fallback)),
                    Err(e) => tracing::warn!(error = %e, "tenant settings unreadable; the platform body limit applies"),
                }
            }
            derive(settings.platform().u64_or(key, fallback))
        }
    })
}

/// A route whose body limit is its own setting, not [`MAX_BODY_BYTES`] (spec p2/31 R44).
#[derive(Clone, Copy, Debug)]
pub struct RouteBodyCap {
    /// The route after the tenant slug, as the router names it: `/api/admin/things/{id}/run`.
    /// A `{…}` segment matches any one segment.
    pub path: &'static str,
    /// The setting that holds the cap.
    pub setting: &'static str,
    /// The cap from the setting's value: the value itself unless the body carries it encoded
    /// (kn-dev spec p6/09 C5: a base64 file in a JSON:API document).
    pub derive: fn(u64) -> u64,
}

/// A cap that is the setting's value.
const fn same(value: u64) -> u64 {
    value
}

/// `bulk.max-file-bytes`, a bulk job's file limit (kn-dev spec p6/09 C5).
const BULK_MAX_FILE_BYTES: &str = "bulk.max-file-bytes";
/// That setting's schema maximum: a larger value is never used.
const BULK_MAX_FILE_BYTES_MAX: u64 = 52_428_800;

/// A bulk job's body cap from its file limit `n` (kn-dev spec p6/09 C5): base64 grows `n` to
/// `4 × ceil(n / 3)`, a client that escapes `/` as `\/` adds at most a 32nd, and the rest of the
/// document has 64 KiB.
pub(crate) const fn bulk_body_cap(n: u64) -> u64 {
    let n = if n > BULK_MAX_FILE_BYTES_MAX {
        BULK_MAX_FILE_BYTES_MAX
    } else {
        n
    };
    let encoded = 4 * n.div_ceil(3);
    (encoded * 33).div_ceil(32) + 65_536
}

/// The routes with their own body limit. A route declares its cap here, in the same PR, and its
/// edge route declares the same `maxBodyBytes`, or the edge refuses first.
pub const ROUTE_BODY_CAPS: &[RouteBodyCap] = &[
    RouteBodyCap {
        path: "/api/admin/config/plans",
        setting: CONFIG_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/admin/config/applies",
        setting: CONFIG_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/admin/config/approvals",
        setting: CONFIG_MAX_REQUEST_BYTES,
        derive: same,
    },
    // Spec p3/14 C7: the receiver also keeps a body under the run state's room.
    RouteBodyCap {
        path: "/hooks/{flow}",
        setting: core_flows::webhooks::MAX_BODY_BYTES,
        derive: same,
    },
    // Kn-dev spec p10/16 R20: a connector's inbound message.
    RouteBodyCap {
        path: "/connector-events/{connector}",
        setting: crate::connectors::receiver::MAX_BODY_BYTES,
        derive: same,
    },
    // Kn-dev spec p6/09 C5: the file travels base64 in the create's body.
    RouteBodyCap {
        path: "/api/bulk-jobs",
        setting: BULK_MAX_FILE_BYTES,
        derive: bulk_body_cap,
    },
    // Kn-dev spec p6/12 C38: a generation's body, and a preview's with its working copy.
    RouteBodyCap {
        path: "/api/documents",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/document-previews",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
    // Kn-dev spec p6/17 R2, R20, R27: a form template's PDF and a drawn signature travel base64.
    RouteBodyCap {
        path: "/api/form-templates",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/form-templates/{id}",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/form-template-inspections",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/form-template-previews",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
    RouteBodyCap {
        path: "/api/form-reviews/{id}/signature",
        setting: DOCUMENTS_MAX_REQUEST_BYTES,
        derive: same,
    },
];

/// `documents.max-request-bytes`, the documents POSTs' body limit (kn-dev spec p6/12 C38).
const DOCUMENTS_MAX_REQUEST_BYTES: &str = "documents.max-request-bytes";

/// `config.apply.max-request-bytes`, a tree's body limit (spec p2/31 R44, R45).
const CONFIG_MAX_REQUEST_BYTES: &str = "config.apply.max-request-bytes";

/// The setting that limits a request to `path`.
fn limit_key(caps: &[RouteBodyCap], path: &str) -> (&'static str, fn(u64) -> u64) {
    let route = path.strip_prefix('/').and_then(|rest| rest.split_once('/'));
    route
        .and_then(|(_, route)| caps.iter().find(|cap| matches_route(cap.path, route)))
        .map_or((MAX_BODY_BYTES, same as fn(u64) -> u64), |cap| {
            (cap.setting, cap.derive)
        })
}

/// Whether `route`, without its leading `/`, is a request to `pattern`.
fn matches_route(pattern: &str, route: &str) -> bool {
    let mut wanted = pattern.trim_start_matches('/').split('/');
    let mut got = route.split('/');
    loop {
        match (wanted.next(), got.next()) {
            (None, None) => return true,
            (Some(wanted), Some(got)) => {
                let any = wanted.starts_with('{') && wanted.ends_with('}') && !got.is_empty();
                if !any && wanted != got {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// A leading tenant slug, including identity routes in the all-in-one process.
fn tenant_slug(path: &str) -> Option<&str> {
    path.strip_prefix('/')?
        .split('/')
        .next()
        .filter(|slug| !slug.is_empty())
}

/// `api.request-timeout-seconds`, core's request deadline: a record request's (spec p1/08) and
/// the `/internal/settings/layers` read's (spec p1/04 §9).
pub fn request_deadline(settings: &Settings) -> Live<Duration> {
    let settings = settings.clone();
    Live::from_fn(move || {
        settings
            .platform()
            .seconds_or(core_api::records::REQUEST_TIMEOUT_SECONDS, REQUEST_DEADLINE_DEFAULT)
    })
}

/// The compiled default of `api.request-timeout-seconds`, as its seeded definition's.
const REQUEST_DEADLINE_DEFAULT: Duration = Duration::from_secs(25);

/// `metadata.ddl.lock-timeout-ms`: every DDL session's `lock_timeout` (spec p1/07).
pub fn ddl_lock_timeout(settings: &Settings) -> Live<Duration> {
    let settings = settings.clone();
    Live::from_fn(move || {
        settings.platform().millis_or(
            crate::collections::DDL_LOCK_TIMEOUT_KEY,
            crate::collections::DDL_LOCK_TIMEOUT_DEFAULT,
        )
    })
}

/// `org-tree.lock-timeout-ms`: how long an org node write waits for its tenant's tree lock (kn-dev
/// spec p9/01 C3).
pub fn org_tree_lock_timeout(settings: &Settings) -> Live<Duration> {
    let settings = settings.clone();
    Live::from_fn(move || {
        settings
            .platform()
            .millis_or(core_org_tree::LOCK_TIMEOUT_KEY, core_org_tree::LOCK_TIMEOUT_DEFAULT)
    })
}

/// `metadata.validation.regex-backtrack-limit`.
pub fn regex_backtrack_limit(settings: &Settings) -> Live<usize> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let view = settings.platform();
        usize::try_from(view.u64_or(
            core_settings::value::BACKTRACK_LIMIT_KEY,
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT as u64,
        ))
        .unwrap_or(usize::MAX)
    })
}

/// `events.max-payload-bytes`: the emitter reads it at every emit.
pub fn max_payload(settings: &Settings) -> Live<u64> {
    let settings = settings.clone();
    Live::from_fn(move || settings.platform().u64_or("events.max-payload-bytes", 0))
}

/// The emitter of core's writes on `outbox`: the slim rule reads the NATS server's
/// `max_payload` and `events.max-payload-bytes` at every emit; a record event carries its
/// writer's binding (kn-dev spec p9/06 R11).
pub fn emitter(outbox: Outbox, nats: &Nats, settings: &Settings) -> Emitter {
    let nats = nats.clone();
    Emitter::new(outbox, move || nats.server_max_payload())
        .with_max_payload_setting(max_payload(settings))
        .with_writer_bindings(std::sync::Arc::new(core_org_tree::hop::Writers))
}

/// `events.consumer.*`: the work consumer's knobs (spec p1/05 → Settings).
pub fn work(settings: &Settings) -> Live<kn_nats::work::WorkSettings> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let view = settings.platform();
        let d = kn_nats::work::WorkSettings::default();
        kn_nats::work::WorkSettings {
            ack_wait: millis(&view, "events.consumer.ack-wait-ms", d.ack_wait),
            handler_timeout: millis(&view, "events.consumer.handler-timeout-ms", d.handler_timeout),
            max_deliver: u32::try_from(view.u64_or("events.consumer.max-deliver", u64::from(d.max_deliver)))
                .unwrap_or(d.max_deliver),
            nak_delay: millis(&view, "events.consumer.nak-delay-ms", d.nak_delay),
            concurrency: d.concurrency,
            max_ack_pending: d.max_ack_pending,
        }
    })
}

/// `cache.backstop-ttl-seconds`: the period of the registry's backstop reload.
pub fn backstop(settings: &Settings) -> Live<Duration> {
    let settings = settings.clone();
    Live::from_fn(move || settings.platform().seconds_or(BACKSTOP_KEY, BACKSTOP_DEFAULT))
}

/// Hands `service.log-filter` and `telemetry.traces.sample-ratio` to the telemetry controls
/// (none in tests that start no telemetry).
pub fn push_telemetry(settings: &Settings) {
    let Some(controls) = kn_telemetry::controls() else {
        return;
    };
    let view = settings.platform();
    if let Ok(filter) = view.get::<String>("service.log-filter")
        && let Err(error) = controls.set_log_filter(&filter)
    {
        tracing::warn!(%error, "service.log-filter not applied");
    }
    if let Ok(ratio) = view.get::<f64>("telemetry.traces.sample-ratio") {
        controls.set_sample_ratio(ratio);
    }
}

/// The config dispatcher of core: the tenant registry on `tenants` (spec p1/06), then the
/// settings handler on every name settings follow, then the telemetry push. Later slices add
/// their handlers here.
pub fn dispatcher(settings: &Settings, tenants: &TenantRegistry, collections: &UserCollections) -> ConfigDispatcher {
    dispatcher_on(ConfigDispatcher::new(), settings, tenants, collections)
}

fn dispatcher_on(
    mut dispatcher: ConfigDispatcher,
    settings: &Settings,
    tenants: &TenantRegistry,
    collections: &UserCollections,
) -> ConfigDispatcher {
    let registry = tenants.clone();
    dispatcher = dispatcher.on(TENANTS, move |delivery| {
        let registry = registry.clone();
        async move {
            registry.apply(&delivery).await?;
            Ok(())
        }
    });
    // Spec p1/07 Q17: the user-collection registry follows `collections` and `fields`; spec
    // p2/05: and `field-types`, whose tenant rows its collections resolve against; spec p2/26:
    // and `validation-rules`, part of a collection's definition; kn-dev spec p4/11: and
    // `tenant-modules`, whose installs' wasm bindings are part of it too.
    for name in [
        COLLECTIONS,
        FIELDS,
        FIELD_TYPES,
        "global-picklists",
        core_model::VALIDATION_RULES,
        // Kn-dev spec p2/47: a seal rule belongs to its collection's definition too.
        core_model::SEAL_RULES,
        // Kn-dev spec p10/01: a lifecycle is part of its collection's definition too.
        core_model::LIFECYCLES,
        // Kn-dev spec p4/11: a collection's definition carries its module bindings.
        core_model::module_bindings::TENANT_MODULES,
        // Kn-dev spec p10/03 R12: a tenant's currencies are read with the definitions of the
        // collections that hold a MONEY field, so a change reloads them.
        "currencies",
    ] {
        let collections = collections.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let collections = collections.clone();
            async move {
                collections.apply(&delivery).await?;
                Ok(())
            }
        });
    }
    follow_settings(dispatcher, settings)
}

/// The same handlers serve local echoes, the primary config follower, and the
/// independent settings subscription. Replaying an invalidation is safe: no value
/// is carried in the event, and every reload reads current committed state.
fn follow_settings(mut dispatcher: ConfigDispatcher, settings: &Settings) -> ConfigDispatcher {
    for name in CONFIG_NAMES {
        let settings = settings.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let settings = settings.clone();
            async move {
                settings.apply(&delivery).await?;
                push_telemetry(&settings);
                Ok(())
            }
        });
    }
    dispatcher
}

/// Registers synchronous authorization invalidation before every matching legacy handler.
pub fn authorization_dispatcher(
    settings: &Settings,
    tenants: &TenantRegistry,
    collections: &UserCollections,
    authorization: &Arc<core_authz::runtime::TenantAuthorization>,
    realtime: &crate::realtime::CoreRealtime,
) -> ConfigDispatcher {
    let mut dispatcher = ConfigDispatcher::new();
    for name in core_authz::runtime::TenantAuthorization::INPUT_NAMES {
        let authorization = authorization.clone();
        let realtime = realtime.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let authorization = authorization.clone();
            let realtime = realtime.clone();
            async move {
                // Only the first registered name handles a full reload (the dispatcher
                // hands it to every name); its bundle owns the actually served metadata.
                if !delivery.is_reloaded() || name == core_events::authz::AUTHZ_GENERATIONS {
                    realtime.suspend_config(&delivery);
                    authorization.observe(&delivery)?;
                }
                Ok(())
            }
        });
    }
    dispatcher_on(dispatcher, settings, tenants, collections)
}

/// Appends compilation after matching legacy metadata handlers and before realtime scope
/// recomputation. Full reloads compile once from authoritative SQL, independently of legacy
/// registry state: record Engine serves this complete bundle's own immutable metadata.
pub fn follow_authorization(
    mut dispatcher: ConfigDispatcher,
    authorization: &Arc<core_authz::runtime::TenantAuthorization>,
) -> ConfigDispatcher {
    for name in core_authz::runtime::TenantAuthorization::INPUT_NAMES {
        let authorization = authorization.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let authorization = authorization.clone();
            async move {
                if !delivery.is_reloaded() || name == core_events::authz::AUTHZ_GENERATIONS {
                    authorization.apply(&delivery).await?;
                }
                Ok(())
            }
        });
    }
    dispatcher
}

/// Only live durable-generation notifications accelerate the primary follower. The primary
/// remains the owner of startup, recovery and the full registry lifecycle. Delivery IDs and
/// publication fences are shared, and a priority event cannot recover a lost follower.
pub(crate) fn priority_authorization_dispatcher(
    authorization: &Arc<core_authz::runtime::TenantAuthorization>,
    realtime: &crate::realtime::CoreRealtime,
) -> ConfigDispatcher {
    let authorization = authorization.clone();
    let realtime = realtime.clone();
    ConfigDispatcher::new().on(core_events::authz::AUTHZ_GENERATIONS, move |delivery| {
        let authorization = authorization.clone();
        let realtime = realtime.clone();
        async move {
            if delivery.is_reloaded() || !authorization.follower_ready() {
                return Ok(());
            }
            let observed = authorization
                .observe_with(&delivery, || realtime.suspend_config(&delivery))
                .inspect_err(|_| realtime.suspend_all())?;
            if observed {
                authorization.apply(&delivery).await?;
                // A late duplicate cannot leave realtime suspended: schedule the same guarded
                // recomputation as the primary once the shared publication has been attempted.
                realtime.on_config(delivery).await?;
            }
            Ok(())
        }
    })
}

/// Adds the quota catalog's handler (spec p2/06): it re-reads on `setting-definitions` and on
/// `reloaded`, the only way it changes (rule 3).
pub fn follow_quotas(dispatcher: ConfigDispatcher, quotas: &Quotas) -> ConfigDispatcher {
    let quotas = quotas.clone();
    dispatcher.on(kn_settings::SETTING_DEFINITIONS, move |delivery| {
        let quotas = quotas.clone();
        async move {
            quotas.apply(&delivery).await?;
            Ok(())
        }
    })
}

/// Holds the subscription between the startup task that makes it and the task that runs it.
type Slot = Arc<Mutex<Option<ConfigSubscription>>>;

/// The startup task and the critical background task of the config registries: subscribe to the
/// config events, then load the tenant registry, the settings registry and the user-collection
/// registry (the process is not ready before); then deliver events and the backstop until
/// shutdown.
pub fn tasks(
    nats: Nats,
    settings: Settings,
    tenants: TenantRegistry,
    collections: UserCollections,
    quotas: Quotas,
    dispatcher: ConfigDispatcher,
) -> (StartupTask, BackgroundTask) {
    tasks_with_authorization(nats, settings, tenants, collections, quotas, dispatcher, None)
}

/// Production startup resources for the supervised authorization follower.
#[derive(Clone)]
pub struct AuthorizationStartup {
    /// The complete record/metadata authorization bundle controller.
    pub authorization: Arc<core_authz::runtime::TenantAuthorization>,
    /// The ordinary relay whose captured historical prefix startup drains before subscribing.
    pub relay: Arc<Relay>,
    /// Active scopes and queued notifications close at the same observed loss transition.
    pub realtime: crate::realtime::CoreRealtime,
}

/// The optional authorization controller is present in production. The caller registers the
/// returned follower with Service::before_ready_task so cross-service startup can converge.
pub fn tasks_with_authorization(
    nats: Nats,
    settings: Settings,
    tenants: TenantRegistry,
    collections: UserCollections,
    quotas: Quotas,
    dispatcher: ConfigDispatcher,
    authorization: Option<AuthorizationStartup>,
) -> (StartupTask, BackgroundTask) {
    let slot: Slot = Arc::new(Mutex::new(None));
    let priority_slot: Slot = Arc::new(Mutex::new(None));
    let settings_slot: Slot = Arc::new(Mutex::new(None));
    let subscribed = CancellationToken::new();
    let loaded = CancellationToken::new();
    let initial_dispatch = CancellationToken::new();
    let drained = CancellationToken::new();
    let load = {
        let initial_dispatch = initial_dispatch.clone();
        let priority_slot = priority_slot.clone();
        let settings_slot = settings_slot.clone();
        let drained = drained.clone();
        let (loaded, authorization) = (loaded.clone(), authorization.clone());
        let (slot, subscribed, settings) = (slot.clone(), subscribed.clone(), settings.clone());
        StartupTask::new(SETTINGS_LOAD, move || {
            let (loaded, authorization) = (loaded.clone(), authorization.clone());
            let initial_dispatch = initial_dispatch.clone();
            let priority_slot = priority_slot.clone();
            let settings_slot = settings_slot.clone();
            let drained = drained.clone();
            let (slot, subscribed, settings, tenants, collections, quotas, nats, dispatcher) = (
                slot.clone(),
                subscribed.clone(),
                settings.clone(),
                tenants.clone(),
                collections.clone(),
                quotas.clone(),
                nats.clone(),
                dispatcher.clone(),
            );
            async move {
                if let Some(startup) = &authorization
                    && !drained.is_cancelled()
                {
                    let barrier = startup.relay.capture_startup().await?;
                    startup.relay.drain_startup(barrier).await?;
                    drained.cancel();
                }
                // Subscribe before the repeatable authorization snapshot. Queue sequence
                // heads are not a commit fence; later commits need the live subscription.
                // A retry after a failed load keeps the subscription it already made.
                let missing = slot.lock().unwrap_or_else(PoisonError::into_inner).is_none();
                if missing {
                    let subscription = dispatcher
                        .subscribe(&nats, CONFIG_CONSUMER, broadcast(&settings), &subscribed)
                        .await?;
                    let subscription = subscription.with_backstop(backstop(&settings));
                    let subscription = if authorization.is_some() {
                        subscription.with_initial_reload()
                    } else {
                        subscription
                    };
                    let initial = initial_dispatch.clone();
                    let subscription = subscription.with_resynchronized(Arc::new(move || initial.cancel()));
                    let subscription = match &authorization {
                        Some(authorization) => {
                            let authorization = authorization.clone();
                            subscription.with_invalidation(Arc::new(move || {
                                authorization.authorization.follower_lost();
                                authorization.realtime.suspend_all();
                            }))
                        }
                        None => subscription,
                    };
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(subscription);
                }
                let priority_missing = priority_slot.lock().unwrap_or_else(PoisonError::into_inner).is_none();
                if let Some(startup) = &authorization
                    && priority_missing
                {
                    let priority = priority_authorization_dispatcher(&startup.authorization, &startup.realtime)
                        .subscribe(&nats, AUTHZ_GENERATION_CONSUMER, broadcast(&settings), &subscribed)
                        .await?;
                    *priority_slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(priority);
                }
                let settings_missing = settings_slot.lock().unwrap_or_else(PoisonError::into_inner).is_none();
                if settings_missing {
                    let settings_subscription = follow_settings(ConfigDispatcher::new(), &settings)
                        .subscribe(&nats, SETTINGS_CONSUMER, broadcast(&settings), &subscribed)
                        .await?
                        .with_backstop(backstop(&settings));
                    *settings_slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(settings_subscription);
                }
                tenants.load().await?;
                settings.load().await?;
                quotas.load().await?;
                collections.load().await?;
                // Start the already-supervised follower after legacy initial inputs exist.
                // Its first complete Reloaded dispatch owns authz initialization; readiness
                // cannot race a second initial reload that closes the just-loaded bundle.
                loaded.cancel();
                if authorization.is_some() {
                    initial_dispatch.cancelled().await;
                }
                push_telemetry(&settings);
                Ok::<(), BoxError>(())
            }
        })
    };
    let run = BackgroundTask::critical(SETTINGS_EVENTS, move |cancel| {
        let (slot, priority_slot, settings_slot, subscribed, loaded) = (
            slot.clone(),
            priority_slot.clone(),
            settings_slot.clone(),
            subscribed.clone(),
            loaded.clone(),
        );
        let authorization = authorization.clone();
        async move {
            let _stop = subscribed.drop_guard();
            tokio::select! {
                () = loaded.cancelled() => {},
                () = cancel.cancelled() => return Ok(()),
            }
            let subscription = slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .ok_or_else(|| BoxError::from("the config subscription was not made"))?;
            let settings_subscription = settings_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .ok_or_else(|| BoxError::from("the settings subscription was not made"))?;
            let priority = priority_slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            let priority_run = async {
                if let Some(priority) = priority {
                    priority.run(cancel.clone()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            // Every subscriber remains critical. The ordinary follower alone owns
            // authorization readiness, and unexpected exit still closes admission.
            let ended = tokio::select! {
                () = subscription.run(cancel.clone()) => "primary",
                () = settings_subscription.run(cancel.clone()) => "settings",
                () = priority_run => "generation priority",
            };
            if !cancel.is_cancelled() {
                if let Some(startup) = authorization {
                    startup.authorization.follower_lost();
                    startup.realtime.suspend_all();
                }
                return Err(BoxError::from(format!("{ended} config subscription exited")));
            }
            Ok(())
        }
    });
    (load, run)
}

/// The stream values `provision-streams` uses: `events.stream.<slug>.*` from `registry`, else
/// the declaration's own. A duplicate window above the max age is clamped to it.
pub fn stream_values(registry: Registry) -> impl Fn(&StreamDecl) -> StreamValues {
    let view = View::new(Arc::new(registry), None);
    move |decl| {
        let (age_key, window_key) = decl.setting_keys();
        let max_age = view.millis_or(&age_key, decl.max_age);
        let duplicate_window = view.millis_or(&window_key, decl.duplicate_window).min(max_age);
        StreamValues {
            max_age,
            duplicate_window,
        }
    }
}

/// `KN_AUDIT`'s values (spec p2/11 → Settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditStream {
    /// `audit.queue.max-bytes`.
    pub max_bytes: u64,
    /// `events.stream.kn-audit.duplicate-window-ms`.
    pub duplicate_window: Duration,
}

/// The values `provision-streams` gives `KN_AUDIT`, from `registry`.
pub fn audit_stream(registry: &Registry) -> AuditStream {
    let view = View::new(Arc::new(registry.clone()), None);
    AuditStream {
        max_bytes: view.u64_or("audit.queue.max-bytes", 268_435_456),
        duplicate_window: view.millis_or(
            "events.stream.kn-audit.duplicate-window-ms",
            Duration::from_millis(120_000),
        ),
    }
}

/// The `migrate` step that deletes the stored values of the settings that bounded module UI
/// (kn-dev spec p4/16 C4), also its name in a report.
pub const REMOVE_MODULE_UI_SETTINGS: &str = "remove-module-ui-settings";

/// The settings kn-dev spec p4/16 C4 retired: they left `setting-definitions.json`, so nothing
/// reads them.
pub const RETIRED_MODULE_UI_SETTINGS: [&str; 4] = [
    "modules.ui.max-file-bytes",
    "modules.ui.max-bytes",
    "modules.ui.max-files",
    "modules.ui.cache-bytes",
];

/// [`REMOVE_MODULE_UI_SETTINGS`]: every stored platform and tier value of
/// [`RETIRED_MODULE_UI_SETTINGS`] (the settings are platform-only, so no tenant holds one) goes,
/// with its provenance row, in one `PlatformTx`, each delete broadcast as a `ConfigChanged` (rule
/// 3). Nothing writes them again, so a later run deletes nothing.
pub fn remove_module_ui_settings_step() -> kn_db::migrate::Step {
    kn_db::migrate::Step::new(REMOVE_MODULE_UI_SETTINGS, |db| {
        Box::pin(async move {
            remove_module_ui_settings(db).await.map(|_| ()).map_err(|e| {
                let mut failures = kn_db::migrate::Failures::new();
                failures.push(format!("{REMOVE_MODULE_UI_SETTINGS}: {e}"));
                failures
            })
        })
    })
}

pub(crate) async fn remove_module_ui_settings(db: &Db) -> Result<u64, BoxError> {
    use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
    let emitter = Emitter::new(Outbox::connect(db).await?, || None);
    let mut tx = db.begin_platform(REMOVE_MODULE_UI_SETTINGS).await?;
    let keys: Vec<String> = RETIRED_MODULE_UI_SETTINGS.iter().map(|k| (*k).to_owned()).collect();
    let removed: Vec<uuid::Uuid> =
        sqlx::query_scalar("DELETE FROM setting_platform_value WHERE key = ANY($1) RETURNING id")
            .bind(&keys)
            .fetch_all(tx.conn())
            .await?;
    let mut pending = Vec::new();
    for id in &removed {
        sqlx::query("DELETE FROM package_platform_resource WHERE resource_type = $1 AND resource_id = $2")
            .bind(kn_settings::SETTING_PLATFORM_VALUES)
            .bind(id)
            .execute(tx.conn())
            .await?;
        let changed = ConfigChanged {
            collection: kn_settings::SETTING_PLATFORM_VALUES.to_owned(),
            record_id: *id,
            change: ConfigChange::Deleted,
            version: None,
            changed_fields: Vec::new(),
            parents: std::collections::BTreeMap::new(),
        };
        let context = kn_nats::EventContext::default();
        pending.push(
            emit_platform_config_changed(&emitter, &mut tx, kn_outbox::EventScope::Platform, &context, changed).await?,
        );
    }
    emitter.outbox().commit_platform(tx, pending).await?;
    if !removed.is_empty() {
        tracing::info!(
            values = removed.len(),
            "removed the stored values of the retired module UI settings"
        );
    }
    Ok(removed.len() as u64)
}

/// The `migrate` step that deletes every tenant's stored `ui.theme.appearance` (kn-dev spec
/// ops/ui-ledger C3), also its name in a report.
pub const REMOVE_THEME_APPEARANCE: &str = "remove-theme-appearance";

/// The setting kn-dev spec ops/ui-ledger C3 retired: Ledger's frame is the one look, so the
/// definition left `setting-definitions.json` and nothing reads it.
pub const RETIRED_THEME_APPEARANCE: &str = "ui.theme.appearance";

/// [`REMOVE_THEME_APPEARANCE`]: in each tenant not `DECOMMISSIONED`, one `TenantTx` (rule 4)
/// deletes the stored [`RETIRED_THEME_APPEARANCE`] and its provenance row, the delete broadcast as
/// a `ConfigChanged` (rule 3). The definition is gone, so the delete goes past the pipeline's
/// setting hooks, which would answer an undefined key. A later run deletes nothing.
pub fn remove_theme_appearance_step() -> kn_db::migrate::Step {
    kn_db::migrate::Step::new(REMOVE_THEME_APPEARANCE, |db| {
        Box::pin(async move {
            let mut failures = kn_db::migrate::Failures::new();
            for scope in crate::collections::tenant_scopes(db).await? {
                if let Err(e) = remove_theme_appearance(db, &scope).await {
                    failures.push(format!("{REMOVE_THEME_APPEARANCE}: tenant {}: {e}", scope.id()));
                }
            }
            failures.into_result()
        })
    })
}

pub(crate) async fn remove_theme_appearance(db: &Db, scope: &kn_db::TenantScope) -> Result<u64, BoxError> {
    use core_events::{ConfigChange, ConfigChanged, emit_config_changed};
    use kn_db::TableTenancy;
    let emitter = Emitter::new(Outbox::connect(db).await?, || None);
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:settings"))
        .await?;
    let tenant = tx.tenant_predicate(TableTenancy::Tenant).value();
    let removed: Vec<uuid::Uuid> =
        sqlx::query_scalar("DELETE FROM setting_value WHERE tenant_id = $1 AND key = $2 RETURNING id")
            .bind(tenant)
            .bind(RETIRED_THEME_APPEARANCE)
            .fetch_all(tx.conn())
            .await?;
    let mut pending = Vec::new();
    for id in &removed {
        sqlx::query("DELETE FROM package_resource WHERE tenant_id = $1 AND resource_type = $2 AND resource_id = $3")
            .bind(tenant)
            .bind(kn_settings::SETTING_VALUES)
            .bind(id)
            .execute(tx.conn())
            .await?;
        let changed = ConfigChanged {
            collection: kn_settings::SETTING_VALUES.to_owned(),
            record_id: *id,
            change: ConfigChange::Deleted,
            version: None,
            changed_fields: Vec::new(),
            parents: std::collections::BTreeMap::new(),
        };
        let context = kn_nats::EventContext::default();
        pending.push(emit_config_changed(&emitter, &mut tx, &context, changed).await?);
    }
    emitter.outbox().commit(tx, pending).await?;
    if !removed.is_empty() {
        tracing::info!(tenant = %scope.id(), "removed the stored value of the retired ui.theme.appearance");
    }
    Ok(removed.len() as u64)
}

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde_json::json;

    use super::*;

    /// Kn-dev spec p9/03 C6, §7: `org-tree.reach-array-max` (K) is a platform setting, not a
    /// constant: an integer, 64–65536, seeded 2048, which an operator tunes without a deploy and a
    /// tenant never sees or sets. Before any load, the read answers the seeded default.
    #[test]
    fn reach_array_max_is_a_platform_setting() {
        let definition = core_settings::definitions::embedded()
            .into_iter()
            .find(|d| d.key == core_org_tree::REACH_ARRAY_MAX_KEY)
            .expect("core defines org-tree.reach-array-max");
        assert_eq!(definition.allowed_scopes, [kn_settings::Scope::Platform]);
        assert_eq!(definition.exposure, kn_settings::Exposure::Platform);
        assert_eq!(definition.default, json!(2048));
        assert_eq!(definition.default, json!(core_org_tree::REACH_ARRAY_MAX_DEFAULT));
        assert_eq!(
            definition.schema,
            json!({"type": "integer", "minimum": 64, "maximum": 65536})
        );
        assert_eq!(definition.owner, "core");

        let settings = Settings::new(
            Arc::new(kn_settings::testing::StaticLayers::new(kn_settings::Layers::default())),
            core_settings::definitions::fallback_registry(),
        );
        let platform = settings.platform();
        assert_eq!(platform.u64_or(core_org_tree::REACH_ARRAY_MAX_KEY, 0), 2048);
        let limits = core_settings::value::Limits {
            max_bytes: 65_536,
            backtrack_limit: 1_000_000,
        };
        let check = |value: serde_json::Value| {
            core_settings::value::check(&definition, &value, kn_settings::Scope::Platform, &platform, limits)
        };
        for good in [64, 2048, 65_536] {
            assert!(check(json!(good)).is_empty(), "{good}");
        }
        for bad in [json!(0), json!(63), json!(65_537), json!(1.5), json!("2048")] {
            assert!(!check(bad.clone()).is_empty(), "{bad}");
        }
    }
}
