//! Tenant telemetry (kn-dev spec p5/17): the request log, a request's spans and the log viewer,
//! a native distribution module on `kn-module` (C9). Core calls its three routes for every
//! tenant (C20); each call's verified tenant scopes every backend query ([`scope`], [`query`]).
pub mod backends;
pub mod cli;
pub mod config;
pub mod migrate;
pub mod package;
pub mod query;
pub mod routes;
pub mod scope;
pub mod settings;
pub mod wiring;

#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod lgtm_it;
#[cfg(test)]
mod test_support;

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
pub const SERVICE_NAME: &str = "observability";
/// Services hosted by the split binary.
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];
/// Split executable build identity.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-observability",
    version: env!("CARGO_PKG_VERSION"),
};

/// The settings client's request deadline (rule 8).
const CORE_TIMEOUT: Duration = Duration::from_secs(10);

/// Builds the module service, the same in both topologies (C28). Only the migrate command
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
        settings::ObservabilitySettings::new(Settings::new(layers, settings::fallback_registry()));
    let credentials = Arc::new(backends::credential::CredentialReader::new(
        &config.core_url,
        bootstrap.internal_token.clone(),
    )?);
    let backends = Arc::new(query::Backends::new(settings.clone(), credentials.clone())?);
    let api = routes::Api::new(backends, settings.clone());
    let tenants = Arc::new(wiring::CoreTenants::new(
        config.core_url.clone(),
        bootstrap.internal_token.clone(),
    )?);
    let (keys, refresh) = KeyRefresh::channel();
    let loaded = Arc::new(AtomicBool::new(false));
    let slot = wiring::Slot::default();
    let parts = Arc::new(wiring::ModuleParts {
        config: config.clone(),
        internal_token: bootstrap.internal_token.clone(),
        settings: settings.clone(),
        loaded: loaded.clone(),
        api,
        tenants,
        refresh: Mutex::new(Some(refresh)),
        slot: slot.clone(),
    });
    let seed = package::seed_module().map_err(|problems| BoxError::from(problems.join("; ")))?;
    let mut service = Service::new(SERVICE_NAME, wiring::routes(slot))
        .timings(wiring::timings(&settings))
        .before_ready_task(wiring::config_task(
            nats.clone(),
            settings.clone(),
            credentials,
            keys,
            loaded,
        ))
        .startup_task(kn_core::module_seed::version_check(
            db.clone(),
            vec![seed],
            migrate_command,
        ))
        .startup_task(wiring::module_task(parts))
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
