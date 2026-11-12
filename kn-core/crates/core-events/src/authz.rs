//! Durable authorization revision plus its transactional invalidation (p2/14).
//!
//! Call after a changed compiler input and pass every returned receipt to the same outbox
//! commit as the input write. The row lock orders commits; a transaction id only deduplicates
//! writes inside one transaction and is never exposed as an ordering token.

use std::collections::BTreeMap;

use core_outbox::{EmitError, Emitter};
use kn_db::{PlatformTx, TenantId, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};

use crate::{ConfigChange, ConfigChanged, emit_config_changed, emit_platform_config_changed};

/// The internal-only invalidation resource.
pub const AUTHZ_GENERATIONS: &str = "authz-generations";

/// Compiler inputs whose committed writes change authorization or its pinned served field metadata. Settings and user/profile
/// membership use their own channels; a user move does not change the tenant grant compiler.
pub fn compiler_input(collection: &str) -> bool {
    matches!(
        collection,
        "profiles"
            | "profile-system-permissions"
            | "profile-object-permissions"
            | "profile-field-permissions"
            | "permissions"
            | "collections"
            | "fields"
            | "field-types"
            | "global-picklists"
            | "validation-rules"
    )
}

/// Failure aborts the input transaction, including revision exhaustion.
#[derive(Debug, thiserror::Error)]
pub enum RevisionError {
    /// The locked update failed (including the safe-integer CHECK).
    #[error("authorization revision update failed: {0}")]
    Database(#[from] sqlx::Error),
    /// The matching outbox notification could not be written.
    #[error("authorization revision notification failed: {0}")]
    Emit(#[from] EmitError),
}

// UPDATE's row lock lasts until commit. Under READ COMMITTED a waiting writer re-evaluates
// against the newly committed row; repeated writes by this same transaction return no row.
// A missing initialization is an error, not an accidental "already bumped" result.
const BUMP: &str = "UPDATE authz_revision SET revision = revision + 1, \
    last_xid = pg_current_xact_id(), updated_at = now() \
    WHERE tenant_id = $1 AND (last_xid IS NULL OR last_xid <> pg_current_xact_id()) \
    RETURNING revision";
const EXISTS: &str = "SELECT revision FROM authz_revision WHERE tenant_id = $1";

fn notification(tenant: TenantId, revision: i64) -> ConfigChanged {
    ConfigChanged {
        collection: AUTHZ_GENERATIONS.to_owned(),
        record_id: tenant.as_uuid(),
        change: ConfigChange::Updated,
        version: Some(revision),
        changed_fields: Vec::new(),
        parents: BTreeMap::new(),
    }
}

/// Bumps once in a tenant input transaction and enqueues the matching revision notification.
pub async fn changed(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    context: &EventContext,
    collection: &str,
) -> Result<Option<PendingReceipt>, RevisionError> {
    if !compiler_input(collection) {
        return Ok(None);
    }
    bump(emitter, tx, context).await
}

async fn bump(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    context: &EventContext,
) -> Result<Option<PendingReceipt>, RevisionError> {
    let tenant = tx.tenant();
    let revision = sqlx::query_scalar::<_, i64>(BUMP)
        .bind(tenant.as_uuid())
        .fetch_optional(tx.conn())
        .await?;
    match revision {
        Some(revision) => Ok(Some(
            emit_config_changed(emitter, tx, context, notification(tenant, revision)).await?,
        )),
        None => {
            sqlx::query_scalar::<_, i64>(EXISTS)
                .bind(tenant.as_uuid())
                .fetch_one(tx.conn())
                .await?;
            Ok(None)
        }
    }
}

/// The collection whose installs decide a tenant's served module routes (spec p4/06 C8). Its
/// `ConfigChanged` deliveries reach the authorization follower, and the transactions that change
/// the served set call [`advance`]; it is not a [`compiler_input`], since an install's other
/// changes (a notice settle that keeps its `status`) leave the document as it is.
pub const TENANT_MODULES: &str = "tenant-modules";

/// Whether a `ConfigChanged` of `collection` concerns the tenant's authorization bundle: a
/// [`compiler_input`], or [`TENANT_MODULES`] (the edge document's `moduleRoutes`).
pub fn follower_input(collection: &str) -> bool {
    compiler_input(collection) || collection == TENANT_MODULES
}

/// Advances the tenant's revision for a change that is no [`compiler_input`] write: the served
/// set of module routes (spec p4/06 C8). Call it last in the transaction, as [`changed`]; a
/// transaction that already advanced gets `None`.
pub async fn advance(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    context: &EventContext,
) -> Result<Option<PendingReceipt>, RevisionError> {
    bump(emitter, tx, context).await
}

/// The package-install/platform transaction variant, explicitly bound to one tenant.
pub async fn changed_platform(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    context: &EventContext,
    collection: &str,
) -> Result<Option<PendingReceipt>, RevisionError> {
    if !compiler_input(collection) {
        return Ok(None);
    }
    let revision = sqlx::query_scalar::<_, i64>(BUMP)
        .bind(tenant.as_uuid())
        .fetch_optional(tx.conn())
        .await?;
    match revision {
        Some(revision) => Ok(Some(
            emit_platform_config_changed(
                emitter,
                tx,
                EventScope::Tenant(tenant),
                context,
                notification(tenant, revision),
            )
            .await?,
        )),
        None => {
            sqlx::query_scalar::<_, i64>(EXISTS)
                .bind(tenant.as_uuid())
                .fetch_one(tx.conn())
                .await?;
            Ok(None)
        }
    }
}
