//! The distribution's module seed in the platform registry (spec p4/01 C21–C23, kn-dev spec p4/07
//! C27, C28).
//!
//! - [`register`], the one function a seeder calls per module (kn-dev spec p4/07 C27): core's own
//!   step [`SEED_STEP`] for each module of its index, and another service's migrate for its own
//!   (kn-notify's `seed-notify-module`, through [`seeder_step`]). It runs spec p4/01 C22's checks
//!   (the seed's manifest and package checks, `platform_package_problems` against the registry
//!   of core and the distribution set with this module, one owner per setting namespace), then
//!   applies the package's platform content (setting definitions and platform records, through
//!   the loader), its edge routes and route policies, and last stores the `module_version` row
//!   (`origin: distribution`, no URL) and its blobs, each with its config event through core's
//!   outbox. The row is written last, so a stored row means its content is there: serve's check
//!   reads rows. The same id and version with other digests fails before anything is written:
//!   "module <id> <version> is already registered with other content: bump its version".
//! - A native platform-tier version (kn-dev spec p5/17 C20, `seed::serves_every_tenant`) may hold
//!   `module-routes.json`: [`register`] writes its derived routes into `edge_route` under owner
//!   `module:<id>` in the version's transaction ([`platform_routes`]), and a withdrawal by
//!   [`seed`] deletes them in the withdrawal's transaction. Core's route check serves them to
//!   every tenant through a native call.
//! - [`seed`]: [`register`] for each module, then the withdrawal of the distribution versions of
//!   the seeder's own module ids that it no longer seeds (withdrawn, never deleted). A seeder
//!   never withdraws another seeder's module.
//! - Core's own step leaves the index's edge files to the `edge-routes` and `edge-route-policies`
//!   steps that follow it (one version bump each, as before); another seeder's [`register`] writes
//!   its module's.
//! - [`SEED_TASK`], serve's startup task `module registry seed`: not done until every version of
//!   core's index is stored with equal digests (it names the migrate command while it is not), and
//!   until the modules outside the index that the process loaded at startup are the registry's
//!   (kn-dev spec p4/07 D7: else restart). A withdrawn seed version still passes, so a pod with an
//!   older seed serves during a rollout. [`version_check`] is the same wait for another service's
//!   own versions.
//! - [`load_distribution`]: a process's one platform read of the registry's distribution versions
//!   (`distribution-modules-read`) before the system collection registry is built (C28, D7):
//!   serve, `migrate` and the operator commands that build the registry.
//! - One seeder runs at a time in a database ([`alone`], C27), so the migrate jobs of several
//!   services may run together: the set a seeder reads stays the registry's until it has installed
//!   it and withdrawn its older versions.
//! - A seeder outside core's index also installs the distribution set into every tenant after its
//!   row is stored, as core's `load-core-metadata-package` does (C27), since that step ran before.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_events::{ConfigChange, ConfigChanged};
use core_metadata::loader::{Item, Loader, Report};
use core_metadata::provenance::Action;
use core_modules::seed::{self, SeedModule};
use core_modules::store::{self, NewVersion, Origin, PgBlobs, platform};
use core_outbox::Emitter;
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, PlatformTx};
use kn_nats::EventContext;
use kn_outbox::{EventScope, Outbox, PendingReceipt};
use kn_service::{BoxError, StartupTask};
use uuid::Uuid;

/// The `migrate` step that seeds the registry and applies the seeded packages' platform content.
pub const SEED_STEP: &str = "seed-module-registry";
/// Serve's startup task that checks the seed is stored.
pub const SEED_TASK: &str = "module registry seed";

/// The platform transaction's label of the step.
const TX: &str = "migrate: module registry seed";
/// The advisory lock every seeder holds over its whole run ("kn_mseed" in ASCII).
const SEED_LOCK: i64 = 0x6B6E_5F6D_7365_6564;
/// The report's resource of a seeded version.
const RESOURCE: &str = "module-versions";

fn failures(problems: Vec<String>) -> Failures {
    let mut failures = Failures::new();
    for problem in problems {
        failures.push(problem);
    }
    failures
}

fn one(problem: impl std::fmt::Display) -> Vec<String> {
    vec![problem.to_string()]
}

