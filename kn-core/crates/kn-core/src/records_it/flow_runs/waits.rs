//! Spec p3/08 on migrated PostgreSQL: waits park their run on the queue and resume it (C2, C4,
//! C5, C6, C12, C17), and signals reach exactly one wait (C8–C13).

use super::*;

/// The `flow-signals` relationship document of a send to `run`.
fn signal_document(run: &str, attributes: Value) -> Value {
    linked(attributes, &[("run", "flow-runs", Some(run))])
}

/// Sends signal `name` to `run`: status and body.
async fn send(h: &Harness, run: &str, attributes: Value) -> (StatusCode, Value) {
    h.call(Method::POST, "flow-signals", Some(signal_document(run, attributes)))
        .await
}

/// Sends a signal and asserts `201`: its attributes.
async fn sent(h: &Harness, run: &str, attributes: Value) -> Value {
    let (status, body) = send(h, run, attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["attributes"].clone()
}

/// `(status, delivered_to)` of every signal of `run`, oldest first.
async fn signals(h: &Harness, run: &str) -> Vec<(String, Option<Uuid>)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT status, delivered_to_id FROM flow_signal WHERE run_id = $1 ORDER BY created_at, id")
        .bind(crate::testing::parse_any(run).unwrap())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// The step id of run `run`'s state `name`.
async fn step_id(h: &Harness, run: Uuid, name: &str) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM flow_run_step WHERE run_id = $1 AND state_name = $2")
        .bind(run)
        .bind(name)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The queue jobs of run `run` not yet run.
async fn queued(h: &Harness, run: &str) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT payload FROM job_queue WHERE kind = $1 AND payload ->> 'runId' = $2 ORDER BY run_at")
        .bind(core_flow_runs::STEP_KIND)
        .bind(run)
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// Makes the resume job of `run` due now, as a queue clock running ahead would.
async fn due_now(h: &Harness, run: &str) {
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE job_queue SET run_at = now() - interval '1 second' WHERE payload ->> 'runId' = $1 \
         AND payload ? 'resume'",
    )
    .bind(run)
    .execute(&mut admin)
    .await
    .unwrap();
}

fn time_wait(wait: Value) -> Value {
    let mut state = json!({"type": "wait", "next": "Done"});
    state.as_object_mut().unwrap().extend(wait.as_object().unwrap().clone());
    json!({"startAt": "Wait", "states": {"Wait": state, "Done": {"type": "succeed"}}})
}

/// A flow that declares `go` and waits for it at `Wait` (`wait` adds members), then succeeds.
fn signal_wait(wait: Value) -> (Value, Value) {
    let mut state = json!({"type": "wait", "signal": {"name": "go"}, "resultPath": "$.answer", "next": "Done"});
    state.as_object_mut().unwrap().extend(wait.as_object().unwrap().clone());
    (
        json!({"startAt": "Wait", "states": {"Wait": state, "Done": {"type": "succeed"}}}),
        json!({"signals": {"go": {}}}),
    )
}

/// C2, C4, C5: a time wait parks its run `WAITING` with its due time and a `WAITING` step, and
/// its resume job continues it at the due time: a job that comes early waits again.
#[sqlx::test(migrations = false)]
async fn a_resume_never_runs_before_its_due_time(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let id = flow(&h, "waits", time_wait(json!({"seconds": 2})), json!({})).await;
    let run_id = launch(&h, &id, json!({"keep": "me"})).await;

    drain(&workers).await;
    let waiting = run(&h, &run_id).await;
    assert_eq!(waiting["status"], "WAITING", "{waiting}");
    assert_eq!(waiting["waiting"]["state"], "Wait", "{waiting}");
    assert!(waiting["waiting"]["until"].is_string(), "{waiting}");
    assert_eq!(waiting["waiting"]["signal"], Value::Null, "{waiting}");
    assert_eq!(
        steps(&h, &run_id).await,
        [("Wait".to_owned(), "WAITING".to_owned(), 1, false)]
    );

    due_now(&h, &run_id).await;
    drain(&workers).await;
    assert_eq!(
        run(&h, &run_id).await["status"],
        "WAITING",
        "an early resume waits again"
    );
    assert_eq!(queued(&h, &run_id).await.len(), 2, "its resume and its deadline");

    tokio::time::sleep(Duration::from_millis(2200)).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["waiting"], Value::Null, "{ended}");
    assert_eq!(ended["output"]["input"], json!({"keep": "me"}), "{ended}");
    let mut admin = h.tdb.admin().await;
    let waited: i32 =
        sqlx::query_scalar("SELECT duration_ms FROM flow_run_step WHERE run_id = $1 AND state_name = 'Wait'")
            .bind(crate::testing::parse_any(&run_id).unwrap())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(waited >= 2000, "the step waited {waited} ms");
    h.stop().await;
}

