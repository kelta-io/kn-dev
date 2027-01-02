//! Kn-dev spec p10/12 on the core process: a flow's `llm.complete` task against a local HTTPS
//! model, run by the process's own job workers (the harness of [`super::apis`]).
//!
//! The model is the API of `apis::Fixture`: `HOST` approved as an egress host, its credential an
//! `api-key` bound to the model's base URL.

use super::apis::{Answer, Fixture, HOST, as_amr, audited, call, pat_consent};
use super::*;

const MODELS: &str = "llm-models";
const PROMPTS: &str = "llm-prompts";
const CALLS: &str = "llm-calls";

/// A chat-completions answer carrying `text` and `usage`.
fn answer(text: &str, input: u64, output: u64) -> Answer {
    Answer::json(
        200,
        json!({"choices": [{"message": {"content": text}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": input, "completion_tokens": output}}),
    )
}

/// The fixture with the model's host approved, a credential, one model `m` and a published
/// prompt `p` (version 1) whose user text is `Say {{name}}`.
async fn fixture(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Fixture {
    let mut all = vec![("llm.enabled", "true")];
    all.extend_from_slice(settings);
    let f = Fixture::new(pool, connect, &all).await;
    f.approve(HOST).await;
    let base = format!("https://{HOST}:{}", f.api.port);
    f.credential(
        "llm-key",
        "bearer-token",
        &base,
        json!({}),
        json!({"token": "secret-model-key"}),
    )
    .await;
    let t = f.tenant();
    let (status, body) =
        f.h.post(
            t,
            t.admin,
            MODELS,
            json!({"name": "m", "displayName": "M", "protocol": "chat-completions", "baseUrl": base,
                "model": "provider-model", "credential": "llm-key",
                "pricing": {"currency": "USD", "inputPerMillionTokens": "1.00", "outputPerMillionTokens": "2.00"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    f
}

async fn publish(f: &Fixture, name: &str, extra: Value) -> String {
    let t = f.tenant();
    let mut attributes = json!({"name": name, "version": 1, "status": "DRAFT", "user": "Say {{name}}",
        "outputSchema": {"type": "object", "required": ["a"], "properties": {"a": {"type": "string"}}},
        "variables": {"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}});
    if let (Some(a), Value::Object(e)) = (attributes.as_object_mut(), extra) {
        a.extend(e);
    }
    let (status, body) = f.h.post(t, t.admin, PROMPTS, attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let (status, body) =
        f.h.patch(t, t.admin, PROMPTS, &id, json!({"status": "PUBLISHED"}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    id
}

async fn flow(f: &Fixture, name: &str, parameters: Value) -> String {
    f.flow(name, call("llm.complete", parameters, json!({}))).await
}

fn params() -> Value {
    json!({"prompt": {"name": "p"}, "model": "m", "variables": {"name": "hello"}})
}

async fn rows(f: &Fixture) -> Vec<Value> {
    let t = f.tenant();
    let (status, body) = f.h.get(&api_path(t, CALLS), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].as_array().cloned().unwrap_or_default()
}

fn error_name(run: &Value) -> &str {
    run["error"]["name"].as_str().unwrap_or_default()
}

/// R10, R17, R18: a call goes to the model with its own credential, the answer is the step's
/// result, and one `SUCCEEDED` row holds the tokens and the cost, never the key.
pub(crate) mod bodies {
    use super::*;

    /// R24: the tenant's exhausted window parks the call, and the deferral cap stops a repeat.
    pub(crate) async fn the_call_budget_defers_without_an_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(
            pool,
            connect,
            &[("llm.max-calls-per-minute", "1"), ("llm.max-deferrals", "1")],
        )
        .await;
        publish(&f, "p", json!({})).await;
        f.api.answer("/v1/chat/completions", answer(r#"{"a":"hello"}"#, 1, 1));
        let flow = flow(&f, "budget", params()).await;
        let first = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(first["status"], "SUCCEEDED", "{first}");

        let run = f.launch(&flow, json!({})).await;
        f.deferred(&run).await;
        assert_eq!(f.job_attempts(&run).await, [0]);
        assert_eq!(f.api.seen().len(), 1);
        assert_eq!(rows(&f).await.len(), 1);
        f.admin_sql("UPDATE llm_call_budget SET window_started_at = now() - interval '61 seconds'")
            .await;
        f.due_now(&run).await;
        let ended = f.ended(&run).await;
        assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
        assert_eq!(f.api.seen().len(), 2);
        let steps = f.steps(&run).await;
        let attempts: Vec<_> = steps["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|step| step["attributes"]["attempt"].as_i64())
            .collect();
        assert!(
            !attempts.is_empty() && attempts.iter().all(|attempt| *attempt == 1),
            "{steps}"
        );

        let capped = f.launch(&flow, json!({})).await;
        f.deferred(&capped).await;
        f.due_now(&capped).await;
        let ended = f.ended(&capped).await;
        assert_eq!(error_name(&ended), "Llm.BudgetExceeded", "{ended}");
        assert_eq!(f.api.seen().len(), 2);
    }

    pub(crate) async fn a_call_answers_and_is_recorded(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        publish(&f, "p", json!({})).await;
        f.api
            .answer("/v1/chat/completions", answer(r#"{"a":"hello back"}"#, 1000, 500));
        let flow = flow(&f, "ask", params()).await;
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(run["status"], "SUCCEEDED", "{run}");
        let seen = f.api.seen_at_least(1).await;
        assert_eq!(
            seen[0].header("authorization").as_deref(),
            Some("Bearer secret-model-key")
        );
        assert!(seen[0].body.contains("Say hello"), "{}", seen[0].body);
        let rows = rows(&f).await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        let a = &rows[0]["attributes"];
        assert_eq!(a["status"], "SUCCEEDED", "{a}");
        assert_eq!(a["inputTokens"], 1000, "{a}");
        assert_eq!(a["outputTokens"], 500, "{a}");
        assert_eq!(a["cost"], "0.002000", "{a}");
        assert!(!a.to_string().contains("secret-model-key"));
    }

    /// R1: a temperature goes to the provider only when the step, the prompt or the model sets one.
    pub(crate) async fn a_temperature_is_sent_only_when_set(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        publish(&f, "p", json!({})).await;
        publish(&f, "warm", json!({"parameters": {"temperature": 0.5}})).await;
        f.api.answer("/v1/chat/completions", answer(r#"{"a":"hello"}"#, 1, 1));
        let with = |prompt: &str, temperature: Option<f64>| {
            let mut p = params();
            p["prompt"]["name"] = json!(prompt);
            if let Some(t) = temperature {
                p["temperature"] = json!(t);
            }
            p
        };
        let cases = [
            ("unset", with("p", None), None),
            ("prompt", with("warm", None), Some(0.5)),
            ("step", with("warm", Some(0.0)), Some(0.0)),
        ];
        for (n, (name, parameters, expected)) in cases.into_iter().enumerate() {
            let flow = flow(&f, name, parameters).await;
            let run = f.ended(&f.launch(&flow, json!({})).await).await;
            assert_eq!(run["status"], "SUCCEEDED", "{name}: {run}");
            let seen = f.api.seen_at_least(n + 1).await;
            let body: Value = serde_json::from_str(&seen[n].body).unwrap();
            assert_eq!(
                body.get("temperature").and_then(Value::as_f64),
                expected,
                "{name}: {body}"
            );
        }
    }

    /// R35-R36: a real job executes in a child assignment. The root and origin can read
    /// its call, while the sibling and a different tenant cannot.
    pub(crate) async fn a_child_node_owns_its_call_and_siblings_cannot_read_it(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        use kn_service::assertion::Binding;

        let f = fixture(pool, connect, &[]).await;
        let t = f.tenant();
        let prompt = publish(&f, "p", json!({})).await;
        let flow = flow(&f, "node-ask", params()).await;
        let north = f.h.region_node(t, "North").await;
        let south = f.h.region_node(t, "South").await;
        let actor = f.h.user(t, "node-llm@example.com", "Standard User").await;
        let profile = f.h.profile(t, "System Administrator").await;
        let mut bindings = Vec::new();
        for node in [north, south] {
            let (status, row) = f.h.assign(t, t.admin, actor, node, profile).await;
            assert_eq!(status, StatusCode::CREATED, "{row}");
            bindings.push(Binding {
                node,
                assignment: crate::testing::parse_any(&resource_id(&row)).unwrap(),
            });
        }
        f.api
            .answer("/v1/chat/completions", answer(r#"{"a":"node answer"}"#, 2, 3));
        let (status, launch) =
            f.h.call_bound(
                bindings[0],
                Method::POST,
                &api_path(t, "flow-runs"),
                t,
                actor,
                Some(json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
                "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}})),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{launch}");
        let run = f.ended(&resource_id(&launch)).await;
        assert_eq!(run["status"], "SUCCEEDED", "{run}");
        let calls = rows(&f).await;
        assert_eq!(calls.len(), 1, "{calls:?}");
        let row = &calls[0];
        let node = row["relationships"]["orgNode"]["data"]["id"].as_str().unwrap();
        assert_eq!(crate::testing::parse_any(node).unwrap(), north, "{row}");
        let path = api_path(t, &format!("{CALLS}/{}", row["id"].as_str().unwrap()));
        let (visible, body) = f.h.call_bound(bindings[0], Method::GET, &path, t, actor, None).await;
        assert_eq!(visible, StatusCode::OK, "{body}");
        let (hidden, body) = f.h.call_bound(bindings[1], Method::GET, &path, t, actor, None).await;
        assert_eq!(hidden, StatusCode::NOT_FOUND, "{body}");
        for binding in &bindings {
            let (status, body) =
                f.h.call_bound(
                    *binding,
                    Method::GET,
                    &api_path(t, &format!("{PROMPTS}/{prompt}")),
                    t,
                    actor,
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let (status, models) =
                f.h.call_bound(
                    *binding,
                    Method::GET,
                    &api_path(t, "llm-models?filter[name]=m"),
                    t,
                    actor,
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{models}");
            let models = models["data"].as_array().unwrap();
            assert_eq!(models.len(), 1);
            let model = models[0]["id"].as_str().unwrap();
            let (status, write) = f.h.call_bound(
                *binding, Method::PATCH, &api_path(t, &format!("{MODELS}/{model}")), t, actor,
                Some(json!({"data": {"type": MODELS, "id": model, "attributes": {"displayName": "Changed below the root"}}})),
            ).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{write}");
        }
        let other = &f.h.b;
        let (hidden, body) =
            f.h.get(
                &api_path(other, &format!("{CALLS}/{}", row["id"].as_str().unwrap())),
                other,
                other.admin,
            )
            .await;
        assert_eq!(hidden, StatusCode::NOT_FOUND, "{body}");
    }

    /// R22: the tenant switch is off by default.
    pub(crate) async fn a_tenant_without_the_switch_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[]).await;
        f.approve(HOST).await;
        publish(&f, "p", json!({})).await;
        let flow = flow(&f, "ask", params()).await;
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(run["status"], "FAILED", "{run}");
        assert_eq!(error_name(&run), "Llm.Disabled", "{run}");
        assert!(f.api.seen().is_empty());
    }

    /// R12: a model whose host is not approved never goes out.
    pub(crate) async fn an_unapproved_host_is_blocked(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[("llm.enabled", "true")]).await;
        let base = format!("https://{HOST}:{}", f.api.port);
        f.credential(
            "llm-key",
            "bearer-token",
            &base,
            json!({}),
            json!({"token": "k-token-value"}),
        )
        .await;
        let t = f.tenant();
        let (status, body) =
            f.h.post(
                t,
                t.admin,
                MODELS,
                json!({"name": "m", "displayName": "M", "protocol": "chat-completions", "baseUrl": base,
                    "model": "x", "credential": "llm-key"}),
            )
            .await;
        assert!(
            status.is_client_error(),
            "an unapproved host is refused at save: {status} {body}"
        );
    }

    /// R13, R14: an answer that is not the declared JSON is repaired once, then fails.
    pub(crate) async fn an_invalid_answer_fails_after_the_repair_attempts(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let f = fixture(pool, connect, &[("llm.max-repair-attempts", "1")]).await;
        publish(
            &f,
            "p",
            json!({"outputSchema": {"type": "object", "required": ["a"], "properties": {"a": {"type": "string"}}}}),
        )
        .await;
        f.api.answer("/v1/chat/completions", answer("not json", 10, 5));
        let flow = flow(&f, "ask", params()).await;
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(run["status"], "FAILED", "{run}");
        assert_eq!(error_name(&run), "Llm.OutputInvalid", "{run}");
        assert_eq!(f.api.seen().len(), 2, "one call and one repair");
        assert_eq!(rows(&f).await.len(), 2);
    }

    /// R25: the run tree's call count caps the loop.
    pub(crate) async fn the_per_run_limit_stops_a_loop(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[("llm.max-calls-per-run", "1")]).await;
        publish(&f, "p", json!({})).await;
        f.api.answer("/v1/chat/completions", answer(r#"{"a":"x"}"#, 1, 1));
        let definition = json!({"startAt": "A", "states": {
            "A": {"type": "task", "tool": "llm.complete", "parameters": params(), "resultPath": "$.a", "next": "B"},
            "B": {"type": "task", "tool": "llm.complete", "parameters": params(), "resultPath": "$.b", "end": true}}});
        let flow = f.flow("loop", definition).await;
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(run["status"], "FAILED", "{run}");
        assert_eq!(error_name(&run), "Llm.LimitExceeded", "{run}");
        assert_eq!(f.api.seen().len(), 1);
    }

    /// R5: a published version cannot change; a PAT may not manage models without consent is
    /// covered with the consent piece. Here: a model save is audited as `llm-model.changed`.
    pub(crate) async fn a_model_save_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        let t = f.tenant();
        let rows = audited(&f.h, t, "llm-model.changed", 1).await;
        assert_eq!(rows, vec![json!({"model": "m", "change": "created"})]);
    }

    /// R15: a host or a credential a model names cannot be deleted (`409 IN_USE`).
    pub(crate) async fn a_host_or_credential_a_model_uses_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        let t = f.tenant();
        let (status, hosts) = f.h.get(&api_path(t, "egress-hosts"), t, t.admin).await;
        assert_eq!(status, StatusCode::OK, "{hosts}");
        let host = hosts["data"][0]["id"].as_str().unwrap().to_owned();
        let (status, body) = f.h.delete(t, t.admin, "egress-hosts", &host).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let (_, credentials) = f.h.get(&api_path(t, "credentials"), t, t.admin).await;
        let credential = credentials["data"][0]["id"].as_str().unwrap().to_owned();
        let (status, body) = f.h.delete(t, t.admin, "credentials", &credential).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
    }

    /// R26: retention deletes a settled call older than `llm.calls.keep-days` and keeps a fresh one.
    pub(crate) async fn retention_deletes_old_calls(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        f.h.off_the_clock(&["llm-calls-retention"]).await;
        publish(&f, "p", json!({})).await;
        f.api.answer("/v1/chat/completions", answer(r#"{"a":"x"}"#, 1, 1));
        let flow = flow(&f, "ask", params()).await;
        for _ in 0..2 {
            let run = f.ended(&f.launch(&flow, json!({})).await).await;
            assert_eq!(run["status"], "SUCCEEDED", "{run}");
        }
        let mut admin = f.h.tdb.admin().await;
        sqlx::query(
            "UPDATE llm_call SET created_at = now() - interval '400 days' \
             WHERE id = (SELECT id FROM llm_call ORDER BY created_at LIMIT 1)",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let handler = core_jobs::retention::Retention::new(
            f.h.db.clone(),
            crate::settings::over(&f.h.db, &TenantRegistry::new(f.h.db.clone())),
            crate::llm::retention::LlmCalls,
        );
        let scope = f.h.scope(f.tenant()).await;
        let (bounds, extra) = handler.bounds(&scope).await;
        assert!(!bounds.dry_run, "this type always deletes");
        // More old rows than one batch takes: a run goes on until none is left.
        sqlx::query(
            "INSERT INTO llm_recording (id, tenant_id, request_hash, protocol, provider_model, response, created_at) \
             SELECT gen_random_uuid(), $1, lpad(n::text, 64, '0'), 'messages', 'm', '{}', now() - interval '400 days' \
             FROM generate_series(1, 7) n",
        )
        .bind(f.tenant().uuid())
        .execute(&mut admin)
        .await
        .unwrap();
        let bounds = core_jobs::retention::Bounds {
            batch_size: 3,
            ..bounds
        };
        let out = handler.sweep(&scope, bounds, &extra).await.unwrap();
        assert_eq!((out.deleted, out.remaining), (8, false));
        assert_eq!(rows(&f).await.len(), 1);
    }

    /// R9: a flow naming a literal prompt that does not exist, or is retired, is refused at save.
    pub(crate) async fn a_flow_naming_a_missing_prompt_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        let t = f.tenant();
        let body = |name: &str, prompt: &str| {
            json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
                "definition": call("llm.complete", json!({"prompt": {"name": prompt}, "model": "m"}), json!({})),
                "active": true})
        };
        let (status, refused) = f.h.post(t, t.admin, "flows", body("a", "nope")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        publish(&f, "p", json!({})).await;
        let (status, created) = f.h.post(t, t.admin, "flows", body("b", "p")).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
    }

    /// R28: a newer prompt can require review for an existing flow, before any outbound call.
    pub(crate) async fn a_prompt_can_require_review_before_a_model_is_called(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let f = fixture(pool, connect, &[]).await;
        publish(&f, "p", json!({})).await;
        let original = flow(&f, "existing", params()).await;
        publish(&f, "p", json!({"version": 2, "reviewRequired": true})).await;

        let t = f.tenant();
        let (status, refused) =
            f.h.post(
                t,
                t.admin,
                "flows",
                json!({
                    "name": "without-review", "displayName": "Without review", "active": true,
                    "trigger": {"type": "manual", "config": {}},
                    "definition": call("llm.complete", params(), json!({})),
                }),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["errors"][0]["code"], "FLOW_DEFINITION_INVALID", "{refused}");
        assert_eq!(refused["errors"][0]["meta"]["reason"], "reviewRequired", "{refused}");

        let run = f.ended(&f.launch(&original, json!({})).await).await;
        assert_eq!(run["status"], "FAILED", "{run}");
        assert_eq!(error_name(&run), "Llm.ReviewRequired", "{run}");
        assert!(f.api.seen().is_empty());
        assert!(rows(&f).await.is_empty());

        let mut pinned = params();
        pinned["prompt"]["version"] = json!(1);
        let pinned = flow(&f, "pinned", pinned).await;
        f.api.answer("/v1/chat/completions", answer(r#"{"a":"ok"}"#, 1, 1));
        let run = f.ended(&f.launch(&pinned, json!({})).await).await;
        assert_eq!(run["status"], "SUCCEEDED", "{run}");
    }

    /// R27: review delays the answer, approval returns it and rejection raises a catchable error.
    pub(crate) async fn a_reviewed_answer_waits_for_the_approver(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[("llm.calls.record-content", "\"none\"")]).await;
        let t = f.tenant();
        let email = "reviewer@example.test";
        let reviewer = f.h.user(t, email, "Standard User").await;
        publish(&f, "p", json!({"reviewRequired": true})).await;
        let (status, process) =
            f.h.post(
                t,
                t.admin,
                "approval-processes",
                json!({
                    "name": "review-answer", "displayName": "Review answer", "collection": "llm-calls",
                    "steps": [{"name": "review", "approvers": [{"user": email}]}],
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{process}");
        let (status, refused) =
            f.h.patch(
                t,
                t.admin,
                "approval-processes",
                &resource_id(&process),
                json!({"fieldUpdates": {"approve": [{"field": "output", "value": {"a": "edited"}}]}}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused["errors"].as_array().unwrap().iter().any(|error| {
            error["code"] == "immutable" && error["source"]["pointer"] == "/data/attributes/fieldUpdates"
        }));

        let mut missing = params();
        missing["review"] = json!({"process": "unknown-review"});
        let (status, refused) =
            f.h.post(
                t,
                t.admin,
                "flows",
                json!({"name": "unknown-review", "displayName": "Unknown review", "active": true,
                    "trigger": {"type": "manual", "config": {}},
                    "definition": call("llm.complete", missing, json!({}))}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["errors"][0]["code"], "reference", "{refused}");
        f.api
            .answer("/v1/chat/completions", answer(r#"{"a":"proposal"}"#, 1, 1));
        let mut parameters = params();
        parameters["review"] = json!({"process": "review-answer", "timeoutSeconds": 30});
        let flow = flow(&f, "ask-for-review", parameters).await;
        for decision in ["APPROVED", "REJECTED"] {
            let run_id = f.launch(&flow, json!({})).await;
            let waiting = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let run = f.run(&run_id).await;
                    match run["status"].as_str() {
                        Some("WAITING") => break run,
                        Some("FAILED" | "SUCCEEDED" | "CANCELLED") => panic!("{run}"),
                        _ => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                }
            })
            .await
            .unwrap();
            assert!(waiting["output"].is_null(), "{waiting}");
            let calls = rows(&f).await;
            let call = calls
                .iter()
                .find(|row| row["attributes"]["status"] == "PENDING_REVIEW")
                .unwrap();
            let call_id = call["id"].as_str().unwrap();
            let (status, read) = f.h.get(&api_path(t, &format!("{CALLS}/{call_id}")), t, reviewer).await;
            assert_eq!(status, StatusCode::OK, "{read}");
            assert_eq!(attributes(&read)["output"]["value"], json!({"a": "proposal"}), "{read}");
            assert_eq!(attributes(&read)["model"], "m", "{read}");
            assert_eq!(attributes(&read)["promptVersion"], 1, "{read}");
            assert!(attributes(&read).get("actor").is_none(), "{read}");

            let mut db = f.h.tdb.admin().await;
            let assignment: Uuid = sqlx::query_scalar(
                "SELECT s.id FROM approval_assignment s JOIN llm_call c \
                 ON c.tenant_id = s.tenant_id AND c.review_id = s.request_id WHERE c.tenant_id = $1 AND c.id = $2",
            )
            .bind(t.uuid())
            .bind(crate::testing::parse_any(call_id).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
            let (status, decided) =
                f.h.patch(
                    t,
                    reviewer,
                    "approval-assignments",
                    &assignment.to_string(),
                    json!({"status": decision, "comment": "private review comment"}),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{decided}");
            let final_run = f.ended(&run_id).await;
            if decision == "APPROVED" {
                assert_eq!(final_run["status"], "SUCCEEDED", "{final_run}");
                assert_eq!(
                    final_run["output"]["result"]["output"],
                    json!({"a": "proposal"}),
                    "{final_run}"
                );
            } else {
                assert_eq!(final_run["status"], "FAILED", "{final_run}");
                assert_eq!(error_name(&final_run), "Llm.Rejected", "{final_run}");
                assert!(!final_run.to_string().contains("private review comment"), "{final_run}");
            }
            let (status, row) = f.h.get(&api_path(t, &format!("{CALLS}/{call_id}")), t, t.admin).await;
            assert_eq!(status, StatusCode::OK, "{row}");
            assert_eq!(attributes(&row)["status"], decision, "{row}");
        }
        let mut timed = params();
        timed["review"] = json!({"process": "review-answer", "timeoutSeconds": 1});
        let timeout_flow = f.flow("review-timeout", call("llm.complete", timed, json!({}))).await;
        let timed_run = f.ended(&f.launch(&timeout_flow, json!({})).await).await;
        assert_eq!(timed_run["status"], "FAILED", "{timed_run}");
        assert_eq!(error_name(&timed_run), "States.Timeout", "{timed_run}");
        assert_eq!(f.api.seen().len(), 3);
    }

    /// Kn-dev spec p8/43 R7: a model's protocol is a reference by key to the catalog, so an unknown
    /// one is refused at the field, and a protocol a model names cannot be deleted.
    pub(crate) async fn a_model_names_a_protocol_of_the_catalog(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        let h = &f.h;
        let t = f.tenant();
        let base = format!("https://{HOST}:{}", f.api.port);
        let model = |protocol: &str| {
            json!({"name": "m2", "displayName": "M2", "protocol": protocol, "baseUrl": base,
                "model": "x", "credential": "llm-key"})
        };
        let (status, refused) = h.post(t, t.admin, MODELS, model("no-such-protocol")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(
            refused["errors"][0]["source"]["pointer"], "/data/attributes/protocol",
            "{refused}"
        );
        let (status, created) = h.post(t, t.admin, MODELS, model("chat-completions")).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        // The row a model names is kept.
        let (_, rows) = h.get(&api_path(t, "llm-protocols"), t, t.admin).await;
        let rows = rows["data"].as_array().unwrap();
        let used = rows
            .iter()
            .find(|row| row["attributes"]["key"] == "chat-completions")
            .unwrap();
        let (status, body) = h
            .delete(t, t.admin, "llm-protocols", used["id"].as_str().unwrap())
            .await;
        assert!(status.is_client_error(), "{status} {body}");
    }

    /// R15: a PAT creates or repoints a model only with the tenant's consent to destructive PAT
    /// writes; a session needs none.
    pub(crate) async fn a_pat_manages_models_only_with_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fixture(pool, connect, &[]).await;
        let h = &f.h;
        let t = f.tenant();
        let base = format!("https://{HOST}:{}", f.api.port);
        let body = json!({"data": {"type": MODELS, "attributes": {"name": "m2", "displayName": "M2",
            "protocol": "chat-completions", "baseUrl": base, "model": "x", "credential": "llm-key"}}});
        let path = api_path(t, MODELS);
        let (status, refused) = as_amr(h, Method::POST, &path, t, t.admin, "pat", Some(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["errors"][0]["code"], "DESTRUCTIVE_NEEDS_SESSION", "{refused}");
        pat_consent(h, t).await;
        let (status, created) = as_amr(h, Method::POST, &path, t, t.admin, "pat", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
    }
}

macro_rules! cases {
    ($($name:ident),* $(,)?) => {$(
        #[sqlx::test(migrations = false)]
        async fn $name(pool: PgPoolOptions, connect: PgConnectOptions) {
            bodies::$name(pool, connect).await;
        }
    )*};
}

cases!(
    a_call_answers_and_is_recorded,
    a_temperature_is_sent_only_when_set,
    a_child_node_owns_its_call_and_siblings_cannot_read_it,
    the_call_budget_defers_without_an_attempt,
    a_tenant_without_the_switch_is_refused,
    an_unapproved_host_is_blocked,
    an_invalid_answer_fails_after_the_repair_attempts,
    the_per_run_limit_stops_a_loop,
    a_model_save_is_audited,
    a_model_names_a_protocol_of_the_catalog,
    a_pat_manages_models_only_with_consent,
    a_host_or_credential_a_model_uses_is_kept,
    a_flow_naming_a_missing_prompt_is_refused,
    a_prompt_can_require_review_before_a_model_is_called,
    a_reviewed_answer_waits_for_the_approver,
    retention_deletes_old_calls,
);
