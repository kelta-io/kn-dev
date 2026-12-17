//! The audit events of a run (kn-dev spec p10/06 R34): `calculation-run.created`, `.closed`,
//! `.cancelled`, `.failed`, `.verified`, each in the transaction of the change it records, with
//! counts and codes in the details and never a subject or a value.

use core_api::error::ApiError;
use core_metadata::Actor;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};

use super::Calculations;
use super::store::Run;

/// The event `name` about `run`, recorded as `actor`.
#[allow(clippy::too_many_arguments)] // the event's parts, each named at the call
pub(crate) async fn record(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    actor: &Actor,
    correlation: &str,
    client: Option<&kn_audit::Client>,
    name: &str,
    run: &Run,
    details: &Value,
) -> Result<PendingReceipt, ApiError> {
    let queue = state
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"calculation runs need the audit queue"))?;
    let event = core_metadata::audit::builder(name, actor, Some(correlation), client)
        .target(Some(kn_audit::Target::new("calculation-run", run.id.to_string(), None)))
        .details(details)
        .build()
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

/// The run's owner as the actor of an event the engine records.
pub(crate) fn owner(tx: &TenantTx<'_>, run: &Run) -> Actor {
    Actor::User {
        tenant_id: tx.tenant(),
        user_id: run.owner_id,
        via: None,
        credential: None,
    }
}

/// `calculation-run.failed` for `run`, which has just ended with `code`.
pub(crate) async fn failed(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    run: &Run,
    code: &str,
) -> Result<PendingReceipt, ApiError> {
    let actor = owner(tx, run);
    record(
        state,
        tx,
        &actor,
        &run.id.to_string(),
        None,
        "calculation-run.failed",
        run,
        &json!({
            "kind": run.kind, "key": run.key, "version": run.version,
            "errorCode": code, "failed": run.subjects_failed,
        }),
    )
    .await
}
