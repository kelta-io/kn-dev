//! The test double (spec p10/16 R35): an operation's own `double` data answers when the connector's
//! mode is `double`; nothing leaves the platform.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One `when` clause: the input member at `pointer` equals `equals`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    /// An RFC 6901 pointer into the input.
    pub pointer: String,
    /// The value it must equal.
    pub equals: Value,
}

/// The inbound event the double delivers to itself after a delay.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Callback {
    /// Seconds after the call.
    pub after_seconds: u64,
    /// The vendor status value (mapped by `statusMap` like a real one).
    pub status: String,
    /// The body.
    #[serde(default)]
    pub body: Value,
    /// The delivery id; generated from the request id when absent.
    #[serde(default)]
    pub delivery_id: Option<String>,
}

/// One answer.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Example {
    /// All must hold; none: always.
    #[serde(default)]
    pub when: Vec<When>,
    /// The HTTP-like status of the answer.
    pub status: u16,
    /// The answer's body.
    #[serde(default)]
    pub body: Value,
    /// An error name instead of an answer (`Connector.Timeout`...).
    #[serde(default)]
    pub error: Option<String>,
    /// A later callback.
    #[serde(default)]
    pub callback: Option<Callback>,
}

/// An operation's `double`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Double {
    /// Matched in order.
    #[serde(default)]
    pub examples: Vec<Example>,
    /// The answer when none matches.
    #[serde(default)]
    pub default: Option<Example>,
}

impl Double {
    /// The first example whose clauses all hold for `input`, else the default.
    pub fn answer(&self, input: &Value) -> Option<&Example> {
        self.examples
            .iter()
            .find(|example| {
                example
                    .when
                    .iter()
                    .all(|w| input.pointer(&w.pointer).is_some_and(|v| v == &w.equals))
            })
            .or(self.default.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Spec p10/16 R35: matched in order, the default last, a callback carried as data.
    #[test]
    fn a_double_answers_from_data() {
        let double: Double = serde_json::from_value(json!({
            "examples": [
                {"when": [{"pointer": "/kind", "equals": "bad"}], "status": 422, "body": {"code": "E1"}},
                {"when": [{"pointer": "/kind", "equals": "ok"}], "status": 202, "body": {"ref": "r1"},
                 "callback": {"afterSeconds": 3, "status": "done", "body": {"ref": "r1"}}}],
            "default": {"status": 200, "body": {}}}))
        .unwrap();
        assert_eq!(double.answer(&json!({"kind": "bad"})).map(|e| e.status), Some(422));
        let ok = double.answer(&json!({"kind": "ok"})).unwrap();
        assert_eq!(ok.callback.as_ref().map(|c| c.after_seconds), Some(3));
        assert_eq!(double.answer(&json!({"kind": "?"})).map(|e| e.status), Some(200));
        let none: Double = serde_json::from_value(json!({})).unwrap();
        assert!(none.answer(&json!({})).is_none());
    }
}
