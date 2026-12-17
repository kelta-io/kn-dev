//! The service's lifecycle parts, wired explicitly in [`crate::service`] (rule 6): the settings
//! and tenant registry load, the config subscription (rule 3), the startup checks, the health
//! check and the shutdown steps.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use kn_config::Live;
use kn_db::Db;
use kn_db::migrate::check_schema;
use kn_nats::buckets::KN_REVOCATIONS;
use kn_nats::config::{ConfigDispatcher, ConfigSubscription};
use kn_nats::{BroadcastSettings, Nats};
use kn_outbox::{Outbox, Relay};
use kn_service::{
    BackgroundTask, BoxError, HealthCheck, HealthStatus, InfoEntry, ShutdownPhase, ShutdownStep, StartupTask, Timings,
};
use kn_settings::{BACKSTOP_DEFAULT, BACKSTOP_KEY, CONFIG_NAMES, View};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::core_keys::{CoreKeys, MODULE_SIGNING_KEYS};
use crate::password::Hasher;
use crate::registry::{TENANTS, Tenants};
use crate::settings::IdentitySettings;
use crate::store::kv::NatsKv;
use crate::web::AppState;

/// The startup task that loads the settings and the tenant registry.
pub const SETTINGS_LOAD: &str = "settings load";
/// The background task that applies config events.
pub const SETTINGS_EVENTS: &str = "settings events";
/// The startup task that loads every tenant's connected apps (kn-dev spec p5/08 C9).
pub const CONNECTED_APPS_LOAD: &str = "connected apps";
/// The startup task that checks the schema is at head.
pub const SCHEMA_CHECK: &str = "schema check";
/// The startup task that checks the KV buckets exist.
pub const BUCKET_CHECK: &str = "bucket check";
/// The background task that ends access on principal changes and revokes claim links (09a's
/// consumer, spec 09b → User status).
pub const CLAIM_LINK_REVOCATIONS: &str = "claim-link revocations";
/// The background task that ends access on tenant status changes (spec 09b → Tenant status).
pub const TENANT_SWEEP: &str = "tenant sweep";
/// The background task that deletes the service-token rows no check needs (kn-dev spec p4/02 C21).
pub const SERVICE_TOKEN_CLEANUP: &str = "service token cleanup";
/// The startup task that loads kn-identity's outbox partitions.
pub const OUTBOX_PARTITIONS: &str = "outbox partitions";
/// The startup task that checks `KN_REVOCATIONS`.
pub const REVOCATIONS_CHECK: &str = "revocations bucket check";
/// kn-identity's outbox relay.
pub const OUTBOX_RELAY: &str = "identity outbox relay";
/// The startup task that loads the audit queue's partitions.
pub const AUDIT_PARTITIONS: &str = "audit outbox partitions";
/// The background task that drains the audit queue (spec p2/11 → Durable transfer).
pub const AUDIT_RELAY: &str = "audit outbox relay";
/// The background task that sums the lanes and re-publishes what core has not stored.
pub const AUDIT_PENDING_PASS: &str = "audit pending pass";
/// The background task that closes coalescing windows past their deadline.
pub const AUDIT_WINDOW_CLOSER: &str = "audit window closer";
/// The shutdown step that joins detached attempts and their outcome writes.
pub const ATTEMPTS_JOIN: &str = "attempts join";
/// The config broadcast consumer's name.
pub const CONFIG_CONSUMER: &str = "kn-identity-config";
fn millis(view: &View, key: &str, fallback: Duration) -> Duration {
    view.millis_or(key, fallback)
}

