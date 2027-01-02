//! Kn-dev spec p8/42: a script step through the flow engine on migrated PostgreSQL (R11, R15, R18).

use super::*;
use crate::script_tool;
use crate::scripts::testing;

fn script(source: &str) -> Value {
    json!({"startAt": "Compute", "states": {"Compute": {"type": "task", "tool": "script.run", "end": true,
        "parameters": {"source": source, "input.$": "$.input"}}}})
}

/// The script tool; its first call never returns what it computed.
struct Dies {
    inner: Arc<dyn Tool>,
    calls: AtomicUsize,
}

impl Tool for Dies {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            let value = self.inner.call(call).await?;
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                futures::future::pending::<()>().await;
            }
            Ok(value)
        }
        .boxed()
    }
}

/// R11: a script step whose worker died runs again, as the same attempt.
#[sqlx::test(migrations = false)]
async fn a_script_step_runs_again_after_a_crash(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (scripts, _) = testing::scripts(settings(&h).await).await;
    let dies = Arc::new(Dies {
        inner: script_tool::Run::new(scripts),
        calls: AtomicUsize::new(0),
    });
    let workers = workers(&h, Tools::new().with(script_tool::KEY, dies.clone())).await;
    let id = flow(&h, "computes", script("export default ({ n }) => n * 2"), json!({})).await;
    let run_id = launch(&h, &id, json!({"n": 21})).await;

    assert!(
        crash_after(&workers, Duration::from_secs(4)).await,
        "the worker died with the value"
    );
    assert_eq!(run(&h, &run_id).await["status"], "RUNNING");
    expire_leases(&h).await;
    drain(&workers).await;

    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"], 42, "{ended}");
    assert_eq!(dies.calls.load(Ordering::SeqCst), 2);
    let logged = steps(&h, &run_id).await;
    assert_eq!(logged, [("Compute".into(), "SUCCEEDED".into(), 1, false)], "{logged:?}");
    h.stop().await;
}

/// R15: with every place taken the step waits for its turn: no attempt is spent, nothing fails.
#[sqlx::test(migrations = false)]
async fn a_busy_script_step_waits_without_an_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (scripts, sandbox) = testing::scripts(settings(&h).await).await;
    let workers = workers(
        &h,
        Tools::new().with(script_tool::KEY, script_tool::Run::new(scripts.clone())),
    )
    .await;
    let id = flow(
        &h,
        "waits-its-turn",
        script("export default ({ n }) => n + 1"),
        json!({}),
    )
    .await;
    let run_id = launch(&h, &id, json!({"n": 1})).await;

    let held = testing::occupy(&scripts, &sandbox).await;
    drain(&workers).await;
    let waiting = run(&h, &run_id).await;
    assert_eq!(waiting["status"], "RUNNING", "{waiting}");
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
        due.iter().any(|seconds| (0.0..=3.1).contains(seconds)),
        "a step job due within 3 s: {due:?}"
    );
    for call in held {
        call.await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(3100)).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"], 2, "{ended}");
    let logged = steps(&h, &run_id).await;
    assert!(
        logged
            .iter()
            .all(|(_, status, attempt, _)| status == "SUCCEEDED" && *attempt == 1),
        "{logged:?}"
    );
    h.stop().await;
}

/// R18: switched off, a script step fails by a name a catcher takes, and its flow still saves.
#[sqlx::test(migrations = false)]
async fn script_switch_off_fails_the_step_and_saves_the_flow(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("wasm.script.enabled", "false")]).await;
    let (scripts, _) = testing::scripts(settings(&h).await).await;
    let workers = workers(&h, Tools::new().with(script_tool::KEY, script_tool::Run::new(scripts))).await;
    let id = flow(&h, "switched-off", script("export default () => 1"), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), script_tool::DISABLED, "{ended}");
    h.stop().await;
}
