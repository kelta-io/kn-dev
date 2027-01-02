//! Spec p3/03 on migrated PostgreSQL: the flow engine's step jobs, run one queue job at a time
//! with test tools (C4, C8–C10, C12, C19), and the `flows` delete guard (C17).

use std::sync::atomic::{AtomicUsize, Ordering};

use core_flow_runs::{Engine, FlowError, FlowRunJob, Prepared, StepAnswer, StepTool, Tool, ToolCall, Tools, errors};
use core_jobs::engine;
use futures::FutureExt as _;
use kn_jobs::Workers;
use tokio::sync::Notify;

use super::*;

async fn settings(h: &Harness) -> kn_settings::Settings {
    let settings = crate::settings::over(&h.db, &h.tenants);
    settings.load().await.unwrap();
    settings
}

/// The flow engine's workers on the core queue, with `tools`.
async fn workers(h: &Harness, tools: Tools) -> Workers {
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let settings = settings(h).await;
    let queue = engine::queue();
    let flows = Engine::new(
        h.db.clone(),
        settings.clone(),
        queue.clone(),
        h.emitter.outbox().clone(),
        tools,
    );
    let job = FlowRunJob::new(h.db.clone(), settings.clone(), queue.clone());
    let mut engines = super::jobs::engines(h).await;
    engines.types = vec![(core_flow_runs::JOB_TYPE, Arc::new(job))];
    engines.handlers = vec![(core_flow_runs::STEP_KIND, Arc::new(flows))];
    engine::workers_with(h.db.clone(), tenants, settings, queue, engines)
}

/// Runs every due queue job.
async fn drain(workers: &Workers) {
    while workers.run_once().await.unwrap() {}
}

/// Runs one queue job, dropped after `wait` as if its process died mid-step: `true` when it was
/// dropped.
async fn crash_after(workers: &Workers, wait: Duration) -> bool {
    tokio::time::timeout(wait, workers.run_once()).await.is_err()
}

/// Ends every lease now, as if the leasing process were gone.
async fn expire_leases(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE job_queue SET leased_until = now() - interval '1 second' WHERE lease IS NOT NULL")
        .execute(&mut admin)
        .await
        .unwrap();
}

/// A `core` tool `key` of the tenant, as a module's package would install it.
async fn tool_row(h: &Harness, key: &str) {
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO flow_tool (id, tenant_id, key, display_name, kind, input_schema, output_schema, updated_at) \
         VALUES (gen_random_uuid(), $1, $2, $2, 'core', '{\"type\": \"object\"}', '{\"type\": \"object\"}', now())",
    )
    .bind(h.scope.id().as_uuid())
    .bind(key)
    .execute(&mut admin)
    .await
    .unwrap();
}

/// An active manual flow `name`; `attributes` add to it.
async fn flow(h: &Harness, name: &str, definition: Value, attributes: Value) -> String {
    let mut body = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
        "definition": definition, "active": true});
    body.as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    h.create("flows", body).await["id"].as_str().unwrap().to_owned()
}

/// Launches `flow` with `input`: the run's id.
async fn launch(h: &Harness, flow: &str, input: Value) -> String {
    let document = linked(json!({"input": input}), &[("flow", "flows", Some(flow))]);
    h.create_document("flow-runs", document).await["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn run(h: &Harness, id: &str) -> Value {
    let (status, body) = h.call(Method::GET, &format!("flow-runs/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"].clone()
}

async fn cancel(h: &Harness, id: &str) -> (StatusCode, Value) {
    let body = json!({"data": {"type": "flow-runs", "id": id, "attributes": {"status": "CANCELLED"}}});
    h.call(Method::PATCH, &format!("flow-runs/{id}"), Some(body)).await
}

/// `(state, status, attempt, retrying)` of every step of run `id`, in order.
async fn steps(h: &Harness, id: &str) -> Vec<(String, String, i32, bool)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT state_name, status, attempt, retrying FROM flow_run_step WHERE run_id = $1 \
         ORDER BY sequence, attempt",
    )
    .bind(crate::testing::parse_any(id).unwrap())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// `(id, status)` of run `id`'s children, by child index.
async fn children(h: &Harness, id: &str) -> Vec<(Uuid, String)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT id, status FROM flow_run WHERE parent_run_id = $1 ORDER BY child_index, id")
        .bind(crate::testing::parse_any(id).unwrap())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

fn error_name(run: &Value) -> &str {
    run["error"]["name"].as_str().unwrap_or_default()
}

/// Records each call's step id; with `hang_first`, its first call never returns.
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<Uuid>>,
    hang_first: bool,
}

