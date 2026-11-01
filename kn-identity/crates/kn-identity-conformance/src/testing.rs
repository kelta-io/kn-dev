//! Test support: a database migrated as `migrate` leaves it.

use kn_db::DbOptions;
use kn_db::testing::TestDatabase;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

/// A `sqlx::test` database with the role contract, core's schema and package, and kn-identity's
/// schema, all at head (no NATS steps).
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let tdb = TestDatabase::provision(pool, connect).await;
    let steps = kn_core::migrate::database_steps(kn_core::tenancy::CoreSegments::new(None));
    if let Err(e) = kn_db::migrate::run(
        &tdb.database(),
        &crate::cli::migrations(),
        &steps,
        &DbOptions::default(),
    )
    .await
    {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    tdb
}
