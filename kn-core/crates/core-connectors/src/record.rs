//! What is recorded is an allowlist (spec p10/16 R17): RFC 6901 pointers into the operation's input
//! and into the parsed response. Only members at those pointers are stored; the raw exchange never.

use serde::Deserialize;
use serde_json::{Map, Value, json};

/// `400 recordClassified`.
pub const RECORD_CLASSIFIED: &str = "recordClassified";

/// The seeded `connectors.record.max-bytes`.
pub const DEFAULT_MAX_BYTES: usize = 16 * 1024;

/// An operation's `record` member plus the connector's `allowPii`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Policy {
    /// Pointers into the input.
    pub request: Vec<String>,
    /// Pointers into the parsed response.
    pub response: Vec<String>,
}

/// The classification of a schema member (`x-kn-classification`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// No classification.
    Plain,
    /// Personal data.
    Pii,
    /// A sensitive member.
    Sensitive,
    /// A secret.
    Secret,
}

fn class_of(schema: &Value) -> Class {
    match schema.get("x-kn-classification").and_then(Value::as_str) {
        Some("secret") => Class::Secret,
        Some("sensitive") => Class::Sensitive,
        Some("pii") => Class::Pii,
        _ => Class::Plain,
    }
}

/// Whether `pointer` is an RFC 6901 pointer (`""` is the whole document and refused here: the
/// allowlist names members).
pub fn pointer_ok(pointer: &str) -> bool {
    pointer.starts_with('/')
        && pointer.len() <= 200
        && pointer.split('/').skip(1).all(|token| {
            let mut bytes = token.bytes().peekable();
            while let Some(b) = bytes.next() {
                if b == b'~' && !matches!(bytes.next(), Some(b'0' | b'1')) {
                    return false;
                }
            }
            true
        })
}

fn unescape(token: &str) -> String {
    token.replace("~1", "/").replace("~0", "~")
}

/// R17 on save: refuses a pointer that reaches a member (or one below a classified ancestor) whose
/// schema is `secret` or `sensitive`, and a `pii` one unless `allow_pii`. Returns the first bad
/// pointer and why (`pointer`, `recordClassified`).
pub fn check_pointers<'a>(
    schema: &Value,
    pointers: &'a [String],
    allow_pii: bool,
) -> Result<(), (&'a str, &'static str)> {
    for pointer in pointers {
        if !pointer_ok(pointer) {
            return Err((pointer, "pattern"));
        }
        let mut node = Some(schema);
        let mut worst = class_of(schema);
        for token in pointer.split('/').skip(1) {
            let token = unescape(token);
            node = node.and_then(|n| {
                n.get("properties")
                    .and_then(|p| p.get(&token))
                    .or_else(|| n.get("items").filter(|_| token.bytes().all(|b| b.is_ascii_digit())))
            });
            if let Some(n) = node {
                worst = worst.max_by(class_of(n));
            }
        }
        match worst {
            Class::Secret | Class::Sensitive => return Err((pointer, RECORD_CLASSIFIED)),
            Class::Pii if !allow_pii => return Err((pointer, RECORD_CLASSIFIED)),
            _ => {}
        }
    }
    Ok(())
}

trait Worst {
    fn max_by(self, other: Self) -> Self;
}

impl Worst for Class {
    fn max_by(self, other: Self) -> Self {
        let rank = |c: Class| match c {
            Class::Plain => 0,
            Class::Pii => 1,
            Class::Sensitive => 2,
            Class::Secret => 3,
        };
        if rank(other) > rank(self) { other } else { self }
    }
}

/// The members of `document` at `pointers`, as `{pointer: value}`. A missing member is left out.
pub fn select(document: &Value, pointers: &[String]) -> Map<String, Value> {
    let mut kept = Map::new();
    for pointer in pointers {
        if let Some(value) = document.pointer(pointer) {
            kept.insert(pointer.clone(), value.clone());
        }
    }
    kept
}

