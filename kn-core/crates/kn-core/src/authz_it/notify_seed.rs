//! Kn-dev spec p4/07 C27, C28: kn-notify's own migrate step registers its version into a stack
//! whose tenants exist already, and every process then installs and checks the same package set.

use super::*;

/// The tenants were provisioned with core's index alone. kn-notify's step (`seed-notify-module`,
/// [`crate::module_seed::seed`]) registers `2.0.0` and installs the set into each of them, as core's
/// `load-core-metadata-package` does: its credential type, its permissions and its retention
/// schedule are theirs, and `package_state` is the hash of the set a process loads from the
/// registry, so a provision there is current. Rerun, it changes nothing.
#[sqlx::test(migrations = false)]
async fn kn_notifys_step_installs_its_content_into_existing_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    provision_both(&tdb).await;
    let db = tdb.db();
    let count = |sql: &'static str| {
        let tdb = &tdb;
        async move {
            let n: i64 = sqlx::query_scalar(sql).fetch_one(&mut tdb.admin().await).await.unwrap();
            n
        }
    };
    let held = "SELECT count(*) FROM credential_type WHERE key = 'smtp-login'";
    let granted = "SELECT count(*) FROM permission WHERE name IN ('SEND_EMAIL', 'VIEW_EMAIL_LOG')";
    let scheduled = "SELECT count(*) FROM scheduled_job WHERE job_type = 'kn-notify.email-log.retention'";
    assert_eq!(count(held).await, 0);
    assert_eq!(count(granted).await, 0);

    crate::testing::register_kn_notify(&db).await;
    assert_eq!(count(held).await, 2, "one row per tenant");
    assert_eq!(count(granted).await, 4);
    assert_eq!(count(scheduled).await, 2);
    // Kn-dev spec p8/25 R19: the assignment notice is a flow and its parts, data in every tenant.
    let hooks = "SELECT count(*) FROM flow WHERE name = 'core-record-entry-assigned' AND active";
    let category = "SELECT count(*) FROM notification_category WHERE key = 'record-task-assigned'";
    assert_eq!(count(hooks).await, 2);
    assert_eq!(count(category).await, 2);

    crate::testing::load_kn_notify();
    let loaded = crate::wiring::registry().unwrap().package().hash.clone();
    let stored: String = sqlx::query_scalar("SELECT package_hash FROM package_state WHERE package_key = 'core'")
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(stored, loaded);

    let mut items = Vec::new();
    crate::module_seed::seed(&db, &["kn-notify"], &[crate::testing::kn_notify()], &mut items)
        .await
        .unwrap();
    use core_metadata::provenance::Action;
    assert!(
        items
            .iter()
            .all(|i| !matches!(i.action, Action::Create | Action::Update | Action::Failed)),
        "{items:?}"
    );
}

/// The package hash a process started now checks (`package check`): the set it loads from the
/// registry ([`crate::module_seed::load_distribution`]), built into the registry as serve does.
async fn served_hash(db: &Db) -> String {
    let mut tx = db
        .begin_platform_read(core_modules::seed::DISTRIBUTION_READ)
        .await
        .unwrap();
    let read = core_modules::seed::read_distribution(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    let set = core_modules::seed::distribution_of(core_modules::seed::modules().unwrap(), &read);
    let packages = set.iter().map(|m| m.metadata().clone()).collect();
    crate::wiring::registry_of(packages, core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT)
        .unwrap()
        .package()
        .hash
        .clone()
}

/// Kn-dev spec p4/07 C27: the migrate Jobs of several services run at the same time, each
/// registering a new version of its module, each with a pool of its own of one connection through
/// PgBouncer in transaction mode. Whatever the order, `package_state` and every tenant's install
/// hold the hash a process that starts afterwards checks, and every tenant holds every module's
/// content.
#[sqlx::test(migrations = false)]
async fn seeders_at_the_same_time_leave_the_hash_serve_checks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    provision_both(&tdb).await;
    let mut database = tdb.database_via_pgbouncer();
    database.pool_max = 1;
    let ids = ["kn-one", "kn-two", "kn-three"];
    for version in ["1.0.0", "2.0.0", "3.0.0"] {
        let seeders = ids.map(|id| {
            let db = tdb.db_for(&database);
            async move {
                let module = crate::module_seed::tests::release(id, version);
                crate::module_seed::seed(&db, &[id], &[module], &mut Vec::new()).await
            }
        });
        for (id, result) in ids.iter().zip(futures::future::join_all(seeders).await) {
            assert_eq!(result, Ok(()), "{id} {version}");
        }
        let hash = served_hash(&tdb.db()).await;
        crate::startup::check_package(&tdb.db(), &hash, "kn migrate")
            .await
            .unwrap_or_else(|e| panic!("after every seeder's {version}: {e}"));
        let installed: Vec<String> =
            sqlx::query_scalar("SELECT package_hash FROM package_install WHERE package_key = 'core'")
                .fetch_all(&mut tdb.admin().await)
                .await
                .unwrap();
        assert_eq!(installed, [hash.clone(), hash], "each tenant's install, {version}");
        let held: i64 = sqlx::query_scalar("SELECT count(*) FROM credential_type WHERE display_name = $1")
            .bind(format!("Login {version}"))
            .fetch_one(&mut tdb.admin().await)
            .await
            .unwrap();
        assert_eq!(held, 6, "each module's type in both tenants, {version}");
    }
    // PgBouncer keeps its server connections, and the test database could not be dropped.
    tdb.disconnect_others().await;
}
