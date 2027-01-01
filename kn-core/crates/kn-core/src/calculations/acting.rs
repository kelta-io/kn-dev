//! The run's owner as a run identity (kn-dev spec p10/06 R22, R23): the same constructor a bulk
//! batch uses, bound to the job's node and assignment, and the owner's permission checked again
//! in the step's transaction. A run stores no token or assertion.

use core_api::error::ApiError;
use core_api::records::{API_ACCESS, ToolReady};
use core_api::{Gate as _, RecordsState};
use core_authz::RecordGate;
use core_authz::records::Identity;
use kn_db::TenantTx;
use kn_jobs::Job;
use uuid::Uuid;

/// The owner, ready to read and write.
pub(crate) struct Acting {
    pub(crate) identity: Identity,
    pub(crate) ready: ToolReady,
    pub(crate) slug: String,
}

/// Why the owner cannot act.
pub(crate) enum Unavailable {
    /// Retry the job: authorization is converging (`503`).
    Busy(String),
    /// The owner is gone, inactive or unbound: the run fails `OWNER_NOT_PERMITTED`.
    Gone,
}

/// Whether `error` asks for a retry of the job.
pub(crate) fn busy(error: &ApiError) -> bool {
    error.status().as_u16() == 503
}

/// `owner` as a run identity at `job`'s context, authorization converged.
pub(crate) async fn acting(records: &RecordsState<RecordGate>, job: &Job, owner: Uuid) -> Result<Acting, Unavailable> {
    let context = *job.context();
    acting_at(records, job.tenant.id(), owner, context.node(), context.assignment()).await
}

/// [`acting`] for work kept without its job: `owner` where they worked then.
pub(crate) async fn acting_at(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    owner: Uuid,
    node: Uuid,
    assignment: Option<Uuid>,
) -> Result<Acting, Unavailable> {
    let gate = records.gate();
    let identity = match assignment {
        Some(assignment) => {
            let binding = kn_service::assertion::Binding { node, assignment };
            gate.bound_run_identity(tenant, owner, None, binding)
        }
        None => gate.run_identity(tenant, owner, None),
    }
    .ok_or(Unavailable::Gone)?;
    match core_api::records::tool_ready(records, &identity).await {
        Ok(ready) => {
            let slug = identity.slug().to_owned();
            Ok(Acting { identity, ready, slug })
        }
        Err(e) if busy(&e) => Err(Unavailable::Busy(e.code().to_owned())),
        Err(_) => Err(Unavailable::Gone),
    }
}

/// Whether the owner is still an active user holding `API_ACCESS` and `permission` (R22).
pub(crate) async fn permitted(
    records: &RecordsState<RecordGate>,
    identity: &Identity,
    tx: &mut TenantTx<'_>,
    permission: &str,
) -> Result<bool, Unavailable> {
    let gate = records.gate();
    let caller = match gate.caller(identity, tx).await {
        Ok(caller) => caller,
        Err(e) if busy(&e) => return Err(Unavailable::Busy(e.code().to_owned())),
        Err(_) => return Ok(false),
    };
    Ok(gate.permission_result(&caller, API_ACCESS).unwrap_or(false)
        && gate.permission_result(&caller, permission).unwrap_or(false))
}

/// An installed module's root service identity for R9 reads. The caller still supplies the
/// node-bound planning transaction, which limits record rows to the run's reach.
pub(crate) async fn install_input_identity(
    records: &RecordsState<RecordGate>,
    job: &Job,
    principal: Uuid,
) -> Result<Acting, Unavailable> {
    let identity = records
        .gate()
        .run_identity(job.tenant.id(), principal, None)
        .ok_or(Unavailable::Gone)?;
    match core_api::records::tool_ready(records, &identity).await {
        Ok(ready) => {
            let slug = identity.slug().to_owned();
            Ok(Acting { identity, ready, slug })
        }
        Err(e) if busy(&e) => Err(Unavailable::Busy(e.code().to_owned())),
        Err(_) => Err(Unavailable::Gone),
    }
}