impl Tool for Recorder {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            let first = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(call.step_id);
                calls.len() == 1
            };
            if first && self.hang_first {
                futures::future::pending::<()>().await;
            }
            Ok(json!({"calls": self.calls.lock().unwrap().len()}))
        }
        .boxed()
    }
}

/// Fails with `Test.Fail`, counting its calls.
#[derive(Default)]
struct Failing(AtomicUsize);

impl Tool for Failing {
    fn call<'a>(&'a self, _call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        async { Err(FlowError::new("Test.Fail", "the test tool failed")) }.boxed()
    }
}

/// Never returns.
struct Hanging;

impl Tool for Hanging {
    fn call<'a>(&'a self, _call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        futures::future::pending().boxed()
    }
}

/// Answers once `release` is notified, saying on `entered` that it was called.
#[derive(Default)]
struct Held {
    entered: Notify,
    release: Notify,
}

impl Tool for Held {
    fn call<'a>(&'a self, _call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(json!({"late": true}))
        }
        .boxed()
    }
}

/// A record tool's stand-in (kn-dev spec p3/06 C7): writes a mark in the step's transaction;
/// with `hold`, its first call then waits for `release`, saying on `entered` that it wrote; with
/// `fail`, it fails after writing; with `lose_state`, it also points its run at a state the
/// definition lacks, so the engine cannot read the step's context after the call.
#[derive(Default)]
struct Writer {
    calls: AtomicUsize,
    hold: bool,
    fail: bool,
    lose_state: bool,
    entered: Notify,
    release: Notify,
}

struct Write<'a> {
    writer: &'a Writer,
    step: Uuid,
}

impl StepTool for Writer {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        let step = call.step_id;
        async move { Ok(Box::new(Write { writer: self, step }) as Box<dyn Prepared + 'a>) }.boxed()
    }
}

impl Prepared for Write<'_> {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            sqlx::query("INSERT INTO step_mark (step) VALUES ($1)")
                .bind(self.step)
                .execute(tx.conn())
                .await
                .map_err(|e| FlowError::new(errors::TASK_FAILED, e.to_string()))?;
            if self.writer.lose_state {
                sqlx::query("UPDATE flow_run SET current_state = 'Nowhere' WHERE step_id = $1")
                    .bind(self.step)
                    .execute(tx.conn())
                    .await
                    .map_err(|e| FlowError::new(errors::TASK_FAILED, e.to_string()))?;
            }
            let first = self.writer.calls.fetch_add(1, Ordering::SeqCst) == 0;
            if first && self.writer.hold {
                self.writer.entered.notify_one();
                self.writer.release.notified().await;
            }
            if self.writer.fail {
                return Err(FlowError::new("Test.Fail", "the test tool failed after writing"));
            }
            Ok(StepAnswer {
                output: json!({"wrote": true}),
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}

/// The table the [`Writer`] marks, and its marks.
async fn step_marks(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    sqlx::raw_sql("CREATE TABLE step_mark (step uuid NOT NULL); GRANT SELECT, INSERT ON step_mark TO PUBLIC")
        .execute(&mut admin)
        .await
        .unwrap();
}

async fn marks(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM step_mark")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

fn prepare_then(task: Value) -> Value {
    json!({"startAt": "Prepare", "states": {
        "Prepare": {"type": "pass", "result": {"ready": true}, "resultPath": "$.prepared", "next": "Work"},
        "Work": task,
    }})
}

/// C4: a step job that dies while its tool runs repeats that one state, with the same step id
/// (the tool's idempotency key) and one step row; the state before it ran once.
#[sqlx::test(migrations = false)]
async fn crash_between_steps_repeats_at_most_one_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.record").await;
    let recorder = Arc::new(Recorder {
        hang_first: true,
        ..Recorder::default()
    });
    let workers = workers(&h, Tools::new().with("test.record", recorder.clone())).await;
    let definition = prepare_then(json!({"type": "task", "tool": "test.record", "end": true}));
    let id = flow(&h, "crashes", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    assert!(!crash_after(&workers, Duration::from_secs(5)).await, "Prepare ran");
    assert!(crash_after(&workers, Duration::from_millis(500)).await, "Work hung");
    assert_eq!(run(&h, &run_id).await["status"], "RUNNING");
    expire_leases(&h).await;
    drain(&workers).await;

    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["calls"], 2, "{ended}");
    let calls = recorder.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1], "the repeat has the first attempt's idempotency key");
    let logged = steps(&h, &run_id).await;
    let names: Vec<_> = logged
        .iter()
        .map(|(name, status, ..)| (name.as_str(), status.as_str()))
        .collect();
    assert_eq!(names, [("Prepare", "SUCCEEDED"), ("Work", "SUCCEEDED")], "{logged:?}");
    h.stop().await;
}

