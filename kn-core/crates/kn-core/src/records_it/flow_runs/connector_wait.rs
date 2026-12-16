//! Kn-dev spec p10/16 R26 on the flow engine: a `connector-operation` task with `await: true`
//! whose request is `PENDING` parks its run on the signal `connector-result` keyed by the request
//! id; the signal resumes it with the payload; a run that ends while it waits cancels the awaited
//! requests. The connector runtime is a test double, the engine and its queue are real.

use core_flow_runs::{ConnectorAnswer, ConnectorEntry, ConnectorSlot, ConnectorTool};
use kn_db::TenantTx;

use super::*;

/// Answers `Awaiting` for request `request`, and records the requests it is told to cancel.
struct Awaiting {
    request: Uuid,
    cancelled: Mutex<Vec<Uuid>>,
}

impl ConnectorTool for Awaiting {
    fn call<'a>(&'a self, _: &'a ConnectorEntry, _: ToolCall<'a>) -> BoxFuture<'a, Result<ConnectorAnswer, FlowError>> {
        async move {
            Ok(ConnectorAnswer::Awaiting {
                request_id: self.request.to_string(),
                timeout_seconds: Some(3600),
            })
        }
        .boxed()
    }

    fn cancel<'a, 'db>(&'a self, _: &'a mut TenantTx<'db>, requests: &'a [Uuid]) -> BoxFuture<'a, Result<(), String>> {
        async move {
            self.cancelled.lock().unwrap().extend_from_slice(requests);
            Ok(())
        }
        .boxed()
    }
}

/// The derived tool row `connector.screening.check`.
async fn connector_tool_row(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO flow_tool (id, tenant_id, key, display_name, kind, connector, operation, input_schema, \
         output_schema, updated_at) VALUES (gen_random_uuid(), $1, 'connector.screening.check', 'check', \
         'connector-operation', 'screening', 'check', '{\"type\": \"object\"}', '{\"type\": \"object\"}', now())",
    )
    .bind(h.scope.id().as_uuid())
    .execute(&mut admin)
    .await
    .unwrap();
}

async fn flow_awaiting(h: &Harness) -> String {
    let definition = json!({"startAt": "Check", "states": {
        "Check": {"type": "task", "tool": "connector.screening.check", "await": true,
                  "resultPath": "$.answer", "end": true},
    }});
    flow(h, "screening-flow", definition, json!({})).await
}

/// R26: the run waits for `connector-result` keyed by the request; the signal ends the wait with
/// its payload as the task's result.
#[sqlx::test(migrations = false)]
async fn an_awaiting_task_parks_and_resumes_with_the_result(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    connector_tool_row(&h).await;
    let request = Uuid::new_v4();
    let slot = ConnectorSlot::new();
    let tool = Arc::new(Awaiting {
        request,
        cancelled: Mutex::default(),
    });
    assert!(slot.set(tool.clone()));
    let workers = workers(&h, Tools::new().with_connectors(slot)).await;
    let id = flow_awaiting(&h).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let waiting = run(&h, &run_id).await;
    assert_eq!(waiting["status"], "WAITING", "{waiting}");
    assert_eq!(
        waiting["waiting"]["signal"],
        json!({"name": core_flow_runs::CONNECTOR_RESULT, "key": request.to_string()}),
        "{waiting}"
    );

    let body = linked(
        json!({"name": core_flow_runs::CONNECTOR_RESULT, "key": request.to_string(),
               "payload": {"status": "SUCCEEDED", "output": {"score": 7}}}),
        &[("run", "flow-runs", Some(&run_id))],
    );
    let (status, answer) = h.call(Method::POST, "flow-signals", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["answer"]["output"], json!({"score": 7}), "{ended}");
    assert!(
        tool.cancelled.lock().unwrap().is_empty(),
        "a finished wait cancels nothing"
    );
    h.stop().await;
}

/// R26: a run cancelled while it waits tells the connector runtime which requests it awaited.
#[sqlx::test(migrations = false)]
async fn a_cancelled_run_cancels_the_requests_it_awaited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    connector_tool_row(&h).await;
    let request = Uuid::new_v4();
    let slot = ConnectorSlot::new();
    let tool = Arc::new(Awaiting {
        request,
        cancelled: Mutex::default(),
    });
    assert!(slot.set(tool.clone()));
    let workers = workers(&h, Tools::new().with_connectors(slot)).await;
    let id = flow_awaiting(&h).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    drain(&workers).await;
    assert_eq!(run(&h, &run_id).await["status"], "CANCELLED");
    assert_eq!(*tool.cancelled.lock().unwrap(), [request]);
    h.stop().await;
}
