//! The module tool port's caller (kn-dev spec p3/10 C2): for a `flow-tools` entry of
//! `kind: port`, whose `owner` is `module:<id>`, the engine posts the task visit to that module's
//! internal `POST /internal/flow-tools/calls` (kn-protocol `flow-tool-call.v1`: `callId`,
//! `tenantId`, `tool`, `runId`, `flowId`, `actor`, `record`, `parameters`, `timeoutMs`) with the
//! internal token, outside the step's transaction like every [`Tool`], and a deadline of the
//! task's remaining timeout, also sent as `timeoutMs` (rule 8). No redirect is followed and at
//! most [`MAX_ANSWER`] bytes are read.
//!
//! `200 {output}` is the task's result once it passes the entry's `outputSchema`; `200 {error}`
//! is that error when the entry lists its name. A refused or dropped connection, `502`, `503` or
//! `504` is `Port.Unavailable`, which every port entry lists and retries: the call id makes a
//! repeated call answer the first effect. Another status, a malformed answer, an output outside
//! the schema or an unlisted name is `States.TaskFailed`, the status or name in its cause. The
//! deadline passing is `States.Timeout`. A new module tool is a package entry and module code:
//! nothing here names a tool.

use std::collections::HashMap;
use std::sync::Arc;

use core_catalogs::json_schema;
use core_flows::errors::{self, FlowError};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_config::Secret;
use serde_json::{Value, json};
use url::Url;

use crate::tools::{Tool, ToolCall};

/// The module's route.
pub const PATH: &str = "/internal/flow-tools/calls";

/// The most answer bytes read.
pub const MAX_ANSWER: usize = 65_536;

/// The prefix of a port entry's `owner`: `module:<id>`.
pub const OWNER_PREFIX: &str = "module:";

/// A pattern's backtracking budget, as the catalogs check their own schemas.
const BACKTRACK_LIMIT: usize = 1_000_000;

/// The modules whose flow tool ports core reaches, by id, and the internal token.
#[derive(Clone)]
pub struct Ports {
    http: reqwest::Client,
    token: Secret<String>,
    endpoints: HashMap<String, Url>,
}

impl std::fmt::Debug for Ports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ports")
            .field("modules", &self.endpoints.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Default for Ports {
    /// No module.
    fn default() -> Self {
        Self::new(Secret::new(String::new()), [])
    }
}

/// What the engine reads of a port entry: its key, owner, output schema and error names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The `flow-tools` key.
    pub key: String,
    /// `module:<id>`.
    pub owner: Option<String>,
    /// The schema the output must pass; `None`: anything.
    pub output_schema: Option<Value>,
    /// The error names the module may answer.
    pub errors: Vec<String>,
}

impl Ports {
    /// The ports of `modules` (`(id, internal listener)`), sending `token`. A base that cannot
    /// take the route is left out.
    pub fn new(token: Secret<String>, modules: impl IntoIterator<Item = (String, Url)>) -> Self {
        let endpoints = modules
            .into_iter()
            .filter_map(|(id, base)| base.join(PATH).ok().map(|url| (id, url)))
            .collect();
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            token,
            endpoints,
        }
    }

    /// The engine of `entry`.
    pub fn tool(&self, entry: Entry) -> Arc<dyn Tool> {
        Arc::new(PortTool {
            ports: self.clone(),
            entry,
        })
    }

    /// One call of `entry` in its owner.
    async fn call(&self, entry: &Entry, call: ToolCall<'_>) -> Result<Value, FlowError> {
        let module = entry
            .owner
            .as_deref()
            .and_then(|owner| owner.strip_prefix(OWNER_PREFIX))
            .unwrap_or_default();
        let Some(endpoint) = self.endpoints.get(module) else {
            return Err(failed(format!(
                "the tool {}'s module '{module}' is not reachable",
                entry.key
            )));
        };
        let remaining = call.deadline.saturating_duration_since(tokio::time::Instant::now());
        let body = json!({
            "callId": call.call_id,
            "tenantId": call.tenant.id().as_uuid(),
            "tool": entry.key,
            "runId": call.run_id,
            "flowId": call.flow_id.unwrap_or_default(),
            "actor": call.actor,
            "record": record_identifier(call.record),
            "parameters": call.parameters,
            "timeoutMs": u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX).max(1),
        });
        let unavailable = |e: reqwest::Error| {
            if e.is_timeout() {
                FlowError::new(errors::TIMEOUT, format!("module {module} did not answer in time"))
            } else {
                FlowError::new(
                    errors::PORT_UNAVAILABLE,
                    format!("module {module}: {}", e.without_url()),
                )
            }
        };
        let mut response = self
            .http
            .post(endpoint.clone())
            .timeout(remaining)
            .header("authorization", format!("Bearer {}", self.token.expose()))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(unavailable)?;
        let status = response.status().as_u16();
        let mut read = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            if read.len() + chunk.len() > MAX_ANSWER {
                return Err(failed(format!("module {module}: the answer is too large")));
            }
            read.extend_from_slice(&chunk);
        }
        answer(module, entry, status, &read)
    }
}

/// The run's `$.record` as `{type, id}`, or null.
fn record_identifier(record: Option<&Value>) -> Value {
    let field = |name: &str| record.and_then(|record| record.get(name)).and_then(Value::as_str);
    match (field("type"), field("id")) {
        (Some(kind), Some(id)) if uuid::Uuid::parse_str(id).is_ok() => json!({"type": kind, "id": id}),
        _ => Value::Null,
    }
}

fn failed(cause: String) -> FlowError {
    FlowError::new(errors::TASK_FAILED, cause)
}

/// The task's outcome from the module's `status` and `body`.
fn answer(module: &str, entry: &Entry, status: u16, body: &[u8]) -> Result<Value, FlowError> {
    match status {
        200 => {}
        502..=504 => {
            return Err(FlowError::new(
                errors::PORT_UNAVAILABLE,
                format!("module {module} answered {status}"),
            ));
        }
        _ => return Err(failed(format!("module {module} answered {status}"))),
    }
    let malformed = || failed(format!("module {module}: a malformed answer"));
    let Ok(Value::Object(mut answer)) = serde_json::from_slice::<Value>(body) else {
        return Err(malformed());
    };
    match (answer.remove("output"), answer.remove("error")) {
        (Some(output), None) if answer.is_empty() => {
            let schema = entry.output_schema.as_ref().filter(|schema| !schema.is_null());
            if let Some(violation) = schema.and_then(|schema| {
                json_schema::validate(schema, &output, BACKTRACK_LIMIT)
                    .into_iter()
                    .next()
            }) {
                return Err(failed(format!(
                    "module {module}: the output fails the tool's outputSchema ({} at '{}')",
                    violation.code, violation.path
                )));
            }
            Ok(output)
        }
        (None, Some(Value::Object(error))) if answer.is_empty() => {
            let name = error.get("name").and_then(Value::as_str).ok_or_else(malformed)?;
            if !entry.errors.iter().any(|listed| listed == name) {
                return Err(failed(format!(
                    "module {module} answered the error {name}, which the tool does not list"
                )));
            }
            Err(match error.get("cause").and_then(Value::as_str) {
                Some(cause) => FlowError::new(name, cause),
                None => FlowError::named(name),
            })
        }
        _ => Err(malformed()),
    }
}

/// A port entry bound to the ports: the engine's [`Tool`] for it.
struct PortTool {
    ports: Ports,
    entry: Entry,
}

impl Tool for PortTool {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Value, FlowError>> {
        async move { self.ports.call(&self.entry, call).await }.boxed()
    }
}

#[cfg(test)]
mod tests;