/// C2, C5: a due time already past continues in the same job, and a wait that ends the run
/// writes its step like any other.
#[sqlx::test(migrations = false)]
async fn an_end_wait_writes_its_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Wait", "states": {
        "Wait": {"type": "wait", "timestamp": "2020-01-01T00:00:00Z", "end": true},
    }});
    let id = flow(&h, "ends", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;

    assert!(workers.run_once().await.unwrap());
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "one job ends it: {ended}");
    assert_eq!(
        steps(&h, &run_id).await,
        [("Wait".to_owned(), "SUCCEEDED".to_owned(), 1, false)]
    );
    h.stop().await;
}

/// C4: a resume acts only while its run waits on that wait: after a cancel, after the run's
/// deadline, or after another resume, it does nothing; a delivered signal wins over its timeout.
#[sqlx::test(migrations = false)]
async fn a_resume_does_nothing_unless_the_run_waits_on_that_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;

    // A cancel: the resume finds a final run, and the wait's step is CANCELLED.
    let id = flow(&h, "cancelled", time_wait(json!({"seconds": 1})), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;
    assert_eq!(run(&h, &run_id).await["status"], "CANCELLED");
    assert_eq!(
        steps(&h, &run_id).await,
        [("Wait".to_owned(), "CANCELLED".to_owned(), 1, false)]
    );

    // The deadline: the run fails States.RunTimeout at its wait, whose step is FAILED.
    let id = flow(
        &h,
        "deadline",
        time_wait(json!({"seconds": 3600})),
        json!({"timeoutSeconds": 1}),
    )
    .await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::RUN_TIMEOUT, "{ended}");
    assert_eq!(
        steps(&h, &run_id).await,
        [("Wait".to_owned(), "FAILED".to_owned(), 1, false)]
    );

    // A signal delivered before the timeout job runs: the timeout does nothing.
    let (definition, attributes) = signal_wait(json!({"timeoutSeconds": 60,
        "catch": [{"errorEquals": ["States.Timeout"], "next": "Done"}]}));
    let id = flow(&h, "raced", definition, attributes).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    assert_eq!(
        sent(&h, &run_id, json!({"name": "go", "payload": 1})).await["status"],
        "DELIVERED"
    );
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE job_queue SET run_at = now() - interval '1 hour' WHERE payload ->> 'timeout' = 'true'")
        .execute(&mut admin)
        .await
        .unwrap();
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["answer"], 1, "{ended}");
    assert_eq!(ended["output"].get("error"), None, "{ended}");

    // A second resume of the same wait, after the first: the run moved on.
    let id = flow(&h, "twice", time_wait(json!({"seconds": 1})), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let resume = queued(&h, &run_id)
        .await
        .into_iter()
        .find(|p| p.get("resume").is_some())
        .unwrap();
    // Kn-dev spec p9/06 R18: a step job carries its run's context.
    let (node, assignment, bound_us): (Uuid, Option<Uuid>, i64) = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_as(
            "SELECT org_node_id, org_assignment_id, (extract(epoch FROM bound_at) * 1000000)::bigint \
             FROM flow_run WHERE id = $1",
        )
        .bind(crate::testing::parse_any(&run_id).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let context = kn_jobs::NodeContext::narrowed(
        &mut tx,
        node,
        assignment,
        jiff::Timestamp::from_microsecond(bound_us).unwrap(),
    )
    .await
    .unwrap();
    engine::queue()
        .enqueue(
            &mut tx,
            &context,
            kn_jobs::NewJob::new(core_flow_runs::STEP_KIND, resume),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["stepCount"], 2, "Wait and Done once each: {ended}");
    h.stop().await;
}

/// C4: a resume runs the run's pinned version, with its run state and its tree's counts.
#[sqlx::test(migrations = false)]
async fn a_resume_keeps_the_pinned_version_and_the_tree_counts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Mark", "states": {
        "Mark": {"type": "pass", "result": "v1", "resultPath": "$.mark", "next": "Wait"},
        "Wait": {"type": "wait", "seconds": 1, "next": "Done"},
        "Done": {"type": "pass", "result": "v1", "resultPath": "$.done", "end": true},
    }});
    let id = flow(&h, "pinned", definition.clone(), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let waiting = run(&h, &run_id).await;
    assert_eq!(waiting["status"], "WAITING", "{waiting}");

    let mut changed = definition;
    changed["states"]["Done"]["result"] = json!("v2");
    let body = json!({"data": {"type": "flows", "id": id, "attributes": {"definition": changed}}});
    let (status, body) = h.call(Method::PATCH, &format!("flows/{id}"), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["flowVersion"], waiting["flowVersion"], "{ended}");
    assert_eq!(ended["output"]["done"], "v1", "the pinned version's Done: {ended}");
    assert_eq!(ended["output"]["mark"], "v1", "its run state as it was: {ended}");
    assert_eq!(ended["stepCount"], 3, "{ended}");
    let mut admin = h.tdb.admin().await;
    let tree: i32 = sqlx::query_scalar("SELECT tree_steps FROM flow_run WHERE id = $1")
        .bind(crate::testing::parse_any(&run_id).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(tree, 3, "a resume does not reset the tree's steps");
    h.stop().await;
}

/// C4, C15: a waiting run's resume is a queue row: new workers, as after a restart, resume it,
/// and no other store holds it.
#[sqlx::test(migrations = false)]
async fn a_restart_resumes_waiting_runs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = flow(&h, "restarts", time_wait(json!({"seconds": 1})), json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    {
        let before = workers(&h, Tools::new()).await;
        drain(&before).await;
    }
    assert_eq!(run(&h, &run_id).await["status"], "WAITING");
    let kinds: Vec<&str> = queued(&h, &run_id)
        .await
        .iter()
        .map(|p| {
            if p.get("resume").is_some() {
                "resume"
            } else {
                "deadline"
            }
        })
        .collect();
    assert_eq!(kinds, ["resume", "deadline"]);

    tokio::time::sleep(Duration::from_millis(1200)).await;
    let after = workers(&h, Tools::new()).await;
    drain(&after).await;
    assert_eq!(run(&h, &run_id).await["status"], "SUCCEEDED");
    h.stop().await;
}

/// C3: a wait value the wait cannot take raises `States.WaitInvalid`, which its catch takes;
/// the cause names the rule, never the value.
#[sqlx::test(migrations = false)]
async fn a_bad_wait_value_is_caught(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Wait", "states": {
        "Wait": {"type": "wait", "secondsPath": "$.input.seconds", "next": "Done",
            "catch": [{"errorEquals": ["States.WaitInvalid"], "next": "Caught"}]},
        "Caught": {"type": "succeed"},
        "Done": {"type": "succeed"},
    }});
    let id = flow(&h, "bad-values", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({"seconds": "eleven"})).await;
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["error"]["name"], errors::WAIT_INVALID, "{ended}");
    assert!(!ended["output"]["error"].to_string().contains("eleven"), "{ended}");
    h.stop().await;
}

