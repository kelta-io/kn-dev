//! The action `email` (`kn-notify.email`) against Postgres and the core stand-in of `api::tests`
//! (kn-dev spec p3/10 → Internal, p4/07 C20), as core's signed native calls.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::api::tests::{Native, Stack, json_response, public_body};
use axum::http::{Method, StatusCode};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::Ordering;

/// One attempt of one visit: `action-call.v1`.
fn call(stack: &Stack, parameters: Value) -> Value {
    let _ = stack;
    json!({
        "callId": Uuid::now_v7(),
        "visitId": Uuid::now_v7(),
        "action": ACTION,
        "runId": Uuid::now_v7(),
        "flowId": Uuid::now_v7(),
        "step": "Mail",
        "attempt": 1,
        "record": null,
        "parameters": parameters,
        "settings": {},
        "timeoutMs": 10000
    })
}

fn case(to: &str) -> Value {
    json!({"to": to, "templateKey": "case.opened", "variables": {"number": "C-1001"}})
}

/// The run's identity, the `caller` claim core signs on an action call.
fn run_as(user: Uuid) -> kn_jose::call::Caller {
    kn_jose::call::Caller {
        sub: user.to_string(),
        user_type: "INTERNAL".to_owned(),
        source: Some("initiator".to_owned()),
        via: None,
        nid: None,
        aid: None,
    }
}

/// The call as core sends it in `tenant`, as `user`.
async fn post_in(
    stack: &Stack,
    tenant: Uuid,
    user: Option<Uuid>,
    body: &Value,
) -> reqwest::Response {
    let key = body["callId"].as_str().unwrap_or_default().to_owned();
    stack
        .native(&Native {
            idempotency_key: Some(&key),
            caller: user.map(run_as),
            ..Native::post(PATH, tenant, body)
        })
        .send()
        .await
        .unwrap()
}

/// The call in tenant a, as tenant a's user.
async fn post(stack: &Stack, body: &Value) -> reqwest::Response {
    post_in(stack, stack.core.a, Some(stack.core.user_a), body).await
}

/// A `200` answer of the action in `tenant`.
async fn answer_in(stack: &Stack, tenant: Uuid, user: Option<Uuid>, body: &Value) -> Value {
    let response = post_in(stack, tenant, user, body).await;
    assert_eq!(response.status(), StatusCode::OK);
    json_response(response).await
}

/// A `200` answer of the action in tenant a.
async fn answer(stack: &Stack, body: &Value) -> Value {
    answer_in(stack, stack.core.a, Some(stack.core.user_a), body).await
}

/// The flow mail rows of tenant a: (id, flow run, sent by, record type, record id, key).
async fn flow_rows(
    stack: &Stack,
) -> Vec<(
    Uuid,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
    Option<Uuid>,
    Option<String>,
)> {
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query_as("SELECT id,flow_run_id,sent_by,record_type,record_id,idempotency_key FROM notify.email_message WHERE tenant_id=$1 AND source='flow' ORDER BY created_at,id")
        .bind(stack.core.a)
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

async fn outbox_rows(stack: &Stack) -> i64 {
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM notify.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// p4/07 C20 (spec p3/10 C3): a retry of one visit (another attempt: a new `callId`, the same
/// `visitId`) answers the first message, renders nothing and queues nothing; another visit is
/// another mail.
#[sqlx::test(migrations = false)]
async fn a_retry_of_one_visit_mails_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = call(&stack, case("ada@example.com"));
    let first = answer(&stack, &body).await;
    assert_eq!(first["output"]["status"], "QUEUED");
    assert_eq!(first["output"]["locale"], "en");
    let reads = stack.core.template_reads.load(Ordering::SeqCst);
    let mut retry = body.clone();
    retry["callId"] = json!(Uuid::now_v7());
    retry["attempt"] = json!(2);
    let second = answer(&stack, &retry).await;
    assert_eq!(second["output"]["id"], first["output"]["id"]);
    assert_eq!(
        stack.core.template_reads.load(Ordering::SeqCst),
        reads,
        "a replay renders nothing"
    );
    let rows = flow_rows(&stack).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].5.as_deref(),
        Some(format!("flow:{}", body["visitId"].as_str().unwrap()).as_str())
    );
    assert_eq!(outbox_rows(&stack).await, 1, "one delivery");
    let mut other = body.clone();
    other["callId"] = json!(Uuid::now_v7());
    other["visitId"] = json!(Uuid::now_v7());
    let third = answer(&stack, &other).await;
    assert_ne!(
        third["output"]["id"], first["output"]["id"],
        "another visit is another mail"
    );
    stack.stop().await;
}

