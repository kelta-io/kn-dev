#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::config::{AllowedCallers, Poll};

#[derive(Default)]
struct MemStore {
    rows: Mutex<HashMap<(String, String), (Uuid, Row)>>,
    updates: Mutex<Vec<(Status, Update)>>,
    wait: Mutex<Option<u64>>,
    paused: Mutex<Vec<u64>>,
    claims: Mutex<u32>,
}

impl Store for MemStore {
    async fn claim(&self, row: NewRow) -> Result<Claim, StoreError> {
        *self.claims.lock().unwrap() += 1;
        let mut rows = self.rows.lock().unwrap();
        let key = (row.connector.clone(), row.idempotency_key.clone());
        if let Some((_, existing)) = rows.get(&key) {
            return Ok(Claim::Existing(existing.clone()));
        }
        let id = Uuid::now_v7();
        rows.insert(
            key,
            (
                id,
                Row {
                    id,
                    status: row.status,
                    input_hash: row.input_hash,
                    output: None,
                    external_reference: None,
                    error: row.error.map(|f| (f.name.as_str().to_owned(), f.cause().to_owned())),
                    key_reaches_vendor: row.key_reaches_vendor,
                    attempts: 1,
                },
            ),
        );
        Ok(Claim::Inserted(id))
    }

    async fn resume(&self, id: Uuid) -> Result<bool, StoreError> {
        let mut rows = self.rows.lock().unwrap();
        for (_, row) in rows.values_mut() {
            if row.id == id && row.status == Status::Unknown {
                row.status = Status::Sending;
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn finish(&self, id: Uuid, from: Status, update: Update) -> Result<bool, StoreError> {
        let mut rows = self.rows.lock().unwrap();
        for (_, row) in rows.values_mut() {
            if row.id == id {
                if row.status != from || !from.can_move_to(update.status) {
                    return Ok(false);
                }
                row.status = update.status;
                row.output = update.output.clone();
                row.external_reference = update.external_reference.clone();
                row.error = update
                    .error
                    .as_ref()
                    .map(|f| (f.name.as_str().to_owned(), f.cause().to_owned()));
                self.updates.lock().unwrap().push((from, update));
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn admit(&self, _: &str, _: &Limits, _: i64) -> Result<Admission, StoreError> {
        Ok(self.wait.lock().unwrap().map_or(Admission::Granted, Admission::Wait))
    }

    async fn release(&self, _: &str) -> Result<(), StoreError> {
        Ok(())
    }

    async fn pause(&self, _: &str, _: i64, seconds: u64) -> Result<(), StoreError> {
        self.paused.lock().unwrap().push(seconds);
        Ok(())
    }
}

#[derive(Default)]
struct Script {
    answers: Mutex<Vec<Result<Answer, Failure>>>,
    sent: Mutex<Vec<String>>,
    delay: Mutex<Option<Duration>>,
}

impl Sender for Script {
    async fn send(&self, input: &SendInput<'_>) -> Result<Answer, Failure> {
        self.sent.lock().unwrap().push(input.idempotency_key.to_owned());
        let delay = *self.delay.lock().unwrap();
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        self.answers.lock().unwrap().remove(0)
    }
}

fn ok(body: Value) -> Result<Answer, Failure> {
    Ok(Answer {
        status: 200,
        bytes: body.to_string().len(),
        body,
        retry_after: None,
    })
}

fn status(code: u16, body: Value, retry_after: Option<u64>) -> Result<Answer, Failure> {
    Ok(Answer {
        status: code,
        bytes: body.to_string().len(),
        body,
        retry_after,
    })
}

fn validate(schema: &Value, input: &Value) -> Result<(), String> {
    for required in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if input.get(required).is_none() {
            return Err(format!("/{required}"));
        }
    }
    Ok(())
}

fn connector() -> Connector {
    Connector {
        name: "screening".into(),
        enabled: true,
        kind: Some(crate::config::Kind::Api),
        api: Some("v".into()),
        ..Connector::default()
    }
}

fn operation() -> Operation {
    Operation {
        key: "check".into(),
        input_schema: json!({"required": ["subject"]}),
        reference: Some("/ref".into()),
        record: crate::record::Policy {
            request: vec!["/subject".into()],
            response: vec!["/ref".into()],
        },
        error_code_path: Some("/code".into()),
        idempotent: true,
        ..Operation::default()
    }
}

fn call_of<'a>(c: &'a Connector, o: &'a Operation, key: &str, input: Value) -> Call<'a> {
    Call {
        connector: c,
        operation: o,
        caller: Caller {
            kind: CallerKind::Flow,
            id: "run-1",
        },
        system_callers: &[],
        input,
        idempotency_key: key.into(),
        correlation: None,
        asynchronous: false,
        timeout_ms: None,
        now: 1000,
        secrets: &[],
    }
}

fn deps<'a>(store: &'a MemStore, sender: &'a Script) -> Deps<'a, MemStore, Script> {
    Deps {
        store,
        sender,
        validate,
        settings: Settings::default(),
        unit: || 0.0,
    }
}

/// Spec p10/16 R11: a synchronous success writes SUCCEEDED with the allowlisted exchange.
#[tokio::test]
async fn a_call_runs_in_order_and_records_the_allowlist() {
    let (store, sender) = (MemStore::default(), Script::default());
    sender
        .answers
        .lock()
        .unwrap()
        .push(ok(json!({"ref": "r-1", "secret": "x"})));
    let (c, o) = (connector(), operation());
    let out = call(
        &deps(&store, &sender),
        call_of(&c, &o, "k1", json!({"subject": "s", "ssn": "123"})),
    )
    .await
    .unwrap();
    assert_eq!(
        (out.status, out.external_reference.as_deref(), out.replayed),
        (Status::Succeeded, Some("r-1"), false)
    );
    let updates = store.updates.lock().unwrap();
    assert_eq!(updates[0].1.response, json!({"/ref": "r-1"}));
    assert_eq!(updates[0].0, Status::Sending);
}

/// R2: a disabled connector fails at once and writes a FAILED row; nothing is sent.
#[tokio::test]
async fn a_disabled_connector_fails_and_records() {
    let (store, sender) = (MemStore::default(), Script::default());
    let (mut c, o) = (connector(), operation());
    c.enabled = false;
    let out = call(&deps(&store, &sender), call_of(&c, &o, "k1", json!({"subject": "s"})))
        .await
        .unwrap();
    assert_eq!(out.status, Status::Failed);
    assert_eq!(out.failure.unwrap().name, ErrorName::Disabled);
    assert!(sender.sent.lock().unwrap().is_empty());
}

/// R11, R29: the order of checks: caller, then input; neither writes a row.
#[tokio::test]
async fn forbidden_and_invalid_input_write_no_row() {
    let (store, sender) = (MemStore::default(), Script::default());
    let (mut c, o) = (connector(), operation());
    c.allowed_callers = AllowedCallers {
        flows: false,
        ..AllowedCallers::default()
    };
    let err = call(&deps(&store, &sender), call_of(&c, &o, "k1", json!({"subject": "s"})))
        .await
        .unwrap_err();
    assert!(matches!(err, CallError::Refused(f) if f.name == ErrorName::Forbidden));
    c.allowed_callers = AllowedCallers::default();
    let err = call(&deps(&store, &sender), call_of(&c, &o, "k1", json!({"other": 1})))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CallError::Refused(f) if f.name == ErrorName::InputInvalid && f.cause() == "input-invalid:/subject")
    );
    assert_eq!(*store.claims.lock().unwrap(), 0);
}

/// R12: the same key replays the stored outcome; another input under it conflicts; one send.
#[tokio::test]
async fn the_same_key_replays_the_stored_outcome() {
    let (store, sender) = (MemStore::default(), Script::default());
    sender.answers.lock().unwrap().push(ok(json!({"ref": "r-1"})));
    let (c, o) = (connector(), operation());
    let d = deps(&store, &sender);
    call(&d, call_of(&c, &o, "k1", json!({"subject": "s"}))).await.unwrap();
    let again = call(&d, call_of(&c, &o, "k1", json!({"subject": "s"}))).await.unwrap();
    assert!(again.replayed);
    assert_eq!(again.status, Status::Succeeded);
    assert_eq!(sender.sent.lock().unwrap().len(), 1);
    let err = call(&d, call_of(&c, &o, "k1", json!({"subject": "other"})))
        .await
        .unwrap_err();
    assert!(matches!(err, CallError::Refused(f) if f.name == ErrorName::IdempotencyConflict));
}

/// R13, R12: a timeout is UNKNOWN, and a repeat re-sends with the same key.
#[tokio::test(start_paused = true)]
async fn a_timeout_is_unknown_and_resumes_with_the_same_key() {
    let (store, sender) = (MemStore::default(), Script::default());
    *sender.delay.lock().unwrap() = Some(Duration::from_secs(500));
    sender.answers.lock().unwrap().push(ok(json!({"ref": "late"})));
    let (c, o) = (connector(), operation());
    let d = deps(&store, &sender);
    let out = call(&d, call_of(&c, &o, "k1", json!({"subject": "s"}))).await.unwrap();
    assert_eq!(out.status, Status::Unknown);
    assert_eq!(out.failure.as_ref().unwrap().name, ErrorName::Timeout);
    assert!(out.failure.unwrap().retry_after_seconds.is_some());
    *sender.delay.lock().unwrap() = None;
    sender.answers.lock().unwrap().push(ok(json!({"ref": "r-2"})));
    let again = call(&d, call_of(&c, &o, "k1", json!({"subject": "s"}))).await.unwrap();
    assert_eq!((again.status, again.replayed), (Status::Succeeded, false));
    assert_eq!(*sender.sent.lock().unwrap(), ["k1", "k1"]);
}

/// R16: a vendor refusal is Rejected with only the allowlisted code; its body never reaches a cause.
#[tokio::test]
async fn error_names_are_catchable_and_carry_no_vendor_body() {
    let (store, sender) = (MemStore::default(), Script::default());
    sender.answers.lock().unwrap().push(status(
        422,
        json!({"code": "E_DOB", "message": "token=abc leaked"}),
        None,
    ));
    sender
        .answers
        .lock()
        .unwrap()
        .push(status(500, json!({"message": "boom"}), None));
    let (c, o) = (connector(), operation());
    let d = deps(&store, &sender);
    let out = call(&d, call_of(&c, &o, "a", json!({"subject": "s"}))).await.unwrap();
    let failure = out.failure.unwrap();
    assert_eq!(
        (out.status, failure.name, failure.vendor_code.as_deref()),
        (Status::Failed, ErrorName::Rejected, Some("E_DOB"))
    );
    assert!(!failure.cause().contains("token"));
    let out = call(&d, call_of(&c, &o, "b", json!({"subject": "s"}))).await.unwrap();
    assert_eq!(out.failure.unwrap().name, ErrorName::ServerError);
}

/// R33: a vendor 429 with Retry-After pauses the connector.
#[tokio::test]
async fn a_vendor_429_pauses() {
    let (store, sender) = (MemStore::default(), Script::default());
    sender.answers.lock().unwrap().push(status(429, json!({}), Some(90)));
    let (c, o) = (connector(), operation());
    let out = call(&deps(&store, &sender), call_of(&c, &o, "a", json!({"subject": "s"})))
        .await
        .unwrap();
    assert_eq!(out.failure.unwrap().retry_after_seconds, Some(90));
    assert_eq!(*store.paused.lock().unwrap(), [90]);
}

/// R31: over a limit a synchronous call is a FAILED row with the seconds to wait.
#[tokio::test]
async fn a_limit_refuses_with_retry_after() {
    let (store, sender) = (MemStore::default(), Script::default());
    *store.wait.lock().unwrap() = Some(42);
    let (c, o) = (connector(), operation());
    let out = call(&deps(&store, &sender), call_of(&c, &o, "a", json!({"subject": "s"})))
        .await
        .unwrap();
    let failure = out.failure.unwrap();
    assert_eq!(
        (out.status, failure.name, failure.retry_after_seconds),
        (Status::Failed, ErrorName::RateLimited, Some(42))
    );
    assert!(sender.sent.lock().unwrap().is_empty());
}

/// R18: an operation that awaits a callback leaves the request PENDING with its reference.
#[tokio::test]
async fn an_awaiting_operation_is_pending() {
    let (store, sender) = (MemStore::default(), Script::default());
    sender.answers.lock().unwrap().push(ok(json!({"ref": "r-9"})));
    let (c, mut o) = (connector(), operation());
    o.awaits_callback = true;
    let out = call(&deps(&store, &sender), call_of(&c, &o, "a", json!({"subject": "s"})))
        .await
        .unwrap();
    assert_eq!(
        (out.status, out.external_reference.as_deref()),
        (Status::Pending, Some("r-9"))
    );
    // No reference: nothing could match the callback.
    sender.answers.lock().unwrap().push(ok(json!({})));
    let out = call(&deps(&store, &sender), call_of(&c, &o, "b", json!({"subject": "s"})))
        .await
        .unwrap();
    assert_eq!(out.status, Status::Failed);
    o.poll = Some(Poll {
        operation: "status".into(),
        every_seconds: 5,
        max_seconds: 60,
    });
    assert!(o.is_pending_kind());
}

/// R14, R15: an asynchronous call returns QUEUED at once; its attempt retries with backoff, and a
/// vendor Retry-After overrides the backoff.
#[tokio::test]
async fn an_async_call_retries_with_backoff_and_honours_retry_after() {
    let (store, sender) = (MemStore::default(), Script::default());
    let (mut c, o) = (connector(), operation());
    c.retry.max_attempts = 3;
    c.retry.initial_seconds = 10;
    let d = deps(&store, &sender);
    let queued = call(&d, call_of(&c, &o, "a", json!({"subject": "s"}))).await.unwrap();
    assert_eq!(queued.status, Status::Queued);
    assert!(sender.sent.lock().unwrap().is_empty());
    // The job leases the row (QUEUED → SENDING), then attempts.
    store
        .rows
        .lock()
        .unwrap()
        .values_mut()
        .for_each(|(_, row)| row.status = Status::Sending);
    sender.answers.lock().unwrap().push(status(503, json!({}), Some(45)));
    let mut again = call_of(&c, &o, "a", json!({"subject": "s"}));
    again.asynchronous = true;
    let out = execute(&d, &again, queued.request_id, 1).await.unwrap();
    assert_eq!((out.status, out.requeue_after), (Status::Queued, Some(45)));
    store
        .rows
        .lock()
        .unwrap()
        .values_mut()
        .for_each(|(_, row)| row.status = Status::Sending);
    sender.answers.lock().unwrap().push(status(500, json!({}), None));
    let out = execute(&d, &again, queued.request_id, 2).await.unwrap();
    assert_eq!((out.status, out.requeue_after), (Status::Queued, Some(20)));
    store
        .rows
        .lock()
        .unwrap()
        .values_mut()
        .for_each(|(_, row)| row.status = Status::Sending);
    sender.answers.lock().unwrap().push(status(500, json!({}), None));
    let out = execute(&d, &again, queued.request_id, 3).await.unwrap();
    assert_eq!((out.status, out.requeue_after), (Status::Failed, None));
}

/// R35: a double answers from data, carries its callback, never sends, and is marked.
#[tokio::test]
async fn a_double_answers_from_data_and_never_sends() {
    let (store, sender) = (MemStore::default(), Script::default());
    let (mut c, mut o) = (connector(), operation());
    c.mode = Mode::Double;
    o.awaits_callback = true;
    o.double = Some(
        serde_json::from_value(json!({"default": {"status": 202, "body": {"ref": "d-1"},
            "callback": {"afterSeconds": 2, "status": "done", "body": {"ref": "d-1"}}}}))
        .unwrap(),
    );
    let out = call(&deps(&store, &sender), call_of(&c, &o, "a", json!({"subject": "s"})))
        .await
        .unwrap();
    assert!(out.double && sender.sent.lock().unwrap().is_empty());
    assert_eq!(
        (out.status, out.external_reference.as_deref()),
        (Status::Pending, Some("d-1"))
    );
    assert_eq!(out.callback.unwrap().after_seconds, 2);
}