/// C9, C10, C13: a signal to a waiting run is delivered to its wait, whose `resultPath` takes
/// the payload; the signal names the wait's step and its sender.
#[sqlx::test(migrations = false)]
async fn a_signal_resumes_its_wait_with_the_payload(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let (definition, attributes) = signal_wait(json!({}));
    let id = flow(&h, "signalled", definition, attributes).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    let waiting = run(&h, &run_id).await;
    assert_eq!(
        waiting["waiting"]["signal"],
        json!({"name": "go", "key": null}),
        "{waiting}"
    );
    assert_eq!(waiting["waiting"]["until"], Value::Null, "{waiting}");

    let signal = sent(&h, &run_id, json!({"name": "go", "payload": {"ok": true}})).await;
    assert_eq!(signal["status"], "DELIVERED", "{signal}");
    assert!(signal["deliveredAt"].is_string(), "{signal}");
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["answer"], json!({"ok": true}), "{ended}");
    let wait_step = step_id(&h, crate::testing::parse_any(&run_id).unwrap(), "Wait").await;
    assert_eq!(signals(&h, &run_id).await, [("DELIVERED".to_owned(), Some(wait_step))]);
    let mut admin = h.tdb.admin().await;
    let sender: Option<Uuid> = sqlx::query_scalar("SELECT sent_by_id FROM flow_signal WHERE run_id = $1")
        .bind(crate::testing::parse_any(&run_id).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(sender, Some(h.admin));
    h.stop().await;
}