/// C7: a key with a secret variable is refused for a flow before anything renders or queues.
#[sqlx::test(migrations = false)]
async fn a_secret_variable_is_refused_for_a_flow(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = call(
        &stack,
        json!({"to": "ada@example.com", "templateKey": "user.invite", "variables": {"actionUrl": "https://example.com/#SECRET-LINK"}}),
    );
    let refused = answer(&stack, &body).await;
    assert_eq!(
        refused,
        json!({"error": {"name": "Notify.Invalid", "cause": "secretVariable at /templateKey"}})
    );
    assert!(flow_rows(&stack).await.is_empty());
    stack.stop().await;
}

/// C9: `record` absent links the run's record; `null` links none; an object links that record.
#[sqlx::test(migrations = false)]
async fn the_runs_record_is_the_default_and_null_clears_it(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let (run_record, given) = (Uuid::now_v7(), Uuid::now_v7());
    let with_run = |parameters: Value| {
        let mut body = call(&stack, parameters);
        body["record"] = json!({"type": "acc_cases", "id": kn_wire_id::encode(kn_wire_id::Prefix::parse("acc").unwrap(), run_record)});
        body
    };
    answer(&stack, &with_run(case("a@example.com"))).await;
    let mut cleared = case("b@example.com");
    cleared["record"] = Value::Null;
    answer(&stack, &with_run(cleared)).await;
    // The stand-in's flow cap is 2 an hour: the last two go to the other tenant.
    let (b, user_b) = (stack.core.b, Some(stack.core.user_b));
    let mut named = case("c@example.com");
    named["record"] = json!({"type": "orders", "id": kn_wire_id::encode(kn_wire_id::Prefix::parse("ord").unwrap(), given)});
    answer_in(&stack, b, user_b, &with_run(named)).await;
    answer_in(&stack, b, user_b, &call(&stack, case("d@example.com"))).await;
    let mut admin = stack.store.tdb.admin().await;
    let links: Vec<(Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT record_type,record_id FROM notify.email_message WHERE source='flow' ORDER BY created_at,id",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        links,
        [
            (Some("acc_cases".to_owned()), Some(run_record)),
            (None, None),
            (Some("orders".to_owned()), Some(given)),
            (None, None),
        ]
    );
    stack.stop().await;
}

/// C11: each send check is a named tool error or a status; none answers a value.
#[sqlx::test(migrations = false)]
async fn send_errors_map_to_tool_errors(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = call(&stack, case("ada@example.com"));
    for request in [
        stack.http.post(format!("{}{PATH}", stack.served.url)),
        stack
            .http
            .post(format!("{}{PATH}", stack.served.url))
            .bearer_auth("internal-test-token"),
    ] {
        let response = request.body(body.to_string()).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.text().await.unwrap().is_empty());
    }
    let cases = [
        (
            json!({"to": "ada@example.com", "templateKey": "missing.key"}),
            "Notify.UnknownTemplate",
            None,
        ),
        (
            json!({"to": "ada@example.com", "templateKey": "case.opened", "variables": {}}),
            "Notify.Invalid",
            Some("required at /variables/number"),
        ),
        (
            json!({"to": "ada@example.com", "templateKey": "case.opened", "variables": {"number": 7}}),
            "Notify.Invalid",
            Some("type at /variables/number"),
        ),
        (
            json!({"to": "ada@example.com", "templateKey": "case.opened", "variables": {"number": "C-1", "tenant": {}}}),
            "Notify.Invalid",
            Some("reserved at /variables/tenant"),
        ),
        (
            json!({"to": "Ada <ada@example.com>", "templateKey": "case.opened", "variables": {"number": "C-1"}}),
            "Notify.Invalid",
            Some("format at /to"),
        ),
        (
            json!({"to": "ada@example.com", "templateKey": "case.opened", "locale": "x", "variables": {"number": "C-1"}}),
            "Notify.Invalid",
            Some("format at /locale"),
        ),
    ];
    for (parameters, name, cause) in cases {
        let refused = answer(&stack, &call(&stack, parameters.clone())).await;
        assert_eq!(refused["error"]["name"], name, "{parameters}");
        if let Some(cause) = cause {
            assert_eq!(refused["error"]["cause"], cause, "{parameters}");
        }
        assert!(refused.get("output").is_none());
    }
    let mut unknown = body.clone();
    unknown["action"] = json!("sms");
    let response = post(&stack, &unknown).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_response(response).await["errors"][0]["code"],
        "INVALID_PAYLOAD"
    );
    let response = post(&stack, &json!({"callId": Uuid::now_v7()})).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        post_in(&stack, Uuid::now_v7(), None, &body).await.status(),
        StatusCode::UNAUTHORIZED,
        "an unknown tenant fails M13"
    );
    stack.core.active.store(false, Ordering::SeqCst);
    assert_eq!(
        post(&stack, &body).await.status(),
        StatusCode::UNAUTHORIZED,
        "an inactive tenant fails M13"
    );
    stack.core.active.store(true, Ordering::SeqCst);
    assert!(
        flow_rows(&stack).await.is_empty(),
        "no refusal queued a mail"
    );
    stack.stop().await;
}

