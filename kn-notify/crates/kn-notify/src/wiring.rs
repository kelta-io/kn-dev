//! Explicit lifecycle wiring; serve checks resources, while migration jobs create them.
use crate::{queue, settings::NotifySettings};
use kn_config::Live;
use kn_db::Db;
use kn_nats::{BroadcastSettings, Nats, config::ConfigDispatcher};
use kn_outbox::{Outbox, Relay, RelaySettings};
use kn_service::{
    BackgroundTask, BoxError, HealthCheck, HealthStatus, InfoEntry, ShutdownPhase, ShutdownStep,
    StartupTask, Timings,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Set only after an initial complete config Reloaded and all read-only checks succeed.
#[derive(Clone, Default)]
pub struct Admission(Arc<AtomicBool>);
impl Admission {
    /// Live request gate shared by public and internal send handlers.
    pub fn live(&self) -> Live<bool> {
        let flag = self.0.clone();
        Live::from_fn(move || flag.load(Ordering::Acquire))
    }
}
/// Live process timings use the shared service namespace.
pub fn timings(settings: &NotifySettings) -> Live<Timings> {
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
fn telemetry(settings: &NotifySettings) {
    if let Some(controls) = kn_telemetry::controls() {
        let v = settings.settings().platform();
        if let Ok(filter) = v.get::<String>("service.log-filter") {
            let _ = controls.set_log_filter(&filter);
        }
        if let Ok(ratio) = v.get::<f64>("telemetry.traces.sample-ratio") {
            controls.set_sample_ratio(ratio);
        }
    }
}
/// The non-listener config follower starts before startup checks and remains supervised.
pub fn config_task(
    nats: Nats,
    settings: NotifySettings,
    loaded: Arc<AtomicBool>,
    calls: Arc<crate::module_calls::Calls>,
) -> BackgroundTask {
    // A rotation of core's signing rings refetches the module-call keys (kn-dev spec p4/07 C18,
    // rule 3): the new set replaces the old, so a `kid` no longer listed is dropped. A failed
    // refetch of a change retries the delivery. A reload (the initial one, the backstop) refetches
    // too, but its failure fails nothing: the settings must not wait on core's keys, and the key
    // cache fetches on the first call and on an unknown `kid`.
    let mut dispatcher =
        ConfigDispatcher::new().on(crate::module_calls::KEYS_CONFIG, move |delivery| {
            let calls = calls.clone();
            async move {
                match calls.refresh().await {
                    Err(_) if delivery.is_reloaded() => Ok(()),
                    result => result,
                }
            }
        });
    for name in kn_settings::CONFIG_NAMES {
        let settings = settings.clone();
        dispatcher = dispatcher.on(name, move |delivery| {
            let settings = settings.clone();
            async move {
                settings.settings().apply(&delivery).await?;
                telemetry(&settings);
                Ok(())
            }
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
    BackgroundTask::restartable("notify settings events", move |cancel| {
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
                .subscribe(&nats, "kn-notify-config", broadcast, &cancel)
                .await?
                .with_initial_reload()
                .with_backstop(backstop)
                .with_resynchronized(Arc::new(move || loaded.store(true, Ordering::Release)));
            // Subscribe first so changes racing the initial HTTP load remain queued.
            // Settings.apply(reloaded) deliberately cannot initialize an unloaded registry.
            settings.settings().load().await?;
            telemetry(&settings);
            subscription.run(cancel).await;
            Ok(())
        }
    })
}
/// One serial startup transaction of checks avoids relying on concurrent StartupTask ordering.
pub fn checks(
    db: Db,
    nats: Nats,
    outbox: Outbox,
    settings: NotifySettings,
    loaded: Arc<AtomicBool>,
    admission: Admission,
    command: &'static str,
) -> StartupTask {
    StartupTask::new(
        "notify schema, settings, outbox and stream checks",
        move || {
            let (db, nats, outbox, settings, loaded, admission) = (
                db.clone(),
                nats.clone(),
                outbox.clone(),
                settings.clone(),
                loaded.clone(),
                admission.clone(),
            );
            async move {
                kn_db::migrate::check_schema(&db, &crate::migrate::migrations(), command).await?;
                outbox.load(&db).await?;
                if !initial_settings_ready(&settings, &loaded) {
                    return Err(BoxError::from(
                        "Notification initial configuration reload is pending",
                    ));
                }
                queue::check(nats.jetstream(), settings.platform().stream_bytes())
                    .await
                    .map_err(|_| {
                        BoxError::from(
                            "Notification work stream unavailable; run the migration job",
                        )
                    })?;
                admission.0.store(true, Ordering::Release);
                Ok(())
            }
        },
    )
}
/// Relay reads existing shared outbox knobs, without adding module-specific settings.
pub fn relay(db: &Db, outbox: Outbox, nats: Nats, settings: &NotifySettings) -> BackgroundTask {
    let settings = settings.settings().clone();
    let live = Live::from_fn(move || {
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
    });
    let relay = Arc::new(Relay::new(db, outbox, Arc::new(nats), live));
    BackgroundTask::critical("notify outbox relay", move |cancel| {
        let relay = relay.clone();
        async move { relay.run(cancel).await.map_err(BoxError::from) }
    })
}
/// Dependency probes report only status; no broker URL or database diagnostic is exposed.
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
fn initial_settings_ready(settings: &NotifySettings, synchronized: &AtomicBool) -> bool {
    settings.settings().is_loaded() && synchronized.load(Ordering::Acquire)
}

/// Safe process information omits recipient, SMTP configuration, content and credentials.
pub fn info(settings: NotifySettings, loaded: Arc<AtomicBool>) -> InfoEntry {
    InfoEntry::new(
        "notify",
        move || serde_json::json!({"settingsLoaded":initial_settings_ready(&settings, &loaded),"deliveryConcurrency":settings.platform().concurrency()}),
    )
}
/// Drain messaging before closing the database, within the common process deadline.
pub fn shutdown(db: Db, nats: Nats) -> [ShutdownStep; 2] {
    [
        ShutdownStep::with_deadline(
            "notify nats",
            ShutdownPhase::Messaging,
            move |deadline| async move {
                let _ = nats
                    .drain(deadline.saturating_duration_since(tokio::time::Instant::now()))
                    .await;
            },
        ),
        ShutdownStep::new(
            "notify database",
            ShutdownPhase::Storage,
            move || async move {
                db.close().await;
            },
        ),
    ]
}

/// A bounded process health probe also checks the database transaction pool.
pub fn database_health(db: Db) -> HealthCheck {
    HealthCheck::new("notify database", move || {
        let db = db.clone();
        async move {
            match db.begin_platform("notify.health").await {
                Ok(tx) => {
                    if tx.commit().await.is_ok() {
                        HealthStatus::Up
                    } else {
                        HealthStatus::OutOfService
                    }
                }
                Err(_) => HealthStatus::OutOfService,
            }
        }
    })
}

#[cfg(test)]
mod tests;
