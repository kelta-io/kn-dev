//! The core's startup tasks.

use crate::streams::STREAMS;
use kn_db::Db;
use kn_db::migrate::check_schema;
use kn_nats::Nats;
use kn_outbox::Outbox;
use kn_service::{BoxError, StartupTask};

use crate::schema;

/// Name of the schema check.
pub(crate) const SCHEMA_CHECK: &str = "schema check";

/// Name of the outbox partition load.
pub(crate) const OUTBOX_PARTITIONS: &str = "outbox partitions";

/// Name of the audit queue's partition load.
pub(crate) const AUDIT_OUTBOX_PARTITIONS: &str = "audit outbox partitions";

/// Name of the `KN_AUDIT` check.
pub(crate) const AUDIT_STREAM_CHECK: &str = "audit stream check";
/// The startup task that checks `KN_MODULE_DELIVERIES` (kn-dev spec p4/05 C9).
pub(crate) const DELIVERY_STREAM_CHECK: &str = "module delivery stream check";

/// Name of the package check.
pub(crate) const PACKAGE_CHECK: &str = "package check";

/// Name of the stream check.
pub(crate) const STREAM_CHECK: &str = "stream check";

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

/// `serve` stays not ready until `migrate` has installed the embedded core package everywhere:
/// the `package_state` row of `core` must hold `package_hash` (spec p1/03 C2). It reads that one
/// row, never a definition row; while it is missing or different the task fails with "metadata
/// behind: run `<migrate_command>`" and is retried.
pub(crate) fn package_check(db: Db, package_hash: String, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(PACKAGE_CHECK, move || {
        let (db, package_hash) = (db.clone(), package_hash.clone());
        async move { check_package(&db, &package_hash, migrate_command).await }
    })
}

pub(crate) async fn check_package(db: &Db, package_hash: &str, migrate_command: &'static str) -> Result<(), BoxError> {
    let mut tx = db.begin_platform("package check").await?;
    let installed: Option<String> = sqlx::query_scalar("SELECT package_hash FROM package_state WHERE package_key = $1")
        .bind(core_model::package::CORE)
        .fetch_optional(tx.conn())
        .await?;
    tx.rollback().await?;
    match installed {
        Some(hash) if hash == package_hash => Ok(()),
        Some(_) => Err(format!("metadata behind: run `{migrate_command}` (the installed core package differs)").into()),
        None => Err(format!("metadata behind: run `{migrate_command}` (the core package is not installed)").into()),
    }
}

/// Reads the partition count from `outbox_partition` (spec p1/05 Q3): rows that are not
/// exactly `0` to `P - 1` keep the process not ready. Before the outbox migration it fails like
/// the schema check, and is retried.
pub(crate) fn outbox_partitions(db: Db, outbox: Outbox) -> StartupTask {
    StartupTask::new(OUTBOX_PARTITIONS, move || {
        let (db, outbox) = (db.clone(), outbox.clone());
        async move {
            let partitions = outbox.load(&db).await?;
            tracing::info!(partitions, "outbox partitions loaded");
            Ok(())
        }
    })
}

/// `serve` stays not ready until the audit queue's partitions are loaded (spec p2/11).
pub(crate) fn audit_outbox_partitions(db: Db, outbox: Outbox) -> StartupTask {
    StartupTask::new(AUDIT_OUTBOX_PARTITIONS, move || {
        let (db, outbox) = (db.clone(), outbox.clone());
        async move {
            let partitions = outbox.load(&db).await?;
            tracing::info!(partitions, "audit outbox partitions loaded");
            Ok(())
        }
    })
}

/// `serve` stays not ready until `KN_AUDIT` exists with its no-expiry shape (spec p2/11); it
/// creates nothing.
pub(crate) fn audit_stream_check(nats: Nats, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(AUDIT_STREAM_CHECK, move || {
        let nats = nats.clone();
        async move {
            kn_nats::streams::audit::check(&nats, migrate_command).await?;
            Ok(())
        }
    })
}

