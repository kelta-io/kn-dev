//! Kn-dev spec p5/16 C3–C5 on the core process as `serve` wires it: a user lists the direct
//! actions it may call (`GET /api/module-actions`) and calls one (`POST /api/module-action-calls`)
//! of an install served by the module stand-in. The bodies are here; `modules_it::direct_actions`
//! names them as the spec's test map does.

use super::super::apply_prereqs::SERVICE;
use super::publish::Answered;
use super::*;

const MODULE: &str = "acc-assist";
const PERMISSION: &str = "ACC_ASSIST__USE";
const DIRECT: &str = "acc-assist.summarize";
const FLOW_ONLY: &str = "acc-assist.sync";
const ACTIONS: &str = "module-actions";
const CALLS: &str = "module-action-calls";
/// No breaker opens during a test that maps failures.
const BREAKER: (&str, &str) = ("modules.breaker.failure-threshold", "100");

fn tool_row(key: &str) -> Value {
    json!({
        "key": format!("{MODULE}.{key}"),
        "displayName": format!("Action {key}"),
        "description": "Summarizes a text",
        "kind": "module",
        "owner": format!("module:{MODULE}"),
        "inputSchema": {"type": "object", "additionalProperties": false, "required": ["text"],
            "properties": {"text": {"type": "string"}}},
        "outputSchema": {"type": "object", "additionalProperties": false, "required": ["summary"],
            "properties": {"summary": {"type": "string"}}},
        "errors": ["Assist.TooLong"],
        "idempotent": true,
    })
}

/// The module: a direct action `summarize` (1 s) and a flow-only `sync`, both needing the
/// module's own permission.
fn version() -> Version<'static> {
    Version {
        id: MODULE,
        version: "1.0.0",
        files: vec![
            records("permissions", json!([permission_row(PERMISSION)])),
            records("flow-tools", json!([tool_row("summarize"), tool_row("sync")])),
        ],
        permissions: json!({}),
    }
}

fn actions() -> Value {
    json!({"actions": [
        {"key": "summarize", "direct": true, "permission": PERMISSION, "timeoutMs": 1000},
        {"key": "sync", "permission": PERMISSION, "timeoutMs": 1000},
    ]})
}

fn call(action: &str, parameters: Value) -> Value {
    json!({"data": {"type": CALLS, "attributes": {"action": action, "parameters": parameters}}})
}

fn with(mut document: Value, member: &str, value: Value) -> Value {
    document["data"]["attributes"][member] = value;
    document
}

fn summarize() -> Value {
    call(DIRECT, json!({"text": "a long text"}))
}

