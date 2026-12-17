//! The Kelta Next core service.
//!
//! [`service`] is the one value the binaries wire: `kn-core` runs it alone (split topology) and
//! kn-dev's `kn` runs it beside identity and edge (all-in-one). It checks the schema, loads the
//! outbox partitions and checks the streams at startup, runs the outbox relay once ready, and
//! drains NATS before it closes the pool (slices p1/02, p1/05). It builds the system-collection
//! registry, the hook bindings and the write pipeline before it starts, and stays not ready until
//! `migrate` has installed the embedded core package (slice p1/03) and the tenant and settings
//! registries have loaded (slices p1/04, p1/06). Later slices add the core's other startup
//! tasks, background tasks and health checks here, and nowhere else.

pub mod admission;
pub mod analytics;
pub mod api_calls;
pub mod app_registry;
pub mod audit;
pub mod audit_chain;
pub mod audit_writer;
pub mod bulk_jobs;
pub mod calculation_tools;
pub mod calculations;
pub mod calendar_tools;
pub mod certificates;
pub mod cli;
pub mod collections;
mod concurrency;
pub mod config;
pub mod config_git;
pub mod connected_apps;
pub mod connectors;
pub mod data_snapshots;
pub mod decision_tools;
pub mod defined_fields;
pub mod documents;
pub mod domains;
pub mod edge;
pub mod email_domains;
pub mod erasure_cli;
pub mod erasure_jobs;
pub mod extensions;
pub mod federation;
pub mod flow_events;
pub mod flow_records;
pub mod flow_runs;
pub mod host_data;
pub mod internal;
mod lifecycle;
pub mod llm;
pub mod lookup_tools;
pub mod metric_definitions;
pub mod migrate;
pub mod module_deliveries;
pub mod module_fanout;
pub mod module_routes;
pub mod module_seed;
pub mod module_signing;
pub mod money_tools;
pub mod node_usage;
pub mod oauth_resources;
pub mod operation_plans;
pub mod org_lifecycle;
pub mod protection;
pub mod quota;
pub mod realtime;
pub mod record_tools;
pub mod routes;
pub mod schema;
pub mod settings;
pub mod snapshot_tools;
mod startup;
pub mod streams;
pub mod tenancy;
pub mod ui_reset;
pub mod vault;
pub mod webhooks;
pub mod wiring;

#[cfg(test)]
mod audit_it;
#[cfg(test)]
mod auth_methods_it;
#[cfg(test)]
mod authz_it;
#[cfg(test)]
mod config_it;
#[cfg(test)]
mod domains_it;
#[cfg(test)]
mod email_domains_it;
#[cfg(test)]
mod federation_it;
#[cfg(test)]
mod identity_it;
#[cfg(test)]
mod internal_it;
#[cfg(test)]
mod modules_it;
#[cfg(test)]
mod org_tree_it;
#[cfg(test)]
mod plans_it;
#[cfg(test)]
mod records_it;
#[cfg(test)]
mod sandboxes_it;
#[cfg(test)]
mod scans;
#[cfg(test)]
mod telemetry_it;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod ui_manifest_it;

use std::sync::Arc;

use core_api::RecordsState;
use core_authz::{Authenticator, AuthzParts, AuthzState, Grants, InternalState, RecordGate};
use core_metadata::Pipeline;
use core_metadata::loader::Loader;
use core_model::SystemCollectionRegistry;
use core_query::Engine;
use core_settings::SettingsService;
use core_settings::api::ApiState;
use core_settings::internal::{LayersState, QuotaUsageState};
use core_settings::quota::{OwnedCounts, QuotaMeter, Quotas};
use core_tenancy::{Provisioner, TenantRegistry};
use kn_config::{Bootstrap, Secret};
use kn_db::{Db, DbOptions};
use kn_nats::{Nats, NatsOptions};
use kn_outbox::{Outbox, Relay};
use kn_service::assertion::{AssertionKeys, Verifier};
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

/// The `aud` of the assertions core accepts (spec p1/06 → Caller identity contract): the edge
/// names the target service, whichever binary runs it.
pub const AUDIENCE: &str = "kn-core";

/// Kn-dev spec p4/07 C28: the distribution set's ids, the modules core serves content for; their
/// prefixes are reserved view names (spec p2/41 R29), for the `view-name` hook and a config plan.
pub(crate) fn distribution_module_ids() -> Vec<String> {
    core_modules::seed::distribution()
        .map(|set| set.iter().map(|m| m.id.clone()).collect())
        .unwrap_or_default()
}

