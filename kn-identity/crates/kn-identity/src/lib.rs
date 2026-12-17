//! kn-identity: the per-tenant OIDC provider of Kelta Next (spec p1/09a). It serves discovery,
//! the key set, the authorization code flow with PKCE, the sign-in form, userinfo, claim links
//! and (test only) direct login under each tenant's issuer, and keeps its own schema `identity`
//! and four KV buckets. It reads core only through core's internal API.
//!
//! [`service`] is the one wiring of the service, used by the split binary (`kn-identity serve`,
//! [`cli`]) and by the all-in-one `kn` binary in kn-dev.

pub mod assignments;
pub mod audit;
pub mod authority;
pub mod bot_challenge;
pub mod claim;
pub mod cli;
pub mod clients;
pub mod config;
pub mod connected_apps;
pub mod consent;
pub mod core_client;
pub mod core_keys;
pub mod delegation;
pub mod delivery;
pub mod device_sessions;
pub mod direct;
pub mod federation;
pub mod headless;
pub mod hosts;
pub mod impersonation;
pub mod internal;
pub mod keys;
pub mod magic_link;
pub mod method_removal;
pub mod metrics;
pub mod mfa;
pub mod migrate;
pub mod oidc;
pub mod operation_plans;
pub mod pages;
pub mod password;
pub mod preflight;
pub mod recovery;
pub mod registry;
pub mod retention;
pub mod routes;
pub mod service_token;
pub mod session;
pub mod settings;
pub mod store;
pub mod sweeps;
pub mod unlock;
pub mod util;
pub mod web;
pub mod wire;
pub mod wiring;

#[cfg(test)]
mod it;
#[cfg(test)]
mod scans;
#[cfg(test)]
mod testing;

use std::sync::Arc;

use kn_config::{Bootstrap, Live};
use kn_db::{Db, DbOptions};
use kn_nats::{Nats, NatsOptions};
use kn_service::assertion::{AssertionKeys, Verifier};
use kn_service::{BoxError, BuildInfo, Service};
use kn_settings::{HttpLayers, Settings};

use crate::config::{IdentityConfig, Topology};
use crate::core_client::HttpCore;
use crate::pages::Pages;
use crate::password::Hasher;
use crate::registry::Tenants;
use crate::settings::{IdentitySettings, PREFIXES, fallback_registry};
use crate::store::kv::{KvStore, NatsKv};
use crate::util::SystemClock;
use crate::web::Identity;

/// The service's name in a process.
pub const SERVICE_NAME: &str = "identity";

/// The services the split binary runs.
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];

/// The `aud` of the edge's assertions to kn-identity (spec 06 Caller identity contract).
pub const AUDIENCE: &str = "kn-identity";

/// The split binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-identity",
    version: env!("CARGO_PKG_VERSION"),
};

/// The parts [`service`] runs and [`operator_state`] uses: the state and what serving it needs.
struct Wired {
    state: Arc<Identity>,
    db: Db,
    nats: Nats,
    settings: IdentitySettings,
    tenants: Tenants,
    core_keys: Arc<core_keys::CoreKeys>,
    job_calls: Arc<retention::JobCalls>,
    nats_kv: Arc<NatsKv>,
    trace_keys: AssertionKeys,
    outbox: kn_outbox::Outbox,
    audit: kn_audit::AuditQueue,
}

