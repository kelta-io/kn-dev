//! Startup, readiness and shutdown (spec p1/10 → Startup, readiness and shutdown).
//!
//! [`register`] adds to a `kn_service::Service`, before any listener serves:
//!
//! - the startup tasks, each retried with backoff; readiness waits for all of them: the
//!   settings (1), the NATS connection and the consumers (2), the tenant registry (3), the route
//!   table (4), the JWKS cache (5), the revocation view (6), the route policies (7) and, when
//!   PROXY is `required`, a non-empty sender list (8). The loads of 1, 3, 4 and 7 wait until
//!   task 2 subscribed, so a change that lands during a load is delivered after it (rule 3);
//! - the background tasks: the config subscription and the principal invalidations (critical),
//!   the periodic JWKS refresh (restartable), the revocation follower (critical), the PAT
//!   last-used reports (restartable; kn-dev spec p2/01 → Edge, step 8) and the `access.denied`
//!   reports (restartable; kn-dev spec p2/11 → Edge reports);
//! - the `nats` health check; at shutdown the last audit flush, then the NATS drain.
//!
//! After ready, a failed reload keeps the current state; readiness stays `UP` through a NATS or
//! core outage (spec 01 R3).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use kn_config::Live;
use kn_nats::config::ConfigSubscription;
use kn_nats::{Broadcast, BroadcastSettings, Nats};
use kn_service::{
    BackgroundTask, BoxError, HealthCheck, HealthStatus, Service, ShutdownPhase, ShutdownStep, StartupTask, Timings,
};
use kn_settings::{BACKSTOP_DEFAULT, BACKSTOP_KEY};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::bootstrap::ProxyProtocol;
use crate::pipeline::Edge;
use crate::settings::{JWKS_REFRESH, PAT_LAST_USED_MAX, PAT_LAST_USED_WINDOW, QUOTA_USAGE_WINDOW};
use crate::{principal, revocation};

/// Startup task 1.
pub const SETTINGS_LOAD: &str = "edge settings";
/// Startup task 2.
pub const NATS_SUBSCRIPTIONS: &str = "nats subscriptions";
/// Startup task 3.
pub const TENANT_REGISTRY: &str = "tenant registry";
/// Startup task 4.
pub const ROUTE_TABLE: &str = "route table";
/// Startup task 5.
pub const JWKS_LOAD: &str = "jwks";
/// Startup task 6.
pub const REVOCATION_VIEW: &str = "revocation view";
/// Startup task 7.
pub const ROUTE_POLICIES: &str = "route policies";
/// Startup task 8.
pub const PROXY_SETTINGS: &str = "proxy settings";
/// Startup task 9: the custom-host registry's first load (kn-dev spec p9/10 R19).
pub const CUSTOM_HOSTS: &str = "custom hosts";
/// Every startup task, in the spec's order.
pub const STARTUP_TASKS: [&str; 9] = [
    SETTINGS_LOAD,
    NATS_SUBSCRIPTIONS,
    TENANT_REGISTRY,
    ROUTE_TABLE,
    JWKS_LOAD,
    REVOCATION_VIEW,
    ROUTE_POLICIES,
    PROXY_SETTINGS,
    CUSTOM_HOSTS,
];

/// The background task that applies config events.
pub const CONFIG_EVENTS: &str = "config events";
/// The background task that applies principal invalidations.
pub const PRINCIPAL_INVALIDATIONS: &str = "principal invalidations";
/// The background task that refreshes the JWKS.
pub const JWKS_REFRESH_TASK: &str = "jwks refresh";
/// The background task that keeps the revocation view current.
pub const REVOCATION_FOLLOWER: &str = "revocation follower";
/// The background task that reports the PATs the edge admitted (kn-dev spec p2/01).
pub const PAT_LAST_USED: &str = "pat last-used";
/// The rate admission context's supervisor (kn-dev spec p2/18).
const RATE_ADMISSION: &str = "rate admission context";
/// The background task that reports the API calls the edge forwarded (kn-dev spec p2/06).
pub const QUOTA_USAGE: &str = "quota usage";
/// The background task that reports the edge's denials (kn-dev spec p2/11).
pub const AUDIT_REPORTS: &str = "audit reports";
/// Every background task.
pub const BEFORE_READY_TASKS: [&str; 2] = [CONFIG_EVENTS, RATE_ADMISSION];
/// Tasks started after readiness.
pub const BACKGROUND_TASKS: [&str; 6] = [
    PRINCIPAL_INVALIDATIONS,
    JWKS_REFRESH_TASK,
    REVOCATION_FOLLOWER,
    PAT_LAST_USED,
    QUOTA_USAGE,
    AUDIT_REPORTS,
];

