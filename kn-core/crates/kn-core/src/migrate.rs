//! `kn-core migrate`: the one schema writer (spec p1/02, migrate contract). It reads only the
//! `DATABASE_*` values, checks the role contract, applies `migrations/` as `kn_platform` and
//! runs the post-migrate steps; it never binds a listener. Compose runs it as a one-shot service
//! that `serve` waits for; Kubernetes runs it as the PreSync Job.

use std::process::ExitCode;

use kn_db::migrate::Step;

use crate::{BUILD, schema};

/// The post-migrate steps, in order, each in its own `PlatformTx`. Slice p1/02 has none; later
/// slices append theirs here (slice p1/03 installs the core package into every tenant).
pub fn steps() -> Vec<Step> {
    Vec::new()
}

/// The `migrate` subcommand: exit `0` when everything succeeded, `1` otherwise, `78` on a
/// config problem.
pub fn main() -> ExitCode {
    kn_db::migrate::main(BUILD.name, BUILD.version, vec![schema::migrations()], steps())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_config::{Bootstrap, DatabaseBootstrap};
    use kn_db::DbOptions;
    use kn_db::migrate::{Failures, MigrateError, Report, check_schema, run};
    use kn_db::testing::TestDatabase;
    use sqlx::migrate::MigrateError as SqlxMigrateError;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::schema::MIGRATE_COMMAND;
    use crate::testing::migrated;

    async fn migrate(database: &kn_config::Database, steps: &[Step]) -> Result<Report, MigrateError> {
        run(database, &[schema::migrations()], steps, &DbOptions::default()).await
    }

    fn embedded_versions() -> Vec<i64> {
        schema::migrations().versions().map(|(v, _)| v).collect()
    }

    #[sqlx::test(migrations = false)]
    async fn empty_database_migrates_to_head(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let report = migrate(&tdb.database(), &steps()).await.unwrap();
        let applied: Vec<i64> = report.applied.iter().map(|(_, v, _)| *v).collect();
        assert_eq!(applied, embedded_versions());
        assert!(report.applied.iter().all(|(repo, _, _)| *repo == "core"));
        check_schema(&tdb.db(), &schema::migrations(), MIGRATE_COMMAND)
            .await
            .unwrap();

        let again = migrate(&tdb.database(), &steps()).await.unwrap();
        assert!(
            again.applied.is_empty(),
            "a second run applies nothing (R16): {again:?}"
        );
    }

    /// C18: a superuser or BYPASSRLS app role would void RLS, so migrate refuses it before it
    /// touches the schema.
    #[sqlx::test(migrations = false)]
    async fn refuses_superuser_and_bypassrls_app_role(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let error = migrate(&tdb.superuser_database(), &[]).await.unwrap_err();
        assert!(matches!(error, MigrateError::RoleContract(_)), "{error:?}");
        assert!(error.lines().iter().any(|l| l.contains("is a superuser")), "{error}");

        let mut admin = tdb.admin().await;
        sqlx::raw_sql(
            "DROP ROLE IF EXISTS kn_core_test_bypassrls; \
             CREATE ROLE kn_core_test_bypassrls LOGIN NOINHERIT BYPASSRLS PASSWORD 'kn-core-test'; \
             GRANT kn_platform TO kn_core_test_bypassrls",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let bypass = tdb.database_as("kn_core_test_bypassrls", "kn-core-test");
        let error = migrate(&bypass, &[]).await.unwrap_err();
        assert_eq!(
            error.lines(),
            ["role contract: the app role kn_core_test_bypassrls has BYPASSRLS; it must be NOBYPASSRLS"]
        );
        sqlx::raw_sql("DROP ROLE kn_core_test_bypassrls")
            .execute(&mut admin)
            .await
            .unwrap();

        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND c.relkind = 'r'",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(tables, 0, "nothing is migrated");
    }

    /// R15: a step that checks many items reports every failure, then fails; migrate exits 1.
    #[sqlx::test(migrations = false)]
    async fn step_collects_all_failures_then_fails(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let check = Step::new("check every tenant", |_db| {
            Box::pin(async move {
                let mut failures = Failures::new();
                for tenant in ["acme", "globex", "initech"] {
                    if tenant != "globex" {
                        failures.push(format!("{tenant}: package missing"));
                    }
                }
                failures.into_result()
            })
        });
        let error = migrate(&tdb.database(), &[check]).await.unwrap_err();
        assert_eq!(
            error.lines(),
            [
                "step check every tenant: acme: package missing",
                "step check every tenant: initech: package missing",
            ]
        );
    }

    /// R17: a migration file changed after it was applied fails the job.
    #[sqlx::test(migrations = false)]
    async fn tampered_checksum_fails(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query("UPDATE _kn_migrations_core SET checksum = '\\x00'::bytea WHERE version = 1")
            .execute(&mut admin)
            .await
            .unwrap();
        let error = migrate(&tdb.database(), &steps()).await.unwrap_err();
        assert!(
            matches!(
                &error,
                MigrateError::Migrate {
                    repo: "core",
                    source: SqlxMigrateError::VersionMismatch(1)
                }
            ),
            "{error:?}"
        );
        let behind = check_schema(&tdb.db(), &schema::migrations(), MIGRATE_COMMAND)
            .await
            .unwrap_err();
        assert_eq!(
            behind.to_string(),
            "schema behind: run `kn-core migrate` (checksum differs for 0001)"
        );
    }

    /// R19: an older release's migrate against a schema a newer release migrated changes
    /// nothing and succeeds; its serve is ready.
    #[sqlx::test(migrations = false)]
    async fn unknown_applied_version_is_accepted(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO _kn_migrations_core (version, description, success, checksum, execution_time) \
             VALUES (9999, 'from a newer release', true, '\\x00'::bytea, 0)",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let report = migrate(&tdb.database(), &steps()).await.unwrap();
        assert!(report.applied.is_empty(), "{report:?}");
        check_schema(&tdb.db(), &schema::migrations(), MIGRATE_COMMAND)
            .await
            .unwrap();
    }

    /// C20: a partially applied migration leaves the history dirty; every later run refuses.
    #[sqlx::test(migrations = false)]
    async fn dirty_history_refuses(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query("UPDATE _kn_migrations_core SET success = false WHERE version = 1")
            .execute(&mut admin)
            .await
            .unwrap();
        for _ in 0..2 {
            let error = migrate(&tdb.database(), &steps()).await.unwrap_err();
            assert!(
                matches!(
                    &error,
                    MigrateError::Migrate {
                        source: SqlxMigrateError::Dirty(1),
                        ..
                    }
                ),
                "{error:?}"
            );
        }
    }

    /// C15: migrate needs only the `DATABASE_*` values; serve's config would refuse them.
    #[sqlx::test(migrations = false)]
    async fn needs_only_database_values(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let url = tdb.database().connect_url().expose().to_string();
        let vars = [("DATABASE_URL", url.as_str())];
        assert!(
            Bootstrap::from_vars(vars).is_err(),
            "serve needs more than DATABASE_URL"
        );
        let config = DatabaseBootstrap::from_vars(vars).unwrap();
        migrate(&config.database, &steps()).await.unwrap();
    }
}