/// C10: a resumed run acts as its own actor, not as the signal's sender.
#[sqlx::test(migrations = false)]
async fn the_resumed_run_keeps_its_actor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tool_row(&h, "test.actor").await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let workers = workers(&h, Tools::new().with("test.actor", Arc::new(Actors(seen.clone())))).await;
    let definition = json!({"startAt": "Wait", "states": {
        "Wait": {"type": "wait", "signal": {"name": "go"}, "next": "Who"},
        "Who": {"type": "task", "tool": "test.actor", "end": true},
    }});
    let id = flow(&h, "actor", definition, json!({"signals": {"go": {}}})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    // The run acts as another user (as a run-as flow's would); the admin sends the signal.
    let other = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE flow_run SET actor_id = $2 WHERE id = $1")
        .bind(crate::testing::parse_any(&run_id).unwrap())
        .bind(other)
        .execute(&mut admin)
        .await
        .unwrap();
    sent(&h, &run_id, json!({"name": "go"})).await;
    drain(&workers).await;
    assert_eq!(run(&h, &run_id).await["status"], "SUCCEEDED");
    assert_eq!(*seen.lock().unwrap(), [Some(other)]);
    h.stop().await;
}

/// Records the actor of each call.
struct Actors(Arc<Mutex<Vec<Option<Uuid>>>>);

impl Tool for Actors {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        self.0.lock().unwrap().push(call.actor);
        async { Ok(json!({})) }.boxed()
    }
}

/// C9: a signal sent before its wait starts is `PENDING`, and the wait takes it when it
/// starts; sent while a wait starts, it is taken exactly once either way.
#[sqlx::test(migrations = false)]
async fn a_send_racing_a_wait_start_is_taken_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "First", "states": {
        "First": {"type": "pass", "next": "Wait"},
        "Wait": {"type": "wait", "signal": {"name": "go"}, "resultPath": "$.answer", "next": "Done"},
        "Done": {"type": "succeed"},
    }});
    let id = flow(&h, "races", definition, json!({"signals": {"go": {}}})).await;
    for round in 0..4 {
        let run_id = launch(&h, &id, json!({})).await;
        let payload = json!({"round": round});
        if round == 0 {
            assert_eq!(
                sent(&h, &run_id, json!({"name": "go", "payload": payload})).await["status"],
                "PENDING"
            );
            drain(&workers).await;
        } else {
            let (sent, ()) = tokio::join!(
                send(&h, &run_id, json!({"name": "go", "payload": payload})),
                drain(&workers)
            );
            assert_eq!(sent.0, StatusCode::CREATED, "{}", sent.1);
            drain(&workers).await;
        }
        let ended = run(&h, &run_id).await;
        assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
        assert_eq!(ended["output"]["answer"], payload, "{ended}");
        let taken = signals(&h, &run_id).await;
        assert_eq!(taken.len(), 1, "{taken:?}");
        assert_eq!(taken[0].0, "DELIVERED", "{taken:?}");
    }
    h.stop().await;
}