fn output() -> Answer {
    Answer::ok(r#"{"output": {"summary": "short"}}"#)
}

fn pointer(answer: &Answered) -> &Value {
    &answer.body["errors"][0]["source"]["pointer"]
}

/// The installed module and two users: `caller` and `other` hold the permission and read
/// `users`, `member` does not.
struct Direct {
    f: Fixture,
    install: Uuid,
    principal: Uuid,
    caller: Uuid,
    other: Uuid,
    member: Uuid,
}

impl Direct {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        let mut all = vec![BREAKER];
        all.extend_from_slice(settings);
        let f = Fixture::new(pool, connect, &all).await;
        let stored = f.stored_with(&version(), &actions()).await;
        let (install, _) = f.install(&stored).await;
        let row = f.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        let (h, admin) = (&f.h, f.h.b.admin);
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Assist Users"})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        for permission in ["API_ACCESS", PERMISSION] {
            let grant = json!({"profileId": profile, "permissionName": permission});
            let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        // `users` read, so a call can name a record the caller reads (C4 (7)).
        let users = h.collection_id(&h.b, "users").await;
        let object = json!({"profileId": profile, "collectionId": users,
            "canCreate": false, "canRead": true, "canEdit": false});
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let caller = h.user(&h.b, "assist@tenant-b.example.com", "Assist Users").await;
        let other = h.user(&h.b, "assist-2@tenant-b.example.com", "Assist Users").await;
        let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
        let direct = Self {
            principal: row.principal,
            f,
            install,
            caller,
            other,
            member,
        };
        direct.settled().await;
        direct
    }

    async fn settled(&self) {
        assert!(
            self.f
                .h
                .running
                .authorization
                .settled(self.f.h.b.id, Duration::from_secs(30))
                .await,
            "the tenant's authorization bundle never became usable"
        );
    }

    async fn list(&self, user: Uuid, query: &str) -> Answered {
        let path = format!("{}{query}", api_path(&self.f.h.b, ACTIONS));
        self.f.as_user(user, "oidc", Method::GET, &path, None).await
    }

    async fn get(&self, user: Uuid, id: &str) -> Answered {
        let path = format!("{}/{id}", api_path(&self.f.h.b, ACTIONS));
        self.f.as_user(user, "oidc", Method::GET, &path, None).await
    }

    async fn call_as(&self, user: Uuid, amr: &str, document: &Value) -> Answered {
        let path = api_path(&self.f.h.b, CALLS);
        self.f.as_user(user, amr, Method::POST, &path, Some(document)).await
    }

    async fn call(&self, user: Uuid, document: &Value) -> Answered {
        self.call_as(user, "oidc", document).await
    }

    /// The action calls the stand-in received, oldest first: `(path, Idempotency-Key, body)`.
    fn calls(&self) -> Vec<(String, Option<String>, Value)> {
        self.f
            .module
            .requests()
            .into_iter()
            .filter(|seen| seen.target().starts_with("/actions/"))
            .map(|seen| {
                let key = seen.header("idempotency-key");
                (seen.target(), key, serde_json::from_slice(&seen.body).unwrap())
            })
            .collect()
    }

    async fn enable(&self, enabled: bool) {
        let (status, body) = self.f.patch_enabled(self.install, enabled, false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.settled().await;
    }
}

fn ids(answer: &Answered) -> Vec<String> {
    answer.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

/// C3: the list holds exactly the direct actions the caller may call, with their row's members;
/// a flow-only action and an action the caller lacks the permission for are absent, and `404` by
/// id.
pub(crate) async fn lists_only_callable_actions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let listed = d.list(d.caller, "").await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert_eq!(ids(&listed), vec![DIRECT.to_owned()], "{}", listed.body);
    let attributes = &listed.body["data"][0]["attributes"];
    assert_eq!(attributes["module"], json!(MODULE));
    assert_eq!(attributes["key"], json!("summarize"));
    assert_eq!(attributes["displayName"], json!("Action summarize"));
    assert_eq!(attributes["permission"], json!(PERMISSION));
    assert_eq!(attributes["timeoutMs"], json!(1000));
    assert_eq!(attributes["idempotent"], json!(true));
    assert_eq!(attributes["inputSchema"]["required"], json!(["text"]));
    assert_eq!(listed.body["meta"]["page"]["size"], json!(100), "{}", listed.body);
    let narrowed = d.list(d.caller, &format!("?filter[module]={MODULE}")).await;
    assert_eq!(ids(&narrowed), vec![DIRECT.to_owned()]);
    let other = d.list(d.caller, "?filter[module]=acc-other").await;
    assert!(ids(&other).is_empty(), "{}", other.body);
    let none = d.list(d.member, "").await;
    assert_eq!(none.status, StatusCode::OK, "{}", none.body);
    assert!(ids(&none).is_empty(), "{}", none.body);
    let one = d.get(d.caller, DIRECT).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.body);
    assert_eq!(one.body["data"]["id"], json!(DIRECT));
    for (user, id) in [(d.member, DIRECT), (d.caller, FLOW_ONLY), (d.caller, "acc-assist.nope")] {
        let answer = d.get(user, id).await;
        assert_eq!(
            answer.refused(),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{id}: {}",
            answer.body
        );
    }
    assert!(d.calls().is_empty(), "a list calls nothing");
}

