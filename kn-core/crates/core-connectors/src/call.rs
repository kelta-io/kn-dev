//! The call function (spec p10/16 R11): one function behind the three doors (the flow tool, the
//! public route and the internal route). It checks in order, claims the idempotency key in one
//! short transaction, sends **outside any transaction** with an enforced timeout, and writes the
//! outcome in a second short transaction. The store and the sender are traits: kn-core supplies the
//! `TenantTx` store and the `kn-egress` or port sender.

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{CallerKind, Connector, Mode, Operation};
use crate::double::Callback;
use crate::errors::{ErrorName, Failure};
use crate::idempotency::{self, Decision, Stored};
use crate::limits::Limits;
use crate::record;
use crate::status::Status;

/// A store failure (the database, the pool): never shown to a caller, never a vendor's fault.
#[derive(Debug, thiserror::Error)]
#[error("connector store unavailable: {0}")]
pub struct StoreError(pub String);

/// Checks `input` against a schema; `Err` is the first bad pointer (never a value).
pub type Validate = fn(&Value, &Value) -> Result<(), String>;

/// Who calls (R29).
#[derive(Clone, Copy, Debug)]
pub struct Caller<'a> {
    /// The kind.
    pub kind: CallerKind,
    /// The flow run, install or module id.
    pub id: &'a str,
}

/// The caller's own record, found when the request completes (p10/13 uses `notify.delivery`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Correlation {
    /// The caller's kind of record.
    pub kind: String,
    /// Its id.
    pub id: String,
}

/// One call.
#[derive(Clone, Debug)]
pub struct Call<'a> {
    /// The connector.
    pub connector: &'a Connector,
    /// The operation, resolved.
    pub operation: &'a Operation,
    /// The caller.
    pub caller: Caller<'a>,
    /// `connectors.system-callers`.
    pub system_callers: &'a [String],
    /// The input.
    pub input: Value,
    /// The idempotency key (R12).
    pub idempotency_key: String,
    /// The caller's record.
    pub correlation: Option<Correlation>,
    /// `options.mode: "async"`.
    pub asynchronous: bool,
    /// The caller's timeout, milliseconds (never above the maximum).
    pub timeout_ms: Option<u64>,
    /// Now, Unix seconds.
    pub now: i64,
    /// Every secret injected into this call, in every encoding (p6/10 C12), for the record.
    pub secrets: &'a [String],
}

/// The settings a call reads.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// `connectors.call.default-timeout-seconds`.
    pub default_timeout: u64,
    /// `connectors.call.max-timeout-seconds`.
    pub max_timeout: u64,
    /// `connectors.record.max-bytes`.
    pub record_max_bytes: usize,
    /// `connectors.call.honor-retry-after`.
    pub honor_retry_after: bool,
    /// `connectors.call.max-pause-seconds`.
    pub max_pause: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_timeout: 30,
            max_timeout: 120,
            record_max_bytes: record::DEFAULT_MAX_BYTES,
            honor_retry_after: true,
            max_pause: 300,
        }
    }
}

/// What the claim inserts (R11 step 6).
#[derive(Clone, Debug)]
pub struct NewRow {
    /// The connector name.
    pub connector: String,
    /// The operation key.
    pub operation: String,
    /// `SENDING`, `QUEUED`, or `FAILED` for a refusal that is recorded.
    pub status: Status,
    /// The key.
    pub idempotency_key: String,
    /// The canonical input hash.
    pub input_hash: String,
    /// The caller's record.
    pub correlation: Option<Correlation>,
    /// The caller's kind.
    pub caller_kind: CallerKind,
    /// The caller's id.
    pub caller: String,
    /// `live` or `double`.
    pub mode: Mode,
    /// The allowlisted request (R17).
    pub request: Value,
    /// The input's size in bytes.
    pub request_bytes: usize,
    /// The refusal, when `status` is `FAILED`.
    pub error: Option<Failure>,
    /// Whether the key reaches the vendor (R12).
    pub key_reaches_vendor: bool,
    /// The raw input of an asynchronous call (`QUEUED`), for its `connector.attempt` job only: the
    /// store enqueues the job in the claim's own transaction (R15). Never persisted in the row.
    pub input: Option<Value>,
    /// The caller's timeout, milliseconds, for the same job.
    pub timeout_ms: Option<u64>,
}

