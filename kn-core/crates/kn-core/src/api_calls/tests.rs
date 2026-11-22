//! The api tool's pure rules (kn-dev spec p6/10 §6 → Internal).

#![allow(clippy::unwrap_used)]

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use kn_config::Secret;
use serde_json::{Value, json};
use uuid::Uuid;

use super::redact::{Injected, REDACTED};
use super::response::AcceptStatus;
use super::*;

/// C11: an unaccepted status names its error, with the status as the cause.
#[test]
fn status_to_error_name() {
    for (status, name) in [
        (400, "Api.ClientError"),
        (404, "Api.ClientError"),
        (429, "Api.RateLimited"),
        (499, "Api.ClientError"),
        (500, "Api.ServerError"),
        (503, "Api.ServerError"),
        (101, "Api.UnexpectedStatus"),
        (302, "Api.UnexpectedStatus"),
        (304, "Api.UnexpectedStatus"),
    ] {
        let failure = status_failure(status);
        assert_eq!(failure.error.name(), name, "{status}");
        assert_eq!(failure.cause.to_value(), json!(status));
    }
    let default = [AcceptStatus::Class(2)];
    assert_eq!(check_status(200, &default), Ok(()));
    assert_eq!(check_status(404, &default).unwrap_err().error, ApiError::ClientError);
    assert_eq!(
        check_status(404, &[AcceptStatus::Class(2), AcceptStatus::Code(404)]),
        Ok(())
    );
    let names: Vec<&str> = ApiError::ALL.iter().map(|e| e.name()).collect();
    assert_eq!(names.len(), 10);
    assert!(names.iter().all(|n| n.starts_with("Api.")));
    assert!(ApiError::ServerError.is_definite_answer() && !ApiError::Unreachable.is_definite_answer());
}

/// C11: only an idempotent row retries by default.
#[test]
fn default_retry_only_when_idempotent() {
    assert_eq!(default_retry(false), None);
    assert_eq!(
        default_retry(true),
        Some(json!([{
            "errorEquals": ["Api.ServerError", "Api.RateLimited", "Api.Unreachable", "States.Timeout"],
            "maxRetries": 2, "intervalSeconds": 2, "backoffRate": 2
        }]))
    );
    for (method, flag, expected) in [
        ("GET", false, true),
        ("HEAD", false, true),
        ("PUT", false, true),
        ("DELETE", false, true),
        ("POST", false, false),
        ("PATCH", false, false),
        ("POST", true, true),
        ("PATCH", true, true),
    ] {
        assert_eq!(idempotent(method, flag), expected, "{method} {flag}");
    }
}

/// C11: a cause is a status code or a fixed lower-case reason, never request or answer data.
#[test]
fn cause_never_holds_url_or_body() {
    let reasons = [
        Reason::Missing,
        Reason::Inactive,
        Reason::NoSecret,
        Reason::WrongType,
        Reason::BindingMismatch,
        Reason::CannotOpen,
        Reason::NoAddress,
        Reason::Connect,
        Reason::Tls,
        Reason::NotApproved,
        Reason::Blocked,
        Reason::ContentEncoding,
        Reason::MediaType,
        Reason::NotUtf8,
        Reason::NotJson,
        Reason::HeaderValue,
        Reason::TooLarge,
        Reason::Budget,
    ];
    for reason in reasons {
        let cause = Failure::reason(ApiError::InvalidResponse, reason).cause.to_value();
        let text = cause.as_str().unwrap();
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "{text}"
        );
        assert!(!text.contains("http") && !text.contains('/') && !text.contains('?'));
    }
    assert!(status_failure(503).cause.to_value().is_u64());
    // A parameter refusal names a fixed reason, not the value that caused it.
    let refused = request::build_url(
        "https://api.example.test",
        "/a/{id}",
        &serde_json::Map::from_iter([("id".to_owned(), json!(".."))]),
    )
    .unwrap_err();
    assert!(!refused.0.contains(".."));
}

const KEY: &str = "k3y-S3cret/+=value";
const TOKEN: &str = "t0ken.With+Slash/";
const PASSWORD: &str = "pa ss&w0rd\"q";

