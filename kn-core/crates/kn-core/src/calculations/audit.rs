//! The audit events of a run (kn-dev spec p10/06 R34): `calculation-run.created`, `.closed`,
//! `.cancelled`, `.failed`, `.verified`, each in the transaction of the change it records, with
//! counts and codes in the details and never a subject or a value.

use core_api::error::ApiError;
use core_metadata::Actor;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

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

/// Enqueue the record event for one visible stage change in the transaction that changes it.
pub(crate) async fn stage(
    emitter: &core_outbox::Emitter,
    tx: &mut TenantTx<'_>,
    run: &Run,
    stages: (Option<&str>, &str),
    actor: Uuid,
    correlation: &str,
    approval: Option<Uuid>,
) -> Result<(), ApiError> {
    use core_outbox::{RecordChange, RecordWrite};
    let (from, to) = stages;
    if from == Some(to) {
        return Ok(());
    }
    let values = |status: &str| {
        serde_json::Map::from_iter([
            ("kind".to_owned(), json!(run.kind)),
            ("key".to_owned(), json!(run.key)),
            ("version".to_owned(), json!(run.version)),
            ("mode".to_owned(), json!(run.mode)),
            ("owner".to_owned(), json!(run.owner_id)),
            ("status".to_owned(), json!(status)),
        ])
    };
    let after = values(to);
    let before = from.map(values);
    let written = ["status".to_owned()];
    let change = before
        .as_ref()
        .map_or(RecordChange::Created { record: &after }, |before| {
            RecordChange::Updated {
                before,
                after: &after,
                written: &written,
            }
        });
    // These callers also work inside hooks and job give-up transactions. The relay reads
    // the committed outbox row in either case.
    let _receipt = emitter
        .emit_record_changed(
            tx,
            &kn_nats::EventContext {
                correlation_id: Some(correlation.to_owned()),
                user_id: Some(actor),
                org_node: None,
            },
            RecordWrite {
                collection: super::CALCULATION_RUNS,
                record_id: run.id,
                change,
                withheld: &[],
                written_protected: &[],
                contains_masked_fields: false,
                owner_scoped: true,
                flow_run: None,
                approval_request: approval,
                bulk_job: None,
                via: None,
                org_node: Some(run.org_node_id),
                previous_org_node: None,
            },
        )
        .await
        .map_err(|error| ApiError::internal(&error))?;
    Ok(())
}

/// Deliver a stage change caused by the engine.
pub(crate) async fn engine_stage(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    before: &Run,
    to: &str,
) -> Result<(), String> {
    stage(
        &state.emitter,
        tx,
        before,
        (Some(before.stage()), to),
        before.owner_id,
        &before.id.to_string(),
        None,
    )
    .await
    .map_err(|error| error.code().to_owned())
}
