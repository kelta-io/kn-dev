//! kn-notify's flow action `email`, the flow tool `kn-notify.email` (kn-dev spec p3/10, p4/07 C20).
//!
//! Core's engine runs the package's `flow-tools` row `kn-notify.email` (`kind: module`) as the
//! manifest's native action `email`: a signed native call `POST /modules/kn-notify/actions/email`
//! (kn-protocol `action-call.v1`), verified by [`crate::module_calls`]. The answer is `200` with
//! `{output}`, or `200` with `{error: {name, cause}}`, a name the row lists; a dependency failure
//! is `503`, which the engine maps to `Module.Unavailable`. The send queues one mail through the
//! port's render and enqueue with `source` `flow` and the idempotency key `flow:<visitId>`: the
//! visit is the same for every attempt of one visit of the state, so a retry after a lost answer
//! answers the first message and mails nothing. `sentBy` is the assertion's `caller.sub` (the
//! run's identity); the tenant is the assertion's.
use crate::{admission, store};
use core_api::ApiError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

/// The action's key in the manifest.
pub const ACTION: &str = "email";
/// The action's route below the native address.
pub const PATH: &str = "/modules/kn-notify/actions/email";
/// The email step's tool key: `<moduleId>.<action>` (spec p4/04 C1).
pub const EMAIL: &str = "kn-notify.email";
/// The `source` of flow mail on the log.
pub const SOURCE: &str = "flow";
/// The package's `flow-tools` entries (kn-protocol owns them).
pub fn flow_tools_json() -> &'static str {
    crate::package::file("records/flow-tools.json")
}

/// The run's `$.record` as core sends it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordRef {
    #[serde(rename = "type")]
    kind: String,
    id: String,
}

/// One action call core's engine posted (kn-protocol `action-call.v1`). Members the module does
/// not read are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    #[allow(dead_code)]
    call_id: Uuid,
    visit_id: Uuid,
    action: String,
    run_id: Uuid,
    record: Option<RecordRef>,
    parameters: Value,
    timeout_ms: u64,
    task: Option<Value>,
}

/// A parsed call. The parameters are read by the action, never logged.
pub struct Call {
    /// The task state's visit: the idempotency key's identity, the same for every attempt.
    pub visit_id: Uuid,
    /// The run whose step this is: the message's `flowRun`.
    pub run_id: Uuid,
    /// The run's record, the default linkage.
    pub record: Option<admission::Record>,
    /// The resolved parameters, already checked by core against the row's `inputSchema`.
    pub parameters: Value,
    /// The call's deadline; the module stops its work then.
    pub deadline: Duration,
}

impl Call {
    /// Parses the request body of the action `action`; any other shape is `400 INVALID_PAYLOAD`
    /// without a value. The action is synchronous: a call with a `task` is refused.
    pub fn parse(bytes: &[u8], action: &str) -> Result<Self, ApiError> {
        let invalid = || {
            ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The body is not an action-call.v1 request of this action",
            )
        };
        let request: Request = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let record = match request.record {
            None => None,
            Some(RecordRef { kind, id }) => match kn_wire_id::decode(&id).map(|(_, uuid)| uuid) {
                Ok(id) if admission::collection(&kind) && !id.is_nil() => {
                    Some(admission::Record { kind, id })
                }
                _ => return Err(invalid()),
            },
        };
        if request.action != action
            || request.task.is_some()
            || request.timeout_ms == 0
            || !request.parameters.is_object()
        {
            return Err(invalid());
        }
        Ok(Self {
            visit_id: request.visit_id,
            run_id: request.run_id,
            record,
            parameters: request.parameters,
            deadline: Duration::from_millis(request.timeout_ms),
        })
    }

    /// The send's idempotency key: one per visit, kept across the state's retries (C20).
    pub fn idempotency_key(&self) -> String {
        format!("flow:{}", self.visit_id)
    }
}

/// Whether `tool` is one of the package's `flow-tools` keys.
pub fn known(tool: &str) -> bool {
    serde_json::from_str::<Value>(flow_tools_json())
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

/// What a refusal of the send is to the action (and the port): a named error, or a failure of a
/// dependency answered as a status (`503`, which core reads as `Module.Unavailable` or
/// `PORT_PROVIDER_UNAVAILABLE`).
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
        Call::parse(&serde_json::to_vec(&body).unwrap(), ACTION)
    }

    fn request() -> Value {
        json!({
            "callId": Uuid::now_v7(), "visitId": Uuid::now_v7(), "action": ACTION,
            "runId": Uuid::now_v7(), "flowId": Uuid::now_v7(), "step": "Mail", "attempt": 1,
            "record": {"type": "acc_cases", "id": kn_wire_id::encode(kn_wire_id::Prefix::parse("acc").unwrap(), Uuid::now_v7())},
            "parameters": {"to": "ada@example.com", "templateKey": "case.opened"},
            "settings": {}, "timeoutMs": 10000
        })
    }

    #[test]
    fn the_request_is_action_call_v1_and_the_key_is_the_visit() {
        let body = request();
        let parsed = call(body.clone()).unwrap();
        assert_eq!(parsed.deadline, Duration::from_secs(10));
        assert_eq!(parsed.record.as_ref().unwrap().kind, "acc_cases");
        assert_eq!(
            parsed.idempotency_key(),
            format!("flow:{}", body["visitId"].as_str().unwrap())
        );
        let mut nullable = request();
        nullable["record"] = Value::Null;
        assert!(call(nullable).unwrap().record.is_none());
        for (member, value) in [
            ("action", json!("sms")),
            ("visitId", json!("not-a-uuid")),
            ("timeoutMs", json!(0)),
            ("parameters", json!([])),
            ("record", json!({"type": "Cases", "id": Uuid::now_v7()})),
            (
                "task",
                json!({"id": Uuid::now_v7(), "expiresAt": "2026-11-12T18:00:00Z"}),
            ),
        ] {
            let mut body = request();
            body[member] = value;
            assert!(call(body).is_err(), "{member}");
        }
    }

    /// Each action's route takes its own key only: `notify` was refused as "not email".
    #[test]
    fn an_action_parses_its_own_key_only() {
        let notify = crate::notifications::ops::ACTION;
        let mut body = request();
        body["action"] = json!(notify);
        let bytes = serde_json::to_vec(&body).unwrap();
        assert!(Call::parse(&bytes, notify).is_ok());
        assert!(Call::parse(&bytes, ACTION).is_err());
        assert!(crate::notifications::ops::ACTION_PATH.ends_with(&format!("/actions/{notify}")));
    }

    #[test]
    fn the_package_has_the_email_tool_and_notify_email_is_gone() {
        assert!(known(EMAIL));
        assert!(!known("notify.email"));
        assert!(!known("kn-notify.sms"));
        let file: Value = serde_json::from_str(flow_tools_json()).unwrap();
        let row = &file["records"][0];
        assert_eq!(row["kind"], "module");
        assert_eq!(row["owner"], "module:kn-notify");
        assert!(!row.to_string().contains("Port.Unavailable"));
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
