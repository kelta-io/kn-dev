//! The LLM step (kn-dev spec p10/12): the flow tool `llm.complete` and its call rows.
//!
//! [`Complete`] is a core [`Tool`]. It reads the prompt and the model in its own short
//! transaction (R9, R12: never from a cache), renders the messages with `core_llm`, then makes
//! its one outbound call outside any step transaction, as `ApiTool` does (R15). Its call row is
//! committed `STARTED` before the provider is asked ([`calls::Calls::started`]) and settled
//! after. The credential is opened only through `flows.llm` (R12). It reads no record (R11).
//!
//! An exhausted call window defers the step without spending an attempt (R24). A reviewed
//! answer parks the step on its approval request (R27, R28).

pub mod calls;
pub mod retention;
mod review;

use std::sync::Arc;
use std::time::Duration;

use core_flow_runs::tools::{Tool, ToolAnswer, ToolCall};
use core_flows::errors::{self, FlowError};
use core_llm::{cost, errors as names, output, protocols, request as hashing, template};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http::{HeaderName, HeaderValue, Method};
use kn_db::{Db, NodeBinding, TenantScope, TenantTx};
use kn_egress::{Egress, Limits};
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};
use sqlx::Row as _;
use url::Url;

use self::calls::{Calls, Identity};
use crate::api_calls::caller::{approved, egress_failed, inject, policy};
use crate::vault::api_operation::{Opened, Reader};

/// The tool's `flow-tools` key.
pub const KEY: &str = "llm.complete";
/// `llm.platform-enabled` (R22).
const PLATFORM_ENABLED: &str = "llm.platform-enabled";
/// `llm.enabled` (R22).
const ENABLED: &str = "llm.enabled";
/// `llm.replay.mode` (R30).
const REPLAY_MODE: &str = "llm.replay.mode";
/// `llm.calls.record-content` (R19).
const RECORD_CONTENT: &str = "llm.calls.record-content";
/// `quota.llm-tokens-per-month` (R23).
const TOKEN_QUOTA: &str = "quota.llm-tokens-per-month";
const WINDOW_SECONDS: f64 = 60.0;

fn error(name: &str, cause: &str) -> FlowError {
    FlowError::new(name, cause)
}

fn internal(e: impl std::fmt::Display) -> FlowError {
    tracing::warn!(error = %e, "an llm call could not read its state");
    FlowError::new(errors::TASK_FAILED, "the call could not read its state")
}

/// The prompt a call resolved (R9).
struct Prompt {
    name: String,
    version: i32,
    status: String,
    system: Option<String>,
    user: String,
    variables: Option<Value>,
    schema: Option<Value>,
    review_required: bool,
    model: Option<String>,
    parameters: Option<Value>,
}

/// The model a call resolved (R1).
struct Model {
    name: String,
    protocol: String,
    base_url: String,
    provider_model: String,
    credential: String,
    defaults: Value,
    limits: Value,
    pricing: Option<Value>,
    timeout: Option<u64>,
}

/// The `llm.complete` tool.
pub struct Complete {
    db: Db,
    settings: Settings,
    egress: Arc<Egress>,
    reader: Reader,
    calls: Calls,
    meter: core_settings::quota::QuotaMeter,
}

