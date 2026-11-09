//! The module tool port (kn-dev spec p3/10 C2, C3) and kn-notify's one tool, `notify.email`.
//!
//! Core's engine runs every `flow-tools` entry of `kind: port` by posting the task visit to the
//! owning module's `POST /internal/flow-tools/calls` (kn-protocol `flow-tool-call.v1`) with the
//! internal token and a deadline of the task's remaining timeout. The answer is `200` with
//! `{output}`, or `200` with `{error: {name, cause}}`, a name the entry lists; a transport failure
//! is a status (`503` until admitted or while a dependency fails), which the engine maps itself.
//! `notify.email` queues one mail through the send of `notify.send` with `source` `flow` and the
//! idempotency key `flow:<callId>`, so a retried step answers the first message and mails nothing.
use crate::{admission, store};
use core_api::ApiError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

/// The port's route on the module's internal listener.
pub const PATH: &str = "/internal/flow-tools/calls";
/// The email step's tool key.
pub const EMAIL: &str = "notify.email";
/// The `source` of flow mail on the log.
pub const SOURCE: &str = "flow";
/// The vendored `flow-tools` entries of the package (kn-protocol owns them).
pub const FLOW_TOOLS_JSON: &str = include_str!("../package/records/flow-tools.json");

/// The run's `$.record` as core sends it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordRef {
    #[serde(rename = "type")]
    kind: String,
    id: Uuid,
}

/// One task visit core's engine posted (kn-protocol `flow-tool-call.v1` request).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    call_id: Uuid,
    tenant_id: Uuid,
    tool: String,
    run_id: Uuid,
    #[allow(dead_code)]
    flow_id: Uuid,
    actor: Option<Uuid>,
    record: Option<RecordRef>,
    parameters: Value,
    timeout_ms: u64,
}

/// A parsed call. The parameters are read by the tool, never logged.
pub struct Call {
    /// The task visit: the idempotency key's identity.
    pub call_id: Uuid,
    /// The run's tenant.
    pub tenant: Uuid,
    /// The `flow-tools` key.
    pub tool: String,
    /// The run whose step this is: the message's `flowRun`.
    pub run_id: Uuid,
    /// The user the run acts as: the message's `sentBy`.
    pub actor: Option<Uuid>,
    /// The run's record, the default linkage.
    pub record: Option<admission::Record>,
    /// The resolved parameters, already checked by core against the entry's `inputSchema`.
    pub parameters: Value,
    /// The task's remaining timeout; the module stops its work then.
    pub deadline: Duration,
}

impl Call {
    /// Parses the request body; any other shape is `400 INVALID_PAYLOAD` without a value.
    pub fn parse(bytes: &[u8]) -> Result<Self, ApiError> {
        let invalid = || {
            ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The body is not a flow-tool-call.v1 request",
            )
        };
        let request: Request = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let record = match request.record {
            None => None,
            Some(RecordRef { kind, id }) if admission::collection(&kind) && !id.is_nil() => {
                Some(admission::Record { kind, id })
            }
            Some(_) => return Err(invalid()),
        };
        if request.timeout_ms == 0 || !request.parameters.is_object() {
            return Err(invalid());
        }
        Ok(Self {
            call_id: request.call_id,
            tenant: request.tenant_id,
            tool: request.tool,
            run_id: request.run_id,
            actor: request.actor,
            record,
            parameters: request.parameters,
            deadline: Duration::from_millis(request.timeout_ms),
        })
    }

    /// The send's idempotency key: one per task visit, kept across the state's retries.
    pub fn idempotency_key(&self) -> String {
        format!("flow:{}", self.call_id)
    }
}

/// Whether `tool` is one of the package's `flow-tools` keys.
pub fn known(tool: &str) -> bool {
    serde_json::from_str::<Value>(FLOW_TOOLS_JSON)
        .ok()
        .and_then(|file| file.get("records").and_then(Value::as_array).cloned())
        .is_some_and(|records| {
            records
                .iter()
                .any(|record| record.get("key").and_then(Value::as_str) == Some(tool))
        })
}

/// A named error of `notify.email`'s catalog entry.
pub enum ToolError {
    /// No variant of the key matches the send's locale candidates.
    UnknownTemplate,
    /// A field the send refused; the cause is constraint codes and pointers, never a value.
    Invalid(String),
    /// The tenant's flow mail cap; the seconds until the oldest counted send leaves the hour.
    LimitExceeded(u64),
}

impl ToolError {
    /// The answer core's engine reads: `200` with `error`.
    pub fn answer(&self) -> Value {
        let (name, cause) = match self {
            Self::UnknownTemplate => (
                "Notify.UnknownTemplate",
                "No variant of the template key matches the locale".to_owned(),
            ),
            Self::Invalid(cause) => ("Notify.Invalid", cause.clone()),
            Self::LimitExceeded(seconds) => (
                "Notify.LimitExceeded",
                format!(
                    "The tenant's flow mail cap is reached; the oldest counted send leaves the hour in {seconds} s"
                ),
            ),
        };
        json!({"error": {"name": name, "cause": cause}})
    }
}

/// The answer of a queued (or replayed) send: the message's id, status and locale.
pub fn output(summary: &store::Summary) -> Value {
    json!({"output": {"id": summary.id, "status": summary.status, "locale": summary.locale}})
}