/// Runs a seeder's `work` while no other seeder runs in this database (kn-dev spec p4/07 C27). A
/// seeder reads the distribution set, registers its module in it and installs the set's package
/// hash, over many transactions: two at once could each install a set without the other's module,
/// and the last one's hash would be one that no serving process computes.
///
/// Not an `async fn`: `exclusively` boxes `work` at once, so a seeder's large future is not copied
/// into its callers' (a debug build's test threads have 2 MB of stack).
fn alone<T>(
    db: &Db,
    work: impl Future<Output = Result<T, Vec<String>>>,
) -> impl Future<Output = Result<T, Vec<String>>> {
    let run = db.exclusively(TX, SEED_LOCK, work);
    async move { run.await.map_err(|e| one(format!("the module seed's lock: {e}")))? }
}

/// The modules a seeder registers, built when its step runs.
pub type SeedSource = Arc<dyn Fn() -> Result<Vec<SeedModule>, Vec<String>> + Send + Sync>;

/// The step [`SEED_STEP`] over core's index; its report goes to `out` as the loader's JSON lines.
pub fn seed_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    seeder_step_with(SEED_STEP, Arc::new(|| Ok(seed::modules()?.to_vec())), Edge::Steps, out)
}

/// Who writes a registered module's edge files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    /// [`register`] does.
    Register,
    /// Core's own `edge-routes` and `edge-route-policies` steps, which follow [`SEED_STEP`] and
    /// write the whole index's in one version each.
    Steps,
}

/// A seeder's `migrate` step `name` (kn-dev spec p4/07 C27): [`seed`] of the modules `modules`
/// builds, owning their ids. Its report goes to `out` as the loader's JSON lines under `name`.
pub fn seeder_step(name: &'static str, modules: SeedSource, out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    seeder_step_with(name, modules, Edge::Register, out)
}

fn seeder_step_with(name: &'static str, modules: SeedSource, edge: Edge, out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(name, move |db| {
        let out = out.clone();
        let modules = modules.clone();
        Box::pin(async move {
            let modules = modules().map_err(failures)?;
            let ids: Vec<&str> = modules.iter().map(|m| m.id.as_str()).collect();
            let mut report = Report::default();
            let result = seed_with(db, &ids, &modules, edge, &mut report.items).await;
            for line in report.lines_of(name) {
                out(&line);
            }
            result.map_err(failures)
        })
    })
}

fn item(key: String, action: Action) -> Item {
    Item {
        tenant: None,
        collection: None,
        resource: Some(RESOURCE.to_owned()),
        natural_key: key,
        action,
        error: None,
    }
}

async fn changed(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    id: Uuid,
    change: ConfigChange,
    fields: &[&str],
) -> Result<PendingReceipt, Vec<String>> {
    let event = ConfigChanged {
        collection: core_modules::api::CONFIG_COLLECTION.to_owned(),
        record_id: id,
        change,
        version: None,
        changed_fields: fields.iter().map(|f| (*f).to_owned()).collect(),
        parents: std::collections::BTreeMap::new(),
    };
    core_events::emit_platform_config_changed(emitter, tx, EventScope::Platform, &EventContext::default(), event)
        .await
        .map_err(one)
}

/// [`register`] for each of `modules`, then withdraws the distribution versions of `ids` (the
/// seeder's own module ids) that `modules` no longer has (C22; kn-dev spec p4/07 C27).
pub async fn seed(db: &Db, ids: &[&str], modules: &[SeedModule], items: &mut Vec<Item>) -> Result<(), Vec<String>> {
    seed_with(db, ids, modules, Edge::Register, items).await
}

async fn seed_with(
    db: &Db,
    ids: &[&str],
    modules: &[SeedModule],
    edge: Edge,
    items: &mut Vec<Item>,
) -> Result<(), Vec<String>> {
    alone(db, seed_alone(db, ids, modules, edge, items)).await
}