impl Complete {
    /// The tool over the process's guarded client, the credential reader and the call writer.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(
        db: Db,
        settings: Settings,
        egress: Arc<Egress>,
        reader: Reader,
        calls: Calls,
        meter: core_settings::quota::QuotaMeter,
    ) -> Arc<dyn Tool> {
        Arc::new(Self {
            db,
            settings,
            egress,
            reader,
            calls,
            meter,
        })
    }

    async fn prompt(tx: &mut TenantTx<'_>, name: &str, version: Option<i64>) -> Result<Option<Prompt>, sqlx::Error> {
        let tenant = tx.tenant().as_uuid();
        let row = sqlx::query(
            "SELECT name, version, status, system, user_template, variables, output_schema, model, parameters, review_required \
             FROM llm_prompt WHERE tenant_id = $1 AND name = $2 \
             AND ($3::int IS NULL OR version = $3) AND ($3::int IS NOT NULL OR status = 'PUBLISHED') \
             ORDER BY version DESC LIMIT 1",
        )
        .bind(tenant)
        .bind(name)
        .bind(version.and_then(|v| i32::try_from(v).ok()))
        .fetch_optional(tx.conn())
        .await?;
        Ok(row.map(|r| Prompt {
            name: r.get("name"),
            version: r.get("version"),
            status: r.get("status"),
            system: r.get("system"),
            user: r.get("user_template"),
            variables: r.get("variables"),
            schema: r.get("output_schema"),
            review_required: r.get("review_required"),
            model: r.get("model"),
            parameters: r.get("parameters"),
        }))
    }

    async fn model(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Model>, sqlx::Error> {
        let row = sqlx::query(
            "SELECT name, protocol, base_url, model, credential, defaults, limits, pricing, timeout_seconds \
             FROM llm_model WHERE tenant_id = $1 AND name = $2 AND active",
        )
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
        Ok(row.map(|r| Model {
            name: r.get("name"),
            protocol: r.get("protocol"),
            base_url: r.get("base_url"),
            provider_model: r.get("model"),
            credential: r.get("credential"),
            defaults: r.get::<Option<Value>, _>("defaults").unwrap_or_else(|| json!({})),
            limits: r.get::<Option<Value>, _>("limits").unwrap_or_else(|| json!({})),
            pricing: r.get("pricing"),
            timeout: r
                .get::<Option<i32>, _>("timeout_seconds")
                .and_then(|t| u64::try_from(t).ok()),
        }))
    }

    /// R25: the calls of the run tree so far.
    /// Gives back `held` tokens a call reserved and did not use.
    async fn release(&self, tenant: &kn_db::TenantScope, binding: NodeBinding, held: i64) {
        if held == 0 {
            return;
        }
        if let Ok(mut qtx) = self.db.begin_tenant(tenant, binding).await {
            let _ = self.meter.record(&mut qtx, TOKEN_QUOTA, -held).await;
            let _ = qtx.commit().await;
        }
    }

    async fn tree_calls(tx: &mut TenantTx<'_>, root: uuid::Uuid) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT count(*) FROM llm_call WHERE tenant_id = $1 AND run_id IN \
             (SELECT id FROM flow_run WHERE tenant_id = $1 AND (id = $2 OR root_run_id = $2))",
        )
        .bind(tx.tenant().as_uuid())
        .bind(root)
        .fetch_one(tx.conn())
        .await
    }

    /// R24: one call of `max` from the tenant's window; the wait when it is spent.
    async fn budget(tx: &mut TenantTx<'_>, max: u64) -> Result<Option<Duration>, sqlx::Error> {
        let tenant = tx.tenant().as_uuid();
        sqlx::query(
            "INSERT INTO llm_call_budget (tenant_id, calls, window_started_at) VALUES ($1, 0, clock_timestamp()) \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant)
        .execute(tx.conn())
        .await?;
        let (calls, elapsed): (i32, f64) = sqlx::query_as(
            "SELECT calls, EXTRACT(EPOCH FROM clock_timestamp() - window_started_at)::float8 \
             FROM llm_call_budget WHERE tenant_id = $1 FOR UPDATE",
        )
        .bind(tenant)
        .fetch_one(tx.conn())
        .await?;
        if elapsed >= WINDOW_SECONDS || elapsed < 0.0 {
            sqlx::query(
                "UPDATE llm_call_budget SET calls = 1, window_started_at = clock_timestamp() WHERE tenant_id = $1",
            )
            .bind(tenant)
            .execute(tx.conn())
            .await?;
            return Ok(None);
        }
        if u64::try_from(calls).unwrap_or(u64::MAX) < max {
            sqlx::query("UPDATE llm_call_budget SET calls = calls + 1 WHERE tenant_id = $1")
                .bind(tenant)
                .execute(tx.conn())
                .await?;
            return Ok(None);
        }
        Ok(Some(Duration::from_secs_f64((WINDOW_SECONDS - elapsed).max(1.0))))
    }

    async fn run(&self, call: ToolCall<'_>, deferrals: u32) -> Result<ToolAnswer, FlowError> {
        let platform = self.settings.platform();
        let view = self
            .settings
            .tenant(call.tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform());
        // R22: the two switches, read per call.
        if !view.get::<bool>(PLATFORM_ENABLED).unwrap_or(true) || !view.get::<bool>(ENABLED).unwrap_or(false) {
            return Err(error("Llm.Disabled", "the LLM step is off"));
        }
        let params = call.parameters;
        let prompt_ref = params.get("prompt").and_then(Value::as_object);
        let Some(prompt_name) = prompt_ref.and_then(|p| p.get("name")).and_then(Value::as_str) else {
            return Err(error(errors::PARAMETERS_INVALID, "prompt"));
        };
        let version = prompt_ref.and_then(|p| p.get("version")).and_then(Value::as_i64);
        let binding = call
            .context
            .as_ref()
            .map_or_else(|| NodeBinding::root("kn-core:llm"), |c| c.binding());
        let mut tx = self.db.begin_tenant(call.tenant, binding).await.map_err(internal)?;
        // R35: the settings as the run's node sees them (the nearest value, a combined one folded).
        let node = tx.node();
        let path = core_settings::nodes::path_in(&mut tx, node)
            .await
            .map_err(internal)?
            .unwrap_or_default();
        let view = view.with_nodes(path);
        if !view.get::<bool>(PLATFORM_ENABLED).unwrap_or(true) || !view.get::<bool>(ENABLED).unwrap_or(false) {
            return Err(error("Llm.Disabled", "the LLM step is off"));
        }
        let Some(prompt) = Self::prompt(&mut tx, prompt_name, version).await.map_err(internal)? else {
            return Err(error(errors::PARAMETERS_INVALID, "prompt not found"));
        };
        if prompt.status == "RETIRED" {
            return Err(error("Llm.PromptRetired", "the prompt version is retired"));
        }
        let review = review::Review::read(params)?;
        if prompt.review_required && review.is_none() {
            return Err(error("Llm.ReviewRequired", "the prompt requires human review"));
        }
        let model_name = params
            .get("model")
            .and_then(Value::as_str)
            .or(prompt.model.as_deref())
            .ok_or_else(|| error(errors::PARAMETERS_INVALID, "no model"))?
            .to_owned();
        let Some(model) = Self::model(&mut tx, &model_name).await.map_err(internal)? else {
            return Err(error(errors::PARAMETERS_INVALID, "model not found or inactive"));
        };
        // R12: the host is approved now, in this transaction.
        let url = Url::parse(&model.base_url).map_err(|_| error("Llm.DestinationBlocked", "baseUrl"))?;
        let host = url.host_str().unwrap_or_default().to_owned();
        let port = url.port_or_known_default().unwrap_or(443);
        if !approved(&mut tx, &host, port).await.map_err(internal)? {
            return Err(error("Llm.DestinationBlocked", "host"));
        }
        // R25: the run tree's call count.
        let max_run = view.u64_or("llm.max-calls-per-run", 50);
        if u64::try_from(Self::tree_calls(&mut tx, call.root_run_id).await.map_err(internal)?).unwrap_or(0) >= max_run {
            return Err(error("Llm.LimitExceeded", "calls"));
        }
        let mode = view.get::<String>(REPLAY_MODE).unwrap_or_else(|_| "off".to_owned());
        if mode != "replay" {
            // R23: refused once the month's tokens are spent.
            if self.meter.consume(&mut tx, TOKEN_QUOTA, 0).await.is_err() {
                return Err(error("Llm.LimitExceeded", "tokens"));
            }
            // R24: the tenant's per-minute window.
            if let Some(after) = Self::budget(&mut tx, view.u64_or("llm.max-calls-per-minute", 60))
                .await
                .map_err(internal)?
            {
                tx.commit().await.map_err(internal)?;
                if u64::from(deferrals) >= view.u64_or("llm.max-deferrals", 10) {
                    return Err(error("Llm.BudgetExceeded", "rate"));
                }
                return Ok(ToolAnswer::Deferred(after));
            }
        }
        tx.commit().await.map_err(internal)?;

        // R6, R7: variables and the rendered messages.
        let variables = params.get("variables").cloned().unwrap_or_else(|| json!({}));
        if let Some(schema) = &prompt.variables {
            let text = serde_json::to_string(&variables).map_err(internal)?;
            if output::check(&text, schema, 10_000).is_err() {
                return Err(error(errors::PARAMETERS_INVALID, "variables"));
            }
        }
        let declared: Vec<String> = prompt
            .variables
            .as_ref()
            .and_then(|s| s.get("properties"))
            .and_then(Value::as_object)
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default();
        let declared_refs: Vec<&str> = declared.iter().map(String::as_str).collect();
        let user = template::Template::parse(&prompt.user, &declared_refs)
            .map_err(|_| error(errors::PARAMETERS_INVALID, "template"))?
            .render(&variables)
            .map_err(|_| error(errors::PARAMETERS_INVALID, "variable missing"))?;
        let system = prompt.system.clone().unwrap_or_default();
        let max_input = view.u64_or("llm.max-input-bytes", 262_144).min(
            model
                .limits
                .get("maxInputBytes")
                .and_then(Value::as_u64)
                .unwrap_or(u64::MAX),
        );
        if (system.len() + user.len()) as u64 > max_input {
            return Err(error("Llm.LimitExceeded", "input"));
        }
        let schema = prompt.schema.clone().unwrap_or_else(|| json!({"type": "object"}));
        let number = |name: &str| {
            params
                .get(name)
                .or_else(|| prompt.parameters.as_ref().and_then(|p| p.get(name)))
                .or_else(|| model.defaults.get(name))
                .and_then(Value::as_f64)
        };
        // R1: no temperature is sent, recorded or hashed unless someone set one.
        let temperature = number("temperature");
        let cap = model
            .limits
            .get("maxOutputTokens")
            .and_then(Value::as_u64)
            .unwrap_or(4096);
        let max_output = (number("maxOutputTokens").unwrap_or(1024.0) as u64).min(cap);
        let mut parameters = json!({"maxOutputTokens": max_output});
        if let Some(t) = temperature {
            parameters["temperature"] = json!(t);
        }
        let mut messages = vec![("user".to_owned(), user)];
        let who = Identity {
            run: call.run_id,
            flow: call.flow_id,
            actor: call.actor,
            call_id: call.step_id,
        };
        let repairs = view.u64_or("llm.max-repair-attempts", 1);
        let mut attempt = 1_i32;
        loop {
            let request_hash = hashing::hash(&model.protocol, &model.provider_model, &messages, &parameters, &schema);
            let facts = |extra: Value| -> Map<String, Value> {
                let mut m = Map::new();
                m.insert("promptName".into(), json!(prompt.name));
                m.insert("promptVersion".into(), json!(prompt.version));
                m.insert("model".into(), json!(model.name));
                m.insert("providerModel".into(), json!(model.provider_model));
                m.insert("protocol".into(), json!(model.protocol));
                m.insert("requestHash".into(), json!(request_hash));
                if let Value::Object(more) = extra {
                    m.extend(more);
                }
                m
            };
            // R23: the call's worst case is held against the month's tokens before it goes, so
            // concurrent calls cannot all pass the check; the difference is settled after.
            let reserved = if mode == "replay" {
                0
            } else {
                let held = cost::estimate_tokens(system.len() + messages.iter().map(|m| m.1.len()).sum::<usize>())
                    + max_output;
                let held = i64::try_from(held).unwrap_or(i64::MAX);
                let mut qtx = self.db.begin_tenant(call.tenant, binding).await.map_err(internal)?;
                if self.meter.consume(&mut qtx, TOKEN_QUOTA, held).await.is_err() {
                    return Err(error("Llm.LimitExceeded", "tokens"));
                }
                qtx.commit().await.map_err(internal)?;
                held
            };
            let row = self
                .calls
                .started(call.tenant, binding, &who, attempt, facts(json!({})))
                .await
                .map_err(internal)?;
            let started = std::time::Instant::now();
            let answered = self
                .answer(
                    call.tenant,
                    &view,
                    &platform,
                    &model,
                    &system,
                    &messages,
                    temperature,
                    max_output,
                    &schema,
                    &request_hash,
                    &mode,
                    &who,
                    &binding,
                    call.deadline,
                )
                .await;
            let latency = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            let (text, finish, input_tokens, output_tokens, replayed) = match answered {
                Ok(a) => a,
                Err(e) => {
                    self.release(call.tenant, binding, reserved).await;
                    let _ = self
                        .calls
                        .settle(
                            call.tenant,
                            binding,
                            &who,
                            row,
                            facts(json!({"status": "FAILED", "errorName": e.name, "errorCode": e.cause, "latencyMs": latency})),
                        )
                        .await;
                    return Err(e);
                }
            };
            let estimated = input_tokens.is_none() || output_tokens.is_none();
            let input_tokens = input_tokens.unwrap_or_else(|| {
                cost::estimate_tokens(system.len() + messages.iter().map(|m| m.1.len()).sum::<usize>())
            });
            let output_tokens = output_tokens.unwrap_or_else(|| cost::estimate_tokens(text.len()));
            let amount = if replayed {
                "0.000000".to_owned()
            } else {
                model
                    .pricing
                    .as_ref()
                    .and_then(|p| {
                        let price = cost::Price::parse(
                            p.get("inputPerMillionTokens").and_then(Value::as_str)?,
                            p.get("outputPerMillionTokens").and_then(Value::as_str)?,
                        )?;
                        Some(cost::cost(&price, input_tokens, output_tokens).to_string())
                    })
                    .unwrap_or_else(|| "0.000000".to_owned())
            };
            let currency = model
                .pricing
                .as_ref()
                .and_then(|p| p.get("currency"))
                .and_then(Value::as_str)
                .unwrap_or("USD")
                .to_owned();
            // R23: what the call used, recorded without refusing.
            if replayed {
                self.release(call.tenant, binding, reserved).await;
            }
            if !replayed && let Ok(mut qtx) = self.db.begin_tenant(call.tenant, binding).await {
                let used = i64::try_from(input_tokens + output_tokens).unwrap_or(i64::MAX);
                let _ = self.meter.record(&mut qtx, TOKEN_QUOTA, used - reserved).await;
                let _ = qtx.commit().await;
            }
            let content = view
                .get::<String>(RECORD_CONTENT)
                .unwrap_or_else(|_| "output".to_owned());
            let mut settled = json!({
                "inputTokens": input_tokens, "outputTokens": output_tokens, "usageEstimated": estimated,
                "cost": amount, "currency": currency, "latencyMs": latency, "finishReason": finish.name(),
                "replayed": replayed, "responseHash": hashing::digest(&json!(text)),
            });
            if content != "none" {
                settled["output"] = json!({"text": text});
            }
            if content == "full" {
                settled["input"] = json!({"system": system, "messages": messages.iter().map(|m| json!({"role": m.0, "content": m.1})).collect::<Vec<_>>()});
            }
            if finish == protocols::Finish::Length {
                settled["status"] = json!("FAILED");
                settled["errorName"] = json!("Llm.OutputTruncated");
                let _ = self.calls.settle(call.tenant, binding, &who, row, facts(settled)).await;
                return Err(error("Llm.OutputTruncated", "length"));
            }
            if finish == protocols::Finish::ContentFilter {
                settled["status"] = json!("FAILED");
                settled["errorName"] = json!("Llm.Blocked");
                let _ = self.calls.settle(call.tenant, binding, &who, row, facts(settled)).await;
                return Err(error("Llm.Blocked", "content-filter"));
            }
            match output::check(&text, &schema, 10_000) {
                Ok(value) => {
                    if let Some(review) = review {
                        settled["output"] = json!({"value": value});
                        return self
                            .request_review(&call, binding, &who, row, review, facts(settled))
                            .await;
                    }
                    settled["status"] = json!(if replayed { "REPLAYED" } else { "SUCCEEDED" });
                    self.calls
                        .settle(call.tenant, binding, &who, row, facts(settled))
                        .await
                        .map_err(internal)?;
                    return Ok(ToolAnswer::Output(json!({
                        "output": value,
                        "call": row,
                        "promptVersion": prompt.version,
                        "model": model.name,
                        "usage": {"inputTokens": input_tokens, "outputTokens": output_tokens, "estimated": estimated},
                        "cost": {"amount": amount, "currency": currency},
                        "replayed": replayed,
                    })));
                }
                Err(invalid) => {
                    settled["status"] = json!("FAILED");
                    settled["errorName"] = json!("Llm.OutputInvalid");
                    settled["errorCode"] = json!(invalid.cause);
                    let _ = self.calls.settle(call.tenant, binding, &who, row, facts(settled)).await;
                    if u64::try_from(attempt).unwrap_or(u64::MAX) > repairs {
                        return Err(error("Llm.OutputInvalid", &invalid.cause));
                    }
                    // R13: one more message with the constraint codes only, no values.
                    messages.push(("assistant".to_owned(), text));
                    messages.push(("user".to_owned(), output::repair_message(&invalid.codes)));
                    attempt += 1;
                }
            }
        }
    }

    /// One answer: a recording (R30) or the provider's. `(text, finish, input, output, replayed)`.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    async fn answer(
        &self,
        tenant: &TenantScope,
        view: &View,
        platform: &View,
        model: &Model,
        system: &str,
        messages: &[(String, String)],
        temperature: Option<f64>,
        max_output: u64,
        schema: &Value,
        request_hash: &str,
        mode: &str,
        who: &Identity,
        binding: &NodeBinding,
        deadline: tokio::time::Instant,
    ) -> Result<(String, protocols::Finish, Option<u64>, Option<u64>, bool), FlowError> {
        // The tenant-wide replay guard takes precedence over the task's replay flag.
        if mode == "replay" {
            let mut tx = self.db.begin_tenant(tenant, *binding).await.map_err(internal)?;
            let row = sqlx::query(
                "SELECT response, usage, finish_reason FROM llm_recording WHERE tenant_id = $1 AND request_hash = $2",
            )
            .bind(tx.tenant().as_uuid())
            .bind(request_hash)
            .fetch_optional(tx.conn())
            .await
            .map_err(internal)?;
            let _ = tx.rollback().await;
            let Some(row) = row else {
                return Err(error("Llm.ReplayMiss", request_hash));
            };
            let usage: Option<Value> = row.get("usage");
            let finish = match row.get::<Option<String>, _>("finish_reason").as_deref() {
                Some("length") => protocols::Finish::Length,
                Some("content-filter") => protocols::Finish::ContentFilter,
                Some("other") => protocols::Finish::Other,
                _ => protocols::Finish::Stop,
            };
            let tokens = |k: &str| usage.as_ref().and_then(|u| u.get(k)).and_then(Value::as_u64);
            return Ok((
                row.get("response"),
                finish,
                tokens("inputTokens"),
                tokens("outputTokens"),
                true,
            ));
        }
        let wire = protocols::build(
            &model.protocol,
            &protocols::Call {
                model: &model.provider_model,
                system,
                messages,
                temperature,
                max_output_tokens: max_output,
                top_p: None,
                output_schema: schema,
            },
        )
        .ok_or_else(|| error("Llm.InvalidResponse", "protocol"))?;
        let base = model.base_url.trim_end_matches('/');
        let url = Url::parse(&format!("{base}{}", wire.path)).map_err(|_| error("Llm.DestinationBlocked", "url"))?;
        let body = serde_json::to_vec(&wire.body).map_err(internal)?;
        if body.len() as u64 > view.u64_or("llm.max-input-bytes", 262_144) * 2 {
            return Err(error("Llm.LimitExceeded", "input"));
        }
        let mut request = kn_egress::Request::new(Method::POST, url)
            .header(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .body(body);
        for (name, value) in &wire.headers {
            request = request.header(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
        // R12: the model's own credential, through `flows.llm` only.
        let opened = self
            .reader
            .open_llm(tenant, &model.credential, &model.base_url)
            .await
            .map_err(internal)?;
        let Opened::Material { material, .. } = opened else {
            let Opened::Refused(cause) = opened else { unreachable!() };
            return Err(error("Llm.CredentialUnavailable", cause));
        };
        let (with, injected) = inject(request, material).map_err(egress_failed)?;
        let policy = policy(platform).ok_or_else(|| error("Llm.DestinationBlocked", "policy"))?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let total = Duration::from_secs(
            model
                .timeout
                .unwrap_or_else(|| view.u64_or("llm.call.default-timeout-seconds", 60))
                .min(view.u64_or("llm.call.max-timeout-seconds", 120)),
        )
        .min(remaining.max(Duration::from_secs(1)));
        let limits = Limits {
            connect: Duration::from_millis(view.u64_or("llm.call.connect-timeout-ms", 5000).clamp(100, 30_000)),
            total,
            max_body: usize::try_from(view.u64_or("llm.call.max-response-bytes", 1_048_576)).unwrap_or(1_048_576),
        };
        let response = self.egress.send(&policy, with, limits).await.map_err(|e| match e {
            kn_egress::EgressError::Blocked(_) => error("Llm.DestinationBlocked", "blocked"),
            kn_egress::EgressError::TooLarge => error("Llm.ResponseTooLarge", "response"),
            kn_egress::EgressError::Timeout => FlowError::new(errors::TIMEOUT, "the call passed its timeout"),
            _ => error("Llm.Unavailable", "connect"),
        })?;
        let status = response.status.as_u16();
        if let Some(name) = names::of_status(status) {
            let mut e = error(name, names::status_cause(status));
            if status == 429
                && let Some(secs) = response
                    .headers
                    .get(http::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
            {
                e = e.retry_after(Duration::from_secs(secs));
            }
            return Err(e);
        }
        let parsed: Value = serde_json::from_slice(&response.body).map_err(|_| error("Llm.InvalidResponse", "json"))?;
        let parsed = injected.redact_value(parsed);
        let answer = protocols::parse(&model.protocol, &parsed).map_err(|_| error("Llm.InvalidResponse", "shape"))?;
        if mode == "record" {
            let mut body = Map::new();
            body.insert("requestHash".into(), json!(request_hash));
            body.insert("protocol".into(), json!(model.protocol));
            body.insert("providerModel".into(), json!(model.provider_model));
            body.insert("response".into(), json!(answer.text));
            body.insert(
                "usage".into(),
                json!({"inputTokens": answer.input_tokens, "outputTokens": answer.output_tokens}),
            );
            body.insert("finishReason".into(), json!(answer.finish.name()));
            body.insert("source".into(), json!("RECORDED"));
            body.insert("recordedAt".into(), json!(jiff::Timestamp::now().to_string()));
            // A recording that already exists is not an error.
            let _ = self.calls.record(tenant, *binding, who, body).await;
        }
        Ok((
            answer.text,
            answer.finish,
            answer.input_tokens,
            answer.output_tokens,
            false,
        ))
    }
}

impl Tool for Complete {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move {
            match self.run(call, 0).await? {
                ToolAnswer::Output(value) => Ok(value),
                ToolAnswer::Deferred(after) => Err(error("Llm.BudgetExceeded", "rate").retry_after(after)),
                ToolAnswer::Waiting { .. } => Err(error(errors::TASK_FAILED, "the review needs a durable flow run")),
            }
        }
        .boxed()
    }

    fn call_with_deferrals<'a>(
        &'a self,
        call: ToolCall<'a>,
        deferrals: u32,
    ) -> BoxFuture<'a, Result<ToolAnswer, FlowError>> {
        self.run(call, deferrals).boxed()
    }

    fn settled<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        target: uuid::Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        self.review_decision(tx, target).boxed()
    }
}

