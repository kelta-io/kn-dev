//! The core's startup tasks.

use kn_db::Db;
use kn_db::migrate::check_schema;
use kn_service::{BoxError, StartupTask};

use crate::schema;

/// Name of the schema check.
pub(crate) const SCHEMA_CHECK: &str = "schema check";

/// `serve` stays not ready until every embedded migration is applied with a matching checksum
/// (C16), logging "schema behind: run `<migrate_command>`". It reads the history only: `serve`
/// never migrates (C22). A newer schema passes (R19).
pub(crate) fn schema_check(db: Db, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(SCHEMA_CHECK, move || {
        let db = db.clone();
        async move { check(&db, migrate_command).await }
    })
}

async fn check(db: &Db, migrate_command: &'static str) -> Result<(), BoxError> {
    check_schema(db, &schema::migrations(), migrate_command).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use kn_db::testing::TestDatabase;
    use kn_service::Exit;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::schema::MIGRATE_COMMAND;
    use crate::testing::{Running, migrate, migrated};

    #[sqlx::test(migrations = false)]
    async fn schema_behind_keeps_process_not_ready(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let error = check(&tdb.db(), MIGRATE_COMMAND).await.unwrap_err();
        assert_eq!(error.to_string(), "schema behind: run `kn-core migrate` (missing 0001)");
        let error = check(&tdb.db(), "kn migrate").await.unwrap_err();
        assert_eq!(error.to_string(), "schema behind: run `kn migrate` (missing 0001)");

        let running = Running::start(tdb.db()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!running.readiness.is_ready(), "ready on an unmigrated database");

        // The check keeps retrying: once migrate has run, the process becomes ready.
        migrate(&tdb).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }

    #[sqlx::test(migrations = false)]
    async fn newer_schema_is_ready(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO _kn_migrations_core (version, description, success, checksum, execution_time) \
             VALUES (9999, 'from a newer release', true, '\\x00'::bytea, 0)",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        check(&tdb.db(), MIGRATE_COMMAND).await.unwrap();
        let running = Running::start(tdb.db()).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }
}