/// C4: a retry's backoff is the next step job's due time; no worker waits it out.
#[sqlx::test(migrations = false)]
async fn backoff_is_the_next_jobs_run_at(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.fail").await;
    let failing = Arc::new(Failing::default());
    let workers = workers(&h, Tools::new().with("test.fail", failing.clone())).await;
    let task = json!({"type": "task", "tool": "test.fail", "end": true,
        "retry": [{"errorEquals": ["Test.Fail"], "intervalSeconds": 30, "maxRetries": 1}]});
    let id = flow(&h, "backs-off", prepare_then(task), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    assert_eq!(failing.0.load(Ordering::SeqCst), 1, "the retry is not due yet");
    let mut admin = h.tdb.admin().await;
    let due: Vec<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM run_at - now())::float8 FROM job_queue WHERE kind = $1 AND lease IS NULL \
         AND payload ->> 'runId' = $2",
    )
    .bind(core_flow_runs::STEP_KIND)
    .bind(&run_id)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(
        due.iter().any(|seconds| (25.0..=31.0).contains(seconds)),
        "a step job due in about 30 s: {due:?}"
    );
    assert_eq!(run(&h, &run_id).await["status"], "RUNNING");
    let logged = steps(&h, &run_id).await;
    assert_eq!(
        logged
            .last()
            .map(|(name, status, attempt, retrying)| (name.as_str(), status.as_str(), *attempt, *retrying)),
        Some(("Work", "FAILED", 1, true)),
        "{logged:?}"
    );
    h.stop().await;
}

/// C8: a task past its `timeoutSeconds` raises `States.Timeout`.
#[sqlx::test(migrations = false)]
async fn task_timeout_raises_states_timeout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.hang").await;
    let workers = workers(&h, Tools::new().with("test.hang", Arc::new(Hanging))).await;
    let task = json!({"type": "task", "tool": "test.hang", "timeoutSeconds": 1, "end": true});
    let id = flow(&h, "times-out", prepare_then(task), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::TIMEOUT, "{ended}");
    h.stop().await;
}

