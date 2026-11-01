//! The Kelta Next core service.
//!
//! [`service`] is the one value the binaries wire: `kn-core` runs it alone (split topology) and
//! kn-dev's `kn` runs it beside identity and edge (all-in-one). It checks the schema, loads the
//! outbox partitions and checks the streams at startup, runs the outbox relay once ready, and
//! drains NATS before it closes the pool (slices p1/02, p1/05); later slices add the core's
//! other startup tasks (registry load), background tasks and health checks here, and nowhere
//! else.

pub mod cli;
mod lifecycle;
pub mod migrate;
pub mod routes;
pub mod schema;
mod startup;

#[cfg(test)]
mod testing;

use std::sync::Arc;

use kn_config::Bootstrap;
use kn_db::{Db, DbOptions};
use kn_nats::{Nats, NatsOptions};
use kn_outbox::{Outbox, Relay, RelaySettings};
use kn_service::{BackgroundTask, BoxError, BuildInfo, Service};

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

/// Name of the outbox relay background task.
pub const OUTBOX_RELAY: &str = "outbox relay";

/// The core service. `binary` names the NATS connection (spec p1/05 C23: `kn-core`, or `kn`
/// in the all-in-one binary). `migrate_command` is the command that migrates this binary's
/// schema and streams, which the startup checks name while either is behind:
/// [`schema::MIGRATE_COMMAND`] for `kn-core`, `kn migrate` in the all-in-one binary.
///
/// The pool and the NATS client connect in the background, so call it inside a tokio runtime
/// (`kn_service::serve` does); a bad `DATABASE_URL` or an unreadable `NATS_CREDS_FILE` is the
/// only error.
pub fn service(
    bootstrap: &Bootstrap,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    let db = Db::connect(&bootstrap.database, DbOptions::default())?;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    Ok(service_on(db, nats, migrate_command))
}

/// The core service on a given pool and NATS connection: not ready until the schema is at head
/// (spec p1/02 C16), the outbox partitions are loaded and the streams exist (spec p1/05 C15);
/// then it relays the outbox. Shutdown drains NATS, then closes the pool (R20).
pub(crate) fn service_on(db: Db, nats: Nats, migrate_command: &'static str) -> Service {
    let outbox = Outbox::new();
    // Relay settings are compiled defaults until slice p1/04 serves `events.outbox.relay.*`.
    let relay = Arc::new(Relay::new(
        &db,
        outbox.clone(),
        Arc::new(nats.clone()),
        RelaySettings::default(),
    ));
    let mut service = Service::new(SERVICE_NAME, routes::routes())
        .startup_task(startup::schema_check(db.clone(), migrate_command))
        .startup_task(startup::outbox_partitions(db.clone(), outbox))
        .startup_task(startup::stream_check(nats.clone(), migrate_command))
        .background_task(BackgroundTask::critical(OUTBOX_RELAY, move |cancel| {
            let relay = relay.clone();
            async move { relay.run(cancel).await.map_err(BoxError::from) }
        }))
        .health_check(lifecycle::nats_health(nats.clone()));
    for step in lifecycle::shutdown_steps(db, nats) {
        service = service.shutdown_step(step);
    }
    service
}
