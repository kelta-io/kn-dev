//! Tenant email delivery (approved kn-dev spec p2/07), a native module of the distribution
//! (kn-dev spec p4/07): its action `email`, its job `email-log.retention` and its port
//! `kn-notify.send` are served to core's signed native calls ([`module_calls`]).
//!
//! Templates are read fresh from Core; queued mail content remains in tenant-scoped storage.
pub mod attachments;
pub mod channels;
pub mod cli;
pub mod core_client;
pub mod credential_test;
pub mod credential_types;
pub mod delivery;
pub mod destinations;
pub mod feedback;
pub mod locale;
pub mod module_calls;
pub mod notifications;
pub mod operation_plans;
pub mod package;
pub mod ports;
pub mod push;
pub mod settings;
pub mod smtp;
pub mod store;
pub mod template;
pub mod tls;
pub mod tools;
pub mod unsubscribe;

pub mod admission;
pub mod api;
pub mod config;
pub mod email_log;
pub mod metrics;
pub mod migrate;
pub mod queue;
pub mod retention;
pub mod worker;

#[cfg(test)]
mod scans;
pub mod wiring;

#[cfg(test)]
mod test_smtp;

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
    keys: Arc<core_protection::FieldKeys>,
) -> Result<Service, BoxError> {
    // Kn-dev spec p4/07 C28, D7: the distribution set, read once before core's registry is built
    // (the seed check below compares against it). In `kn serve` core read it already; the same
    // set loads again without change.
    kn_core::module_seed::load_distribution(&bootstrap.database)?;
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
    for warning in config.warnings() {
        tracing::warn!("{warning}");
    }
    let core = core_client::Client::new(config.core_url.clone(), bootstrap.internal_token.clone())?
        .with_module_call_jwks(config.module_call_jwks_url.clone());
    let calls = module_calls::Calls::new(core.clone(), settings.clone());
    let outbox = store::outbox();
    let admission = wiring::Admission::default();
    let loaded = Arc::new(AtomicBool::new(false));
    // Kn-dev spec p5/17 C3: a request the edge signed joins the edge's trace.
    let trace_keys = AssertionKeys::from_pems(&bootstrap.assertion_public_keys)?;
    // The push services browsers enroll at and are sent through (kn-dev spec p6/14 R12, R16).
    let web_push = push::web_push::Channel::new(config.web_push.clone(), &config.tls_roots);
    let api = api::Api::new_gated(
        db.clone(),
        outbox.clone(),
        core.clone(),
        settings.clone(),
        Verifier::new(trace_keys.clone(), AUDIENCE),
        calls.clone(),
        admission.live(),
        config.tls_roots.clone(),
        keys.clone(),
        web_push.clone(),
    );
    let mut routes = api::public(api.clone());
    if topology == config::Topology::AllInOne {
        routes = routes.merge(api::modules(api.clone()))?;
    }
    let mut service = Service::new(SERVICE_NAME, routes)
        .trust_trace_context(trace_keys)
        .body_limit(api.body_limit())
        .payload_too_large(api::payload_too_large)
        .timings(wiring::timings(&settings))
        .before_ready_task(wiring::config_task(
            nats.clone(),
            settings.clone(),
            loaded.clone(),
            calls,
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
        .startup_task(kn_core::module_seed::version_check(
            db.clone(),
            vec![package::seed_module().map_err(|problems| BoxError::from(problems.join("; ")))?],
            migrate_command,
        ))
        .background_task(wiring::relay(&db, outbox, nats.clone(), &settings))
        .background_task(
            worker::Worker::new(
                db.clone(),
                nats.jetstream().clone(),
                settings.clone(),
                core.clone(),
                config.tls_roots.clone(),
                keys,
            )
            .task(),
        )
        // Push to native apps (kn-dev spec p8/02 R52): its own durable consumer.
        .background_task(
            push::worker::Worker::new(
                db.clone(),
                nats.jetstream().clone(),
                settings.clone(),
                core.clone(),
                &config.tls_roots,
                web_push,
            )
            .task(),
        )
        // Channel deliveries through connector providers (kn-dev spec p10/13 R26): its own consumer.
        .background_task(
            channels::worker::Worker::new(
                db.clone(),
                nats.jetstream().clone(),
                settings.clone(),
                core.clone(),
            )
            .task(),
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
