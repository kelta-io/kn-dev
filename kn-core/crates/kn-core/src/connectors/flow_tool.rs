//! The flow engine's `connector-operation` tool (kn-dev spec p10/16 R25, R26, R29): one call
//! through [`Connectors::call`], the same function as the other two doors.
//!
//! - The idempotency key is the task visit's call id with the attempt the key was last renewed at
//!   (R12): a Retry after an attempt without a definite answer repeats it, so the request is
//!   resumed and not sent twice; after a definite answer the next attempt takes its own.
//! - A task with `await: true` whose request is `PENDING` marks it `awaited` and answers
//!   [`ConnectorAnswer::Awaiting`]: the engine parks the step as a wait for the signal
//!   `connector-result` keyed by the request id (R26). [`deliver`] sends that signal when the
//!   request becomes terminal, in the transaction that finished it.
//! - A run that ends while it waits cancels the request ([`ConnectorTool::cancel`]): `CANCELLED`,
//!   the vendor is not told.

use core_api::RecordsState;
use core_authz::RecordGate;
use core_connectors::call::{CallError, Outcome, StoreError};
use core_connectors::config::CallerKind;
use core_connectors::errors::ErrorName;
use core_connectors::status::Status;
use core_flow_runs::errors::FlowError;
use core_flow_runs::{ConnectorAnswer, ConnectorEntry, ConnectorTool, ToolCall};
use core_outbox::{Emitter, Event};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, NodeBinding, TenantTx};
use kn_jobs::JobQueue;
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, Subject};
use serde_json::{Value, json};
use uuid::Uuid;

use super::runtime::{Connectors, Request};
use super::{REQUEST_COMPLETED, REQUEST_UPDATED};

/// The tool: the runtime, the database, the emitter of the cancel events and the record entry
/// that decides the run-as's permission (R29).
#[derive(Clone)]
pub struct FlowTool {
    runtime: Connectors,
    db: Db,
    emitter: Emitter,
    records: RecordsState<RecordGate>,
}

impl std::fmt::Debug for FlowTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowTool").finish_non_exhaustive()
    }
}

impl FlowTool {
    /// The tool over the process's runtime and the record entry.
    pub fn new(runtime: Connectors, records: RecordsState<RecordGate>) -> Self {
        let db = runtime.db().clone();
        let emitter = runtime.emitter().clone();
        Self {
            runtime,
            db,
            emitter,
            records,
        }
    }

    /// R29, R42: the run-as (the user the run acts as, and the principal it acts through) still
    /// holds `API_ACCESS` and `CALL_CONNECTORS`. A run with no user, or one that does not, fails
    /// `Connector.Forbidden` (definite, before any request row); authorization that has not
    /// converged is `Connector.Unavailable` and retries.
    async fn run_as_may_call(&self, call: &ToolCall<'_>) -> Result<(), FlowError> {
        let forbidden = |cause| flow_error(ErrorName::Forbidden, cause, true, None);
        let (Some(user), Some(context)) = (call.actor, call.context) else {
            return Err(forbidden("the run has no user to act as"));
        };
        let binding = context.assignment().map(|assignment| kn_service::assertion::Binding {
            node: context.node(),
            assignment,
        });
        let identity = crate::record_tools::run_identity_for_documents(
            &self.records,
            call.tenant.id(),
            user,
            call.actor_via,
            binding,
        )
        .ok_or_else(|| forbidden("the run's user cannot act"))?;
        let unavailable = || flow_error(ErrorName::Unavailable, "authorization-converging", false, None);
        let mut tx = self
            .db
            .begin_tenant(call.tenant, NodeBinding::root("kn-core:connectors/flow-tool"))
            .await
            .map_err(|_| unavailable())?;
        let held =
            crate::calculations::acting::permitted(&self.records, &identity, &mut tx, super::doors::CALL_PERMISSION)
                .await;
        // Read only: nothing was written.
        let _ = tx.commit().await;
        match held {
            Ok(true) => Ok(()),
            Ok(false) => Err(forbidden("the run's user does not hold CALL_CONNECTORS")),
            Err(_) => Err(unavailable()),
        }
    }
}

/// The flow error of a refused or failed call (R16): the connector's name, its static cause.
fn flow_error(name: ErrorName, cause: &str, definite: bool, retry_after: Option<u64>) -> FlowError {
    let mut error = FlowError::new(name.as_str(), cause);
    if definite {
        error = error.definite();
    }
    if let Some(seconds) = retry_after {
        error = error.retry_after(std::time::Duration::from_secs(seconds));
    }
    error
}

fn refused(error: CallError) -> FlowError {
    match error {
        CallError::Refused(failure) => flow_error(
            failure.name,
            failure.cause(),
            // A refusal made before any send is definite: the next attempt takes its own key.
            true,
            failure.retry_after_seconds,
        ),
        CallError::Store(StoreError(_)) => {
            flow_error(ErrorName::Unavailable, "connector-records-unavailable", false, None)
        }
    }
}

/// The task's result (R25): `{requestId, status, output?, externalReference?, replayed}`.
fn output_of(outcome: &Outcome) -> Value {
    let mut result = json!({
        "requestId": outcome.request_id,
        "status": outcome.status.as_str(),
        "replayed": outcome.replayed,
    });
    if let Some(output) = &outcome.output {
        result["output"] = output.clone();
    }
    if let Some(reference) = &outcome.external_reference {
        result["externalReference"] = json!(reference);
    }
    result
}

