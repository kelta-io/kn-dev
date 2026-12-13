//! Config broadcast end to end: a write on one process reaches the handlers of another through
//! the outbox, the relay and `KN_CONFIG` (spec p1/05: R22, C27, Q26). Each "process" is its own
//! NATS connection, dispatcher and broadcast consumer; the database is a `sqlx::test` database
//! with the outbox tables, the NATS server a container.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_events::{
    ConfigChange, ConfigChanged, ConfigDelivery, ConfigDispatcher, ConfigRegistry, HandlerError, emit_config_changed,
    emit_platform_config_changed,
};
use core_outbox::Emitter;
use kn_db::TenantScope;
use kn_nats::streams::CORE_STREAMS;
use kn_nats::testing::NatsServer;
use kn_nats::{BroadcastSettings, EventContext, Nats, NatsOptions, StreamDecl};
use kn_outbox::testing::TestOutbox;
use kn_outbox::{EventScope, Outbox, Relay, RelaySettings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn quick() -> BroadcastSettings {
    BroadcastSettings {
        idle_heartbeat: Duration::from_secs(1),
        subscribe_retry: Duration::from_millis(100),
    }
}

async fn connect(server: &NatsServer, name: &str) -> Nats {
    let nats = Nats::connect(&server.config(), name, NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    nats
}

/// The writing process: its connection, its relay and its emitter.
struct Writer {
    nats: Nats,
    emitter: Emitter,
    cancel: CancellationToken,
}

impl Writer {
    async fn start(server: &NatsServer, db: &kn_db::Db, outbox: Outbox) -> Self {
        let nats = connect(server, "process-a").await;
        kn_nats::streams::provision(&nats, &CORE_STREAMS, StreamDecl::defaults)
            .await
            .unwrap();
        let relay = Relay::new(db, outbox.clone(), Arc::new(nats.clone()), RelaySettings::default());
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move { relay.run(token).await });
        let server_info = nats.clone();
        let emitter = Emitter::new(outbox, move || server_info.server_max_payload());
        Self { nats, emitter, cancel }
    }
}

/// Another process: a dispatcher whose handler for `collection` forwards every delivery.
async fn listener(
    server: &NatsServer,
    collection: &str,
    cancel: &CancellationToken,
) -> mpsc::UnboundedReceiver<ConfigDelivery> {
    let nats = connect(server, "process-b").await;
    let (send, receive) = mpsc::unbounded_channel();
    let dispatcher = ConfigDispatcher::new().on(collection, move |delivery| {
        let send = send.clone();
        async move {
            let _ = send.send(delivery);
            Ok::<_, HandlerError>(())
        }
    });
    let subscription = dispatcher
        .subscribe(&nats, "process-b-config", quick(), cancel)
        .await
        .unwrap();
    let cancel = cancel.clone();
    tokio::spawn(async move {
        subscription.run(cancel).await;
        drop(nats);
    });
    receive
}

fn changed(collection: &str) -> ConfigChanged {
    ConfigChanged {
        collection: collection.into(),
        record_id: Uuid::now_v7(),
        change: ConfigChange::Updated,
        version: Some(2),
        changed_fields: vec!["label".into()],
        parents: BTreeMap::new(),
    }
}

async fn next(receive: &mut mpsc::UnboundedReceiver<ConfigDelivery>) -> ConfigDelivery {
    loop {
        let delivery = tokio::time::timeout(Duration::from_secs(5), receive.recv())
            .await
            .expect("a delivery within 5 s")
            .unwrap();
        if !delivery.is_reloaded() {
            return delivery;
        }
    }
}

/// R22: the writing process applies its own write at once (local echo) and once only (the
/// broadcast copy has the same `eventId`); another process gets it from `KN_CONFIG`.
#[sqlx::test(migrations = false)]
async fn config_change_reaches_second_process(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let scope = t.tenant("acme").await;
    let server = NatsServer::start();
    let writer = Writer::start(&server, &t.db, t.outbox.clone()).await;
    let cancel = CancellationToken::new();
    let mut other = listener(&server, "fields", &cancel).await;

    // The writing process's own registry, fed by its echo and its broadcast consumer.
    let registry = Arc::new(ConfigRegistry::new(0_u32));
    let applied = Arc::new(AtomicUsize::new(0));
    let own = {
        let (registry, applied) = (registry.clone(), applied.clone());
        ConfigDispatcher::new().on("fields", move |delivery| {
            let (registry, applied) = (registry.clone(), applied.clone());
            async move {
                if registry
                    .apply(&delivery, |n, _| async move { Ok::<_, HandlerError>(*n + 1) })
                    .await?
                {
                    applied.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            }
        })
    };
    let subscription = own
        .clone()
        .subscribe(&writer.nats, "process-a-config", quick(), &cancel)
        .await
        .unwrap();
    tokio::spawn(subscription.run(cancel.clone()));

    let mut tx =
        t.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let pending = emit_config_changed(&writer.emitter, &mut tx, &EventContext::default(), changed("fields"))
        .await
        .unwrap();
    let receipts = t.outbox.commit(tx, vec![pending]).await.unwrap();
    own.echo(&receipts[0]).await.unwrap();
    assert_eq!(*registry.get(), 1, "the writer sees its own write at once");

    let delivery = next(&mut other).await;
    assert_eq!(delivery.event_id(), Some(receipts[0].id()));
    assert_eq!(delivery.tenant(), Some(scope.id()));
    assert!(!delivery.is_local_echo() && !delivery.is_platform());
    assert_eq!(delivery.changed().unwrap().changed_fields, ["label"]);

    // The writer's broadcast copy has arrived by now (same stream, same moment); it changes nothing.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(*registry.get(), 1);
    assert_eq!(applied.load(Ordering::SeqCst), 1);
    cancel.cancel();
    writer.cancel.cancel();
}

/// C27: a platform-resource change from a `PlatformTx` is one platform event on
/// `kn.config.<resource>.changed`: no tenant, received by `kn.config.<resource>.>`.
#[sqlx::test(migrations = false)]
async fn platform_config_change_reaches_second_process(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let scope = t.tenant("acme").await;
    let server = NatsServer::start();
    let writer = Writer::start(&server, &t.db, t.outbox.clone()).await;
    let cancel = CancellationToken::new();
    let mut other = listener(&server, "platform-settings", &cancel).await;

    let mut tx = t.db.begin_platform("test: platform settings write").await.unwrap();
    let platform = emit_platform_config_changed(
        &writer.emitter,
        &mut tx,
        EventScope::Platform,
        &EventContext::default(),
        changed("platform-settings"),
    )
    .await
    .unwrap();
    // The same transaction may also emit a tenant's event (C25: migrate writing tenant rows).
    let tenant = emit_platform_config_changed(
        &writer.emitter,
        &mut tx,
        EventScope::Tenant(scope.id()),
        &EventContext::default(),
        changed("platform-settings"),
    )
    .await
    .unwrap();
    let receipts = t.outbox.commit_platform(tx, vec![platform, tenant]).await.unwrap();
    assert_eq!(receipts[0].subject().as_str(), "kn.config.platform-settings.changed");
    assert_eq!(receipts[0].tenant(), None);

    let mut seen = HashMap::new();
    for _ in 0..2 {
        let delivery = next(&mut other).await;
        seen.insert(
            delivery.event_id().unwrap(),
            (delivery.is_platform(), delivery.tenant()),
        );
    }
    assert_eq!(seen[&receipts[0].id()], (true, None));
    assert_eq!(seen[&receipts[1].id()], (false, Some(scope.id())));
    cancel.cancel();
    writer.cancel.cancel();
}

/// Q26: commit to a second process's handler, p99 at 1000 config writes per second for 60
/// seconds, stays within spec p1/04's 1 s budget.
#[sqlx::test(migrations = false)]
async fn config_propagation_p99_under_one_second(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let scope = t.tenant("acme").await;
    let server = NatsServer::start();
    // As in kn-outbox's lag test: `serve` runs on the multi-thread runtime, `sqlx::test` gives a
    // current-thread one, so the measurement gets its own runtime, pool and connections.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let tdb = t.tdb.clone();
    let (p99, rate, count) = runtime
        .spawn(async move { measure(tdb, scope, server).await })
        .await
        .unwrap();
    runtime.shutdown_background();
    eprintln!("config propagation p99 {p99:?} at {rate:.0} writes/s ({count} events)");
    assert!(rate > 800.0, "the writers reached only {rate:.0} writes/s");
    assert!(p99 < Duration::from_secs(1), "commit to handler p99 {p99:?}");
}

const SECONDS: u64 = 60;
const WRITERS: u64 = 10;
const PER_WRITER_PER_SECOND: u64 = 100;

async fn measure(tdb: kn_db::testing::TestDatabase, scope: TenantScope, server: NatsServer) -> (Duration, f64, usize) {
    let db = tdb.db();
    let outbox = Outbox::connect(&db).await.unwrap();
    let writer = Writer::start(&server, &db, outbox.clone()).await;
    let cancel = CancellationToken::new();
    let mut other = listener(&server, "fields", &cancel).await;

    let received: Arc<Mutex<HashMap<Uuid, Instant>>> = Arc::default();
    let reader = {
        let received = received.clone();
        tokio::spawn(async move {
            while let Some(delivery) = other.recv().await {
                if let Some(id) = delivery.event_id() {
                    received.lock().unwrap().insert(id, Instant::now());
                }
            }
        })
    };

    let committed: Arc<Mutex<HashMap<Uuid, Instant>>> = Arc::default();
    let total = SECONDS * WRITERS * PER_WRITER_PER_SECOND;
    let mut writers = tokio::task::JoinSet::new();
    for _ in 0..WRITERS {
        let (db, outbox, emitter, scope, committed) = (
            db.clone(),
            outbox.clone(),
            writer.emitter.clone(),
            scope.clone(),
            committed.clone(),
        );
        writers.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(1000 / PER_WRITER_PER_SECOND));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
            for _ in 0..SECONDS * PER_WRITER_PER_SECOND {
                tick.tick().await;
                let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
                let pending = emit_config_changed(&emitter, &mut tx, &EventContext::default(), changed("fields"))
                    .await
                    .unwrap();
                let receipts = outbox.commit(tx, vec![pending]).await.unwrap();
                committed.lock().unwrap().insert(receipts[0].id(), Instant::now());
            }
        });
    }
    let started = Instant::now();
    while let Some(done) = writers.join_next().await {
        done.unwrap();
    }
    let rate = total as f64 / started.elapsed().as_secs_f64();
    let deadline = Instant::now() + Duration::from_secs(15);
    while received.lock().unwrap().len() < committed.lock().unwrap().len() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cancel.cancel();
    writer.cancel.cancel();
    reader.abort();

    let committed = committed.lock().unwrap();
    let received = received.lock().unwrap();
    assert_eq!(
        received.len(),
        committed.len(),
        "every committed change reached the handler"
    );
    let mut lags: Vec<Duration> = committed
        .iter()
        .map(|(id, at)| received[id].saturating_duration_since(*at))
        .collect();
    lags.sort();
    (lags[lags.len() * 99 / 100], rate, lags.len())
}