/// C8: the run's own `timeoutSeconds` fails it with `States.RunTimeout`, which no catcher sees.
#[sqlx::test(migrations = false)]
async fn run_timeout_is_not_catchable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.fail").await;
    let workers = workers(&h, Tools::new().with("test.fail", Arc::new(Failing::default()))).await;
    let definition = json!({"startAt": "Work", "states": {
        "Work": {"type": "task", "tool": "test.fail", "next": "Done",
            "retry": [{"errorEquals": ["Test.Fail"], "intervalSeconds": 30, "maxRetries": 3}],
            "catch": [{"errorEquals": ["States.ALL"], "next": "Caught"}]},
        "Caught": {"type": "succeed"},
        "Done": {"type": "succeed"},
    }});
    let id = flow(&h, "runs-out", definition, json!({"timeoutSeconds": 1})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::RUN_TIMEOUT, "{ended}");
    let logged = steps(&h, &run_id).await;
    assert!(logged.iter().all(|(name, ..)| name != "Caught"), "{logged:?}");
    h.stop().await;
}

/// C9: a child run's steps count toward its root's `flows.run.max-steps`; passing it fails the
/// whole tree.
#[sqlx::test(migrations = false)]
async fn child_steps_count_toward_the_root_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("flows.run.max-steps", "4")]).await;
    let workers = workers(&h, Tools::new()).await;
    let child = json!({"startAt": "X", "states": {
        "X": {"type": "pass", "next": "Y"},
        "Y": {"type": "pass", "next": "Z"},
        "Z": {"type": "pass", "end": true},
    }});
    flow(&h, "three-steps", child, json!({})).await;
    let parent = json!({"startAt": "A", "states": {
        "A": {"type": "pass", "next": "Call"},
        "Call": {"type": "task", "tool": "flow.invoke", "parameters": {"flow": "three-steps"}, "end": true},
    }});
    let id = flow(&h, "calls-three", parent, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::STEP_LIMIT_EXCEEDED, "{ended}");
    let below = children(&h, &run_id).await;
    assert_eq!(below.len(), 1, "{below:?}");
    assert_eq!(below[0].1, "FAILED", "the child ends with its tree");
    h.stop().await;
}

/// C9: a state whose result makes the run state larger than `flows.run.max-state-bytes` fails.
#[sqlx::test(migrations = false)]
async fn oversized_state_fails_the_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("flows.run.max-state-bytes", "1024")]).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Grow", "states": {
        "Grow": {"type": "pass", "result": {"text": "x".repeat(2048)}, "end": true},
    }});
    let id = flow(&h, "grows", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::RESULT_TOO_LARGE, "{ended}");
    assert_eq!(steps(&h, &run_id).await[0].1, "FAILED");
    h.stop().await;
}

/// C10: a branch's uncaught failure cancels the branches still running and fails the parallel
/// with `States.BranchFailed`.
#[sqlx::test(migrations = false)]
async fn branch_failure_cancels_siblings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.fail").await;
    let workers = workers(&h, Tools::new().with("test.fail", Arc::new(Failing::default()))).await;
    let definition = json!({"startAt": "Both", "states": {
        "Both": {"type": "parallel", "end": true, "branches": [
            {"startAt": "Fails", "states": {"Fails": {"type": "task", "tool": "test.fail", "end": true}}},
            {"startAt": "Waits", "states": {"Waits": {"type": "task", "tool": "test.fail", "end": true,
                "retry": [{"errorEquals": ["Test.Fail"], "intervalSeconds": 60, "maxRetries": 3}]}}},
        ]},
    }});
    let id = flow(&h, "branches", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::BRANCH_FAILED, "{ended}");
    let statuses: Vec<_> = children(&h, &run_id).await.into_iter().map(|(_, s)| s).collect();
    assert_eq!(statuses, ["FAILED", "CANCELLED"]);
    h.stop().await;
}

