//! Test support: migrated test databases and the core process on a loopback port.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use core_authz::Grants;
use core_outbox::Emitter;
use kn_outbox::Outbox;
use kn_service::assertion::Verifier;
use kn_service::assertion::testing::TestSigner;
use uuid::Uuid;

use crate::streams::STREAMS;
use kn_config::Nats as NatsConfig;
use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions};
use kn_nats::testing::{NatsServer, SharedNats};
use kn_nats::{Nats, NatsOptions, StreamDecl};
use kn_service::{Exit, Process, Readiness, SignalSender, Signals, Timings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// Runs core's migrate job (`kn-core migrate` without the process around it, and without the
/// NATS step) on `tdb`.
pub(crate) async fn migrate(tdb: &TestDatabase) {
    let sets = [crate::schema::migrations()];
    let steps = crate::migrate::database_steps(crate::tenancy::CoreSegments::new(None));
    if let Err(e) = kn_db::migrate::run(&tdb.database(), &sets, &steps, &DbOptions::default()).await {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    let mut admin = tdb.admin().await;
    // Once per database: a test that runs the job again keeps the fixtures it has.
    let installed: bool = sqlx::query_scalar("SELECT to_regnamespace('kn_test') IS NOT NULL")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    if installed {
        return;
    }
    if let Err(e) = sqlx::raw_sql(TEST_ROOT_ASSIGNMENT_IDS).execute(&mut admin).await {
        panic!("the test assignment fixtures: {e}");
    }
}

/// Test databases only (kn-dev spec p9/02): the default root assignment ids and the fixtures'
/// `kn_test.root_profile` (see the file).
const TEST_ROOT_ASSIGNMENT_IDS: &str = include_str!("testing/assignments.sql");

/// A template fingerprint's extra text for `name`: the crate version, the hash of
/// [`TEST_ROOT_ASSIGNMENT_IDS`], which every template carries, and the hash of this process's
/// distribution set ([`distribution_digest`]), so a change to either is a new template.
///
/// [`migrate`]'s `load-core-metadata-package` installs the set's package graph and records its
/// hash, so a template built by a process that loaded kn-notify (or another module) differs from
/// one built with the compiled index alone. With the set in the fingerprint, each set has its own
/// template, and none depends on which test built it first. Load the set before this call.
pub(crate) fn template_extra(name: &str) -> String {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::hash::DefaultHasher::new();
    TEST_ROOT_ASSIGNMENT_IDS.hash(&mut hasher);
    format!(
        "{}+fixtures-{:016x}+modules-{}{name}",
        env!("CARGO_PKG_VERSION"),
        hasher.finish(),
        distribution_digest()
    )
}

/// The hash of this process's distribution set (`core_modules::seed::distribution`: the compiled
/// index, or what the test [`load`](core_modules::seed::load)ed): each module's id and the
/// SHA-256 of each of its files, in set order.
fn distribution_digest() -> String {
    use std::hash::{Hash as _, Hasher as _};
    let set =
        core_modules::seed::distribution().unwrap_or_else(|problems| panic!("the distribution set: {problems:?}"));
    let mut hasher = std::hash::DefaultHasher::new();
    for module in set {
        module.id.hash(&mut hasher);
        for file in &module.files {
            file.sha256.hash(&mut hasher);
        }
    }
    format!("{:016x}", hasher.finish())
}

/// `claims` with the default binding (`nid`, `aid`) of their `sub` in `tid` added when they have a
/// subject and no `nid`, as [`Running::assertion`] signs them (kn-dev spec p9/02 R26).
pub(crate) fn bound(mut claims: serde_json::Value) -> serde_json::Value {
    if let Some(object) = claims.as_object_mut()
        && !object.contains_key("nid")
        && let Some(subject) = object
            .get("sub")
            .and_then(|v| v.as_str())
            .and_then(|v| crate::testing::parse_any(v).ok())
        && let Some(tenant) = object
            .get("tid")
            .and_then(|v| v.as_str())
            .and_then(|v| crate::testing::parse_any(v).ok())
    {
        let binding = kn_service::assertion::testing::default_binding(tenant, subject);
        object.insert("nid".to_owned(), serde_json::json!(binding.node.to_string()));
        object.insert("aid".to_owned(), serde_json::json!(binding.assignment.to_string()));
    }
    claims
}

/// A `sqlx::test` database with the role contract, migrated to head: a copy of one template
/// per Postgres server and distribution set ([`template_extra`]), migrated once by the first test
/// (kn-sdk-rust `kn_db::testing`). A test that loads a set calls it after the load.
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let sets = [crate::schema::migrations()];
    let extra = template_extra("");
    let fingerprint = kn_db::testing::migrations_fingerprint(&sets, &extra);
    TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| migrate(tdb).await).await
}

/// [`migrated`], with `build` run once more on the template: every test that passes `name` gets a
/// copy of what `build` left, so a fixture's tenants are provisioned once per Postgres server and
/// not once per test.
///
/// `name` is part of the template's fingerprint, and `build`'s code is not: on a server that
/// outlives a change to `build` or to provisioning (never CI's), start a new one
/// (`scripts/test-db.sh up`). `build` runs before a test's own settings, so a test about
/// provisioning itself provisions in the test.
pub(crate) async fn migrated_with<B>(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    name: &str,
    build: B,
) -> TestDatabase
where
    B: AsyncFnOnce(&TestDatabase),
{
    let sets = [crate::schema::migrations()];
    let fingerprint = kn_db::testing::migrations_fingerprint(&sets, &template_extra(&format!("\n{name}")));
    TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| {
        migrate(tdb).await;
        build(tdb).await;
    })
    .await
}

/// The tenant `slug` of a [`migrated_with`] copy and its user `email`: their ids.
pub(crate) async fn tenant_and_user(tdb: &TestDatabase, slug: &str, email: &str) -> (kn_db::TenantId, Uuid) {
    let mut admin = tdb.admin().await;
    let (tenant, user): (Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, u.id FROM tenant t JOIN platform_user u ON u.tenant_id = t.id WHERE t.slug = $1 AND u.email = $2",
    )
    .bind(slug)
    .bind(email)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    (kn_db::TenantId::from_uuid(tenant).unwrap(), user)
}

/// The NATS server behind a test: a leased account of the per-host shared server, or a container
/// of the test's own. Only a private one can be stopped, killed or restarted, and only a private
/// one's monitor answers for this test alone.
pub(crate) enum NatsHost {
    Shared(SharedNats),
    Private(NatsServer),
}

impl NatsHost {
    pub(crate) fn config(&self) -> NatsConfig {
        match self {
            Self::Shared(shared) => shared.config(),
            Self::Private(server) => server.config(),
        }
    }

    pub(crate) fn url(&self) -> String {
        match self {
            Self::Shared(shared) => shared.url(),
            Self::Private(server) => server.url(),
        }
    }

    /// The private server, for a test that stops, kills or restarts it, or reads its monitor.
    pub(crate) fn private(&self) -> &NatsServer {
        match self {
            Self::Private(server) => server,
            Self::Shared(_) => panic!("this test needs a private NATS server (`private_nats`)"),
        }
    }
}

/// A NATS account with the core streams and buckets provisioned (as `migrate` leaves it), and a
/// connection. The account is emptied at the lease, so nothing leaks between tests.
pub(crate) async fn nats() -> (NatsHost, Nats) {
    let (server, nats) = bare_nats().await;
    provision_core(&nats).await;
    (server, nats)
}

/// Like [`nats`], on a server of the test's own, for a test that stops, kills or restarts it, or
/// that reads the server-wide monitor.
pub(crate) async fn private_nats() -> (NatsHost, Nats) {
    let (server, nats) = private_bare_nats().await;
    provision_core(&nats).await;
    (server, nats)
}

/// Provisioning attempts before a test gives up. Every step is idempotent, as `migrate`'s is.
/// On a busy shared server (up to 128 tests creating file streams at once) one JetStream request
/// can outlast the 5 s request timeout: the stream is then usually made, and the next attempt
/// finds it.
const PROVISION_ATTEMPTS: u32 = 3;

