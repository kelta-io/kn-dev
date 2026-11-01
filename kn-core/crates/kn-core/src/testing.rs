//! Test support: migrated test databases and the core process on a loopback port.

use std::time::Duration;

use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions};
use kn_service::{Exit, Process, Readiness, SignalSender, Signals, Timings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// Runs core's migrate job (`kn-core migrate` without the process around it) on `tdb`.
pub(crate) async fn migrate(tdb: &TestDatabase) {
    let sets = [crate::schema::migrations()];
    if let Err(e) = kn_db::migrate::run(&tdb.database(), &sets, &crate::migrate::steps(), &DbOptions::default()).await {
        panic!("migrate: {}", e.lines().join("\n"));
    }
}

/// A `sqlx::test` database with the role contract, migrated to head.
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let tdb = TestDatabase::provision(pool, connect).await;
    migrate(&tdb).await;
    tdb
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
    stop: SignalSender,
    task: JoinHandle<Exit>,
}

impl Running {
    pub(crate) async fn start(db: Db) -> Self {
        let timings = Timings {
            drain_delay: Duration::ZERO,
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(200),
            ..Timings::default()
        };
        let process = Process::new(crate::BUILD)
            .timings(timings)
            .service(crate::service_on(db, crate::schema::MIGRATE_COMMAND));
        let readiness = process.readiness();
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(e) => panic!("bind a loopback port: {e}"),
        };
        let (stop, signals) = Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self { readiness, stop, task }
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