/// C12: a cancel while a tool runs discards the tool's late result, and cancels the run's
/// children.
#[sqlx::test(migrations = false)]
async fn cancel_discards_the_in_flight_result_and_cancels_children(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.held").await;
    tool_row(&h, "test.fail").await;
    let held = Arc::new(Held::default());
    let tools = Tools::new()
        .with("test.held", held.clone())
        .with("test.fail", Arc::new(Failing::default()));
    let workers = Arc::new(workers(&h, tools).await);

    let definition = json!({"startAt": "Work", "states": {
        "Work": {"type": "task", "tool": "test.held", "end": true},
    }});
    let id = flow(&h, "held", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    let stepping = {
        let workers = workers.clone();
        tokio::spawn(async move { workers.run_once().await.unwrap() })
    };
    tokio::time::timeout(Duration::from_secs(10), held.entered.notified())
        .await
        .unwrap();
    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    held.release.notify_one();
    stepping.await.unwrap();
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "CANCELLED", "{ended}");
    assert_eq!(ended["output"], Value::Null, "the late result is discarded: {ended}");
    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), core_flow_runs::FLOW_RUN_FINAL);

    let waits = json!({"startAt": "Waits", "states": {"Waits": {"type": "task", "tool": "test.fail", "end": true,
        "retry": [{"errorEquals": ["Test.Fail"], "intervalSeconds": 60, "maxRetries": 3}]}}});
    flow(&h, "waits", waits, json!({})).await;
    let parent = json!({"startAt": "Call", "states": {
        "Call": {"type": "task", "tool": "flow.invoke", "parameters": {"flow": "waits"}, "end": true},
    }});
    let id = flow(&h, "calls-waits", parent, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let below = children(&h, &run_id).await;
    assert_eq!(below.len(), 1, "{below:?}");
    assert_eq!(below[0].1, "RUNNING", "the child waits on its retry");
    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let statuses: Vec<_> = children(&h, &run_id).await.into_iter().map(|(_, s)| s).collect();
    assert_eq!(statuses, ["CANCELLED"]);
    h.stop().await;
}

