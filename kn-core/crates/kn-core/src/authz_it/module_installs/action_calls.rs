//! Kn-dev spec p4/04 C1–C15a on the core process as `serve` wires it: a flow task calls the
//! recording module's action, an async action parks the run on its module task, and the module
//! completes it as its install's principal.

use crate::authz_it::apply_prereqs::{SERVICE, with_amr};

use super::*;

const TASKS: &str = "module-tasks";
const HEARTBEATS: &str = "module-task-heartbeats";

/// The `flow-tools` row of action `key` of module `id`.
fn tool_row(id: &str, key: &str, extra: Value) -> Value {
    let mut row = json!({
        "key": format!("{id}.{key}"),
        "displayName": format!("Action {key}"),
        "kind": "module",
        "owner": format!("module:{id}"),
        "inputSchema": {"type": "object", "additionalProperties": false,
            "properties": {"orderId": {"type": "string"}}},
        "outputSchema": {"type": "object", "additionalProperties": false, "required": ["rows"],
            "properties": {"rows": {"type": "integer", "minimum": 0}}},
        "errors": ["Orders.NotFound"],
        "idempotent": true,
    });
    for (member, value) in extra.as_object().into_iter().flatten() {
        row[member] = value.clone();
    }
    row
}

/// A version of module `id` with the actions `actions` (manifest entries) and their rows.
fn with_actions<'a>(id: &'a str, version: &'a str, rows: Vec<Value>, more: Vec<Value>) -> Version<'a> {
    let mut files = vec![records("flow-tools", Value::Array(rows))];
    files.extend(more);
    Version {
        id,
        version,
        files,
        permissions: json!({}),
    }
}

fn task_flow(tool: &str, task: Value) -> Value {
    let mut state = json!({"type": "task", "tool": tool, "parameters": {"orderId": "A-17"},
        "resultPath": "$.result", "end": true});
    for (member, value) in task.as_object().into_iter().flatten() {
        state[member] = value.clone();
    }
    json!({"startAt": "Sync", "states": {"Sync": state}})
}

impl Fixture {
    async fn api(&self, method: Method, rest: &str, user: Uuid, body: Option<Value>) -> (StatusCode, Value) {
        self.h
            .call(method, &api_path(&self.h.b, rest), &self.h.b, Some(user), body)
            .await
    }

    /// As the install's service principal (`amr` `service`).
    async fn as_module(&self, method: Method, rest: &str, principal: Uuid, body: Option<Value>) -> (StatusCode, Value) {
        with_amr(
            &self.h,
            SERVICE,
            method,
            &api_path(&self.h.b, rest),
            &self.h.b,
            principal,
            body,
        )
        .await
    }