fn secret(value: &str) -> Secret<String> {
    Secret::new(value.to_owned())
}

/// R3, C12: the key, the prefixed key, the bearer token, the password and the Basic token are
/// redacted in body strings, keys and kept headers.
#[test]
fn every_injected_value_is_redacted() {
    let key = Injected::api_key(&secret(KEY), Some("Token "));
    let body =
        json!({"echo": {"query": {"api_key": KEY}, "headers": {"x-key": format!("Token {KEY}")}}, "list": [KEY]});
    let redacted = key.redact_value(body);
    let text = redacted.to_string();
    assert!(!text.contains(KEY), "{text}");
    assert_eq!(redacted["list"][0], json!(REDACTED));
    assert_eq!(redacted["echo"]["headers"]["x-key"], json!(REDACTED));

    let bearer = Injected::bearer(&secret(TOKEN));
    let redacted = bearer.redact_value(json!({"authorization": format!("Bearer {TOKEN}"), "t": TOKEN}));
    assert_eq!(redacted, json!({"authorization": REDACTED, "t": REDACTED}));

    let basic = Injected::basic("alice", &secret(PASSWORD));
    let token = STANDARD.encode(format!("alice:{PASSWORD}"));
    let redacted = basic.redact_value(json!({"authorization": format!("Basic {token}"), "raw": token, "p": PASSWORD}));
    assert_eq!(
        redacted,
        json!({"authorization": REDACTED, "raw": REDACTED, "p": REDACTED})
    );
    assert_eq!(
        Injected::basic_header("alice", &secret(PASSWORD)).expose(),
        &format!("Basic {token}")
    );

    let headers = serde_json::Map::from_iter([("x-echo".to_owned(), json!(format!("v={KEY}")))]);
    assert_eq!(key.redact_headers(headers)["x-echo"], json!(format!("v={REDACTED}")));
    assert_eq!(
        key.redact_str(&format!("before {KEY} after")),
        format!("before {REDACTED} after")
    );
    assert!(!format!("{key:?}").contains(KEY));
}

/// C12: escaped, percent-encoded (upper and lower hex, form) and base64 echoes are redacted.
#[test]
fn redaction_covers_escaped_percent_and_base64_forms() {
    let injected = Injected::basic("alice", &secret(PASSWORD));
    let json_escaped = serde_json::to_string(PASSWORD).unwrap();
    let json_escaped = &json_escaped[1..json_escaped.len() - 1];
    let percent_upper = "pa%20ss%26w0rd%22q";
    let percent_lower = "pa%20ss%26w0rd%22q".to_lowercase();
    let form: String = url::form_urlencoded::byte_serialize(PASSWORD.as_bytes()).collect();
    let b64 = STANDARD.encode(PASSWORD);
    let b64_url = URL_SAFE_NO_PAD.encode(PASSWORD);
    for echoed in [json_escaped, percent_upper, &percent_lower, &form, &b64, &b64_url] {
        let text = format!("got <{echoed}>");
        assert_eq!(injected.redact_str(&text), format!("got <{REDACTED}>"), "{echoed}");
    }
    // A JSON text body that holds the escaped form (an echo of the request as text).
    let text = format!("{{\"p\":\"{json_escaped}\"}}");
    assert!(!injected.redact_value(Value::String(text)).to_string().contains("w0rd"));
}

/// C12: object keys are redacted too.
#[test]
fn keys_are_redacted() {
    let injected = Injected::api_key(&secret(KEY), None);
    let redacted = injected.redact_value(json!({ KEY: 1, "nested": [{ format!("x-{KEY}"): true }] }));
    assert_eq!(
        redacted,
        json!({ REDACTED: 1, "nested": [{ format!("x-{REDACTED}"): true }] })
    );
}

/// C12: the basic-auth username alone is kept.
#[test]
fn the_username_alone_is_kept() {
    let injected = Injected::basic("admin", &secret(PASSWORD));
    assert_eq!(
        injected.redact_value(json!({"user": "admin", "note": "admin logged in"})),
        json!({"user": "admin", "note": "admin logged in"})
    );
}

