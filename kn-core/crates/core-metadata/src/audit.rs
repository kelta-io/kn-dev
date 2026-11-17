//! An audited write's event, in the write's own transaction (spec p2/11 → Producers): hooks and
//! core's direct paths use these, so a closed lane or a failed enqueue fails the write.

use kn_audit::{Actor as AuditActor, AuditError, AuditEvent, AuditEventBuilder, AuditQueue, PlatformActor};
use kn_outbox::PendingReceipt;

use crate::Actor;
use crate::error::WriteError;
use crate::hooks::HookContext;
use crate::store::Tx;

/// The answer's detail while a lane is closed.
pub const UNAVAILABLE_DETAIL: &str = "The security audit log cannot take this action now";
/// The error code of a closed lane.
pub const AUDIT_UNAVAILABLE: &str = "SERVICE_UNAVAILABLE";
/// The error code of the member limit.
pub const AUDIT_LIMIT_EXCEEDED: &str = "AUDIT_LIMIT_EXCEEDED";
/// Its detail.
pub const LIMIT_DETAIL: &str = "Too many audited actions: try again later";

/// `actor` as an audit event names it, and the header of a platform admin. A platform writer is
/// `system`.
pub fn audit_actor(actor: &Actor) -> (AuditActor, Option<PlatformActor>) {
    match actor {
        // Kn-dev spec p5/01 C18: a delegated request names the module it came through.
        Actor::User { user_id, via, .. } => (
            via.map_or_else(|| AuditActor::user(*user_id), |via| AuditActor::user_via(*user_id, via)),
            None,
        ),
        Actor::PlatformAdmin {
            user_id,
            home_tenant_id,
        } => (
            AuditActor::platform_admin(),
            Some(PlatformActor {
                home_tenant: home_tenant_id.as_uuid(),
                user: *user_id,
            }),
        ),
        Actor::Guest { .. } => (AuditActor::anonymous(), None),
        Actor::Platform(_) => (AuditActor::system(), None),
    }
}

/// A platform event's actor: a platform admin with ids, or the operator running a one-shot
/// command. Only a platform writer outside a request reaches the second.
pub fn platform_event_actor(actor: &Actor) -> AuditActor {
    match actor {
        Actor::PlatformAdmin {
            user_id,
            home_tenant_id,
        } => AuditActor::platform_admin_of(home_tenant_id.as_uuid(), *user_id),
        Actor::User { user_id, tenant_id, .. } => AuditActor::platform_admin_of(tenant_id.as_uuid(), *user_id),
        Actor::Guest { .. } => AuditActor::anonymous(),
        Actor::Platform(_) => AuditActor::operator(),
    }
}

/// A builder of the platform event `event_type` for `actor`.
pub fn platform_builder(
    event_type: &str,
    actor: &Actor,
    correlation_id: Option<&str>,
    client: Option<&kn_audit::Client>,
) -> AuditEventBuilder {
    AuditEvent::builder(event_type)
        .actor(platform_event_actor(actor))
        .correlation(correlation_id.map(str::to_owned))
        .client(client.cloned())
}

/// A builder of `event_type` for `actor`, with the request's values.
pub fn builder(
    event_type: &str,
    actor: &Actor,
    correlation_id: Option<&str>,
    client: Option<&kn_audit::Client>,
) -> AuditEventBuilder {
    let (actor, platform_actor) = audit_actor(actor);
    let event = AuditEvent::builder(event_type)
        .actor(actor)
        .correlation(correlation_id.map(str::to_owned))
        .client(client.cloned());
    match platform_actor {
        Some(platform_actor) => event.platform_actor(platform_actor),
        None => event,
    }
}

/// How a write answers an audit failure: a closed lane `503`, the member limit `429`.
pub fn refused(error: AuditError) -> WriteError {
    match error {
        AuditError::LaneClosed(_) => WriteError::Unavailable {
            code: AUDIT_UNAVAILABLE,
            detail: UNAVAILABLE_DETAIL.to_owned(),
            retry_after_secs: 1,
        },
        AuditError::MemberLimited { retry_after } => WriteError::Limited {
            code: AUDIT_LIMIT_EXCEEDED,
            detail: LIMIT_DETAIL.to_owned(),
            retry_after_secs: u32::try_from(retry_after.as_secs().max(1)).unwrap_or(u32::MAX),
        },
        AuditError::Db(e) => WriteError::Db(e),
        AuditError::Sql(e) => WriteError::Database(e),
        e => WriteError::Internal(e.to_string()),
    }
}

/// Enqueues `event` in `tx`.
pub async fn record(queue: &AuditQueue, tx: &mut Tx<'_, '_>, event: AuditEvent) -> Result<PendingReceipt, WriteError> {
    match tx {
        Tx::Tenant(tx) => kn_audit::enqueue(queue, tx, event).await,
        Tx::PlatformFor(tx, tenant) => kn_audit::enqueue_for(queue, tx, *tenant, event).await,
        Tx::Platform(_) => return Err(WriteError::Internal("a tenant event needs a tenant".to_owned())),
    }
    .map_err(refused)
}

/// The audit queue of a hook's write.
pub fn queue<'a>(context: &HookContext<'a>) -> Result<&'a AuditQueue, WriteError> {
    context
        .emitter
        .audit()
        .ok_or_else(|| WriteError::Internal("this write needs the audit queue".to_owned()))
}