/// `serve` stays not ready until `KN_MODULE_DELIVERIES` exists as a work queue with its subjects
/// (kn-dev spec p4/05 C9); it creates nothing.
pub(crate) fn delivery_stream_check(nats: Nats, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(DELIVERY_STREAM_CHECK, move || {
        let nats = nats.clone();
        async move {
            kn_nats::streams::deliveries::check(&nats, migrate_command).await?;
            Ok(())
        }
    })
}

/// `serve` stays not ready until every core stream exists with its declared subjects (spec
/// p1/05 C15); it creates nothing. While NATS is unreachable this keeps failing and is retried.
pub(crate) fn stream_check(nats: Nats, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(STREAM_CHECK, move || {
        let nats = nats.clone();
        async move {
            kn_nats::streams::check(&nats, &STREAMS, migrate_command).await?;
            Ok(())
        }
    })
}

/// Spec p2/32 §9.6: reports the database settings search needs (C20, C22) as warnings. It never
/// fails: readiness does not wait on an operator setting.
pub(crate) fn search_database_settings(db: Db) -> StartupTask {
    StartupTask::new(core_search::database::CHECK, move || {
        let db = db.clone();
        async move {
            match core_search::database::problems(&db).await {
                Ok(problems) => {
                    for problem in problems {
                        tracing::warn!("{problem}");
                    }
                }
                Err(error) => tracing::warn!(%error, "search database settings could not be read"),
            }
            Ok(())
        }
    })
}

/// The document renderer's check before ready (kn-dev spec p6/12 C17, C18): the component's
/// shape against the pool's maxima, and no import. A refusal keeps the process not ready.
/// Without `check` (a test service, `Wiring::check_renderer`) the task ends at once.
pub(crate) fn document_renderer(check: bool) -> StartupTask {
    StartupTask::new(RENDERER_CHECK, move || async move {
        if !check {
            return Ok(());
        }
        let shape = tokio::task::spawn_blocking(core_documents::engine::startup_check)
            .await
            .map_err(BoxError::from)??;
        tracing::info!(
            code_bytes = shape.checked.code_bytes,
            version = core_documents::engine::RENDERER_VERSION,
            "the document renderer passed its check"
        );
        Ok(())
    })
}