/// Connects and builds the state: nothing is started, read or served yet.
fn wire(bootstrap: &Bootstrap, identity: &IdentityConfig, binary: &'static str) -> Result<Wired, BoxError> {
    let db = Db::connect(&bootstrap.database, DbOptions::default())?;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    let layers = Arc::new(HttpLayers::new(
        &identity.core_url,
        bootstrap.internal_token.clone(),
        PREFIXES.iter().map(|p| (*p).to_owned()).collect(),
        settings::Values::of_registry(fallback_registry()).core_timeout(),
    )?);
    let settings = IdentitySettings::new(Settings::new(layers.clone(), fallback_registry()));
    layers.set_timeout(settings.live_platform().map(|values| values.core_timeout()));
    let core_timeout = {
        let settings = settings.clone();
        Live::from_fn(move || settings.platform().core_timeout())
    };
    let core = Arc::new(HttpCore::new(
        identity.core_url.clone(),
        bootstrap.internal_token.clone(),
        core_timeout,
    )?);
    let core_keys = core_keys::cache(core.clone());
    let job_calls = retention::JobCalls::new(core.clone());
    let kv_timeout = {
        let settings = settings.clone();
        Live::from_fn(move || settings.platform().kv_timeout())
    };
    let nats_kv = Arc::new(NatsKv::new(nats.jetstream().clone(), kv_timeout));
    let keys = AssertionKeys::from_pems(&bootstrap.assertion_public_keys)?;
    // Kn-dev spec p5/17 C3: a request the edge signed joins the edge's trace.
    let trace_keys = keys.clone();
    let tenants = Tenants::new(core.clone());
    let hosts = hosts::Hosts::new(core.clone());
    let connected_apps = connected_apps::ConnectedApps::new(core.clone());
    if identity.direct_login_allowed {
        tracing::warn!(
            target: "security",
            action = "direct_login.allowed",
            "KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true: direct login can be enabled by a setting (test installs only)"
        );
    }
    let outbox = store::outbox();
    let audit = store::audit_queue(audit::capacity_view());
    let state = Arc::new(Identity {
        issuer: identity.issuer.clone(),
        keys: identity.keys.clone(),
        hash_key: identity.hash_key.clone(),
        direct_login_allowed: identity.direct_login_allowed,
        internal_token: bootstrap.internal_token.clone(),
        settings: settings.clone(),
        tenants: tenants.clone(),
        hosts: hosts.clone(),
        connected_apps: connected_apps.clone(),
        core,
        core_keys: core_keys.clone(),
        job_calls: job_calls.clone(),
        delivery_key: delivery::crypto::Key::derive(&bootstrap.encryption_key)?,
        seed_keys: mfa::seal::SeedKeys::new(&bootstrap.encryption_key, &identity.previous_keys)?,
        notify: delivery::notify::Client::of_identity(
            identity.core_url.clone(),
            bootstrap.internal_token.clone(),
            &identity.keys,
            &identity.issuer,
        )?,
        kv: KvStore::new(nats_kv.clone()),
        db: db.clone(),
        outbox: outbox.clone(),
        audit: audit.clone(),
        admission: Arc::new(audit::admission::LocalAdmission::new(wiring::admission_limits(
            &settings,
        ))),
        attempts: tokio_util::task::TaskTracker::new(),
        signups: Arc::new(headless::core::HttpSignups::new(delivery::notify::Client::of_identity(
            identity.core_url.clone(),
            bootstrap.internal_token.clone(),
            &identity.keys,
            &identity.issuer,
        )?)),
        signup_work: Arc::default(),
        hasher: Hasher::new(settings.platform().hash_workers()),
        verifier: Verifier::new(keys.clone(), AUDIENCE),
        clock: Arc::new(SystemClock),
        pages: Pages::new(),
        sign_in_log: crate::pages::read::Throttle::default(),
        federation: Arc::new(federation::Client::new(&identity.egress_roots)?),
        client_documents: Arc::new(clients::url::Documents::new(
            kn_egress::Egress::new(&identity.egress_roots).map_err(|e| e.to_string())?,
        )),
    });
    Ok(Wired {
        state,
        db,
        nats,
        settings,
        tenants,
        core_keys,
        job_calls,
        nats_kv,
        trace_keys,
        outbox,
        audit,
    })
}

/// The state of a one-shot operator command (kn-dev spec p5/05 C11 → Break-glass,
/// `kn identity-mfa-reset`): the serve environment's connections, the settings and the tenant
/// registry loaded from core, nothing served. The caller closes the database and drains NATS.
///
/// # Errors
///
/// A connection, the settings or the registry.
pub async fn operator_state(
    bootstrap: &Bootstrap,
    identity: &IdentityConfig,
    binary: &'static str,
) -> Result<(Arc<Identity>, Db, Nats), BoxError> {
    let wired = wire(bootstrap, identity, binary)?;
    wired.settings.settings().load().await?;
    wired.tenants.load().await?;
    Ok((wired.state, wired.db, wired.nats))
}

