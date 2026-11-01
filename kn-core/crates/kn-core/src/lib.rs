//! The Kelta Next core service.
//!
//! [`service`] is the one value the binaries wire: `kn-core` runs it alone (split topology) and
//! kn-dev's `kn` runs it beside identity and edge (all-in-one). It checks the schema, loads the
//! outbox partitions and checks the streams at startup, runs the outbox relay once ready, and
//! drains NATS before it closes the pool (slices p1/02, p1/05). It builds the system-collection
//! registry and the hook bindings before it starts, and stays not ready until `migrate` has
//! installed the embedded core package (slice p1/03) and the settings registry has loaded (slice
//! p1/04). Later slices add the core's other startup
//! tasks, background tasks and health checks here, and nowhere else.

pub mod cli;
pub mod collections;
mod lifecycle;
pub mod migrate;
pub mod routes;
pub mod schema;
pub mod settings;
mod startup;
pub mod tenancy;
pub mod wiring;

#[cfg(test)]
mod testing;

use std::sync::Arc;

use kn_config::{Bootstrap, Secret};
use kn_db::{Db, DbOptions};
use kn_nats::{Nats, NatsOptions};
use kn_outbox::{Outbox, Relay};
use kn_service::{BackgroundTask, BoxError, BuildInfo, Service};
use kn_settings::Settings;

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
/// (`kn_service::serve` does). It refuses to start on a bad `DATABASE_URL`, an unreadable
/// `NATS_CREDS_FILE`, an embedded package that fails its checks, or a hook bound to a name that
/// is neither a collection nor a platform resource (spec p1/03 C21). Every runtime knob is a
/// live setting (spec p1/04): the pool's timeouts, the relay, the broadcast, the shutdown and
/// startup timings, the log filter, the sample ratio and the pattern backtrack limit.
pub fn service(
    bootstrap: &Bootstrap,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    let (db, settings, tenants) = settings::connect(&bootstrap.database, DbOptions::default())?;
    let registry =
        wiring::registry_with(settings::regex_backtrack_limit(&settings)).map_err(|problems| problems.join("; "))?;
    // Slice p1/08 builds its write pipeline from these hooks; until then startup checks them.
    wiring::hooks(&registry, &settings).map_err(|problems| problems.join("; "))?;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    Ok(service_on(
        db,
        nats,
        settings,
        tenants,
        bootstrap.internal_token.clone(),
        migrate_command,
        &registry.package().hash,
    ))
}

/// The core service on a given pool, NATS connection and settings: not ready until the schema
/// is at head (spec p1/02 C16), the core package with hash `package_hash` is installed (spec
/// p1/03 C2), the outbox partitions are loaded, the streams exist (spec p1/05 C15) and the
/// tenant, settings and user-collection registries have loaded (spec p1/04, p1/06, p1/07); then
/// it relays the outbox and applies config events. `/internal/settings/layers` answers callers that present `internal_token`. Shutdown
/// drains NATS, then closes the pool (R20).
pub(crate) fn service_on(
    db: Db,
    nats: Nats,
    settings: Settings,
    tenants: core_tenancy::TenantRegistry,
    internal_token: Secret<String>,
    migrate_command: &'static str,
    package_hash: &str,
) -> Service {
    let outbox = Outbox::new();
    let relay = Arc::new(Relay::new(
        &db,
        outbox.clone(),
        Arc::new(nats.clone()),
        settings::relay(&settings),
    ));
    let collections = core_storage::UserCollections::new(db.clone(), Arc::new(collections::Scopes(tenants.clone())));
    let dispatcher = settings::dispatcher(&settings, &tenants, &collections);
    let (settings_load, settings_events) =
        settings::tasks(nats.clone(), settings.clone(), tenants, collections, dispatcher);
    let state = routes::CoreState::new(settings.clone(), internal_token);
    let mut service = Service::new(SERVICE_NAME, routes::routes(state))
        .timings(settings::timings(&settings))
        .startup_task(startup::schema_check(db.clone(), migrate_command))
        .startup_task(startup::package_check(
            db.clone(),
            package_hash.to_owned(),
            migrate_command,
        ))
        .startup_task(startup::outbox_partitions(db.clone(), outbox))
        .startup_task(startup::stream_check(nats.clone(), migrate_command))
        .startup_task(settings_load)
        .background_task(BackgroundTask::critical(OUTBOX_RELAY, move |cancel| {
            let relay = relay.clone();
            async move { relay.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(settings_events)
        .health_check(lifecycle::nats_health(nats.clone()));
    for step in lifecycle::shutdown_steps(db, nats) {
        service = service.shutdown_step(step);
    }
    service
}