/// The lifecycle timings, read live from the `service.*` settings.
pub fn timings(settings: &IdentitySettings) -> Live<Timings> {
    let settings = settings.settings().clone();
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

fn broadcast(settings: &IdentitySettings) -> Live<BroadcastSettings> {
    let settings = settings.settings().clone();
    Live::from_fn(move || {
        let view = settings.platform();
        let d = BroadcastSettings::default();
        BroadcastSettings {
            idle_heartbeat: millis(&view, "events.broadcast.idle-heartbeat-ms", d.idle_heartbeat),
            subscribe_retry: millis(&view, "events.subscribe.retry-ms", d.subscribe_retry),
        }
    })
}

fn backstop(settings: &IdentitySettings) -> Live<Duration> {
    let settings = settings.settings().clone();
    Live::from_fn(move || settings.platform().seconds_or(BACKSTOP_KEY, BACKSTOP_DEFAULT))
}

/// Applies `service.log-filter` and `telemetry.traces.sample-ratio`.
pub fn push_telemetry(settings: &IdentitySettings) {
    let Some(controls) = kn_telemetry::controls() else {
        return;
    };
    let view = settings.settings().platform();
    if let Ok(filter) = view.get::<String>("service.log-filter")
        && let Err(error) = controls.set_log_filter(&filter)
    {
        tracing::warn!(%error, "service.log-filter not applied");
    }
    if let Ok(ratio) = view.get::<f64>("telemetry.traces.sample-ratio") {
        controls.set_sample_ratio(ratio);
    }
}

/// The config handlers (rule 3): the tenant registry on `tenants`, core's `principal-grant` keys on
/// `module-signing-keys` (kn-dev spec p4/02 C20 (4)), the settings on every settings name. A
/// `reloaded` delivery, once the registry has reloaded, also wakes the tenant sweep through
/// `reloaded` to run the tenant part of the gap sweep (spec 09b → Missed events), and refetches
/// core's keys. A failed `reloaded` refetch does not fail the delivery
/// ([`crate::core_keys::on_config_changed`]).
pub fn dispatcher(
    settings: &IdentitySettings,
    tenants: &Tenants,
    reloaded: Arc<Notify>,
    hasher: &Hasher,
    core_keys: &Arc<CoreKeys>,
    job_calls: &Arc<crate::retention::JobCalls>,
) -> ConfigDispatcher {
    let registry = tenants.clone();
    let keys = core_keys.clone();
    let calls = job_calls.clone();
    let mut dispatcher = ConfigDispatcher::new()
        .on(TENANTS, move |delivery| {
            let (registry, reloaded) = (registry.clone(), reloaded.clone());
            async move {
                registry.apply(&delivery).await?;
                if delivery.is_reloaded() {
                    reloaded.notify_one();
                }
                Ok(())
            }
        })
        .on(MODULE_SIGNING_KEYS, move |delivery| {
            let (keys, calls) = (keys.clone(), calls.clone());
            async move {
                // Core's `module-call` keys too (kn-dev spec p5/08 C24); a failed refetch keeps
                // the set, and an unknown `kid` refetches on its own.
                if let Err(error) = calls.refresh().await {
                    tracing::warn!(%error, "core's module-call keys were not refetched; the current set is kept");
                }
                crate::core_keys::on_config_changed(&keys, &delivery).await?;
                Ok(())
            }
        });
    for name in CONFIG_NAMES {
        let settings = settings.clone();
        let hasher = hasher.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let settings = settings.clone();
            let hasher = hasher.clone();
            async move {
                settings.apply(&delivery).await?;
                hasher.set_workers(settings.platform().hash_workers());
                push_telemetry(&settings);
                Ok(())
            }
        });
    }
    dispatcher
}

/// The `connected-apps` handler (kn-dev spec p5/08 C9, C10): the registry's only mutation, then
/// the reconcile of every tenant it reloaded.
pub fn connected_apps_handler(
    state: AppState,
) -> impl Fn(
    kn_nats::config::ConfigDelivery,
) -> futures::future::BoxFuture<'static, Result<(), kn_nats::config::HandlerError>>
+ Send
+ Sync
+ 'static {
    move |delivery| {
        let state = state.clone();
        Box::pin(async move {
            let reloaded = state.connected_apps.apply(&delivery).await?;
            crate::connected_apps::registry::reconcile_after(&state, &reloaded).await;
            Ok(())
        })
    }
}

/// The `auth-methods` handler (kn-dev spec p9/09 R34): a deleted node-bound method's grants and
/// sessions end ([`crate::method_removal`]). Every other change is read per request.
pub fn method_removal_handler(
    state: AppState,
) -> impl Fn(
    kn_nats::config::ConfigDelivery,
) -> futures::future::BoxFuture<'static, Result<(), kn_nats::config::HandlerError>>
+ Send
+ Sync
+ 'static {
    move |delivery| {
        let state = state.clone();
        Box::pin(async move {
            let (Some(changed), Some(tenant)) = (delivery.changed(), delivery.tenant()) else {
                return Ok(());
            };
            if changed.change != kn_nats::config::ConfigChange::Deleted {
                return Ok(());
            }
            let ended = crate::method_removal::ended(&state, tenant.as_uuid(), changed.record_id).await?;
            if ended != crate::method_removal::Ended::default() {
                tracing::info!(
                    target: "security",
                    action = "auth-method.removed",
                    tenant_id = %tenant.as_uuid(),
                    method_id = %changed.record_id,
                    grants = ended.grants,
                    sessions = ended.sessions,
                    "a removed sign-in method's grants and sessions ended"
                );
            }
            Ok(())
        })
    }
}