/// C3: a disabled install lists no action, and its actions are `404` by id.
pub(crate) async fn a_disabled_install_lists_none(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    d.enable(false).await;
    let listed = d.list(d.caller, "").await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert!(ids(&listed).is_empty(), "{}", listed.body);
    let one = d.get(d.caller, DIRECT).await;
    assert_eq!(one.refused(), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{}", one.body);
}

/// C3 (rule 3): each request reads the installs: a disable and an enable show on the next list.
pub(crate) async fn not_cached_across_calls(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    assert_eq!(ids(&d.list(d.caller, "").await), vec![DIRECT.to_owned()]);
    d.enable(false).await;
    assert!(ids(&d.list(d.caller, "").await).is_empty());
    d.enable(true).await;
    assert_eq!(ids(&d.list(d.caller, "").await), vec![DIRECT.to_owned()]);
}

/// C3, C4 (1): a service principal is `403 FORBIDDEN` on the list, by id and on a call, even with
/// a bad body, and nothing is called.
pub(crate) async fn service_principal_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let path = api_path(&d.f.h.b, ACTIONS);
    let listed = d.f.as_user(d.principal, SERVICE, Method::GET, &path, None).await;
    assert_eq!(
        listed.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        listed.body
    );
    let one =
        d.f.as_user(d.principal, SERVICE, Method::GET, &format!("{path}/{DIRECT}"), None)
            .await;
    assert_eq!(one.refused(), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{}", one.body);
    for document in [summarize(), json!({"data": {"type": CALLS}})] {
        let answer = d.call_as(d.principal, SERVICE, &document).await;
        assert_eq!(
            answer.refused(),
            (StatusCode::FORBIDDEN, "FORBIDDEN"),
            "{}",
            answer.body
        );
    }
    assert!(d.calls().is_empty());
}

/// C4: the checks run in order and a refusal calls nothing: a service principal with a bad body
/// is `403`; a bad body is `400` even for an unknown action; an unknown action is `404` even
/// with bad parameters; bad parameters are `400`; then the call.
pub(crate) async fn checks_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let bad_body = json!({"data": {"type": CALLS, "attributes": {"action": "acc-nope.x", "parameters": 7}}});
    let answer = d.call_as(d.principal, SERVICE, &bad_body).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        answer.body
    );
    let answer = d.call(d.caller, &bad_body).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    assert_eq!(pointer(&answer), &json!("/data/attributes/parameters"));
    let answer = d.call(d.caller, &call("acc-nope.x", json!({"text": 7}))).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::NOT_FOUND, "NOT_FOUND"),
        "{}",
        answer.body
    );
    assert_eq!(pointer(&answer), &json!("/data/attributes/action"));
    let answer = d.call(d.caller, &call(DIRECT, json!({"text": 7}))).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    assert!(d.calls().is_empty(), "no refused call reached the module");
    d.f.module.answer(output());
    let answer = d.call(d.caller, &summarize()).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(d.calls().len(), 1);
}

/// C4 (2): the rate comes first, so a refused probe costs budget, and it is per caller and per
/// install: one caller past its rate is `429` with `Retry-After` even with a bad body while
/// another caller is served; the install's rate bounds both.
pub(crate) async fn rate_is_first_and_per_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(
        pool,
        connect,
        &[
            ("modules.actions.max-direct-calls-per-minute", "2"),
            ("modules.actions.max-direct-calls-per-minute-per-install", "3"),
        ],
    )
    .await;
    d.f.module.answer(output());
    let answer = d.call(d.caller, &call(DIRECT, json!({"text": 7}))).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    let answer = d.call(d.caller, &summarize()).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let limited = d
        .call(
            d.caller,
            &json!({"data": {"type": CALLS, "attributes": {"action": DIRECT}}}),
        )
        .await;
    assert_eq!(
        limited.refused(),
        (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMIT_EXCEEDED"),
        "{}",
        limited.body
    );
    let seconds: u32 = limited.retry_after.as_deref().unwrap().parse().unwrap();
    assert!((1..=60).contains(&seconds), "{seconds}");
    let answer = d.call(d.other, &summarize()).await;
    assert_eq!(
        answer.status,
        StatusCode::CREATED,
        "another caller is served: {}",
        answer.body
    );
    // The install's rate: 2 of the caller's and 1 of the other's are counted, so the next is
    // refused for every caller.
    let limited = d.call(d.other, &summarize()).await;
    assert_eq!(
        limited.refused(),
        (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMIT_EXCEEDED"),
        "{}",
        limited.body
    );
    assert_eq!(d.calls().len(), 2);
}

/// C4 (4): an unknown key, another module's, a flow-only action and a malformed key are the same
/// `404 NOT_FOUND` at `/data/attributes/action`.
pub(crate) async fn unknown_and_non_direct_are_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    for action in ["acc-assist.nope", "acc-other.summarize", FLOW_ONLY, "nodot"] {
        let answer = d.call(d.caller, &call(action, json!({"text": "x"}))).await;
        assert_eq!(
            answer.refused(),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{action}: {}",
            answer.body
        );
        assert_eq!(pointer(&answer), &json!("/data/attributes/action"), "{action}");
    }
    assert!(d.calls().is_empty());
}