/// [`seed_with`], under [`SEED_LOCK`].
async fn seed_alone(
    db: &Db,
    ids: &[&str],
    modules: &[SeedModule],
    edge: Edge,
    items: &mut Vec<Item>,
) -> Result<(), Vec<String>> {
    let outbox = Outbox::connect(db).await.map_err(|e| one(format!("outbox: {e}")))?;
    let emitter = Emitter::new(outbox, || None);
    for module in modules {
        register_with(db, &emitter, module, edge, items).await?;
    }
    let seeded: BTreeSet<(&str, &str)> = modules.iter().map(|m| (m.id.as_str(), m.version())).collect();
    let owned: BTreeSet<&str> = ids.iter().copied().collect();
    let mut tx = db.begin_platform(TX).await.map_err(one)?;
    platform::serialize(&mut tx).await.map_err(one)?;
    let mut pending = Vec::new();
    let kept: BTreeSet<&str> = modules.iter().map(|m| m.id.as_str()).collect();
    let mut gone = BTreeSet::new();
    for (id, module_id, version) in platform::distribution(&mut tx).await.map_err(one)? {
        if !owned.contains(module_id.as_str()) || seeded.contains(&(module_id.as_str(), version.as_str())) {
            continue;
        }
        platform::set_withdrawn(&mut tx, id, true, None).await.map_err(one)?;
        pending.push(changed(&emitter, &mut tx, id, ConfigChange::Updated, &["withdrawn"]).await?);
        items.push(item(format!("{module_id}@{version}"), Action::Deactivate));
        if !kept.contains(module_id.as_str()) {
            gone.insert(module_id);
        }
    }
    // Kn-dev spec p5/17 C20: a withdrawn module's platform routes go in the withdrawal's
    // transaction, so the edge stops routing to it with the same commit.
    for module_id in &gone {
        let written = platform_routes_in(&mut tx, &emitter, module_id, Vec::new(), items).await?;
        pending.extend(written);
    }
    emitter.outbox().commit_platform(tx, pending).await.map_err(one)?;
    Ok(())
}

/// Registers one distribution module (kn-dev spec p4/07 C27): spec p4/01 C22's checks, its platform
/// content, edge routes and route policies, then its `module_version` row (`origin:
/// distribution`), each change with its config event through core's outbox. `module` comes from
/// [`seed::check`] of its two files. Rerun, it writes nothing. A module outside core's index may
/// not ship route policies: they are one platform set, which core's migrate writes.
pub async fn register(db: &Db, module: &SeedModule, items: &mut Vec<Item>) -> Result<(), Vec<String>> {
    let outbox = Outbox::connect(db).await.map_err(|e| one(format!("outbox: {e}")))?;
    let emitter = Emitter::new(outbox, || None);
    alone(db, register_with(db, &emitter, module, Edge::Register, items)).await
}

/// The distribution set `module` is checked and installed in: core's compiled index and the
/// registry's other distribution modules (kn-dev spec p4/07 C28), `module` in place of its id's
/// entry (or after the others). The registry's versions of `module`'s id are not read: `module`
/// replaces them.
async fn with_module(db: &Db, module: &SeedModule) -> Result<Vec<SeedModule>, Vec<String>> {
    let compiled = seed::modules()?;
    let read = {
        let mut tx = db.begin_platform_read(seed::DISTRIBUTION_READ).await.map_err(one)?;
        let read = seed::read_distribution_without(&mut tx, Some(&module.id))
            .await
            .map_err(one)?;
        tx.commit().await.map_err(one)?;
        read
    };
    // In the order every process loads the set (`seed::distribution_of`: the index, then the
    // others by id), so the package hash this seeder installs is the one serve computes.
    let mut read = read;
    read.push(module.clone());
    let mut set = seed::distribution_of(compiled, &read);
    if let Some(entry) = set.iter_mut().find(|m| m.id == module.id) {
        *entry = module.clone();
    }
    Ok(set)
}

/// The stored row of `module`'s id and version, refused when its bytes are other.
async fn stored(tx: &mut PlatformTx<'_>, module: &SeedModule) -> Result<Option<store::Version>, Vec<String>> {
    let version = module.version();
    match platform::find(tx, &module.id, version, false).await.map_err(one)? {
        Some(stored) if stored.origin == Origin::Distribution && stored.same_files(&module.files) => Ok(Some(stored)),
        Some(_) => Err(one(format!(
            "module {} {version} is already registered with other content: bump its version",
            module.id
        ))),
        None => Ok(None),
    }
}

