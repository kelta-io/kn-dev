//! Approval outcomes for the host-owned calculation stages (p10/06 R8).
use core_approvals::{CalculationOutcome, CalculationStages};
use core_authz::approvals::Writer;
use core_calculations::{policy::Failure, stages};
use core_metadata::hooks::HookContext;
use core_metadata::lifecycles::{self, Firing, TRANSITION_NOT_ALLOWED};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, Need};
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Map, json};
use uuid::Uuid;

use super::store::{self, Run};
use super::{CALCULATION_RUNS, audit};

pub(crate) struct Stages(pub(crate) kn_settings::Settings);

fn conflict(code: &'static str, detail: &str) -> WriteError {
    WriteError::Conflict {
        code,
        detail: detail.to_owned(),
        meta: Map::new(),
    }
}

fn record(run: &Run) -> Record {
    Record::from_iter([
        ("id".to_owned(), json!(run.id)),
        ("orgNode".to_owned(), json!(run.org_node_id)),
        ("owner".to_owned(), json!(run.owner_id)),
        ("status".to_owned(), json!(run.stage())),
        ("kind".to_owned(), json!(run.kind)),
        ("key".to_owned(), json!(run.key)),
        ("version".to_owned(), json!(run.version)),
        ("mode".to_owned(), json!(run.mode)),
        ("asOf".to_owned(), json!(run.as_of)),
        ("params".to_owned(), run.params.clone()),
        ("subjects".to_owned(), run.subjects.clone()),
        ("failurePolicy".to_owned(), run.failure_policy.clone()),
        ("subjectsTotal".to_owned(), json!(run.subjects_total)),
        ("subjectsSucceeded".to_owned(), json!(run.subjects_succeeded)),
        ("subjectsSkipped".to_owned(), json!(run.subjects_skipped)),
        ("subjectsFailed".to_owned(), json!(run.subjects_failed)),
        ("resultRecords".to_owned(), json!(run.result_records)),
    ])
}

impl CalculationStages for Stages {
    fn submit<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        writer: &'a Writer,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Record, WriteError>> {
        Box::pin(async move {
            let run = store::lock_run(tx, id).await?.ok_or(WriteError::NotFound)?;
            let permission = store::permissions(tx, std::slice::from_ref(&run.kind))
                .await?
                .remove(&run.kind)
                .unwrap_or_else(|| "RUN_CALCULATIONS".to_owned());
            if !writer.holds("API_ACCESS") || !writer.holds(&permission) {
                return Err(WriteError::NotFound);
            }
            if writer.user() != run.owner_id {
                return Err(WriteError::Forbidden(
                    "Only the calculation owner can submit it for approval".into(),
                ));
            }
            if run.status != "CALCULATED" || run.mode != "CALCULATE" {
                return Err(conflict(
                    TRANSITION_NOT_ALLOWED,
                    "Only a calculated run can enter review",
                ));
            }
            Ok(record(&run))
        })
    }

    fn read<'a>(&'a self, tx: &'a mut TenantTx<'_>, id: Uuid) -> BoxFuture<'a, Result<Record, WriteError>> {
        Box::pin(async move {
            store::get_run(tx, id)
                .await?
                .as_ref()
                .map(record)
                .ok_or(WriteError::NotFound)
        })
    }

    fn fire<'a>(
        &'a self,
        context: &'a HookContext<'_>,
        tx: &'a mut TenantTx<'_>,
        target: &'a Collection,
        outcome: CalculationOutcome<'a>,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let run = store::lock_run(tx, outcome.record).await?.ok_or(WriteError::NotFound)?;
            lifecycles::lock_calculation_stages(tx).await?;
            let mut target = target.clone();
            target.lifecycles = core_storage::definition::stored_lifecycles(tx, CALCULATION_RUNS).await?;
            let firing = Firing {
                lifecycle: Some(outcome.reference.lifecycle.clone()),
                transition: outcome.reference.transition.clone(),
                ..Firing::default()
            };
            let (lifecycle, transition) = lifecycles::resolve(&target, &firing)?;
            let to = transition.to.as_str();
            if !transition.approval_only
                || run.status != "CALCULATED"
                || run.mode != "CALCULATE"
                || !transition.from.iter().any(|from| from == run.stage())
                || (stages::engine_owned(to) && to != "CLOSED")
            {
                return Err(conflict(
                    TRANSITION_NOT_ALLOWED,
                    "This approval transition cannot fire from the current stage",
                ));
            }
            let reason = (transition.reason != Need::None)
                .then_some(outcome.comment)
                .flatten()
                .filter(|c| !c.is_empty());
            if transition.reason == Need::Required && reason.is_none() {
                return Err(WriteError::field(FieldError::new(
                    "comment",
                    "required",
                    "A comment is required for this stage",
                )));
            }
            let before = record(&run);
            let mut after = before.clone();
            after.insert("status".to_owned(), json!(to));
            if let Some(reason) = reason {
                after.insert("reason".to_owned(), json!(reason));
            }
            lifecycles::host_guard(&self.0, tx.tenant(), &target, lifecycle, transition, &before, &after).await?;
            let emitter = context.pipeline.emitter();
            let actor = outcome.user.unwrap_or(run.owner_id);
            let correlation = outcome.request.to_string();
            let correlation = context.correlation_id.unwrap_or(&correlation);
            let mut pending = Vec::new();
            if to == "CLOSED" {
                let policy = Failure::parse(&run.failure_policy).unwrap_or(Failure::Stop);
                if store::pending_count(tx, run.id).await? > 0
                    || !policy.closable(u64::try_from(run.subjects_failed).unwrap_or(0))
                {
                    return Err(conflict("CALCULATION_RUN_NOT_COMPLETE", "The run is not complete"));
                }
                store::finish_run(tx, run.id, to, reason).await?;
                let queue = emitter
                    .audit()
                    .ok_or_else(|| WriteError::Internal("no audit queue".into()))?;
                let event = core_metadata::audit::builder(
                    "calculation-run.closed",
                    context.actor,
                    Some(correlation),
                    None,
                )
                .target(Some(kn_audit::Target::new("calculation-run", run.id.to_string(), None)))
                .details(
                    &json!({"kind": run.kind, "key": run.key, "version": run.version, "subjects": run.subjects_total}),
                )
                .build()
                .map_err(core_metadata::audit::refused)?;
                pending.push(core_metadata::audit::record(queue, &mut Tx::Tenant(tx), event).await?);
            } else {
                store::set_review_stage(tx, run.id, to).await?;
            }
            audit::stage(
                emitter,
                tx,
                &run,
                (Some(run.stage()), to),
                actor,
                correlation,
                Some(outcome.request),
            )
            .await
            .map_err(|error| WriteError::Internal(error.code().to_owned()))?;
            Ok(pending)
        })
    }
}