/// C9, C12: of two waits for the same name and key, the one that started waiting first takes a
/// signal; a key ends only the wait with that key, and no key only a wait without one.
#[sqlx::test(migrations = false)]
async fn the_oldest_wait_takes_the_signal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Each", "states": {"Each": {"type": "map", "itemsPath": "$.input.items",
        "iterator": {"startAt": "Wait", "states": {
            "Wait": {"type": "wait", "signal": {"name": "go"}, "resultPath": "$.answer", "end": true}}},
        "resultPath": "$.results", "end": true}}});
    let id = flow(&h, "oldest", definition, json!({"signals": {"go": {}}})).await;
    let run_id = launch(&h, &id, json!({"items": ["a", "b"]})).await;
    drain(&workers).await;
    let items = children(&h, &run_id).await;
    assert_eq!(
        items.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
        ["WAITING", "WAITING"]
    );

    assert_eq!(
        sent(&h, &run_id, json!({"name": "go", "key": "a"})).await["status"],
        "PENDING"
    );
    assert_eq!(
        sent(&h, &run_id, json!({"name": "go", "payload": 1})).await["status"],
        "DELIVERED"
    );
    let first = step_id(&h, items[0].0, "Wait").await;
    assert_eq!(signals(&h, &run_id).await[1], ("DELIVERED".to_owned(), Some(first)));
    assert_eq!(
        sent(&h, &run_id, json!({"name": "go", "payload": 2})).await["status"],
        "DELIVERED"
    );
    drain(&workers).await;
    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["results"][0]["answer"], 1, "{ended}");
    assert_eq!(ended["output"]["results"][1]["answer"], 2, "{ended}");
    let statuses: Vec<String> = signals(&h, &run_id).await.into_iter().map(|(s, _)| s).collect();
    assert_eq!(
        statuses,
        ["DISCARDED", "DELIVERED", "DELIVERED"],
        "the keyed one went unused"
    );
    h.stop().await;
}