/// C4 (4): a caller without the action's permission gets the unknown action's answer.
pub(crate) async fn without_permission_is_404_like_unknown(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let lacking = d.call(d.member, &summarize()).await;
    let unknown = d
        .call(d.member, &call("acc-assist.nope", json!({"text": "a long text"})))
        .await;
    assert_eq!(
        lacking.refused(),
        (StatusCode::NOT_FOUND, "NOT_FOUND"),
        "{}",
        lacking.body
    );
    let strip = |body: &Value| {
        let mut errors = body["errors"].clone();
        for error in errors.as_array_mut().unwrap() {
            let error = error.as_object_mut().unwrap();
            error.remove("id");
            error.remove("meta");
        }
        errors
    };
    assert_eq!(strip(&lacking.body), strip(&unknown.body));
    assert!(d.calls().is_empty());
}

/// C4 (5): a disabled install is `409 MODULE_NOT_ACTIVE` to a caller who may call the action and
/// `404` to one who may not.
pub(crate) async fn inactive_install_is_409_only_to_a_permitted_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    d.enable(false).await;
    let answer = d.call(d.caller, &summarize()).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::CONFLICT, "MODULE_NOT_ACTIVE"),
        "{}",
        answer.body
    );
    let answer = d.call(d.member, &summarize()).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::NOT_FOUND, "NOT_FOUND"),
        "{}",
        answer.body
    );
    assert!(d.calls().is_empty());
}

/// C4 (6): the parameters are checked against the row's `inputSchema` before the call, at their
/// pointer.
pub(crate) async fn parameters_are_checked_before_the_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let answer = d.call(d.caller, &call(DIRECT, json!({"text": 7}))).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    assert_eq!(pointer(&answer), &json!("/data/attributes/parameters/text"));
    let answer = d.call(d.caller, &call(DIRECT, json!({"text": "x", "more": 1}))).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    let answer = d.call(d.caller, &call(DIRECT, json!({}))).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    assert!(d.calls().is_empty());
}

/// C4 (7): a named record the caller cannot read, and one that does not exist, are the same `404`
/// at `/data/relationships/record`; a readable one reaches the module as the body's `record`.
pub(crate) async fn an_unreadable_record_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let mut document = summarize();
    let named = |collection: &str, id: &str| json!({"record": {"data": {"type": collection, "id": id}}});
    for (collection, id) in [
        ("users", Uuid::now_v7().to_string()),
        ("no-such-collection", "x".to_owned()),
    ] {
        document["data"]["relationships"] = named(collection, &id);
        let answer = d.call(d.caller, &document).await;
        assert_eq!(
            answer.refused(),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{collection}: {}",
            answer.body
        );
        assert_eq!(pointer(&answer), &json!("/data/relationships/record"), "{collection}");
    }
    assert!(d.calls().is_empty());
    d.f.module.answer(output());
    let expected = d.f.h.registry.prefixes().wire("users", &d.caller.to_string());
    document["data"]["relationships"] = named("users", &expected);
    let answer = d.call(d.caller, &document).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let [(_, _, body)] = d.calls().try_into().unwrap();
    assert_eq!(body["record"], json!({"type": "users", "id": expected}));
}