/// A stored row, as far as a repeat needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The id.
    pub id: uuid::Uuid,
    /// Its status.
    pub status: Status,
    /// The hash of its input.
    pub input_hash: String,
    /// The stored output, when it has one.
    pub output: Option<Value>,
    /// The vendor's reference.
    pub external_reference: Option<String>,
    /// The error name and cause, when it failed.
    pub error: Option<(String, String)>,
    /// Whether the key reaches the vendor.
    pub key_reaches_vendor: bool,
    /// Attempts made so far.
    pub attempts: u32,
}

/// The claim's answer.
#[derive(Clone, Debug)]
pub enum Claim {
    /// A new row.
    Inserted(uuid::Uuid),
    /// The key was used.
    Existing(Row),
}

/// What an attempt writes (R11 step 8).
#[derive(Clone, Debug)]
pub struct Update {
    /// The new status.
    pub status: Status,
    /// The vendor's HTTP status.
    pub http_status: Option<u16>,
    /// The vendor's reference.
    pub external_reference: Option<String>,
    /// The failure.
    pub error: Option<Failure>,
    /// The allowlisted response.
    pub response: Value,
    /// The raw answer's size.
    pub response_bytes: usize,
    /// How long the send took.
    pub duration_ms: u64,
    /// The output kept for a replay (the validated body; never persisted in a column of the log).
    pub output: Option<Value>,
    /// Seconds until the next attempt, for a `QUEUED` update (R15).
    pub next_attempt_after: Option<u64>,
}

/// The limits' answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    /// Counted.
    Granted,
    /// Over a limit: wait this many seconds.
    Wait(u64),
}

/// The database side. Every method is one short `TenantTx`.
pub trait Store: Send + Sync {
    /// Inserts the row and claims the key, or answers the row that has it (unique per tenant).
    fn claim(&self, row: NewRow) -> impl Future<Output = Result<Claim, StoreError>> + Send;
    /// `UNKNOWN → SENDING`, attempts + 1; `false` when another writer moved it first.
    fn resume(&self, id: uuid::Uuid) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// A conditional update on the old status (R18); `false` when the row is no longer `from`.
    fn finish(
        &self,
        id: uuid::Uuid,
        from: Status,
        update: Update,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// R31, R32: counts the call against the connector's and the tenant's limits.
    fn admit(
        &self,
        connector: &str,
        limits: &Limits,
        now: i64,
    ) -> impl Future<Output = Result<Admission, StoreError>> + Send;
    /// Gives back the in-flight slot.
    fn release(&self, connector: &str) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// R33: the vendor's pause.
    fn pause(&self, connector: &str, now: i64, seconds: u64) -> impl Future<Output = Result<(), StoreError>> + Send;
}

/// What the sender gets.
#[derive(Clone, Debug)]
pub struct SendInput<'a> {
    /// The connector.
    pub connector: &'a str,
    /// The operation.
    pub operation: &'a Operation,
    /// The input.
    pub input: &'a Value,
    /// The key to send.
    pub idempotency_key: &'a str,
    /// The request's id.
    pub request_id: uuid::Uuid,
    /// The enforced timeout.
    pub timeout: Duration,
}

/// What the vendor said.
#[derive(Clone, Debug)]
pub struct Answer {
    /// The HTTP status (a module's answer is `200`).
    pub status: u16,
    /// The parsed body.
    pub body: Value,
    /// The body's size.
    pub bytes: usize,
    /// `Retry-After`, seconds.
    pub retry_after: Option<u64>,
}

/// The outside side: `kn-egress` for an api-backed connector, the port for a module-backed one.
pub trait Sender: Send + Sync {
    /// Sends; a transport failure is a [`Failure`] with its R16 name.
    fn send(&self, input: &SendInput<'_>) -> impl Future<Output = Result<Answer, Failure>> + Send;
}

/// The two sides, the schema check and the random source.
pub struct Deps<'a, S, N> {
    /// The store.
    pub store: &'a S,
    /// The sender.
    pub sender: &'a N,
    /// The schema check.
    pub validate: Validate,
    /// The settings.
    pub settings: Settings,
    /// A number in `[0, 1)` for the backoff's jitter.
    pub unit: fn() -> f64,
}