/// The `custom-hosts` handler (kn-dev spec p9/10 R19): the custom-host registry's only mutation.
pub fn custom_hosts_handler(
    hosts: crate::hosts::Hosts,
) -> impl Fn(
    kn_nats::config::ConfigDelivery,
) -> futures::future::BoxFuture<'static, Result<(), kn_nats::config::HandlerError>>
+ Send
+ Sync
+ 'static {
    move |delivery| {
        let hosts = hosts.clone();
        Box::pin(async move {
            hosts.apply(&delivery).await?;
            Ok(())
        })
    }
}

/// The startup task `connected apps` (kn-dev spec p5/08 C9): every tenant's apps, then the
/// reconcile of every routable tenant (a change made while kn-identity was down). Readiness waits
/// for it; it waits for the tenant registry, which `settings load` reads at the same time.
pub fn connected_apps_load(state: AppState) -> StartupTask {
    StartupTask::new(CONNECTED_APPS_LOAD, move || {
        let state = state.clone();
        async move { load_and_reconcile_apps(&state).await }
    })
}

/// The body of the startup task `connected apps`: load every tenant's apps, wait for the tenant
/// registry, then reconcile every routable tenant.
///
/// # Errors
///
/// The apps could not be loaded, or the tenant registry did not load within 30 s.
pub(crate) async fn load_and_reconcile_apps(state: &crate::web::Identity) -> Result<(), BoxError> {
    state.connected_apps.load().await?;
    let mut waited = Duration::ZERO;
    while !state.tenants.is_loaded() {
        if waited >= Duration::from_secs(30) {
            return Err(BoxError::from("the tenant registry is not loaded yet"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += Duration::from_millis(100);
    }
    crate::connected_apps::registry::reconcile_after(state, &crate::connected_apps::registry::Reloaded::All).await;
    Ok(())
}

type Slot = Arc<Mutex<Option<ConfigSubscription>>>;

/// The settings load (subscribe first, then load the tenant and custom-host registries and the
/// settings) and the task that applies config events after it. Until the custom-host registry
/// loads, kn-identity is not ready (kn-dev spec p9/10 R29).
pub fn settings_tasks(
    nats: Nats,
    settings: IdentitySettings,
    tenants: Tenants,
    hosts: crate::hosts::Hosts,
    dispatcher: ConfigDispatcher,
    hasher: Hasher,
) -> (StartupTask, BackgroundTask) {
    let slot: Slot = Arc::new(Mutex::new(None));
    let subscribed = CancellationToken::new();
    let load = {
        let (slot, subscribed, settings, hasher) = (slot.clone(), subscribed.clone(), settings.clone(), hasher.clone());
        StartupTask::new(SETTINGS_LOAD, move || {
            let (slot, subscribed, settings, tenants, hosts, nats, dispatcher, hasher) = (
                slot.clone(),
                subscribed.clone(),
                settings.clone(),
                tenants.clone(),
                hosts.clone(),
                nats.clone(),
                dispatcher.clone(),
                hasher.clone(),
            );
            async move {
                // A retry after a failed load keeps the subscription it already made.
                let missing = slot.lock().unwrap_or_else(PoisonError::into_inner).is_none();
                if missing {
                    let subscription = dispatcher
                        .subscribe(&nats, CONFIG_CONSUMER, broadcast(&settings), &subscribed)
                        .await?;
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(subscription.with_backstop(backstop(&settings)));
                }
                tenants.load().await?;
                hosts.load().await?;
                settings.settings().load().await?;
                settings.observe();
                hasher.set_workers(settings.platform().hash_workers());
                push_telemetry(&settings);
                Ok::<(), BoxError>(())
            }
        })
    };
    let run = BackgroundTask::critical(SETTINGS_EVENTS, move |cancel| {
        let (slot, subscribed) = (slot.clone(), subscribed.clone());
        async move {
            let _stop = subscribed.drop_guard();
            let subscription = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            match subscription {
                Some(subscription) => {
                    subscription.run(cancel).await;
                    Ok(())
                }
                None => Err(BoxError::from("the settings subscription was not made")),
            }
        }
    });
    (load, run)
}

/// The schema is at head (serve never migrates).
pub fn schema_check(db: Db, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(SCHEMA_CHECK, move || {
        let db = db.clone();
        async move {
            check_schema(&db, &crate::migrate::migrations(), migrate_command).await?;
            Ok(())
        }
    })
}

/// The KV buckets exist (serve never creates them).
pub fn bucket_check(kv: Arc<NatsKv>, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(BUCKET_CHECK, move || {
        let kv = kv.clone();
        async move {
            kv.check().await.map_err(|e| {
                BoxError::from(format!(
                    "KV buckets missing or unreachable: run `{migrate_command}` ({e})"
                ))
            })
        }
    })
}

/// The partitions of kn-identity's own outbox are loaded (spec p1/09b → kn-identity's outbox).
pub fn outbox_partitions(db: Db, outbox: Outbox) -> StartupTask {
    StartupTask::new(OUTBOX_PARTITIONS, move || {
        let (db, outbox) = (db.clone(), outbox.clone());
        async move {
            outbox.load(&db).await?;
            Ok(())
        }
    })
}

/// `KN_REVOCATIONS` exists with its declared values (finding 4): the relay's markers have
/// nowhere to go without it, so serve is not ready.
pub fn revocations_check(nats: Nats, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(REVOCATIONS_CHECK, move || {
        let nats = nats.clone();
        async move {
            kn_nats::buckets::check(&nats, &[KN_REVOCATIONS], migrate_command).await?;
            Ok(())
        }
    })
}

/// Read-only verification of the migration-owned canonical creation/delivery stream.
pub fn delivery_queue_check(nats: Nats, settings: IdentitySettings) -> StartupTask {
    StartupTask::new("identity delivery queue check", move || {
        let nats = nats.clone();
        let settings = settings.clone();
        async move {
            let delivery = settings.platform().delivery();
            let limit = u64::try_from(delivery.stream_max_bytes)
                .map_err(|_| BoxError::from("invalid identity delivery queue bounds"))?;
            crate::delivery::queue::check(nats.jetstream(), limit).await?;
            crate::delivery::quarantine::check(
                nats.jetstream(),
                delivery.quarantine_max_bytes,
                delivery.max_request_bytes,
            )
            .await?;
            Ok(())
        }
    })
}

/// kn-identity's relay over its own outbox, publishing on its own NATS connection (a critical
/// task: a drain loop that ends stops the process, spec 01 C18).
pub fn outbox_relay(db: &Db, outbox: Outbox, nats: Nats, settings: &IdentitySettings) -> BackgroundTask {
    let settings = settings.clone();
    let live = Live::from_fn(move || settings.platform().relay());
    let relay = Arc::new(Relay::new(db, outbox, Arc::new(nats), live));
    BackgroundTask::critical(OUTBOX_RELAY, move |cancel| {
        let relay = relay.clone();
        async move { relay.run(cancel).await.map_err(BoxError::from) }
    })
}

/// The partitions of the audit queue are loaded (spec p2/11 → Durable transfer).
pub fn audit_partitions(db: Db, outbox: Outbox) -> StartupTask {
    StartupTask::new(AUDIT_PARTITIONS, move || {
        let (db, outbox) = (db.clone(), outbox.clone());
        async move {
            outbox.load(&db).await?;
            Ok(())
        }
    })
}

fn audit_relay_of(db: &Db, outbox: Outbox, nats: Nats, settings: &IdentitySettings) -> Relay {
    let settings = settings.clone();
    let live = Live::from_fn(move || crate::audit::pending::relay_settings(&settings));
    Relay::new(db, outbox, Arc::new(nats), live)
}

/// The relay over the audit queue, beside kn-identity's outbox relay and independent of it: a full
/// `KN_AUDIT` stalls only this one. Critical, like that relay.
pub fn audit_relay(db: &Db, outbox: Outbox, nats: Nats, settings: &IdentitySettings) -> BackgroundTask {
    let relay = Arc::new(audit_relay_of(db, outbox, nats, settings));
    BackgroundTask::critical(AUDIT_RELAY, move |cancel| {
        let relay = relay.clone();
        async move { relay.run(cancel).await.map_err(BoxError::from) }
    })
}

/// The pending pass (restartable: it holds no state a restart loses).
pub fn audit_pending_pass(state: AppState, nats: Nats) -> BackgroundTask {
    BackgroundTask::restartable(AUDIT_PENDING_PASS, move |cancel| {
        let (state, nats) = (state.clone(), nats.clone());
        async move {
            let relay = audit_relay_of(&state.db, state.audit.outbox().clone(), nats, &state.settings);
            crate::audit::pending::run(state, relay, cancel).await;
            Ok(())
        }
    })
}

/// The window closer (restartable: every window is a row).
pub fn audit_window_closer(state: AppState) -> BackgroundTask {
    BackgroundTask::restartable(AUDIT_WINDOW_CLOSER, move |cancel| {
        let state = state.clone();
        async move {
            crate::audit::coalesce::run(state, cancel).await;
            Ok(())
        }
    })
}

/// The `service token cleanup`, hourly (restartable: it holds no state).
pub fn service_token_cleanup(state: AppState) -> BackgroundTask {
    BackgroundTask::restartable(SERVICE_TOKEN_CLEANUP, move |cancel| {
        let state = state.clone();
        async move {
            crate::service_token::run_cleanup(state, cancel).await;
            Ok(())
        }
    })
}

/// The background task `recovery link cleanup` (kn-dev spec p5/03 C16): at start, then hourly.
pub const RECOVERY_CLEANUP: &str = "recovery link cleanup";

/// The `recovery link cleanup` (restartable: it holds no state).
pub fn recovery_cleanup(state: AppState) -> BackgroundTask {
    BackgroundTask::restartable(RECOVERY_CLEANUP, move |cancel| {
        let state = state.clone();
        async move {
            crate::recovery::run_cleanup(state, cancel).await;
            Ok(())
        }
    })
}

/// The task `impersonation sweep` (kn-dev spec p10/14 R44, R53).
pub const IMPERSONATION_SWEEP: &str = "impersonation sweep";

/// The `impersonation sweep`, every `identity.impersonation.sweep-seconds` (restartable: it holds
/// no state, every ending is a row).
pub fn impersonation_sweep(state: AppState) -> BackgroundTask {
    BackgroundTask::restartable(IMPERSONATION_SWEEP, move |cancel| {
        let state = state.clone();
        async move {
            crate::impersonation::sweep::run(state, cancel).await;
            Ok(())
        }
    })
}

/// The `sign-in link cleanup`, hourly (kn-dev spec p5/10 → Retention; restartable: it holds no
/// state).
pub fn sign_in_link_cleanup(state: AppState) -> BackgroundTask {
    BackgroundTask::restartable(SIGN_IN_LINK_CLEANUP, move |cancel| {
        let state = state.clone();
        async move {
            crate::magic_link::cleanup::run(state, cancel).await;
            Ok(())
        }
    })
}

/// The name of [`sign_in_link_cleanup`].
pub const SIGN_IN_LINK_CLEANUP: &str = "sign-in link cleanup";

/// The task `history prune` (kn-dev spec p5/04 C5): the tenant prunes a lowered history depth
/// enqueued from the settings handlers ([`history_prune_handler`]).
pub fn history_prune(state: AppState, prunes: crate::password::history::Prunes) -> BackgroundTask {
    BackgroundTask::restartable(HISTORY_PRUNE, move |cancel| {
        let (state, prunes) = (state.clone(), prunes.clone());
        async move {
            prunes.run(&state, cancel).await;
            Ok(())
        }
    })
}

/// The name of [`history_prune`].
pub const HISTORY_PRUNE: &str = "history prune";

/// A settings handler that only enqueues a history-depth check (rule 3 binds the registry, which
/// the settings handler before it applied): the tenant of a tenant event, every tenant otherwise.
pub fn history_prune_handler(
    prunes: crate::password::history::Prunes,
) -> impl Fn(
    kn_nats::config::ConfigDelivery,
) -> futures::future::BoxFuture<'static, Result<(), kn_nats::config::HandlerError>>
+ Send
+ Sync
+ 'static {
    move |delivery| {
        prunes.enqueue(delivery.tenant().map(|tenant| tenant.as_uuid()));
        Box::pin(async { Ok(()) })
    }
}

/// The admission limits, read live.
pub fn admission_limits(settings: &IdentitySettings) -> Live<crate::audit::admission::Limits> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let values = settings.platform();
        crate::audit::admission::Limits {
            tenant: values.admission_tenant(),
            address: values.admission_address(),
        }
    })
}

