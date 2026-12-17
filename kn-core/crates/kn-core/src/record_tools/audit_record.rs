//! `audit.record` (kn-dev spec p10/19 R17): one audit row of the tenant's own `custom.*` type, as the
//! run's actor, in the step's transaction. The input is the attributes of `POST /api/audit-records`
//! (`eventType`, `target`, `details`, `occurredAt`) and the output `{id}`. The run's actor needs
//! `WRITE_AUDIT` now; the event is enqueued in the step's transaction, so a retried or resumed step
//! never records a second row and a closed lane refuses the step. **Security path** (it is an
//! actor-bound audit write).

use std::sync::Arc;

use core_api::RecordsState;
use core_api::records::Gate as _;
use core_authz::records::{Identity, RecordGate};
use core_flow_runs::errors::FlowError;
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_metadata::store::Tx;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Value, json};

use super::transaction::acting;
use super::{ACTOR_UNAVAILABLE, BUSY, FORBIDDEN, INVALID, refusal};
use crate::audit_chain::record::{Recording, WRITE_AUDIT, recording_of, validate_details};

/// `audit.record`.
pub const KEY: &str = "audit.record";

/// The tool.
pub(super) struct AuditRecord {
    pub(super) records: Arc<RecordsState<RecordGate>>,
}

struct Ready {
    records: Arc<RecordsState<RecordGate>>,
    identity: Identity,
    recording: Recording,
    root: uuid::Uuid,
}

impl StepTool for AuditRecord {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let (identity, _ready, _limits) = acting(&self.records, &call).await?;
            let attrs = call
                .parameters
                .as_object()
                .ok_or_else(|| FlowError::new(INVALID, "the tool's parameters are an object"))?;
            let recording = recording_of(attrs)
                .map_err(|e| FlowError::new(INVALID, format!("the recording is refused ({})", e.code())))?;
            Ok(Box::new(Ready {
                records: self.records.clone(),
                identity,
                recording,
                root: call.root_run_id,
            }) as Box<dyn Prepared + 'a>)
        }
        .boxed()
    }
}

impl Prepared for Ready {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let gate = self.records.gate();
            let caller = gate.caller(&self.identity, tx).await.map_err(|e| refusal(&e))?;
            if !gate.permission_result(&caller, WRITE_AUDIT).map_err(|e| refusal(&e))? {
                return Err(FlowError::new(FORBIDDEN, "the run's actor does not hold WRITE_AUDIT"));
            }
            let actor = gate
                .actor(&caller)
                .ok_or_else(|| FlowError::new(ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
            let tenant = tx.tenant().as_uuid();
            let schema: Option<Value> =
                sqlx::query_scalar("SELECT details_schema FROM audit_custom_type WHERE tenant_id = $1 AND name = $2 AND owner_module IS NULL")
                    .bind(tenant)
                    .bind(&self.recording.event_type)
                    .fetch_optional(tx.conn())
                    .await
                    .map_err(|_| FlowError::new(BUSY, "the audit type could not be read"))?;
            let schema = schema.ok_or_else(|| FlowError::new(INVALID, "this tenant defines no such audit type"))?;
            validate_details(&schema, &self.recording.details)
                .map_err(|e| FlowError::new(INVALID, format!("details do not fit the type's schema ({})", e.code())))?;
            let skew = crate::audit_chain::api::setting(&self.records, tx, "audit.record.max-skew-seconds", 300)
                .await
                .min(86_400);
            let now = jiff::Timestamp::now();
            let occurred = match self.recording.occurred_at {
                Some(at) if (at.as_second() - now.as_second()).unsigned_abs() > skew => {
                    return Err(FlowError::new(INVALID, "occurredAt is too far from now"));
                }
                Some(at) => at,
                None => now,
            };
            let audit = self
                .records
                .engine()
                .pipeline()
                .emitter()
                .audit()
                .ok_or_else(|| FlowError::new(BUSY, "the audit queue is not available"))?;
            let correlation = self.root.to_string();
            let mut builder =
                core_metadata::audit::builder(&self.recording.event_type, &actor, Some(&correlation), None)
                    .at(occurred)
                    .details(&self.recording.details);
            if let Some(target) = self.recording.target.clone() {
                builder = builder.target(Some(target));
            }
            let event = builder
                .build()
                .map_err(|e| FlowError::new(INVALID, format!("the recording is refused ({e})")))?;
            let id = event.id();
            let receipt = core_metadata::audit::record(audit, &mut Tx::Tenant(tx), event)
                .await
                .map_err(|_| FlowError::new(BUSY, "the audit log cannot take this entry now"))?;
            Ok(StepAnswer {
                output: json!({"id": id}),
                pending: vec![receipt],
            })
        }
        .boxed()
    }
}