/// What a call answers when it has a row.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// The request.
    pub request_id: uuid::Uuid,
    /// Its status now.
    pub status: Status,
    /// The output, when there is one.
    pub output: Option<Value>,
    /// The vendor's reference.
    pub external_reference: Option<String>,
    /// A stored outcome returned for a repeated key.
    pub replayed: bool,
    /// Answered by the test double.
    pub double: bool,
    /// The failure.
    pub failure: Option<Failure>,
    /// Seconds until the next attempt of an asynchronous call (the job's run-at).
    pub requeue_after: Option<u64>,
    /// A callback the double schedules.
    pub callback: Option<Callback>,
}

/// A call that has no row.
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// Refused before a row: not allowed, unknown operation, bad input, a reused key.
    #[error("refused: {}", .0.name.as_str())]
    Refused(Failure),
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

fn refused(name: ErrorName, cause: &'static str) -> CallError {
    CallError::Refused(Failure::new(name, cause))
}

fn base_outcome(request_id: uuid::Uuid, status: Status) -> Outcome {
    Outcome {
        request_id,
        status,
        output: None,
        external_reference: None,
        replayed: false,
        double: false,
        failure: None,
        requeue_after: None,
        callback: None,
    }
}

fn new_row(call: &Call<'_>, status: Status, hash: String, settings: &Settings, error: Option<Failure>) -> NewRow {
    NewRow {
        connector: call.connector.name.clone(),
        operation: call.operation.key.clone(),
        status,
        idempotency_key: call.idempotency_key.clone(),
        input_hash: hash,
        correlation: call.correlation.clone(),
        caller_kind: call.caller.kind,
        caller: call.caller.id.to_owned(),
        mode: call.connector.mode,
        request: record::stored_side(
            &call.input,
            &call.operation.record.request,
            call.secrets,
            settings.record_max_bytes,
        ),
        request_bytes: call.input.to_string().len(),
        error,
        key_reaches_vendor: call.operation.idempotency_header.is_some(),
        input: (status == Status::Queued).then(|| call.input.clone()),
        timeout_ms: call.timeout_ms,
    }
}

fn replay_outcome(row: Row, decision: Decision) -> Outcome {
    let mut outcome = base_outcome(row.id, row.status);
    outcome.output = row.output;
    outcome.external_reference = row.external_reference;
    outcome.replayed = matches!(decision, Decision::Replay);
    outcome.failure = row.error.and_then(|(name, _)| {
        crate::errors::ALL
            .into_iter()
            .find(|n| n.as_str() == name)
            .map(|n| Failure::new(n, "replayed"))
    });
    outcome
}

/// R11: the call function.
pub async fn call<S: Store, N: Sender>(deps: &Deps<'_, S, N>, call: Call<'_>) -> Result<Outcome, CallError> {
    let settings = deps.settings;
    let hash = idempotency::input_hash(&call.input);
    // (1) the connector is enabled; the refusal is recorded (R2).
    if !call.connector.enabled {
        let failure = Failure::new(ErrorName::Disabled, "connector-disabled");
        let row = new_row(&call, Status::Failed, hash, &settings, Some(failure.clone()));
        return Ok(match deps.store.claim(row).await? {
            Claim::Inserted(id) => Outcome {
                failure: Some(failure),
                ..base_outcome(id, Status::Failed)
            },
            Claim::Existing(row) => replay_outcome(row, Decision::Replay),
        });
    }
    // (2) the caller is allowed (R29).
    if !call
        .connector
        .allowed_callers
        .allows(call.caller.kind, call.caller.id, call.system_callers)
    {
        return Err(refused(ErrorName::Forbidden, "caller-not-allowed"));
    }
    // (3) the operation exists: the caller resolved it from the connector; an empty key is none.
    if call.operation.key.is_empty() {
        return Err(refused(ErrorName::InputInvalid, "unknown-operation"));
    }
    if !idempotency::key_ok(&call.idempotency_key) {
        return Err(refused(ErrorName::InputInvalid, "idempotency-key-invalid"));
    }
    // (4) the input validates; the cause is the first pointer.
    if let Err(pointer) = (deps.validate)(&call.operation.input_schema, &call.input) {
        return Err(CallError::Refused(Failure::input_invalid(&pointer)));
    }
    let asynchronous = call.asynchronous || call.connector.retry.is_async();
    // (6) the claim comes before the limits so a replay spends none (R12): a repeat of a definite
    // call costs nothing. A new call then takes its slot (5).
    let status = if asynchronous { Status::Queued } else { Status::Sending };
    let claimed = deps
        .store
        .claim(new_row(&call, status, hash.clone(), &settings, None))
        .await?;
    let (id, fresh) = match claimed {
        Claim::Inserted(id) => (id, true),
        Claim::Existing(row) => {
            let decision = idempotency::decide(
                Some(Stored {
                    status: row.status,
                    input_hash: &row.input_hash,
                    key_reaches_vendor: row.key_reaches_vendor,
                }),
                &hash,
            );
            match decision {
                Decision::Conflict => {
                    return Err(refused(ErrorName::IdempotencyConflict, "key-reused-with-other-input"));
                }
                Decision::Resume => {
                    if !deps.store.resume(row.id).await? {
                        return Ok(replay_outcome(row, Decision::InFlight));
                    }
                    (row.id, false)
                }
                Decision::New | Decision::Replay | Decision::Hold | Decision::InFlight => {
                    return Ok(replay_outcome(row, decision));
                }
            }
        }
    };
    if asynchronous && fresh {
        let mut outcome = base_outcome(id, Status::Queued);
        outcome.requeue_after = Some(0);
        return Ok(outcome);
    }
    execute(deps, &call, id, 1).await
}