/// C4: with an `idempotencyKey` the call id is the same for the same caller and action (and sent
/// as `Idempotency-Key`), and differs for another action's key or no key.
pub(crate) async fn idempotency_key_keeps_the_call_id_per_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    d.f.module.answer(output());
    let keyed = with(summarize(), "idempotencyKey", json!("k-17"));
    let first = d.call(d.caller, &keyed).await;
    let second = d.call(d.caller, &keyed).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let id = first.body["data"]["id"].clone();
    assert_eq!(second.body["data"]["id"], id);
    let other = d.call(d.other, &keyed).await;
    assert_ne!(other.body["data"]["id"], id, "another caller's key never meets");
    let unkeyed = d.call(d.caller, &summarize()).await;
    assert_ne!(unkeyed.body["data"]["id"], id);
    let expected = core_modules::direct::call_id(d.install, d.caller, DIRECT, Some("k-17"));
    assert_eq!(id, json!(expected.to_string()));
    let calls = d.calls();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].1, calls[1].1);
    assert_eq!(calls[0].1.as_deref(), Some(expected.to_string().as_str()));
    assert_eq!(calls[0].2["callId"], json!(expected.to_string()));
}

/// C4: the body's `timeoutMs` bounds the deadline below the action's, sent as `timeoutMs`.
pub(crate) async fn timeout_ms_bounds_the_deadline(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    d.f.module.answer(Answer {
        delay: Duration::from_millis(800),
        ..output()
    });
    let started = std::time::Instant::now();
    let answer = d.call(d.caller, &with(summarize(), "timeoutMs", json!(200))).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::GATEWAY_TIMEOUT, "MODULE_TIMEOUT"),
        "{}",
        answer.body
    );
    assert!(
        started.elapsed() < Duration::from_millis(750),
        "{:?}",
        started.elapsed()
    );
    let [(_, _, body)] = d.calls().try_into().unwrap();
    assert_eq!(body["timeoutMs"], json!(200));
    assert_eq!(body["direct"], json!(true));
    assert_eq!(body["runId"], Value::Null);
}

/// C5: `200 {"output"}` and `200 {"error"}` with a listed name are the call's outcome; the rest
/// is `502 MODULE_RESPONSE_INVALID` or `503 MODULE_UNAVAILABLE`, with why.
pub(crate) async fn output_and_error_outcomes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    d.f.module.answer(output());
    let answer = d.call(d.caller, &summarize()).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let attributes = &answer.body["data"]["attributes"];
    assert_eq!(answer.body["data"]["type"], json!(CALLS));
    assert_eq!(attributes["action"], json!(DIRECT));
    assert_eq!(attributes["module"], json!(MODULE));
    assert_eq!(attributes["outcome"], json!("output"));
    assert_eq!(attributes["output"], json!({"summary": "short"}));
    assert_eq!(attributes["error"], Value::Null);
    assert!(attributes["durationMs"].is_u64());
    assert!(answer.location.is_none());

    d.f.module.answer(Answer::ok(
        r#"{"error": {"name": "Assist.TooLong", "cause": "too long"}}"#,
    ));
    let answer = d.call(d.caller, &summarize()).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let attributes = &answer.body["data"]["attributes"];
    assert_eq!(attributes["outcome"], json!("error"));
    assert_eq!(attributes["output"], Value::Null);
    assert_eq!(
        attributes["error"],
        json!({"name": "Assist.TooLong", "cause": "too long"})
    );

    for (body, reason) in [
        (r#"{"error": {"name": "Assist.Other"}}"#, "error-name"),
        (r#"{"output": {"rows": 1}}"#, "output"),
        ("{}", "shape"),
    ] {
        d.f.module.answer(Answer::ok(body));
        let answer = d.call(d.caller, &summarize()).await;
        assert_eq!(
            answer.refused(),
            (StatusCode::BAD_GATEWAY, "MODULE_RESPONSE_INVALID"),
            "{body}: {}",
            answer.body
        );
        assert_eq!(answer.body["errors"][0]["meta"]["reason"], json!(reason), "{body}");
    }
    for (status, expected) in [
        (202, "MODULE_RESPONSE_INVALID"),
        (404, "MODULE_RESPONSE_INVALID"),
        (503, "MODULE_UNAVAILABLE"),
    ] {
        d.f.module.answer(Answer { status, ..output() });
        let answer = d.call(d.caller, &summarize()).await;
        assert_eq!(code(&answer.body), expected, "{status}: {}", answer.body);
    }
}

/// C5: past the action's own `timeoutMs` the call is `504 MODULE_TIMEOUT`, in time.
pub(crate) async fn timeout_is_504(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    d.f.module.answer(Answer {
        delay: Duration::from_millis(2500),
        ..output()
    });
    let started = std::time::Instant::now();
    let answer = d.call(d.caller, &summarize()).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::GATEWAY_TIMEOUT, "MODULE_TIMEOUT"),
        "{}",
        answer.body
    );
    assert!(
        started.elapsed() < Duration::from_millis(2400),
        "{:?}",
        started.elapsed()
    );
}