/// C11: core's template read failing or timing out, or the call's own deadline, is `503`.
#[sqlx::test(migrations = false)]
async fn a_core_read_timeout_answers_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    stack.core.template_delay_ms.store(2500, Ordering::SeqCst);
    let response = post(&stack, &call(&stack, case("ada@example.com"))).await;
    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "notify.core-call.timeout-ms"
    );
    stack.core.template_delay_ms.store(1000, Ordering::SeqCst);
    let mut short = call(&stack, case("ada@example.com"));
    short["timeoutMs"] = json!(200);
    let started = std::time::Instant::now();
    let response = post(&stack, &short).await;
    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the call's deadline"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(900),
        "the module stops at the deadline"
    );
    stack.core.template_delay_ms.store(0, Ordering::SeqCst);
    stack.core.templates.store(false, Ordering::SeqCst);
    let refused = answer(&stack, &call(&stack, case("ada@example.com"))).await;
    assert_eq!(
        refused["error"]["name"], "Notify.UnknownTemplate",
        "a missing template is not a failure of core"
    );
    assert!(flow_rows(&stack).await.is_empty());
    stack.stop().await;
}

/// C13: the flow cap (2 in the stand-in's settings) counts flow mail only.
#[sqlx::test(migrations = false)]
async fn the_flow_cap_counts_flow_mail_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let response = stack
        .request(
            Method::POST,
            "/alpha/api/notify/email-messages",
            stack.core.a,
            stack.core.user_a,
            crate::api::AUDIENCE,
        )
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED, "an API send");
    crate::store::tests::add(&stack.store, &stack.store.a, "kn-identity", None).await;
    for to in ["a@example.com", "b@example.com"] {
        assert!(
            answer(&stack, &call(&stack, case(to)))
                .await
                .get("output")
                .is_some(),
            "{to}"
        );
    }
    let refused = answer(&stack, &call(&stack, case("c@example.com"))).await;
    assert_eq!(refused["error"]["name"], "Notify.LimitExceeded");
    let cause = refused["error"]["cause"].as_str().unwrap();
    let seconds: u64 = cause
        .split(" in ")
        .nth(1)
        .unwrap()
        .trim_end_matches(" s")
        .parse()
        .unwrap();
    assert!((1..=3600).contains(&seconds), "{cause}");
    assert_eq!(flow_rows(&stack).await.len(), 2);
    let other = call(&stack, case("d@example.com"));
    assert!(
        answer_in(&stack, stack.core.b, Some(stack.core.user_b), &other)
            .await
            .get("output")
            .is_some(),
        "another tenant has its own hour"
    );
    stack.stop().await;
}

/// C13: a replayed call is answered, not counted and not refused, once the cap is reached.
#[sqlx::test(migrations = false)]
async fn a_replay_is_not_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let first = call(&stack, case("a@example.com"));
    let queued = answer(&stack, &first).await;
    for _ in 0..3 {
        assert_eq!(
            answer(&stack, &first).await["output"]["id"],
            queued["output"]["id"]
        );
    }
    assert!(
        answer(&stack, &call(&stack, case("b@example.com")))
            .await
            .get("output")
            .is_some(),
        "the replays used none of the hour"
    );
    assert_eq!(
        answer(&stack, &first).await["output"]["id"],
        queued["output"]["id"],
        "a replay past the cap"
    );
    assert_eq!(
        answer(&stack, &call(&stack, case("c@example.com"))).await["error"]["name"],
        "Notify.LimitExceeded"
    );
    stack.stop().await;
}

