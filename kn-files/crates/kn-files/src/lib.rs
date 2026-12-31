//! kn-files (kn-dev spec p6/04): files attached to records, stored in an S3-compatible store
//! behind presigned links, a native platform module on `kn-module` (C1). Core calls its four
//! routes for every tenant; its port `kn-files.attachments` serves tenant modules (C9). Each
//! call's verified tenant and caller decide what it may see, through core's record-access
//! check (C6); the bytes never pass through kn-files.
pub mod api;
pub mod attachments;
pub mod audit;
pub mod cli;
pub mod config;
pub mod consumer;
pub mod core;
pub mod migrate;
pub mod names;
pub mod ops;
pub mod package;
pub mod ports;
pub mod public_image;
pub mod public_media_api;
pub mod public_media_state;
pub mod public_media_sweep;
pub mod settings;
pub mod sniff;
pub mod store;
pub mod sweep;
pub mod wire;
pub mod wiring;

#[cfg(test)]
mod it;

#[cfg(test)]
mod conformance_tests;

#[cfg(test)]
mod scans;

use kn_config::Bootstrap;
use kn_db::{Db, DbOptions};
use kn_module::installs::KeyRefresh;
use kn_nats::{Nats, NatsOptions};
use kn_service::{BoxError, BuildInfo, Service};
use kn_settings::{HttpLayers, Settings};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The service inventory name in split and all-in-one processes.
pub const SERVICE_NAME: &str = "files";
/// Services hosted by the split binary.
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];
/// Split executable build identity.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-files",
    version: env!("CARGO_PKG_VERSION"),
};

/// The settings client's request deadline (rule 8).
const CORE_TIMEOUT: Duration = Duration::from_secs(10);

/// Builds the module service, the same in both topologies (C1). Only the migrate command
/// creates anything.
///
/// # Errors
/// A client, pool or the distribution set cannot be set up.
pub fn service(
    bootstrap: &Bootstrap,
    config: &config::Config,
    topology: config::Topology,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    kn_core::module_seed::load_distribution(&bootstrap.database)?;
    let db = Db::connect(&bootstrap.database, DbOptions::default())?;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    let layers = Arc::new(HttpLayers::new(
        &config.core_url,
        bootstrap.internal_token.clone(),
        settings::PREFIXES.iter().map(|p| (*p).to_owned()).collect(),
        CORE_TIMEOUT,
    )?);
    let settings =
        settings::FilesSettings::new(Settings::new(layers, settings::fallback_registry()));
    let core = wiring::core(config, bootstrap.internal_token.clone())?;
    let slot = store::slot::StoreSlot::new(core.clone());
    let queue = wiring::audit_queue();
    let files = ops::Files::new(
        db.clone(),
        settings.clone(),
        slot,
        Arc::new(core),
        queue.clone(),
    );
    let tenants = Arc::new(wiring::CoreTenants::new(
        config.core_url.clone(),
        bootstrap.internal_token.clone(),
    )?);
    let (keys, refresh) = KeyRefresh::channel();
    let loaded = Arc::new(AtomicBool::new(false));
    let parts = Arc::new(wiring::ModuleParts {
        config: config.clone(),
        internal_token: bootstrap.internal_token.clone(),
        files: files.clone(),
        loaded: loaded.clone(),
        tenants,
        refresh: Mutex::new(Some(refresh)),
        slot: wiring::Slot::default(),
    });
    let seed = package::seed_module().map_err(|problems| BoxError::from(problems.join("; ")))?;
    let mut service = Service::new(SERVICE_NAME, wiring::routes(parts.clone()))
        .timings(wiring::timings(&settings))
        .before_ready_task(wiring::config_task(
            nats.clone(),
            files.clone(),
            keys,
            loaded,
        ))
        .startup_task(kn_core::module_seed::version_check(
            db.clone(),
            vec![seed],
            migrate_command,
        ))
        .startup_task(wiring::schema_check(db.clone(), migrate_command))
        .startup_task(wiring::audit_partitions(db.clone(), queue.clone()))
        .startup_task(wiring::module_task(parts))
        .background_task(wiring::audit_relay(&db, &queue, nats.clone(), &settings))
        .background_task(wiring::pending_pass(&db, &files, nats.clone()))
        .background_task(wiring::record_deletes(&nats, &files))
        .health_check(wiring::health(nats.clone()));
    if topology == config::Topology::Split
        && let Some(address) = config.probe_listen
    {
        service = service.intake(wiring::health_listener(address));
    }
    for step in wiring::shutdown(db, nats) {
        service = service.shutdown_step(step);
    }
    Ok(service)
}
