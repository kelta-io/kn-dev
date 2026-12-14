//! Quota counters at the operator's hand (kn-dev spec p9/11 R10, R34; **security path**):
//!
//! - the `migrate` step `build-quota-meters`: every tenant's active quota whose counter was never
//!   built (a member quota from before p9/11, R34) gets its meter, one `TenantTx` per tenant on the
//!   root binding. A repeat builds nothing.
//! - [`api`]: `GET /{slug}/api/org-node-usage` (R23–R25, R27), a node's meters.
//! - `kn-core org-tree recount-usage <tenant-slug>` (`kn org-tree recount-usage`): rebuilds one
//!   tenant's counters, the seat counters and every active quota's, for a counter that drifted.
//!
//! Both write the counters only through kn-db's `DdlOp::RebuildSeatMeters` and
//! `DdlOp::RebuildNodeMeter` (`core_metadata::quota::node::meters::recount`), so no Rust here
//! names `org_node_usage` (`scans::org_node_usage_has_no_rust_writer`).

pub mod api;

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use clap::Subcommand;
use core_metadata::Tx;
use core_metadata::quota::node::meters::{self, Kind, Recounted};
use core_model::SystemCollectionRegistry;
use core_tenancy::registry::read_by_slug;
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, DdlOp, NodeBinding, TenantScope};
use kn_service::BoxError;
use kn_settings::View;

use crate::collections::{DDL_LOCK_TIMEOUT_DEFAULT, DDL_LOCK_TIMEOUT_KEY, tenant_scopes};

/// The `migrate` step.
pub const BUILD_QUOTA_METERS: &str = "build-quota-meters";

/// `kn-core org-tree …`: `DATABASE_*` only.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum OrgTreeCommand {
    /// Rebuild a tenant's quota counters (seats, portal seats, every active quota's) from its
    /// rows, under a share lock on each counted table. For a counter that drifted.
    RecountUsage {
        /// The tenant, by slug.
        tenant: String,
    },
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Node => "node-quotas",
        Kind::Member => "member-quotas",
    }
}

async fn lock_timeout(db: &Db) -> Duration {
    let settings = core_settings::layers::job_registry(db).await;
    View::new(Arc::new(settings), None).millis_or(DDL_LOCK_TIMEOUT_KEY, DDL_LOCK_TIMEOUT_DEFAULT)
}

/// Builds or rebuilds one tenant's counters in one transaction: the seat counters when `seats`,
/// and the active quotas' (only those never built when `missing_only`).
pub async fn recount_tenant(
    db: &Db,
    registry: &SystemCollectionRegistry,
    scope: &TenantScope,
    lock_timeout: Duration,
    seats: bool,
    missing_only: bool,
) -> Result<Vec<Recounted>, BoxError> {
    let mut tx = db.begin_tenant(scope, NodeBinding::root("kn-core:node_usage")).await?;
    if seats {
        core_storage::engine::apply(&mut tx, lock_timeout, &[DdlOp::RebuildSeatMeters]).await?;
    }
    let done = meters::recount(registry, &mut Tx::Tenant(&mut tx), lock_timeout, missing_only).await?;
    tx.commit().await?;
    Ok(done)
}

/// The step [`BUILD_QUOTA_METERS`]; each built counter is a report line on `out`.
pub fn build_quota_meters_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    let registry = crate::wiring::registry().map(Arc::new);
    Step::new(BUILD_QUOTA_METERS, move |db| {
        let (registry, out) = (registry.clone(), out.clone());
        Box::pin(async move {
            let registry = match registry {
                Ok(registry) => registry,
                Err(problems) => {
                    let mut failures = Failures::new();
                    for problem in problems {
                        failures.push(problem);
                    }
                    return failures.into_result();
                }
            };
            let lock_timeout = lock_timeout(db).await;
            let mut failures = Failures::new();
            for scope in tenant_scopes(db).await? {
                match recount_tenant(db, &registry, &scope, lock_timeout, false, true).await {
                    Ok(done) => {
                        for counter in done {
                            out(&serde_json::json!({
                                "kind": "item",
                                "step": BUILD_QUOTA_METERS,
                                "tenant": scope.id().to_string(),
                                "action": "CREATE",
                                "type": kind_name(counter.kind),
                                "quota": counter.name,
                                "table": counter.table,
                            })
                            .to_string());
                        }
                    }
                    Err(error) => failures.push(format!("{BUILD_QUOTA_METERS}: tenant {}: {error}", scope.id())),
                }
            }
            failures.into_result()
        })
    })
}

/// `org-tree recount-usage <slug>`: `Ok(false)` for an unknown tenant.
pub async fn recount_usage(
    db: &Db,
    registry: &SystemCollectionRegistry,
    slug: &str,
    out: &mut dyn Write,
) -> Result<bool, BoxError> {
    let mut lookup = db.begin_platform("org-tree-recount").await?;
    let tenant = read_by_slug(&mut lookup, slug).await?;
    lookup.commit().await?;
    let Some(tenant) = tenant else {
        writeln!(out, "no tenant {slug:?}")?;
        return Ok(false);
    };
    let lock_timeout = lock_timeout(db).await;
    let done = recount_tenant(db, registry, &tenant.scope(), lock_timeout, true, false).await?;
    writeln!(out, "recounted seats and portal-seats for tenant {slug}")?;
    for counter in done {
        match counter.table {
            Some(table) => writeln!(out, "recounted {} {} on {table}", kind_name(counter.kind), counter.name)?,
            None => writeln!(
                out,
                "emptied {} {}: its collection is gone",
                kind_name(counter.kind),
                counter.name
            )?,
        }
    }
    Ok(true)
}
