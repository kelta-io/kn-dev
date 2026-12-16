//! The core service's part of user collections (spec p1/07): the tenants the user-collection
//! registry and the reconcile step read, and the `migrate` step `reconcile-collection-tables`.

use std::sync::Arc;
use std::time::Duration;

use core_settings::TenantScopes as _;
use core_storage::TenantSource;
use core_tenancy::TenantRegistry;
use core_tenancy::registry::{self, REGISTRY_TX};
use futures::future::BoxFuture;
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, TenantId, TenantScope};
use kn_service::TenantStatus;
use kn_settings::View;

/// `metadata.ddl.lock-timeout-ms`.
pub const DDL_LOCK_TIMEOUT_KEY: &str = "metadata.ddl.lock-timeout-ms";

/// Its seeded default.
pub const DDL_LOCK_TIMEOUT_DEFAULT: Duration = Duration::from_millis(5000);

/// The tenants whose user collections are loaded: every tenant the registry holds that is not
/// `DECOMMISSIONED` (as the package install considers them).
#[derive(Clone, Debug)]
pub struct Scopes(pub TenantRegistry);

impl TenantSource for Scopes {
    fn all(&self) -> BoxFuture<'_, Result<Vec<TenantScope>, String>> {
        Box::pin(async move {
            Ok(self
                .0
                .snapshot()
                .iter()
                .filter(|t| t.status != TenantStatus::Decommissioned)
                .map(|t| t.scope())
                .collect())
        })
    }

    fn scope(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<TenantScope>, String>> {
        Box::pin(async move { self.0.scope(tenant).await.map_err(|e| e.to_string()) })
    }
}

/// Every tenant not `DECOMMISSIONED`, read from the table (`migrate` has no registry).
pub(crate) async fn tenant_scopes(db: &Db) -> Result<Vec<TenantScope>, Failures> {
    let failure = |e: &dyn std::fmt::Display| {
        let mut failures = Failures::new();
        failures.push(format!("list tenants: {e}"));
        failures
    };
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let tenants = registry::read_all(&mut tx).await.map_err(|e| failure(&e))?;
    tx.rollback().await?;
    Ok(tenants
        .into_iter()
        .filter(|t| t.status != TenantStatus::Decommissioned)
        .map(|t| t.scope())
        .collect())
}

/// The `migrate` step [`core_storage::reconcile::STEP`], listed right after the package install:
/// every tenant's user tables brought up to their definitions, one `TenantTx` per tenant (spec
/// p1/07 Q9). The lock timeout is the platform value of `metadata.ddl.lock-timeout-ms`. The
/// report goes to `out`.
pub fn reconcile_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    let registry = match crate::wiring::registry() {
        Ok(registry) => Arc::new(registry),
        Err(problems) => {
            return Step::new(core_storage::reconcile::STEP, move |_db| {
                let problems = problems.clone();
                Box::pin(async move {
                    let mut failures = Failures::new();
                    for problem in problems {
                        failures.push(problem);
                    }
                    failures.into_result()
                })
            });
        }
    };
    Step::new(core_storage::reconcile::STEP, move |db| {
        let (registry, out) = (registry.clone(), out.clone());
        Box::pin(async move {
            let scopes = tenant_scopes(db).await?;
            let settings = core_settings::layers::job_registry(db).await;
            let settings = Arc::new(settings);
            let lock_timeout =
                View::new(settings.clone(), None).millis_or(DDL_LOCK_TIMEOUT_KEY, DDL_LOCK_TIMEOUT_DEFAULT);
            let report = core_storage::reconcile::run(db, &registry, &scopes, lock_timeout, &*out)
                .await
                .map(drop);
            // Kn-dev spec p10/17 R36: the published analytics schemas against their contracts.
            let platform = View::new(settings, None);
            let limits = core_analytics::reconcile::step_limits(
                platform.get_or("analytics.enabled", false),
                i64::try_from(platform.u64_or("analytics.index.sync-rows", 5_000_000)).unwrap_or(i64::MAX),
            );
            core_analytics::reconcile::run(db, &registry, &scopes, lock_timeout, &limits, &*out).await;
            report
        })
    })
}

/// The `migrate` step `rich-text-ast` (kn-dev spec ops/ui-portability R31): every tenant's
/// `text` column of a field whose entry names a codec becomes its `jsonb` documents, one
/// `TenantTx` per tenant. It runs before `reconcile-collection-tables`, which reports such a column
/// `FAILED` (a column of another type than its field's).
pub fn codec_columns_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    let registry = match crate::wiring::registry() {
        Ok(registry) => Arc::new(registry),
        Err(problems) => {
            return Step::new(core_storage::codec_columns::STEP, move |_db| {
                let problems = problems.clone();
                Box::pin(async move {
                    let mut failures = Failures::new();
                    for problem in problems {
                        failures.push(problem);
                    }
                    failures.into_result()
                })
            });
        }
    };
    Step::new(core_storage::codec_columns::STEP, move |db| {
        let (registry, out) = (registry.clone(), out.clone());
        Box::pin(async move {
            let scopes = tenant_scopes(db).await?;
            let settings = core_settings::layers::job_registry(db).await;
            let lock_timeout =
                View::new(Arc::new(settings), None).millis_or(DDL_LOCK_TIMEOUT_KEY, DDL_LOCK_TIMEOUT_DEFAULT);
            core_storage::codec_columns::run(db, &registry, &scopes, lock_timeout, &*out)
                .await
                .map(drop)
        })
    })
}

