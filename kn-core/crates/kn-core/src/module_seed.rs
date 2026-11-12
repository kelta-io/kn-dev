//! The distribution's module seed in the platform registry (spec p4/01 C21–C23).
//!
//! - [`SEED_STEP`], `kn migrate`'s step `seed-module-registry` (after `load-core-metadata-package`,
//!   where `load-system-module-packages` was): checks every seeded module ([`core_modules::seed`]),
//!   then the packages (`platform_package_problems`, one owner per setting namespace). In one
//!   `PlatformTx` per module it stores the `module_version` row (`origin: distribution`, no URL) and
//!   its blobs, with `kn.config.module-versions.changed`. The same id and version with other digests
//!   fails the step: "module <id> <version> is already registered with other content: bump its
//!   version". A distribution version the seed no longer has is withdrawn, never deleted. It then
//!   applies each package's platform content as before (one `PlatformTx` per resource and package).
//! - [`SEED_TASK`], serve's startup task `module registry seed`: not done until every embedded seed
//!   version is stored with equal digests, and it names the migrate command while it is not. A
//!   withdrawn seed version still passes, so a pod with an older seed serves during a rollout.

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

/// The step [`SEED_STEP`]; its report goes to `out` as the loader's JSON lines.
pub fn seed_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(SEED_STEP, move |db| {
        let out = out.clone();
        Box::pin(async move {
            let registry = crate::wiring::registry().map_err(failures)?;
            let modules = seed::modules().map_err(failures)?;
            let packages = seed::packages_of(&registry, modules).map_err(failures)?;
            let outbox = Outbox::connect(db)
                .await
                .map_err(|e| failures(one(format!("outbox: {e}"))))?;
            let emitter = Emitter::new(outbox, || None);
            let mut report = Report::default();
            seed_registry(db, &emitter, modules, &mut report.items)
                .await
                .map_err(failures)?;
            let loader = Loader::new(Arc::new(registry), emitter);
            for package in &packages {
                loader
                    .apply_package_platform_content(db, package, &mut report.items)
                    .await
                    .map_err(|e| failures(one(format!("module {}: {e}", package.key()))))?;
            }
            for line in report.lines_of(SEED_STEP) {
                out(&line);
            }
            let failed = report.failures();
            if failed.iter().next().is_some() {
                return Err(failed);
            }
            Ok(())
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

/// Stores each seeded version (C22), then withdraws the distribution versions the seed dropped.
pub async fn seed_registry(
    db: &Db,
    emitter: &Emitter,
    modules: &[SeedModule],
    items: &mut Vec<Item>,
) -> Result<(), Vec<String>> {
    let blobs = PgBlobs;
    let mut seeded = BTreeSet::new();
    for module in modules {
        let version = module.version();
        seeded.insert((module.id.to_owned(), version.to_owned()));
        let key = format!("{}@{version}", module.id);
        let mut tx = db.begin_platform(TX).await.map_err(one)?;
        platform::serialize(&mut tx).await.map_err(one)?;
        let mut pending = Vec::new();
        let action = match platform::find(&mut tx, module.id, version, false).await.map_err(one)? {
            Some(stored) if stored.origin == Origin::Distribution && stored.same_files(&module.files) => {
                if stored.withdrawn {
                    platform::set_withdrawn(&mut tx, stored.id, false, None)
                        .await
                        .map_err(one)?;
                    pending.push(changed(emitter, &mut tx, stored.id, ConfigChange::Updated, &["withdrawn"]).await?);
                    Some(Action::Update)
                } else {
                    None
                }
            }
            Some(_) => {
                return Err(one(format!(
                    "module {} {version} is already registered with other content: bump its version",
                    module.id
                )));
            }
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
                platform::insert(&mut tx, &blobs, &new).await.map_err(one)?;
                pending.push(changed(emitter, &mut tx, id, ConfigChange::Created, &[]).await?);
                Some(Action::Create)
            }
        };
        emitter.outbox().commit_platform(tx, pending).await.map_err(one)?;
        if let Some(action) = action {
            items.push(item(key, action));
        }
    }
    let mut tx = db.begin_platform(TX).await.map_err(one)?;
    platform::serialize(&mut tx).await.map_err(one)?;
    let mut pending = Vec::new();
    for (id, module_id, version) in platform::distribution(&mut tx).await.map_err(one)? {
        if seeded.contains(&(module_id.clone(), version.clone())) {
            continue;
        }
        platform::set_withdrawn(&mut tx, id, true, None).await.map_err(one)?;
        pending.push(changed(emitter, &mut tx, id, ConfigChange::Updated, &["withdrawn"]).await?);
        items.push(item(format!("{module_id}@{version}"), Action::Deactivate));
    }
    emitter.outbox().commit_platform(tx, pending).await.map_err(one)?;
    Ok(())
}

/// Serve's startup task [`SEED_TASK`] (C23).
pub(crate) fn seed_check(db: Db, migrate_command: &'static str) -> StartupTask {
    StartupTask::new(SEED_TASK, move || {
        let db = db.clone();
        async move { check_seed(&db, migrate_command).await }
    })
}

/// Whether every embedded seed version is stored with equal digests.
pub async fn check_seed(db: &Db, migrate_command: &str) -> Result<(), BoxError> {
    let modules = seed::modules().map_err(|problems| problems.join("; "))?;
    let mut tx = db.begin_platform_read(store::REGISTRY_READ).await?;
    for module in modules {
        let version = module.version();
        match platform::find(&mut tx, module.id, version, false).await? {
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

#[cfg(test)]
mod tests;