/// C5: every call that reached the module writes `module-action.called` with the caller as its
/// actor and the action as its target, never the parameters or the output; a refused call writes
/// none.
pub(crate) async fn call_is_audited_without_parameters(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[]).await;
    let canary = "p516-parameter-canary";
    let refused = d.call(d.member, &call(DIRECT, json!({"text": canary}))).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    d.f.module
        .answer(Answer::ok(r#"{"output": {"summary": "p516-output-canary"}}"#));
    let answer = d.call(d.caller, &call(DIRECT, json!({"text": canary}))).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let events = audited(&d.f.h, &d.f.h.b, core_modules::direct::CALLED, 1).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["tenantModule"], json!(d.install));
    assert_eq!(events[0]["outcome"], json!("output"));
    assert_eq!(events[0]["errorName"], Value::Null);
    assert!(events[0]["durationMs"].is_u64());
    let mut admin = d.f.h.tdb.admin().await;
    let (actor, target): (Option<Uuid>, Option<String>) =
        sqlx::query_as("SELECT actor_id, target_id FROM audit_event WHERE tenant_id = $1 AND event_type = $2")
            .bind(d.f.h.b.uuid())
            .bind(core_modules::direct::CALLED)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!((actor, target.as_deref()), (Some(d.caller), Some(DIRECT)));
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND (position($2 in details::text) > 0 \
         OR position('p516-output-canary' in details::text) > 0)",
    )
    .bind(d.f.h.b.uuid())
    .bind(canary)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(leaked, 0);
}

/// C5 (spec p4/04 C29): a failed direct call counts for the install's breaker; once it opens the
/// call is `503 MODULE_UNAVAILABLE` `degraded` with `Retry-After`, and the module is not called.
pub(crate) async fn breaker_counts_direct_failures(pool: PgPoolOptions, connect: PgConnectOptions) {
    let d = Direct::new(pool, connect, &[("modules.breaker.failure-threshold", "2")]).await;
    d.f.module.answer(Answer {
        status: 500,
        ..output()
    });
    for _ in 0..2 {
        let answer = d.call(d.caller, &summarize()).await;
        assert_eq!(answer.status, StatusCode::BAD_GATEWAY, "{}", answer.body);
    }
    let mut answer = d.call(d.caller, &summarize()).await;
    for _ in 0..50 {
        if answer.status == StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        answer = d.call(d.caller, &summarize()).await;
    }
    assert_eq!(
        answer.refused(),
        (StatusCode::SERVICE_UNAVAILABLE, "MODULE_UNAVAILABLE"),
        "{}",
        answer.body
    );
    assert_eq!(answer.body["errors"][0]["meta"]["reason"], json!("degraded"));
    assert!(answer.retry_after.is_some());
    let reached = d.calls().len();
    let again = d.call(d.caller, &summarize()).await;
    assert_eq!(again.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(d.calls().len(), reached, "an open breaker calls nothing");
}
