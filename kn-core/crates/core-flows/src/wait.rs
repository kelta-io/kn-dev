//! The wait state without I/O (spec p3/08 C2, C3, C10, C12): what [`crate::interpret::wait`]
//! answers for each wait member, and what [`crate::interpret::resumed`] passes on.

#![allow(clippy::unwrap_used)]

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::errors;
use crate::interpret::{Action, Limits, Wait, resumed, wait};

fn now() -> Timestamp {
    "2026-11-09T12:00:00Z".parse().unwrap()
}

fn limits() -> Limits {
    Limits {
        max_wait_seconds: 3600,
        ..Limits::default()
    }
}

fn error_of(action: Action) -> errors::FlowError {
    match action {
        Action::Error(error) => error,
        other => panic!("expected an error, got {other:?}"),
    }
}

/// C2: a due time at or before now ends the wait in the same job; a later one waits until it.
#[test]
fn a_due_wait_continues_in_the_same_job() {
    let raw = json!({"input": {"keep": "me"}});
    for state in [
        json!({"type": "wait", "seconds": 0, "next": "N"}),
        json!({"type": "wait", "timestamp": "2020-01-01T00:00:00Z", "next": "N"}),
        json!({"type": "wait", "timestamp": "2026-11-09T12:00:00Z", "next": "N"}),
    ] {
        assert_eq!(
            wait(&state, &raw, now(), &limits()),
            Action::Next {
                next: "N".into(),
                state: raw.clone()
            },
            "{state}"
        );
    }
    let ends = json!({"type": "wait", "seconds": 0, "end": true});
    assert_eq!(wait(&ends, &raw, now(), &limits()), Action::End { output: raw.clone() });
    let later = json!({"type": "wait", "seconds": 5, "next": "N"});
    assert_eq!(
        wait(&later, &raw, now(), &limits()),
        Action::Wait(Wait::Until(now() + SignedDuration::from_secs(5)))
    );
    let at = json!({"type": "wait", "timestampPath": "$.input.at", "next": "N"});
    let raw_at = json!({"input": {"at": "2026-11-09T13:30:00+01:00"}});
    assert_eq!(
        wait(&at, &raw_at, now(), &limits()),
        Action::Wait(Wait::Until("2026-11-09T12:30:00Z".parse().unwrap()))
    );
}

/// C3: a value read from the run state is an integer of at least 0 or a date-time with an
/// offset, never converted; the due time is at most `flows.wait.max-seconds` away; the cause
/// names the rule, never the value.
#[test]
fn values_are_never_coerced() {
    let seconds = json!({"type": "wait", "secondsPath": "$.v", "next": "N"});
    for value in [
        json!("11"),
        json!(1.5),
        json!(-1),
        json!(null),
        json!(true),
        json!(3601),
    ] {
        let error = error_of(wait(&seconds, &json!({"v": value}), now(), &limits()));
        assert_eq!(error.name, errors::WAIT_INVALID, "{value}");
        assert!(!error.cause.unwrap_or_default().contains("11"), "{value}");
    }
    let timestamp = json!({"type": "wait", "timestampPath": "$.v", "next": "N"});
    for value in [
        json!(1_762_689_600),
        json!("2026-11-09T12:00:00"),
        json!("tomorrow"),
        json!("2026-11-09T14:00:01Z"),
    ] {
        let error = error_of(wait(&timestamp, &json!({"v": value}), now(), &limits()));
        assert_eq!(error.name, errors::WAIT_INVALID, "{value}");
        assert!(!error.cause.unwrap_or_default().contains("2026"), "{value}");
    }
    // A literal over the limit saves only while the setting allowed it; the run checks again.
    let literal = json!({"type": "wait", "seconds": 3601, "next": "N"});
    assert_eq!(
        error_of(wait(&literal, &json!({}), now(), &limits())).name,
        errors::WAIT_INVALID
    );
    let at_limit = json!({"type": "wait", "seconds": 3600, "next": "N"});
    assert!(matches!(wait(&at_limit, &json!({}), now(), &limits()), Action::Wait(_)));
}