impl ConnectorTool for FlowTool {
    fn call<'a>(
        &'a self,
        entry: &'a ConnectorEntry,
        call: ToolCall<'a>,
    ) -> BoxFuture<'a, Result<ConnectorAnswer, FlowError>> {
        async move {
            self.run_as_may_call(&call).await?;
            let request = Request {
                connector: entry.connector.clone(),
                operation: entry.operation.clone(),
                caller_kind: CallerKind::Flow,
                caller: call.run_id.to_string(),
                input: call.parameters.clone(),
                idempotency_key: format!("{}-{}", call.call_id, entry.key_attempt),
                correlation: None,
                asynchronous: false,
                timeout_ms: entry.timeout_seconds.map(|s| s.saturating_mul(1000)),
            };
            let outcome = self.runtime.call(call.tenant, request).await.map_err(refused)?;
            if let Some(failure) = &outcome.failure {
                // A definite answer (FAILED) is a new key's business; `UNKNOWN` repeats the key.
                let definite = outcome.status == Status::Failed;
                return Err(flow_error(
                    failure.name,
                    failure.cause(),
                    definite,
                    failure.retry_after_seconds,
                ));
            }
            if entry.await_result && outcome.status == Status::Pending {
                let marked = self
                    .mark_awaited(call.tenant, outcome.request_id)
                    .await
                    .map_err(|_| flow_error(ErrorName::Unavailable, "connector-records-unavailable", false, None))?;
                if marked {
                    let timeout = self
                        .runtime
                        .load(call.tenant, &entry.connector)
                        .await
                        .ok()
                        .flatten()
                        .map(|loaded| loaded.connector.callback_timeout());
                    return Ok(ConnectorAnswer::Awaiting {
                        request_id: outcome.request_id.to_string(),
                        timeout_seconds: timeout,
                    });
                }
                // It finished between the call and the mark: its result is the task's.
                if let Some(current) = self.current(call.tenant, outcome.request_id).await {
                    return Ok(ConnectorAnswer::Output(current));
                }
            }
            Ok(ConnectorAnswer::Output(output_of(&outcome)))
        }
        .boxed()
    }

    fn cancel<'a, 'db>(&'a self, tx: &'a mut TenantTx<'db>, requests: &'a [Uuid]) -> BoxFuture<'a, Result<(), String>> {
        async move {
            for id in requests {
                let moved: Option<(String, String)> = sqlx::query_as(
                    "UPDATE connector_request SET status = 'CANCELLED', completed_at = now(), updated_at = now() \
                     WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING' RETURNING connector, operation",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_optional(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
                let Some((connector, operation)) = moved else { continue };
                for event_type in [REQUEST_UPDATED, REQUEST_COMPLETED] {
                    let kind = event_type.rsplit('.').next().unwrap_or("updated");
                    let tenant = tx.tenant();
                    let event = Event {
                        subject: Subject::new(format!("kelta.event.{tenant}.connector-request.{kind}"))
                            .map_err(|e| e.to_string())?,
                        key: PartitionKey::new([tenant.to_string(), connector.clone(), id.to_string()]),
                        event_type,
                        org_node: None,
                        payload: json!({
                            "requestId": id, "connector": connector, "operation": operation,
                            "status": "CANCELLED", "error": Value::Null,
                        }),
                    };
                    // The relay publishes the row the transaction commits; the receipt only
                    // nudges it.
                    let _ = self
                        .emitter
                        .emit(tx, &EventContext::default(), event)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        }
        .boxed()
    }
}

impl FlowTool {
    /// `awaited = true` on a request still `PENDING`; `false` when it is no longer.
    async fn mark_awaited(&self, tenant: &kn_db::TenantScope, id: Uuid) -> Result<bool, kn_db::DbError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/flow-tool"))
            .await?;
        let moved = sqlx::query(
            "UPDATE connector_request SET awaited = true WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(kn_db::DbError::from)?
        .rows_affected()
            == 1;
        tx.commit().await?;
        Ok(moved)
    }

    /// The request's result as the task shows it, read now.
    async fn current(&self, tenant: &kn_db::TenantScope, id: Uuid) -> Option<Value> {
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/flow-tool"))
            .await
            .ok()?;
        let row: Option<(String, Option<String>, Value)> = sqlx::query_as(
            "SELECT status, external_reference, response FROM connector_request WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .ok()?;
        tx.commit().await.ok()?;
        let (status, reference, response) = row?;
        let mut result = json!({"requestId": id, "status": status, "replayed": false, "output": response});
        if let Some(reference) = reference {
            result["externalReference"] = json!(reference);
        }
        Some(result)
    }
}

/// R26: sends the signal `connector-result` for request `id`, which `tx` has just made terminal,
/// to the run that waits on it. Only a request a task awaits (`awaited`) sends one.
///
/// # Errors
/// The statements', or the signal's delivery.
pub async fn deliver(tx: &mut TenantTx<'_>, queue: &JobQueue, id: Uuid) -> Result<(), StoreError> {
    let fail = |e: String| {
        tracing::warn!(error = %e, "a connector result could not be delivered to its run");
        StoreError("the result could not be delivered".into())
    };
    let row: Option<(String, String, Option<String>, Value)> = sqlx::query_as(
        "SELECT caller, status, external_reference, response FROM connector_request \
         WHERE tenant_id = $1 AND id = $2 AND awaited AND caller_kind = 'flow' \
           AND status IN ('SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| fail(e.to_string()))?;
    let Some((caller, status, reference, response)) = row else {
        return Ok(());
    };
    let Ok(run) = Uuid::parse_str(&caller) else {
        return Ok(());
    };
    let payload = json!({"status": status, "output": response, "externalReference": reference});
    core_flow_runs::deliver_signal(
        tx,
        queue,
        run,
        core_flow_runs::CONNECTOR_RESULT,
        &id.to_string(),
        &payload,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    Ok(())
}
