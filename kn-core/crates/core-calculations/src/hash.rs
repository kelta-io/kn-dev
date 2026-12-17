//! Canonical hashing of a subject's input document and a result document (kn-dev spec p10/06
//! R32): the SHA-256 of the RFC 8785 form, lowercase hex. A decimal is a string in the document
//! (the calculator's contract), and a float anywhere in a *result* is refused ([`floats`]), so a
//! hash never depends on how a float prints.

use kn_service::operation_plan::jcs;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// The SHA-256 of the RFC 8785 form of `value`, as 64 lowercase hex characters.
#[must_use]
pub fn of(value: &Value) -> String {
    let digest = Sha256::digest(jcs(value).as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The JSON pointer of the first number that is not an integer, `None` when every number is one.
/// A result holds no float (R32): decimals are strings.
#[must_use]
pub fn floats(value: &Value) -> Option<String> {
    fn walk(value: &Value, at: &mut String) -> bool {
        match value {
            Value::Number(n) => n.is_f64(),
            Value::Array(items) => items.iter().enumerate().any(|(i, v)| {
                let len = at.len();
                at.push_str(&format!("/{i}"));
                if walk(v, at) {
                    return true;
                }
                at.truncate(len);
                false
            }),
            Value::Object(members) => members.iter().any(|(k, v)| {
                let len = at.len();
                at.push('/');
                at.push_str(&k.replace('~', "~0").replace('/', "~1"));
                if walk(v, at) {
                    return true;
                }
                at.truncate(len);
                false
            }),
            _ => false,
        }
    }
    let mut at = String::new();
    walk(value, &mut at).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vectors() {
        let file: Value = serde_json::from_str(include_str!(
            "../../../../kn-protocol/schemas/calculations/hash-vectors.json"
        ))
        .unwrap();
        let vectors = file["vectors"].as_array().unwrap();
        assert!(vectors.len() >= 6);
        for vector in vectors {
            assert_eq!(
                of(&vector["document"]),
                vector["hash"].as_str().unwrap(),
                "{}",
                vector["name"]
            );
        }
    }

    #[test]
    fn key_order_and_spacing_do_not_matter() {
        let a: Value = serde_json::from_str(r#"{"b":1,"a":[1,2,{"d":"1.10","c":null}]}"#).unwrap();
        let b: Value = serde_json::from_str("{ \"a\" : [1, 2, {\"c\":null, \"d\":\"1.10\"}], \"b\": 1 }").unwrap();
        assert_eq!(of(&a), of(&b));
        assert_ne!(of(&json!({"d": "1.10"})), of(&json!({"d": "1.1"})));
    }

    #[test]
    fn a_float_is_found_by_its_pointer() {
        assert_eq!(
            floats(&json!({"outputs": {"s": [{"total": 1.5}]}})).as_deref(),
            Some("/outputs/s/0/total")
        );
        assert_eq!(floats(&json!({"a/b": 2.5})).as_deref(), Some("/a~1b"));
        assert_eq!(floats(&json!({"total": "1.50", "n": 3, "m": -4})), None);
    }
}