/// [`document_renderer`]'s name.
pub(crate) const RENDERER_CHECK: &str = "document renderer check";
/// The background task that compiles the document renderer once ready.
pub(crate) const RENDERER_WARM_UP: &str = "document renderer warm-up";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use kn_db::testing::TestDatabase;
    use kn_nats::StreamDecl;
    use kn_service::Exit;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::schema::MIGRATE_COMMAND;
    use crate::testing::{Running, bare_nats, migrate, migrated, nats};

    // Read checked-in filenames independently of the production migrator, retaining the
    // exact full diagnostic assertion when parallel slices add migrations.
    fn checked_in_versions() -> String {
        let mut versions: Vec<u64> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name();
                let name = name.to_str().unwrap();
                if !name.ends_with(".sql") || name.ends_with(".down.sql") {
                    return None;
                }
                Some(name.split_once('_').unwrap().0.parse().unwrap())
            })
            .collect();
        versions.sort_unstable();
        versions
            .into_iter()
            .map(|version| format!("{version:04}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    #[sqlx::test(migrations = false)]
    async fn schema_behind_keeps_process_not_ready(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let error = check(&tdb.db(), MIGRATE_COMMAND).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "schema behind: run `kn-core migrate` (missing {})",
                checked_in_versions()
            )
        );
        let error = check(&tdb.db(), "kn migrate").await.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("schema behind: run `kn migrate` (missing {})", checked_in_versions())
        );

        let (_server, nats) = nats().await;
        let running = Running::start(tdb.db(), nats).await;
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
        let (_server, nats) = nats().await;
        let running = Running::start(tdb.db(), nats).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }

    /// Spec p1/03 C2: `serve` stays not ready while `package_state` is missing or holds another
    /// hash; the check names the migrate command and reads no definition row.
    #[sqlx::test(migrations = false)]
    async fn not_ready_until_package_state_matches(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let sets = [crate::schema::migrations()];
        kn_db::migrate::run(&tdb.database(), &sets, &[], &kn_db::DbOptions::default())
            .await
            .unwrap();
        let hash = crate::testing::core_hash();
        let error = check_package(&tdb.db(), &hash, "kn migrate").await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "metadata behind: run `kn migrate` (the core package is not installed)"
        );
        let (_server, nats) = nats().await;
        let running = Running::start(tdb.db(), nats).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!running.readiness.is_ready(), "ready without the core package");

        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO package_state (id, package_key, version, package_hash, installed_at, updated_at) \
             VALUES ($1, 'core', '0.0.0', 'another', now(), now())",
        )
        .bind(uuid::Uuid::now_v7())
        .execute(&mut admin)
        .await
        .unwrap();
        let error = check_package(&tdb.db(), &hash, MIGRATE_COMMAND).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "metadata behind: run `kn-core migrate` (the installed core package differs)"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!running.readiness.is_ready(), "ready on another package");

        // An older or newer release's migrate writes its own hash; this one's makes it ready.
        migrate(&tdb).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }

    /// Spec p1/05 C15: `serve` creates no stream; it stays not ready until migrate has
    /// provisioned them, and the check names the migrate command.
    #[sqlx::test(migrations = false)]
    async fn serve_not_ready_until_streams_exist(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let (_server, nats) = bare_nats().await;
        let error = kn_nats::streams::check(&nats, &STREAMS, "kn migrate")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("run `kn migrate`"), "{error}");

        let running = Running::start(tdb.db(), nats.clone()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!running.readiness.is_ready(), "ready without streams");
        for decl in &STREAMS {
            assert!(
                nats.jetstream().get_stream(decl.name).await.is_err(),
                "serve created {}",
                decl.name
            );
        }

        assert!(
            nats.jetstream().get_key_value("KN_REVOCATIONS").await.is_err(),
            "serve created KN_REVOCATIONS"
        );

        // As `migrate` does: the streams, then the revocation bucket (the realtime sweep's view).
        kn_nats::streams::provision(&nats, &STREAMS, StreamDecl::defaults)
            .await
            .unwrap();
        kn_nats::buckets::provision(&nats, &kn_nats::buckets::CORE_BUCKETS)
            .await
            .unwrap();
        kn_nats::streams::audit::provision(&nats, 64 << 20, Duration::from_secs(120))
            .await
            .unwrap();
        // Kn-dev spec p4/05 C9: serve never creates the module delivery stream; migrate does.
        assert!(
            nats.jetstream().get_stream("KN_MODULE_DELIVERIES").await.is_err(),
            "serve created KN_MODULE_DELIVERIES"
        );
        kn_nats::streams::deliveries::provision(&nats, kn_nats::streams::KN_MODULE_DELIVERIES.defaults())
            .await
            .unwrap();
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
    }

    /// Spec p1/05 Q3: partition rows that are not exactly `0..P` keep the process not ready.
    #[sqlx::test(migrations = false)]
    async fn partition_gap_keeps_process_not_ready(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query("DELETE FROM outbox_partition WHERE partition = 7")
            .execute(&mut admin)
            .await
            .unwrap();
        let error = Outbox::new().load(&tdb.db()).await.unwrap_err();
        assert!(error.to_string().contains('7'), "{error}");

        let (_server, nats) = nats().await;
        let running = Running::start(tdb.db(), nats).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!running.readiness.is_ready(), "ready with a partition gap");
        assert_eq!(running.stop().await, Exit::Clean);
    }
}
