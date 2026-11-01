//! Test support: migrated test databases and the core process on a loopback port.

use std::net::SocketAddr;
use std::time::Duration;

use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions};
use kn_nats::streams::CORE_STREAMS;
use kn_nats::testing::NatsServer;
use kn_nats::{Nats, NatsOptions, StreamDecl};
use kn_service::{Exit, Process, Readiness, SignalSender, Signals, Timings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// Runs core's migrate job (`kn-core migrate` without the process around it, and without the
/// NATS step) on `tdb`.
pub(crate) async fn migrate(tdb: &TestDatabase) {
    let sets = [crate::schema::migrations()];
    let steps = crate::migrate::database_steps();
    if let Err(e) = kn_db::migrate::run(&tdb.database(), &sets, &steps, &DbOptions::default()).await {
        panic!("migrate: {}", e.lines().join("\n"));
    }
}

/// A `sqlx::test` database with the role contract, migrated to head.
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let tdb = TestDatabase::provision(pool, connect).await;
    migrate(&tdb).await;
    tdb
}

/// A NATS server with the core streams provisioned (as `migrate` leaves it), and a connection.
pub(crate) async fn nats() -> (NatsServer, Nats) {
    let (server, nats) = bare_nats().await;
    if let Err(e) = kn_nats::streams::provision(&nats, &CORE_STREAMS, StreamDecl::defaults).await {
        panic!("provision the core streams: {e}");
    }
    (server, nats)
}

/// A NATS server without streams, and a connection named after the binary.
pub(crate) async fn bare_nats() -> (NatsServer, Nats) {
    let server = NatsServer::start();
    let nats = match Nats::connect(&server.config(), crate::BUILD.name, NatsOptions::default()) {
        Ok(nats) => nats,
        Err(e) => panic!("connect to NATS: {e}"),
    };
    if let Err(e) = nats.wait_connected(Duration::from_secs(10)).await {
        panic!("connect to NATS: {e}");
    }
    (server, nats)
}

/// The embedded core package's hash.
pub(crate) fn core_hash() -> String {
    match core_model::package::core() {
        Ok(package) => package.hash,
        Err(problems) => panic!("the core package: {problems:?}"),
    }
}

/// The SQLSTATE of a database error, or "" for any other error.
pub(crate) fn sqlstate(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .map(|c| c.into_owned())
        .unwrap_or_default()
}

/// The core process (as `serve` wires it) on `db` and a loopback port, retrying startup quickly.
pub(crate) struct Running {
    pub(crate) readiness: Readiness,
    /// The loopback address it listens on.
    pub(crate) addr: SocketAddr,
    stop: SignalSender,
    task: JoinHandle<Exit>,
}

/// The internal token of test processes.
pub(crate) const INTERNAL_TOKEN: &str = "test-internal-token-0123456789abcdef";

impl Running {
    /// The core process on `db`, with settings loaded from it.
    pub(crate) async fn start(db: Db, nats: Nats) -> Self {
        let tenants = core_tenancy::TenantRegistry::new(db.clone());
        let settings = crate::settings::over(&db, &tenants);
        Self::start_on(db, nats, settings, tenants).await
    }

    /// The core process on `db` with `settings`.
    pub(crate) async fn start_with(db: Db, nats: Nats, settings: kn_settings::Settings) -> Self {
        let tenants = core_tenancy::TenantRegistry::new(db.clone());
        Self::start_on(db, nats, settings, tenants).await
    }

    /// The core process on `db` with `settings` and `tenants`.
    pub(crate) async fn start_on(
        db: Db,
        nats: Nats,
        settings: kn_settings::Settings,
        tenants: core_tenancy::TenantRegistry,
    ) -> Self {
        let timings = Timings {
            drain_delay: Duration::ZERO,
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(200),
            ..Timings::default()
        };
        let hash = core_hash();
        let process = Process::new(crate::BUILD).timings(timings).service(crate::service_on(
            db,
            nats,
            settings,
            tenants,
            kn_config::Secret::new(INTERNAL_TOKEN.to_owned()),
            crate::schema::MIGRATE_COMMAND,
            &hash,
        ));
        let readiness = process.readiness();
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(e) => panic!("bind a loopback port: {e}"),
        };
        let addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(e) => panic!("the loopback address: {e}"),
        };
        let (stop, signals) = Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self {
            readiness,
            addr,
            stop,
            task,
        }
    }

    /// Waits up to 10 s for readiness.
    pub(crate) async fn wait_ready(&self) {
        let ready = tokio::time::timeout(Duration::from_secs(10), async {
            while !self.readiness.is_ready() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(ready.is_ok(), "not ready after 10 s");
    }

    /// Shuts down and returns how the process ended.
    pub(crate) async fn stop(self) -> Exit {
        self.stop.send();
        match self.task.await {
            Ok(exit) => exit,
            Err(e) => panic!("the process task failed: {e}"),
        }
    }
}
