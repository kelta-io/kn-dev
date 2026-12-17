//! Kn-dev spec p3/06 on the core process: flows whose tasks call the record tools, run by the
//! process's own job workers as the run's actor, and the tools called beside the record routes.

use std::collections::BTreeSet;

use core_flow_runs::ToolCall;

use super::run_identity::state;
use super::*;
use crate::record_tools;

const AUTHOR: &str = "Widget Author";
const AUTHOR_EMAIL: &str = "author@tenant-b.example.com";

/// `widgets` of `b`: `title`, `amount`, `code` and the encrypted `note`.
async fn widgets(h: &Harness) {
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "amount", "type": "INTEGER"},
        {"name": "code", "type": "STRING"},
        {"name": "note", "type": "STRING", "encrypted": true},
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A profile of `b` that may launch flows (`API_ACCESS`, `MANAGE_WORKFLOWS`) with `crud` on
/// `widgets`, and its user: `(profile, its API_ACCESS row, its widgets row, user)`.
async fn author(h: &Harness, crud: Value) -> (String, String, String, Uuid) {
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": AUTHOR})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let mut rows = Vec::new();
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        rows.push(resource_id(&body));
    }
    let creates = crud["canCreate"] == true;
    let mut object = crud;
    object["profileId"] = json!(profile);
    object["collectionId"] = json!(h.collection_id(&h.b, "widgets").await);
    let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let widgets = resource_id(&body);
    // A launch names the actor, a `users` reference (as `flow_runs::runner_profile`).
    let users = json!({"profileId": profile, "collectionId": h.collection_id(&h.b, "users").await, "canRead": true});
    let (status, body) = h.post(&h.b, admin, "profile-object-permissions", users).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = h.user(&h.b, AUTHOR_EMAIL, AUTHOR).await;
    converged(h, user, |access| {
        access["systemPermissions"]["MANAGE_WORKFLOWS"] == true
            && (access["objectPermissions"]["widgets"]["canCreate"] == true) == creates
    })
    .await;
    (profile, rows.swap_remove(0), widgets, user)
}

/// Waits until `user`'s `/me/permissions` attributes pass `check`: the profile's bundle reached
/// the process.
pub(super) async fn converged(h: &Harness, user: Uuid, check: impl Fn(&Value) -> bool) {
    let path = format!("/{}/api/me/permissions", h.b.slug);
    for _ in 0..200 {
        let (status, body) = h.get(&path, &h.b, user).await;
        if status == StatusCode::OK && check(&body["data"]["attributes"]) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the permissions of {user} never converged");
}

fn crud() -> Value {
    json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true})
}