async fn provision_core(nats: &Nats) {
    let mut attempt = 1;
    loop {
        match try_provision_core(nats).await {
            Ok(()) => return,
            Err(e) if attempt < PROVISION_ATTEMPTS && e.contains("timed out") => {
                attempt += 1;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Err(e) => panic!("{e} (attempt {attempt} of {PROVISION_ATTEMPTS})"),
        }
    }
}

async fn try_provision_core(nats: &Nats) -> Result<(), String> {
    kn_nats::streams::provision(nats, &STREAMS, StreamDecl::defaults)
        .await
        .map_err(|e| format!("provision the core streams: {e}"))?;
    kn_nats::buckets::provision(nats, &kn_nats::buckets::CORE_BUCKETS)
        .await
        .map_err(|e| format!("provision the core buckets: {e}"))?;
    kn_nats::streams::audit::provision(nats, 64 << 20, Duration::from_secs(120))
        .await
        .map_err(|e| format!("provision KN_AUDIT: {e}"))?;
    // Kn-dev spec p4/05 C9: the module delivery stream.
    kn_nats::streams::deliveries::provision(nats, kn_nats::streams::KN_MODULE_DELIVERIES.defaults())
        .await
        .map_err(|e| format!("provision KN_MODULE_DELIVERIES: {e}"))?;
    Ok(())
}

/// An emitter on `db` whose audit queue's partitions are loaded, as `service()` builds one.
pub(crate) async fn emitter_on(db: &Db) -> Emitter {
    Emitter::new(Outbox::connect(db).await.unwrap(), || None)
        .with_audit(audit_queue_on(db).await)
        .with_writer_bindings(std::sync::Arc::new(core_org_tree::hop::Writers))
}

/// Core's audit queue on `db`, its partitions loaded.
pub(crate) async fn audit_queue_on(db: &Db) -> kn_audit::AuditQueue {
    let outbox = crate::audit::outbox();
    if let Err(e) = outbox.load(db).await {
        panic!("load the audit partitions: {e}");
    }
    crate::audit::queue(outbox)
}

/// A NATS account without streams, and a connection named after the binary.
pub(crate) async fn bare_nats() -> (NatsHost, Nats) {
    let shared = SharedNats::acquire().await;
    let nats = connect(&shared.config()).await;
    (NatsHost::Shared(shared), nats)
}

/// Like [`bare_nats`], on a server of the test's own.
pub(crate) async fn private_bare_nats() -> (NatsHost, Nats) {
    let server = NatsServer::start();
    let nats = connect(&server.config()).await;
    (NatsHost::Private(server), nats)
}

async fn connect(config: &NatsConfig) -> Nats {
    let nats = match Nats::connect(config, crate::BUILD.name, NatsOptions::default()) {
        Ok(nats) => nats,
        Err(e) => panic!("connect to NATS: {e}"),
    };
    if let Err(e) = nats.wait_connected(Duration::from_secs(10)).await {
        panic!("connect to NATS: {e}");
    }
    nats
}

/// kn-notify's version, from kn-protocol's `modules/kn-notify/` (`kn-core/modules`): kn-notify
/// registers its own version (kn-dev spec p4/07 C27), so core's seed has none.
pub(crate) fn kn_notify() -> core_modules::seed::SeedModule {
    core_modules::seed::check(
        "kn-notify",
        bytes::Bytes::from_static(include_bytes!("../../../modules/kn-notify/kn-module.json")),
        bytes::Bytes::from_static(include_bytes!("../../../modules/kn-notify/kn-package.json")),
    )
    .unwrap_or_else(|problems| panic!("kn-notify's fixture: {problems:?}"))
}

/// A stack with kn-notify: its migrate step registers [`kn_notify`] (`seed-notify-module`, through
/// [`crate::module_seed::seed`]: its platform content, its version, and the set installed into every
/// tenant), and this process then loads the distribution set as serve does. Call it before
/// anything reads distribution content (the registry, the credential types, the edge routes).
pub(crate) async fn with_kn_notify(db: &Db) {
    load_kn_notify();
    register_kn_notify(db).await;
}

/// The database half of [`with_kn_notify`]: kn-notify's migrate step.
pub(crate) async fn register_kn_notify(db: &Db) {
    let module = kn_notify();
    let mut items = Vec::new();
    if let Err(problems) = crate::module_seed::seed(db, &["kn-notify"], std::slice::from_ref(&module), &mut items).await
    {
        panic!("register kn-notify: {problems:?}");
    }
}

/// The process half of [`with_kn_notify`]: this process's distribution set is core's index and
/// [`kn_notify`], as serve loads it once kn-notify registered. Before anything reads the set.
pub(crate) fn load_kn_notify() {
    if let Err(problems) = core_modules::seed::load(&[kn_notify()]) {
        panic!("load the distribution set: {problems:?}");
    }
}

/// The generic platform module of kn-dev spec p5/17 C20–C22's tests (no kn-core source names a
/// real one): tier `platform`, no capability (only routes, so all are native), two `required`
/// `http` routes (`reports`, `GET /reports/**`, and `notes`, `POST /notes`, both behind
/// [`PLATFORM_MODULE_PERMISSION`]), its package content for every tenant (a permission granted to
/// the System Administrator, and a `ui-views`, `ui-routes`, `ui-messages` and
/// `ui-setup-categories` row). It ships no UI code (spec p4/16).
pub(crate) fn platform_module() -> core_modules::seed::SeedModule {
    use serde_json::json;
    let id = PLATFORM_MODULE;
    let records = |collection: &str, rows: serde_json::Value| {
        json!({ "path": format!("records/{collection}.json"),
            "content": json!({ "collection": collection, "records": rows }).to_string() })
    };
    let routes = json!({ "formatVersion": 1, "routes": [
        { "key": "reports", "path": "/reports/**", "methods": ["GET"], "auth": "required",
          "permission": PLATFORM_MODULE_PERMISSION, "kind": "http" },
        { "key": "notes", "path": "/notes", "methods": ["POST"], "auth": "required",
          "permission": PLATFORM_MODULE_PERMISSION, "kind": "http" },
    ]});
    let files = vec![
        json!({ "path": "package.json",
            "content": json!({ "formatVersion": 1, "id": id, "settingNamespaces": [] }).to_string() }),
        json!({ "path": "module-routes.json", "content": routes.to_string() }),
        records(
            "permissions",
            json!([{ "name": PLATFORM_MODULE_PERMISSION, "displayName": "View insights",
            "description": "Read the insights pages", "category": "Insights", "sortOrder": 10,
            "setupGrade": true, "platformOnly": false, "dataActions": [] }]),
        ),
        records(
            "profile-system-permissions",
            json!([{ "profileId": "System Administrator",
            "permissionName": PLATFORM_MODULE_PERMISSION }]),
        ),
        records(
            "ui-setup-categories",
            json!([{ "name": "insights", "displayName": "Insights",
            "description": "What the platform observed", "icon": "chart-column", "group": "core", "sortOrder": 90 }]),
        ),
        records(
            "ui-messages",
            json!([{ "key": "module.acme-insights.title", "locale": "en",
            "area": "setup", "text": "Insights" }]),
        ),
        records(
            "ui-views",
            json!([{ "name": "acme-insights.overview", "displayName": "Insights",
            "description": "The insights overview", "active": true, "published": true, "area": "setup",
            "definition": { "schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [
                { "kind": "component", "id": "heading", "type": "kn.page-header", "componentVersion": "1.1.0",
                  "props": { "title": { "$message": "module.acme-insights.title" } }, "slots": {}, "events": {} } ] } }]),
        ),
        records(
            "ui-routes",
            json!([{ "name": "acme-insights.overview", "path": "/m/acme-insights/overview",
            "area": "setup", "chrome": "setup", "target": { "kind": "view", "ref": "acme-insights.overview" },
            "title": "Insights", "description": "The insights overview", "icon": "chart-column",
            "permissions": [PLATFORM_MODULE_PERMISSION, "VIEW_SETUP"], "setupCategory": "insights",
            "sortOrder": 10, "enabled": true }]),
        ),
    ];
    let package = serde_json::to_vec(&json!({ "formatVersion": 1, "files": files })).unwrap_or_default();
    let manifest = serde_json::to_vec(&json!({
        "protocolVersion": 2, "id": id, "version": "1.0.0", "name": "Insights", "tier": "platform",
        "package": { "path": core_modules::seed::PACKAGE_FILE, "sha256": core_modules::sha256_hex(&package) },
    }))
    .unwrap_or_default();
    core_modules::seed::check(id, bytes::Bytes::from(manifest), bytes::Bytes::from(package))
        .unwrap_or_else(|problems| panic!("the platform module fixture: {problems:?}"))
}

/// [`platform_module`]'s id.
pub(crate) const PLATFORM_MODULE: &str = "acme-insights";
/// The permission its routes need.
pub(crate) const PLATFORM_MODULE_PERMISSION: &str = "VIEW_INSIGHTS";