/// C8: `flows.signal.max-pending-per-run` bounds the signals no wait has taken.
#[sqlx::test(migrations = false)]
async fn the_pending_limit_is_a_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("flows.signal.max-pending-per-run", "2")]).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "First", "states": {
        "First": {"type": "wait", "seconds": 3600, "next": "Wait"},
        "Wait": {"type": "wait", "signal": {"name": "go"}, "next": "Done"},
        "Done": {"type": "succeed"},
    }});
    let id = flow(&h, "buffers", definition, json!({"signals": {"go": {}}})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    for _ in 0..2 {
        assert_eq!(sent(&h, &run_id, json!({"name": "go"})).await["status"], "PENDING");
    }
    let (status, body) = send(&h, &run_id, json!({"name": "go"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), core_flow_runs::FLOW_SIGNAL_BUFFER_FULL, "{body}");
    assert_eq!(body["errors"][0]["meta"]["limit"], 2, "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["setting"],
        core_flow_runs::MAX_PENDING_SIGNALS_KEY,
        "{body}"
    );
    assert_eq!(signals(&h, &run_id).await.len(), 2, "a refused signal writes nothing");
    h.stop().await;
}

/// C8: a send is refused before anything is written: an unknown run, an oversized or invalid
/// payload, an undeclared name, a child run, a final run.
#[sqlx::test(migrations = false)]
async fn a_refused_signal_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("flows.signal.max-payload-bytes", "64")]).await;
    let workers = workers(&h, Tools::new()).await;
    let schema = json!({"type": "object", "required": ["approved"], "properties": {"approved": {"type": "boolean"}}});
    let definition = json!({"startAt": "Each", "states": {"Each": {"type": "map", "itemsPath": "$.input.items",
        "iterator": {"startAt": "Wait", "states": {
            "Wait": {"type": "wait", "signal": {"name": "go", "keyPath": "$.item"}, "end": true}}},
        "end": true}}});
    let id = flow(
        &h,
        "refuses",
        definition,
        json!({"signals": {"go": {"payloadSchema": schema}}}),
    )
    .await;
    let run_id = launch(&h, &id, json!({"items": ["a"]})).await;
    drain(&workers).await;

    let cases = [
        (
            Uuid::now_v7().to_string(),
            json!({"name": "go"}),
            StatusCode::BAD_REQUEST,
            "reference",
            "/data/relationships/run",
        ),
        (
            run_id.clone(),
            json!({"name": "go", "payload": {"approved": true, "pad": "x".repeat(64)}}),
            StatusCode::BAD_REQUEST,
            "maxBytes",
            "/data/attributes/payload",
        ),
        (
            run_id.clone(),
            json!({"name": "go", "payload": {"approved": "yes"}}),
            StatusCode::BAD_REQUEST,
            "type",
            "/data/attributes/payload/approved",
        ),
        (
            run_id.clone(),
            json!({"name": "stop"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "FLOW_SIGNAL_UNDECLARED",
            "/data/attributes/name",
        ),
        (
            children(&h, &run_id).await[0].0.to_string(),
            json!({"name": "go", "key": "a", "payload": {"approved": true}}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "FLOW_RUN_NOT_ROOT",
            "/data/relationships/run",
        ),
    ];
    for (run, attributes, status, expected, pointer) in cases {
        let (got, body) = send(&h, &run, attributes).await;
        assert_eq!(got, status, "{body}");
        assert_eq!(code(&body), expected, "{body}");
        assert_eq!(body["errors"][0]["source"]["pointer"], pointer, "{body}");
    }
    assert!(signals(&h, &run_id).await.is_empty());

    let (status, body) = cancel(&h, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h,
        &run_id,
        json!({"name": "go", "key": "a", "payload": {"approved": true}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), core_flow_runs::FLOW_RUN_FINAL, "{body}");
    h.stop().await;
}

/// C13: when a run ends, its `PENDING` signals are `DISCARDED`; a signal is never updated or
/// deleted by a client.
#[sqlx::test(migrations = false)]
async fn pending_signals_are_discarded_when_the_run_ends(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let (definition, attributes) = signal_wait(json!({"signal": {"name": "go", "key": "x"}}));
    let id = flow(&h, "discards", definition, attributes).await;

    let succeeds = launch(&h, &id, json!({})).await;
    let cancelled = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    sent(&h, &succeeds, json!({"name": "go", "key": "y"})).await;
    sent(&h, &succeeds, json!({"name": "go", "key": "x"})).await;
    let other = sent(&h, &cancelled, json!({"name": "go", "key": "y"})).await;
    drain(&workers).await;
    let (status, body) = cancel(&h, &cancelled).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let statuses = |rows: Vec<(String, Option<Uuid>)>| rows.into_iter().map(|(s, _)| s).collect::<Vec<_>>();
    assert_eq!(statuses(signals(&h, &succeeds).await), ["DISCARDED", "DELIVERED"]);
    assert_eq!(statuses(signals(&h, &cancelled).await), ["DISCARDED"]);
    assert_eq!(other["status"], "PENDING");

    let mut admin = h.tdb.admin().await;
    let signal: Uuid = sqlx::query_scalar("SELECT id FROM flow_signal WHERE run_id = $1")
        .bind(crate::testing::parse_any(&cancelled).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let body = json!({"data": {"type": "flow-signals", "id": signal, "attributes": {"key": "z"}}});
    let (status, _) = h
        .call(Method::PATCH, &format!("flow-signals/{signal}"), Some(body))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h.call(Method::DELETE, &format!("flow-signals/{signal}"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    h.stop().await;
}

/// C12: a branch's uncaught failure cancels its waiting sibling and the sibling's wait step.
#[sqlx::test(migrations = false)]
async fn a_branch_failure_cancels_waiting_siblings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Both", "states": {"Both": {"type": "parallel", "end": true, "branches": [
        {"startAt": "Wait", "states": {"Wait": {"type": "wait", "seconds": 3600, "end": true}}},
        {"startAt": "Later", "states": {
            "Later": {"type": "wait", "seconds": 1, "next": "Fail"},
            "Fail": {"type": "fail", "error": "Test.Fail"}}},
    ]}}});
    let id = flow(&h, "branches", definition, json!({})).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;

    let ended = run(&h, &run_id).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(error_name(&ended), errors::BRANCH_FAILED, "{ended}");
    let branches = children(&h, &run_id).await;
    assert_eq!(branches[0].1, "CANCELLED");
    assert_eq!(
        steps(&h, &branches[0].0.to_string()).await,
        [("Wait".to_owned(), "CANCELLED".to_owned(), 1, false)]
    );
    h.stop().await;
}