/// C14: the run's actor needs no SEND_EMAIL; the message is sent by it and names its run.
#[sqlx::test(migrations = false)]
async fn a_member_actor_sends_without_send_email(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    stack.core.permissions.lock().unwrap().clear();
    let reads = stack.core.principal_reads.load(Ordering::SeqCst);
    let body = call(&stack, case("ada@example.com"));
    let queued = answer(&stack, &body).await;
    assert_eq!(queued["output"]["status"], "QUEUED");
    assert_eq!(
        stack.core.principal_reads.load(Ordering::SeqCst),
        reads,
        "no principal is read"
    );
    let rows = flow_rows(&stack).await;
    assert_eq!(
        rows[0].1,
        Some(Uuid::parse_str(body["runId"].as_str().unwrap()).unwrap())
    );
    assert_eq!(rows[0].2, Some(stack.core.user_a));
    stack.stop().await;
}

/// C12: flow mail keeps its run and actor on the log, which `filter[flowRun]` lists.
#[sqlx::test(migrations = false)]
async fn filter_flow_run_lists_the_runs_mail(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = call(&stack, case("ada@example.com"));
    let id = answer(&stack, &body).await["output"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    answer(&stack, &call(&stack, case("other@example.com"))).await;
    let run = body["runId"].as_str().unwrap();
    let path = format!("/alpha/api/notify/email-messages?filter[flowRun]={run}");
    let response = stack
        .request(
            Method::GET,
            &path,
            stack.core.a,
            stack.core.user_a,
            crate::api::AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let doc = json_response(response).await;
    assert_eq!(doc["meta"]["page"]["total"], 1);
    let message = &doc["data"][0];
    assert_eq!(message["id"], id);
    assert_eq!(message["attributes"]["source"], "flow");
    assert_eq!(message["attributes"]["subject"], "Case C-1001");
    assert_eq!(
        message["relationships"]["flowRun"]["data"],
        json!({"type": "flow-runs", "id": run})
    );
    assert_eq!(
        message["relationships"]["sentBy"]["data"]["id"],
        stack.core.user_a.to_string()
    );
    let response = stack
        .request(
            Method::GET,
            "/alpha/api/notify/email-messages?filter[flowRun]=nope",
            stack.core.a,
            stack.core.user_a,
            crate::api::AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    stack.stop().await;
}

/// p4/07 C20: `sentBy` is the assertion's `caller.sub` (the run's identity), not a body member; a
/// call without a caller sends as no user.
#[sqlx::test(migrations = false)]
async fn sent_by_is_the_caller_claim(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let mut body = call(&stack, case("ada@example.com"));
    body["actor"] = json!(Uuid::now_v7());
    assert_eq!(
        post(&stack, &body).await.status(),
        StatusCode::OK,
        "an unknown member is ignored"
    );
    let anonymous = call(&stack, case("bob@example.com"));
    answer_in(&stack, stack.core.a, None, &anonymous).await;
    let rows = flow_rows(&stack).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].2, Some(stack.core.user_a));
    assert_eq!(rows[1].2, None);
    stack.stop().await;
}

/// Kn-dev spec p5/13 C27: a send to a suppressed recipient outputs `SUPPRESSED`, the run
/// succeeds, and nothing is queued; an unsubscribe does not stop a transactional template.
#[sqlx::test(migrations = false)]
async fn suppressed_send_outputs_suppressed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    {
        let mut list = stack.core.suppressions.lock().unwrap();
        list.insert(
            (stack.core.a, "gone@example.com".to_owned()),
            "BOUNCE".to_owned(),
        );
        list.insert(
            (stack.core.a, "out@example.com".to_owned()),
            "UNSUBSCRIBE".to_owned(),
        );
    }
    let before = outbox_rows(&stack).await;
    let stopped = answer(&stack, &call(&stack, case("Gone@Example.com"))).await;
    assert_eq!(stopped["output"]["status"], "SUPPRESSED", "{stopped}");
    assert_eq!(outbox_rows(&stack).await, before, "no delivery work");
    // `case.opened` is transactional: an unsubscribe does not stop it.
    let sent = answer(&stack, &call(&stack, case("out@example.com"))).await;
    assert_eq!(sent["output"]["status"], "QUEUED", "{sent}");
    let mut admin = stack.store.tdb.admin().await;
    let row: (String, Option<String>, i32, Option<String>) = sqlx::query_as(
        "SELECT status,suppression_reason,attempts,body_html FROM notify.email_message WHERE id=$1",
    )
    .bind(Uuid::parse_str(stopped["output"]["id"].as_str().unwrap()).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        row,
        ("SUPPRESSED".to_owned(), Some("BOUNCE".to_owned()), 0, None)
    );
    stack.stop().await;
}