/// [`platform_module`]'s seeder: its migrate step, as kn-notify's registers kn-notify.
pub(crate) async fn register_platform_module(db: &Db) {
    let module = platform_module();
    let mut items = Vec::new();
    if let Err(problems) =
        crate::module_seed::seed(db, &[PLATFORM_MODULE], std::slice::from_ref(&module), &mut items).await
    {
        panic!("register {PLATFORM_MODULE}: {problems:?}");
    }
}

/// This process's distribution set as serve loads it once kn-notify and [`platform_module`]
/// registered.
pub(crate) fn load_with_platform_module() {
    if let Err(problems) = core_modules::seed::load(&[kn_notify(), platform_module()]) {
        panic!("load the distribution set: {problems:?}");
    }
}

/// The generic installed native module of kn-dev spec p5/14 C1, C2 and C10's tests (no kn-core
/// source names a real one): tier `tenant`, no `baseUrl`, no capability (only routes, so all are
/// native), a delegation profile (`permissions.delegated`: read `users`), and two `required`
/// routes behind [`TENANT_NATIVE_MODULE_PERMISSION`]: `ask` (`http`, `GET`/`POST /ask/**`) and
/// `stream` (`sse`, `GET`/`POST /stream`, `actsFor: caller`). Its package defines the permission;
/// a module package cannot write `profile-system-permissions`, so a test grants it.
pub(crate) fn tenant_native_module(version: &str) -> core_modules::seed::SeedModule {
    use serde_json::json;
    let id = TENANT_NATIVE_MODULE;
    let records = |collection: &str, rows: serde_json::Value| {
        json!({ "path": format!("records/{collection}.json"),
            "content": json!({ "collection": collection, "records": rows }).to_string() })
    };
    let routes = json!({ "formatVersion": 1, "routes": [
        { "key": "ask", "path": "/ask/**", "methods": ["GET", "POST"], "auth": "required",
          "permission": TENANT_NATIVE_MODULE_PERMISSION, "kind": "http" },
        { "key": "stream", "path": "/stream", "methods": ["GET", "POST"], "auth": "required",
          "permission": TENANT_NATIVE_MODULE_PERMISSION, "kind": "sse", "actsFor": "caller" },
    ]});
    let files = vec![
        json!({ "path": "package.json",
            "content": json!({ "formatVersion": 1, "id": id }).to_string() }),
        json!({ "path": "module-routes.json", "content": routes.to_string() }),
        records(
            "permissions",
            json!([{ "name": TENANT_NATIVE_MODULE_PERMISSION, "displayName": "Use the assistant",
            "description": "Call the assistant's routes", "category": "Integration & API", "sortOrder": 10,
            "setupGrade": false, "platformOnly": false, "dataActions": [] }]),
        ),
        // Kn-dev spec p5/16 C1: a native action users holding the permission may call directly.
        records(
            "flow-tools",
            json!([{ "key": TENANT_NATIVE_MODULE_ACTION, "displayName": "Summarize", "kind": "module",
            "owner": format!("module:{id}"), "description": "Summarizes a text",
            "inputSchema": { "type": "object", "additionalProperties": false, "required": ["text"],
                "properties": { "text": { "type": "string" } } },
            "outputSchema": { "type": "object" }, "errors": ["Assist.TooLong"], "idempotent": true }]),
        ),
    ];
    let package = serde_json::to_vec(&json!({ "formatVersion": 1, "files": files })).unwrap_or_default();
    let manifest = serde_json::to_vec(&json!({
        "protocolVersion": 2, "id": id, "version": version, "name": "Assistant", "tier": "tenant",
        "package": { "path": core_modules::seed::PACKAGE_FILE, "sha256": core_modules::sha256_hex(&package) },
        "permissions": { "delegated": { "objects": [{ "collection": "users", "actions": ["read"] }] } },
        "actions": [{ "key": "summarize", "runtime": "native", "direct": true,
            "permission": TENANT_NATIVE_MODULE_PERMISSION, "timeoutMs": 5000 }],
    }))
    .unwrap_or_default();
    core_modules::seed::check(id, bytes::Bytes::from(manifest), bytes::Bytes::from(package))
        .unwrap_or_else(|problems| panic!("the tenant native module fixture: {problems:?}"))
}

/// [`tenant_native_module`]'s id.
pub(crate) const TENANT_NATIVE_MODULE: &str = "acme-assist";
/// The permission its routes need.
pub(crate) const TENANT_NATIVE_MODULE_PERMISSION: &str = "ACME_ASSIST__USE";
/// Its direct native action's tool key (kn-dev spec p5/16 C1).
pub(crate) const TENANT_NATIVE_MODULE_ACTION: &str = "acme-assist.summarize";

/// [`tenant_native_module`]'s seeder at `versions`: its migrate step, as kn-notify's registers
/// kn-notify; a version it no longer seeds is withdrawn.
pub(crate) async fn register_tenant_native_module(db: &Db, versions: &[&str]) {
    let modules: Vec<core_modules::seed::SeedModule> = versions.iter().map(|v| tenant_native_module(v)).collect();
    let mut items = Vec::new();
    if let Err(problems) = crate::module_seed::seed(db, &[TENANT_NATIVE_MODULE], &modules, &mut items).await {
        panic!("register {TENANT_NATIVE_MODULE}: {problems:?}");
    }
}

/// This process's distribution set as serve loads it once kn-notify and [`tenant_native_module`]
/// `1.0.0` registered.
pub(crate) fn load_with_tenant_native_module() {
    if let Err(problems) = core_modules::seed::load(&[kn_notify(), tenant_native_module("1.0.0")]) {
        panic!("load the distribution set: {problems:?}");
    }
}

/// The checked compiled package graph's readiness hash, including module tenant content.
pub(crate) fn core_hash() -> String {
    crate::wiring::registry()
        .unwrap_or_else(|problems| panic!("the system registry: {problems:?}"))
        .package()
        .hash
        .clone()
}

/// The SQLSTATE of a database error, or "" for any other error.
pub(crate) fn sqlstate(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .map(|c| c.into_owned())
        .unwrap_or_default()
}

/// The `users` access stages' grant reads on a pool that never connects (for tests that only
/// build the hooks). Call it inside a tokio runtime.
pub(crate) fn lazy_grants() -> Grants {
    let database = match kn_config::DatabaseBootstrap::from_vars([("DATABASE_URL", "postgres://kn@127.0.0.1:9/kn")]) {
        Ok(bootstrap) => bootstrap.database,
        Err(e) => panic!("a lazy database: {e}"),
    };
    let db = match Db::connect(&database, DbOptions::default()) {
        Ok(db) => db,
        Err(e) => panic!("a lazy pool: {e}"),
    };
    grants_on(&db)
}

/// The grant reads and writes on `db`, with an outbox whose partitions are not loaded.
pub(crate) fn grants_on(db: &Db) -> Grants {
    Grants::new(
        db.clone(),
        core_tenancy::TenantRegistry::new(db.clone()),
        Emitter::new(Outbox::new(), || None),
    )
}

/// The core process (as `serve` wires it) on `db` and a loopback port, retrying startup quickly.
/// It accepts the assertions of [`Running::signer`] (spec p1/06: tests before slice p1/10).
pub(crate) struct Running {
    pub(crate) readiness: Readiness,
    /// The loopback address it listens on.
    pub(crate) addr: SocketAddr,
    /// Signs the assertions it accepts.
    pub(crate) signer: TestSigner,
    /// Its record and metadata authorization follower, to observe (full builds), never to drive.
    /// One exception: its build seam ([`core_authz::runtime::TenantAuthorization::on_build`])
    /// may overtake a build, as a newer event would, to close the bundle at a chosen point.
    pub(crate) authorization: Arc<core_authz::runtime::TenantAuthorization>,
    /// Its module route proxy, to observe its budgets, never to drive.
    pub(crate) module_routes: crate::module_routes::ModuleRoutes,
    /// Its field keys, to drop the cached ones as a broadcast would (spec p10/18 R20).
    pub(crate) field_keys: Arc<core_protection::FieldKeys>,
    stop: SignalSender,
    task: JoinHandle<Exit>,
    _stop_on_drop: StopOnDrop,
}

/// Starts the process's graceful shutdown when its [`Running`] is dropped without
/// [`Running::stop`]. Shutdown closes the pool, every clone's connections included, while
/// `#[sqlx::test]` drops the test database: open connections would hold that `DROP DATABASE`
/// for Postgres' 5 s wait, then fail it and leave the database behind.
struct StopOnDrop(SignalSender);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.send();
    }
}

/// The internal token of test processes.
/// The key the test stack seals with.
pub(crate) const FIELD_KEY: [u8; 32] = [7; 32];