/// How often the last-used task re-reads its window, so a changed window applies at once.
const PAT_WINDOW_POLL: Duration = Duration::from_secs(1);

/// One last-used window: waits until `edge.pat.last-used-window-seconds` after it started, read
/// again every second (a changed window ends the running one by now plus the new value), or
/// until `cancel`. Then reports the window with its end as `at`.
async fn pat_window(edge: &Edge, cancel: &CancellationToken) {
    wait_window(edge, cancel, PAT_LAST_USED_WINDOW).await;
    let max = usize::try_from(edge.settings().platform().u64(PAT_LAST_USED_MAX)).unwrap_or(usize::MAX);
    edge.pats().report(jiff::Timestamp::now(), max).await;
}

/// One usage window: waits for `edge.quota.usage-window-seconds` as [`pat_window`] does, then
/// reports the API calls forwarded in it.
async fn usage_window(edge: &Edge, cancel: &CancellationToken) {
    wait_window(edge, cancel, QUOTA_USAGE_WINDOW).await;
    edge.api_calls().report().await;
}

/// Waits until the window `key` (seconds) after the call, read again every second, or until
/// `cancel`.
async fn wait_window(edge: &Edge, cancel: &CancellationToken, key: &str) {
    let started = tokio::time::Instant::now();
    loop {
        let window = edge.settings().platform().seconds(key);
        let end = started + window;
        let now = tokio::time::Instant::now();
        if now >= end {
            break;
        }
        tokio::select! {
            () = cancel.cancelled() => break,
            () = tokio::time::sleep_until(end.min(now + PAT_WINDOW_POLL)) => {}
        }
    }
}

/// The config broadcast consumer's name.
pub const CONFIG_CONSUMER: &str = "kn-edge-config";

const NATS_CONNECT_WAIT: Duration = Duration::from_secs(5);

/// Opens once task 2 subscribed; the config loads wait for it.
#[derive(Clone, Debug)]
struct Latch(Arc<watch::Sender<bool>>);

impl Latch {
    fn new() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }

    fn open(&self) {
        self.0.send_replace(true);
    }

    async fn wait(&self) {
        let mut opened = self.0.subscribe();
        // The sender lives as long as `self`.
        let _ = opened.wait_for(|open| *open).await;
    }
}

fn millis(edge: &Edge, key: &str, fallback: Duration) -> Duration {
    edge.settings().settings().platform().millis_or(key, fallback)
}

/// The lifecycle timings, read live from the `service.*` settings.
pub fn timings(edge: &Edge) -> Live<Timings> {
    let edge = edge.clone();
    Live::from_fn(move || {
        let d = Timings::default();
        Timings {
            drain_delay: millis(&edge, "service.shutdown.drain-delay-ms", d.drain_delay),
            shutdown_deadline: millis(&edge, "service.shutdown.deadline-ms", d.shutdown_deadline),
            health_check_timeout: millis(&edge, "service.health.check-timeout-ms", d.health_check_timeout),
            backoff_initial: millis(&edge, "service.startup.backoff-initial-ms", d.backoff_initial),
            backoff_max: millis(&edge, "service.startup.backoff-max-ms", d.backoff_max),
        }
    })
}

fn broadcast(edge: &Edge) -> Live<BroadcastSettings> {
    let edge = edge.clone();
    Live::from_fn(move || {
        let d = BroadcastSettings::default();
        BroadcastSettings {
            idle_heartbeat: millis(&edge, "events.broadcast.idle-heartbeat-ms", d.idle_heartbeat),
            subscribe_retry: millis(&edge, "events.subscribe.retry-ms", d.subscribe_retry),
        }
    })
}

