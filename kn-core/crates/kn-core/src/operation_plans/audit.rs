//! The `operation-plan.*` audit events (R14), each in the transaction of the change it records.
//! Each carries the actor (with the module it came through), the operation, the request digest and
//! the basis digest, never the body.

use core_authz::error::ApiError;
use kn_audit::details::{
    OperationPlanApplied, OperationPlanCreated, OperationPlanExpired, OperationPlanFailed, OperationPlanReserved,
    OperationPlanUnknown, OperationPlanWithdrawn,
};
use kn_audit::{Actor, AuditEvent, AuditQueue, Client};
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;

use super::store::Plan;

/// One event of a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Created,
    Withdrawn,
    Expired,
    Reserved,
    Applied,
    Failed,
    Unknown,
}

impl Event {
    /// The event type.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Event::Created => "operation-plan.created",
            Event::Withdrawn => "operation-plan.withdrawn",
            Event::Expired => "operation-plan.expired",
            Event::Reserved => "operation-plan.reserved",
            Event::Applied => "operation-plan.applied",
            Event::Failed => "operation-plan.failed",
            Event::Unknown => "operation-plan.unknown",
        }
    }
}

/// Who acted: a user, with the install a delegated request came through, or the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Who {
    User { user: uuid::Uuid, via: Option<uuid::Uuid> },
    System,
}

impl Who {
    fn actor(self) -> Actor {
        match self {
            Who::User { user, via: Some(via) } => Actor::user_via(user, via),
            Who::User { user, via: None } => Actor::user(user),
            Who::System => Actor::system(),
        }
    }
}

/// The details of `event` for `plan`.
pub(crate) fn details(event: Event, plan: &Plan) -> serde_json::Value {
    let (plan_id, operation, request_digest, basis_digest) = (
        plan.id,
        plan.operation.clone(),
        plan.request_digest.clone(),
        plan.basis_digest(),
    );
    let (status, error_codes) = match &plan.outcome {
        Some((status, codes)) => (
            u16::try_from(*status).unwrap_or(0),
            codes
                .as_array()
                .map(|codes| codes.iter().filter_map(|c| c.as_str().map(str::to_owned)).collect())
                .unwrap_or_default(),
        ),
        None => (0, Vec::new()),
    };
    let value = match event {
        Event::Created => serde_json::to_value(OperationPlanCreated {
            plan_id,
            operation,
            request_digest,
            basis_digest,
        }),
        Event::Withdrawn => serde_json::to_value(OperationPlanWithdrawn {
            plan_id,
            operation,
            request_digest,
            basis_digest,
        }),
        Event::Expired => serde_json::to_value(OperationPlanExpired {
            plan_id,
            operation,
            request_digest,
            basis_digest,
        }),
        Event::Reserved => serde_json::to_value(OperationPlanReserved {
            plan_id,
            operation,
            request_digest,
            basis_digest,
        }),
        Event::Unknown => serde_json::to_value(OperationPlanUnknown {
            plan_id,
            operation,
            request_digest,
            basis_digest,
        }),
        Event::Applied => serde_json::to_value(OperationPlanApplied {
            plan_id,
            operation,
            request_digest,
            basis_digest,
            status,
            error_codes,
        }),
        Event::Failed => serde_json::to_value(OperationPlanFailed {
            plan_id,
            operation,
            request_digest,
            basis_digest,
            status,
            error_codes,
        }),
    };
    value.unwrap_or(serde_json::Value::Null)
}

/// Enqueues `event` of `plan` by `who` in `tx`.
pub(crate) async fn record(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    event: Event,
    plan: &Plan,
    who: Who,
    client: Option<Client>,
    correlation: Option<String>,
) -> Result<PendingReceipt, ApiError> {
    let audit = AuditEvent::builder(event.name())
        .actor(who.actor())
        .user(Some(plan.requested_by))
        .correlation(correlation)
        .client(client)
        .details(&details(event, plan))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    kn_audit::enqueue(queue, tx, audit)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}
