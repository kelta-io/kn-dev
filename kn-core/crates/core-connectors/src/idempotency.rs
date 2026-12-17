//! Idempotency (spec p10/16 R12): the key, the canonical input hash and what a repeat does.

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::status::Status;

/// Whether `key` is `^[A-Za-z0-9_.:-]{1,200}$`.
pub fn key_ok(key: &str) -> bool {
    (1..=200).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The SHA-256 (hex) of the input's canonical form: object keys sorted, no spaces.
pub fn input_hash(input: &Value) -> String {
    let mut text = String::new();
    canonical(input, &mut text);
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What the claim found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stored<'a> {
    /// The stored row's status.
    pub status: Status,
    /// Its input hash.
    pub input_hash: &'a str,
    /// Whether the operation sends the key to the vendor (`idempotencyHeader` not `null`).
    pub key_reaches_vendor: bool,
}

/// What a repeat does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// No row: a new call.
    New,
    /// A definite stored outcome: return it, `replayed: true`.
    Replay,
    /// The stored row is `UNKNOWN` and the key reaches the vendor: send again with the same key.
    Resume,
    /// `UNKNOWN`, but the vendor has no key header: do not send; the status stays until a callback or poll.
    Hold,
    /// Another call with this key is still in flight or queued: return its row as it is.
    InFlight,
    /// The key was used with another input: `409 IDEMPOTENCY_KEY_REUSED`.
    Conflict,
}

/// R12.
pub fn decide(stored: Option<Stored<'_>>, new_hash: &str) -> Decision {
    let Some(stored) = stored else { return Decision::New };
    if stored.input_hash != new_hash {
        return Decision::Conflict;
    }
    match stored.status {
        Status::Unknown if stored.key_reaches_vendor => Decision::Resume,
        Status::Unknown => Decision::Hold,
        Status::Queued | Status::Sending | Status::Pending => Decision::InFlight,
        Status::Succeeded | Status::Failed | Status::Expired | Status::Cancelled => Decision::Replay,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// R12: the key's grammar.
    #[test]
    fn keys() {
        assert!(key_ok("run-1:call_2.a"));
        assert!(!key_ok("") && !key_ok("a b") && !key_ok(&"a".repeat(201)));
    }

    /// R12: the hash ignores key order and space, not values.
    #[test]
    fn hash_is_canonical() {
        assert_eq!(
            input_hash(&json!({"a": 1, "b": [1, 2]})),
            input_hash(&json!({"b": [1, 2], "a": 1}))
        );
        assert_ne!(input_hash(&json!({"a": 1})), input_hash(&json!({"a": 2})));
        assert_ne!(input_hash(&json!({"a": [1, 2]})), input_hash(&json!({"a": [2, 1]})));
    }

    /// R12: replay, resume, hold, in flight, conflict.
    #[test]
    fn the_same_key_replays_resumes_or_conflicts() {
        let row = |status, reaches| Stored {
            status,
            input_hash: "h",
            key_reaches_vendor: reaches,
        };
        assert_eq!(decide(None, "h"), Decision::New);
        assert_eq!(decide(Some(row(Status::Succeeded, true)), "h"), Decision::Replay);
        assert_eq!(decide(Some(row(Status::Failed, true)), "h"), Decision::Replay);
        assert_eq!(decide(Some(row(Status::Unknown, true)), "h"), Decision::Resume);
        assert_eq!(decide(Some(row(Status::Unknown, false)), "h"), Decision::Hold);
        assert_eq!(decide(Some(row(Status::Pending, true)), "h"), Decision::InFlight);
        assert_eq!(decide(Some(row(Status::Succeeded, true)), "other"), Decision::Conflict);
    }
}