/// Where `main()` puts the tool once the egress client and the credential reader exist (like
/// `core_flow_runs::ApiSlot`): until it is set a call fails `States.TaskFailed`.
#[derive(Clone, Default)]
pub struct Slot(Arc<std::sync::OnceLock<Arc<dyn Tool>>>);

impl Slot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `tool` in the slot; `false` when it was set already.
    pub fn set(&self, tool: Arc<dyn Tool>) -> bool {
        self.0.set(tool).is_ok()
    }
}

impl Tool for Slot {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        match self.0.get() {
            Some(tool) => tool.call(call),
            None => async { Err(FlowError::new(errors::TASK_FAILED, "the LLM step is not wired")) }.boxed(),
        }
    }

    fn call_with_deferrals<'a>(
        &'a self,
        call: ToolCall<'a>,
        deferrals: u32,
    ) -> BoxFuture<'a, Result<ToolAnswer, FlowError>> {
        match self.0.get() {
            Some(tool) => tool.call_with_deferrals(call, deferrals),
            None => async { Err(FlowError::new(errors::TASK_FAILED, "the LLM step is not wired")) }.boxed(),
        }
    }

    fn settled<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        target: uuid::Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        match self.0.get() {
            Some(tool) => tool.settled(tx, target),
            None => Box::pin(async { Ok(Some(Err(error(errors::TASK_FAILED, "the LLM tool is unavailable")))) }),
        }
    }
}