/// R11 steps (5), (7), (8) for one attempt: the limits, the send, the outcome. The synchronous call
/// runs it at once; the `connector.attempt` job runs it for a `QUEUED` row. `attempt` is 1-based.
pub async fn execute<S: Store, N: Sender>(
    deps: &Deps<'_, S, N>,
    call: &Call<'_>,
    id: uuid::Uuid,
    attempt: u32,
) -> Result<Outcome, CallError> {
    let settings = deps.settings;
    let connector = call.connector;
    let operation = call.operation;
    // (5) limits. A refusal ends a synchronous call (row FAILED); an asynchronous one waits.
    match deps.store.admit(&connector.name, &connector.limits, call.now).await? {
        Admission::Granted => {}
        Admission::Wait(seconds) => {
            let failure = Failure::new(ErrorName::RateLimited, "limit").with_retry_after(seconds);
            if call.asynchronous || connector.retry.is_async() {
                let mut outcome = base_outcome(id, Status::Queued);
                outcome.failure = Some(failure);
                outcome.requeue_after = Some(seconds);
                return Ok(outcome);
            }
            let update = Update {
                status: Status::Failed,
                http_status: None,
                external_reference: None,
                error: Some(failure.clone()),
                response: json!({}),
                response_bytes: 0,
                duration_ms: 0,
                output: None,
                next_attempt_after: None,
            };
            deps.store.finish(id, Status::Sending, update).await?;
            return Ok(Outcome {
                failure: Some(failure),
                ..base_outcome(id, Status::Failed)
            });
        }
    }
    let timeout_seconds = connector.timeout_seconds(operation, settings.default_timeout, settings.max_timeout);
    let timeout = call.timeout_ms.map_or(Duration::from_secs(timeout_seconds), |ms| {
        Duration::from_millis(ms).min(Duration::from_secs(timeout_seconds))
    });
    let started = Instant::now();
    let mut callback = None;
    let mut doubled = false;
    let answered = if connector.mode == Mode::Double {
        doubled = true;
        match operation.double.as_ref().and_then(|d| d.answer(&call.input)) {
            Some(example) => {
                callback = example.callback.clone();
                match &example.error {
                    Some(name) => Err(crate::errors::ALL.into_iter().find(|n| n.as_str() == name).map_or_else(
                        || Failure::new(ErrorName::ServerError, "double-error"),
                        |n| Failure::new(n, "double"),
                    )),
                    None => Ok(Answer {
                        status: example.status,
                        bytes: example.body.to_string().len(),
                        body: example.body.clone(),
                        retry_after: None,
                    }),
                }
            }
            None => Err(Failure::new(ErrorName::Rejected, "double-has-no-answer")),
        }
    } else {
        let input = SendInput {
            connector: &connector.name,
            operation,
            input: &call.input,
            idempotency_key: &call.idempotency_key,
            request_id: id,
            timeout,
        };
        match tokio::time::timeout(timeout, deps.sender.send(&input)).await {
            Ok(result) => result,
            Err(_) => Err(Failure::new(ErrorName::Timeout, "call-timeout")),
        }
    };
    deps.store.release(&connector.name).await?;
    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let (mut update, failure_name) = classify(call, answered, &settings, elapsed, doubled);
    // R33: a 429 or 503 with Retry-After pauses the connector.
    let pause = update
        .error
        .as_ref()
        .filter(|f| matches!(f.name, ErrorName::RateLimited | ErrorName::ServerError))
        .and_then(|f| f.retry_after_seconds);
    if let Some(seconds) = pause.filter(|_| settings.honor_retry_after && !doubled) {
        deps.store
            .pause(&connector.name, call.now, seconds.min(settings.max_pause))
            .await?;
    }
    let mut requeue_after = None;
    if let Some(name) = failure_name {
        let asynchronous = call.asynchronous || connector.retry.is_async();
        let retry_after = update.error.as_ref().and_then(|f| f.retry_after_seconds);
        if asynchronous && connector.retry.retries_after(attempt, name) {
            let delay = connector.retry.delay_seconds(attempt, (deps.unit)(), retry_after);
            requeue_after = Some(delay);
            update.next_attempt_after = Some(delay);
            update.status = Status::Queued;
        } else if let Some(failure) = update
            .error
            .as_mut()
            .filter(|f| name.retryable() && f.retry_after_seconds.is_none())
        {
            failure.retry_after_seconds = Some(connector.retry.delay_seconds(attempt, (deps.unit)(), None));
        }
    }
    let outcome = Outcome {
        request_id: id,
        status: update.status,
        output: update.output.clone(),
        external_reference: update.external_reference.clone(),
        replayed: false,
        double: doubled,
        failure: update.error.clone(),
        requeue_after,
        callback,
    };
    if !deps.store.finish(id, Status::Sending, update).await? {
        // Another writer finished the request first: a callback, a cancellation. Theirs stands.
        return Ok(Outcome {
            requeue_after: None,
            ..outcome
        });
    }
    Ok(outcome)
}

