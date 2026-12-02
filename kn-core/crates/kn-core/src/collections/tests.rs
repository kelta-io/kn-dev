//! Kn-dev spec p8/09 R1a: a tenant's user collection named like a system collection of the
//! package stops `migrate` before the package load, and keeps `serve` not ready.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use kn_db::DbOptions;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::it::Fixture;
use super::{SYSTEM_NAMES_STEP, system_names, system_names_ready, system_names_step};

/// Gives the fixture's tenant a user collection named `name`, as it stands before a release that
/// adds the system collection `name`: the installed system row is moved out of the way, and the
/// create check (which refuses a system name) is passed by renaming a user collection by hand.
async fn colliding(f: &Fixture, name: &str) {
    f.collection("gadgets").await;
    rename(f, name, &format!("{name}-not-yet-installed"), true).await;
    rename(f, "gadgets", name, false).await;
}

/// Renames the tenant's user (or system) collection `from` to `to` as the database admin.
async fn rename(f: &Fixture, from: &str, to: &str, system: bool) {
    let mut admin = f.tdb.admin().await;
    let done = sqlx::query(
        "UPDATE collection SET name = $3 WHERE tenant_id = $1 AND name = $2 \
         AND (system_collection IS TRUE) = $4",
    )
    .bind(f.scope.id().as_uuid())
    .bind(from)
    .bind(to)
    .bind(system)
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(done.rows_affected(), 1, "rename {from}");
}

/// R1a: the step names the tenant's slug and the collection, and fails `migrate`.
#[sqlx::test(migrations = false)]
async fn migrate_fails_on_a_system_name_collision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let lines = Arc::new(Mutex::new(Vec::new()));
    let out = lines.clone();
    let step = || {
        let out = out.clone();
        system_names_step(Arc::new(move |line: &str| out.lock().unwrap().push(line.to_owned())))
    };
    let run = |step| {
        let database = f.tdb.database();
        async move {
            kn_db::migrate::run(
                &database,
                &[crate::schema::migrations()],
                &[step],
                &DbOptions::default(),
            )
            .await
        }
    };
    run(step()).await.unwrap();
    assert!(lines.lock().unwrap().is_empty());

    colliding(&f, "metrics").await;
    let error = run(step()).await.unwrap_err().to_string();
    assert!(error.contains(SYSTEM_NAMES_STEP), "{error}");
    assert!(error.contains("tenant acme") && error.contains("metrics"), "{error}");
    let lines = lines.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(line["step"], SYSTEM_NAMES_STEP);
    assert_eq!(line["tenant"], "acme");
    assert_eq!(line["collection"], "metrics");
    assert_eq!(line["tenantId"], f.scope.id().as_uuid().to_string());
}

/// R1a: `serve`'s startup attempt fails while the collision exists and passes once the tenant
/// renames the collection.
#[sqlx::test(migrations = false)]
async fn serve_is_not_ready_on_a_collision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let names = system_names(&crate::wiring::registry().unwrap());
    system_names_ready(&f.db, &names, "kn migrate").await.unwrap();

    colliding(&f, "metrics").await;
    let error = system_names_ready(&f.db, &names, "kn migrate")
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("tenant acme") && error.contains("metrics"), "{error}");
    assert!(error.contains("kn migrate"), "{error}");

    rename(&f, "metrics", "my-metrics", false).await;
    system_names_ready(&f.db, &names, "kn migrate").await.unwrap();
}

/// R1a: the set is the package's names without the kernel's, and `reserved_segments()` (package
/// check 2's input) does not gain them.
#[test]
fn reserved_segments_unchanged() {
    let names = system_names(&crate::wiring::registry().unwrap());
    assert!(names.contains("metrics") && names.contains("ui-views"), "{names:?}");
    for kernel in core_model::kernel::collections() {
        assert!(!names.contains(&kernel.name), "{}", kernel.name);
    }
    let reserved = crate::wiring::reserved_segments();
    assert!(!reserved.iter().any(|segment| segment == "metrics"), "{reserved:?}");
    assert!(
        !reserved.iter().any(|segment| names.contains(segment.as_str())),
        "{reserved:?}"
    );
}
