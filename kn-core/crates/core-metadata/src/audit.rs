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
        // Kn-dev spec p5/01 C18: a delegated request names the module it came through. Kn-dev
        // spec p10/19 R1: the kind follows the verified credential.
        Actor::User {
            user_id,
            via,
            credential,
            ..
        } => (user_actor(*user_id, *via, *credential), None),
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

/// A user's audit actor as the verified credential says (kn-dev spec p10/19 R1): `amr` `pat` is a
/// `token`, `app` an `app`, `service` a `service`, `delegated` a `delegated` actor naming its
/// install (an `agent` once the writer reads the install's kind, R3), anything else a `person`.
/// A credential the assertion lists with no install (a corrupt `delegated`) stays a person: the
/// install is the only thing a delegated actor adds.
pub fn user_actor(user: uuid::Uuid, via: Option<uuid::Uuid>, credential: Option<crate::Amr>) -> AuditActor {
    use crate::Amr;
    use kn_audit::ActorKind;
    // Kn-dev spec p10/14 R49: the actor is the target, `via` names the staff user.
    if let (Some(staff), Some(Amr::Impersonation | Amr::ImpersonationReadOnly)) = (via, credential) {
        return AuditActor::user_via_staff(user, staff);
    }
    let kind = match credential {
        Some(Amr::Pat) => ActorKind::Token,
        Some(Amr::App) => ActorKind::App,
        Some(Amr::Service) => ActorKind::Service,
        Some(Amr::Delegated) | Some(Amr::Oidc) | Some(Amr::Impersonation) | Some(Amr::ImpersonationReadOnly) | None => {
            ActorKind::Person
        }
    };
    match via {
        Some(via) => {
            let actor = AuditActor::user_via(user, via);
            // A run a delegated request started keeps the credential's own kind (spec p5/01 C21).
            if kind == ActorKind::Person || credential == Some(Amr::Delegated) {
                actor
            } else {
                actor.with_kind(kind)
            }
        }
        None => AuditActor::user(user).with_kind(kind),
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_audit::{ActorKind, ViaKind};
    use uuid::Uuid;

    use super::*;
    use crate::Amr;

    /// Kn-dev spec p10/19 R3: a delegated actor names its install's principal, and the install's
    /// module and kind (an `agent` reads as one) are what the writer attaches to it.
    #[test]
    fn via_carries_module_and_kind() {
        let (user, principal) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let actor = user_actor(user, Some(principal), Some(Amr::Delegated));
        assert_eq!(actor.kind, ActorKind::Delegated);
        assert_eq!(actor.via.as_ref().map(|v| v.user_id), Some(principal));
        let agent = actor.clone().through("kn-mcp", ViaKind::Agent);
        assert_eq!(agent.kind, ActorKind::Agent);
        let via = agent.via.unwrap();
        assert_eq!(
            (via.module.as_deref(), via.kind),
            (Some("kn-mcp"), Some(ViaKind::Agent))
        );
        let integration = actor.through("acme-sync", ViaKind::Integration);
        assert_eq!(integration.kind, ActorKind::Delegated);
        // A PAT run a delegated request started keeps the token kind and its install.
        let run = user_actor(user, Some(principal), Some(Amr::Pat));
        assert_eq!((run.kind, run.via.is_some()), (ActorKind::Token, true));
    }
}