fn classify(
    call: &Call<'_>,
    answered: Result<Answer, Failure>,
    settings: &Settings,
    duration_ms: u64,
    doubled: bool,
) -> (Update, Option<ErrorName>) {
    let operation = call.operation;
    let mut update = Update {
        status: Status::Failed,
        http_status: None,
        external_reference: None,
        error: None,
        response: json!({}),
        response_bytes: 0,
        duration_ms,
        output: None,
        next_attempt_after: None,
    };
    let answer = match answered {
        Ok(answer) => answer,
        Err(failure) => {
            update.status = if failure.name.leaves_unknown() {
                Status::Unknown
            } else {
                Status::Failed
            };
            let name = failure.name;
            update.error = Some(failure);
            return (update, Some(name));
        }
    };
    update.http_status = Some(answer.status);
    update.response_bytes = answer.bytes;
    update.response = record::stored_side(
        &answer.body,
        &operation.record.response,
        call.secrets,
        settings.record_max_bytes,
    );
    let failed = |update: &mut Update, failure: Failure| {
        let name = failure.name;
        update.error = Some(failure);
        (std::mem::replace(update, Update { ..update.clone() }), Some(name))
    };
    match answer.status {
        200..=299 => {
            let reference = operation
                .reference
                .as_deref()
                .and_then(|p| answer.body.pointer(p))
                .and_then(|v| match v {
                    Value::String(s) if !s.is_empty() && s.len() <= 500 => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
            if operation.awaits_callback && reference.is_none() && !doubled {
                return failed(&mut update, Failure::new(ErrorName::ServerError, "reference-missing"));
            }
            update.external_reference = reference;
            update.output = Some(answer.body);
            update.status = if operation.is_pending_kind() {
                Status::Pending
            } else {
                Status::Succeeded
            };
            (update, None)
        }
        429 => failed(
            &mut update,
            Failure::new(ErrorName::RateLimited, "vendor-rate-limited")
                .with_retry_after(answer.retry_after.unwrap_or(settings.max_pause.min(60))),
        ),
        500..=599 => {
            let mut failure = Failure::new(ErrorName::ServerError, "vendor-server-error");
            if let Some(seconds) = answer.retry_after {
                failure = failure.with_retry_after(seconds);
            }
            failed(&mut update, failure)
        }
        _ => {
            let mut failure = Failure::new(ErrorName::Rejected, "vendor-rejected");
            if let Some(code) = operation
                .error_code_path
                .as_deref()
                .and_then(|p| answer.body.pointer(p))
                .and_then(Value::as_str)
            {
                failure = failure.with_vendor_code(code);
            }
            failed(&mut update, failure)
        }
    }
}

#[cfg(test)]
mod tests;