/// Kn-dev spec p9/10 R15: a certificate key belongs to its host's `custom_host` row, whose key
/// is the host name; the key row cascades with it.
pub(crate) fn certificate_exceptions() -> Vec<kn_db::testing::Exception> {
    vec![kn_db::testing::Exception::new(
        "custom_host_key",
        kn_db::testing::Convention::Ids,
        "references custom_host by its text key, the host (R6: the key goes with the holding)",
    )]
}

/// Spec p10/18 R2: a tenant's data keys are read and written only by the key directory, in the
/// tenant's root-bound transaction: no node column, no tree policies.
pub(crate) fn data_key_exceptions() -> Vec<kn_db::testing::Exception> {
    ["data_key", "data_key_action"]
        .map(|table| {
            kn_db::testing::Exception::new(
                table,
                kn_db::testing::Convention::TreeScoped,
                "a tenant's key rows: the key directory's root-bound access only (spec p10/18 R2)",
            )
        })
        .to_vec()
}

/// Kn-dev spec p9/10 R12: the host registry is platform data, keyed by the host, which is
/// unique across tenants. `custom_host` and `custom_host_revocation` name the holding tenant in
/// `tenant_id` but are no tenant tables: RLS is forced with no policy, so no `TenantTx` reads
/// them, and a revocation outlives its tenant (no foreign key). `custom_host_certificate` follows
/// its host's row (no creation time: `updated_at` is when its state last changed).
pub(crate) fn custom_host_exceptions() -> Vec<kn_db::testing::Exception> {
    use kn_db::testing::{Convention, Exception};
    const PLATFORM: &str = "a platform table naming its holding tenant (kn-dev spec p9/10 R12)";
    let mut exceptions = vec![
        Exception::new(
            "custom_host",
            Convention::Ids,
            "keyed by the host, unique across tenants (R12)",
        ),
        Exception::new(
            "custom_host",
            Convention::Types,
            "a holding: updated_at only, it moves between tenants (R12)",
        ),
        Exception::new(
            "custom_host_certificate",
            Convention::Ids,
            "keyed by its custom_host row's host",
        ),
        Exception::new(
            "custom_host_certificate",
            Convention::Types,
            "follows its host's row: updated_at only",
        ),
    ];
    for table in ["custom_host", "custom_host_revocation"] {
        for convention in [
            Convention::TenantTables,
            Convention::OnePolicyForm,
            Convention::TreeScoped,
        ] {
            exceptions.push(Exception::new(table, convention, PLATFORM));
        }
    }
    exceptions
}

/// The ring of [`FIELD_KEY`].
pub(crate) fn test_field_keys() -> Arc<core_protection::FieldKeys> {
    match core_protection::FieldKeys::new(FIELD_KEY, Vec::new()) {
        Ok(keys) => Arc::new(keys),
        Err(e) => panic!("the test ring: {e}"),
    }
}

/// [`test_field_keys`] with the `local` key directory over `db` attached (spec p10/18): a ring a
/// test seals and opens with outside the service, as the service's own does.
pub(crate) fn test_field_keys_on(db: &kn_db::Db) -> Arc<core_protection::FieldKeys> {
    let keys = test_field_keys();
    let config = match crate::protection::keys::ProviderConfig::from(|_| None) {
        Ok(config) => config,
        Err(e) => panic!("the test key provider: {e:?}"),
    };
    if let Err(e) = crate::protection::keys::attach(&keys, db.clone(), None, config) {
        panic!("the test key directory: {e:?}");
    }
    keys
}

/// Fills `keys`' cache with the platform's vault keys, as a transaction's caller does before it
/// seals or opens (spec p10/18 R16).
pub(crate) async fn warm_platform(keys: &core_protection::FieldKeys) {
    tokio::time::timeout(
        Duration::from_secs(20),
        keys.ensure_seal(core_protection::Owner::Platform, core_protection::PURPOSE_VAULT),
    )
    .await
    .unwrap_or_else(|_| panic!("ensure_seal hangs"))
    .unwrap_or_else(|e| panic!("warm the platform key: {e:?}"));
    tokio::time::timeout(
        Duration::from_secs(20),
        keys.ensure_owner(core_protection::Owner::Platform),
    )
    .await
    .unwrap_or_else(|_| panic!("ensure_owner hangs"))
    .unwrap_or_else(|e| panic!("warm the platform keys: {e:?}"));
}

/// The test-only CA of `tests/fixtures/ca.test-only.pem`: it issued
/// `localhost.test-only.pem`, which [`https_server`] serves.
pub(crate) const TEST_CA: &[u8] = include_bytes!("../tests/fixtures/ca.test-only.pem");

/// Core's outbound wiring in tests: webpki plus [`TEST_CA`], and `native` as the native modules'
/// addresses (kn-dev spec p4/07 C16).
pub(crate) fn outbound(native: core_modules::native::NativeAddresses) -> crate::config::Outbound {
    match kn_egress::Roots::with_extra_pem(TEST_CA) {
        Ok(roots) => crate::config::Outbound {
            acme_roots: Arc::new(kn_egress::Roots::webpki()),
            egress_roots: Arc::new(roots),
            native_modules: native,
            principal_tokens: None,
            web_push: core_vault::web_push::provider::Providers::reviewed(),
        },
        Err(e) => panic!("the test CA: {e}"),
    }
}

