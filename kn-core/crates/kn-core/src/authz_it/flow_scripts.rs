//! The scripts of a flow through the running core (kn-dev spec p8/42 R20, R33, R34): every writer
//! checks them, a config plan does before anyone approves it, and one runs at a node.

use kn_service::assertion::Binding;

use super::*;

const GOOD: &str = "export default ({ input }) => input.n * 2";
const BAD: &str = "export default ({ input }) => input.n *";

fn definition(source: &str) -> Value {
    json!({"startAt": "Compute", "states": {"Compute": {"type": "task", "tool": "script.run", "end": true,
        "parameters": {"source": source, "input.$": "$"}}}})
}

fn flow(source: &str) -> Value {
    json!({"name": "doubles", "displayName": "Doubles", "trigger": {"type": "manual", "config": {}},
        "definition": definition(source), "active": true})
}

/// The one problem of a refused write: a script's, at `pointer`, with its place in the text.
fn refused(status: StatusCode, body: &Value, pointer: &str) {
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{body}");
    assert_eq!(errors[0]["code"], "FLOW_PARAMETERS_INVALID", "{body}");
    assert_eq!(errors[0]["source"]["pointer"], pointer, "{body}");
    assert_eq!(errors[0]["meta"]["constraint"], "scriptSyntax", "{body}");
    assert_eq!(errors[0]["meta"]["line"], 1, "{body}");
}

const AT: &str = "/data/attributes/definition/states/Compute/parameters/source";

/// R20: a create, an update, an atomic request and a revert each refuse a script that does not
/// compile.
#[sqlx::test(migrations = false)]
async fn every_writer_checks_scripts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, admin) = (&h.a, h.a.admin);
    let (status, body) = h.post(t, admin, "flows", flow(BAD)).await;
    refused(status, &body, AT);
    let (status, body) = h.post(t, admin, "flows", flow(GOOD)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let (status, body) = h
        .patch(t, admin, "flows", &id, json!({"definition": definition(BAD)}))
        .await;
    refused(status, &body, AT);
    let (status, body) = h
        .patch(
            t,
            admin,
            "flows",
            &id,
            json!({"definition": definition("export default () => 2")}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // A version whose script no longer compiles, as after an engine upgrade: a revert checks it.
    let mut sql = h.tdb.admin().await;
    // History is append-only for everyone but this session.
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut sql)
        .await
        .unwrap();
    let changed = sqlx::query(
        "UPDATE record_version SET snapshot = jsonb_set(snapshot, \
         '{definition,states,Compute,parameters,source}', to_jsonb($2::text)) \
         WHERE record_id = $1 AND version_number = 1",
    )
    .bind(crate::testing::parse_any(&id).unwrap())
    .bind(BAD)
    .execute(&mut sql)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    let revert = json!({"data": {"type": "metadata-reverts", "attributes": {"version": 1}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(t, &format!("flows/{id}/_revert")),
            t,
            Some(admin),
            Some(revert),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["meta"]["constraint"], "scriptSyntax", "{body}");

    // A flow whose stored script does not compile can still be switched off.
    sqlx::query("UPDATE flow SET definition = jsonb_set(definition, '{states,Compute,parameters,source}', to_jsonb($2::text)) WHERE id = $1")
        .bind(crate::testing::parse_any(&id).unwrap())
        .bind(BAD)
        .execute(&mut sql)
        .await
        .unwrap();
    let (status, body) = h.patch(t, admin, "flows", &id, json!({"active": false})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R33: a plan compiles a flow's scripts, so a person is never asked to approve one that the apply
/// refuses.
#[sqlx::test(migrations = false)]
async fn a_bad_script_blocks_the_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let plan = |source: &str| {
        let body = json!({"data": {"type": "config-plans",
            "attributes": {"items": [{"configType": "flows", "content": flow(source)}]}}});
        let path = format!("/{}/api/admin/config/plans", h.a.slug);
        let h = &h;
        async move { h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await }
    };
    let (status, body) = plan(GOOD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = plan(BAD).await;
    refused(
        status,
        &body,
        "/data/attributes/items/0/content/definition/states/Compute/parameters/source",
    );
    assert_eq!(body["errors"][0]["meta"]["item"]["type"], "flows", "{body}");
}

/// R34: a script runs for someone at a node below the root as it does at the root.
#[sqlx::test(migrations = false)]
async fn a_script_runs_at_a_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let (status, body) = h.post(t, t.admin, "flows", flow(GOOD)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = resource_id(&body);
    let node = h.region_node(t, "North").await;
    let actor = h.user(t, "node-script@example.com", "Standard User").await;
    let profile = h.profile(t, "System Administrator").await;
    let (status, row) = h.assign(t, t.admin, actor, node, profile).await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let binding = Binding {
        node,
        assignment: crate::testing::parse_any(&resource_id(&row)).unwrap(),
    };
    let launch = json!({"data": {"type": "flow-runs", "attributes": {"input": {"n": 4}},
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
    let (status, body) = h
        .call_bound(binding, Method::POST, &api_path(t, "flow-runs"), t, actor, Some(launch))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = api_path(t, &format!("flow-runs/{}", resource_id(&body)));
    for _ in 0..300 {
        let (status, body) = h.call_bound(binding, Method::GET, &path, t, actor, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let run = &body["data"]["attributes"];
        if run["status"] == "SUCCEEDED" {
            assert_eq!(run["output"], 8, "{run}");
            return;
        }
        assert_ne!(run["status"], "FAILED", "{run}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run did not end");
}
