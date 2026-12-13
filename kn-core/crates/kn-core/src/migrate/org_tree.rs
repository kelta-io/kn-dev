//! The org tree's migrate steps (kn-dev spec p9/01, **security path**):
//!
//! - `create-org-tree-roots` (R8): every tenant that is not `DECOMMISSIONED` and has no root gets
//!   one through `core_org_tree::create_root`, one `PlatformTx` per tenant. A tenant with its root
//!   is skipped, so a repeat writes nothing.
//! - `rewrite-tenant-isolation` (C6): every tenant data schema's `tenant_isolation` policies not
//!   yet in the init-plan form are rewritten, one `PlatformTx` per tenant, so no transaction holds
//!   more than one tenant's table locks. A policy in the form is left alone.
//!
//! - `create-root-assignments` (kn-dev spec p9/02 R4), after `create-org-tree-roots`: one
//!   `TenantTx` per tenant that is not `DECOMMISSIONED`. A tenant without a root fails. Every
//!   user with a `profile_id` and no root assignment gets one through R3's write path
//!   (`core_org_tree::assignments::write_root`, with its audit events; the projection already
//!   holds the value), then every PAT without a binding is bound to its user's root assignment,
//!   and a live one whose user has none is revoked with its marker. A repeat writes nothing.
//!
//! All list the tenants from the table (`migrate` has no registry), and each failure of a tenant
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
/// Kn-dev spec p9/02 R4's step.
pub(crate) const CREATE_ROOT_ASSIGNMENTS: &str = "create-root-assignments";
/// C6's step for the tenant data schemas.
pub(crate) const REWRITE_ISOLATION: &str = "rewrite-tenant-isolation";

const ROOTS_TX: &str = "migrate: create org tree roots";
/// The users of `$1` with a profile and no root assignment.
const WITHOUT_ROOT_ASSIGNMENT: &str = "SELECT u.id, u.profile_id FROM platform_user u \
     WHERE u.tenant_id = $1 AND u.profile_id IS NOT NULL AND NOT EXISTS ( \
       SELECT 1 FROM org_assignment a WHERE a.tenant_id = u.tenant_id AND a.user_id = u.id AND a.org_node_id = $1) \
     ORDER BY u.id";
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

/// Kn-dev spec p9/02 R4: the step `create-root-assignments`; each tenant's counts go to `out`.
pub(crate) fn create_root_assignments_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(CREATE_ROOT_ASSIGNMENTS, move |db| {
        let out = out.clone();
        Box::pin(async move { create_root_assignments(db, &*out).await })
    })
}

pub(crate) async fn create_root_assignments(db: &Db, out: &(dyn Fn(&str) + Send + Sync)) -> Result<(), Failures> {
    let tenants = tenants(db, CREATE_ROOT_ASSIGNMENTS).await?;
    if tenants.is_empty() {
        return Ok(());
    }
    let emitter = match emitter(db).await {
        Ok(emitter) => emitter,
        Err(e) => {
            let mut failures = Failures::new();
            failures.push(format!("{CREATE_ROOT_ASSIGNMENTS}: {e}"));
            return Err(failures);
        }
    };
    let mut failures = Failures::new();
    for tenant in tenants {
        match root_assignments(db, &emitter, &tenant).await {
            Ok((0, 0, 0)) => {}
            Ok((assignments, bound, revoked)) => {
                let line = serde_json::json!({
                    "kind": "item",
                    "step": CREATE_ROOT_ASSIGNMENTS,
                    "tenant": tenant.id.as_uuid(),
                    "assignments": assignments,
                    "patsBound": bound,
                    "patsRevoked": revoked,
                });
                out(&line.to_string());
            }
            Err(e) => failures.push(format!("{CREATE_ROOT_ASSIGNMENTS}: tenant {}: {e}", tenant.id)),
        }
    }
    failures.into_result()
}

/// One tenant's root assignments and PAT bindings, in one `TenantTx`. Answers how many
/// assignments it created, PATs it bound and PATs it revoked.
async fn root_assignments(
    db: &Db,
    emitter: &Emitter,
    tenant: &registry::Tenant,
) -> Result<(usize, u64, usize), BoxError> {
    let mut tx = db
        .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:migrate/org_tree"))
        .await?;
    let root: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $1)")
        .bind(tenant.id.as_uuid())
        .fetch_one(tx.conn())
        .await?;
    if !root {
        return Err(format!("tenant {} has no org tree root", tenant.id).into());
    }
    // The users write's guard: every assignment write bumps the tenant's identity revision.
    tx.security_metadata_exclusive(tenant.id).await?;
    let users: Vec<(uuid::Uuid, uuid::Uuid)> = sqlx::query_as(WITHOUT_ROOT_ASSIGNMENT)
        .bind(tenant.id.as_uuid())
        .fetch_all(tx.conn())
        .await?;
    let queue = emitter.audit().ok_or("the step's emitter has no audit queue")?;
    let writer = core_org_tree::assignments::Writer {
        actor: &Actor::MIGRATE,
        correlation_id: None,
        client: None,
        emitter,
        queue,
    };
    let mut pending = Vec::new();
    for (user, profile) in &users {
        let mut write = core_metadata::store::Tx::Tenant(&mut tx);
        pending.extend(core_org_tree::assignments::write_root(&writer, &mut write, *user, Some(*profile)).await?);
    }
    let audit = core_identity_data::pats::Audit {
        queue,
        correlation_id: None,
        client: None,
    };
    let (bound, revoked_count, revoked) =
        core_identity_data::pats::bind_to_roots(&mut tx, emitter.outbox(), &audit, &Actor::MIGRATE).await?;
    pending.extend(revoked);
    emitter.outbox().commit(tx, pending).await?;
    Ok((users.len(), bound, revoked_count))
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