/// The most cause characters (kn-protocol `flow-run-error.v1`).
const MAX_CAUSE: usize = 1000;

/// A refusal's cause: each error object's constraint code at its pointer, relative to the send
/// (`required at /variables/number`). Details and values are left out.
pub fn cause(error: &ApiError) -> String {
    let mut cause = error
        .errors()
        .iter()
        .map(|object| {
            let code = object["code"].as_str().unwrap_or("invalid");
            let pointer = object["source"]["pointer"].as_str().unwrap_or("");
            let pointer = pointer.strip_prefix("/data/attributes").unwrap_or(pointer);
            match object["meta"]["part"].as_str() {
                Some(part) if !pointer.is_empty() => format!("{code} at {pointer} ({part})"),
                _ if pointer.is_empty() => code.to_owned(),
                _ => format!("{code} at {pointer}"),
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    if cause.chars().count() > MAX_CAUSE {
        cause = cause.chars().take(MAX_CAUSE - 1).collect::<String>() + "…";
    }
    cause
}

/// What a refusal of the send is to the tool: a named error, or a failure of a dependency that
/// the port answers as a status (`503`, which the engine reads as `Port.Unavailable`).
pub fn refusal(error: ApiError) -> Result<ToolError, ApiError> {
    let first = error.errors().into_iter().next();
    let code = first
        .as_ref()
        .and_then(|object| object["code"].as_str())
        .unwrap_or_default()
        .to_owned();
    let status = first
        .as_ref()
        .and_then(|object| object["status"].as_str())
        .and_then(|status| status.parse::<u16>().ok())
        .unwrap_or(500);
    match (status, code.as_str()) {
        (_, "UNKNOWN_TEMPLATE") => Ok(ToolError::UnknownTemplate),
        (400 | 422, _) => Ok(ToolError::Invalid(cause(&error))),
        _ => Err(error),
    }
}

/// Whether a template variant's `variables` schema has a secret variable (`x-kn-secret`, at any
/// depth), as core's template rules read it (kn-dev spec p2/07).
pub fn secret(schema: &Value) -> bool {
    schema.get("x-kn-secret") == Some(&Value::Bool(true))
        || schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|properties| properties.values().any(secret))
        || schema.get("items").is_some_and(secret)
}

#[cfg(test)]
pub(crate) mod it;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use core_metadata::{FieldError, WriteError};

    fn call(body: Value) -> Result<Call, ApiError> {
        Call::parse(&serde_json::to_vec(&body).unwrap())
    }

    fn request() -> Value {
        json!({
            "callId": Uuid::now_v7(), "tenantId": Uuid::now_v7(), "tool": EMAIL,
            "runId": Uuid::now_v7(), "flowId": Uuid::now_v7(), "actor": Uuid::now_v7(),
            "record": {"type": "acc_cases", "id": Uuid::now_v7()},
            "parameters": {"to": "ada@example.com", "templateKey": "case.opened"},
            "timeoutMs": 10000
        })
    }

    #[test]
    fn the_request_is_flow_tool_call_v1() {
        let parsed = call(request()).unwrap();
        assert_eq!(parsed.deadline, Duration::from_secs(10));
        assert_eq!(parsed.record.as_ref().unwrap().kind, "acc_cases");
        assert!(parsed.idempotency_key().starts_with("flow:"));
        let mut nullable = request();
        nullable["actor"] = Value::Null;
        nullable["record"] = Value::Null;
        let parsed = call(nullable).unwrap();
        assert!(parsed.actor.is_none() && parsed.record.is_none());
        for (member, value) in [
            ("stepId", json!(Uuid::now_v7())),
            ("timeoutMs", json!(0)),
            ("parameters", json!([])),
            ("record", json!({"type": "Cases", "id": Uuid::now_v7()})),
        ] {
            let mut body = request();
            body[member] = value;
            assert!(call(body).is_err(), "{member}");
        }
    }

    #[test]
    fn the_package_has_the_email_tool() {
        assert!(known(EMAIL));
        assert!(!known("notify.sms"));
    }

    #[test]
    fn a_cause_is_codes_and_pointers_never_values() {
        let error: ApiError = WriteError::Validation(vec![
            FieldError::new("variables/amount", "type", "SECRET-VALUE is not an integer"),
            FieldError::new("to", "format", "Recipient must be one addr-spec"),
        ])
        .into();
        assert_eq!(cause(&error), "type at /variables/amount; format at /to");
        let ToolError::Invalid(text) = refusal(error).ok().unwrap() else {
            panic!("a field refusal is Notify.Invalid");
        };
        assert!(!text.contains("SECRET"));
    }

    #[test]
    fn a_secret_is_found_at_any_depth() {
        assert!(secret(
            &json!({"type": "object", "properties": {"link": {"type": "string", "x-kn-secret": true}}})
        ));
        assert!(secret(
            &json!({"properties": {"a": {"properties": {"b": {"x-kn-secret": true}}}}})
        ));
        assert!(secret(
            &json!({"properties": {"a": {"items": {"x-kn-secret": true}}}})
        ));
        assert!(!secret(
            &json!({"type": "object", "properties": {"name": {"type": "string"}}})
        ));
    }
}