/// [`register`]'s work. The caller holds [`SEED_LOCK`]: the set read here stays the registry's
/// until the install at the end.
async fn register_with(
    db: &Db,
    emitter: &Emitter,
    module: &SeedModule,
    edge: Edge,
    items: &mut Vec<Item>,
) -> Result<(), Vec<String>> {
    let set = with_module(db, module).await?;
    let outside = !seed::index().contains(&module.id.as_str());
    if outside && module.route_policies().is_some() {
        return Err(one(format!(
            "module {}: a module outside core's index ships no {}",
            module.id,
            seed::ROUTE_POLICIES
        )));
    }
    let packages: Vec<_> = set.iter().map(|m| m.metadata().clone()).collect();
    let registry = crate::wiring::registry_of(packages, core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT)?;
    let at = |problem: String| format!("module {}: {problem}", module.id);
    let mine = seed::packages_of(&registry, &set)?
        .into_iter()
        .find(|p| p.key() == module.id)
        .ok_or_else(|| one(at("its package is not in the set".to_owned())))?;
    let routes = crate::edge::module_routes_file(module)?;
    // Refused before anything is written: the same id and version with other bytes.
    let mut tx = db.begin_platform_read(store::REGISTRY_READ).await.map_err(one)?;
    stored(&mut tx, module).await?;
    tx.commit().await.map_err(one)?;
    // Content first, row last: a stored row means its content is there. Rerun, it writes nothing.
    {
        let mut content = Vec::new();
        let loader = Loader::new(Arc::new(registry.clone()), emitter.clone());
        loader
            .apply_package_platform_content(db, &mine, &mut content)
            .await
            .map_err(|e| one(at(e.to_string())))?;
        let failed: Vec<String> = content
            .iter()
            .filter(|i| i.action == Action::Failed)
            .map(|i| {
                at(format!(
                    "platform {} {}: {}",
                    i.resource.as_deref().unwrap_or_default(),
                    i.natural_key,
                    i.error.as_deref().unwrap_or("failed")
                ))
            })
            .collect();
        items.append(&mut content);
        if !failed.is_empty() {
            return Err(failed);
        }
        if let Some(file) = routes.filter(|_| edge == Edge::Register) {
            let outcome = crate::edge::apply_routes(db, std::slice::from_ref(&file))
                .await
                .map_err(|f| f.iter().map(|l| at(l.to_string())).collect::<Vec<_>>())?;
            items.extend(outcome.items.into_iter().map(|route| Item {
                tenant: None,
                collection: None,
                resource: Some(crate::edge::ROUTES_RESOURCE.to_owned()),
                natural_key: route.route,
                action: match route.action {
                    crate::edge::RouteAction::Create => Action::Create,
                    crate::edge::RouteAction::Update => Action::Update,
                    crate::edge::RouteAction::Delete => Action::Deactivate,
                },
                error: None,
            }));
        }
        if edge == Edge::Register && module.route_policies().is_some() {
            let outcome = crate::edge::apply_policies(db, &crate::edge::route_policies_of(&set))
                .await
                .map_err(|f| f.iter().map(|l| at(l.to_string())).collect::<Vec<_>>())?;
            if outcome.changed {
                items.push(Item {
                    tenant: None,
                    collection: None,
                    resource: Some(crate::edge::POLICIES_RESOURCE.to_owned()),
                    natural_key: format!("v{}", outcome.version),
                    action: Action::Update,
                    error: None,
                });
            }
        }
    }
    let version = module.version();
    let key = format!("{}@{version}", module.id);
    let mut tx = db.begin_platform(TX).await.map_err(one)?;
    platform::serialize(&mut tx).await.map_err(one)?;
    let mut pending = Vec::new();
    // Kn-dev spec p5/17 C20: a platform module's routes are platform `edge_route` rows, written
    // in the version's transaction (its `ConfigChanged` reloads the edge's table).
    pending.extend(platform_routes_in(&mut tx, emitter, &module.id, platform_routes(module), items).await?);
    let action = match stored(&mut tx, module).await? {
        Some(row) if row.withdrawn => {
            platform::set_withdrawn(&mut tx, row.id, false, None)
                .await
                .map_err(one)?;
            pending.push(changed(emitter, &mut tx, row.id, ConfigChange::Updated, &["withdrawn"]).await?);
            Some(Action::Update)
        }
        Some(_) => None,
        None => {
            let id = Uuid::now_v7();
            let new = NewVersion {
                id,
                origin: Origin::Distribution,
                url: None,
                manifest: &module.manifest,
                files: &module.files,
                by: None,
            };
            platform::insert(&mut tx, &PgBlobs, &new).await.map_err(one)?;
            pending.push(changed(emitter, &mut tx, id, ConfigChange::Created, &[]).await?);
            Some(Action::Create)
        }
    };
    emitter.outbox().commit_platform(tx, pending).await.map_err(one)?;
    if let Some(action) = action {
        items.push(item(key, action));
    }
    if edge == Edge::Register {
        // Kn-dev spec p4/07 C27: core's own `load-core-metadata-package` ran before this seeder,
        // so the seeder installs the set with its module into every tenant, as that step does
        // (one `PlatformTx` per tenant whose install is not current, then `package_state`). Every
        // process reads the same set from the registry, so their package hashes agree.
        let mut report = Loader::new(Arc::new(registry), emitter.clone())
            .run(db, &|_| {})
            .await
            .map_err(|failures| failures.iter().map(|f| at(f.to_string())).collect::<Vec<_>>())?;
        items.append(&mut report.items);
    }
    Ok(())
}

