//! Compares a back end's result with what GraalVmScriptExecutor returned.

use kn_script_api::{ErrorClass, ScriptResult};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Same success flag and same output (objects compared as maps: Java returns a HashMap, so
    /// key order is not part of today's contract), or the same error message.
    Match,
    /// Both failed with the same class and the same JS error name; only the engine's message
    /// text differs (e.g. syntax-error wording).
    ErrorText,
    /// Both failed with the same class, but the message differs beyond the error name.
    ErrorMessage,
    /// Different outcome: success vs failure, different class, or a different value.
    Divergence,
}

/// Value equality as the platform would observe it after JSON serialization.
pub fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(i), Some(j)) = (x.as_i64(), y.as_i64()) {
                return i == j;
            }
            if let (Some(i), Some(j)) = (x.as_u64(), y.as_u64()) {
                return i == j;
            }
            match (x.as_f64(), y.as_f64()) {
                (Some(f), Some(g)) => f == g && f.is_sign_negative() == g.is_sign_negative(),
                _ => false,
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

fn error_name(message: &str) -> &str {
    // "Script error: TypeError: ..." -> "TypeError"
    let rest = message.strip_prefix("Script error: ").unwrap_or(message);
    rest.split(':').next().unwrap_or("").trim()
}

pub fn compare(
    oracle_success: bool,
    oracle_output: &Value,
    oracle_error: Option<&str>,
    ours: &ScriptResult,
) -> Verdict {
    match (oracle_success, ours.success) {
        (true, true) => {
            if json_eq(oracle_output, &ours.output) {
                Verdict::Match
            } else {
                Verdict::Divergence
            }
        }
        (false, false) => {
            let a = oracle_error.unwrap_or("");
            let b = ours.error_message.as_deref().unwrap_or("");
            if a == b {
                return Verdict::Match;
            }
            if ErrorClass::of(a) != ErrorClass::of(b) {
                return Verdict::Divergence;
            }
            if ErrorClass::of(a) == ErrorClass::Script && error_name(a) == error_name(b) {
                Verdict::ErrorText
            } else {
                Verdict::ErrorMessage
            }
        }
        _ => Verdict::Divergence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn objects_compare_as_maps_and_numbers_by_value() {
        assert!(json_eq(
            &json!({"a": 1, "b": [1.0E20]}),
            &json!({"b": [1e20], "a": 1})
        ));
        assert!(!json_eq(&json!(-0.0), &json!(0)));
        assert!(json_eq(&json!(5), &json!(5)));
        assert!(!json_eq(&json!("NaN"), &json!(null)));
    }

    #[test]
    fn error_name_is_the_text_before_the_first_colon() {
        assert_eq!(
            error_name("Script error: SyntaxError: script.js:1:9 Expected"),
            "SyntaxError"
        );
        assert_eq!(error_name("Script error: Error"), "Error");
    }
}