    /// An active manual flow named `name` with `definition`; its id.
    async fn flow(&self, name: &str, definition: Value) -> String {
        let flow = json!({"data": {"type": "flows", "attributes": {"name": name, "displayName": name,
            "trigger": {"type": "manual", "config": {}}, "active": true, "definition": definition}}});
        let (status, body) = self.api(Method::POST, "flows", self.h.b.admin, Some(flow)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn launch(&self, flow: &str, user: Uuid) -> String {
        let launch = json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
        let (status, body) = self.api(Method::POST, "flow-runs", user, Some(launch)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn run(&self, run: &str) -> Value {
        let (status, body) = self
            .api(Method::GET, &format!("flow-runs/{run}"), self.h.b.admin, None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    /// The run once its status is one of `statuses` (20 s at most).
    async fn run_at(&self, run: &str, statuses: &[&str]) -> Value {
        let mut seen = Value::Null;
        for _ in 0..200 {
            seen = self.run(run).await;
            if statuses.contains(&seen["status"].as_str().unwrap_or_default()) {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the run {run} never reached {statuses:?}: {seen}");
    }

    async fn ended(&self, run: &str) -> Value {
        self.run_at(run, &["SUCCEEDED", "FAILED", "CANCELLED"]).await
    }

    /// The module's action calls, oldest first: `(path, headers, body)`.
    fn action_calls(&self) -> Vec<(String, super::super::module_calls::Seen, Value)> {
        self.module
            .requests()
            .into_iter()
            .filter(|seen| seen.target().starts_with("/actions/"))
            .map(|seen| {
                let body = serde_json::from_slice(&seen.body).unwrap();
                (seen.target(), seen, body)
            })
            .collect()
    }

    async fn task_status(&self, task: &str) -> String {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT status FROM module_task WHERE id = $1")
            .bind(crate::testing::parse_any(task).unwrap())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

fn answer(status: u16, body: &str) -> Answer {
    Answer {
        status,
        ..Answer::ok(body)
    }
}

/// R1–R4, C1, C3, C4: a flow task calls the module's action, signed, with its parameters and the
/// install's resolved settings; the module's output is the task's result. C3: a disable holds for
/// the next call with no restart, and the module is not called.
#[sqlx::test(migrations = false)]
async fn a_flow_task_calls_the_modules_action_signed_with_its_parameters_and_settings(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    let settings = json!({
        "path": "module-settings.json",
        "content": json!({"formatVersion": 1, "settings": [
            {"key": "region", "displayName": "Region", "schema": {"enum": ["eu", "us"]}, "default": "eu"}]}).to_string()
    });
    let version = with_actions(
        "acc-actions",
        "1.0.0",
        vec![tool_row("acc-actions", "sync", json!({}))],
        vec![settings],
    );
    let stored = f
        .stored_with(&version, &json!({"actions": [{"key": "sync", "timeoutMs": 5000}]}))
        .await;

    // The plan lists the action; the install lifts no blocker.
    let (status, body) = f.plan(&install_of(&stored)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["blockers"], json!([]), "{body}");
    assert_eq!(
        body["data"]["attributes"]["consent"]["capabilities"],
        json!([{"kind": "action", "key": "sync", "runtime": "http", "async": false, "permission": null,
            "timeoutMs": 5000}])
    );
    let (install, _) = f.install(&stored).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active");

    f.module.answer(Answer::ok(r#"{"output": {"rows": 42}}"#));
    let flow = f.flow("sync-orders", task_flow("acc-actions.sync", json!({}))).await;
    let run = f.launch(&flow, f.h.b.admin).await;
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["result"], json!({"rows": 42}), "{ended}");

    let calls = f.action_calls();
    assert_eq!(calls.len(), 1);
    let (path, seen, body) = &calls[0];
    assert_eq!(path, "/actions/sync");
    assert!(seen.head.starts_with("POST "), "{}", seen.head);
    assert!(seen.header("authorization").is_some_and(|v| v.starts_with("Bearer ")));
    assert_eq!(seen.header("kn-access-token").as_deref(), Some(TOKEN_CANARY));
    assert_eq!(seen.header("content-type").as_deref(), Some("application/json"));
    assert_eq!(
        seen.header("idempotency-key"),
        body["callId"].as_str().map(str::to_owned)
    );
    assert_eq!(body["action"], json!("sync"));
    assert_eq!(body["runId"], json!(run));
    assert_eq!(body["flowId"], json!(flow));
    assert_eq!(body["step"], json!("Sync"));
    assert_eq!(body["attempt"], json!(1));
    assert_eq!(body["record"], Value::Null);
    assert_eq!(body["parameters"], json!({"orderId": "A-17"}));
    assert_eq!(body["settings"], json!({"region": "eu"}));
    assert_eq!(body["timeoutMs"], json!(5000));
    assert!(body.get("task").is_none(), "a sync action has no task: {body}");
    assert!(body.get("tenantId").is_none());

    // A settings change holds for the next call.
    let (status, _) = f.patch(install, json!({"settings": {"region": "us"}}), false).await;
    assert_eq!(status, StatusCode::OK);
    let run = f.launch(&flow, f.h.b.admin).await;
    assert_eq!(f.ended(&run).await["status"], "SUCCEEDED");
    assert_eq!(f.action_calls()[1].2["settings"], json!({"region": "us"}));

    // R6, C27: a disabled install's action is Module.Unavailable, and the module is not called.
    let (status, _) = f.patch(install, json!({"enabled": false}), false).await;
    assert_eq!(status, StatusCode::OK);
    let run = f.launch(&flow, f.h.b.admin).await;
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(ended["error"]["name"], "Module.Unavailable", "{ended}");
    assert_eq!(f.action_calls().len(), 2, "a refused call never reaches the module");
}

/// R5, C5, C6: a listed error is the flow's to catch by its name; a `4xx` and an output outside
/// the schema are `States.TaskFailed` and never open the breaker; a `503` is `Module.Unavailable`,
/// and a retry calls again with a new idempotency key.
#[sqlx::test(migrations = false)]
async fn the_modules_answer_decides_the_task(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("modules.breaker.failure-threshold", "1")]).await;
    let version = with_actions(
        "acc-answers",
        "1.0.0",
        vec![tool_row("acc-answers", "sync", json!({}))],
        Vec::new(),
    );
    let stored = f.stored_with(&version, &json!({"actions": [{"key": "sync"}]})).await;
    let (install, _) = f.install(&stored).await;
    f.settled(install).await;
    let plain = f.flow("plain", task_flow("acc-answers.sync", json!({}))).await;

    f.module.answer(Answer::ok(
        r#"{"error": {"name": "Orders.NotFound", "cause": "no A-17"}}"#,
    ));
    let caught = f
        .flow(
            "caught",
            json!({"startAt": "Sync", "states": {
                "Sync": {"type": "task", "tool": "acc-answers.sync", "parameters": {"orderId": "A-17"},
                    "catch": [{"errorEquals": ["Orders.NotFound"], "next": "Missing", "resultPath": "$.why"}],
                    "end": true},
                "Missing": {"type": "pass", "end": true}}}),
        )
        .await;
    let run = f.launch(&caught, f.h.b.admin).await;
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["why"]["name"], "Orders.NotFound", "{ended}");
    assert_eq!(ended["output"]["why"]["cause"], "no A-17", "{ended}");

    for (status, body) in [
        (200, r#"{"error": {"name": "Orders.Unlisted"}}"#),
        (422, r#"{"errors": [{"code": "BAD_INPUT"}]}"#),
        (200, r#"{"output": {"rows": -1}}"#),
        (202, ""),
    ] {
        f.module.answer(answer(status, body));
        let run = f.launch(&plain, f.h.b.admin).await;
        let ended = f.ended(&run).await;
        assert_eq!(ended["status"], "FAILED", "{status} {body}: {ended}");
        assert_eq!(ended["error"]["name"], "States.TaskFailed", "{status} {body}: {ended}");
    }
    // C29: none of those counted, even at a threshold of one.
    assert_eq!(f.health_rows().await, 0, "a 4xx never opens the breaker");

    // A 503 is an outage the flow may retry: a new attempt, a new idempotency key.
    let before = f.action_calls().len();
    f.module.answer(answer(503, "down"));
    let retried = f
        .flow(
            "retried",
            task_flow(
                "acc-answers.sync",
                json!({"retry": [{"errorEquals": ["Module.Unavailable"], "intervalSeconds": 1, "maxRetries": 1}]}),
            ),
        )
        .await;
    let run = f.launch(&retried, f.h.b.admin).await;
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    // The first 503 opened the breaker (threshold 1), so the retry is refused at admission: the
    // module saw one call, and both attempts are Module.Unavailable.
    assert_eq!(ended["error"]["name"], "Module.Unavailable", "{ended}");
    assert_eq!(f.action_calls().len(), before + 1);
    assert_eq!(f.health_rows().await, 1);
}

/// C6: a retry is a new attempt with a new call id, so a new `Idempotency-Key`.
#[sqlx::test(migrations = false)]
async fn a_retry_calls_again_with_a_new_idempotency_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("modules.breaker.failure-threshold", "50")]).await;
    let version = with_actions(
        "acc-retry",
        "1.0.0",
        vec![tool_row("acc-retry", "sync", json!({}))],
        Vec::new(),
    );
    let stored = f.stored_with(&version, &json!({"actions": [{"key": "sync"}]})).await;
    let (install, _) = f.install(&stored).await;
    f.settled(install).await;
    f.module.answer(answer(503, "down"));
    let flow = f
        .flow(
            "retried",
            task_flow(
                "acc-retry.sync",
                json!({"retry": [{"errorEquals": ["Module.Unavailable"], "intervalSeconds": 1, "maxRetries": 2}]}),
            ),
        )
        .await;
    let run = f.launch(&flow, f.h.b.admin).await;
    let ended = f.ended(&run).await;
    assert_eq!(ended["error"]["name"], "Module.Unavailable", "{ended}");
    let calls = f.action_calls();
    assert_eq!(calls.len(), 3, "the first call and two retries");
    let keys: Vec<String> = calls
        .iter()
        .map(|(_, seen, _)| seen.header("idempotency-key").unwrap())
        .collect();
    assert_ne!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[2]);
    assert_ne!(keys[0], keys[2]);
    let attempts: Vec<&Value> = calls.iter().map(|(_, _, body)| &body["attempt"]).collect();
    assert_eq!(attempts, [&json!(1), &json!(2), &json!(3)]);
    for (_, seen, body) in &calls {
        assert_eq!(
            seen.header("idempotency-key"),
            body["callId"].as_str().map(str::to_owned)
        );
    }
}

/// C7: an action's permission is checked against the run's identity before the module is called.
#[sqlx::test(migrations = false)]
async fn an_actions_permission_is_checked_against_the_runs_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = with_actions(
        "acc-guarded",
        "1.0.0",
        vec![tool_row("acc-guarded", "sync", json!({}))],
        vec![records("permissions", json!([permission_row("ACC_GUARDED__SYNC")]))],
    );
    // A permission that resolves nowhere blocks the plan.
    let unknown = f
        .stored_with(
            &with_actions(
                "acc-unknown",
                "1.0.0",
                vec![tool_row("acc-unknown", "sync", json!({}))],
                Vec::new(),
            ),
            &json!({"actions": [{"key": "sync", "permission": "ACC_UNKNOWN__NOPE"}]}),
        )
        .await;
    let (_, body) = f.plan(&install_of(&unknown)).await;
    let blockers = &body["data"]["attributes"]["blockers"];
    assert_eq!(blockers[0]["code"], "PERMISSION_UNKNOWN", "{body}");
    assert_eq!(blockers[0]["pointer"], "/actions/0/permission", "{body}");

    let stored = f
        .stored_with(
            &version,
            &json!({"actions": [{"key": "sync", "permission": "ACC_GUARDED__SYNC"}]}),
        )
        .await;
    let (install, _) = f.install(&stored).await;
    f.settled(install).await;
    f.module.answer(Answer::ok(r#"{"output": {"rows": 1}}"#));
    let flow = f.flow("guarded", task_flow("acc-guarded.sync", json!({}))).await;

    // A user whose profile runs flows but does not hold the module's permission.
    let admin = f.h.b.admin;
    let (status, body) =
        f.h.post(&f.h.b, admin, "profiles", json!({"name": "Module Runner"}))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = f.h.post(&f.h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // A launch names the actor, a `users` reference.
    let users =
        json!({"profileId": profile, "collectionId": f.h.collection_id(&f.h.b, "users").await, "canRead": true});
    let (status, body) = f.h.post(&f.h.b, admin, "profile-object-permissions", users).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let runner = f.h.user(&f.h.b, "runner@tenant-b.example.com", "Module Runner").await;
    let mut refused = Value::Null;
    for _ in 0..50 {
        let launch = json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
        let (status, body) = f.api(Method::POST, "flow-runs", runner, Some(launch)).await;
        if status == StatusCode::CREATED {
            refused = f.ended(&resource_id(&body)).await;
            break;
        }
        // The new profile's grants are still converging.
        refused = json!({"launch": status.as_u16(), "body": body});
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(refused["status"], "FAILED", "{refused}");
    assert_eq!(refused["error"]["name"], "Module.Forbidden", "{refused}");
    assert!(f.action_calls().is_empty(), "the module is not called");

    let grant = json!({"profileId": profile, "permissionName": "ACC_GUARDED__SYNC"});
    let (status, body) = f.h.post(&f.h.b, admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The bundle converges; then the run's identity holds it.
    let mut last = Value::Null;
    for _ in 0..50 {
        let run = f.launch(&flow, runner).await;
        last = f.ended(&run).await;
        if last["status"] == "SUCCEEDED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(last["status"], "SUCCEEDED", "{last}");
    assert_eq!(f.action_calls().len(), 1);
    // The call names the user the run acts for, and how.
    let assertion = f.action_calls()[0].1.header("authorization").unwrap();
    let claims = assertion
        .trim_start_matches("Bearer ")
        .split('.')
        .nth(1)
        .unwrap()
        .to_owned();
    let claims: Value = serde_json::from_slice(
        &base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, claims).unwrap(),
    )
    .unwrap();
    assert_eq!(claims["caller"]["sub"], json!(runner), "{claims}");
    assert_eq!(claims["caller"]["user_type"], "INTERNAL", "{claims}");
    assert_eq!(claims["caller"]["source"], "initiator", "{claims}");
}

fn completion(task: &str, attributes: Value) -> Value {
    json!({"data": {"type": TASKS, "id": task, "attributes": attributes}})
}

fn heartbeat(task: &str) -> Value {
    json!({"data": {"type": HEARTBEATS, "relationships": {"task": {"data": {"type": TASKS, "id": task}}}}})
}

/// R7, R9, R10, C10–C14: an async action parks the run until the module completes its task; only
/// the install's own principal completes it, once; a heartbeat returns a token and never extends
/// the task.
#[sqlx::test(migrations = false)]
async fn an_async_action_parks_the_run_until_the_module_completes_its_task(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = with_actions(
        "acc-async",
        "1.0.0",
        vec![tool_row("acc-async", "export", json!({"maxTimeoutSeconds": 600}))],
        Vec::new(),
    );
    let stored = f
        .stored_with(
            &version,
            &json!({"actions": [{"key": "export", "async": {"maxDurationSeconds": 600}}]}),
        )
        .await;
    let (install, _) = f.install(&stored).await;
    let row = f.settled(install).await;
    let principal = row.principal;

    f.module.answer(answer(202, ""));
    let flow = f
        .flow("export", task_flow("acc-async.export", json!({"timeoutSeconds": 300})))
        .await;
    let run = f.launch(&flow, f.h.b.admin).await;
    let waiting = f.run_at(&run, &["WAITING"]).await;
    let (_, _, sent) = f.action_calls().pop().unwrap();
    let task = sent["task"]["id"].as_str().unwrap().to_owned();
    assert!(sent["task"]["expiresAt"].is_string(), "{sent}");
    assert_eq!(waiting["waiting"]["moduleTask"]["id"], json!(task), "{waiting}");
    assert_eq!(waiting["waiting"]["state"], "Sync");
    assert_eq!(waiting["waiting"]["signal"], Value::Null);
    assert_eq!(waiting["waiting"]["until"], sent["task"]["expiresAt"], "{waiting}");

    // C15a: an admin reads the task through the collection; the module reads its own.
    let (status, body) = f.api(Method::GET, &format!("{TASKS}/{task}"), f.h.b.admin, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], "PENDING", "{body}");
    let (status, body) = f
        .as_module(Method::GET, &format!("{TASKS}/{task}"), principal, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["action"], "export", "{body}");
    assert_eq!(body["data"]["relationships"]["run"]["data"]["id"], json!(run), "{body}");
    assert_eq!(
        body["data"]["relationships"]["tenantModule"]["data"]["id"],
        json!(install),
        "{body}"
    );

    // C14: a heartbeat hands out the install's token and leaves the deadline alone.
    let (status, body) = f
        .as_module(Method::POST, HEARTBEATS, principal, Some(heartbeat(&task)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["accessToken"], TOKEN_CANARY, "{body}");
    assert_eq!(
        body["data"]["attributes"]["taskExpiresAt"], sent["task"]["expiresAt"],
        "{body}"
    );
    assert!(body["data"]["attributes"]["accessTokenExpiresAt"].is_string(), "{body}");

    // R10, C12 (1), (2): only the install's own principal completes it.
    let good = completion(&task, json!({"status": "SUCCEEDED", "output": {"rows": 42}}));
    let (status, body) = f
        .api(
            Method::PATCH,
            &format!("{TASKS}/{task}"),
            f.h.b.admin,
            Some(good.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "an admin is no module: {body}");
    let (status, _) = f
        .api(Method::POST, HEARTBEATS, f.h.b.admin, Some(heartbeat(&task)))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unknown = Uuid::now_v7().to_string();
    let (status, _) = f
        .as_module(
            Method::PATCH,
            &format!("{TASKS}/{unknown}"),
            principal,
            Some(completion(&unknown, json!({"status": "SUCCEEDED", "output": {}}))),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // C12 (3): the body, then the action's contract; a refused completion changes nothing.
    for (attributes, status, code) in [
        (json!({"status": "PENDING"}), StatusCode::BAD_REQUEST, "enum"),
        (
            json!({"status": "SUCCEEDED", "output": {"rows": 1}, "expiresAt": "2099-01-01T00:00:00Z"}),
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
        ),
        (
            json!({"status": "SUCCEEDED", "output": {"rows": -1}}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "MODULE_TASK_OUTCOME_INVALID",
        ),
        (
            json!({"status": "FAILED", "error": {"name": "Orders.Unlisted"}}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "MODULE_TASK_OUTCOME_INVALID",
        ),
    ] {
        let (got, body) = f
            .as_module(
                Method::PATCH,
                &format!("{TASKS}/{task}"),
                principal,
                Some(completion(&task, attributes)),
            )
            .await;
        assert_eq!(got, status, "{body}");
        assert_eq!(body["errors"][0]["code"], code, "{body}");
    }
    assert_eq!(f.task_status(&task).await, "PENDING");
    assert_eq!(f.run(&run).await["status"], "WAITING");

    let (status, body) = f
        .as_module(Method::PATCH, &format!("{TASKS}/{task}"), principal, Some(good.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], "SUCCEEDED", "{body}");
    assert_eq!(body["data"]["attributes"]["output"], json!({"rows": 42}), "{body}");
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
    assert_eq!(ended["output"]["result"], json!({"rows": 42}), "{ended}");
    assert_eq!(ended["waiting"], Value::Null, "{ended}");

    // The same completion again is accepted; a different one, and a heartbeat, are final.
    let (status, _) = f
        .as_module(Method::PATCH, &format!("{TASKS}/{task}"), principal, Some(good))
        .await;
    assert_eq!(status, StatusCode::OK);
    let other = completion(&task, json!({"status": "SUCCEEDED", "output": {"rows": 7}}));
    let (status, body) = f
        .as_module(Method::PATCH, &format!("{TASKS}/{task}"), principal, Some(other))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "MODULE_TASK_FINAL", "{body}");
    assert_eq!(body["errors"][0]["meta"]["status"], "SUCCEEDED", "{body}");
    let (status, body) = f
        .as_module(Method::POST, HEARTBEATS, principal, Some(heartbeat(&task)))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "no token past the task: {body}");
    assert!(!body.to_string().contains(TOKEN_CANARY));

    // A failed task raises the module's listed error.
    let run = f.launch(&flow, f.h.b.admin).await;
    f.run_at(&run, &["WAITING"]).await;
    let task = f.action_calls().pop().unwrap().2["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let failed = completion(
        &task,
        json!({"status": "FAILED", "error": {"name": "Orders.NotFound", "cause": "gone"}}),
    );
    let (status, body) = f
        .as_module(Method::PATCH, &format!("{TASKS}/{task}"), principal, Some(failed))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(ended["error"]["name"], "Orders.NotFound", "{ended}");
}

/// R8, R11, C13, C15a: a task nobody completes raises `States.Timeout` at its deadline; cancelling
/// a waiting run cancels its task, and a late completion is refused.
#[sqlx::test(migrations = false)]
async fn a_task_nobody_completes_times_out_and_a_cancel_cancels_its_task(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = with_actions(
        "acc-late",
        "1.0.0",
        vec![tool_row("acc-late", "export", json!({}))],
        Vec::new(),
    );
    let stored = f
        .stored_with(
            &version,
            &json!({"actions": [{"key": "export", "async": {"maxDurationSeconds": 3600}}]}),
        )
        .await;
    let (install, _) = f.install(&stored).await;
    let principal = f.settled(install).await.principal;
    f.module.answer(answer(202, ""));

    // The task state's own timeout bounds the call and the wait together.
    let short = f
        .flow("short", task_flow("acc-late.export", json!({"timeoutSeconds": 3})))
        .await;
    let run = f.launch(&short, f.h.b.admin).await;
    f.run_at(&run, &["WAITING"]).await;
    let task = f.action_calls().pop().unwrap().2["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ended = f.ended(&run).await;
    assert_eq!(ended["status"], "FAILED", "{ended}");
    assert_eq!(ended["error"]["name"], "States.Timeout", "{ended}");
    assert_eq!(f.task_status(&task).await, "EXPIRED");
    let late = completion(&task, json!({"status": "SUCCEEDED", "output": {"rows": 1}}));
    let (status, body) = f
        .as_module(Method::PATCH, &format!("{TASKS}/{task}"), principal, Some(late))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["meta"]["status"], "EXPIRED", "{body}");

    let long = f
        .flow("long", task_flow("acc-late.export", json!({"timeoutSeconds": 600})))
        .await;
    let run = f.launch(&long, f.h.b.admin).await;
    f.run_at(&run, &["WAITING"]).await;
    let task = f.action_calls().pop().unwrap().2["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cancel = json!({"data": {"type": "flow-runs", "id": run, "attributes": {"status": "CANCELLED"}}});
    let (status, body) = f
        .api(Method::PATCH, &format!("flow-runs/{run}"), f.h.b.admin, Some(cancel))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.task_status(&task).await, "CANCELLED");
    let late = completion(&task, json!({"status": "SUCCEEDED", "output": {"rows": 1}}));
    let (status, body) = f
        .as_module(Method::PATCH, &format!("{TASKS}/{task}"), principal, Some(late))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["meta"]["status"], "CANCELLED", "{body}");

    // C15a: disabling the install cancels what it still owes.
    let run = f.launch(&long, f.h.b.admin).await;
    f.run_at(&run, &["WAITING"]).await;
    let task = f.action_calls().pop().unwrap().2["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = f.patch(install, json!({"enabled": false}), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.task_status(&task).await, "CANCELLED");
}

/// C2: an action without its row, and a row without its action, block the plan.
#[sqlx::test(migrations = false)]
async fn an_action_and_its_tool_row_are_checked_at_the_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let missing = f
        .stored_with(
            &with_actions("acc-missing", "1.0.0", Vec::new(), Vec::new()),
            &json!({"actions": [{"key": "sync"}]}),
        )
        .await;
    let (_, body) = f.plan(&install_of(&missing)).await;
    let blockers = &body["data"]["attributes"]["blockers"];
    assert_eq!(blockers[0]["code"], "MODULE_TOOL_MISSING", "{body}");
    assert_eq!(blockers[0]["pointer"], "/actions/0", "{body}");

    let undeclared = f
        .stored_with(
            &with_actions(
                "acc-extra",
                "1.0.0",
                vec![tool_row("acc-extra", "sync", json!({}))],
                Vec::new(),
            ),
            &json!({}),
        )
        .await;
    let (_, body) = f.plan(&install_of(&undeclared)).await;
    let blockers = &body["data"]["attributes"]["blockers"];
    assert_eq!(blockers[0]["code"], "MODULE_TOOL_UNDECLARED", "{body}");
    assert_eq!(blockers[0]["meta"]["key"], "acc-extra.sync", "{body}");
    assert_eq!(blockers[0]["meta"]["file"], "records/flow-tools.json", "{body}");
}
