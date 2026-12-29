//! Test support: a database migrated as `kn migrate` leaves it (core's schema and package,
//! kn-identity's schema), and scratch directories for the output files.

use std::ops::Deref;
use std::path::{Path, PathBuf};

use kn_db::DbOptions;
use kn_db::testing::TestDatabase;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

/// A `sqlx::test` database with the role contract, core's schema and package installed, and
/// kn-identity's schema, all at head: a copy of one template per Postgres server and build of this
/// test binary, migrated once by the first test. Copies share the template's app role, so a test
/// must not alter it.
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let sets = [kn_core::schema::migrations(), kn_identity::migrate::migrations()];
    let fingerprint = kn_db::testing::migrations_fingerprint(&sets, &build_id());
    TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| {
        let steps = kn_core::migrate::database_steps(kn_core::tenancy::CoreSegments::new(None));
        if let Err(e) = kn_db::migrate::run(&tdb.database(), &sets, &steps, &DbOptions::default()).await {
            panic!("migrate: {}", e.lines().join("\n"));
        }
    })
    .await
}

/// This test binary's modification time and size. The steps install content the migrations'
/// checksums do not cover (core's package, the distribution set), all of it compiled in, so a
/// rebuild gets a new template and never a stale one.
fn build_id() -> String {
    let file = std::env::current_exe().and_then(std::fs::metadata);
    match file.and_then(|file| Ok((file.modified()?, file.len()))) {
        Ok((modified, size)) => format!("kn-identity-admin {modified:?} {size}"),
        Err(e) => panic!("read this test binary's metadata: {e}"),
    }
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
