//! The Kelta Next core service.
//!
//! [`service`] is the one value the binaries wire: `kn-core` runs it alone (split topology) and
//! kn-dev's `kn` runs it beside identity and edge (all-in-one). It checks the schema at startup
//! (slice p1/02); later slices add the core's other startup tasks (registry load), background
//! tasks (outbox relay) and health checks here, and nowhere else.

pub mod cli;
pub mod migrate;
pub mod routes;
pub mod schema;
mod startup;

#[cfg(test)]
mod testing;

use kn_config::Bootstrap;
use kn_db::{Db, DbOptions};
use kn_service::{BoxError, BuildInfo, Service, ShutdownPhase, ShutdownStep};

/// Name of the core service.
pub const SERVICE_NAME: &str = "core";

/// Services the `kn-core` binary runs. The all-in-one binary runs the union of every split
/// binary's list (spec p1/01, C17).
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];

/// Name and version of the `kn-core` binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-core",
    version: env!("CARGO_PKG_VERSION"),
};

/// The core service. `migrate_command` is the command that migrates this binary's schema,
/// which the startup check names while the schema is behind: [`schema::MIGRATE_COMMAND`] for
/// `kn-core`, `kn migrate` in the all-in-one binary. The pool connects lazily, so call it inside
/// a tokio runtime (`kn_service::serve` does); a bad `DATABASE_URL` is the only error.
pub fn service(bootstrap: &Bootstrap, migrate_command: &'static str) -> Result<Service, BoxError> {
    let db = Db::connect(&bootstrap.database, DbOptions::default())?;
    Ok(service_on(db, migrate_command))
}

/// The core service on a given pool: not ready until the schema is at head (C16); closes the
/// pool in the `Storage` shutdown phase.
pub(crate) fn service_on(db: Db, migrate_command: &'static str) -> Service {
    let pool = db.clone();
    Service::new(SERVICE_NAME, routes::routes())
        .startup_task(startup::schema_check(db, migrate_command))
        .shutdown_step(ShutdownStep::new(
            "database pool",
            ShutdownPhase::Storage,
            move || async move {
                pool.close().await;
            },
        ))
}