/// A TLS acceptor with the test-only `localhost` certificate (kn-egress's approach).
pub(crate) fn localhost_acceptor() -> tokio_rustls::TlsAcceptor {
    use rustls_pki_types::pem::PemObject;
    let certs: Vec<rustls_pki_types::CertificateDer<'static>> =
        rustls_pki_types::CertificateDer::pem_slice_iter(include_bytes!("../tests/fixtures/localhost.test-only.pem"))
            .collect::<Result<_, _>>()
            .unwrap_or_else(|e| panic!("the test certificate: {e}"));
    let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(include_bytes!(
        "../tests/fixtures/localhost-key.test-only.pem"
    ))
    .unwrap_or_else(|e| panic!("the test key: {e}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap_or_else(|e| panic!("the TLS versions: {e}"))
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap_or_else(|e| panic!("the server config: {e}"));
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

/// A local HTTPS server on `127.0.0.1` with the test-only `localhost` certificate (kn-egress's
/// approach): every connection gets `answer`, a whole HTTP/1.1 answer. Returns its port and the
/// request heads it read.
pub(crate) async fn https_server(answer: String) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let acceptor = localhost_acceptor();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("bind: {e}"));
    let port = listener.local_addr().unwrap_or_else(|e| panic!("addr: {e}")).port();
    let heads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = heads.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (acceptor, answer, seen) = (acceptor.clone(), answer.clone(), seen.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                if let Ok(mut heads) = seen.lock() {
                    heads.push(String::from_utf8_lossy(&head).into_owned());
                }
                let _ = tls.write_all(answer.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, heads)
}

/// A federated identity's receipt (kn-dev spec p5/07 → The receipt) is keyed by the identity
/// itself, (issuer, the SHA-256 of `sub`): the key is the lookup.
pub(crate) fn federation_exceptions() -> Vec<kn_db::testing::Exception> {
    use kn_db::testing::{Convention, Exception};
    vec![Exception::new(
        "federated_user_receipt",
        Convention::Ids,
        "keyed by the federated identity (kn-dev spec p5/07)",
    )]
}

/// The org tree's two convention exceptions (kn-dev spec p9/01 → The shape, §9 N5, §6 → What
/// the build settled): a closure row has no creation time and no id of its own (convention 6),
/// and a node names its type by name, as the API does, through the foreign key
/// `(tenant_id, node_type)` (convention 1).
pub(crate) fn org_tree_exceptions() -> Vec<kn_db::testing::Exception> {
    use kn_db::testing::{Convention, Exception};
    vec![
        Exception::new(
            "org_node_closure",
            Convention::Types,
            "a closure row: no creation time, as measured (spec p9/01 N5)",
        ),
        Exception::new(
            "org_node",
            Convention::Ids,
            "node_type references org_node_type by name (spec p9/01)",
        ),
        Exception::new(
            "org_node_template",
            Convention::Ids,
            "node_type references org_node_type by name, as org_node's does (kn-dev spec p9/12 R1)",
        ),
        Exception::new(
            "org_node_export_part",
            Convention::Ids,
            "a part is keyed by its offboarding and its number, 0 the manifest (kn-dev spec p9/12 R32)",
        ),
        Exception::new(
            "connector_inbound_audit",
            Convention::Ids,
            "a connector's refused-delivery window is keyed by the connector's name (kn-dev spec p10/16 R40)",
        ),
        Exception::new(
            "connector_usage",
            Convention::Ids,
            "a connector's windows and pause are keyed by the connector's name (kn-dev spec p10/16 R31, R33)",
        ),
        Exception::new(
            "org_node_purged_record",
            Convention::Ids,
            "a ledger row is keyed by its offboarding and the record it names (kn-dev spec p9/12 R43)",
        ),
    ]
}

/// Kn-dev spec p9/03 R12, convention 8: the tenant tables that carry no node, each with why. A
/// system collection's table is generated from the registry (its `treeScope` is `root`, refused
/// to a non-root binding at the API, R36); the rest are listed by hand, grouped by reason.
pub(crate) fn tree_scope_exceptions() -> Vec<kn_db::testing::Exception> {
    use kn_db::testing::{Convention, Exception};
    let registry = crate::wiring::registry().expect("the system registry builds");
    let mut exceptions: Vec<Exception> = registry
        .collections()
        .iter()
        // A `root-write` table passes convention 8 with its own policy set (kn-dev spec p9/05 R26).
        .filter(|c| {
            !matches!(
                c.tree.scope,
                core_model::TreeScope::Node | core_model::TreeScope::RootWrite
            ) && c.tenancy() == core_model::Tenancy::Tenant
        })
        // A view over `event_dead_letter` (migration 0077), not a table.
        .filter(|c| c.table() != "tenant_module_dead_letter")
        .map(|c| {
            Exception::new(
                c.table(),
                Convention::TreeScoped,
                "a root system collection: refused to a non-root binding at the API (R36)",
            )
        })
        .collect();
    let groups: [(&str, &[&str]); 17] = [
        (
            "one person's own, sealed for them and reached by their id alone: a question about data, and the \
             summary of a run (kn-dev spec p11/03 R27, R37)",
            &["report_draft", "report_summary"],
        ),
        (
            "a report as a file, sealed for the one person it was made for and reached by its id alone \
             (kn-dev spec p11/05 R15)",
            &["report_file"],
        ),
        (
            "a person's schedules of reports, whom they name, their runs and messages, which flows sent one, and who stopped one: \
             reached by their owner's or their recipient's id alone; a message's figures are sealed and read \
             through the report engine as the one who gets them (kn-dev spec p11/06 R1, R9)",
            &[
                "report_condition_state",
                "report_delivery",
                "report_delivery_part",
                "report_delivery_stop",
                "report_flow_sender",
                "report_schedule",
                "report_schedule_gone",
                "report_schedule_recipient",
                "report_schedule_run",
            ],
        ),
        (
            "a report run's sealed result: one person's, reached only through their run (kn-dev spec \
             p11/02 R28)",
            &["report_run_result"],
        ),
        (
            "internal page receipts keyed by job and record; the coordinator must collect or clear \
             them even after a record's node moves or is suspended (spec p10/11 R39)",
            &["defined_value_revalidation_page_record"],
        ),
        (
            "an offboarding's export and purge ledger: reached only through its offboarding, a root \
             collection (kn-dev spec p9/12 R32, R43)",
            &["org_node_export_part", "org_node_purged_record"],
        ),
        (
            "the org tree itself: a node's ancestry, read by the reach (spec p9/01)",
            &["org_node_closure"],
        ),
        (
            "a tenant-wide counter, budget or ledger: one row per tenant or key, never a record of a node",
            &[
                "api_call_budget",
                "audit_block",
                "audit_chain_anchor",
                "audit_custom_type",
                "audit_export",
                "audit_export_part",
                "audit_storage_usage",
                "audit_touch_window",
                "audit_verification",
                "auto_number_counter",
                "connector_call_budget",
                "connector_inbound_audit",
                "connector_token",
                "connector_usage",
                "credential_test_budget",
                "document_usage",
                "llm_call_budget",
                "member_quota_usage",
                "module_fetch_budget",
                "quota_usage",
                "rate_tenant_head",
                "rate_tenant_realm",
                "rate_tenant_receipt",
                "report_result_epoch",
                "tenant_module_budget",
                "tenant_module_caller_budget",
            ],
        ),
        (
            "a node's usage counter: counts and node ids, never a record's data (kn-dev spec p9/11 \
             R12, R26); written by core's usage report at the root or by the meter triggers",
            &["org_node_period_usage", "org_node_usage"],
        ),
        (
            "platform work's queue or delivery ledger: claimed and moved in labelled platform \
             transactions, never through a node binding",
            &[
                "audit_pending",
                "audit_receipt",
                "event_dead_letter",
                "job_queue",
                "job_queue_dead",
                "search_coverage",
                "search_reindex",
                "search_retry",
                "tenant_module_notice",
            ],
        ),
        (
            "a configuration head or revision of the tenant, read at the root (rule 3)",
            &["authz_revision", "ui_input_tenant_head"],
        ),
        (
            "a principal's credential, sign-in state or idempotency key (kn-dev spec p10/02 R16): \
             scoped by its user and assignment (spec p9/02), never by a record's node",
            &[
                "audit_intake_key",
                "credential_read_window",
                "credential_secret",
                "credential_state",
                "federated_user_receipt",
                "identity_creation_receipt",
                "sandbox_initial_invitation",
                "idempotency_key",
                "identity_profile_security",
                "identity_tenant_security",
                "identity_user_security",
                "oidc_provider_state",
                "personal_access_token",
            ],
        ),
        (
            "history and search: refused to a non-root binding until slice 05 places them (R36, \
             spec §4)",
            &["data_record_version", "record_version"],
        ),
        (
            "configuration, module host and package state: written and read at the root",
            &[
                "config_git_save_branch",
                "config_plan_approval",
                "module_wasm_binding",
                "package_install",
                "package_resource",
                "tenant_module_blob",
                "tenant_module_health",
                "tenant_module_route",
                "tenant_module_subscription",
                "tenant_module_version",
                "tenant_module_version_file",
            ],
        ),
        (
            "an operation plan: the caller's own, served below the root only for the binding's \
             assignment (kn-dev spec p9/06 R33)",
            &["operation_plan"],
        ),
        (
            "a document's own rows: reached only through their document, which sits at its \
             record's node (kn-dev spec p9/06 R32); `document_attempt` is the rate ledger",
            &[
                "document_attempt",
                "document_content",
                "document_field",
                "document_page",
                "document_record",
                "document_view",
            ],
        ),
        (
            "a form document's own rows (kn-dev spec p6/17 R31): reached only through their form, \
             which sits at its record's node; a revision is a template's version, as its config row, and a \
             drawing what that row's layout drew (kn-dev spec p6/18 R17)",
            &[
                "form_evidence",
                "form_review",
                "form_template_drawing",
                "form_template_revision",
            ],
        ),
    ];
    for (reason, tables) in groups {
        exceptions.extend(
            tables
                .iter()
                .map(|t| Exception::new(*t, Convention::TreeScoped, reason)),
        );
    }
    exceptions
}

/// The catalog exceptions of the module stores (spec p4/01 C9, C15): a blob is content-addressed,
/// keyed by its SHA-256 (with its tenant in a tenant's store), and a version's file rows are keyed
/// by (version, ordinal) and reference their blob by digest. An install's route row (kn-dev spec
/// p4/06 C7) is keyed by its install and its route key. Every other id is a uuid.
pub(crate) fn module_store_exceptions() -> Vec<kn_db::testing::Exception> {
    use kn_db::testing::{Convention, Exception};
    [
        "module_blob",
        "tenant_module_blob",
        "module_version_file",
        "tenant_module_version_file",
    ]
    .into_iter()
    .map(|table| {
        Exception::new(
            table,
            Convention::Ids,
            "content-addressed: blobs are keyed by their SHA-256, file rows by (version, ordinal) (spec p4/01 C15)",
        )
    })
    // Kn-dev spec p4/06 C7: an install's route is keyed by (install, route key).
    .chain([Exception::new(
        "tenant_module_route",
        Convention::Ids,
        "keyed by (tenant_module_id, route_key): the key a module's routes file declares",
    )])
    // Kn-dev spec p4/11: a binding row is keyed by (install, kind, capability key, collection).
    .chain([Exception::new(
        "module_wasm_binding",
        Convention::Ids,
        "keyed by (install, kind, capability key, collection): the manifest's own keys",
    )])
    // Kn-dev spec p4/05 C4: a subscription row is keyed by what the fan-out matches on.
    .chain([Exception::new(
        "tenant_module_subscription",
        Convention::Ids,
        "keyed by (install, subscription key, event type, collection): the manifest's own keys",
    )])
    .collect()
}

/// One answer of [`https_routes`]: the status, the `Content-Type`, the body and a delay before
/// the answer.
#[derive(Clone, Debug)]
pub(crate) struct Served {
    pub(crate) status: u16,
    pub(crate) content_type: &'static str,
    pub(crate) body: Vec<u8>,
    pub(crate) delay: Duration,
}

impl Served {
    /// `200` with `body` as `application/json`.
    pub(crate) fn json(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: "application/json",
            body,
            delay: Duration::ZERO,
        }
    }
}

/// The routes of [`https_routes`], by path; changed while it serves.
pub(crate) type ServedRoutes = Arc<std::sync::Mutex<std::collections::HashMap<String, Served>>>;

/// A local HTTPS server on `127.0.0.1` with the test-only `localhost` certificate that answers
/// each request by its path from `routes` (`404` for any other), one request per connection
/// (spec p4/01's module host stand-in). Returns its port and the paths it was asked for.
pub(crate) async fn https_routes(routes: ServedRoutes) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let acceptor = localhost_acceptor();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("bind: {e}"));
    let port = listener.local_addr().unwrap_or_else(|e| panic!("addr: {e}")).port();
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (acceptor, routes, seen) = (acceptor.clone(), routes.clone(), seen.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or_default().to_owned();
                let served = routes.lock().ok().and_then(|routes| routes.get(&path).cloned());
                if let Ok(mut seen) = seen.lock() {
                    seen.push(path);
                }
                let served = served.unwrap_or(Served {
                    status: 404,
                    content_type: "application/json",
                    body: b"{}".to_vec(),
                    delay: Duration::ZERO,
                });
                tokio::time::sleep(served.delay).await;
                let answer = format!(
                    "HTTP/1.1 {} X\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    served.status,
                    served.content_type,
                    served.body.len()
                );
                let _ = tls.write_all(answer.as_bytes()).await;
                let _ = tls.write_all(&served.body).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, asked)
}