/// The derived routes of `module`'s `module-routes.json` when its version serves every tenant
/// (kn-dev spec p5/17 C20: `core_modules::seed::serves_every_tenant`, whose check refused any
/// other version holding routes), compiled as spec p4/06 C3 has it; none otherwise.
pub fn platform_routes(module: &SeedModule) -> Vec<kn_routes::Route> {
    match &module.package.routes {
        Some(file) => seed::compile_platform_routes(&module.manifest, file),
        _ => Vec::new(),
    }
}

/// Makes the platform rows of owner `module:<module_id>` exactly `routes` in `tx`; the event's
/// receipt when anything changed, each change reported in `items`.
async fn platform_routes_in(
    tx: &mut PlatformTx<'_>,
    emitter: &Emitter,
    module_id: &str,
    routes: Vec<kn_routes::Route>,
    items: &mut Vec<Item>,
) -> Result<Option<PendingReceipt>, Vec<String>> {
    let owner = kn_routes::module::owner(module_id);
    let written = crate::edge::replace_routes_in(tx, emitter, std::slice::from_ref(&owner), routes)
        .await
        .map_err(|f| f.iter().map(|l| format!("module {module_id}: {l}")).collect::<Vec<_>>())?;
    items.extend(written.outcome.items.into_iter().map(|route| Item {
        tenant: None,
        collection: None,
        resource: Some(crate::edge::ROUTES_RESOURCE.to_owned()),
        natural_key: route.route,
        action: match route.action {
            crate::edge::RouteAction::Create => Action::Create,
            crate::edge::RouteAction::Update => Action::Update,
            crate::edge::RouteAction::Delete => Action::Deactivate,
        },
        error: None,
    }));
    Ok(written.pending)
}

/// Serve's startup task [`SEED_TASK`] (C23; kn-dev spec p4/07 D7). Once the seed is in place, it
/// warns about each native address (`KN_NATIVE_MODULE_URLS`) whose module no non-withdrawn
/// distribution version declares a native capability for (kn-dev spec p4/07 C16): such an
/// address is never called.
pub(crate) fn seed_check(
    db: Db,
    migrate_command: &'static str,
    native: core_modules::native::NativeAddresses,
) -> StartupTask {
    StartupTask::new(SEED_TASK, move || {
        let (db, native) = (db.clone(), native.clone());
        async move {
            check_seed(&db, migrate_command).await?;
            let mut read = Vec::new();
            for id in native.ids() {
                let version = core_modules::native::distribution_in(&db, id).await?;
                read.push((id.to_owned(), version.and_then(|v| v.manifest)));
            }
            for id in undeclared(&read) {
                tracing::warn!(
                    module = id,
                    variable = core_modules::native::ADDRESSES_VAR,
                    "a native address names a module that no distribution version declares a native capability for"
                );
            }
            Ok(())
        }
    })
}

/// Kn-dev spec p4/07 C16: the ids of `read` (an address's module and its distribution manifest)
/// whose manifest is missing or declares no native capability.
pub(crate) fn undeclared(read: &[(String, Option<serde_json::Value>)]) -> Vec<&str> {
    read.iter()
        .filter(|(_, manifest)| {
            !manifest
                .as_ref()
                .is_some_and(|m| core_modules::native::declares(m, core_modules::native::Capability::Any))
        })
        .map(|(id, _)| id.as_str())
        .collect()
}

/// Whether every version of core's index is stored with equal digests, and the modules outside the
/// index this process loaded at startup are the registry's non-withdrawn ones (D7).
pub async fn check_seed(db: &Db, migrate_command: &str) -> Result<(), BoxError> {
    let modules = seed::modules().map_err(|problems| problems.join("; "))?;
    check_versions(db, modules, migrate_command).await?;
    let mut tx = db.begin_platform_read(seed::DISTRIBUTION_READ).await?;
    let read = seed::read_distribution(&mut tx).await?;
    tx.commit().await?;
    let index = seed::index();
    let outside = |set: &[SeedModule]| -> Vec<String> {
        let others: Vec<SeedModule> = set
            .iter()
            .filter(|m| !index.contains(&m.id.as_str()))
            .cloned()
            .collect();
        seed::keys(&others)
    };
    let now = outside(&read);
    let served = outside(seed::distribution().map_err(|problems| problems.join("; "))?);
    if now != served {
        return Err(format!(
            "the registry's distribution modules are {now:?}, this process loaded {served:?} at start: \
             restart it once `{migrate_command}` has run"
        )
        .into());
    }
    Ok(())
}

