//! The root of a tenant's org tree (kn-dev spec p9/01 R6–R8): written once, by [`create_root`],
//! outside the pipeline. No pipeline write creates a root (the `org-nodes` validator refuses the
//! type `root` and a missing parent for every actor), and `scans::only_create_root_inserts_a_root`
//! keeps every other `INSERT INTO org_node` out of the code.

use core_metadata::store::Tx;
use core_metadata::{Actor, WriteError};
use kn_audit::{AuditQueue, Client, Target};
use kn_db::{PlatformTx, TenantId};
use kn_outbox::PendingReceipt;

use crate::ROOT_TYPE;
use crate::audit::{CREATED, TARGET};
use crate::closure::failed;

/// Who wrote a root, for its `org-node.created` event (R7, R22).
#[derive(Clone, Copy, Debug)]
pub struct RootAudit<'a> {
    /// The tenant's audit queue (`Emitter::audit`).
    pub queue: &'a AuditQueue,
    /// The writer: the provisioning caller, or the platform for a migrate step.
    pub actor: &'a Actor,
    /// The request id, when a request provisions.
    pub correlation_id: Option<&'a str>,
    /// The request's client.
    pub client: Option<&'a Client>,
}

/// Whether `tenant` has its root.
pub async fn has_root(tx: &mut PlatformTx<'_>, tenant: TenantId) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $1)")
        .bind(tenant.as_uuid())
        .fetch_one(tx.conn())
        .await
}

/// Writes `tenant`'s root (R7): the node (id the tenant's, type `root`, `ACTIVE`, `name` the
/// tenant's name), its closure row `(root, root, 0)` and the audit event `org-node.created`. No
/// record event, no quota stage, no tree lock: with no root no node write can succeed. The `root`
/// type must be installed (the core package's install, before this).
pub async fn create_root(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    name: &str,
    audit: RootAudit<'_>,
) -> Result<PendingReceipt, WriteError> {
    let id = tenant.as_uuid();
    sqlx::query(
        "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type, status) \
         VALUES ($1, $1, NULL, $2, $3, 'ACTIVE')",
    )
    .bind(id)
    .bind(name)
    .bind(ROOT_TYPE)
    .execute(tx.conn())
    .await
    .map_err(failed("root insert"))?;
    sqlx::query("INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES ($1, $1, $1, 0)")
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(failed("root closure"))?;
    let event = core_metadata::audit::builder(CREATED, audit.actor, audit.correlation_id, audit.client)
        .target(Some(Target::new(TARGET, id.to_string(), None)))
        .details(&kn_audit::details::OrgNodeCreated {
            parent_id: None,
            node_type: ROOT_TYPE.to_owned(),
        })
        .build()
        .map_err(core_metadata::audit::refused)?;
    core_metadata::audit::record(audit.queue, &mut Tx::PlatformFor(tx, tenant), event).await
}