/// The in-memory GitHub of `core_config_git::testing` behind a local HTTPS server (the test-only
/// `localhost` certificate), so a push goes through core's real egress (spec p3/15 §6: "a local
/// stand-in"). One request per connection, answered with `connection: close`. Returns its port
/// and the fake, whose API base is `https://localhost:<port>`.
pub(crate) async fn https_github() -> (u16, Arc<core_config_git::testing::FakeGitHub>) {
    use core_config_git::transport::{HttpRequest, Transport as _};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let acceptor = localhost_acceptor();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("bind: {e}"));
    let port = listener.local_addr().unwrap_or_else(|e| panic!("addr: {e}")).port();
    let base = url::Url::parse(&format!("https://localhost:{port}")).unwrap_or_else(|e| panic!("the base: {e}"));
    let fake = core_config_git::testing::FakeGitHub::new(&base, Arc::new(core_config_git::client::SystemClock));
    let serving = fake.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (acceptor, fake, base) = (acceptor.clone(), serving.clone(), base.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut read = Vec::new();
                let mut buf = [0u8; 16 * 1024];
                let end = loop {
                    if let Some(at) = read.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at + 4;
                    }
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => read.extend_from_slice(&buf[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&read[..end]).into_owned();
                let mut lines = head.split("\r\n");
                let mut start = lines.next().unwrap_or_default().split(' ');
                let (Some(method), Some(target)) = (start.next(), start.next()) else {
                    return;
                };
                let mut headers = http::HeaderMap::new();
                for line in lines.filter(|line| !line.is_empty()) {
                    if let Some((name, value)) = line.split_once(':')
                        && let (Ok(name), Ok(value)) = (
                            http::HeaderName::from_bytes(name.trim().as_bytes()),
                            http::HeaderValue::from_str(value.trim()),
                        )
                    {
                        headers.append(name, value);
                    }
                }
                let length = headers
                    .get(http::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let mut body = read[end..].to_vec();
                while body.len() < length {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => body.extend_from_slice(&buf[..n]),
                    }
                }
                let (Ok(method), Ok(url)) = (http::Method::from_bytes(method.as_bytes()), base.join(target)) else {
                    return;
                };
                let request = HttpRequest {
                    method,
                    url,
                    headers,
                    body: (length > 0).then(|| bytes::Bytes::from(body)),
                };
                let Ok(answer) = fake.send(request, usize::MAX, Duration::from_secs(60)).await else {
                    return;
                };
                let mut out = format!(
                    "HTTP/1.1 {} {}\r\n",
                    answer.status.as_u16(),
                    answer.status.canonical_reason().unwrap_or("")
                );
                for (name, value) in &answer.headers {
                    if name != http::header::CONTENT_LENGTH && name != http::header::CONNECTION {
                        out.push_str(&format!("{}: {}\r\n", name, value.to_str().unwrap_or("")));
                    }
                }
                out.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    answer.body.len()
                ));
                let _ = tls.write_all(out.as_bytes()).await;
                let _ = tls.write_all(&answer.body).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, fake)
}

pub(crate) const INTERNAL_TOKEN: &str = "test-internal-token-0123456789abcdef";

impl Running {
    /// The core process on `db`, with settings loaded from it.
    pub(crate) async fn start(db: Db, nats: Nats) -> Self {
        let tenants = core_tenancy::TenantRegistry::new(db.clone());
        let settings = crate::settings::over(&db, &tenants);
        Self::start_on(db, nats, settings, tenants).await
    }

    /// The core process on `db` with `settings`.
    pub(crate) async fn start_with(db: Db, nats: Nats, settings: kn_settings::Settings) -> Self {
        let tenants = core_tenancy::TenantRegistry::new(db.clone());
        Self::start_on(db, nats, settings, tenants).await
    }

    /// The core process on `db` with `settings` and `tenants`.
    pub(crate) async fn start_on(
        db: Db,
        nats: Nats,
        settings: kn_settings::Settings,
        tenants: core_tenancy::TenantRegistry,
    ) -> Self {
        Self::start_outbound(
            db,
            nats,
            settings,
            tenants,
            outbound(core_modules::native::NativeAddresses::none()),
        )
        .await
    }

    /// The core process on `db` with `settings`, `tenants` and `outbound` (the test CA, and
    /// kn-notify's stand-in, spec p3/05 C17).
    pub(crate) async fn start_outbound(
        db: Db,
        nats: Nats,
        settings: kn_settings::Settings,
        tenants: core_tenancy::TenantRegistry,
        outbound: crate::config::Outbound,
    ) -> Self {
        Self::start_with_lookup(db, nats, settings, tenants, outbound, None).await
    }