/// Claim-link revocation (restartable: each start sweeps first, the reconnect and gap rule).
pub fn claim_link_revocations(state: AppState, nats: Nats) -> BackgroundTask {
    BackgroundTask::restartable(CLAIM_LINK_REVOCATIONS, move |cancel| {
        let (state, nats) = (state.clone(), nats.clone());
        async move {
            crate::claim::run_revocations(&state, nats.jetstream(), cancel)
                .await
                .map_err(BoxError::from)
        }
    })
}

/// Receipt-bound automatic work, immutable Notify dispatch, and retained intent recovery.
pub fn delivery_worker(state: AppState, nats: Nats) -> BackgroundTask {
    BackgroundTask::restartable("identity delivery work", move |cancel| {
        let (state, nats) = (state.clone(), nats.clone());
        async move {
            crate::delivery::worker::run(&state, nats.jetstream(), cancel)
                .await
                .map_err(BoxError::from)
        }
    })
}

/// The tenant sweep (restartable): the durable work consumer `kn-identity-tenant-sweep` on
/// `kn.config.tenants.>`, and the tenant part of the gap sweep on each `reloaded`.
pub fn tenant_sweep(state: AppState, nats: Nats, reloaded: Arc<Notify>) -> BackgroundTask {
    BackgroundTask::restartable(TENANT_SWEEP, move |cancel| {
        let (state, nats, reloaded) = (state.clone(), nats.clone(), reloaded.clone());
        async move {
            crate::sweeps::run_tenant_sweep(&state, nats.jetstream(), reloaded, cancel)
                .await
                .map_err(BoxError::from)
        }
    })
}

