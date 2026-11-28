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
async fn tenant_scopes(db: &Db) -> Result<Vec<TenantScope>, Failures> {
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
            let lock_timeout =
                View::new(Arc::new(settings), None).millis_or(DDL_LOCK_TIMEOUT_KEY, DDL_LOCK_TIMEOUT_DEFAULT);
            core_storage::reconcile::run(db, &registry, &scopes, lock_timeout, &*out)
                .await
                .map(drop)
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
                    let mut tx = db.begin_tenant(&scope).await?;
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
                let mut tx = db.begin_tenant(&scope).await?;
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