    /// [`Self::start_outbound`] with `module_lookup` as the module calls' resolver (still behind
    /// `NeverLocal`; kn-dev spec p4/03's lifecycle notices to a module on a local address).
    pub(crate) async fn start_with_lookup(
        db: Db,
        nats: Nats,
        settings: kn_settings::Settings,
        tenants: core_tenancy::TenantRegistry,
        outbound: crate::config::Outbound,
        module_lookup: Option<core_modules::call::SharedLookup>,
    ) -> Self {
        let timings = Timings {
            drain_delay: Duration::ZERO,
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(200),
            ..Timings::default()
        };
        let signer = TestSigner::new();
        let registry = match crate::wiring::registry() {
            Ok(registry) => Arc::new(registry),
            Err(problems) => panic!("the core registry: {problems:?}"),
        };
        let (preparation, export) = db.security_preparation_for_testing().with_export_snapshot();
        // Spec p10/18: every seal needs a DEK, so the harness has the real directory over the test
        // database with the `local` provider (the ring is the KEK).
        let field_keys = test_field_keys();
        let seen_keys = field_keys.clone();
        let key_config = match crate::protection::keys::ProviderConfig::from(|_| None) {
            Ok(config) => config,
            Err(e) => panic!("the test key provider: {e:?}"),
        };
        let key_directory =
            match crate::protection::keys::attach(&field_keys, db.clone(), Some(settings.clone()), key_config) {
                Ok(directory) => directory,
                Err(e) => panic!("the test key directory: {e:?}"),
            };
        let service = crate::service_observed(
            crate::Wiring {
                preparation: Arc::new(preparation),
                export: Arc::new(export),
                db,
                nats,
                settings,
                tenants,
                registry,
                verifier: Verifier::new(signer.keys(), crate::AUDIENCE),
                internal_token: kn_config::Secret::new(INTERNAL_TOKEN.to_owned()),
                segments: crate::tenancy::CoreSegments::new(None),
                field_keys,
                outbound,
                wasm: test_wasm_bootstrap(),
                check_renderer: false,
                warm_renderer: false,
                key_directory: Some(key_directory),
                module_lookup: module_lookup
                    .unwrap_or_else(|| core_modules::call::SharedLookup(Arc::new(kn_egress::SystemLookup))),
            },
            crate::schema::MIGRATE_COMMAND,
        );
        let (service, observed) = match service {
            Ok(wired) => wired,
            Err(e) => panic!("wire the core service: {e}"),
        };
        let process = Process::new(crate::BUILD).timings(timings).service(service);
        let readiness = process.readiness();
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(e) => panic!("bind a loopback port: {e}"),
        };
        let addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(e) => panic!("the loopback address: {e}"),
        };
        let (stop, signals) = Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self {
            readiness,
            addr,
            signer,
            authorization: observed.authorization,
            module_routes: observed.module_routes,
            field_keys: seen_keys,
            _stop_on_drop: StopOnDrop(stop.clone()),
            stop,
            task,
        }
    }

    /// Waits (30 s at most) until the module route proxy holds exactly `bytes` of request bodies
    /// in its buffered-bytes budget. A request that holds its reservation is past every check
    /// before its body read, so what a test sends next meets a budget that is spent, whatever the
    /// load: the budget is an atomic, and the wait is for the first request to reach it.
    pub(crate) async fn wait_buffered(&self, bytes: u64) {
        let reached = tokio::time::timeout(Duration::from_secs(30), async {
            while self.module_routes.buffered_bytes() != bytes {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            reached.is_ok(),
            "the buffered-bytes budget holds {} bytes, not {bytes}",
            self.module_routes.buffered_bytes()
        );
    }

    /// The `Kn-Assertion` of one request to `path_and_query` (`/<slug>/…`), for `tenant` and,
    /// when signed in, `user`.
    pub(crate) fn assertion(&self, tenant: Uuid, user: Option<Uuid>, method: &str, path_and_query: &str) -> String {
        self.signer
            .for_request(crate::AUDIENCE, tenant, user, method, path_and_query)
    }

    /// `claims` signed as they are, with the default binding of their subject added
    /// ([`bound`]).
    pub(crate) fn sign_bound(&self, claims: &serde_json::Value) -> String {
        self.signer.sign_claims(&bound(claims.clone()))
    }

    /// `http://<addr><path>`.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    /// Waits up to 30 s for readiness. Startup is not what these tests measure: two processes
    /// starting at once on a loaded CI node have needed more than 10 s
    /// (`settings::it::two_instances_see_write_within_budget`), while what a test times, such
    /// as a write's 1 s budget, starts only once both are ready.
    pub(crate) async fn wait_ready(&self) {
        let ready = tokio::time::timeout(Duration::from_secs(30), async {
            while !self.readiness.is_ready() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(ready.is_ok(), "not ready after 30 s");
    }

    /// Shuts down and returns how the process ended.
    pub(crate) async fn stop(self) -> Exit {
        self.stop.send();
        match self.task.await {
            Ok(exit) => exit,
            Err(e) => panic!("the process task failed: {e}"),
        }
    }
}

/// Trusted fixture mutation with its complete declared tenant footprint, ordered before rows.
/// This preserves runtime trigger enforcement; it is not a request/authorization seam.
pub(crate) async fn security_fixture_tx<'a>(db: &'a Db, tenants: &[kn_db::TenantId]) -> kn_db::PlatformTx<'a> {
    let mut tx = db.begin_platform("test: declared security fixture").await.unwrap();
    let mut footprint = tenants.to_vec();
    footprint.sort();
    footprint.dedup();
    for tenant in footprint {
        tx.security_metadata_exclusive(tenant).await.unwrap();
    }
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    tx
}

/// The rate admission's test clock provider (kn-dev spec p2/18 §6): a plpgsql
/// `kn_infra.rate_clock_sample_v1()` over a table a test moves by hand, so time is exact.
pub(crate) async fn clock_provider(tdb: &TestDatabase) {
    let mut admin = tdb.admin().await;
    for statement in [
        "CREATE SCHEMA kn_infra",
        "CREATE TABLE kn_infra.test_clock (boot_id text NOT NULL, term bigint NOT NULL, tick bigint NOT NULL, healthy boolean NOT NULL)",
        "INSERT INTO kn_infra.test_clock VALUES ('boot-1', 1, 1000000000000, true)",
        "CREATE FUNCTION kn_infra.rate_clock_sample_v1() RETURNS TABLE (abi_version integer, source_fingerprint text, \
         domain_id text, boot_id text, authority_term bigint, tick_ns bigint, resolution_ns bigint, drift_ppm bigint, \
         supported boolean, healthy boolean) LANGUAGE sql VOLATILE AS \
         $$ SELECT 1, 'test', 'domain-1', c.boot_id, c.term, c.tick, 1::bigint, 1000::bigint, true, c.healthy FROM kn_infra.test_clock c $$",
        "GRANT USAGE ON SCHEMA kn_infra TO PUBLIC",
        "GRANT SELECT ON kn_infra.test_clock TO PUBLIC",
    ] {
        sqlx::query(statement).execute(&mut admin).await.unwrap();
    }
}

/// A small sandbox for a test service: few slots and little memory, so many test services fit
/// in one process's address space.
pub(crate) fn test_wasm_bootstrap() -> core_wasm::Bootstrap {
    core_wasm::Bootstrap {
        pool_slots: 4,
        threads: 1,
        compile_threads: 1,
        memory_mib: 256,
        script_slots: 2,
        ..core_wasm::Bootstrap::default()
    }
}

/// Deletes the `org-node.created` and `org-assignment.created` audit events provisioning left
/// (kn-dev spec p9/01 R7: every tenant's root is audited; p9/02 R9: so is the first admin's root
/// assignment) from the audit queues and the pending tables, which hold their
/// charge, for fixtures that count their own audit events from an empty queue. Returns how many
/// events it deleted.
pub(crate) async fn drop_root_audits(tdb: &TestDatabase) -> usize {
    let mut admin = tdb.admin().await;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT (p ->> 'eventId')::uuid FROM \
         (SELECT convert_from(payload, 'UTF8')::jsonb AS p FROM audit_queue.outbox \
          UNION ALL SELECT convert_from(payload, 'UTF8')::jsonb FROM audit_queue.platform_outbox) q \
         WHERE p ->> 'eventType' IN ('org-node.created', 'org-assignment.created')",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for statement in [
        "DELETE FROM audit_queue.outbox \
         WHERE (convert_from(payload, 'UTF8')::jsonb ->> 'eventId')::uuid = ANY($1)",
        "DELETE FROM audit_queue.platform_outbox \
         WHERE (convert_from(payload, 'UTF8')::jsonb ->> 'eventId')::uuid = ANY($1)",
        "DELETE FROM audit_pending WHERE event_id = ANY($1)",
        "DELETE FROM platform_audit_pending WHERE event_id = ANY($1)",
    ] {
        sqlx::query(statement).bind(&ids).execute(&mut admin).await.unwrap();
    }
    ids.len()
}

/// A UUID from the text a test holds: the stored form, or the wire id a response served (kn-dev
/// spec p10/09 R44). Tests that read an id out of a response and need its UUID go through this.
pub(crate) fn parse_any(text: &str) -> Result<Uuid, uuid::Error> {
    match kn_wire_id::decode(text) {
        Ok((_, id)) => Ok(id),
        Err(_) => Uuid::parse_str(text),
    }
}

/// A wire id prefix for a collection a test defines (kn-dev spec p10/09 R7: required on create):
/// `x` and two letters taken from the name's hash, so test collections never meet a system prefix
/// (none begins with `x`).
pub(crate) fn test_prefix(name: &str) -> String {
    let hash = name.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
    let letter = |n: u32| char::from(b'a' + (n % 26) as u8);
    format!("x{}{}", letter(hash), letter(hash / 26))
}

/// The stored UUID of a wire id a response served (tests write SQL by it).
pub(crate) fn bare(wire: &str) -> Uuid {
    parse_any(wire).unwrap()
}

/// Whether a percent escape (`%2F`) ends right before `at`: an id may follow one, as in a config
/// audit entry's path.
fn escape_ends(bytes: &[u8], at: usize) -> bool {
    at >= 3 && bytes[at - 3] == b'%' && bytes[at - 2..at].iter().all(u8::is_ascii_hexdigit)
}