/// Another service's startup task [`SEED_TASK`] (kn-dev spec p4/07 C27: kn-notify's serve waits for
/// its own version): not done until each of `modules` is stored with equal digests, naming
/// `migrate_command` while one is not.
pub fn version_check(db: Db, modules: Vec<SeedModule>, migrate_command: &'static str) -> StartupTask {
    let modules = Arc::new(modules);
    StartupTask::new(SEED_TASK, move || {
        let db = db.clone();
        let modules = modules.clone();
        async move { check_versions(&db, &modules, migrate_command).await }
    })
}

/// Whether each of `modules` is stored with equal digests (C23); a withdrawn one passes.
pub async fn check_versions(db: &Db, modules: &[SeedModule], migrate_command: &str) -> Result<(), BoxError> {
    let mut tx = db.begin_platform_read(store::REGISTRY_READ).await?;
    for module in modules {
        let version = module.version();
        match platform::find(&mut tx, &module.id, version, false).await? {
            Some(stored) if stored.origin == Origin::Distribution && stored.same_files(&module.files) => {}
            Some(_) => {
                return Err(format!(
                    "module registry behind: run `{migrate_command}` (module {} {version} is stored with other content)",
                    module.id
                )
                .into());
            }
            None => {
                return Err(format!(
                    "module registry behind: run `{migrate_command}` (module {} {version} is not seeded)",
                    module.id
                )
                .into());
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// A process's load of the distribution set (kn-dev spec p4/07 C28, D7), before the system
/// collection registry is built: serve's, `migrate`'s and each operator command's that builds the
/// registry (another service's runner too, kn-identity's bootstrap), so every process installs and
/// checks the same package hash. One platform read [`seed::DISTRIBUTION_READ`] of the registry's
/// non-withdrawn distribution versions, on its own connection and runtime (the services are built
/// synchronously), within the pool's acquire timeout. A database that is down or a schema that is
/// behind leaves the compiled index, and [`SEED_TASK`] then waits for a restart if the registry
/// holds modules outside it. Read at startup only: never reloaded.
pub fn load_distribution(database: &kn_config::Database) -> Result<(), BoxError> {
    let read = read_distribution_within(database, kn_db::DbOptions::default()).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "distribution modules not read from the registry: using core's index");
        Vec::new()
    });
    let set = seed::load(&read).map_err(|problems| problems.join("; "))?;
    tracing::info!(modules = ?seed::keys(set), "distribution modules");
    Ok(())
}

/// [`load_distribution`]'s read, answered or refused within `options.acquire_timeout`: connect,
/// read, close and the runtime's shutdown included. A `begin` that kn-db refuses past its acquire
/// limit leaves its connect running on the pool until the pool's own limit
/// ([`kn_db::ACQUIRE_TIMEOUT_CAP`]), and `close` waits for it: so the pool is closed only after a
/// read that succeeded, the whole read runs under the deadline, and the runtime is shut down
/// without waiting for its tasks (a DNS lookup in the blocking pool included).
pub(crate) fn read_distribution_within(
    database: &kn_config::Database,
    options: kn_db::DbOptions,
) -> Result<Vec<SeedModule>, BoxError> {
    let deadline = options.acquire_timeout;
    std::thread::scope(|scope| {
        scope
            .spawn(|| -> Result<Vec<SeedModule>, BoxError> {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                let read = runtime.block_on(async {
                    let read = async {
                        let db = Db::connect(database, options)?;
                        let mut tx = db.begin_platform_read(seed::DISTRIBUTION_READ).await?;
                        let read = seed::read_distribution(&mut tx).await?;
                        tx.commit().await?;
                        db.close().await;
                        Ok::<_, BoxError>(read)
                    };
                    tokio::time::timeout(deadline, read)
                        .await
                        .map_err(|_| BoxError::from(format!("no answer within {deadline:?}")))?
                });
                runtime.shutdown_background();
                read
            })
            .join()
            .map_err(|_| BoxError::from("the distribution read panicked"))?
    })
}

#[cfg(test)]
pub(crate) mod tests;
