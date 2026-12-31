//! The approval request and durable wait for a validated model answer (p10/12 R27).

use bytes::Bytes;
use core_api::records::{ToolCall as RecordCall, ToolOperation, tool_call, tool_ready};
use core_flow_runs::tools::{ToolAnswer, ToolCall};
use core_flows::errors::{self, FlowError};
use jiff::{SignedDuration, Timestamp};
use kn_db::{NodeBinding, TenantTx};
use serde_json::{Value, json};
use sqlx::Row as _;
use uuid::Uuid;

use super::calls::{Identity, LLM_CALLS};
use super::{Complete, error, internal};

const REQUESTS: &str = "approval-requests";

pub(super) struct Review<'a> {
    process: &'a str,
    timeout_seconds: Option<i64>,
}

impl<'a> Review<'a> {
    pub(super) fn read(parameters: &'a Value) -> Result<Option<Self>, FlowError> {
        let Some(value) = parameters.get("review") else {
            return Ok(None);
        };
        let process = value
            .get("process")
            .and_then(Value::as_str)
            .ok_or_else(|| error(errors::PARAMETERS_INVALID, "review.process"))?;
        let timeout_seconds = value.get("timeoutSeconds").and_then(Value::as_i64);
        if timeout_seconds.is_some_and(|seconds| !(1..=604_800).contains(&seconds)) {
            return Err(error(errors::PARAMETERS_INVALID, "review.timeoutSeconds"));
        }
        Ok(Some(Self {
            process,
            timeout_seconds,
        }))
    }
}

impl Complete {
    pub(super) async fn request_review(
        &self,
        call: &ToolCall<'_>,
        binding: NodeBinding,
        who: &Identity,
        row: Uuid,
        review: Review<'_>,
        mut facts: serde_json::Map<String, Value>,
    ) -> Result<ToolAnswer, FlowError> {
        let records = &self.client.calls.records;
        let actor = call
            .actor
            .ok_or_else(|| error(errors::TASK_FAILED, "the review needs a user to submit it"))?;
        let assignment = call.context.as_ref().and_then(|context| {
            context.assignment().map(|assignment| kn_service::assertion::Binding {
                node: context.node(),
                assignment,
            })
        });
        let identity = crate::record_tools::run_identity_for_documents(
            records,
            call.tenant.id(),
            actor,
            call.actor_via,
            assignment,
        )
        .ok_or_else(|| error(errors::TASK_FAILED, "the review's submitter cannot act"))?;
        let ready = tool_ready(records, &identity)
            .await
            .map_err(|failure| internal(failure.code()))?;
        let mut tx = self.db.begin_tenant(call.tenant, binding).await.map_err(internal)?;
        let process: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM approval_process WHERE tenant_id = $1 AND name = $2 AND collection = 'llm-calls'",
        )
        .bind(call.tenant.id().as_uuid())
        .bind(review.process)
        .fetch_optional(tx.conn())
        .await
        .map_err(internal)?;
        let process = process.ok_or_else(|| error(errors::PARAMETERS_INVALID, "review.process"))?;
        facts.insert("status".into(), json!("PENDING_REVIEW"));
        let mut pending = self
            .client
            .calls
            .settle_in(&mut tx, who, row, facts)
            .await
            .map_err(internal)?;
        let resource = json!({"data": {"type": REQUESTS, "relationships": {
            "record": {"data": {"type": LLM_CALLS, "id": records.wire_id(LLM_CALLS, row)}},
            "process": {"data": {"type": "approval-processes", "id": records.wire_id("approval-processes", process)}}
        }}});
        let submitted = tool_call(
            records,
            &identity,
            &ready,
            &mut tx,
            &RecordCall {
                slug: identity.slug(),
                collection: REQUESTS,
                operation: ToolOperation::Create(Bytes::from(resource.to_string())),
                run: call.run_id,
                correlation_id: call.root_run_id,
                literal: &Default::default(),
                module_read: false,
            },
        )
        .await
        .map_err(|failure| {
            tracing::warn!(code = failure.code(), "an LLM review could not be submitted");
            error(errors::TASK_FAILED, "the review could not be submitted")
        })?;
        let request = submitted
            .document
            .as_ref()
            .and_then(|document| document.pointer("/data/id"))
            .and_then(Value::as_str)
            .and_then(|id| records.stored_id(REQUESTS, id))
            .ok_or_else(|| error(errors::TASK_FAILED, "the review has no request id"))?;
        pending.extend(submitted.pending);
        pending.extend(
            self.client
                .calls
                .settle_in(
                    &mut tx,
                    who,
                    row,
                    [("review".into(), json!(request))].into_iter().collect(),
                )
                .await
                .map_err(internal)?,
        );
        self.client.calls.outbox.commit(tx, pending).await.map_err(internal)?;
        let deadline = Timestamp::now()
            .checked_add(SignedDuration::from_secs(review.timeout_seconds.unwrap_or(604_800)))
            .map_err(internal)?;
        Ok(ToolAnswer::Waiting { target: row, deadline })
    }

    pub(super) async fn review_decision(
        &self,
        tx: &mut TenantTx<'_>,
        id: Uuid,
    ) -> Result<Option<Result<Value, FlowError>>, sqlx::Error> {
        let row = sqlx::query(
            "SELECT c.run_id, c.flow_id, c.actor_id, c.prompt_version, c.model, c.input_tokens, c.output_tokens, \
             c.usage_estimated, c.cost, c.currency, c.replayed, c.output, a.status AS decision \
             FROM llm_call c JOIN approval_request a ON a.tenant_id = c.tenant_id AND a.id = c.review_id \
             WHERE c.tenant_id = $1 AND c.id = $2 AND c.status = 'PENDING_REVIEW'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Ok(Some(Err(error(errors::TASK_FAILED, "the review is unavailable"))));
        };
        let decision: String = row.try_get("decision")?;
        if decision == "PENDING" {
            return Ok(None);
        }
        let approved = decision == "APPROVED";
        let status = if approved { "APPROVED" } else { "REJECTED" };
        let who = Identity {
            run: row.try_get("run_id")?,
            flow: row.try_get("flow_id")?,
            actor: row.try_get("actor_id")?,
            call_id: id,
        };
        // The outbox relay publishes the committed receipts from the flow worker's transaction.
        self.client
            .calls
            .settle_in(
                tx,
                &who,
                id,
                [
                    ("status".into(), json!(status)),
                    ("errorName".into(), json!((!approved).then_some("Llm.Rejected"))),
                ]
                .into_iter()
                .collect(),
            )
            .await
            .map_err(sqlx::Error::Protocol)?;
        if !approved {
            return Ok(Some(Err(error(
                "Llm.Rejected",
                "the review rejected the proposed answer",
            )
            .definite())));
        }
        let saved: Value = row.try_get("output")?;
        Ok(Some(Ok(json!({
            "output": saved["value"],
            "call": id,
            "promptVersion": row.try_get::<i32, _>("prompt_version")?,
            "model": row.try_get::<String, _>("model")?,
            "usage": {
                "inputTokens": row.try_get::<i64, _>("input_tokens")?,
                "outputTokens": row.try_get::<i64, _>("output_tokens")?,
                "estimated": row.try_get::<bool, _>("usage_estimated")?
            },
            "cost": { "amount": row.try_get::<String, _>("cost")?, "currency": row.try_get::<String, _>("currency")? },
            "replayed": row.try_get::<bool, _>("replayed")?
        }))))
    }
}