/// `text` with each wire id inside it written as its UUID, so the labels and `<id>` still apply
/// (kn-dev spec p10/09).
pub(crate) fn unwire(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut at = 0;
    let mut i = 0;
    while i + 26 <= bytes.len() {
        let end = i + 26;
        let boundary_before = i == 0 || !bytes[i - 1].is_ascii_alphanumeric() || escape_ends(bytes, i);
        let boundary_after = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if boundary_before
            && boundary_after
            && text.is_char_boundary(i)
            && text.is_char_boundary(end)
            && let Ok((prefix, id)) = kn_wire_id::decode(&text[i..end])
        {
            LEARNED.lock().unwrap().insert(id, prefix.to_string());
            out.push_str(&text[at..i]);
            out.push_str(&id.to_string());
            at = end;
            i = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[at..]);
    out
}

/// `value` with every wire id in its strings written as the UUID it encodes: a test reads the ids
/// a response served as the stored ids it already works with (kn-dev spec p10/09 R44).
pub(crate) fn unwire_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => *text = unwire(text),
        serde_json::Value::Array(items) => items.iter_mut().for_each(unwire_value),
        serde_json::Value::Object(map) => map.values_mut().for_each(unwire_value),
        _ => {}
    }
}

/// Panics when an error of `body` holds a bare UUID in its `meta` (kn-dev spec p10/09 R14): the
/// readers [`unwire_value`] a body, so a test that compares ids cannot see the difference.
/// `requestId` is no resource id. A ledger's group is a plain value that names no record
/// (`entryGroup`, spec p10/04), so `LEDGER_ALREADY_REVERSED` names it as the entries serve it.
pub(crate) fn assert_wire_errors(body: &serde_json::Value) {
    fn bare_in(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::String(text) => Uuid::try_parse(text).is_ok(),
            serde_json::Value::Array(items) => items.iter().any(bare_in),
            serde_json::Value::Object(map) => map.iter().any(|(name, value)| name != "requestId" && bare_in(value)),
            _ => false,
        }
    }
    for error in body["errors"].as_array().into_iter().flatten() {
        let mut meta = error["meta"].clone();
        if error["code"] == "LEDGER_ALREADY_REVERSED"
            && let Some(meta) = meta.as_object_mut()
        {
            meta.remove("group");
        }
        assert!(!bare_in(&meta), "a bare UUID in an error's meta: {error}");
    }
}

/// The prefix each id a response served carried: a test that writes an id back (a path, a query
/// value, a linkage) as the bare UUID it read gets the wire id it needs (kn-dev spec p10/09 R44).
static LEARNED: std::sync::Mutex<std::collections::BTreeMap<Uuid, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Remembers that `id` is a record of the collection `prefix` names.
pub(crate) fn learn(prefix: &str, id: Uuid) {
    LEARNED.lock().unwrap().insert(id, prefix.to_owned());
}

/// `text` with each bare UUID a response taught us written as its wire id.
pub(crate) fn rewire(text: &str) -> String {
    let learned = LEARNED.lock().unwrap();
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut at = 0;
    let mut i = 0;
    while i + 36 <= bytes.len() {
        let end = i + 36;
        let before = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'-') || escape_ends(bytes, i);
        let after = end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-');
        if before
            && after
            && text.is_char_boundary(i)
            && text.is_char_boundary(end)
            && let Ok(id) = Uuid::parse_str(&text[i..end])
            && let Some(prefix) = learned.get(&id)
            && let Some(prefix) = kn_wire_id::Prefix::parse(prefix)
        {
            out.push_str(&text[at..i]);
            out.push_str(&kn_wire_id::encode(prefix, id));
            at = end;
            i = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[at..]);
    out
}

/// `path` (with its query) with each bare-UUID segment written as a wire id: a learned id keeps the
/// prefix it was served with, any other takes the prefix of the segment before it (kn-dev spec
/// p10/09 R44).
pub(crate) fn wire_path(prefixes: &core_model::Prefixes, path: &str) -> String {
    let (head, query) = path.split_once('?').map_or((path, None), |(p, q)| (p, Some(q)));
    let mut previous = "";
    let mut out: Vec<String> = Vec::new();
    for segment in head.split('/') {
        let wired = match Uuid::parse_str(segment) {
            Ok(id) if previous == "tokens" && head.contains("/api/") => {
                wire_one(prefixes, "personal-access-tokens", id)
            }
            Ok(id) => wire_one(prefixes, previous, id),
            // A segment that holds ids between escapes (`<type>%2F<id>%2F<version>`).
            Err(_) if segment.contains('%') => rewire(segment),
            Err(_) => segment.to_owned(),
        };
        out.push(wired);
        previous = segment;
    }
    let head = out.join("/");
    match query {
        Some(query) => {
            let query = query
                .split('&')
                .map(|part| {
                    // The audit log's target filter addresses a persisted attribute: the stored UUID.
                    if head.ends_with("/audit-events")
                        && (part.starts_with("filter[targetId]") || part.starts_with("filter%5BtargetId%5D"))
                    {
                        part.to_owned()
                    } else if let Some((name, id)) = part.split_once('=')
                        && let Some(collection) = named_collection(name)
                        && let Ok(id) = Uuid::parse_str(id)
                    {
                        // One UUID may have two prefixes (a tenant is its own root node).
                        format!("{name}={}", wire_one(prefixes, collection, id))
                    } else {
                        rewire(part)
                    }
                })
                .collect::<Vec<_>>()
                .join("&");
            format!("{head}?{query}")
        }
        None => head,
    }
}

/// The collection whose id the query parameter `name` takes, when its name alone tells.
fn named_collection(name: &str) -> Option<&'static str> {
    match name {
        "orgNodeId" | "filter[orgNodeId]" | "filter%5BorgNodeId%5D" => Some("org-nodes"),
        "profileId" => Some("profiles"),
        _ => None,
    }
}

fn wire_one(prefixes: &core_model::Prefixes, collection: &str, id: Uuid) -> String {
    let learned = LEARNED.lock().unwrap().get(&id).cloned();
    // A resource with no prefix keeps its bare id.
    let Some(prefix) = prefixes.prefix_of(collection).map(|p| p.to_string()).or(learned) else {
        return id.to_string();
    };
    kn_wire_id::Prefix::parse(&prefix).map_or_else(|| id.to_string(), |p| kn_wire_id::encode(p, id))
}

/// `body` with every `{"type", "id"}` identifier written as a wire id, then each learned bare UUID.
pub(crate) fn wire_body(prefixes: &core_model::Prefixes, body: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    fn walk(prefixes: &core_model::Prefixes, value: &mut Value) {
        match value {
            Value::Object(object) => {
                let kind = object.get("type").and_then(Value::as_str);
                if matches!(kind, Some("collections" | "collection-definitions"))
                    && let Some(attributes) = object.get_mut("attributes")
                {
                    add_id_prefix(attributes);
                }
                if object.get("type").and_then(Value::as_str) == Some("platform-admins")
                    && let Some(attributes) = object.get_mut("attributes").and_then(Value::as_object_mut)
                {
                    for (member, collection) in [("granteeTenantId", "tenants"), ("granteeUserId", "users")] {
                        if let Some(Value::String(id)) = attributes.get_mut(member) {
                            *id = prefixes.wire(collection, id);
                        }
                    }
                }
                if object.get("configType").and_then(Value::as_str) == Some("collections")
                    && let Some(content) = object.get_mut("content")
                {
                    add_id_prefix(content);
                }
                if let (Some(Value::String(kind)), Some(Value::String(id))) = (object.get("type"), object.get("id"))
                    && let Ok(parsed) = Uuid::parse_str(id)
                {
                    let wired = wire_one(prefixes, kind, parsed);
                    object.insert("id".into(), Value::String(wired));
                }
                let typed = object.get("type").and_then(Value::as_str).is_some();
                for (name, value) in object {
                    if !typed || name != "id" {
                        walk(prefixes, value);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|v| walk(prefixes, v)),
            Value::String(text) => *text = rewire(text),
            _ => {}
        }
    }
    let mut body = body.clone();
    let uuid_member = match body.pointer("/data/type").and_then(Value::as_str) {
        Some("data-snapshots") => Some("params"),
        Some("snapshot-specs") => Some("records"),
        _ => None,
    };
    let stored_values = uuid_member
        .and_then(|member| body.pointer(&format!("/data/attributes/{member}")))
        .cloned();
    walk(prefixes, &mut body);
    if let (Some(member), Some(values)) = (uuid_member, stored_values) {
        // Snapshot selectors and declared UUID parameters use the stored id.
        body["data"]["attributes"][member] = values;
    }
    body
}

/// A collection definition `object` (its attributes) with the `idPrefix` it needs (kn-dev spec p10/09 R3),
/// when it names none: fixtures predate the attribute.
pub(crate) fn add_id_prefix(object: &mut serde_json::Value) {
    if let Some(map) = object.as_object_mut()
        && !map.contains_key("idPrefix")
        && let Some(name) = map.get("name").and_then(|n| n.as_str()).map(str::to_owned)
    {
        map.insert("idPrefix".into(), serde_json::Value::String(test_prefix(&name)));
    }
}
