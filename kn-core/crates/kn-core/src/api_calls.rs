//! The `api-operation` tool's handler (kn-dev spec p6/10): a flow task calls one operation of a
//! tenant's `apis` item through `kn-egress`, with the item's credential added at the last moment.
//!
//! [`caller`] is the engine's `ApiTool`. This module holds the pure pieces: the error names and their causes (C11), the default retry
//! (C11), the timeout chain (C8), the `Idempotency-Key` choice (C9) and the status check (C10).
//! [`request`] builds the request (C5), [`response`] reads the answer (C10) and [`redact`] takes
//! every injected value out of it (C12).

pub mod caller;
pub mod redact;
pub mod request;
pub mod response;

#[cfg(test)]
mod tests;

use serde_json::{Value, json};
use uuid::Uuid;

/// A catchable error an api tool raises (C11), the derived row's `errors`. A deadline is the
/// engine's `States.Timeout`; a bad parameter is `States.ParametersInvalid`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApiError {
    /// A `4xx` the operation does not accept, except `429`.
    ClientError,
    /// A `429` the operation does not accept.
    RateLimited,
    /// A `5xx` the operation does not accept.
    ServerError,
    /// A `1xx` or `3xx` the operation does not accept.
    UnexpectedStatus,
    /// No address, no connection, or a TLS failure.
    Unreachable,
    /// The host is no longer approved, or `kn-egress` refused the destination.
    DestinationBlocked,
    /// The capability refused the credential.
    CredentialUnavailable,
    /// The body is over `apis.call.max-response-bytes`.
    ResponseTooLarge,
    /// An answer core cannot turn into a result.
    InvalidResponse,
    /// The step was deferred `apis.call.max-deferrals` times (C13).
    BudgetExceeded,
}

impl ApiError {
    /// Every name, in the derived row's `errors` order.
    pub const ALL: [Self; 10] = [
        Self::ClientError,
        Self::RateLimited,
        Self::ServerError,
        Self::UnexpectedStatus,
        Self::Unreachable,
        Self::DestinationBlocked,
        Self::CredentialUnavailable,
        Self::ResponseTooLarge,
        Self::InvalidResponse,
        Self::BudgetExceeded,
    ];

    /// The error name a task's `catch` and `retry` name.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClientError => "Api.ClientError",
            Self::RateLimited => "Api.RateLimited",
            Self::ServerError => "Api.ServerError",
            Self::UnexpectedStatus => "Api.UnexpectedStatus",
            Self::Unreachable => "Api.Unreachable",
            Self::DestinationBlocked => "Api.DestinationBlocked",
            Self::CredentialUnavailable => "Api.CredentialUnavailable",
            Self::ResponseTooLarge => "Api.ResponseTooLarge",
            Self::InvalidResponse => "Api.InvalidResponse",
            Self::BudgetExceeded => "Api.BudgetExceeded",
        }
    }

    /// Whether the error is a definite answer of the API (C9): a retry after it takes a new
    /// `Idempotency-Key`. An error without an answer keeps the key.
    pub fn is_definite_answer(self) -> bool {
        matches!(
            self,
            Self::ClientError | Self::RateLimited | Self::ServerError | Self::UnexpectedStatus
        )
    }
}

/// Why a call failed, without a URL, a query, a header value or the answer's text (C11): a status
/// code or one of a closed set of reasons, so no caller can put request or answer data in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The answer's status code.
    Status(u16),
    /// A fixed reason.
    Reason(Reason),
}

/// The reasons a [`Cause`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The `apis` item names no credential that exists.
    Missing,
    /// The credential is not active.
    Inactive,
    /// The credential holds no secret.
    NoSecret,
    /// The credential is of a type the capability does not take.
    WrongType,
    /// The credential's `baseUrl` is not the API's.
    BindingMismatch,
    /// The vault could not open the secret.
    CannotOpen,
    /// The host has no address.
    NoAddress,
    /// No connection could be made.
    Connect,
    /// The TLS handshake failed.
    Tls,
    /// The host is not an approved host of the tenant.
    NotApproved,
    /// `kn-egress` refused the destination.
    Blocked,
    /// A `Content-Encoding` other than `identity`.
    ContentEncoding,
    /// A media type that is not JSON or text, or none with a body.
    MediaType,
    /// A text body that is not UTF-8.
    NotUtf8,
    /// A JSON body that does not parse.
    NotJson,
    /// A kept header value that is not visible ASCII.
    HeaderValue,
    /// The body is over the cap.
    TooLarge,
    /// The tenant's call budget held the step too many times.
    Budget,
}