/// `/actuator/info`'s `identity` member (spec p1/09a → Direct login, finding 24): the two
/// direct-login switches, `directLogin.allowed` (the bootstrap value
/// `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`) and `directLogin.enabled` (the platform setting
/// `identity.direct-login.enabled`, read at each request). Two booleans, never a secret.
pub fn info(settings: &IdentitySettings, direct_login_allowed: bool) -> InfoEntry {
    let settings = settings.clone();
    InfoEntry::new("identity", move || {
        serde_json::json!({
            "directLogin": {
                "allowed": direct_login_allowed,
                "enabled": settings.platform().direct_login_enabled(),
            }
        })
    })
}

/// NATS is connected.
pub fn nats_health(nats: Nats) -> HealthCheck {
    HealthCheck::new("nats", move || {
        let connected = nats.is_connected();
        async move {
            if connected {
                HealthStatus::Up
            } else {
                HealthStatus::OutOfService
            }
        }
    })
}

/// Drain NATS, then close the pool.
pub fn shutdown_steps(db: Db, nats: Nats, attempts: TaskTracker) -> [ShutdownStep; 3] {
    [
        // Before the KV and the database go: a detached attempt's write finishes or reaches its
        // deadline here, so it stays counted.
        ShutdownStep::with_deadline(ATTEMPTS_JOIN, ShutdownPhase::Messaging, move |deadline| async move {
            attempts.close();
            if tokio::time::timeout_at(deadline, attempts.wait()).await.is_err() {
                tracing::warn!("detached attempts outlived the shutdown deadline");
            }
        }),
        ShutdownStep::with_deadline("nats", ShutdownPhase::Messaging, move |deadline| async move {
            if let Err(error) = nats
                .drain(deadline.saturating_duration_since(tokio::time::Instant::now()))
                .await
            {
                tracing::warn!(%error, "NATS drain failed");
            }
        }),
        ShutdownStep::new("database pool", ShutdownPhase::Storage, move || async move {
            db.close().await;
        }),
    ]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::{Value, json};

    use crate::settings::DIRECT_LOGIN_ENABLED;
    use crate::testing::{Served, harness_with, lazy_db};

    /// Spec p1/09a → Direct login, finding 24: `/actuator/info` shows both direct-login
    /// switches next to `build`: the bootstrap opt-in and the setting's value.
    #[tokio::test]
    async fn info_shows_the_direct_login_switches() {
        for (allowed, enabled) in [(false, false), (false, true), (true, false), (true, true)] {
            let h = harness_with(lazy_db(), vec![(DIRECT_LOGIN_ENABLED, json!(enabled))], allowed).await;
            let served = Served::start(h.state.clone()).await;
            let text = reqwest::get(format!("http://{}/actuator/info", served.addr))
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            let body: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                body,
                json!({
                    "build": { "name": crate::BUILD.name, "version": crate::BUILD.version },
                    "identity": { "directLogin": { "allowed": allowed, "enabled": enabled } },
                }),
                "{allowed} {enabled}"
            );
            served.stop().await;
        }
    }
}