/// The `migrate` step `enqueue-search-reindex` (spec p2/32 §9.7): one reindex job for each tenant
/// that has user collections and has never been indexed, one `TenantTx` per tenant. It runs after
/// `provision-streams` created the search consumer's durable, so no record write falls between
/// the job and the consumer. A rerun adds nothing.
pub const ENQUEUE_SEARCH_REINDEX: &str = "enqueue-search-reindex";

/// The step [`ENQUEUE_SEARCH_REINDEX`]; each job goes to `out`.
pub fn enqueue_search_reindex_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(ENQUEUE_SEARCH_REINDEX, move |db| {
        let out = out.clone();
        Box::pin(async move {
            let mut failures = Failures::new();
            for scope in tenant_scopes(db).await? {
                let added = async {
                    let mut tx = db
                        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:collections"))
                        .await?;
                    let job = core_storage::search::enqueue_first(&mut tx).await?;
                    tx.commit().await?;
                    Ok::<_, kn_db::DbError>(job)
                }
                .await;
                match added {
                    // A report line (spec p1/03 → Report format): `kind` and `step`, so the
                    // report's readers take it with every other step's items.
                    Ok(Some(job)) => out(&serde_json::json!({
                        "kind": "item",
                        "step": ENQUEUE_SEARCH_REINDEX,
                        "tenant": scope.id().to_string(),
                        "action": "CREATE",
                        "job": job.to_string(),
                    })
                    .to_string()),
                    Ok(None) => {}
                    Err(error) => failures.push(format!("{ENQUEUE_SEARCH_REINDEX}: tenant {}: {error}", scope.id())),
                }
            }
            failures.into_result()
        })
    })
}

#[cfg(test)]
mod it;
#[cfg(test)]
mod tests;

/// The `migrate` step `check-reserved-collection-names` (spec p1/08 finding 22): reports each
/// tenant collection whose name a release reserves (tenant id, collection) and fails, so a
/// release that reserves a new prefix cannot ship over a tenant's collection of that name.
pub const RESERVED_NAMES_STEP: &str = "check-reserved-collection-names";

/// The step [`RESERVED_NAMES_STEP`], one `TenantTx` per tenant; each collision goes to `out`.
pub fn reserved_names_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(RESERVED_NAMES_STEP, move |db| {
        let out = out.clone();
        Box::pin(async move {
            let reserved: std::collections::BTreeSet<String> = crate::wiring::reserved_segments().into_iter().collect();
            let mut failures = Failures::new();
            for scope in tenant_scopes(db).await? {
                let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await?;
                let collections = core_storage::definition::load_all(&mut tx).await;
                tx.rollback().await?;
                let collections = match collections {
                    Ok(collections) => collections,
                    Err(error) => {
                        failures.push(format!("tenant {}: read collections: {error}", scope.id()));
                        continue;
                    }
                };
                let names = collections.into_iter().map(|c| (scope.id(), c.name));
                for (tenant, name) in core_api::routes::collisions(&reserved, names) {
                    let line = serde_json::json!({
                        "step": RESERVED_NAMES_STEP,
                        "tenantId": tenant.as_uuid().to_string(),
                        "collection": name,
                        "problem": "the name is reserved",
                    });
                    out(&line.to_string());
                    failures.push(format!("tenant {tenant}: collection {name} takes a reserved name"));
                }
            }
            failures.into_result()
        })
    })
}

/// The `migrate` step of kn-dev spec p8/09 R1a: no tenant has a user collection named like a
/// system collection of the package this version installs. It runs before
/// `load-core-metadata-package`, so the package is never installed over a collision.
pub const SYSTEM_NAMES_STEP: &str = "check-system-name-collisions";

/// The startup task of the same check (R1a): `serve` stays not ready while a collision exists.
pub const SYSTEM_NAMES_TASK: &str = "system name collisions";

/// R1a's set: the package's system collection names minus the kernel's. It is not
/// `wiring::reserved_segments()`, which stays package check 2's input.
pub fn system_names(registry: &core_model::SystemCollectionRegistry) -> std::collections::BTreeSet<String> {
    let kernel: std::collections::BTreeSet<String> =
        core_model::kernel::collections().into_iter().map(|c| c.name).collect();
    registry
        .collections()
        .iter()
        .map(|c| c.name().to_owned())
        .filter(|name| !kernel.contains(name))
        .collect()
}