fn backstop(edge: &Edge) -> Live<Duration> {
    let edge = edge.clone();
    Live::from_fn(move || {
        edge.settings()
            .settings()
            .platform()
            .seconds_or(BACKSTOP_KEY, BACKSTOP_DEFAULT)
    })
}

/// Applies `service.log-filter` and `telemetry.traces.sample-ratio`.
pub fn push_telemetry(edge: &Edge) {
    let Some(controls) = kn_telemetry::controls() else {
        return;
    };
    let view = edge.settings().settings().platform();
    if let Ok(filter) = view.get::<String>("service.log-filter")
        && let Err(error) = controls.set_log_filter(&filter)
    {
        tracing::warn!(%error, "service.log-filter not applied");
    }
    if let Ok(ratio) = view.get::<f64>("telemetry.traces.sample-ratio") {
        controls.set_sample_ratio(ratio);
    }
}

type Slot<T> = Arc<Mutex<Option<T>>>;

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

fn is_empty<T>(slot: &Slot<T>) -> bool {
    slot.lock().unwrap_or_else(PoisonError::into_inner).is_none()
}

fn put<T>(slot: &Slot<T>, value: T) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
}

/// A startup task that waits for the subscriptions, then runs `load`.
fn after_subscribe<F, Fut>(name: &'static str, latch: &Latch, edge: &Edge, load: F) -> StartupTask
where
    F: Fn(Edge) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
{
    let (latch, edge, load) = (latch.clone(), edge.clone(), Arc::new(load));
    StartupTask::new(name, move || {
        let (latch, edge, load) = (latch.clone(), edge.clone(), load.clone());
        async move {
            latch.wait().await;
            load(edge).await
        }
    })
}

/// Adds the edge's startup tasks, background tasks, health check and shutdown step to `service`.
/// Call it in `main()` before any listener serves.
pub fn register(service: Service, edge: &Edge, nats: &Nats) -> Service {
    revocation::observe(edge.revocations());
    edge.tenant_policies().bind_transport(nats.clone());
    let latch = Latch::new();
    let config_slot: Slot<ConfigSubscription> = Arc::new(Mutex::new(None));
    let inval_slot: Slot<Broadcast> = Arc::new(Mutex::new(None));
    let config_token = CancellationToken::new();
    let inval_token = CancellationToken::new();
    let initial_dispatch = CancellationToken::new();
    let initial_inputs = [
        CancellationToken::new(),
        CancellationToken::new(),
        CancellationToken::new(),
        CancellationToken::new(),
    ];

    let settings_load = {
        let loaded = initial_inputs[0].clone();
        after_subscribe(SETTINGS_LOAD, &latch, edge, move |edge| {
            let loaded = loaded.clone();
            async move {
                edge.settings().settings().load().await?;
                push_telemetry(&edge);
                loaded.cancel();
                Ok(())
            }
        })
    };
    let subscriptions = {
        let (edge, nats, latch) = (edge.clone(), nats.clone(), latch.clone());
        let initial_dispatch = initial_dispatch.clone();
        let (config_slot, inval_slot) = (config_slot.clone(), inval_slot.clone());
        let (config_token, inval_token) = (config_token.clone(), inval_token.clone());
        StartupTask::new(NATS_SUBSCRIPTIONS, move || {
            let initial_dispatch = initial_dispatch.clone();
            let (edge, nats, latch) = (edge.clone(), nats.clone(), latch.clone());
            let (config_slot, inval_slot) = (config_slot.clone(), inval_slot.clone());
            let (config_token, inval_token) = (config_token.clone(), inval_token.clone());
            async move {
                nats.wait_connected(NATS_CONNECT_WAIT).await?;
                // A retry keeps the subscriptions it already made.
                if is_empty(&config_slot) {
                    // Core's usable export follows its historical relay drain. Establish
                    // that prerequisite before creating this consumer, then subscribe before
                    // the authoritative ALL load. No request can fill or reopen a snapshot.
                    edge.tenant_policies().core_initialized().await?;
                    let subscription = edge
                        .dispatcher()
                        .subscribe(&nats, CONFIG_CONSUMER, broadcast(&edge), &config_token)
                        .await?;
                    let closed = edge.clone();
                    put(
                        &config_slot,
                        subscription
                            .with_backstop(backstop(&edge))
                            .with_initial_reload()
                            .with_resynchronized(Arc::new(move || initial_dispatch.cancel()))
                            .with_invalidation(Arc::new(move || closed.invalidate_authorization())),
                    );
                }
                if is_empty(&inval_slot) {
                    put(&inval_slot, {
                        let principals = edge.principals().clone();
                        principal::subscribe(&nats, broadcast(&edge), &inval_token)
                            .await?
                            .with_invalidation(Arc::new(move || principals.drop_all()))
                    });
                }
                latch.open();
                Ok::<(), BoxError>(())
            }
        })
    };
    let tenants = {
        let loaded = initial_inputs[1].clone();
        after_subscribe(TENANT_REGISTRY, &latch, edge, move |edge| {
            let loaded = loaded.clone();
            async move {
                edge.tenants().load().await?;
                loaded.cancel();
                Ok(())
            }
        })
    };
    let routes = {
        let loaded = initial_inputs[2].clone();
        after_subscribe(ROUTE_TABLE, &latch, edge, move |edge| {
            let loaded = loaded.clone();
            async move {
                edge.routes().load().await?;
                loaded.cancel();
                Ok(())
            }
        })
    };
    let hosts = {
        let loaded = initial_inputs[3].clone();
        after_subscribe(CUSTOM_HOSTS, &latch, edge, move |edge| {
            let loaded = loaded.clone();
            async move {
                edge.hosts().load().await?;
                loaded.cancel();
                Ok(())
            }
        })
    };
    let jwks = {
        let edge = edge.clone();
        StartupTask::new(JWKS_LOAD, move || {
            let edge = edge.clone();
            async move {
                edge.jwks().refresh().await?;
                Ok::<(), BoxError>(())
            }
        })
    };
    let revocations = {
        let (edge, nats) = (edge.clone(), nats.clone());
        StartupTask::new(REVOCATION_VIEW, move || {
            let (edge, nats) = (edge.clone(), nats.clone());
            async move {
                edge.revocations().replay(&nats).await?;
                Ok::<(), BoxError>(())
            }
        })
    };
    let policies = after_subscribe(ROUTE_POLICIES, &latch, edge, move |_edge| {
        let initial_dispatch = initial_dispatch.clone();
        async move {
            initial_dispatch.cancelled().await;
            Ok(())
        }
    });
    let proxy = after_subscribe(PROXY_SETTINGS, &latch, edge, |edge| async move {
        if edge.proxy_protocol() != ProxyProtocol::Required {
            return Ok(());
        }
        edge.settings().settings().load().await?;
        if edge.settings().parsed().proxy_senders.is_empty() {
            return Err(BoxError::from(
                "KN_EDGE_PROXY_PROTOCOL is required and edge.proxy-protocol.trusted-senders is empty",
            ));
        }
        Ok(())
    });

    let config_events = BackgroundTask::critical(CONFIG_EVENTS, move |cancel| {
        let (slot, token) = (config_slot.clone(), config_token.clone());
        let initial_inputs = initial_inputs.clone();
        async move {
            let _stop = token.drop_guard();
            for loaded in initial_inputs {
                tokio::select! {
                    () = loaded.cancelled() => {},
                    () = cancel.cancelled() => return Ok(()),
                }
            }
            match take(&slot) {
                Some(subscription) => {
                    subscription.run(cancel).await;
                    Ok(())
                }
                None => Err(BoxError::from("the config subscription was not made")),
            }
        }
    });
    let invalidations = {
        let edge = edge.clone();
        BackgroundTask::critical(PRINCIPAL_INVALIDATIONS, move |cancel| {
            let (slot, token, principals) = (inval_slot.clone(), inval_token.clone(), edge.principals().clone());
            async move {
                let _stop = token.drop_guard();
                match take(&slot) {
                    Some(broadcast) => {
                        principal::run(broadcast, principals, cancel).await;
                        Ok(())
                    }
                    None => Err(BoxError::from("the principal invalidation subscription was not made")),
                }
            }
        })
    };
    let jwks_refresh = {
        let edge = edge.clone();
        BackgroundTask::restartable(JWKS_REFRESH_TASK, move |cancel| {
            let edge = edge.clone();
            async move {
                loop {
                    let every = edge.settings().platform().seconds(JWKS_REFRESH);
                    tokio::select! {
                        () = cancel.cancelled() => return Ok(()),
                        () = tokio::time::sleep(every) => {}
                    }
                    // A failure keeps the keys; it is logged and counted.
                    let _ = edge.jwks().refresh().await;
                }
            }
        })
    };
    let follower = {
        let (edge, nats) = (edge.clone(), nats.clone());
        BackgroundTask::critical(REVOCATION_FOLLOWER, move |cancel| {
            let (edge, nats) = (edge.clone(), nats.clone());
            async move { edge.revocations().follow(nats, cancel).await.map_err(BoxError::from) }
        })
    };
    let pat_last_used = {
        let edge = edge.clone();
        BackgroundTask::restartable(PAT_LAST_USED, move |cancel| {
            let edge = edge.clone();
            async move {
                while !cancel.is_cancelled() {
                    // The last window is reported at shutdown too.
                    pat_window(&edge, &cancel).await;
                }
                Ok(())
            }
        })
    };
    let quota_usage = {
        let edge = edge.clone();
        BackgroundTask::restartable(QUOTA_USAGE, move |cancel| {
            let edge = edge.clone();
            async move {
                while !cancel.is_cancelled() {
                    // The last window is reported at shutdown too.
                    usage_window(&edge, &cancel).await;
                }
                Ok(())
            }
        })
    };
    let rate_admission = {
        let edge = edge.clone();
        BackgroundTask::restartable(RATE_ADMISSION, move |cancel| {
            let admission = edge.admission().clone();
            async move {
                admission.supervise(cancel).await;
                Ok(())
            }
        })
    };
    let audit_reports = {
        let edge = edge.clone();
        BackgroundTask::restartable(AUDIT_REPORTS, move |cancel| {
            let edge = edge.clone();
            async move {
                edge.reporter().run(&cancel).await;
                Ok(())
            }
        })
    };
    // After intake stopped and the task ended, so it sees every denial; a step of the first phase,
    // since the report needs no NATS and must not wait behind its drain.
    let audit_flush = {
        let edge = edge.clone();
        ShutdownStep::with_deadline(AUDIT_REPORTS, ShutdownPhase::Messaging, move |deadline| async move {
            edge.reporter().shutdown(deadline).await;
        })
    };
    let health = {
        let nats = nats.clone();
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
    };
    let drain = {
        let nats = nats.clone();
        ShutdownStep::with_deadline("nats", ShutdownPhase::Messaging, move |deadline| {
            let nats = nats.clone();
            async move {
                if let Err(error) = nats
                    .drain(deadline.saturating_duration_since(tokio::time::Instant::now()))
                    .await
                {
                    tracing::warn!(%error, "NATS drain failed");
                }
            }
        })
    };

    service
        .timings(timings(edge))
        .startup_task(settings_load)
        .startup_task(subscriptions)
        .startup_task(tenants)
        .startup_task(routes)
        .startup_task(jwks)
        .startup_task(revocations)
        .startup_task(policies)
        .startup_task(proxy)
        .startup_task(hosts)
        .before_ready_task(config_events)
        .before_ready_task(rate_admission)
        .background_task(invalidations)
        .background_task(jwks_refresh)
        .background_task(follower)
        .background_task(pat_last_used)
        .background_task(quota_usage)
        .background_task(audit_reports)
        .health_check(health)
        .shutdown_step(audit_flush)
        .shutdown_step(drain)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use futures::StreamExt as _;
    use kn_nats::buckets::CORE_BUCKETS;
    use kn_nats::config::{ConfigChange, ConfigChanged};
    use kn_nats::streams::{CORE_STREAMS, KN_CONFIG};
    use kn_nats::testing::NatsServer;
    use kn_nats::{EventContext, NatsOptions, PlatformEvent, event_types};
    use kn_service::{BuildInfo, Exit, Process, Readiness, Routes, SignalSender, Signals};
    use serde_json::json;

    use super::*;
    use crate::settings::PROXY_SENDERS;
    use crate::testing::{self, EdgeBuilder};

    const BUILD: BuildInfo = BuildInfo {
        name: "kn-edge-test",
        version: "0.0.0",
    };

    fn fast() -> Timings {
        Timings {
            drain_delay: Duration::ZERO,
            shutdown_deadline: Duration::from_secs(10),
            health_check_timeout: Duration::from_secs(1),
            backoff_initial: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
        }
    }

    async fn connect(server: &NatsServer) -> Nats {
        let options = NatsOptions {
            reconnect_delay: Duration::from_millis(200),
            ..NatsOptions::default()
        };
        let nats = Nats::connect(&server.config(), "kn-edge-test", options).unwrap();
        nats.wait_connected(Duration::from_secs(10)).await.unwrap();
        nats
    }

    async fn provisioned(streams: bool, buckets: bool) -> (NatsServer, Nats) {
        let server = NatsServer::start();
        let nats = connect(&server).await;
        if streams {
            kn_nats::streams::provision(&nats, &CORE_STREAMS, |d| d.defaults())
                .await
                .unwrap();
        }
        if buckets {
            kn_nats::buckets::provision(&nats, &CORE_BUCKETS).await.unwrap();
        }
        (server, nats)
    }

    /// The edge service on a loopback listener.
    struct Running {
        readiness: Readiness,
        signals: SignalSender,
        process: tokio::task::JoinHandle<Exit>,
        addr: std::net::SocketAddr,
    }

    impl Running {
        async fn start(edge: &Edge, nats: &Nats) -> Self {
            let service = register(Service::new("kn-edge", Routes::new()), edge, nats).timings(fast());
            let process = Process::new(BUILD).timings(fast()).service(service);
            let readiness = process.readiness();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (signals, receiver): (SignalSender, Signals) = Signals::channel();
            let process = tokio::spawn(process.run(vec![listener], receiver));
            Self {
                readiness,
                signals,
                process,
                addr,
            }
        }

        async fn ready_within(&self, within: Duration) -> bool {
            tokio::time::timeout(within, async {
                while !self.readiness.is_ready() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .is_ok()
        }

        /// Not ready now, and still not ready after `held`.
        async fn stays_not_ready(&self, held: Duration) -> bool {
            !self.ready_within(held).await
        }

        async fn readiness_status(&self) -> u16 {
            let client = reqwest::Client::new();
            client
                .get(format!("http://{}/actuator/health/readiness", self.addr))
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }

        async fn stop(self) {
            self.signals.send();
            let exit = tokio::time::timeout(Duration::from_secs(20), self.process)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(exit, Exit::Clean);
        }
    }

    const HELD: Duration = Duration::from_millis(1_500);
    const SETTLE: Duration = Duration::from_secs(20);

    #[tokio::test]
    async fn core_initialization_precedes_subscription_and_initial_snapshot_without_hiding_live_revocation() {
        let (_server, nats) = provisioned(true, true).await;
        let builder = EdgeBuilder::new();
        let (observed, release) = builder.core.pause_next_tenant_policy();
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        tokio::time::timeout(SETTLE, observed.notified()).await.unwrap();
        assert!(!running.readiness.is_ready());
        let mut stream = nats.jetstream().get_stream(KN_CONFIG.name).await.unwrap();
        assert_eq!(
            stream.consumer_names().count().await,
            0,
            "Core's initialization must finish before the config consumer exists"
        );
        assert_eq!(
            builder.core.route_calls(),
            0,
            "the final subscribed inputs have not loaded yet"
        );
        let tenant = kn_db::TenantId::from_uuid(builder.tenant).unwrap();
        let publish = |collection: &str, record_id, version, outbox_seq: u64| {
            let event = PlatformEvent::new(
                event_types::CONFIG_CHANGED,
                Some(builder.tenant),
                &EventContext::default(),
                ConfigChanged {
                    collection: collection.to_owned(),
                    record_id,
                    version,
                    change: ConfigChange::Updated,
                    changed_fields: Vec::new(),
                    parents: Default::default(),
                },
            );
            let subject = kn_nats::config::subject(collection, Some(tenant));
            let bytes = event.to_bytes().unwrap();
            let tenant_header = tenant.to_string();
            assert!(matches!(
                kn_nats::config::check_config_message(&subject, Some(&tenant_header), Some(&tenant_header), &bytes),
                kn_nats::Verdict::Accept(_)
            ));
            let mut headers = async_nats::HeaderMap::new();
            headers.insert(kn_nats::headers::TENANT_ID, tenant_header.as_str());
            headers.insert(kn_nats::headers::ORG_NODE_ID, tenant_header.as_str());
            headers.insert(kn_nats::headers::MSG_ID, event.event_id.to_string().as_str());
            headers.insert(kn_nats::headers::OUTBOX_SEQ, outbox_seq.to_string().as_str());
            let js = nats.jetstream();
            async move {
                js.publish_with_headers(subject, headers, bytes.into())
                    .await
                    .unwrap()
                    .await
                    .unwrap();
            }
        };
        // Models a committed historical input already incorporated by the blocked Core export.
        publish("fields", uuid::Uuid::now_v7(), None, 1).await;
        assert_eq!(stream.info().await.unwrap().state.last_sequence, 1);
        release.notify_one();
        assert!(running.ready_within(SETTLE).await);
        assert_eq!(
            builder.core.tenant_policy_calls(),
            2,
            "preflight plus the subscribed complete snapshot"
        );
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        for _ in 0..2 {
            assert!(matches!(
                edge.decide(&head, crate::pipeline::Phase::Ready).await,
                crate::pipeline::Decision::Forward(_)
            ));
        }
        assert_eq!(
            builder.core.tenant_policy_calls(),
            2,
            "ordinary requests cannot fetch policies"
        );
        // A real post-subscription change still reaches the follower and revokes API access.
        builder.core.set_tenant_policy_document(
            builder.tenant,
            crate::tenant_policies::test_document(
                builder.tenant,
                2,
                std::collections::BTreeMap::from([(
                    builder
                        .core
                        .bound_principal(builder.tenant, builder.user)
                        .await
                        .unwrap()
                        .profile_id
                        .unwrap(),
                    Default::default(),
                )]),
            ),
        );
        publish("authz-generations", builder.tenant, Some(2), 2).await;
        tokio::time::timeout(SETTLE, async {
            while edge
                .tenant_policies()
                .version(builder.tenant)
                .is_none_or(|version| version.0 != 2)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let crate::pipeline::Decision::Reply(reply) = edge.decide(&head, crate::pipeline::Phase::Ready).await else {
            panic!("the live revoked generation must deny the request");
        };
        assert_eq!(reply.status, http::StatusCode::FORBIDDEN);
        let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(body["errors"][0]["code"], "FORBIDDEN");
        assert!(body["errors"][0]["detail"].as_str().unwrap().contains("API_ACCESS"));
        assert_eq!(builder.core.tenant_policy_calls(), 3);
        running.stop().await;
    }

    #[tokio::test]
    async fn tasks_register_before_listeners_serve() {
        let (_server, nats) = provisioned(true, true).await;
        let builder = EdgeBuilder::new();
        let edge = builder.build();
        let service = register(Service::new("kn-edge", Routes::new()), &edge, &nats);
        assert_eq!(service.startup_task_names(), STARTUP_TASKS);
        assert_eq!(service.before_ready_task_names(), BEFORE_READY_TASKS);
        assert_eq!(service.background_task_names(), BACKGROUND_TASKS);
        // Core is down at start: the listener serves, readiness is 503 until every task ran.
        builder.core.fail_calls(true);
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await);
        assert_eq!(running.readiness_status().await, 503);
        builder.core.fail_calls(false);
        assert!(running.ready_within(SETTLE).await);
        assert_eq!(running.readiness_status().await, 200);
        // Readiness stays UP when core goes down after start (spec 01 R3).
        builder.core.fail_calls(true);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(running.readiness_status().await, 200);
        running.stop().await;
    }

    /// Each task alone keeps the edge not ready until it succeeds. The route table, the
    /// revocation view and the policies have their own tests below.
    #[tokio::test]
    async fn each_task_keeps_the_edge_not_ready() {
        // Each case gets its own connection: a stopped process drains the one it was given.
        // 1. The settings.
        let (server, nats) = provisioned(true, true).await;
        let builder = EdgeBuilder::new();
        builder.layers.fail(true);
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await, "settings");
        builder.layers.fail(false);
        assert!(running.ready_within(SETTLE).await, "settings");
        running.stop().await;

        // 3. The tenant registry.
        let nats = connect(&server).await;
        let builder = EdgeBuilder::new();
        builder.core.fail_endpoint("tenants", true);
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await, "tenants");
        builder.core.fail_endpoint("tenants", false);
        assert!(running.ready_within(SETTLE).await, "tenants");
        running.stop().await;

        // 5. The JWKS.
        let nats = connect(&server).await;
        let builder = EdgeBuilder::new();
        builder.keys.fail(true);
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await, "jwks");
        builder.keys.fail(false);
        assert!(running.ready_within(SETTLE).await, "jwks");
        running.stop().await;

        // 8. PROXY required with no sender.
        let nats = connect(&server).await;
        let builder = EdgeBuilder::new().proxy_required();
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await, "proxy");
        builder.layers.set_platform_value(PROXY_SENDERS, json!(["10.0.0.0/8"]));
        // The settings change reaches the registry through the handler.
        edge.dispatcher()
            .deliver(kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert!(running.ready_within(SETTLE).await, "proxy");
        running.stop().await;

        // 2. The NATS consumers: the config stream is missing until provisioned.
        let (_server, nats) = provisioned(false, true).await;
        let builder = EdgeBuilder::new();
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await, "nats");
        // The loads wait for the subscriptions.
        assert_eq!(builder.core.route_calls(), 0);
        kn_nats::streams::provision(&nats, &CORE_STREAMS, |d| d.defaults())
            .await
            .unwrap();
        assert!(running.ready_within(SETTLE).await, "nats");
        running.stop().await;
    }

    #[tokio::test]
    async fn refused_first_table_keeps_not_ready_and_logs_route_ids() {
        let (logs, _guard) = testing::capture_logs_guard();
        let (_server, nats) = provisioned(true, true).await;
        let builder = EdgeBuilder::new();
        let mut bad = testing::route_feed(1);
        bad["routes"].as_array_mut().unwrap().push(json!({
            "id": "x.socket", "owner": "x", "base": "root", "tenant": true, "path": "/socket",
            "target": {"service": "kn-core"}, "auth": "required", "kind": "ws"
        }));
        builder.core.set_routes(bad);
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await);
        let text = logs.text();
        assert!(
            text.lines()
                .any(|l| l.contains("ERROR") && l.contains("route table refused") && l.contains("x.socket")),
            "{text}"
        );
        builder.core.set_routes(testing::route_feed(1));
        assert!(running.ready_within(SETTLE).await);
        running.stop().await;
    }

    #[tokio::test]
    async fn invalid_first_policy_set_keeps_not_ready() {
        let (_server, nats) = provisioned(true, true).await;
        let builder = EdgeBuilder::new();
        builder.core.set_policies(
            1,
            "permit (principal, action == Action::\"route\", resource) when { principal.role == \"x\" };",
        );
        let edge = builder.build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await);
        builder.core.set_policies(1, testing::SEEDED_POLICIES);
        assert!(running.ready_within(SETTLE).await);
        running.stop().await;
    }

    #[tokio::test]
    async fn ready_without_kn_shell_url() {
        let (_server, nats) = provisioned(true, true).await;
        let edge = EdgeBuilder::new().without_shell().build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.ready_within(SETTLE).await);
        running.stop().await;
    }

    #[tokio::test]
    async fn missing_revocations_bucket_keeps_not_ready() {
        let (_server, nats) = provisioned(true, false).await;
        let edge = EdgeBuilder::new().build();
        let running = Running::start(&edge, &nats).await;
        assert!(running.stays_not_ready(HELD).await);
        assert!(!edge.revocations().is_replayed());
        kn_nats::buckets::provision(&nats, &CORE_BUCKETS).await.unwrap();
        assert!(running.ready_within(SETTLE).await);
        assert!(edge.revocations().is_replayed());
        running.stop().await;
    }
}