/// C17, R13: a flow with a run that has not ended is not deleted; the answer lists the runs.
#[sqlx::test(migrations = false)]
async fn delete_with_active_runs_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let definition = json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}});
    let id = flow(&h, "busy", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    let (status, body) = h.call(Method::DELETE, &format!("flows/{id}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), core_flow_runs::FLOW_HAS_ACTIVE_RUNS, "{body}");
    assert_eq!(body["errors"][0]["meta"]["activeRuns"], json!([run_id]), "{body}");

    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.call(Method::DELETE, &format!("flows/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "CANCELLED", "a deleted flow's runs stay: {ended}");
    h.stop().await;
}

/// C19: a step whose worker died on its last attempt fails the run with `States.Abandoned`.
#[sqlx::test(migrations = false)]
async fn abandoned_step_fails_the_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.hang").await;
    let workers = workers(&h, Tools::new().with("test.hang", Arc::new(Hanging))).await;
    let definition = json!({"startAt": "Work", "states": {
        "Work": {"type": "task", "tool": "test.hang", "end": true},
    }});
    let id = flow(&h, "abandons", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    for _ in 0..6 {
        if !crash_after(&workers, Duration::from_millis(500)).await {
            break;
        }
        expire_leases(&h).await;
    }
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::ABANDONED, "{ended}");
    h.stop().await;
}

/// Kn-dev spec p3/06 C7: a step tool's write commits with its step: a tool that fails after
/// writing leaves nothing, and Catch follows a step that wrote nothing.
#[sqlx::test(migrations = false)]
async fn a_failed_step_tool_leaves_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    step_marks(&h).await;
    tool_row(&h, "test.write").await;
    let writer = Arc::new(Writer {
        fail: true,
        ..Writer::default()
    });
    let workers = workers(&h, Tools::new().with_step("test.write", writer.clone())).await;
    let definition = json!({"startAt": "Work", "states": {
        "Work": {"type": "task", "tool": "test.write", "next": "Done",
            "catch": [{"errorEquals": ["Test.Fail"], "next": "Caught"}]},
        "Caught": {"type": "succeed"},
        "Done": {"type": "succeed"},
    }});
    let id = flow(&h, "fails-after-writing", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(writer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(marks(&h).await, 0, "the failed step's write rolled back");
    h.stop().await;
}

/// Kn-dev spec p3/06 C7: a step whose context cannot be read after its tool's call fails its
/// run with `States.TaskFailed`, and the tool's write goes: the failure is not rolled back with
/// the write, so the run never stays running without a step job.
#[sqlx::test(migrations = false)]
async fn an_unreadable_step_after_a_tool_fails_the_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    step_marks(&h).await;
    tool_row(&h, "test.write").await;
    let writer = Arc::new(Writer {
        lose_state: true,
        ..Writer::default()
    });
    let workers = workers(&h, Tools::new().with_step("test.write", writer.clone())).await;
    let definition =
        json!({"startAt": "Work", "states": {"Work": {"type": "task", "tool": "test.write", "end": true}}});
    let id = flow(&h, "loses-its-state", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::TASK_FAILED, "{ended}");
    assert_eq!(writer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(marks(&h).await, 0, "the step's write rolled back");
    h.stop().await;
}

/// Kn-dev spec p3/06 C7: a run cancelled while a step tool runs discards the tool's write.
#[sqlx::test(migrations = false)]
async fn cancel_during_a_record_step_discards_its_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    step_marks(&h).await;
    tool_row(&h, "test.write").await;
    let writer = Arc::new(Writer {
        hold: true,
        ..Writer::default()
    });
    let workers = Arc::new(workers(&h, Tools::new().with_step("test.write", writer.clone())).await);
    let definition =
        json!({"startAt": "Work", "states": {"Work": {"type": "task", "tool": "test.write", "end": true}}});
    let id = flow(&h, "writes", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    let stepping = {
        let workers = workers.clone();
        tokio::spawn(async move { workers.run_once().await.unwrap() })
    };
    tokio::time::timeout(Duration::from_secs(10), writer.entered.notified())
        .await
        .unwrap();
    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    writer.release.notify_one();
    stepping.await.unwrap();
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "CANCELLED", "{ended}");
    assert_eq!(ended["output"], Value::Null, "{ended}");
    assert_eq!(marks(&h).await, 0, "the cancelled step's write rolled back");
    h.stop().await;
}

/// Kn-dev spec p3/06 C7: a crash in a step tool's call repeats only the step, whose first
/// attempt never committed: the write happens once.
#[sqlx::test(migrations = false)]
async fn crash_after_a_record_write_writes_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    step_marks(&h).await;
    tool_row(&h, "test.write").await;
    let writer = Arc::new(Writer {
        hold: true,
        ..Writer::default()
    });
    let workers = workers(&h, Tools::new().with_step("test.write", writer.clone())).await;
    let definition =
        json!({"startAt": "Work", "states": {"Work": {"type": "task", "tool": "test.write", "end": true}}});
    let id = flow(&h, "crashes", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    assert!(
        crash_after(&workers, Duration::from_secs(2)).await,
        "the first call holds"
    );
    assert_eq!(writer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(marks(&h).await, 0, "the dropped attempt committed nothing");
    expire_leases(&h).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(writer.calls.load(Ordering::SeqCst), 2);
    assert_eq!(marks(&h).await, 1, "the write happened once");
    h.stop().await;
}

/// Records each call's `(step id, call id)`; fails its first `fail_first` calls with
/// `Test.Fail`; with `hang_first`, its first call never returns.
#[derive(Default)]
struct Visits {
    calls: Mutex<Vec<(Uuid, Uuid)>>,
    fail_first: usize,
    hang_first: bool,
}

impl Visits {
    fn calls(&self) -> Vec<(Uuid, Uuid)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Tool for Visits {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            let made = {
                let mut calls = self.calls.lock().unwrap();
                calls.push((call.step_id, call.call_id));
                calls.len()
            };
            if made == 1 && self.hang_first {
                futures::future::pending::<()>().await;
            }
            if made <= self.fail_first {
                return Err(FlowError::new("Test.Fail", "the test tool failed"));
            }
            Ok(json!({"calls": made}))
        }
        .boxed()
    }
}

/// Makes every waiting step job due now, as if its backoff had passed; a run's deadline stays.
async fn due_now(h: &Harness) {
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE lease IS NULL AND kind = $1 AND payload ? 'token'")
        .bind(core_flow_runs::STEP_KIND)
        .execute(&mut admin)
        .await
        .unwrap();
}

/// Kn-dev spec p3/10 C3: a Retry is a new step of the same visit: a new step id, the same call
/// id, so a port tool whose answer was lost repeats nothing.
#[sqlx::test(migrations = false)]
async fn a_retry_keeps_the_call_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.visit").await;
    let visits = Arc::new(Visits {
        fail_first: 1,
        ..Visits::default()
    });
    let workers = workers(&h, Tools::new().with("test.visit", visits.clone())).await;
    let task = json!({"type": "task", "tool": "test.visit", "end": true,
        "retry": [{"errorEquals": ["Test.Fail"], "intervalSeconds": 30, "maxRetries": 1}]});
    let id = flow(&h, "retries", prepare_then(task), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    due_now(&h).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    let calls = visits.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_ne!(calls[0].0, calls[1].0, "a retry is a new step");
    assert_eq!(calls[0].1, calls[1].1, "a retry keeps the visit's call id");
    h.stop().await;
}

/// Kn-dev spec p3/10 C3: a step job that dies while its tool runs repeats the call with the
/// same call id.
#[sqlx::test(migrations = false)]
async fn a_resume_after_a_crash_keeps_the_call_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.visit").await;
    let visits = Arc::new(Visits {
        hang_first: true,
        ..Visits::default()
    });
    let workers = workers(&h, Tools::new().with("test.visit", visits.clone())).await;
    let definition = prepare_then(json!({"type": "task", "tool": "test.visit", "end": true}));
    let id = flow(&h, "resumes", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    assert!(!crash_after(&workers, Duration::from_secs(5)).await, "Prepare ran");
    assert!(crash_after(&workers, Duration::from_millis(500)).await, "Work hung");
    expire_leases(&h).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    let calls = visits.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0], calls[1], "the resume repeats the step and its call id");
    h.stop().await;
}

/// Kn-dev spec p3/10 C3: a loop that enters a task state again makes a new call id: each visit
/// is its own call.
#[sqlx::test(migrations = false)]
async fn reentering_a_state_makes_a_new_call_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.visit").await;
    let visits = Arc::new(Visits::default());
    let workers = workers(&h, Tools::new().with("test.visit", visits.clone())).await;
    let definition = json!({"startAt": "Work", "states": {
        "Work": {"type": "task", "tool": "test.visit", "resultPath": "$.result", "next": "Again"},
        "Again": {"type": "choice", "choices": [
            {"variable": "$.result.calls", "operator": "lt", "value": 2, "next": "Work"}
        ], "default": "Done"},
        "Done": {"type": "pass", "end": true},
    }});
    let id = flow(&h, "loops", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    let calls = visits.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_ne!(calls[0].1, calls[1].1, "a second visit is a new call");
    h.stop().await;
}

/// Kn-dev spec p3/10 C3: each map item is a child run with its own visit, so its own call id.
#[sqlx::test(migrations = false)]
async fn map_items_have_their_own_call_ids(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.visit").await;
    let visits = Arc::new(Visits::default());
    let workers = workers(&h, Tools::new().with("test.visit", visits.clone())).await;
    let definition = json!({"startAt": "Each", "states": {
        "Each": {"type": "map", "itemsPath": "$.input.items", "end": true, "iterator": {
            "startAt": "Work", "states": {"Work": {"type": "task", "tool": "test.visit", "end": true}}
        }},
    }});
    let id = flow(&h, "maps", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({"items": [1, 2, 3]})).await;

    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    let calls: BTreeSet<Uuid> = visits.calls().into_iter().map(|(_, call)| call).collect();
    assert_eq!(calls.len(), 3, "{calls:?}");
    h.stop().await;
}

mod connector_wait;
mod scripts;
mod waits;
