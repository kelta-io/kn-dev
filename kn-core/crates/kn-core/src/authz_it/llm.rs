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
        let handler = crate::llm::retention::Retention::new(
            f.h.db.clone(),
            crate::settings::over(&f.h.db, &TenantRegistry::new(f.h.db.clone())),
        );
        let scope = f.h.scope(f.tenant()).await;
        let out = handler.sweep(&scope).await.unwrap();
        assert_eq!(out.output["deleted"], 1, "{}", out.output);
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
    the_call_budget_defers_without_an_attempt,
    a_tenant_without_the_switch_is_refused,
    an_unapproved_host_is_blocked,
    an_invalid_answer_fails_after_the_repair_attempts,
    the_per_run_limit_stops_a_loop,
    a_model_save_is_audited,
    a_pat_manages_models_only_with_consent,
    a_host_or_credential_a_model_uses_is_kept,
    a_flow_naming_a_missing_prompt_is_refused,
    retention_deletes_old_calls,
);
