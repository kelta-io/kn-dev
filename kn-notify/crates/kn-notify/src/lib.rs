//! Tenant email delivery (approved kn-dev spec p2/07).
//!
//! Templates are read fresh from Core; queued mail content remains in tenant-scoped storage.
pub mod cli;
pub mod core_client;
pub mod delivery;
pub mod locale;
pub mod settings;
pub mod smtp;
pub mod store;
pub mod template;

pub mod admission;
pub mod api;
pub mod config;
pub mod email_log;
pub mod metrics;
pub mod migrate;
pub mod queue;
pub mod worker;

pub mod wiring;

use kn_config::Bootstrap;
use kn_db::{Db, DbOptions};
use kn_nats::{Nats, NatsOptions};
use kn_service::{
    BoxError, BuildInfo, Service,
    assertion::{AssertionKeys, Verifier},
};
use kn_settings::{HttpLayers, Settings};
use std::sync::{Arc, atomic::AtomicBool};
/// The service inventory name in split and all-in-one processes.
pub const SERVICE_NAME: &str = "notify";
/// Services hosted by the split binary.
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];
/// Public edge assertion audience.
pub const AUDIENCE: &str = api::AUDIENCE;
/// Split executable build identity.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-notify",
    version: env!("CARGO_PKG_VERSION"),
};
/// Builds the same module in both topologies. Only the migrate command creates resources.
pub fn service(
    bootstrap: &Bootstrap,
    config: &config::Config,
    topology: config::Topology,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    let db = Db::connect(&bootstrap.database, DbOptions::default())?;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    let layers = Arc::new(HttpLayers::new(
        &config.core_url,
        bootstrap.internal_token.clone(),
        settings::PREFIXES.iter().map(|p| (*p).to_owned()).collect(),
        settings::Values::of_registry(settings::fallback_registry()).core_timeout(),
    )?);
    let settings =
        settings::NotifySettings::new(Settings::new(layers.clone(), settings::fallback_registry()));
    layers.set_timeout(settings.live_platform().map(|v| v.core_timeout()));
    let core = core_client::Client::new(config.core_url.clone(), bootstrap.internal_token.clone())?;
    let outbox = store::outbox();
    let admission = wiring::Admission::default();
    let loaded = Arc::new(AtomicBool::new(false));
    let api = api::Api::new_gated(
        db.clone(),
        outbox.clone(),
        core,
        settings.clone(),
        Verifier::new(
            AssertionKeys::from_pems(&bootstrap.assertion_public_keys)?,
            AUDIENCE,
        ),
        bootstrap.internal_token.clone(),
        admission.live(),
    );
    let mut routes = api::public(api.clone());
    if topology == config::Topology::AllInOne {
        routes = routes.merge(api::internal(api.clone()))?;
    }
    let mut service = Service::new(SERVICE_NAME, routes)
        .body_limit(api.body_limit())
        .payload_too_large(
            |large: kn_service::PayloadTooLarge,
             id: kn_service::RequestId,
             uri: axum::http::Uri| async move {
                core_api::Context {
                    request_id: id,
                    path: uri.path().to_owned(),
                    links: kn_jsonapi::LinkBuilder::new(""),
                    retry_after_secs: 1,
                }
                .error(core_api::ApiError::payload_too_large(large.max_bytes))
            },
        )
        .timings(wiring::timings(&settings))
        .before_ready_task(wiring::config_task(
            nats.clone(),
            settings.clone(),
            loaded.clone(),
        ))
        .startup_task(wiring::checks(
            db.clone(),
            nats.clone(),
            outbox.clone(),
            settings.clone(),
            loaded.clone(),
            admission,
            migrate_command,
        ))
        .background_task(wiring::relay(&db, outbox, nats.clone(), &settings))
        .background_task(
            worker::Worker::new(db.clone(), nats.jetstream().clone(), settings.clone()).task(),
        )
        .health_check(wiring::health(nats.clone()))
        .health_check(wiring::database_health(db.clone()))
        .info(wiring::info(settings, loaded));
    if let Some(port) = config.internal_port {
        service = service.intake(api::internal_listener(api, port));
    }
    for step in wiring::shutdown(db, nats) {
        service = service.shutdown_step(step);
    }
    Ok(service)
}