/// An active manual flow `name` of `b`: its id.
async fn flow(h: &Harness, name: &str, definition: Value) -> String {
    let body = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
        "definition": definition, "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// One task state `tool` with `parameters` that ends the flow, its result at `$.result`.
fn task(tool: &str, parameters: Value) -> Value {
    json!({"startAt": "Task", "states": {"Task": {"type": "task", "tool": tool, "parameters": parameters,
        "resultPath": "$.result", "end": true}}})
}

/// Launches `flow` as `user` with `input`: the run's id.
async fn launch(h: &Harness, flow: &str, user: Uuid, input: Value) -> String {
    let body = json!({"data": {"type": "flow-runs", "attributes": {"input": input},
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
    let (status, body) = h
        .call(Method::POST, &api_path(&h.b, "flow-runs"), &h.b, Some(user), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// A retry of `run` from its start as the tenant's admin: the new run's id.
async fn retry(h: &Harness, run: &str) -> String {
    let body = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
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
    resource_id(&body)
}

/// Run `id`'s attributes once it ended.
async fn ended(h: &Harness, id: &str) -> Value {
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

fn error_name(run: &Value) -> &str {
    run["error"]["name"].as_str().unwrap_or_default()
}

async fn widget_count(h: &Harness) -> i64 {
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    let mut admin = h.tdb.admin().await;
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT count(*) FROM \"{schema}\".widgets"))
        .build_query_scalar()
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C1, C2, C9, C10: a flow writes, reads, counts and deletes as its actor; each output is the
/// API's resource without links, and a query reads one row past its page instead of a count.
#[sqlx::test(migrations = false)]
async fn a_flow_writes_and_reads_as_its_actor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let (_, _, _, user) = author(&h, crud()).await;
    let (status, body) = h
        .post(&h.b, h.b.admin, "widgets", json!({"title": "other", "amount": 3}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let definition = json!({"startAt": "Create", "states": {
        "Create": {"type": "task", "tool": "record.create", "parameters": {"collection": "widgets",
            "attributes": {"title.$": "$.input.title", "amount": 5}}, "resultPath": "$.created", "next": "Update"},
        "Update": {"type": "task", "tool": "record.update", "parameters": {"collection": "widgets",
            "id.$": "$.created.id", "attributes": {"amount": 7}}, "resultPath": "$.updated", "next": "Query"},
        "Query": {"type": "task", "tool": "record.query", "parameters": {"collection": "widgets",
            "filter": {"amount": {"gte": 1}}, "sort": ["-amount"], "fields": ["title", "amount"], "pageSize": 1},
            "resultPath": "$.found", "next": "Count"},
        "Count": {"type": "task", "tool": "record.aggregate", "parameters": {"collection": "widgets",
            "sumOf": ["amount"]}, "resultPath": "$.counted", "next": "Delete"},
        "Delete": {"type": "task", "tool": "record.delete", "parameters": {"collection": "widgets",
            "id.$": "$.created.id"}, "resultPath": "$.deleted", "end": true}}});
    let flow = flow(&h, "widget-round-trip", definition).await;
    let run = launch(&h, &flow, user, json!({"title": "made by a flow"})).await;
    let run = ended(&h, &run).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let output = &run["output"];
    let created = &output["created"];
    assert_eq!(created["type"], "widgets", "{output}");
    assert_eq!(created["attributes"]["title"], "made by a flow", "{output}");
    assert_eq!(created["attributes"]["amount"], 5, "{output}");
    assert!(created.get("links").is_none(), "no links: {output}");
    assert_eq!(output["updated"]["attributes"]["amount"], 7, "{output}");
    let found = &output["found"];
    assert_eq!(found["records"].as_array().unwrap().len(), 1, "{output}");
    assert_eq!(found["records"][0]["id"], created["id"], "{output}");
    assert_eq!(found["page"], json!({"number": 1, "size": 1}), "{output}");
    assert_eq!(found["hasMore"], true, "{output}");
    assert!(found.get("total").is_none(), "no count: {output}");
    assert_eq!(output["counted"]["total"], 2, "{output}");
    assert!(output["counted"]["groups"].to_string().contains("10"), "{output}");
    assert_eq!(
        output["deleted"],
        json!({"type": "widgets", "id": created["id"], "deleted": true}),
        "{output}"
    );
    assert_eq!(widget_count(&h).await, 1);
}

/// C2: before each call the actor must be an `ACTIVE` user whose profile holds `API_ACCESS`, and
/// a grant change applies from the next call: a retry of the same run acts as the same actor.
#[sqlx::test(migrations = false)]
async fn actor_must_be_active_with_api_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let (profile, api_access, object, user) = author(&h, crud()).await;
    let definition = json!({"startAt": "Create", "states": {
        "Create": {"type": "task", "tool": "record.create", "parameters": {"collection": "widgets",
            "attributes": {"title": "w"}}, "resultPath": "$.created", "next": "Stop"},
        "Stop": {"type": "fail", "error": "Test.Stop"}}});
    let flow = flow(&h, "create-then-stop", definition).await;
    let first = launch(&h, &flow, user, json!({})).await;
    assert_eq!(error_name(&ended(&h, &first).await), "Test.Stop");
    assert_eq!(widget_count(&h).await, 1);

    // No API_ACCESS: the actor is unavailable.
    let (status, body) = h
        .delete(&h.b, h.b.admin, "profile-system-permissions", &api_access)
        .await;
    assert!(status.is_success(), "{body}");
    converged(&h, user, |access| access["systemPermissions"]["API_ACCESS"] != true).await;
    let run = ended(&h, &retry(&h, &first).await).await;
    assert_eq!(error_name(&run), record_tools::ACTOR_UNAVAILABLE, "{run}");
    assert_eq!(widget_count(&h).await, 1);

    // Back with API_ACCESS, but without create on `widgets`: forbidden from the next call.
    let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "profile-object-permissions",
            &object,
            json!({"canCreate": false}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    converged(&h, user, |access| {
        access["systemPermissions"]["API_ACCESS"] == true
            && access["objectPermissions"]["widgets"]["canCreate"] == false
    })
    .await;
    let run = ended(&h, &retry(&h, &first).await).await;
    assert_eq!(error_name(&run), record_tools::FORBIDDEN, "{run}");

    // An inactive actor's assignment has ended: the retry ends before its first step (kn-dev
    // spec p9/06 R4, Q1).
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "profile-object-permissions",
            &object,
            json!({"canCreate": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    converged(&h, user, |access| {
        access["objectPermissions"]["widgets"]["canCreate"] == true
    })
    .await;
    h.write_user(&h.b, &PLATFORM, Some(user), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    let run = ended(&h, &retry(&h, &first).await).await;
    assert_eq!(error_name(&run), core_flows::errors::ORG_CONTEXT_ENDED, "{run}");
    assert_eq!(run["error"]["details"]["reason"], "assignment-ended", "{run}");
    assert_eq!(widget_count(&h).await, 1);
}

/// C7: a step whose result fails its checks rolls its write back: the record was written, then
/// the run state's size limit refused the output.
#[sqlx::test(migrations = false)]
async fn a_failed_step_rolls_back_its_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("flows.run.max-state-bytes", "1024")]).await;
    widgets(&h).await;
    let (_, _, _, user) = author(&h, crud()).await;
    let long = "x".repeat(2000);
    let flow = flow(
        &h,
        "too-large",
        task(
            "record.create",
            json!({"collection": "widgets", "attributes": {"title": long}}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &flow, user, json!({})).await).await;
    assert_eq!(error_name(&run), core_flow_runs::errors::RESULT_TOO_LARGE, "{run}");
    assert_eq!(widget_count(&h).await, 0, "the write rolled back with its step");
}

/// C13: a statement waits at most the task's remaining budget, and at most
/// `db.tenant-tx.statement-timeout-ms`: both end the step `States.Timeout`, its write undone.
#[sqlx::test(migrations = false)]
async fn statements_wait_at_most_the_smaller_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("db.tenant-tx.statement-timeout-ms", "3000")]).await;
    widgets(&h).await;
    let (_, _, _, user) = author(&h, crud()).await;
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    let mut lock = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut lock).await.unwrap();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("LOCK TABLE \"{schema}\".widgets IN ACCESS EXCLUSIVE MODE"))
        .build()
        .execute(&mut lock)
        .await
        .unwrap();

    // The task's budget, 1 s, is the smaller.
    let mut short = task(
        "record.create",
        json!({"collection": "widgets", "attributes": {"title": "w"}}),
    );
    short["states"]["Task"]["timeoutSeconds"] = json!(1);
    let short = flow(&h, "short-budget", short).await;
    let started = std::time::Instant::now();
    let run = ended(&h, &launch(&h, &short, user, json!({})).await).await;
    assert_eq!(error_name(&run), core_flow_runs::errors::TIMEOUT, "{run}");
    let short_took = started.elapsed();

    // The setting, 3 s, is smaller than the default budget of 30 s.
    let long = task(
        "record.create",
        json!({"collection": "widgets", "attributes": {"title": "w"}}),
    );
    let long = flow(&h, "default-budget", long).await;
    let started = std::time::Instant::now();
    let run = ended(&h, &launch(&h, &long, user, json!({})).await).await;
    assert_eq!(error_name(&run), core_flow_runs::errors::TIMEOUT, "{run}");
    let long_took = started.elapsed();
    sqlx::query("ROLLBACK").execute(&mut lock).await.unwrap();
    assert!(short_took < Duration::from_secs(15), "{short_took:?}");
    assert!(long_took < Duration::from_secs(20), "{long_took:?}");
    assert_eq!(widget_count(&h).await, 0);
}

/// C9: `pageSize` defaults to `flows.record-query.page-size` and is at most
/// `query.page-size.max-internal` (a larger one is served at it); `hasMore` comes from one row
/// past the page.
#[sqlx::test(migrations = false)]
async fn page_size_default_and_max_are_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("flows.record-query.page-size", "2"),
            ("query.page-size.max-internal", "3"),
        ],
    )
    .await;
    widgets(&h).await;
    let (_, _, _, user) = author(&h, crud()).await;
    for n in 0..3 {
        let (status, body) = h
            .post(
                &h.b,
                h.b.admin,
                "widgets",
                json!({"title": format!("w{n}"), "amount": n}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let definition = json!({"startAt": "First", "states": {
        "First": {"type": "task", "tool": "record.query", "parameters": {"collection": "widgets", "sort": ["amount"]},
            "resultPath": "$.first", "next": "Second"},
        "Second": {"type": "task", "tool": "record.query", "parameters": {"collection": "widgets", "sort": ["amount"],
            "page": 2}, "resultPath": "$.second", "end": true}}});
    let pages = flow(&h, "pages", definition).await;
    let run = ended(&h, &launch(&h, &pages, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let output = &run["output"];
    assert_eq!(output["first"]["records"].as_array().unwrap().len(), 2, "{output}");
    assert_eq!(output["first"]["page"], json!({"number": 1, "size": 2}), "{output}");
    assert_eq!(output["first"]["hasMore"], true, "{output}");
    assert_eq!(output["second"]["records"].as_array().unwrap().len(), 1, "{output}");
    assert_eq!(output["second"]["hasMore"], false, "{output}");

    let over = flow(
        &h,
        "over-max",
        task("record.query", json!({"collection": "widgets", "pageSize": 4})),
    )
    .await;
    // As on the API (spec p1/08 R10): a larger page is served at the maximum, which `page` names.
    let run = ended(&h, &launch(&h, &over, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(
        run["output"]["result"]["page"],
        json!({"number": 1, "size": 3}),
        "{run}"
    );
    assert_eq!(run["output"]["result"]["records"].as_array().unwrap().len(), 3, "{run}");
}

/// C8: a tool reads as its actor: a hidden field is absent and naming it is `Record.Forbidden`;
/// an encrypted value never reaches the run state, and `meta.protectedFields` names it.
#[sqlx::test(migrations = false)]
async fn the_run_state_holds_only_what_the_actor_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let (profile, _, _, user) = author(&h, crud()).await;
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "widgets",
            json!({"title": "seed", "code": "private-code", "note": "private-note"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut sql = h.tdb.admin().await;
    let code: Uuid = sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = 'widgets' AND f.name = 'code'",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut sql)
    .await
    .unwrap();
    let grant = json!({"profileId": profile, "fieldId": code, "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = format!("/{}/api/me/permissions", h.b.slug);
    for _ in 0..100 {
        let (_, body) = h.get(&path, &h.b, user).await;
        if body["data"]["attributes"]["fieldPermissions"]["widgets"]["code"] == "HIDDEN" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let read = flow(
        &h,
        "read-widgets",
        task("record.query", json!({"collection": "widgets"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &read, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let records = &run["output"]["result"]["records"];
    assert_eq!(records[0]["attributes"]["title"], "seed", "{run}");
    assert!(records[0]["attributes"].get("code").is_none(), "{run}");
    assert!(records[0]["attributes"].get("note").is_none(), "{run}");
    assert!(!run.to_string().contains("private-"), "{run}");
    assert_eq!(records[0]["meta"]["protectedFields"], json!(["note"]), "{run}");

    let probe = flow(
        &h,
        "probe-hidden",
        task(
            "record.query",
            json!({"collection": "widgets", "filter": {"code": {"eq": "private-code"}}}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &probe, user, json!({})).await).await;
    assert_eq!(error_name(&run), record_tools::FORBIDDEN, "{run}");
    assert!(!run.to_string().contains("private-"), "{run}");

    // A tool may write an encrypted field; its value reaches neither the output nor a step log,
    // which keeps the state's input and the step's output, never the resolved parameters.
    let write = flow(
        &h,
        "write-note",
        task(
            "record.create",
            json!({"collection": "widgets", "attributes": {"title": "noted", "note.$": "$.input.note"}}),
        ),
    )
    .await;
    let id = launch(&h, &write, user, json!({"note": "private-written"})).await;
    let run = ended(&h, &id).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert!(
        !run["output"]["result"].to_string().contains("private-written"),
        "{run}"
    );
    // A step log holds the state after the step: the launch put the value at `$.input`, and the
    // tool's result beside it holds none.
    let logged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM flow_run_step WHERE run_id = $1 AND (output -> 'result')::text LIKE '%private-written%'",
    )
    .bind(crate::testing::parse_any(&id).unwrap())
    .fetch_one(&mut sql)
    .await
    .unwrap();
    assert_eq!(logged, 0, "no step's result holds the value");
}

/// C3, C6: a tool and its record route answer alike: for each refusal the route's status and code
/// name the tool's error.
#[sqlx::test(migrations = false)]
async fn route_and_tool_answer_alike(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let (_, _, _, user) = author(&h, json!({"canRead": true, "canEdit": true})).await;
    let (status, body) = h
        .post(&h.b, h.b.admin, "widgets", json!({"title": "taken", "code": "taken"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let taken = resource_id(&body);
    let (records, _) = state(&h).await;
    let tools = record_tools::tools(records);
    let scope = h.scope(&h.b).await;
    let missing = Uuid::now_v7().to_string();
    let cases: Vec<(&str, Value, Method, String, Option<Value>)> = vec![
        (
            record_tools::CREATE,
            json!({"collection": "nothing", "attributes": {"title": "w"}}),
            Method::POST,
            "nothing".into(),
            Some(create_body("nothing", json!({"title": "w"}))),
        ),
        (
            record_tools::CREATE,
            json!({"collection": "widgets", "attributes": {"title": "w"}}),
            Method::POST,
            "widgets".into(),
            Some(create_body("widgets", json!({"title": "w"}))),
        ),
        (
            record_tools::UPDATE,
            json!({"collection": "widgets", "id": missing, "attributes": {"title": "w"}}),
            Method::PATCH,
            format!("widgets/{missing}"),
            Some(json!({"data": {"type": "widgets", "id": missing, "attributes": {"title": "w"}}})),
        ),
        (
            record_tools::UPDATE,
            json!({"collection": "widgets", "id": taken, "attributes": {"bogus": 1}}),
            Method::PATCH,
            format!("widgets/{taken}"),
            Some(json!({"data": {"type": "widgets", "id": taken, "attributes": {"bogus": 1}}})),
        ),
        (
            record_tools::QUERY,
            json!({"collection": "widgets", "filter": {"title": {"nope": "w"}}}),
            Method::GET,
            "widgets?filter[title][nope]=w".into(),
            None,
        ),
        (
            record_tools::DELETE,
            json!({"collection": "widgets", "id": taken}),
            Method::DELETE,
            format!("widgets/{taken}"),
            None,
        ),
    ];
    let mut attempts = 0;
    let mut cases = cases.into_iter().peekable();
    while let Some((key, mut parameters, method, rest, body)) = cases.peek().cloned() {
        if let Some(id) = parameters.get("id").and_then(Value::as_str) {
            let prefix = crate::testing::test_prefix("widgets");
            let prefixes = core_model::Prefixes::of([("widgets", prefix.as_str())]);
            parameters["id"] = json!(prefixes.wire("widgets", id));
        }
        let (status, answer) = h.call(method, &api_path(&h.b, &rest), &h.b, Some(user), body).await;
        assert!(!status.is_success(), "{key} {parameters}: {answer}");
        let expected = record_tools::name_of(status.as_u16(), code(&answer));
        let tool = tools.get_step(key).unwrap();
        let call = ToolCall {
            tenant: &scope,
            run_id: Uuid::now_v7(),
            step_id: Uuid::now_v7(),
            call_id: Uuid::now_v7(),
            flow_id: None,
            record: None,
            deadline: tokio::time::Instant::now() + Duration::from_secs(30),
            root_run_id: Uuid::now_v7(),
            actor: Some(user),
            parameters: &parameters,
            written: Some(&parameters),
            context: None,
            actor_via: None,
        };
        let error = match tool.prepare(call).await {
            Err(error) => error,
            Ok(prepared) => {
                let mut tx =
                    h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                        .await
                        .unwrap();
                let answer = prepared.call(&mut tx).await;
                tx.rollback().await.unwrap();
                answer.err().unwrap()
            }
        };
        // The route waited for the profile's bundle; a tool never waits (C3).
        if error.name == record_tools::BUSY && attempts < 50 {
            attempts += 1;
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        assert_eq!(
            error.name, expected,
            "{key} {parameters}: the route said {status} {answer}"
        );
        cases.next();
    }
}

/// C3: a step holds one connection: a flow's record tools run on a pool of one.
#[sqlx::test(migrations = false)]
async fn a_step_holds_one_connection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_pool_limit(pool, connect, Some(1)).await;
    widgets(&h).await;
    let (_, _, _, user) = author(&h, crud()).await;
    let definition = json!({"startAt": "Create", "states": {
        "Create": {"type": "task", "tool": "record.create", "parameters": {"collection": "widgets",
            "attributes": {"title": "w"}}, "resultPath": "$.created", "next": "Query"},
        "Query": {"type": "task", "tool": "record.query", "parameters": {"collection": "widgets"},
            "resultPath": "$.found", "end": true}}});
    let flow = flow(&h, "one-connection", definition).await;
    let run = ended(&h, &launch(&h, &flow, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(run["output"]["found"]["records"].as_array().unwrap().len(), 1, "{run}");
}

/// C4: `record.delete` deletes through the pipeline as `DELETE` does: a master's details go with
/// it.
#[sqlx::test(migrations = false)]
async fn delete_cascades_like_the_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "widget", "type": "MASTER_DETAIL", "reference": {"collection": "widgets"}},
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("parts", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (profile, _, _, user) = author(&h, crud()).await;
    let mut parts = crud();
    parts["profileId"] = json!(profile);
    parts["collectionId"] = json!(h.collection_id(&h.b, "parts").await);
    let (status, body) = h.post(&h.b, h.b.admin, "profile-object-permissions", parts).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    converged(&h, user, |access| {
        access["objectPermissions"]["parts"]["canDelete"] == true
    })
    .await;
    let (status, body) = h.post(&h.b, h.b.admin, "widgets", json!({"title": "master"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let widget = resource_id(&body);

    // A reference goes in and comes out as the target's identifier under `references`.
    let make = flow(
        &h,
        "make-part",
        task(
            "record.create",
            json!({"collection": "parts", "attributes": {"title": "detail"},
                "references": {"widget": {"type": "widgets", "id.$": "$.input.widget"}}}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &make, user, json!({"widget": widget})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let made = &run["output"]["result"];
    assert_eq!(
        made["references"]["widget"],
        json!({"type": "widgets", "id": widget}),
        "{run}"
    );
    let part = made["id"].as_str().unwrap().to_owned();

    let flow = flow(
        &h,
        "delete-master",
        task("record.delete", json!({"collection": "widgets", "id.$": "$.input.id"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &flow, user, json!({"id": widget})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(
        run["output"]["result"],
        json!({"type": "widgets", "id": widget, "deleted": true}),
        "{run}"
    );
    let (status, _) = h.get(&api_path(&h.b, &format!("parts/{part}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the detail went with its master");
}

/// R3, C6: a tool's write runs the platform's write rules: a missing required field is
/// `Record.Invalid` whose details name the code and the pointer, never a value.
#[sqlx::test(migrations = false)]
async fn write_rules_apply_to_tool_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "must", "type": "STRING", "required": true},
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, _, _, user) = author(&h, crud()).await;
    let given = flow(
        &h,
        "given",
        task(
            "record.create",
            json!({"collection": "widgets", "attributes": {"title": "a", "must": "m"}}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &given, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(run["output"]["result"]["attributes"]["must"], "m", "{run}");

    let missing = flow(
        &h,
        "missing",
        task(
            "record.create",
            json!({"collection": "widgets", "attributes": {"title": "secret-title"}}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &missing, user, json!({})).await).await;
    assert_eq!(error_name(&run), record_tools::INVALID, "{run}");
    // The details are the route's own error objects' codes and pointers.
    let (status, route) = h.post(&h.b, user, "widgets", json!({"title": "secret-title"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{route}");
    let expected: Vec<Value> = route["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| json!({"code": error["code"], "pointer": error["source"]["pointer"]}))
        .collect();
    assert_eq!(run["error"]["details"], json!(expected), "{run}");
    assert_eq!(expected[0]["pointer"], "/data/attributes/must", "{route}");
    assert!(!run["error"].to_string().contains("secret-title"), "{run}");
}

/// D5: with a finite budget each call takes one unit of the tenant's admission as the actor; an
/// exhausted budget is `Record.Busy`, and the next attempt is due at the budget's retry time.
#[sqlx::test(migrations = false)]
async fn finite_admission_budget_is_spent_per_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    // One call a day, one at once; the test clock stands still.
    let h = Harness::with_settings(pool, connect, &[("quota.api-calls-per-day", "1")]).await;
    crate::testing::clock_provider(&h.tdb).await;
    let mut out = Vec::new();
    let installed = crate::admission::operator::install(&h.tdb.db(), &mut out)
        .await
        .unwrap();
    assert_eq!(
        installed,
        crate::admission::operator::Exit::Ok,
        "{}",
        String::from_utf8_lossy(&out)
    );
    widgets(&h).await;
    let (_, _, _, user) = author(&h, crud()).await;
    let create = flow(
        &h,
        "create",
        task(
            "record.create",
            json!({"collection": "widgets", "attributes": {"title": "one"}}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &create, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let mut admin = h.tdb.admin().await;
    let heads: i64 = sqlx::query_scalar("SELECT count(*) FROM rate_tenant_head WHERE tat_ns IS NOT NULL")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(heads, 1, "the call spent the tenant's key");

    let second = launch(&h, &create, user, json!({})).await;
    let mut logged = None;
    for _ in 0..300 {
        logged = sqlx::query_scalar::<_, Value>(
            "SELECT error FROM flow_run_step WHERE run_id = $1::uuid AND retrying ORDER BY sequence LIMIT 1",
        )
        .bind(&second)
        .fetch_optional(&mut admin)
        .await
        .unwrap();
        if logged.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let error = logged.expect("the second call is retried");
    assert_eq!(error["name"], record_tools::BUSY, "{error}");
    let due: Vec<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM run_at - now())::float8 FROM job_queue WHERE kind = $1 AND lease IS NULL \
         AND payload ->> 'runId' = $2",
    )
    .bind(core_flow_runs::STEP_KIND)
    .bind(&second)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(
        due.iter().any(|seconds| (86_000.0..=86_400.0).contains(seconds)),
        "the next attempt waits a day: {due:?}"
    );
    assert_eq!(widget_count(&h).await, 1, "the refused call wrote nothing");
}

/// C12: the flows route refuses a literal collection without the tool's flow access and a
/// literal name the collection lacks, each `422 FLOW_PARAMETERS_INVALID` at its pointer.
#[sqlx::test(migrations = false)]
async fn literals_are_checked_on_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let save = |name: &str, definition: Value| {
        json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
            "definition": definition, "active": true})
    };
    let bad = json!({"startAt": "Write", "states": {
        "Write": {"type": "task", "tool": "record.create",
            "parameters": {"collection": "widgets", "attributes": {"title": "x", "colour": "red"}}, "next": "Read"},
        "Read": {"type": "task", "tool": "record.query",
            "parameters": {"collection": "widgets", "filter": {"amount": {"around": 1}}, "sort": ["-rank"]}, "next": "Users"},
        "Users": {"type": "task", "tool": "record.update",
            "parameters": {"collection": "users", "id.$": "$.input.user", "attributes": {"status": "ACTIVE"}}, "end": true}}});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", save("bad", bad)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let found: BTreeSet<(String, String)> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            (
                error["code"].as_str().unwrap_or_default().to_owned(),
                error["source"]["pointer"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let at = |rest: &str| {
        (
            "FLOW_PARAMETERS_INVALID".to_owned(),
            format!("/data/attributes/definition/states/{rest}"),
        )
    };
    assert_eq!(
        found,
        BTreeSet::from([
            at("Write/parameters/attributes/colour"),
            at("Read/parameters/filter/amount/around"),
            at("Read/parameters/sort/0"),
            at("Users/parameters/collection"),
        ]),
        "{body}"
    );

    let good = json!({"startAt": "Write", "states": {
        "Write": {"type": "task", "tool": "record.create",
            "parameters": {"collection": "widgets", "attributes": {"title": "x", "amount.$": "$.input.n"}}, "next": "Read"},
        "Read": {"type": "task", "tool": "record.query",
            "parameters": {"collection": "users", "filter": {"email": {"ieq": "a@example.com"}}}, "next": "Any"},
        "Any": {"type": "task", "tool": "record.update",
            "parameters": {"collection.$": "$.input.collection", "id.$": "$.input.id", "attributes.$": "$.input.changes"},
            "end": true}}});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", save("good", good)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C12 (p10/03 R27): a `MONEY` field's members `<name>.amount` and `<name>.currency` are names of
/// the collection on save as in the record API: literal in `filter`, `sort` and `fields`; a name
/// the field lacks is refused at its pointer.
#[sqlx::test(migrations = false)]
async fn money_members_are_names_on_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([{"name": "title", "type": "STRING"},{"name": "stage", "type": "STRING"}, {"name": "amount", "type": "MONEY"}]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("deals", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for (stage, amount, code) in [("won", "5.00", "EUR"), ("won", "7.00", "EUR"), ("won", "3.00", "USD")] {
        let deal = json!({"title": stage, "stage": stage, "amount": {"amount": amount, "currency": code}});
        let (status, body) = h.post(&h.b, h.b.admin, "deals", deal).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let definition = json!({"startAt": "List", "states": {
        "List": {"type": "task", "tool": "record.query", "parameters": {"collection": "deals",
            "filter": {"amount.currency": {"eq": "EUR"}, "amount.amount": {"gte": "6.00"}},
            "sort": ["-amount.amount"], "fields": ["stage", "amount"]},
            "resultPath": "$.listed", "end": true}}});
    let flow = flow(&h, "deals-in-euro", definition).await;
    let run = launch(&h, &flow, h.b.admin, json!({})).await;
    let run = ended(&h, &run).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let records = run["output"]["listed"]["records"].as_array().unwrap();
    assert_eq!(records.len(), 1, "{run}");
    assert_eq!(
        records[0]["attributes"]["amount"],
        json!({"amount": "7.00", "currency": "EUR"}),
        "{run}"
    );

    let unknown = json!({"name": "unknown", "displayName": "unknown",
        "trigger": {"type": "manual", "config": {}}, "active": true,
        "definition": task("record.query",
            json!({"collection": "deals", "sort": ["amount.cents"]}))});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", unknown).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], "FLOW_PARAMETERS_INVALID", "{body}");
}

/// C12: a definition with more tasks than `flows.definition.max-states` is left to the
/// definition rules, so a save no other check bounds reads no collection per task; each
/// collection is read once.
#[sqlx::test(migrations = false)]
async fn literals_past_the_state_cap_are_not_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("flows.definition.max-states", "2")]).await;
    widgets(&h).await;
    let bad = |name: &str| {
        json!({"name": name, "displayName": name, "trigger": {"type": "no-such-trigger", "config": {}},
            "active": true, "definition": {"startAt": "A", "states": {
            "A": {"type": "task", "tool": "record.create",
                "parameters": {"collection": "widgets", "attributes": {"colour": "red"}}, "next": "B"},
            "B": {"type": "task", "tool": "record.create",
                "parameters": {"collection": "widgets", "attributes": {"size": 1}}, "next": "C"},
            "C": {"type": "task", "tool": "record.query",
                "parameters": {"collection": "widgets", "sort": ["rank"]}, "end": true}}}})
    };
    // A refused trigger type stops the definition rules before their size check.
    let (status, body) = h.post(&h.b, h.b.admin, "flows", bad("over")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let codes: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|error| error["code"].as_str())
        .collect();
    assert!(!codes.contains(&"FLOW_PARAMETERS_INVALID"), "{body}");
}

/// Kn-dev spec p10/02 R25: `record.transaction` writes a group in the step's transaction, a later
/// operation resolving the lid of an earlier add; one failure fails the task with the first
/// failure's name and every failed operation in `details`, and nothing of the group stays.
#[sqlx::test(migrations = false)]
async fn a_transaction_step_is_all_or_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "must", "type": "STRING", "required": true},
        {"name": "amount", "type": "INTEGER"},
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, _, _, user) = author(&h, crud()).await;
    let good = flow(
        &h,
        "transaction-good",
        task(
            "record.transaction",
            json!({"operations": [
                {"op": "add", "collection": "widgets", "lid": "a", "attributes": {"title": "a", "must": "m"}},
                {"op": "add", "collection": "widgets", "lid": "b", "attributes": {"title": "b", "must": "m"}},
                {"op": "update", "collection": "widgets", "lid": "a", "attributes": {"amount": 4}},
            ]}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &good, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let results = run["output"]["result"]["results"].as_array().unwrap();
    assert_eq!(results.len(), 3, "{run}");
    assert_eq!(results[2]["id"], results[0]["id"], "{run}");
    assert_eq!(results[2]["attributes"]["amount"], 4, "{run}");
    assert_eq!(widget_count(&h).await, 2);

    let bad = flow(
        &h,
        "transaction-bad",
        task(
            "record.transaction",
            json!({"operations": [
                {"op": "add", "collection": "widgets", "attributes": {"title": "kept?", "must": "m"}},
                {"op": "add", "collection": "widgets", "attributes": {"title": "no must"}},
                {"op": "add", "collection": "widgets", "attributes": {"amount": "x", "must": "m"}},
            ]}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &bad, user, json!({})).await).await;
    assert_eq!(error_name(&run), record_tools::INVALID, "{run}");
    let pointers: Vec<&str> = run["error"]["details"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["pointer"].as_str())
        .collect();
    assert_eq!(pointers.len(), 2, "{run}");
    assert!(pointers[0].starts_with("/operations/1/"), "{run}");
    assert!(pointers[1].starts_with("/operations/2/"), "{run}");
    assert_eq!(widget_count(&h).await, 2, "the first add of the failed group is gone");
}

/// Kn-dev spec p10/04 R10, R14, R16, R17, R19: `ledger.post` posts a balanced group in the step's
/// transaction (an unbalanced one is `Ledger.Unbalanced` and leaves nothing), the same key replays,
/// other content under it is `Ledger.KeyConflict`, and `ledger.reverse` reverses the group once.
#[sqlx::test(migrations = false)]
async fn ledger_tools_post_and_reverse_in_a_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "account", "type": "STRING", "required": true},
        {"name": "amount", "type": "MONEY", "required": true, "money": {"currency": {"mode": "variable"}}},
        {"name": "effectiveOn", "type": "DATE", "required": true},
    ]);
    let mut body = definition("widgets", fields);
    body["data"]["attributes"]["ledger"] =
        json!({"account": "account", "amount": "amount", "effectiveDate": "effectiveOn", "dimensions": []});
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, _, _, user) = author(&h, crud()).await;
    let entry = |account: &str, amount: &str| json!({"title": "t", "account": account, "amount": {"amount": amount, "currency": "USD"}, "effectiveOn": "2026-12-01"});
    let post = |key: &str, entries: Value| json!({"collection": "widgets", "postingKey": key, "entries": entries});
    let balanced = json!([entry("cash", "10.00"), entry("sales", "-10.00")]);
    let first = flow(&h, "post-1", task("ledger.post", post("k1", balanced.clone()))).await;
    let run = ended(&h, &launch(&h, &first, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let posted = &run["output"]["result"];
    assert_eq!(posted["replayed"], false, "{run}");
    assert_eq!(posted["entryIds"].as_array().unwrap().len(), 2, "{run}");
    let group = posted["group"].as_str().unwrap().to_owned();
    assert_eq!(widget_count(&h).await, 2);

    // The same key and content: the group answers, nothing is written.
    let run = ended(&h, &launch(&h, &first, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(run["output"]["result"]["replayed"], true, "{run}");
    assert_eq!(run["output"]["result"]["group"], json!(group), "{run}");
    assert_eq!(widget_count(&h).await, 2);

    let other = flow(
        &h,
        "post-conflict",
        task(
            "ledger.post",
            post("k1", json!([entry("cash", "5.00"), entry("sales", "-5.00")])),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &other, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Ledger.KeyConflict", "{run}");

    let unbalanced = flow(
        &h,
        "post-unbalanced",
        task(
            "ledger.post",
            post("k2", json!([entry("cash", "10.00"), entry("sales", "-9.00")])),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &unbalanced, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Ledger.Unbalanced", "{run}");
    assert_eq!(widget_count(&h).await, 2, "the unbalanced group left nothing");

    let reverse = |key: &str| json!({"collection": "widgets", "postingKey": key, "group": group});
    let undo = flow(&h, "reverse-1", task("ledger.reverse", reverse("r1"))).await;
    let run = ended(&h, &launch(&h, &undo, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(run["output"]["result"]["reversed"], json!(group), "{run}");
    assert_eq!(widget_count(&h).await, 4);
    let again = flow(&h, "reverse-2", task("ledger.reverse", reverse("r2"))).await;
    let run = ended(&h, &launch(&h, &again, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Ledger.AlreadyReversed", "{run}");
}

/// Kn-dev spec p10/03 R22: `money.convert` answers the converted amount with the whole evidence
/// (the stored rate, whether the pair was reversed, the source and the matched row's date), and a
/// refusal is a catchable flow error named for it.
#[sqlx::test(migrations = false)]
async fn money_convert_answers_the_evidence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", json!([{"name": "title", "type": "STRING"}]))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The admin's grant does not reach `fx-rates` (`MANAGE_FX_RATES`); the row is a fixture.
    let tenant = h.scope(&h.b).await.id().as_uuid();
    let mut owner = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO fx_rate (id, tenant_id, base, quote, rate, source, valid_from) \
         VALUES (gen_random_uuid(), $1, 'EUR', 'USD', 1.10, 'ecb', '2026-01-01')",
    )
    .bind(tenant)
    .execute(&mut owner)
    .await
    .unwrap();
    let (_, _, _, user) = author(&h, crud()).await;
    let convert = |from: &str, amount: &str, to: &str, extra: Value| {
        let mut parameters = json!({"amount": {"amount": amount, "currency": from}, "to": to,
            "asOf": "2026-02-01", "mode": "HALF_EVEN"});
        for (key, value) in extra.as_object().unwrap() {
            parameters[key] = value.clone();
        }
        task("money.convert", parameters)
    };
    let direct = flow(
        &h,
        "convert-direct",
        convert("EUR", "10.00", "USD", json!({"source": "ecb"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &direct, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let result = &run["output"]["result"];
    assert_eq!(result["amount"], json!({"amount": "11.00", "currency": "USD"}), "{run}");
    assert_eq!(result["rate"], "1.100000000000", "{run}");
    assert_eq!(result["inverse"], false, "{run}");
    assert_eq!(result["rateSource"], "ecb", "{run}");
    assert_eq!(result["rateDate"], "2026-01-01", "{run}");

    let inverse = flow(
        &h,
        "convert-inverse",
        convert("USD", "11.00", "EUR", json!({"source": "ecb"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &inverse, user, json!({})).await).await;
    assert_eq!(
        run["output"]["result"]["amount"],
        json!({"amount": "10.00", "currency": "EUR"}),
        "{run}"
    );
    assert_eq!(run["output"]["result"]["inverse"], true, "{run}");

    let no_source = flow(&h, "convert-source", convert("EUR", "1.00", "USD", json!({}))).await;
    let run = ended(&h, &launch(&h, &no_source, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Money.SourceRequired", "{run}");
    let missing = flow(
        &h,
        "convert-missing",
        convert("EUR", "1.00", "GBP", json!({"source": "ecb"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &missing, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Money.RateNotFound", "{run}");
    let scale = flow(
        &h,
        "convert-scale",
        convert("EUR", "1.001", "USD", json!({"source": "ecb"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &scale, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Money.Invalid", "{run}");
}

/// Kn-dev spec p10/20 R19, R20: the `calendar.*` tools answer the route's values from the step's
/// transaction, `calendar.cutoff` reads `at` from the step's start, and a refusal is a catchable
/// flow error named for it.
#[sqlx::test(migrations = false)]
async fn calendar_tools_answer_in_a_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "calendars",
            json!({"key": "nl", "displayName": "NL", "timeZone": "Europe/Amsterdam"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let calendar = resource_id(&body);
    let rule = json!({"data": {"type": "calendar-rules",
        "attributes": {"effectiveFrom": "2020-01-01", "workDays": [1, 2, 3, 4, 5]},
        "relationships": {"calendar": {"data": {"type": "calendars", "id": calendar}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "calendar-rules"),
            &h.b,
            Some(admin),
            Some(rule),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", json!([{"name": "title", "type": "STRING"}]))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, _, _, user) = author(&h, crud()).await;
    // 2025-03-15 is a Saturday.
    let working = flow(
        &h,
        "calendar-working",
        task(
            "calendar.is-working-day",
            json!({"calendar": "nl", "date": "2025-03-15"}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &working, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    assert_eq!(run["output"]["result"], json!(false), "{run}");
    let roll = flow(
        &h,
        "calendar-roll",
        task("calendar.roll", json!({"calendar": "nl", "date": "2025-03-15"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &roll, user, json!({})).await).await;
    assert_eq!(run["output"]["result"], json!("2025-03-17"), "{run}");
    let between = flow(
        &h,
        "calendar-between",
        task(
            "calendar.working-days-between",
            json!({"calendar": "nl", "from": "2025-03-14", "to": "2025-03-21"}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &between, user, json!({})).await).await;
    assert_eq!(run["output"]["result"], json!(5), "{run}");
    // No calendar named and no calendar.default: a catchable Calendar.Unknown.
    let none = flow(
        &h,
        "calendar-none",
        task("calendar.is-working-day", json!({"date": "2025-03-15"})),
    )
    .await;
    let run = ended(&h, &launch(&h, &none, user, json!({})).await).await;
    assert_eq!(run["status"], "FAILED", "{run}");
    assert_eq!(error_name(&run), "Calendar.Unknown", "{run}");
    // A date before the first rule is Calendar.NotDefined.
    let early = flow(
        &h,
        "calendar-early",
        task(
            "calendar.is-working-day",
            json!({"calendar": "nl", "date": "2019-06-03"}),
        ),
    )
    .await;
    let run = ended(&h, &launch(&h, &early, user, json!({})).await).await;
    assert_eq!(error_name(&run), "Calendar.NotDefined", "{run}");
}

/// Kn-dev spec p10/07 R22, R23: `snapshot.capture` pins a record as the run's actor, once per
/// step, and `snapshot.read` later serves the pinned value, not the live one; a record the actor
/// cannot read fails the step with `Snapshot.Hidden`.
#[sqlx::test(migrations = false)]
async fn snapshot_tools_pin_and_read_in_a_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", json!([{"name": "title", "type": "STRING"}]))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, _, _, user) = author(&h, crud()).await;
    let (status, body) = h.post(&h.b, h.b.admin, "widgets", json!({"title": "before"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let record = resource_id(&body);
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "snapshot-specs",
            json!({"name": "pin", "records": [{"collection": "widgets", "id": record}]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let capture = flow(&h, "snapshot-capture", task("snapshot.capture", json!({"spec": "pin"}))).await;
    let run = ended(&h, &launch(&h, &capture, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let id = run["output"]["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(run["output"]["result"]["itemCount"], 1, "{run}");
    let rows = h
        .count("SELECT count(*) FROM data_snapshot WHERE tenant_id = $1", &h.b)
        .await;
    assert_eq!(rows, 1);
    let (status, body) = h
        .patch(&h.b, h.b.admin, "widgets", &record, json!({"title": "after"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let read = flow(&h, "snapshot-read", task("snapshot.read", json!({"id": id}))).await;
    let run = ended(&h, &launch(&h, &read, user, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
    let items = run["output"]["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{run}");
    assert_eq!(items[0]["value"]["title"], "before", "{run}");
    // A record the actor cannot read is not a gap in the pin.
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "snapshot-specs",
            json!({"name": "gone", "records": [{"collection": "widgets", "id": Uuid::now_v7().to_string()}]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let hidden = flow(&h, "snapshot-hidden", task("snapshot.capture", json!({"spec": "gone"}))).await;
    let run = ended(&h, &launch(&h, &hidden, user, json!({})).await).await;
    assert_eq!(run["status"], "FAILED", "{run}");
    assert_eq!(error_name(&run), "Snapshot.Hidden", "{run}");
    let rows = h
        .count("SELECT count(*) FROM data_snapshot WHERE tenant_id = $1", &h.b)
        .await;
    assert_eq!(rows, 1);
}