/// C12: a map item that waits keeps its `maxConcurrency` slot until its wait ends.
#[sqlx::test(migrations = false)]
async fn a_waiting_item_keeps_its_concurrency_slot(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let definition = json!({"startAt": "Each", "states": {"Each": {"type": "map", "itemsPath": "$.input.items",
        "maxConcurrency": 1,
        "iterator": {"startAt": "Wait", "states": {
            "Wait": {"type": "wait", "signal": {"name": "go", "keyPath": "$.item"}, "end": true}}},
        "end": true}}});
    let id = flow(&h, "slots", definition, json!({"signals": {"go": {}}})).await;
    let run_id = launch(&h, &id, json!({"items": ["a", "b"]})).await;
    drain(&workers).await;
    assert_eq!(children(&h, &run_id).await.len(), 1, "b waits for a's slot");

    assert_eq!(
        sent(&h, &run_id, json!({"name": "go", "key": "b"})).await["status"],
        "PENDING"
    );
    assert_eq!(
        sent(&h, &run_id, json!({"name": "go", "key": "a"})).await["status"],
        "DELIVERED"
    );
    drain(&workers).await;
    assert_eq!(
        run(&h, &run_id).await["status"],
        "SUCCEEDED",
        "b took its buffered signal"
    );
    assert_eq!(children(&h, &run_id).await.len(), 2);
    h.stop().await;
}

/// C17: a `from-failure` retry of a run that failed at a wait starts the wait anew, and the old
/// run's signals stay with it.
#[sqlx::test(migrations = false)]
async fn from_failure_at_a_wait_starts_it_anew(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let workers = workers(&h, Tools::new()).await;
    let (definition, mut attributes) = signal_wait(json!({}));
    attributes["timeoutSeconds"] = json!(1);
    let id = flow(&h, "retried", definition, attributes).await;
    let run_id = launch(&h, &id, json!({})).await;
    drain(&workers).await;
    sent(&h, &run_id, json!({"name": "go", "key": "other"})).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drain(&workers).await;
    assert_eq!(error_name(&run(&h, &run_id).await), errors::RUN_TIMEOUT);

    let document = linked(
        json!({"mode": "from-failure"}),
        &[("retryOf", "flow-runs", Some(&run_id))],
    );
    let retry = h.create_document("flow-runs", document).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    drain(&workers).await;
    let waiting = run(&h, &retry).await;
    assert_eq!(waiting["status"], "WAITING", "{waiting}");
    assert_eq!(waiting["waiting"]["state"], "Wait", "{waiting}");
    assert!(
        signals(&h, &retry).await.is_empty(),
        "the old run's signals are not carried over"
    );
    assert_eq!(
        sent(&h, &retry, json!({"name": "go", "payload": "again"})).await["status"],
        "DELIVERED"
    );
    drain(&workers).await;
    assert_eq!(run(&h, &retry).await["output"]["answer"], "again");
    h.stop().await;
}