/// The replacement for a secret in stored text.
pub const REDACTED: &str = "[redacted]";

fn scrub(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(text) => {
            for secret in secrets.iter().filter(|s| !s.is_empty()) {
                if text.contains(secret.as_str()) {
                    *text = text.replace(secret.as_str(), REDACTED);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| scrub(v, secrets)),
        Value::Object(map) => map.values_mut().for_each(|v| scrub(v, secrets)),
        _ => {}
    }
}

/// One stored side: the allowlisted members, every injected secret (in every encoding) replaced,
/// and at most `max_bytes` serialized; over it, `{"truncated": true, "bytes": n}`.
pub fn stored_side(document: &Value, pointers: &[String], secrets: &[String], max_bytes: usize) -> Value {
    let mut value = Value::Object(select(document, pointers));
    scrub(&mut value, secrets);
    let bytes = value.to_string().len();
    if bytes > max_bytes {
        json!({"truncated": true, "bytes": bytes})
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({"type": "object", "properties": {
            "subject": {"type": "object", "properties": {
                "name": {"type": "string", "x-kn-classification": "pii"},
                "ssn": {"type": "string", "x-kn-classification": "secret"},
                "reference": {"type": "string"}}},
            "notes": {"type": "string", "x-kn-classification": "sensitive"},
            "lines": {"type": "array", "items": {"type": "object", "properties": {"amount": {"type": "number"}}}}}})
    }

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Spec p10/16 R17: only the listed members are stored; a missing one is absent.
    #[test]
    fn allowlist_only() {
        let doc = json!({"subject": {"name": "A", "reference": "r-1"}, "token": "t", "lines": [{"amount": 3}]});
        let kept = stored_side(
            &doc,
            &list(&["/subject/reference", "/lines/0/amount", "/nope"]),
            &[],
            1024,
        );
        assert_eq!(kept, json!({"/subject/reference": "r-1", "/lines/0/amount": 3}));
        assert_eq!(stored_side(&doc, &[], &[], 1024), json!({}));
        assert!(check_pointers(&schema(), &list(&["/subject/reference", "/lines/0/amount"]), false).is_ok());
    }

    /// R17: a secret or sensitive member is refused on save, below a classified parent too.
    #[test]
    fn classified_members_are_refused() {
        for pointer in ["/subject/ssn", "/notes", "/subject/ssn/x"] {
            assert_eq!(
                check_pointers(&schema(), &list(&[pointer]), true).unwrap_err().1,
                RECORD_CLASSIFIED
            );
        }
        assert_eq!(
            check_pointers(&schema(), &list(&["bad"]), true).unwrap_err().1,
            "pattern"
        );
    }

    /// R17: a `pii` member needs `allowPii`.
    #[test]
    fn pii_needs_allow_pii() {
        let pointers = list(&["/subject/name"]);
        assert_eq!(
            check_pointers(&schema(), &pointers, false).unwrap_err().1,
            RECORD_CLASSIFIED
        );
        assert!(check_pointers(&schema(), &pointers, true).is_ok());
    }

    /// R17: an injected secret is replaced in every stored string; a side over the cap is a stub.
    #[test]
    fn truncation_and_redaction() {
        let doc = json!({"a": "Bearer s3cret-value ok", "b": "x".repeat(100)});
        let kept = stored_side(&doc, &list(&["/a"]), &["s3cret-value".to_owned()], 1024);
        assert_eq!(kept, json!({"/a": "Bearer [redacted] ok"}));
        let cut = stored_side(&doc, &list(&["/b"]), &[], 50);
        assert_eq!(cut["truncated"], json!(true));
        assert!(cut["bytes"].as_u64().is_some_and(|n| n > 50));
        assert!(pointer_ok("/a~0b/c~1d") && !pointer_ok("/a~2") && !pointer_ok(""));
    }
}