/// One tenant's user collection that takes a system name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemNameCollision {
    /// The tenant's id.
    pub tenant: TenantId,
    /// The tenant's slug.
    pub slug: String,
    /// The user collection's name.
    pub collection: String,
}

impl std::fmt::Display for SystemNameCollision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "tenant {}: user collection {} takes the name of a system collection; rename it first",
            self.slug, self.collection
        )
    }
}

/// Every collision of `names`, reading each tenant's user collections in its own `TenantTx`
/// (rule 4). A tenant whose collections cannot be read is a failure, never a pass.
pub async fn system_name_collisions(
    db: &Db,
    names: &std::collections::BTreeSet<String>,
) -> Result<Vec<SystemNameCollision>, Failures> {
    let tenants = {
        let mut tx = db.begin_platform(REGISTRY_TX).await?;
        let tenants = registry::read_all(&mut tx).await;
        tx.rollback().await?;
        tenants.map_err(|e| {
            let mut failures = Failures::new();
            failures.push(format!("list tenants: {e}"));
            failures
        })?
    };
    let mut found = Vec::new();
    let mut failures = Failures::new();
    for tenant in tenants.into_iter().filter(|t| t.status != TenantStatus::Decommissioned) {
        let scope = tenant.scope();
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await?;
        let collections = core_storage::definition::load_all(&mut tx).await;
        tx.rollback().await?;
        match collections {
            Ok(collections) => {
                found.extend(
                    collections
                        .into_iter()
                        .filter(|c| names.contains(&c.name))
                        .map(|c| SystemNameCollision {
                            tenant: tenant.id,
                            slug: tenant.slug.clone(),
                            collection: c.name,
                        }),
                )
            }
            Err(error) => failures.push(format!("tenant {}: read collections: {error}", tenant.slug)),
        }
    }
    failures.into_result()?;
    found.sort_by(|a, b| (&a.slug, &a.collection).cmp(&(&b.slug, &b.collection)));
    Ok(found)
}

/// The step [`SYSTEM_NAMES_STEP`] over `names`; each collision goes to `out` and fails the step.
pub fn system_names_step_with(names: std::collections::BTreeSet<String>, out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    let names = Arc::new(names);
    Step::new(SYSTEM_NAMES_STEP, move |db| {
        let (names, out) = (names.clone(), out.clone());
        Box::pin(async move {
            let mut failures = Failures::new();
            for collision in system_name_collisions(db, &names).await? {
                let line = serde_json::json!({
                    "step": SYSTEM_NAMES_STEP,
                    "tenantId": collision.tenant.as_uuid().to_string(),
                    "tenant": collision.slug,
                    "collection": collision.collection,
                    "problem": "the name is a system collection's",
                });
                out(&line.to_string());
                failures.push(collision.to_string());
            }
            failures.into_result()
        })
    })
}

/// The step [`SYSTEM_NAMES_STEP`] over the embedded package's names. A package that fails its
/// checks fails here with its problems, as the package load would.
pub fn system_names_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    match crate::wiring::registry() {
        Ok(registry) => system_names_step_with(system_names(&registry), out),
        Err(problems) => Step::new(SYSTEM_NAMES_STEP, move |_db| {
            let problems = problems.clone();
            Box::pin(async move {
                let mut failures = Failures::new();
                for problem in problems {
                    failures.push(problem);
                }
                failures.into_result()
            })
        }),
    }
}

/// The startup task [`SYSTEM_NAMES_TASK`] (R1a): it fails, and is retried, while any tenant has
/// a user collection named like a system collection, logging each one, so a skipped `migrate`
/// never leaves the system collection served in place of the tenant's.
pub fn system_names_check(
    db: Db,
    names: std::collections::BTreeSet<String>,
    migrate_command: &'static str,
) -> kn_service::StartupTask {
    let names = Arc::new(names);
    kn_service::StartupTask::new(SYSTEM_NAMES_TASK, move || {
        let (db, names) = (db.clone(), names.clone());
        async move { system_names_ready(&db, &names, migrate_command).await }
    })
}

/// One attempt of [`SYSTEM_NAMES_TASK`]: `Ok` only when no tenant has a collision.
pub(crate) async fn system_names_ready(
    db: &Db,
    names: &std::collections::BTreeSet<String>,
    migrate_command: &str,
) -> Result<(), kn_service::BoxError> {
    let collisions = system_name_collisions(db, names)
        .await
        .map_err(|failures| kn_service::BoxError::from(failures.to_string()))?;
    if collisions.is_empty() {
        return Ok(());
    }
    for collision in &collisions {
        tracing::error!(
            tenant = %collision.slug,
            collection = %collision.collection,
            "a user collection takes the name of a system collection"
        );
    }
    let named: Vec<String> = collisions.iter().map(ToString::to_string).collect();
    Err(format!("{}; rename each, then run `{migrate_command}`", named.join("; ")).into())
}
