//! Test support: a database migrated as `kn migrate` leaves it (core's schema and package,
//! kn-identity's schema), and scratch directories for the output files.

use std::ops::Deref;
use std::path::{Path, PathBuf};

use kn_db::DbOptions;
use kn_db::testing::TestDatabase;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

/// A `sqlx::test` database with the role contract, core's schema and package installed, and
/// kn-identity's schema, all at head.
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let tdb = TestDatabase::provision(pool, connect).await;
    let sets = [kn_core::schema::migrations(), kn_identity::migrate::migrations()];
    let steps = kn_core::migrate::database_steps(kn_core::tenancy::CoreSegments::new(None));
    if let Err(e) = kn_db::migrate::run(&tdb.database(), &sets, &steps, &DbOptions::default()).await {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    tdb
}

/// A new empty directory, removed with everything in it on drop.
pub(crate) struct ScratchDir(PathBuf);

impl Deref for ScratchDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A new [`ScratchDir`] under the system temp directory.
pub(crate) fn scratch_dir() -> ScratchDir {
    let path = std::env::temp_dir().join(format!("kn-identity-admin-{}", uuid::Uuid::now_v7()));
    if let Err(e) = std::fs::create_dir_all(&path) {
        panic!("create {}: {e}", path.display());
    }
    ScratchDir(path)
}