impl Reason {
    /// The reason's text in an error's `cause`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Inactive => "inactive",
            Self::NoSecret => "no-secret",
            Self::WrongType => "wrong-type",
            Self::BindingMismatch => "binding-mismatch",
            Self::CannotOpen => "cannot-open",
            Self::NoAddress => "no-address",
            Self::Connect => "connect",
            Self::Tls => "tls",
            Self::NotApproved => "not-approved",
            Self::Blocked => "blocked",
            Self::ContentEncoding => "content-encoding",
            Self::MediaType => "media-type",
            Self::NotUtf8 => "not-utf8",
            Self::NotJson => "not-json",
            Self::HeaderValue => "header-value",
            Self::TooLarge => "too-large",
            Self::Budget => "budget",
        }
    }
}

impl Cause {
    /// The error's `cause` value: the status code as a number, else the reason's text.
    pub fn to_value(self) -> Value {
        match self {
            Self::Status(status) => json!(status),
            Self::Reason(reason) => json!(reason.as_str()),
        }
    }
}

/// A failed call: the error name and its cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The name.
    pub error: ApiError,
    /// The cause.
    pub cause: Cause,
}

impl Failure {
    /// A failure for `reason`.
    pub fn reason(error: ApiError, reason: Reason) -> Self {
        Self {
            error,
            cause: Cause::Reason(reason),
        }
    }
}

/// The error a status the operation does not accept raises (C11), with the status as its cause.
pub fn status_failure(status: u16) -> Failure {
    let error = match status {
        429 => ApiError::RateLimited,
        400..=499 => ApiError::ClientError,
        500..=599 => ApiError::ServerError,
        _ => ApiError::UnexpectedStatus,
    };
    Failure {
        error,
        cause: Cause::Status(status),
    }
}

/// The answer's status checked against the operation's `acceptStatuses` (C10).
pub fn check_status(status: u16, accept: &[response::AcceptStatus]) -> Result<(), Failure> {
    if response::accepted(status, accept) {
        Ok(())
    } else {
        Err(status_failure(status))
    }
}

/// The derived row's default `retry` (C11): for an idempotent row, the server error, rate limit,
/// unreachable and timeout errors twice; for any other row none (`None`).
pub fn default_retry(idempotent: bool) -> Option<Value> {
    idempotent.then(|| {
        json!([{
            "errorEquals": [
                ApiError::ServerError.name(),
                ApiError::RateLimited.name(),
                ApiError::Unreachable.name(),
                core_flows::errors::TIMEOUT,
            ],
            "maxRetries": 2,
            "intervalSeconds": 2,
            "backoffRate": 2
        }])
    })
}

/// Whether the derived row is `idempotent` (C9): `GET`, `HEAD`, `PUT` and `DELETE` always;
/// `POST` and `PATCH` only when the operation sets `idempotencyKey: true`.
pub fn idempotent(method: &str, idempotency_key: bool) -> bool {
    match method {
        "GET" | "HEAD" | "PUT" | "DELETE" => true,
        _ => idempotency_key,
    }
}

/// Whether a call carries an `Idempotency-Key` (C9): `POST` and `PATCH`, and any operation that
/// sets `idempotencyKey: true`.
pub fn sends_key(method: &str, idempotency_key: bool) -> bool {
    matches!(method, "POST" | "PATCH") || idempotency_key
}

/// The attempt whose key attempt `attempt` sends (C9), given the key attempt `previous` of the
/// attempt before it and whether that attempt ended with a definite answer. The first attempt and
/// a retry after no answer (`States.Timeout`, `Api.Unreachable`) keep the key, since the API may
/// have done it; a retry after a definite answer takes its own, since an API that stores answers
/// by key would replay the failure. A crash resume repeats its attempt, so its key.
pub fn key_attempt(previous: u32, attempt: u32, after_definite_answer: bool) -> u32 {
    if attempt <= 1 {
        1
    } else if after_definite_answer {
        attempt
    } else {
        previous.max(1)
    }
}

/// The `Idempotency-Key` of key attempt `key_attempt` of the visit `call_id` (C9): the call id
/// itself for the first, the UUIDv5 of the call id and the attempt number after (spec p4/04 C4's
/// [`core_flow_runs::module_tasks::attempt_call_id`]).
pub fn idempotency_key(call_id: Uuid, key_attempt: u32) -> Uuid {
    core_flow_runs::module_tasks::attempt_call_id(call_id, key_attempt)
}

/// The task's timeout in seconds (C8): the task's `timeoutSeconds`, else the operation's, else the
/// API's, else `default` (`apis.call.default-timeout-seconds`), clamped to `max`
/// (`apis.call.max-timeout-seconds`, read when the call runs, so lowering it applies at once) and
/// to at least one second.
pub fn timeout_seconds(task: Option<u64>, operation: Option<u64>, api: Option<u64>, default: u64, max: u64) -> u64 {
    task.or(operation).or(api).unwrap_or(default).min(max).max(1)
}
