//! P2/17 ID-only creation trigger. Only authenticated runtime orchestration selects its
//! provenance; ordinary Actor IDs or absent amr never confer credential-issuance authority.
use core_outbox::{EmitError, Emitter, Event};
use kn_db::{PlatformTx, TenantId, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PartitionKey, PendingReceipt, Subject};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Verified initiating credential, not public JSON and not a serialized permission bag.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "credentialKind", deny_unknown_fields)]
pub enum Initiator {
    /// Signed OIDC assertion.
    #[serde(rename = "OIDC")]
    Oidc {
        /// Verified initiating actor tenant.
        #[serde(rename = "tenantId")]
        tenant_id: Uuid,
        /// Verified initiating actor user.
        #[serde(rename = "userId")]
        user_id: Uuid,
    },
    /// Signed PAT assertion; Identity records PAT_ORIGIN suppression without minting.
    #[serde(rename = "PAT")]
    Pat {
        /// Verified initiating actor tenant.
        #[serde(rename = "tenantId")]
        tenant_id: Uuid,
        /// Verified initiating actor user.
        #[serde(rename = "userId")]
        user_id: Uuid,
    },
}
/// Trusted orchestration origin; never selected by the user-create body.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Origin {
    /// Ordinary runtime API creation.
    RuntimeUser,
    /// The one first administrator created by runtime provisioning.
    RuntimeFirstAdmin,
    /// An invitation to an org node (kn-dev spec p9/07 R22): the receipt is the
    /// `org_node_invitation` row the operation id names, never `identity_creation_receipt`.
    NodeInvitation,
}
/// Shared user/provision creation receipt; no delivery state, recipient or capability.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkReference {
    /// Canonical operation identity, minted once at source finalization.
    pub id: Uuid,
    /// Exact final source generation.
    pub subject_generation: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Requested<'a> {
    schema_version: u8,
    operation_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    subject_generation: &'a str,
    origin: Origin,
    initiator: &'a Initiator,
}
fn event<'a>(
    tenant: TenantId,
    user: Uuid,
    work: &'a WorkReference,
    origin: Origin,
    initiator: &'a Initiator,
) -> Result<Event<Requested<'a>>, EmitError> {
    Ok(Event {
        subject: Subject::new(format!("kn.identity.invitation-requested.{tenant}"))?,
        key: PartitionKey::new([tenant.to_string(), user.to_string()]),
        event_type: "identity.invitation-requested",
        org_node: None,
        payload: Requested {
            schema_version: 1,
            operation_id: work.id,
            tenant_id: tenant.as_uuid(),
            user_id: user,
            subject_generation: &work.subject_generation,
            origin,
            initiator,
        },
    })
}
/// Final source write, after every security effect and before commit. Never use in offline bootstrap.
pub async fn emit(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    context: &EventContext,
    user: Uuid,
    work: &WorkReference,
    origin: Origin,
    initiator: &Initiator,
) -> Result<PendingReceipt, EmitError> {
    let tenant = tx.tenant();
    persist(tx.conn(), tenant, user, work, origin, initiator).await?;
    let event = event(tenant, user, work, origin, initiator)?;
    emitter.emit(tx, context, event).await
}
/// Kn-dev spec p9/07 R22: an org node invitation's delivery trigger, in the invitation's own
/// transaction after its `org_node_invitation` row (id `work.id`, the same generation and
/// initiator) is written. It writes no creation receipt: kn-identity verifies the trigger with
/// core's internal read of that row.
pub async fn emit_node_invitation(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    context: &EventContext,
    user: Uuid,
    work: &WorkReference,
    initiator: &Initiator,
) -> Result<PendingReceipt, EmitError> {
    let event = event(tx.tenant(), user, work, Origin::NodeInvitation, initiator)?;
    emitter.emit(tx, context, event).await
}

/// Existing labelled provision transaction variant, explicitly scoped to the new tenant.
#[allow(clippy::too_many_arguments)] // Existing explicit platform transaction/context boundary.
pub async fn emit_platform(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    context: &EventContext,
    user: Uuid,
    work: &WorkReference,
    initiator: &Initiator,
) -> Result<PendingReceipt, EmitError> {
    persist(tx.conn(), tenant, user, work, Origin::RuntimeFirstAdmin, initiator).await?;
    emitter
        .emit_platform(
            tx,
            EventScope::Tenant(tenant),
            context,
            event(tenant, user, work, Origin::RuntimeFirstAdmin, initiator)?,
        )
        .await
}

async fn persist<'a>(
    conn: impl sqlx::Executor<'a, Database = sqlx::Postgres>,
    tenant: TenantId,
    user: Uuid,
    work: &WorkReference,
    origin: Origin,
    initiator: &Initiator,
) -> Result<(), EmitError> {
    let origin = match origin {
        Origin::RuntimeUser => "RUNTIME_USER",
        Origin::RuntimeFirstAdmin => "RUNTIME_FIRST_ADMIN",
        // Its receipt is the invitation row ([`emit_node_invitation`]).
        Origin::NodeInvitation => {
            return Err(EmitError::Json(<serde_json::Error as serde::ser::Error>::custom(
                "a node invitation has no creation receipt",
            )));
        }
    };
    sqlx::query("INSERT INTO identity_creation_receipt(id,tenant_id,user_id,subject_generation,origin,initiator) VALUES($1,$2,$3,$4,$5,$6::jsonb)")
 .bind(work.id).bind(tenant.as_uuid()).bind(user).bind(&work.subject_generation).bind(origin).bind(serde_json::to_string(initiator)?)
 .execute(conn).await.map_err(|e|EmitError::Outbox(kn_outbox::OutboxError::Db(e.into())))?;
    Ok(())
}
