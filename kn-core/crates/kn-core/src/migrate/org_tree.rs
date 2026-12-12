//! The org tree's migrate steps (kn-dev spec p9/01, **security path**):
//!
//! - `create-org-tree-roots` (R8): every tenant that is not `DECOMMISSIONED` and has no root gets
//!   one through `core_org_tree::create_root`, one `PlatformTx` per tenant. A tenant with its root
//!   is skipped, so a repeat writes nothing.
//! - `rewrite-tenant-isolation` (C6): every tenant data schema's `tenant_isolation` policies not
//!   yet in the init-plan form are rewritten, one `PlatformTx` per tenant, so no transaction holds
//!   more than one tenant's table locks. A policy in the form is left alone.
//!
//! Both list the tenants from the table (`migrate` has no registry), and each failure of a tenant
//! is reported once the others ran.

use core_metadata::Actor;
use core_outbox::Emitter;
use core_tenancy::registry::{self, REGISTRY_TX};
use kn_db::Db;
use kn_db::migrate::{Failures, Step};
use kn_outbox::Outbox;
use kn_service::{BoxError, TenantStatus};
use std::sync::Arc;

/// R8's step.
pub(crate) const CREATE_ROOTS: &str = "create-org-tree-roots";
/// C6's step for the tenant data schemas.
pub(crate) const REWRITE_ISOLATION: &str = "rewrite-tenant-isolation";

const ROOTS_TX: &str = "migrate: create org tree roots";
const ISOLATION_TX: &str = "migrate: rewrite tenant isolation";

/// Every tenant not `DECOMMISSIONED`: its scope and its name.
async fn tenants(db: &Db, step: &str) -> Result<Vec<registry::Tenant>, Failures> {
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let tenants = match registry::read_all(&mut tx).await {
        Ok(tenants) => tenants,
        Err(e) => {
            let mut failures = Failures::new();
            failures.push(format!("{step}: list tenants: {e}"));
            return Err(failures);
        }
    };
    tx.rollback().await?;
    Ok(tenants
        .into_iter()
        .filter(|t| t.status != TenantStatus::Decommissioned)
        .collect())
}

/// R8: the step `create-org-tree-roots`; each root's line goes to `out`.
pub(crate) fn create_roots_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(CREATE_ROOTS, move |db| {
        let out = out.clone();
        Box::pin(async move { create_roots(db, &*out).await })
    })
}

pub(crate) async fn create_roots(db: &Db, out: &(dyn Fn(&str) + Send + Sync)) -> Result<(), Failures> {
    let tenants = tenants(db, CREATE_ROOTS).await?;
    if tenants.is_empty() {
        return Ok(());
    }
    let emitter = match emitter(db).await {
        Ok(emitter) => emitter,
        Err(e) => {
            let mut failures = Failures::new();
            failures.push(format!("{CREATE_ROOTS}: {e}"));
            return Err(failures);
        }
    };
    let mut failures = Failures::new();
    for tenant in tenants {
        match create_root(db, &emitter, &tenant).await {
            Ok(true) => {
                let line = serde_json::json!({
                    "kind": "item",
                    "step": CREATE_ROOTS,
                    "tenant": tenant.id.as_uuid(),
                    "action": "created",
                });
                out(&line.to_string());
            }
            Ok(false) => {}
            Err(e) => failures.push(format!("{CREATE_ROOTS}: tenant {}: {e}", tenant.id)),
        }
    }
    failures.into_result()
}

/// The emitter of the step's audit events: core's outbox and audit queue.
async fn emitter(db: &Db) -> Result<Emitter, BoxError> {
    let audit = crate::audit::outbox();
    audit.load(db).await?;
    Ok(Emitter::new(Outbox::connect(db).await?, || None).with_audit(crate::audit::queue(audit)))
}

/// One tenant's root, unless it has one. Answers whether it wrote it.
async fn create_root(db: &Db, emitter: &Emitter, tenant: &registry::Tenant) -> Result<bool, BoxError> {
    let mut tx = db.begin_platform(ROOTS_TX).await?;
    if core_org_tree::has_root(&mut tx, tenant.id).await? {
        tx.rollback().await?;
        return Ok(false);
    }
    let queue = emitter.audit().ok_or("the step's emitter has no audit queue")?;
    let audit = core_org_tree::RootAudit {
        queue,
        actor: &Actor::MIGRATE,
        correlation_id: None,
        client: None,
    };
    let pending = core_org_tree::create_root(&mut tx, tenant.id, &tenant.name, audit).await?;
    emitter.outbox().commit_platform(tx, vec![pending]).await?;
    Ok(true)
}

/// C6: the step `rewrite-tenant-isolation`; each rewritten table's line goes to `out`.
pub(crate) fn rewrite_isolation_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(REWRITE_ISOLATION, move |db| {
        let out = out.clone();
        Box::pin(async move { rewrite_isolation(db, &*out).await })
    })
}

pub(crate) async fn rewrite_isolation(db: &Db, out: &(dyn Fn(&str) + Send + Sync)) -> Result<(), Failures> {
    let mut failures = Failures::new();
    for tenant in tenants(db, REWRITE_ISOLATION).await? {
        let scope = tenant.scope();
        let schema = scope.data_schema().clone();
        let rewritten = async {
            let mut tx = db.begin_platform(ISOLATION_TX).await?;
            let tables = tx.rewrite_tenant_isolation(&schema).await?;
            tx.commit().await?;
            Ok::<_, kn_db::DbError>(tables)
        }
        .await;
        match rewritten {
            Ok(tables) => {
                for table in tables {
                    let line = serde_json::json!({
                        "kind": "item",
                        "step": REWRITE_ISOLATION,
                        "tenant": tenant.id.as_uuid(),
                        "table": format!("{}.{table}", schema.as_str()),
                        "action": "updated",
                    });
                    out(&line.to_string());
                }
            }
            Err(e) => failures.push(format!("{REWRITE_ISOLATION}: tenant {}: {e}", tenant.id)),
        }
    }
    failures.into_result()
}