/// The core service. `segments` are the top-level path segments no tenant slug may take
/// ([`tenancy::CoreSegments`], built from the issuer base `main()` read: spec p1/06 C6, spec
/// p1/10 Q7); the segment the issuer base adds is logged once here. `field_keys` is the ring
/// `main()` built ([`config::field_keys_from_env`], spec p2/21 Annex C). `outbound` holds the
/// roots of core's outbound TLS `main()` read once from `KN_TLS_EXTRA_CA_FILE`
/// ([`config::egress_roots_from_env`], spec p3/05 C22) and the native modules' addresses
/// (`KN_NATIVE_MODULE_URLS`, or the all-in-one binary's loopback listener; kn-dev spec p4/07 C16).
/// `binary` names the NATS
/// connection (spec p1/05 C23: `kn-core`, or `kn` in the all-in-one binary). `migrate_command` is
/// the command that migrates this binary's schema and streams, which the startup checks name
/// while either is behind: [`schema::MIGRATE_COMMAND`] for `kn-core`, `kn migrate` in the
/// all-in-one binary.
///
/// The pool and the NATS client connect in the background, so call it inside a tokio runtime
/// (`kn_service::serve` does). It refuses to start on a bad `DATABASE_URL`, an unreadable
/// `NATS_CREDS_FILE`, a `KN_ASSERTION_PUBLIC_KEYS` entry that is not a P-256 public key, an
/// embedded package that fails its checks, or a hook bound to a name that is neither a collection
/// nor a platform resource (spec p1/03 C21). Every runtime knob is a live setting (spec p1/04):
/// the pool's timeouts, the relay, the broadcast, the shutdown and startup timings, the log
/// filter, the sample ratio and the pattern backtrack limit.
pub fn service(
    bootstrap: &Bootstrap,
    segments: tenancy::CoreSegments,
    field_keys: Arc<core_protection::FieldKeys>,
    outbound: config::Outbound,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    match segments.issuer_segment() {
        Some(segment) => tracing::info!(%segment, "the issuer base's first path segment is reserved as a tenant slug"),
        None => tracing::info!("no issuer base path (KELTA_AUTH_ISSUER_URI): no issuer segment is reserved"),
    }
    // Kn-dev spec p4/07 C28, D7: the distribution set, read once before the registry is built.
    module_seed::load_distribution(&bootstrap.database)?;
    let (db, settings, tenants, preparation) = settings::connect_security(&bootstrap.database, DbOptions::default())?;
    // Spec p10/18 R4, R13, R14: the key directory over the pool, and the provider `KN_KEY_PROVIDER`
    // names. A KMS that is down does not stop the pod: nothing calls it before the first use.
    let key_config =
        protection::keys::ProviderConfig::from(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
    protection::metrics::register(&field_keys);
    let key_directory = protection::keys::attach(&field_keys, db.clone(), Some(settings.clone()), key_config)
        .map_err(|e| e.to_string())?;
    let registry =
        wiring::registry_with(settings::regex_backtrack_limit(&settings)).map_err(|problems| problems.join("; "))?;
    let keys = AssertionKeys::from_pems(&bootstrap.assertion_public_keys)?;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    let (preparation, export) = preparation.with_export_snapshot();
    // Kn-dev spec p4/11 → Bootstrap: the sandbox's `KN_WASM_*` values, fixed when its engine and
    // threads are built. A value out of range refuses to start.
    let wasm = config::wasm_bootstrap_from_env()?;
    service_on(
        Wiring {
            preparation: Arc::new(preparation),
            export: Arc::new(export),
            db,
            nats,
            settings,
            tenants,
            registry: Arc::new(registry),
            verifier: Verifier::new(keys, AUDIENCE),
            internal_token: bootstrap.internal_token.clone(),
            segments,
            field_keys,
            outbound,
            module_lookup: core_modules::call::SharedLookup(Arc::new(kn_egress::SystemLookup)),
            wasm,
            warm_renderer: true,
            key_directory: Some(key_directory),
        },
        migrate_command,
    )
}

/// What [`service_on`] wires the core service from.
pub(crate) struct Wiring {
    pub(crate) preparation: Arc<kn_db::SecurityPreparationAuthority>,
    /// The configuration export's read-only snapshot authority (spec p2/20).
    pub(crate) export: Arc<kn_db::ExportSnapshotAuthority>,
    /// The pool.
    pub(crate) db: Db,
    /// The NATS connection.
    pub(crate) nats: Nats,
    /// The settings over `db` and `tenants`.
    pub(crate) settings: Settings,
    /// The tenant registry.
    pub(crate) tenants: TenantRegistry,
    /// The system-collection registry of the embedded core package.
    pub(crate) registry: Arc<SystemCollectionRegistry>,
    /// The `Kn-Assertion` verifier (audience [`AUDIENCE`]).
    pub(crate) verifier: Verifier,
    /// `KN_INTERNAL_TOKEN`.
    pub(crate) internal_token: Secret<String>,
    /// The segments no tenant slug may take.
    pub(crate) segments: tenancy::CoreSegments,
    /// The ring that seals and opens protected fields (spec p2/21 Annex A).
    pub(crate) field_keys: Arc<core_protection::FieldKeys>,
    /// The roots of core's outbound TLS: webpki plus `KN_TLS_EXTRA_CA_FILE` (spec p3/05 C22).
    pub(crate) outbound: config::Outbound,
    /// The resolver of module calls, always behind `NeverLocal` (kn-dev spec p4/02 C11), and of
    /// the api tools' calls (kn-dev spec p6/10 C7): the system's; a test names a local address.
    pub(crate) module_lookup: core_modules::call::SharedLookup,
    /// The wasm sandbox's bootstrap values (kn-dev spec p4/11): `KN_WASM_*`.
    pub(crate) wasm: core_wasm::Bootstrap,
    /// Compile the document renderer in the background once ready (kn-dev spec p6/12, build
    /// notes B1): `serve` does; a test service, which never renders unless its test asks, does
    /// not, so the compile pool and the test's CPU are not spent on a 30 s compile.
    pub(crate) warm_renderer: bool,
    /// The key directory over the pool (spec p10/18): `serve` has one, and so the broadcast
    /// that evicts unwrapped keys, the counter flush and the platform refresh; a test service
    /// seals with in-memory keys and has none.
    pub(crate) key_directory: Option<Arc<protection::keys::DbDirectory>>,
}

/// The core service on a given pool, NATS connection and settings: not ready until the schema
/// is at head (spec p1/02 C16), the embedded core package is installed (spec p1/03 C2), the
/// outbox partitions are loaded, the streams exist (spec p1/05 C15) and the tenant, settings and
/// user-collection registries have loaded (spec p1/04, p1/06, p1/07); then it relays the outbox
/// and applies config events. It builds the write pipeline with core's hooks, the provisioner, the grant and the
/// caller check, and serves every route of [`routes`]. Shutdown drains NATS, then closes the
/// pool (R20).
pub(crate) fn service_on(wiring: Wiring, migrate_command: &'static str) -> Result<Service, BoxError> {
    service_observed(wiring, migrate_command).map(|(service, _)| service)
}

/// What a test observes of a running core service, and never drives.
#[allow(dead_code, reason = "read by tests only")]
pub(crate) struct Observed {
    /// The record and metadata authorization follower (its full builds).
    pub(crate) authorization: Arc<core_authz::runtime::TenantAuthorization>,
    /// The module route proxy, for its budgets (`modules.routes.max-buffered-bytes`).
    pub(crate) module_routes: module_routes::ModuleRoutes,
}

/// [`service_on`], and what a test observes of the running service.
pub(crate) fn service_observed(wiring: Wiring, migrate_command: &'static str) -> Result<(Service, Observed), BoxError> {
    // Kn-dev spec p10/17 R34: the platform's monitor login on the analytics replica (a secret,
    // never logged); unset, the replica is not watched.
    let analytics_replica =
        analytics::health::replica_options(std::env::var(config::ANALYTICS_REPLICA_URL).ok().as_deref())
            .map_err(|why| format!("{} {why}", config::ANALYTICS_REPLICA_URL))?;
    // Kn-dev spec p9/04 R9: the embedded tree table; a binary that cannot read it never serves.
    core_authz::tree_gate::table()?;
    let Wiring {
        preparation,
        export,
        db,
        nats,
        settings,
        tenants,
        registry,
        verifier,
        internal_token,
        segments,
        field_keys,
        outbound,
        module_lookup,
        wasm,
        warm_renderer,
        key_directory,
    } = wiring;
    // The issuer base, for the federation redirect URI (spec p5/06).
    let issuer_base: Option<String> = outbound.principal_tokens.as_ref().map(|p| p.issuer_base.clone());
    // Kn-dev spec p4/16: the routes platform modules serve, for the view checks and the manifest.
    let authorization = Arc::new(
        core_authz::runtime::TenantAuthorization::new(db.clone(), (*registry).clone(), nats.clone())
            .with_platform_module_routes(Arc::new(core_modules::routes::PlatformRoutes::new(db.clone()))),
    );
    let outbox = Outbox::new();
    // Spec p2/11: audit rows have their own queue and relay.
    let audit_outbox = audit::outbox();
    let audit_queue = audit::queue(audit_outbox.clone());
    let audit_metrics = audit::AuditMetrics::new();
    let audit_details = audit::DetailsSchemas::load()?;
    let emitter = settings::emitter(outbox.clone(), &nats, &settings).with_audit(audit_queue.clone());
    let vault_emitter = emitter.clone();
    if let Some(directory) = &key_directory {
        directory.set_emitter(emitter.clone());
    }
    let documents_emitter = emitter.clone();
    let plans_emitter = emitter.clone();
    let grants = Grants::new(db.clone(), tenants.clone(), emitter.clone());
    // Kn-dev spec p4/11: the one sandbox of the process and the module-binding runtime on it.
    // Its code is read from slice 01's store; it reads records through the record entry, bound
    // below once that exists.
    let sandbox = core_wasm::Sandbox::start(&wasm)?;
    // Kn-dev spec p6/12 C17: the vendored renderer is the pinned one, or the process does not
    // start; its shape and imports are checked before ready, and it compiles once, in the
    // background (build notes B1).
    core_documents::engine::check_renderer()?;
    let renderers = core_documents::engine::Renderers::new(Arc::clone(&sandbox));
    let module_bindings = extensions::Runtime::new(
        sandbox,
        Arc::new(extensions::code::StoredComponents::new(
            db.clone(),
            Arc::new(core_modules::store::PgBlobs),
            tenants.clone(),
        )),
        settings.clone(),
    );
    // Spec p2/06: the quota catalog feeds the write pipeline's quota stage (8b).
    let quotas = Quotas::new(db.clone(), settings.clone()).with_owned(OwnedCounts::default().with(
        core_modules::api::OwnVersions::RESOURCE,
        Arc::new(core_modules::api::OwnVersions),
    ));
    // Kn-dev spec p9/10: the domains' hooks, routes and jobs share one state.
    let domains = domains::Domains::new(
        db.clone(),
        settings.clone(),
        QuotaMeter::new(quotas.clone()),
        issuer_base.clone(),
        tenants.clone(),
    );
    let domains_emitter = documents_emitter.clone();
    // Kn-dev spec p9/10 R6, R15–R18: the custom hosts' certificates (ACME) and kn-edge's reads.
    let certificates = certificates::Certificates::new(
        certificates::Parts {
            db: db.clone(),
            tenants: tenants.clone(),
            keys: field_keys.clone(),
            emitter: domains_emitter.clone(),
            transport: Arc::new(
                certificates::transport::EgressTransport::new(&outbound.acme_roots, settings.clone())
                    .map_err(BoxError::from)?,
            ),
            edge: Some(verifier.keys()),
            token: internal_token.clone(),
        },
        settings.clone(),
    );
    let hooks = wiring::hooks_with_authorization(
        &registry,
        &settings,
        &grants,
        &authorization,
        Some(module_bindings.clone()),
        Some(&domains),
    )
    .map_err(|problems| problems.join("; "))?;
    let hooks = Arc::new(hooks);
    authorization.bind_hooks(hooks.clone());
    // Kn-dev spec p10/05 R2, R26: the reference data a tenant's formulas read; its decision tables
    // change only in a `ConfigChanged` handler (rule 3), its lookup tables come from the
    // user-collection registry bound below.
    let host_data = host_data::HostRegistry::new(db.clone(), tenants.clone(), settings.clone(), registry.clone());
    authorization.bind_host(Arc::new(host_data.clone()));
    let pipeline = Pipeline::new(registry.clone(), hooks, emitter.clone())
        .with_host_source(Arc::new(host_data.clone()))
        .with_quota(Arc::new(quotas.clone()))
        .with_field_keys(field_keys.clone())
        .with_settings(settings.clone())
        .with_record_lock(core_approvals::record_lock())
        // Kn-dev spec p10/04 R9: the ledger's balance check, registered once here (p10/02 R22).
        .with_group_checks(core_metadata::GroupChecks::new(vec![Arc::new(
            core_metadata::LedgerGroupCheck::new(settings.clone()),
        )]));
    let provisioner = Provisioner::new(
        pipeline.clone(),
        Loader::new(registry.clone(), emitter),
        settings.clone(),
        Arc::new(segments),
    );
    let relay = Arc::new(Relay::new(
        &db,
        outbox.clone(),
        Arc::new(nats.clone()),
        settings::relay(&settings),
    ));
    let audit_relay = Arc::new(Relay::new(
        &db,
        audit_outbox.clone(),
        Arc::new(nats.clone()),
        settings::relay(&settings),
    ));
    let audit_pass = audit::pending::Source::new(db.clone(), settings.clone(), tenants.clone(), audit_metrics.clone());
    let audit_writer = Arc::new(kn_nats::work::Work::new(
        &nats,
        audit_writer::SUBSCRIPTION,
        audit_writer::handler(audit_writer::AuditWriter::new(
            db.clone(),
            tenants.clone(),
            audit_metrics.clone(),
            audit_details.clone(),
            outbox.clone(),
        )),
        settings::work(&settings),
    ));
    // Spec p2/32: the search index, its consumer and its background task.
    let search_indexer =
        core_search::indexer::Indexer::new(registry.catalog().clone(), core_search::metrics::Metrics::global());
    let search_tenants: Arc<dyn core_storage::TenantSource> = Arc::new(collections::Scopes(tenants.clone()));
    let search_consumer = Arc::new(kn_nats::work::Work::new(
        &nats,
        core_search::consumer::SUBSCRIPTION,
        core_search::consumer::handler(core_search::consumer::SearchIndexer::new(
            db.clone(),
            search_tenants.clone(),
            settings.clone(),
            search_indexer.clone(),
        )),
        settings::work(&settings),
    ));
    let search_jobs =
        core_search::jobs::Jobs::new(db.clone(), search_tenants, settings.clone(), search_indexer.clone());
    // Spec p3/01: the scheduler and the job workers; spec p3/04: the retention types, and the job
    // port to kn-notify's internal listener when this install runs one. Spec p3/03: the workers
    // also run the flow engine's step jobs and the `flow.run` job type, on the workers' own queue
    // so a step that enqueues the next wakes them.
    let job_scheduler = core_jobs::engine::scheduler(db.clone(), tenants.clone(), settings.clone());
    let job_queue = core_jobs::engine::queue();
    let collections = core_storage::UserCollections::new(db.clone(), Arc::new(collections::Scopes(tenants.clone())));
    host_data.bind_users(collections.clone());
    // Kn-dev spec p5/17 C3: a request the edge signed joins the edge's trace.
    let trace_keys = verifier.keys();
    let auth = Authenticator::new(verifier, tenants.clone(), db.clone())
        .with_authorization(authorization.clone())
        .with_settings(settings.clone());
    let engine = Engine::new(pipeline.clone(), collections.clone())
        .with_metadata_source(authorization.clone())
        .with_cascade_authority(Arc::new(core_authz::records::BundleCascadeAuthority(
            authorization.clone(),
        )));
    // Kn-dev spec p10/15 R13, R17: core's view of the connected apps (active, `realtime`, budget),
    // changed only by `ConfigChanged` on `connected-apps` (rule 3).
    let app_registry = app_registry::AppRegistry::new(db.clone(), tenants.clone());
    let realtime = realtime::service(
        RecordGate::new(auth.clone(), db.clone())
            .with_apps(Arc::new(app_registry.clone()))
            .with_authorization(authorization.clone(), settings.clone())
            .with_security_preparation(preparation.clone()),
        engine.clone(),
        db.clone(),
        settings.clone(),
        tenants.clone(),
    );
    // Spec p3/14 C8 (c): the webhook flows, changed only by `ConfigChanged` on `flows`.
    let webhook_registry = webhooks::WebhookRegistry::new(db.clone(), tenants.clone());
    let dispatcher = realtime::follow(
        settings::follow_authorization(
            settings::follow_quotas(
                settings::authorization_dispatcher(&settings, &tenants, &collections, &authorization, &realtime),
                &quotas,
            ),
            &authorization,
        ),
        &registry,
        &realtime,
    );
    let dispatcher = webhook_registry.follow(dispatcher);
    // Kn-dev spec p10/16 R21 (b): the inbound connectors, changed only by `ConfigChanged`.
    let connector_registry = connectors::registry::Registry::new(db.clone(), tenants.clone());
    let dispatcher = connectors::runtime::follow(dispatcher, connector_registry.clone());
    let dispatcher = host_data.follow(dispatcher);
    let dispatcher = app_registry.follow(dispatcher);
    // Kn-dev spec p4/11 → Warm-up: after the user-collection registry applied a `tenant-modules`
    // change, the tenant's enabled bindings' code is compiled in the background.
    let dispatcher = extensions::follow(dispatcher, &module_bindings, &collections);
    // Kn-dev spec p4/02 C4: the module signing rings, loaded by the startup task and changed only
    // by `ConfigChanged` on `module-signing-keys`.
    let module_rings = core_modules::signing::Rings::new(db.clone(), field_keys.clone());
    let dispatcher = module_rings.follow(dispatcher);
    // Kn-dev spec p4/06 C20: this replica's open module route streams, checked again after every
    // other handler applied a change (rule 3), with the realtime socket's revocation view.
    let module_streams = module_routes::streams::Streams::new(
        RecordGate::new(auth.clone(), db.clone())
            .with_authorization(authorization.clone(), settings.clone())
            .with_security_preparation(preparation.clone()),
        db.clone(),
        tenants.clone(),
        realtime.revocations().clone(),
    );
    let dispatcher = module_routes::streams::follow(dispatcher, &registry, &module_streams);
    // Kn-dev spec p4/05 C10: the per-install delivery consumers, changed only by `ConfigChanged`
    // on `tenant-modules` (and updated in place on a settings change).
    let module_deliveries = module_deliveries::Supervisor::new(db.clone(), tenants.clone(), nats.clone(), &settings);
    let dispatcher = module_deliveries.follow(dispatcher);
    // Kn-dev spec p6/10 C7: the api tools resolve through the same seam (the system's resolver;
    // a test names a local address). Their policy, not `NeverLocal`, decides an address.
    let api_lookup = module_lookup.clone();
    // Kn-dev spec p4/02 C11, C22: the module call client and its principal-token cache.
    let (module_calls, module_token_invalidations) = match module_signing::calls::client(
        &module_rings,
        &settings,
        &outbound,
        module_lookup,
        &internal_token,
        &nats,
        settings::broadcast(&settings),
    )? {
        Some((calls, task)) => (Some(calls), Some(task)),
        None => (None, None),
    };
    let native_addresses = outbound.native_modules.clone();
    // Kn-dev spec p4/07 C15, C16: the native call client, when this process reaches any native
    // module.
    let native_calls = (!outbound.native_modules.is_empty()).then(|| {
        core_modules::native::NativeClient::new(
            outbound.native_modules.clone(),
            module_rings.clone(),
            settings.clone(),
            core_modules::token::Metrics::global(),
        )
    });
    let admission_token = internal_token.clone();
    let records = RecordsState::new(
        RecordGate::new(auth.clone(), db.clone())
            .with_authorization(authorization.clone(), settings.clone())
            .with_security_preparation(preparation.clone()),
        engine.clone(),
        db.clone(),
        settings.clone(),
        dispatcher.clone(),
    )
    // Spec p3/05 C3, C5: the secret leaves a credential write's body; answers carry the
    // computed attributes.
    .with_extension(vault::CREDENTIALS, Arc::new(vault::Extension))
    // Spec p3/14 C14: a flow's computed `webhookUrl`.
    .with_extension(
        webhooks::FLOWS,
        Arc::new(webhooks::UrlExtension::new(settings.clone(), tenants.clone())),
    )
    // Kn-dev spec p4/04 C20, C31: an install's computed `resolvedSettings` and `health`; p4/05 C17:
    // its `deadLetters`.
    .with_extension(
        core_modules::health_api::EXTENDED,
        Arc::new(core_modules::health_api::InstallAttributes),
    )
    // Kn-dev spec p5/06 C1: a provider's computed `redirectUri`, kn-identity's callback for it.
    .with_extension(
        federation::OIDC_PROVIDERS,
        Arc::new(federation::RedirectUri::new(issuer_base.clone(), tenants.clone())),
    )
    // Kn-dev spec p6/09 C22: a bulk job's `fileName` and `columns`, a result's `recordId` and
    // `errors`, each as its reader may see them.
    .with_extension(bulk_jobs::BULK_JOBS, Arc::new(bulk_jobs::extension::JobsExtension))
    // Kn-dev spec p9/10 R3, R9, R15: a domain's `verification`, `routing` and `certificate`.
    .with_extension(
        domains::DOMAINS,
        Arc::new(domains::extension::DomainAttributes::new(domains.clone())),
    )
    // Kn-dev spec p9/09 R1, R9: an email domain's `verification`.
    .with_extension(
        email_domains::EMAIL_DOMAINS,
        Arc::new(email_domains::extension::EmailDomainAttributes),
    )
    .with_extension(
        bulk_jobs::BULK_JOB_RESULTS,
        Arc::new(bulk_jobs::extension::ResultsExtension),
    )
    // Kn-dev spec p3/12 C1: a single-record read serves the caller's approval state.
    .with_meta(Arc::new(core_approvals::meta::ApprovalMeta));
    // Kn-dev spec p4/11 → Host functions: a capability's record reads go through this entry, as
    // its install's principal.
    module_bindings.bind(records.clone());
    // Kn-dev spec p3/06: the record tools run in their step's transaction, through the record
    // entry the API uses, as the run's actor.
    // Kn-dev spec p4/04 C3: the module host calls installed modules' actions. It is built below,
    // from parts made after the engine, and put in this slot there.
    let module_actions = core_flow_runs::ModuleSlot::new();
    // Kn-dev spec p6/10: the api tools' caller, built below with the vault and kn-egress.
    let api_slot = core_flow_runs::ApiSlot::new();
    // Kn-dev spec p10/16 R25: the connector tool's runtime, built below.
    let connector_slot = core_flow_runs::ConnectorSlot::new();
    // Kn-dev spec p10/12: the flow tool `llm.complete`, set below with the egress client.
    let llm_slot = llm::Slot::new();
    // Kn-dev spec p6/12: the documents routes' state, and the flow tool `document.generate` over it.
    let snapshots_state = data_snapshots::Snapshots::new(records.clone(), documents_emitter.clone());
    // Kn-dev spec p10/06: the calculation engine. A process links its module host's engines here;
    // until a module capability supplies them, every kind's engine is unavailable.
    let action_host = calculations::action_engine::HostSlot::new();
    let calculations_state = calculations::Calculations::new(
        records.clone(),
        documents_emitter.clone(),
        core_jobs::engine::queue(),
        calculations::process_engines(Arc::new(calculations::FirstOf(vec![
            calculations::wasm_engine::WasmEngines::new(
                db.clone(),
                Arc::new(core_modules::store::PgBlobs),
                tenants.clone(),
                Arc::clone(module_bindings.code().sandbox()),
                settings.clone(),
            ) as Arc<dyn calculations::Engines>,
            calculations::action_engine::ActionEngines::new(action_host.clone(), tenants.clone()),
        ]))),
        QuotaMeter::new(quotas.clone()),
    );
    let documents_state = documents::Documents::new(records.clone(), documents_emitter.clone(), Arc::clone(&renderers));
    let flow_engine = core_flow_runs::Engine::new(
        db.clone(),
        settings.clone(),
        job_queue.clone(),
        outbox.clone(),
        calendar_tools::KEYS
            .iter()
            .fold(
                org_lifecycle::tools::with_tools(record_tools::tools(records.clone()), records.clone()),
                |tools, key| tools.with_step(key, calendar_tools::tool(key, settings.clone())),
            )
            .with_step(decision_tools::KEY, decision_tools::tool(settings.clone()))
            .with_step(lookup_tools::KEY, lookup_tools::tool(Arc::new(host_data.clone())))
            .with_step(money_tools::KEY, money_tools::tool(settings.clone()))
            .with_step(
                record_tools::documents::KEY,
                record_tools::documents::tool(documents_state.clone()),
            )
            .with_step(
                snapshot_tools::CAPTURE,
                snapshot_tools::tool(snapshot_tools::CAPTURE, snapshots_state.clone()),
            )
            .with_step(
                snapshot_tools::READ,
                snapshot_tools::tool(snapshot_tools::READ, snapshots_state.clone()),
            )
            .with_step(
                calculation_tools::RUN,
                calculation_tools::tool(calculation_tools::RUN, calculations_state.clone()),
            )
            .with_step(
                calculation_tools::CLOSE,
                calculation_tools::tool(calculation_tools::CLOSE, calculations_state.clone()),
            )
            .with(llm::KEY, Arc::new(llm_slot.clone()))
            .with_modules(module_actions.clone())
            .with_apis(api_slot.clone())
            .with_connectors(connector_slot.clone()),
    );
    // Spec p3/09 C6: events of triggerable entries start event flows on the same queue.
    let flow_events = Arc::new(kn_nats::work::Work::new(
        &nats,
        flow_events::SUBSCRIPTION,
        flow_events::handler(flow_events::FlowEvents::new(
            db.clone(),
            tenants.clone(),
            settings.clone(),
            core_flow_runs::events::EventRuns::new(job_queue.clone()),
        )),
        settings::work(&settings),
    ));
    // Spec p3/07 C3: record changes start record flows on the same queue, their state projected
    // through the record entry as each run's actor.
    let flow_records = Arc::new(kn_nats::work::Work::new(
        &nats,
        flow_records::SUBSCRIPTION,
        flow_records::handler(flow_records::FlowRecords::new(
            db.clone(),
            tenants.clone(),
            settings.clone(),
            records.clone(),
            core_flow_runs::records::RecordRuns::new(job_queue.clone()),
        )),
        settings::work(&settings),
    ));
    // Kn-dev spec p4/05 C6: the module fan-out copies subscribed events to `KN_MODULE_DELIVERIES`.
    let fanout = |source| {
        Arc::new(kn_nats::work::Work::new(
            &nats,
            module_fanout::Source::subscription(source),
            module_fanout::handler(module_fanout::ModuleFanout::new(
                db.clone(),
                tenants.clone(),
                settings.clone(),
                nats.clone(),
                source,
            )),
            settings::work(&settings),
        ))
    };
    let fanout_records = fanout(module_fanout::Source::Records);
    let fanout_events = fanout(module_fanout::Source::Events);
    let flow_run_job = core_flow_runs::FlowRunJob::new(db.clone(), settings.clone(), job_queue.clone());
    let vault_closer = (db.clone(), vault_emitter.clone(), settings.clone());
    let authz_state = AuthzState::new(AuthzParts {
        auth: auth.clone(),
        grants,
        provisioner,
        pipeline: pipeline.clone(),
        db: db.clone(),
        tenants: tenants.clone(),
        settings: settings.clone(),
        dispatcher: dispatcher.clone(),
    })
    .with_authorization(authorization.clone())
    .with_security_preparation(preparation.clone())
    .with_export_snapshot(export.clone(), settings::request_deadline(&settings))
    .with_records(records.clone())
    .with_view_modules(&distribution_module_ids());
    // Spec p3/14: the webhook receiver, its verify-only capability and its run start.
    let webhook_state = webhooks::WebhookState::new(
        auth.clone(),
        settings.clone(),
        webhook_registry,
        vault::webhook::Capability::new(db.clone(), settings.clone(), vault_emitter.clone(), field_keys.clone()),
        core_flow_runs::WebhookStart::new(db.clone(), settings.clone(), core_jobs::engine::queue()),
    );
    // Kn-dev spec p6/10 C6, C7: the api tools' caller, its own guarded client and the read
    // capability `flows.api-operation`.
    let api_egress = Arc::new(
        kn_egress::Egress::new(&outbound.egress_roots)
            .map_err(|e| format!("core's outbound TLS roots: {e}"))?
            .with_lookup(api_lookup),
    );
    let api_reader =
        vault::api_operation::Reader::new(db.clone(), settings.clone(), vault_emitter.clone(), field_keys.clone());
    let api_caller =
        api_calls::caller::Caller::new(db.clone(), settings.clone(), api_egress.clone(), api_reader.clone());
    api_slot.set(Arc::new(api_caller.clone()));
    llm_slot.set(llm::Complete::new(
        db.clone(),
        settings.clone(),
        api_egress.clone(),
        api_reader.clone(),
        llm::calls::Calls::new(db.clone(), records.clone(), outbox.clone(), vault_emitter.clone()),
        QuotaMeter::new(quotas.clone()),
    ));
    // Spec p3/15: the git connector, its queue kind and its drift job type.
    let config_git = config_git::ConfigGit::new(config_git::ConfigGitParts {
        db: db.clone(),
        settings: settings.clone(),
        emitter: vault_emitter.clone(),
        authz: authz_state.clone(),
        records: records.clone(),
        capability: vault::config_git::Capability::new(
            db.clone(),
            vault_emitter.clone(),
            settings.clone(),
            field_keys.clone(),
        ),
        transport: Arc::new(config_git::transport::EgressTransport::new(
            Arc::new(
                kn_egress::Egress::new(&outbound.egress_roots)
                    .map_err(|e| format!("core's outbound TLS roots: {e}"))?,
            ),
            settings.clone(),
        )),
        clock: Arc::new(core_config_git::client::SystemClock),
    });
    // Kn-dev spec p5/06 C4: OIDC Discovery of the tenants' providers, through kn-egress.
    let federation = federation::Federation::new(
        records.clone(),
        job_queue.clone(),
        Arc::new(
            kn_egress::Egress::new(&outbound.egress_roots).map_err(|e| format!("core's outbound TLS roots: {e}"))?,
        ),
    )
    // Kn-dev spec p5/07: the federated-users route, on the tenant write pipeline.
    .with_provisioning(federation::provision::Provisioning::new(
        db.clone(),
        pipeline.clone(),
        tenants.clone(),
        settings.clone(),
        internal_token.clone(),
    ));
    // Spec p4/01: module versions, fetched through kn-egress under core's outbound guard.
    let module_egress = Arc::new(
        kn_egress::Egress::new(&outbound.egress_roots).map_err(|e| format!("core's outbound TLS roots: {e}"))?,
    );
    let module_policy: core_modules::fetch::PolicySource = {
        let settings = settings.clone();
        Arc::new(move || vault::credential_test::policy(&settings.platform()))
    };
    let modules_state = core_modules::api::ModulesState::new(
        records.clone(),
        authz_state.clone(),
        vault_emitter.clone(),
        Arc::new(core_modules::fetch::Fetcher::new(module_egress, module_policy)),
        Arc::new(core_modules::store::PgBlobs),
    )
    // Kn-dev spec p4/03: the install routes and the lifecycle notices, on the workers' queue so an
    // apply that enqueues a notice wakes them.
    .with_installs(core_modules::installs::api::InstallParts::new(
        pipeline.clone(),
        job_queue.clone(),
    ))
    // Kn-dev spec p4/04: what a call to a module needs: the signed client and a tenant's slug.
    .with_invocation(core_modules::api::Invocation {
        calls: module_calls.clone(),
        native: native_calls.clone(),
        tenants: tenants.clone(),
    })
    // Kn-dev spec p4/11 → Install checks: a JavaScript bundle's check is the engine's compile.
    .with_bundle_check(module_bindings.clone())
    // Kn-dev spec p6/08 C16: module quotas consume through the period meter.
    .with_quota_meter(QuotaMeter::new(quotas.clone()));
    // Kn-dev spec p4/07 C9: the port broker's route for system modules, verifying kn-identity's
    // system calls with its own JWKS.
    let internal_calls = internal::InternalCalls::new(
        modules_state.clone(),
        settings.clone(),
        tenants.clone(),
        internal_token.clone(),
        outbound
            .principal_tokens
            .as_ref()
            .map(|tokens| internal::Identity {
                internal_url: tokens.identity_internal_url.clone(),
                issuer_base: tokens.issuer_base.clone(),
            })
            .as_ref(),
        // Kn-dev spec p5/13 C24: the native modules' record routes, on the tenant write pipeline.
        internal::module_records::ModuleRecords::new(
            db.clone(),
            pipeline.clone(),
            tenants.clone(),
            internal_token.clone(),
        ),
    );
    // Kn-dev spec p4/05 C11: the delivery handler of every install's consumer.
    module_deliveries.set_handler(module_deliveries::DeliveryHandler::new(
        db.clone(),
        tenants.clone(),
        settings.clone(),
        records.clone(),
        core_modules::deliveries::Deliveries::new(modules_state.clone()),
    ));
    // Kn-dev spec p4/04 C30: the probe of an open breaker, one queue job per open breaker.
    // Kn-dev spec p10/16: the connector runtime, its signed receiver and its attempt job.
    let connectors_runtime = connectors::runtime::Connectors::new(
        db.clone(),
        settings.clone(),
        tenants.clone(),
        vault_emitter.clone(),
        job_queue.clone(),
        api_caller,
        connectors::oauth2::Minter::new(db.clone(), settings.clone(), api_egress, api_reader, field_keys.clone()),
        modules_state.clone(),
    );
    connector_slot.set(Arc::new(connectors::flow_tool::FlowTool::new(
        connectors_runtime.clone(),
        records.clone(),
    )));
    let connectors_state = connectors::receiver::ConnectorsState::new(
        auth.clone(),
        settings.clone(),
        connector_registry,
        vault::connector_inbound::Capability::new(db.clone(), field_keys.clone()),
        connectors_runtime.clone(),
    );
    let module_probes = core_modules::health::ProbeHandler(core_modules::health::Monitor::new(modules_state.clone()));
    // Kn-dev spec p4/04 C3: the flow engine's `module` tools run through the module host.
    module_actions.set(Arc::new(core_modules::actions::ActionCalls::new(modules_state.clone())));
    action_host.set(modules_state.clone());
    let module_notices =
        core_modules::installs::notices::NoticeHandler::new(modules_state.clone(), module_calls.clone());
    // Kn-dev spec p8/06 R8–R14: the plan routes, the plan gate and the sweep.
    let erasure_state = erasure_jobs::Erasure::new(records.clone());
    let operation_plans = operation_plans::OperationPlans::new(
        auth.clone(),
        db.clone(),
        settings.clone(),
        plans_emitter,
        tenants.clone(),
        internal_token.clone(),
    );
    // Kn-dev spec p10/18 R22, R24, R25: the key hierarchy's jobs, where a key directory is wired.
    let key_types: Vec<(&'static str, Arc<dyn core_jobs::run::TypeHandler>)> = match key_directory.clone() {
        Some(directory) => vec![
            (
                protection::jobs::REWRAP_KEYS,
                protection::jobs::RewrapKeys::new(directory.clone()),
            ),
            (
                protection::jobs::ROTATE_KEYS,
                protection::jobs::RotateKeys::new(directory),
            ),
            (
                protection::jobs::REWRAP_VALUES,
                protection::jobs::RewrapValues::new(db.clone(), field_keys.clone(), registry.catalog().clone()),
            ),
        ],
        None => Vec::new(),
    };
    let job_workers = core_jobs::engine::workers_with(
        db.clone(),
        tenants.clone(),
        settings.clone(),
        job_queue,
        core_jobs::engine::Engines {
            audit_queue: audit_queue.clone(),
            // Kn-dev spec p9/06 R4: an ended step names its run, an ended batch its bulk job.
            work: vec![
                (core_flow_runs::STEP_KIND, "flow-run", "runId"),
                (bulk_jobs::BATCH_KIND, "bulk-job", "jobId"),
            ],
            monthly_quotas: core_settings::quota::monthly_keys(),
            module_jobs: Some(Arc::new(core_modules::jobs::JobCalls::new(modules_state.clone()))),
            types: {
                let mut types: Vec<(&'static str, Arc<dyn core_jobs::run::TypeHandler>)> = vec![
                    (core_flow_runs::JOB_TYPE, Arc::new(flow_run_job)),
                    // Kn-dev spec p10/19 R26, R27, R29: the sealer, the key rotation, whole-block retention.
                    (
                        audit_chain::seal::TYPE,
                        audit_chain::seal::Sealer::new(
                            db.clone(),
                            settings.clone(),
                            field_keys.clone(),
                            outbox.clone(),
                        ),
                    ),
                    (
                        audit_chain::keys::ROTATE_TYPE,
                        audit_chain::keys::Rotation::new(db.clone(), settings.clone(), field_keys.clone()),
                    ),
                    // Kn-dev spec p10/17 R16, R24, R30: the retire at the sunset, the grant expiry and
                    // the tombstone prune.
                    (
                        analytics::jobs::MAINTAIN_TYPE,
                        analytics::jobs::Maintain::new(
                            records.db().clone(),
                            records.settings().clone(),
                            documents_emitter.clone(),
                            records.engine().pipeline().registry_arc(),
                        ),
                    ),
                    // R20: the concurrent cursor index; R34-R38: replica lag, freshness, drift, the
                    // catalog self-check.
                    (
                        analytics::index::INDEX_TYPE,
                        analytics::index::Index::new(
                            records.db().clone(),
                            records.settings().clone(),
                            records.engine().pipeline().registry_arc(),
                        ),
                    ),
                    (
                        analytics::health::HEALTH_TYPE,
                        analytics::health::Health::new(
                            records.db().clone(),
                            records.settings().clone(),
                            documents_emitter.clone(),
                            records.engine().pipeline().registry_arc(),
                            analytics_replica,
                        ),
                    ),
                    (
                        audit_chain::retention::KEY,
                        audit_chain::retention::AuditRetention::new(db.clone(), settings.clone(), audit_queue.clone()),
                    ),
                    (config_git::DRIFT_TYPE, config_git.drift_handler()),
                    // Kn-dev spec p6/09 C15: orphans first, then the sweep.
                    (
                        bulk_jobs::RETENTION_TYPE,
                        bulk_jobs::retention::BulkRetention::new(records.clone()),
                    ),
                    // Kn-dev spec p6/12 C28: old documents and unpruned attempts.
                    (
                        documents::retention::RETENTION_TYPE,
                        documents::retention::DocumentsRetention::new(
                            records.db().clone(),
                            records.settings().clone(),
                            documents_emitter.clone(),
                        ),
                    ),
                    // Kn-dev spec p10/07 R20: snapshots past retainUntil that nothing references.
                    (
                        data_snapshots::retention::RETENTION_TYPE,
                        data_snapshots::retention::SnapshotsRetention::new(
                            records.db().clone(),
                            records.settings().clone(),
                            documents_emitter.clone(),
                        ),
                    ),
                    // Kn-dev spec p10/06 R29: final runs past their retention, and expired inputs.
                    (
                        calculations::retention::RETENTION_TYPE,
                        calculations::retention::CalculationsRetention::new(
                            records.db().clone(),
                            records.settings().clone(),
                        ),
                    ),
                    // Kn-dev spec p10/12 R26: call rows and recordings past llm.calls.keep-days.
                    (
                        llm::retention::RETENTION_TYPE,
                        llm::retention::Retention::new(records.db().clone(), records.settings().clone()),
                    ),
                    // Kn-dev spec p10/16 R19: finished requests past their retention.
                    (
                        connectors::jobs::RETENTION_TYPE,
                        connectors::jobs::Retention::new(db.clone()),
                    ),
                    // Kn-dev spec p8/06 R14: lapsed plans, per tenant.
                    (
                        operation_plans::SWEEP_TYPE,
                        operation_plans::sweep::Sweep::new(operation_plans.clone()),
                    ),
                    // Kn-dev spec p10/08 R8, R20, R25: retention, and the erasure requests' plan and run.
                    (
                        erasure_jobs::RETENTION_TYPE,
                        erasure_state.of(erasure_jobs::RETENTION_TYPE),
                    ),
                    (erasure_jobs::PLAN_TYPE, erasure_state.of(erasure_jobs::PLAN_TYPE)),
                    (erasure_jobs::EXECUTE_TYPE, erasure_state.of(erasure_jobs::EXECUTE_TYPE)),
                    // Kn-dev spec p9/12 R37: unconfirmed exports cancelled, expired ones erased.
                    (
                        org_lifecycle::erase::EXPIRY_TYPE,
                        org_lifecycle::erase::ExportExpiry::new(records.clone()),
                    ),
                    // Kn-dev spec p9/10 R12–R14: due checks, expiry and reconcile, per tenant.
                    (
                        domains::jobs::CHECKS_TYPE,
                        domains::jobs::DomainChecks::new(domains.clone(), domains_emitter.clone()),
                    ),
                    // Kn-dev spec p9/10 R15, R16: issue and renew, per tenant; R6: revocations.
                    (
                        certificates::CERTIFICATES_TYPE,
                        Arc::new(certificates::jobs::Issue(certificates.clone())),
                    ),
                    (
                        certificates::REVOCATION_TYPE,
                        Arc::new(certificates::jobs::Revoke(certificates.clone())),
                    ),
                ];
                types.extend(key_types);
                types
            },
            handlers: vec![
                (core_flow_runs::STEP_KIND, Arc::new(flow_engine.clone())),
                // Kn-dev spec p10/20 R24: a calendar edit moves the schedules that follow it.
                (
                    core_jobs::calendar_rescan::RESCAN_KIND,
                    Arc::new(core_jobs::calendar_rescan::Rescan::new(db.clone(), settings.clone())),
                ),
                // Kn-dev spec p9/12 R17: a suspended subtree's unfinished work, in batches.
                (
                    core_org_tree::node_events::END_WORK_KIND,
                    Arc::new(org_lifecycle::end_work::EndWork::new(
                        records.clone(),
                        flow_engine.clone(),
                    )),
                ),
                // Kn-dev spec p9/12 R40–R51: a confirmed offboarding's purge, step by step.
                (
                    org_lifecycle::purge::KIND,
                    Arc::new(org_lifecycle::purge::Purge::new(records.clone(), flow_engine)),
                ),
                // Kn-dev spec p9/12 R30: an offboarding's export (not built yet: the job ends).
                (
                    org_lifecycle::offboardings::EXPORT_KIND,
                    Arc::new(org_lifecycle::export::Export::new(records.clone())),
                ),
                // Kn-dev spec p10/19 R34, R36: the audit chain's verification and export.
                (
                    audit_chain::verify_job::KIND,
                    Arc::new(audit_chain::verify_job::Verification::new(records.clone())),
                ),
                (
                    audit_chain::export::KIND,
                    Arc::new(audit_chain::export::Export::new(records.clone())),
                ),
                (config_git::PUSH_KIND, config_git.push_handler()),
                // Kn-dev spec p10/16 R14, R15: attempts, polls, expiry and a double's callback.
                (
                    connectors::ATTEMPT_KIND,
                    Arc::new(connectors::jobs::Attempts(connectors_runtime.clone())),
                ),
                (core_modules::installs::NOTICE_KIND, Arc::new(module_notices)),
                (core_modules::health::PROBE_KIND, Arc::new(module_probes)),
                (federation::DISCOVERY_KIND, federation.handler()),
                // Kn-dev spec p9/02 C7: a suspended subtree's PATs, in batches.
                (
                    core_org_tree::node_events::PAT_REVOKE_KIND,
                    Arc::new(core_org_tree::node_events::PatRevoke::new(
                        records.db().clone(),
                        documents_emitter.clone(),
                    )),
                ),
                // Kn-dev spec p6/09 C9–C11: one batch of a bulk job per queue job.
                (
                    bulk_jobs::BATCH_KIND,
                    bulk_jobs::batch::BatchHandler::new(records.clone(), core_jobs::engine::queue()),
                ),
                // Kn-dev spec p10/06 R15-R18: a calculation run's plan and its chunks.
                (
                    calculations::PLAN_KIND,
                    calculations::plan::PlanHandler::new(calculations_state.clone()),
                ),
                (
                    calculations::CHUNK_KIND,
                    calculations::chunk::ChunkHandler::new(calculations_state.clone()),
                ),
                (
                    calculations::PURGE_KIND,
                    calculations::purge::PurgeHandler::new(calculations_state.clone()),
                ),
                // Kn-dev spec p6/03: the sandbox runs.
                (
                    core_authz::sandboxes::PROVISION_KIND,
                    Arc::new(core_authz::sandboxes::SandboxRuns::new(authz_state.clone())),
                ),
                (
                    core_authz::sandboxes::ARCHIVE_KIND,
                    Arc::new(core_authz::sandboxes::SandboxRuns::new(authz_state.clone())),
                ),
                // Kn-dev spec p9/10 R15: a just-activated custom host's first certificate.
                (
                    certificates::ACTIVATED_KIND,
                    Arc::new(certificates::jobs::Activated(certificates.clone())),
                ),
                // Kn-dev spec p9/10 R12: a takeover's loser lapses in its own tenant.
                (
                    domains::jobs::RELEASED_KIND,
                    domains::jobs::Released::new(domains.clone(), domains_emitter.clone()),
                ),
            ],
        },
    );
    let git_windows = (db.clone(), vault_emitter.clone(), tenants.clone());
    let module_signing = module_signing::state(
        module_rings.clone(),
        authz_state.clone(),
        db.clone(),
        vault_emitter.clone(),
        settings.clone(),
        internal_token.clone(),
    )
    .with_calls(module_calls.clone());
    let module_rotation = module_signing::rotation_task(
        module_rings.clone(),
        vault_emitter.clone(),
        settings.clone(),
        module_signing::Metrics::global(),
    );
    // Spec p3/05 stage C: tests, platform credentials and the read capability.
    let vault_state = vault::VaultState::new(vault::VaultParts {
        records: records.clone(),
        authz: authz_state.clone(),
        db: db.clone(),
        settings: settings.clone(),
        emitter: vault_emitter,
        keys: field_keys.clone(),
        outbound,
        token: internal_token.clone(),
        native: native_calls.clone(),
        tenants: tenants.clone(),
    })?;
    // Kn-dev spec p4/06 C13: the module route proxy.
    let module_route_proxy = module_routes::ModuleRoutes::new(
        RecordGate::new(auth.clone(), db.clone())
            .with_authorization(authorization.clone(), settings.clone())
            .with_security_preparation(preparation.clone()),
        db.clone(),
        settings.clone(),
        module_calls,
        module_streams.clone(),
    )
    .with_admission(modules_state.clone())
    .with_native(native_calls.clone());
    let observed_routes = module_route_proxy.clone();
    let module_streams_task = module_streams.task(nats.clone(), settings::broadcast(&settings));
    let bulk_jobs_state = bulk_jobs::BulkJobs::new(records.clone());
    let domains_records = records.clone();
    let state = routes::CoreState::new(
        LayersState::new(
            settings::layers(&db, &tenants),
            settings::request_deadline(&settings),
            internal_token.clone(),
        ),
        ApiState::new(
            SettingsService::new(db.clone(), settings.clone(), pipeline.clone(), dispatcher.clone()),
            Arc::new(auth.clone()),
        )
        .with_quotas(quotas.clone())
        .with_tenants(Arc::new(tenants.clone())),
        QuotaUsageState::new(
            db.clone(),
            QuotaMeter::new(quotas.clone()),
            Arc::new(tenants.clone()),
            settings::request_deadline(&settings),
            internal_token.clone(),
        ),
        authz_state.clone(),
        InternalState::new(db.clone(), internal_token.clone())
            .with_templates(registry.clone())
            .with_authorization(authorization.clone())
            .with_settings(settings.clone()),
        edge::internal::EdgeState::new(db.clone(), internal_token.clone()).with_authorization(authorization.clone()),
        audit::AuditState {
            db: db.clone(),
            token: internal_token.clone(),
            settings: settings.clone(),
            tenants: tenants.clone(),
            queue: audit_queue.clone(),
            metrics: audit_metrics,
            details: audit_details,
        },
        records,
        realtime.clone(),
        admission::routes::AdmissionState::new(db.clone(), Arc::new(tenants.clone()), admission_token),
        core_search::api::SearchState::new(
            RecordGate::new(auth.clone(), db.clone())
                .with_authorization(authorization.clone(), settings.clone())
                .with_security_preparation(preparation.clone()),
            engine.clone(),
            db.clone(),
            settings.clone(),
            search_indexer,
        ),
        vault_state,
        webhook_state,
        config_git,
        modules_state,
        module_signing,
        module_route_proxy,
        internal_calls,
        connected_apps::AppsState::new(db.clone(), registry.clone(), tenants.clone(), internal_token.clone()),
        federation,
        bulk_jobs_state,
        documents_state,
        snapshots_state,
        calculations_state.clone(),
        operation_plans,
        domains::api::DomainsState {
            domains: domains.clone(),
            records: domains_records,
            emitter: domains_emitter.clone(),
            settings: settings.clone(),
            token: internal_token.clone(),
        },
        certificates,
        connectors_state,
        protection::api::DataKeysState::new(
            authz_state.clone(),
            settings.clone(),
            key_directory.clone(),
            db.clone(),
            Arc::new(registry.catalog().clone()),
            field_keys.clone(),
        ),
    );
    let package_hash = registry.package().hash.clone();
    let body_limit = settings::body_limit(&settings, &tenants);
    let (settings_load, settings_events) = settings::tasks_with_authorization(
        nats.clone(),
        settings.clone(),
        tenants,
        collections,
        quotas,
        dispatcher,
        Some(settings::AuthorizationStartup {
            authorization: authorization.clone(),
            relay: relay.clone(),
            realtime: realtime.clone(),
        }),
    );
    let (realtime_startup, realtime_background) = realtime.tasks(nats.clone(), settings::broadcast(&settings));
    let fallback_settings = settings.clone();
    let too_large_settings = settings.clone();
    let routes = routes::routes(state, settings.clone(), auth);
    let mut service = Service::new(SERVICE_NAME, routes)
        .trust_trace_context(trace_keys)
        .fallback(
            move |id: kn_service::RequestId, head: core_settings::api::RequestHead| {
                core_api::routes::not_found(fallback_settings.clone(), id, head)
            },
        )
        .body_limit(body_limit)
        .payload_too_large(
            move |id: kn_service::RequestId,
                  head: core_settings::api::RequestHead,
                  too_large: kn_service::PayloadTooLarge| {
                let settings = too_large_settings.clone();
                async move {
                    // Spec p3/14 C11: the receiver answers its own problem document.
                    if webhooks::is_hook_path(head.uri.path()) {
                        return webhooks::too_large();
                    }
                    // Kn-dev spec p10/16 R21: so does the connectors' receiver.
                    if connectors::receiver::is_event_path(head.uri.path()) {
                        return connectors::receiver::too_large();
                    }
                    core_api::routes::payload_too_large(settings, id, head, too_large).await
                }
            },
        )
        .timings(settings::timings(&settings))
        .startup_task(startup::schema_check(db.clone(), migrate_command))
        .startup_task(startup::package_check(db.clone(), package_hash, migrate_command))
        // Kn-dev spec p8/09 R1a: not ready while a user collection takes a system name.
        .startup_task(collections::system_names_check(
            db.clone(),
            collections::system_names(&registry),
            migrate_command,
        ))
        .startup_task(module_seed::seed_check(db.clone(), migrate_command, native_addresses))
        .startup_task(startup::outbox_partitions(db.clone(), outbox))
        .startup_task(startup::audit_outbox_partitions(db.clone(), audit_outbox))
        .startup_task(startup::stream_check(nats.clone(), migrate_command))
        .startup_task(startup::delivery_stream_check(nats.clone(), migrate_command))
        .startup_task(module_deliveries.startup())
        .startup_task(startup::audit_stream_check(nats.clone(), migrate_command))
        .startup_task(settings_load)
        .startup_task(module_signing::startup(module_rings))
        .background_task(module_rotation)
        .background_task(key_task(
            key_directory,
            field_keys.clone(),
            nats.clone(),
            settings.clone(),
        ))
        .background_task(BackgroundTask::critical(OUTBOX_RELAY, move |cancel| {
            let relay = relay.clone();
            async move { relay.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::restartable(admission::recovery::LABEL, {
            let db = db.clone();
            move |cancel| {
                let db = db.clone();
                async move {
                    admission::recovery::run(db, cancel).await;
                    Ok(())
                }
            }
        }))
        .background_task(BackgroundTask::critical(audit::AUDIT_RELAY, {
            let relay = audit_relay.clone();
            move |cancel| {
                let relay = relay.clone();
                async move { relay.run(cancel).await.map_err(BoxError::from) }
            }
        }))
        .background_task(BackgroundTask::critical(audit::AUDIT_WRITER, move |cancel| {
            let writer = audit_writer.clone();
            async move { writer.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::critical(flow_events::LABEL, move |cancel| {
            let consumer = flow_events.clone();
            async move { consumer.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::critical(flow_records::LABEL, move |cancel| {
            let consumer = flow_records.clone();
            async move { consumer.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::critical(module_fanout::RECORDS_LABEL, move |cancel| {
            let consumer = fanout_records.clone();
            async move { consumer.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::critical(module_fanout::EVENTS_LABEL, move |cancel| {
            let consumer = fanout_events.clone();
            async move { consumer.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::critical(module_deliveries::LABEL, move |cancel| {
            let supervisor = module_deliveries.clone();
            async move { supervisor.run(cancel).await }
        }))
        .background_task(BackgroundTask::critical(core_search::consumer::LABEL, move |cancel| {
            let consumer = search_consumer.clone();
            async move { consumer.run(cancel).await.map_err(BoxError::from) }
        }))
        .background_task(BackgroundTask::restartable(core_search::jobs::LABEL, move |cancel| {
            let jobs = search_jobs.clone();
            async move {
                jobs.run(cancel).await;
                Ok(())
            }
        }))
        .startup_task(startup::search_database_settings(db.clone()))
        .startup_task(startup::document_renderer())
        .background_task(BackgroundTask::restartable(startup::RENDERER_WARM_UP, move |cancel| {
            let renderers = Arc::clone(&renderers);
            async move {
                // A shutdown during the compile ends the task at once: the compile thread is the
                // sandbox's own and ends with the process, so the drain never waits for it.
                if warm_renderer {
                    tokio::select! {
                        warmed = renderers.warm() => {
                            warmed.map_err(BoxError::from)?;
                        }
                        () = cancel.cancelled() => return Ok(()),
                    }
                }
                cancel.cancelled().await;
                Ok(())
            }
        }))
        .background_task(BackgroundTask::restartable(
            core_jobs::engine::SCHEDULER_LABEL,
            move |cancel| {
                let scheduler = job_scheduler.clone();
                async move {
                    scheduler.run(cancel).await;
                    Ok(())
                }
            },
        ))
        .background_task(BackgroundTask::restartable(
            core_jobs::engine::WORKERS_LABEL,
            move |cancel| {
                let workers = job_workers.clone();
                async move {
                    workers.run(cancel).await;
                    Ok(())
                }
            },
        ))
        // Spec p3/05 C19: closes the capability reads' audit windows past their deadline.
        .background_task(BackgroundTask::restartable(vault::capability::CLOSER, move |cancel| {
            let (db, emitter, settings) = vault_closer.clone();
            async move {
                vault::capability::close_windows(db, emitter, settings, cancel).await;
                Ok(())
            }
        }))
        // Spec p3/15 C12: the same for the tenant credentials `config.git` reads.
        .background_task(BackgroundTask::restartable(vault::config_git::CLOSER, move |cancel| {
            let (db, emitter, tenants) = git_windows.clone();
            async move {
                vault::config_git::close_windows(db, emitter, tenants, cancel).await;
                Ok(())
            }
        }))
        .background_task(BackgroundTask::critical(audit::PENDING_PASS, {
            let db = db.clone();
            let probe_nats = nats.clone();
            let probe_settings = settings::relay(&settings);
            move |cancel| {
                let (db, queue, source) = (db.clone(), audit_queue.clone(), audit_pass.clone());
                let probe = Relay::new(
                    &db,
                    queue.outbox().clone(),
                    Arc::new(probe_nats.clone()),
                    probe_settings.clone(),
                );
                async move {
                    audit::pending::run(db, queue, probe, source, cancel).await;
                    Ok(())
                }
            }
        }))
        .before_ready_task(settings_events)
        .health_check(lifecycle::nats_health(nats.clone()));
    for task in realtime_startup {
        service = service.startup_task(task);
    }
    for task in realtime_background {
        service = service.background_task(task);
    }
    if let Some(task) = module_token_invalidations {
        service = service.background_task(task);
    }
    service = service.background_task(module_streams_task);
    for step in lifecycle::shutdown_steps(db, nats) {
        service = service.shutdown_step(step);
    }
    Ok((
        service,
        Observed {
            authorization,
            module_routes: observed_routes,
        },
    ))
}

/// The key hierarchy's supervised task (spec p10/18 R16, R19, R23), or a task that ends at once
/// in a service with no key directory.
fn key_task(
    directory: Option<Arc<protection::keys::DbDirectory>>,
    keys: Arc<core_protection::FieldKeys>,
    nats: Nats,
    settings: Settings,
) -> BackgroundTask {
    BackgroundTask::restartable(protection::background::LABEL, move |cancel| {
        let (directory, keys, nats, settings) = (directory.clone(), keys.clone(), nats.clone(), settings.clone());
        async move {
            match directory {
                Some(directory) => {
                    protection::background::run(nats, settings::broadcast(&settings), keys, directory, cancel).await
                }
                None => {
                    cancel.cancelled().await;
                    Ok(())
                }
            }
        }
    })
}
