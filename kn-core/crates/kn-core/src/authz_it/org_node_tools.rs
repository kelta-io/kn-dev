//! Kn-dev spec p9/12 R20, R21: the flow tools `org-node.provision`, `org-node.suspend`,
//! `org-node.resume` and `org-node.offboard`, through runs of the core process as `serve` wires them
//! and, for the bindings a manual run cannot take, called directly as the engine calls them.

use crate::org_lifecycle::tools::{self, BUSY, FORBIDDEN, NOT_FOUND};
use core_flow_runs::ToolCall;

use super::*;

/// A manual flow of `definition` written by `b`'s admin: its id.
async fn flow(h: &Harness, name: &str, definition: Value) -> String {
    let body = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
        "definition": definition, "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// Starts a run of `flow` as `b`'s admin with `input`: the run's id.
async fn start(h: &Harness, flow: &str, input: Value) -> String {
    let body = json!({"data": {"type": "flow-runs", "attributes": {"input": input},
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "flow-runs"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

fn org_node_id(id: Uuid) -> String {
    core_model::Prefixes::of([("org-nodes", "org")]).wire("org-nodes", &id.to_string())
}

/// Runs `flow` as `b`'s admin to its end: the run's attributes.
async fn run(h: &Harness, flow: &str, input: Value) -> Value {
    let id = start(h, flow, input).await;
    let path = api_path(&h.b, &format!("flow-runs/{id}"));
    for _ in 0..300 {
        let (status, body) = h.get(&path, &h.b, h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let attributes = &body["data"]["attributes"];
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&attributes["status"].as_str().unwrap_or_default()) {
            return attributes.clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run {id} did not end");
}

fn task(tool: &str, parameters: Value, result: &str) -> Value {
    json!({"type": "task", "tool": tool, "parameters": parameters, "retry": [], "resultPath": result, "end": true})
}

async fn node_status(h: &Harness, node: Uuid) -> Value {
    let (status, body) = h
        .get(&api_path(&h.b, &format!("org-nodes/{node}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"]["status"].clone()
}

/// The lifecycle tools over `h`'s records state, and `b`'s scope.
async fn tool_of(h: &Harness, key: &'static str) -> (Arc<dyn core_flow_runs::StepTool>, TenantScope) {
    let (records, _) = super::run_identity::state(h).await;
    let tools = tools::with_tools(core_flow_runs::Tools::new(), records);
    (tools.get_step(key).unwrap(), h.scope(&h.b).await)
}

/// One direct call of `tool` as `b`'s admin with `context`, in a transaction bound at its node
/// that commits only when `commit`: the answer.
#[allow(clippy::too_many_arguments)]
async fn call(
    h: &Harness,
    tool: &Arc<dyn core_flow_runs::StepTool>,
    scope: &TenantScope,
    context: kn_jobs::NodeContext,
    root_run: Uuid,
    parameters: Value,
    commit: bool,
) -> Result<Value, core_flow_runs::errors::FlowError> {
    let call = ToolCall {
        tenant: scope,
        run_id: root_run,
        step_id: Uuid::now_v7(),
        call_id: Uuid::now_v7(),
        flow_id: None,
        record: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(30),
        root_run_id: root_run,
        actor: Some(h.b.admin),
        parameters: &parameters,
        written: Some(&parameters),
        context: Some(context),
        actor_via: None,
    };
    let prepared = tool.prepare(call).await?;
    let mut tx = h.db.begin_tenant(scope, context.binding()).await.unwrap();
    let answer = prepared.call(&mut tx).await;
    if commit && answer.is_ok() {
        tx.commit().await.unwrap();
    } else {
        tx.rollback().await.unwrap();
    }
    answer.map(|answer| answer.output)
}

/// The admin's root assignment, as a context at `node`.
async fn admin_at(h: &Harness, node: Uuid) -> kn_jobs::NodeContext {
    let (root_assignment, _, _) = h.assignment_at(&h.b, h.b.admin, h.b.uuid()).await.unwrap();
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let context = kn_jobs::NodeContext::narrowed(&mut tx, node, Some(root_assignment), jiff::Timestamp::now())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    context
}

/// A manual run of `b`'s admin parked on a long wait: its id, a run tree's root.
async fn parked_run(h: &Harness) -> Uuid {
    let parked = flow(
        h,
        "parked",
        json!({"startAt": "Wait", "states": {"Wait": {"type": "wait", "seconds": 300, "next": "Done"},
            "Done": {"type": "succeed"}}}),
    )
    .await;
    crate::testing::parse_any(&start(h, &parked, json!({})).await).unwrap()
}

/// R20, R21: `org-node.provision` makes the node with the step (its output R14's counts, the node
/// readable, `org-node.provisioned` audited once); the status tools suspend and resume it within
/// the run's reach; a node of another tenant is `OrgNode.NotFound`.
#[sqlx::test(migrations = false)]
async fn provision_commits_with_the_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.region_node(&h.b, "North").await;
    let template = json!({"name": "region-kit", "displayName": "Region kit", "nodeType": "region",
        "adminProfile": "System Administrator", "settings": {"ui.brand.name": "Kit"}});
    let (status, body) = h.post(&h.b, h.b.admin, "org-node-templates", template).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let definition = json!({"startAt": "Provision", "states": {
        "Provision": {"type": "task", "tool": "org-node.provision", "retry": [], "resultPath": "$.made",
            "parameters": {"template": "region-kit", "parent.$": "$.input.parent", "name": "East"},
            "next": "Suspend"},
        "Suspend": {"type": "task", "tool": "org-node.suspend", "retry": [], "resultPath": "$.suspended",
            "parameters": {"node.$": "$.made.orgNode"}, "next": "Resume"},
        "Resume": {"type": "task", "tool": "org-node.resume", "retry": [], "resultPath": "$.resumed",
            "parameters": {"node.$": "$.made.orgNode"}, "end": true}}});
    let id = flow(&h, "provisioner", definition).await;
    let ended = run(&h, &id, json!({"parent": org_node_id(h.b.uuid())})).await;
    assert_eq!(ended["status"], json!("SUCCEEDED"), "{ended}");
    let made = &ended["output"]["made"];
    assert_eq!(made["seedCount"], json!(0), "{ended}");
    assert_eq!(made["settingCount"], json!(1), "{ended}");
    assert_eq!(made["invitation"], Value::Null, "{ended}");
    let node = crate::testing::parse_any(made["orgNode"].as_str().unwrap()).unwrap();
    assert_eq!(ended["output"]["suspended"]["status"], json!("SUSPENDED"), "{ended}");
    assert_eq!(ended["output"]["resumed"]["status"], json!("ACTIVE"), "{ended}");
    assert_eq!(node_status(&h, node).await, json!("ACTIVE"));
    let provisioned = h.events("org-node.provisioned").await;
    assert_eq!(provisioned.len(), 1, "one node, one audit");

    // A node the run cannot reach: tenant `a`'s root.
    let other = flow(
        &h,
        "elsewhere",
        json!({"startAt": "Suspend", "states": {"Suspend": task("org-node.suspend",
            json!({"node.$": "$.input.node"}), "$.suspended")}}),
    )
    .await;
    let ended = run(&h, &other, json!({"node": org_node_id(h.a.uuid())})).await;
    assert_eq!(ended["status"], json!("FAILED"), "{ended}");
    assert_eq!(ended["error"]["name"], json!(NOT_FOUND), "{ended}");

    // `admin` needs a signed-in caller, which a run never is (R12, R20).
    let invite = flow(
        &h,
        "inviter",
        json!({"startAt": "Provision", "states": {"Provision": {"type": "task", "tool": "org-node.provision",
            "retry": [], "parameters": {"template": "region-kit", "parent.$": "$.input.parent", "name": "West",
            "admin": {"email": "west@tenant-b.example.com"}}, "end": true}}}),
    )
    .await;
    let ended = run(&h, &invite, json!({"parent": org_node_id(h.b.uuid())})).await;
    assert_eq!(ended["error"]["name"], json!(FORBIDDEN), "{ended}");
    let (status, body) = h
        .get(&api_path(&h.b, "org-nodes?filter[name]=West"), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"].as_array().map(Vec::len),
        Some(0),
        "nothing of the step is kept: {body}"
    );
}

/// R20, R22: `org-node.offboard` in a run bound below the root is `OrgNode.Forbidden` and starts
/// nothing, while the same identity at the root starts the offboarding.
#[sqlx::test(migrations = false)]
async fn offboard_below_the_root_is_forbidden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.b, "North").await;
    let (status, body) = h.offboarded_status(north, "SUSPENDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let root_run = parked_run(&h).await;
    let (tool, scope) = tool_of(&h, tools::OFFBOARD).await;

    let below = admin_at(&h, north).await;
    let refused = call(&h, &tool, &scope, below, root_run, json!({"node": north}), true)
        .await
        .err()
        .unwrap();
    assert_eq!(refused.name, FORBIDDEN, "{refused:?}");
    let mut admin = h.tdb.admin().await;
    let started: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node_offboarding WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(started, 0);
    drop(admin);

    let at_root = admin_at(&h, h.b.uuid()).await;
    let output = call(&h, &tool, &scope, at_root, root_run, json!({"node": north}), true)
        .await
        .unwrap();
    let id = output["offboarding"].as_str().unwrap();
    let (status, body) = h
        .get(&api_path(&h.b, &format!("org-node-offboardings/{id}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], json!("EXPORTING"), "{body}");
    assert_eq!(h.events("org-node.offboarding-started").await.len(), 1);

    // A node of another tenant reads as no node.
    let refused = call(
        &h,
        &tool,
        &scope,
        at_root,
        root_run,
        json!({"node": org_node_id(h.a.uuid())}),
        false,
    )
    .await
    .err()
    .unwrap();
    assert!(
        [NOT_FOUND, tools::CONFLICT].contains(&refused.name.as_str()),
        "{refused:?}"
    );
    assert_ne!(refused.name, "States.TaskFailed");
}

/// R20: a run tree acting as its flow's `runAs` never starts an offboarding (`OrgNode.Forbidden`),
/// though the same call in a run a person started does.
#[sqlx::test(migrations = false)]
async fn offboard_under_run_as_is_forbidden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.b, "North").await;
    let (status, body) = h.offboarded_status(north, "SUSPENDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let root_run = parked_run(&h).await;
    let (tool, scope) = tool_of(&h, tools::OFFBOARD).await;
    let at_root = admin_at(&h, h.b.uuid()).await;

    // A person's run: the start passes (rolled back).
    call(&h, &tool, &scope, at_root, root_run, json!({"node": north}), false)
        .await
        .unwrap();

    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE flow_run SET actor_source = 'RUN_AS' WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(root_run)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let refused = call(&h, &tool, &scope, at_root, root_run, json!({"node": north}), true)
        .await
        .err()
        .unwrap();
    assert_eq!(refused.name, FORBIDDEN, "{refused:?}");
    // A run with no stored root is no person's run either.
    let refused = call(&h, &tool, &scope, at_root, Uuid::now_v7(), json!({"node": north}), true)
        .await
        .err()
        .unwrap();
    assert_eq!(refused.name, FORBIDDEN, "{refused:?}");
    assert!(h.events("org-node.offboarding-started").await.is_empty());
}

/// R21: a status write that waits past `org-tree.lock-timeout-ms` for the tree lock is
/// `OrgNode.Busy` (the row's default `retry` catches it) and writes nothing; once the lock is free
/// the same call passes.
#[sqlx::test(migrations = false)]
async fn busy_is_retryable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("org-tree.lock-timeout-ms", "300")]).await;
    let north = h.region_node(&h.b, "North").await;
    let root_run = parked_run(&h).await;
    let (tool, scope) = tool_of(&h, tools::SUSPEND).await;
    let at_root = admin_at(&h, h.b.uuid()).await;

    let mut holder =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    holder.lock_org_tree(Duration::from_secs(5)).await.unwrap();
    let busy = call(&h, &tool, &scope, at_root, root_run, json!({"node": north}), true)
        .await
        .err()
        .unwrap();
    holder.rollback().await.unwrap();
    assert_eq!(busy.name, BUSY, "{busy:?}");
    assert_eq!(node_status(&h, north).await, json!("ACTIVE"));

    let output = call(&h, &tool, &scope, at_root, root_run, json!({"node": north}), true)
        .await
        .unwrap();
    assert_eq!(output["status"], json!("SUSPENDED"), "{output}");
    assert_eq!(node_status(&h, north).await, json!("SUSPENDED"));

    // Through the engine: a step that meets a held tree lock is tried again once it is free.
    let resume = flow(
        &h,
        "resumer",
        json!({"startAt": "Resume", "states": {"Resume": task("org-node.resume",
            json!({"node.$": "$.input.node"}), "$.resumed")}}),
    )
    .await;
    let mut holder =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    holder.lock_org_tree(Duration::from_secs(5)).await.unwrap();
    let run_id = start(&h, &resume, json!({"node": north})).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    holder.rollback().await.unwrap();
    let path = api_path(&h.b, &format!("flow-runs/{run_id}"));
    let mut ended = Value::Null;
    for _ in 0..600 {
        let (status, body) = h.get(&path, &h.b, h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if ["SUCCEEDED", "FAILED"].contains(&body["data"]["attributes"]["status"].as_str().unwrap_or_default()) {
            ended = body["data"]["attributes"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(ended["status"], json!("SUCCEEDED"), "{ended}");
    assert_eq!(node_status(&h, north).await, json!("ACTIVE"));
}

/// R20, D18: a run bound below the root suspends and resumes a node below its own as its HTTP
/// request would (the tree gate's `subtree-admin` admission of the run's binding), and a node
/// outside its subtree reads as no node.
#[sqlx::test(migrations = false)]
async fn a_run_below_the_root_acts_within_its_subtree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.b, "North").await;
    let south = h.region_node(&h.b, "South").await;
    let kind = json!({"name": "branch", "displayName": "Branch", "allowedParents": ["region"]});
    let (status, body) = h.post(&h.b, h.b.admin, "org-node-types", kind).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let node = json!({"data": {"type": "org-nodes", "attributes": {"name": "North 1", "nodeType": "branch"},
        "relationships": {"parent": {"data": {"type": "org-nodes", "id": north}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "org-nodes"),
            &h.b,
            Some(h.b.admin),
            Some(node),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let root_run = parked_run(&h).await;
    // The admin's own assignment at North, with its root profile: a node admin there (07).
    let (_, profile, _) = h.assignment_at(&h.b, h.b.admin, h.b.uuid()).await.unwrap();
    let assignment = json!({"data": {"type": "org-assignments", "relationships": {
        "user": {"data": {"type": "users", "id": h.b.admin}},
        "orgNode": {"data": {"type": "org-nodes", "id": north}},
        "profile": {"data": {"type": "profiles", "id": profile}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "org-assignments"),
            &h.b,
            Some(h.b.admin),
            Some(assignment),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_north = {
        let (assignment, _, _) = h.assignment_at(&h.b, h.b.admin, north).await.unwrap();
        let mut tx =
            h.db.begin_tenant(&h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let context = kn_jobs::NodeContext::narrowed(&mut tx, north, Some(assignment), jiff::Timestamp::now())
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        context
    };

    let (suspend, scope) = tool_of(&h, tools::SUSPEND).await;
    let output = call(&h, &suspend, &scope, at_north, root_run, json!({"node": below}), true)
        .await
        .unwrap();
    assert_eq!(output["status"], json!("SUSPENDED"), "{output}");
    assert_eq!(node_status(&h, below).await, json!("SUSPENDED"));
    let (resume, _) = tool_of(&h, tools::RESUME).await;
    call(&h, &resume, &scope, at_north, root_run, json!({"node": below}), true)
        .await
        .unwrap();
    assert_eq!(node_status(&h, below).await, json!("ACTIVE"));

    let refused = call(&h, &suspend, &scope, at_north, root_run, json!({"node": south}), true)
        .await
        .err()
        .unwrap();
    assert_eq!(refused.name, NOT_FOUND, "{refused:?}");
    assert_eq!(node_status(&h, south).await, json!("ACTIVE"));
}