/// C8: the task's timeout, else the operation's, else the API's, else the setting.
#[test]
fn timeout_order_task_operation_api_setting() {
    assert_eq!(timeout_seconds(Some(5), Some(10), Some(20), 30, 120), 5);
    assert_eq!(timeout_seconds(None, Some(10), Some(20), 30, 120), 10);
    assert_eq!(timeout_seconds(None, None, Some(20), 30, 120), 20);
    assert_eq!(timeout_seconds(None, None, None, 30, 120), 30);
}

/// C8: a call clamps to the current `apis.call.max-timeout-seconds`, so lowering it applies at
/// once.
#[test]
fn timeout_is_clamped_to_the_current_max() {
    assert_eq!(timeout_seconds(Some(100), None, None, 30, 120), 100);
    assert_eq!(timeout_seconds(Some(100), None, None, 30, 60), 60);
    assert_eq!(timeout_seconds(None, None, None, 90, 60), 60);
    assert_eq!(timeout_seconds(Some(0), None, None, 30, 60), 1);
}

fn visit() -> Uuid {
    Uuid::from_u128(0x0192_0000_0000_7000_8000_0000_0000_0001)
}

/// C9: the first attempt sends the call id, and a retry after no answer keeps it.
#[test]
fn idempotency_key_is_kept_after_a_lost_answer() {
    let first = key_attempt(0, 1, false);
    assert_eq!(idempotency_key(visit(), first), visit());
    // Attempt 2 after a timeout or Unreachable: the API may have done it, same key.
    let second = key_attempt(first, 2, ApiError::Unreachable.is_definite_answer());
    assert_eq!(idempotency_key(visit(), second), visit());
    // A crash resume repeats its attempt, so its key.
    assert_eq!(idempotency_key(visit(), second), idempotency_key(visit(), second));
}

/// C9: a retry after a definite answer takes the UUIDv5 of the call id and the attempt, and a
/// lost answer after that keeps the new key.
#[test]
fn a_retry_after_a_definite_answer_takes_a_new_key() {
    let first = key_attempt(0, 1, false);
    let second = key_attempt(first, 2, ApiError::ServerError.is_definite_answer());
    let key2 = idempotency_key(visit(), second);
    assert_ne!(key2, visit());
    assert_eq!(key2, Uuid::new_v5(&visit(), b"attempt:2"));
    let third = key_attempt(second, 3, ApiError::RateLimited.is_definite_answer());
    let key3 = idempotency_key(visit(), third);
    assert_ne!(key3, key2);
    let fourth = key_attempt(third, 4, false);
    assert_eq!(idempotency_key(visit(), fourth), key3);
    // Another visit has other keys.
    assert_ne!(idempotency_key(Uuid::from_u128(7), 1), visit());
}

/// C9: a GET sends no key; POST and PATCH do, and so does any operation that sets
/// `idempotencyKey: true`.
#[test]
fn get_sends_no_key() {
    assert!(!sends_key("GET", false));
    assert!(!sends_key("HEAD", false));
    assert!(!sends_key("PUT", false));
    assert!(!sends_key("DELETE", false));
    assert!(sends_key("POST", false));
    assert!(sends_key("PATCH", false));
    assert!(sends_key("GET", true));
}

// --- Through the core process (bodies in `authz_it::apis::bodies`) ---

mod process {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::apis::bodies;

    macro_rules! through_the_process {
        ($($name:ident),* $(,)?) => {$(
            #[sqlx::test(migrations = false)]
            async fn $name(pool: PgPoolOptions, connect: PgConnectOptions) {
                bodies::$name(pool, connect).await;
            }
        )*};
    }

    through_the_process!(
        private_addresses_stay_blocked_under_an_approved_host,
        net_egress_allowed_hosts_do_not_open_api_calls,
        the_host_is_checked_again_at_call_time,
        credential_is_read_per_call_and_dropped,
        outer_timer_fires_when_egress_hangs,
        the_url_is_in_no_log_span_or_error,
        over_budget_defers_without_an_attempt,
        too_many_deferrals_fail_budget_exceeded,
        a_deferral_spends_no_job_attempt,
        a_crash_resume_sends_the_same_key,
    );
}