/// Builds the identity service. `binary` names the NATS connection; `migrate_command` is what a
/// schema or bucket that is behind tells the operator to run.
///
/// In the split topology the internal route runs on its own listener
/// (`KN_IDENTITY_INTERNAL_PORT`). In the all-in-one binary it joins the process's listener, next
/// to core's `/internal/**` routes, and a set port also starts the separate listener.
pub fn service(
    bootstrap: &Bootstrap,
    identity: &IdentityConfig,
    topology: Topology,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    let Wired {
        state,
        db,
        nats,
        settings,
        tenants,
        core_keys,
        job_calls,
        nats_kv,
        trace_keys,
        outbox,
        audit,
    } = wire(bootstrap, identity, binary)?;
    let attempts = state.attempts.clone();
    let mut routes = routes::routes(state.clone());
    if topology == Topology::AllInOne {
        routes = routes.merge(internal::routes(state.clone()))?;
    }
    let reloaded = Arc::new(tokio::sync::Notify::new());
    let mut dispatcher = wiring::dispatcher(
        &settings,
        &tenants,
        reloaded.clone(),
        &state.hasher,
        &core_keys,
        &job_calls,
    )
    .on(connected_apps::CONFIG, wiring::connected_apps_handler(state.clone()))
    .on(hosts::CUSTOM_HOSTS, wiring::custom_hosts_handler(state.hosts.clone()))
    .on(
        method_removal::AUTH_METHODS,
        wiring::method_removal_handler(state.clone()),
    );
    // After the settings handler of each name (handlers run in order): a lowered history depth
    // prunes (kn-dev spec p5/04 C5).
    let prunes = password::history::Prunes::default();
    for name in kn_settings::CONFIG_NAMES {
        dispatcher = dispatcher.on(name, wiring::history_prune_handler(prunes.clone()));
    }
    prunes.enqueue(None);
    let (settings_load, settings_events) = wiring::settings_tasks(
        nats.clone(),
        settings.clone(),
        tenants,
        state.hosts.clone(),
        dispatcher,
        state.hasher.clone(),
    );
    let too_large_state = state.clone();
    let mut service = Service::new(SERVICE_NAME, routes)
        .trust_trace_context(trace_keys)
        .body_limit(web::body_limit(&state))
        .payload_too_large(
            move |too_large: kn_service::PayloadTooLarge, request_id: kn_service::RequestId, uri: axum::http::Uri| {
                let state = too_large_state.clone();
                async move { web::payload_too_large(&state, too_large, request_id, &uri) }
            },
        )
        .timings(wiring::timings(&settings))
        .startup_task(wiring::schema_check(db.clone(), migrate_command))
        .startup_task(wiring::bucket_check(nats_kv, migrate_command))
        .startup_task(wiring::revocations_check(nats.clone(), migrate_command))
        .startup_task(wiring::delivery_queue_check(nats.clone(), settings.clone()))
        .startup_task(wiring::outbox_partitions(db.clone(), outbox.clone()))
        .startup_task(wiring::audit_partitions(db.clone(), audit.outbox().clone()))
        .startup_task(settings_load)
        .startup_task(wiring::connected_apps_load(state.clone()))
        .background_task(settings_events)
        .background_task(wiring::outbox_relay(&db, outbox, nats.clone(), &settings))
        .background_task(wiring::audit_relay(
            &db,
            audit.outbox().clone(),
            nats.clone(),
            &settings,
        ))
        .background_task(wiring::audit_pending_pass(state.clone(), nats.clone()))
        .background_task(wiring::audit_window_closer(state.clone()))
        .background_task(wiring::claim_link_revocations(state.clone(), nats.clone()))
        .background_task(wiring::delivery_worker(state.clone(), nats.clone()))
        .background_task(wiring::tenant_sweep(state.clone(), nats.clone(), reloaded))
        .background_task(wiring::service_token_cleanup(state.clone()))
        .background_task(wiring::recovery_cleanup(state.clone()))
        .background_task(wiring::sign_in_link_cleanup(state.clone()))
        .background_task(wiring::impersonation_sweep(state.clone()))
        .background_task(wiring::history_prune(state.clone(), prunes))
        .health_check(wiring::nats_health(nats.clone()))
        .info(wiring::info(&settings, identity.direct_login_allowed));
    if let Some(port) = identity.internal_port {
        service = service.background_task(internal::listener(state, port));
    }
    for step in wiring::shutdown_steps(db, nats, attempts) {
        service = service.shutdown_step(step);
    }
    Ok(service)
}
