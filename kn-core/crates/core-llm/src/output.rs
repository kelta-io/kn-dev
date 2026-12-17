//! Structured output (R13): the answer's text is one JSON value, checked against the prompt's
//! output schema. A failure names the first pointer and constraint code, never a value.

use core_catalogs::json_schema::validate;
use serde_json::Value;

/// Why an answer is not valid. `cause` carries a pointer and a code only.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{cause}")]
pub struct Invalid {
    /// `<pointer> <code>`, for `Llm.OutputInvalid`'s `cause`.
    pub cause: String,
    /// Every failing constraint code in order (the repair message names these, no values).
    pub codes: Vec<String>,
}

/// Parse `text` as exactly one JSON value (a fenced block is not unwrapped) and check it.
pub fn check(text: &str, schema: &Value, backtrack_limit: usize) -> Result<Value, Invalid> {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return Err(Invalid {
            cause: "/ json".to_owned(),
            codes: vec!["/ json".to_owned()],
        });
    };
    let violations = validate(schema, &value, backtrack_limit);
    match violations.first() {
        None => Ok(value),
        Some(first) => Err(Invalid {
            cause: format!("{} {}", pointer(&first.path), first.code),
            codes: violations
                .iter()
                .map(|v| format!("{} {}", pointer(&v.path), v.code))
                .collect(),
        }),
    }
}

fn pointer(path: &str) -> &str {
    if path.is_empty() { "/" } else { path }
}

/// The repair attempt's final user message (R13): the constraint codes, no values.
#[must_use]
pub fn repair_message(codes: &[String]) -> String {
    format!(
        "The previous answer did not match the required output schema. Failing constraints: {}. \
         Answer again with one JSON value that matches the schema, and nothing else.",
        codes.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn schema_vectors() {
        let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["n"]});
        assert_eq!(check(r#"{"n": 3}"#, &schema, 1000).unwrap(), json!({"n": 3}));
        let bad = check(r#"{"n": "secret"}"#, &schema, 1000).unwrap_err();
        assert_eq!(bad.cause, "/n type");
        assert!(!bad.cause.contains("secret"));
        assert_eq!(check("{}", &schema, 1000).unwrap_err().codes, ["/n required"]);
        assert_eq!(
            check("```json\n{\"n\":1}\n```", &schema, 1000).unwrap_err().cause,
            "/ json"
        );
        assert!(repair_message(&bad.codes).contains("/n type"));
    }
}