/// C3: a query that selects nothing is `States.PathNotFound`, also behind `inputPath`.
#[test]
fn a_missing_path_raises_path_not_found() {
    for state in [
        json!({"type": "wait", "secondsPath": "$.missing", "next": "N"}),
        json!({"type": "wait", "timestampPath": "$.missing", "next": "N"}),
        json!({"type": "wait", "signal": {"name": "go", "keyPath": "$.missing"}, "next": "N"}),
        json!({"type": "wait", "inputPath": "$.missing", "seconds": 1, "next": "N"}),
    ] {
        assert_eq!(
            error_of(wait(&state, &json!({}), now(), &limits())).name,
            errors::PATH_NOT_FOUND,
            "{state}"
        );
    }
}

/// C12: a key read from the run state is a string, or an integer taken as its decimal digits;
/// anything else raises `States.WaitInvalid`. A literal key is taken as written.
#[test]
fn key_path_values_are_strings_or_integers() {
    let state =
        json!({"type": "wait", "signal": {"name": "go", "keyPath": "$.item"}, "timeoutSeconds": 9, "next": "N"});
    let waits = |item: Value| wait(&state, &json!({"item": item}), now(), &limits());
    let signal = |key: &str| {
        Action::Wait(Wait::Signal {
            name: "go".into(),
            key: Some(key.into()),
            timeout_seconds: Some(9),
        })
    };
    assert_eq!(waits(json!("order-1")), signal("order-1"));
    assert_eq!(waits(json!(42)), signal("42"));
    assert_eq!(waits(json!(-7)), signal("-7"));
    for bad in [
        json!(1.5),
        json!(true),
        json!(null),
        json!({"id": 1}),
        json!(""),
        json!("x".repeat(201)),
    ] {
        assert_eq!(error_of(waits(bad.clone())).name, errors::WAIT_INVALID, "{bad}");
    }
    let literal = json!({"type": "wait", "signal": {"name": "go", "key": "a"}, "next": "N"});
    assert_eq!(
        wait(&literal, &json!({}), now(), &limits()),
        Action::Wait(Wait::Signal {
            name: "go".into(),
            key: Some("a".into()),
            timeout_seconds: None
        })
    );
    let none = json!({"type": "wait", "signal": {"name": "go"}, "next": "N"});
    assert!(matches!(
        wait(&none, &json!({}), now(), &limits()),
        Action::Wait(Wait::Signal { key: None, .. })
    ));
}

/// C10, D5: a signal wait's `resultPath` takes the payload; without one the wait passes its
/// effective input through, as a time wait does; `outputPath` applies after.
#[test]
fn a_signal_payload_lands_at_the_result_path() {
    let raw = json!({"input": {"n": 1}});
    let with_path = json!({"type": "wait", "signal": {"name": "go"}, "resultPath": "$.answer", "next": "N"});
    assert_eq!(
        resumed(&with_path, &raw, Some(json!({"ok": true})), &limits()),
        Action::Next {
            next: "N".into(),
            state: json!({"input": {"n": 1}, "answer": {"ok": true}})
        }
    );
    let null_payload = resumed(&with_path, &raw, Some(Value::Null), &limits());
    assert_eq!(
        null_payload,
        Action::Next {
            next: "N".into(),
            state: json!({"input": {"n": 1}, "answer": null})
        }
    );
    let without = json!({"type": "wait", "signal": {"name": "go"}, "inputPath": "$.input", "end": true});
    assert_eq!(
        resumed(&without, &raw, Some(json!({"ok": true})), &limits()),
        Action::End {
            output: json!({"n": 1})
        }
    );
    let output = json!({"type": "wait", "signal": {"name": "go"}, "resultPath": "$.answer", "outputPath": "$.answer", "end": true});
    assert_eq!(
        resumed(&output, &raw, Some(json!(7)), &limits()),
        Action::End { output: json!(7) }
    );
}
