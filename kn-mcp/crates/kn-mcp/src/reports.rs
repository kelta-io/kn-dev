//! Kn-dev spec p11/01 R47, R47a: `describe_report_format`, how a report definition is written.
//!
//! `preview_report` takes its definition as a plain object: the format would be in the model's
//! context before it does anything. This tool answers it once, when it is needed. Its text is the
//! agent doc `kn://docs/reports`, for the clients that read no resources.
//!
//! It is listed exactly when `preview_report` is, so the gate, the toolset switch and the bound on
//! operation tools are decided in one place.

use serde_json::{Value, json};

use crate::operations::Operations;
use crate::tools::{ToolResult, invalid, problems};

/// The tool's name.
pub const DESCRIBE_REPORT_FORMAT: &str = "describe_report_format";
/// The operation whose definition it describes.
pub const PREVIEW: &str = "previewReport";
/// That operation's tool.
pub const PREVIEW_REPORT: &str = "preview_report";
/// The tool that runs a saved report (kn-dev spec p11/02 R44).
pub const RUN_REPORT: &str = "run_report";
/// The format: `kn://docs/reports`.
pub const FORMAT: &str = include_str!("../../../docs/agents/reports.md");

/// Whether the caller gets the tool: they get `preview_report`.
pub fn listed(operations: &Operations) -> bool {
    operations.listed_operation(PREVIEW).is_some()
}

fn input() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {}})
}

/// `tools/list`'s entry.
pub fn tool() -> Value {
    json!({
        "name": DESCRIBE_REPORT_FORMAT,
        "title": "Describe the report format",
        "description": "How to write the definition preview_report takes: its members, worked examples, the problem codes and how to read the answer. Read it once before writing a report; it takes no arguments and reads no record.",
        "inputSchema": input(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
    })
}

/// `describe_report_format`: the same text as the structured `format` and as the text item.
pub fn call(arguments: &Value) -> ToolResult {
    if let Some((pointer, detail)) = problems(&input(), arguments).into_iter().next() {
        return invalid(&pointer, detail);
    }
    let mut result = ToolResult::ok(json!({"format": FORMAT}));
    result.text = Some(FORMAT.to_owned());
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use core_reporting::testing::sales;

    use super::*;

    /// The most bytes of the format (R47).
    const MAX_FORMAT_BYTES: usize = 16 * 1024;

    /// R47: the tool's text is the agent doc's, in both forms a client may read.
    #[test]
    fn format_is_the_doc() {
        let (_, doc) = crate::resources::FILES
            .iter()
            .find(|(file, _)| *file == "reports.md")
            .unwrap();
        let answer = call(&json!({})).to_json();
        assert_eq!(answer["structuredContent"]["format"], *doc);
        assert_eq!(answer["content"][0]["text"], *doc);
        assert_eq!(answer["isError"], false);
        assert!(call(&json!({"collection": "deals"})).is_error);
        for rule in [
            "prefer a metric",
            "say whose data it is and what was hidden",
        ] {
            assert!(doc.contains(rule), "{rule}");
        }
        assert!(doc.contains("Use `limit`") && doc.contains("pass `datasets`"));
    }

    /// R47: at most 16 KB, as it is and as JSON.
    #[test]
    fn format_fits() {
        assert!(FORMAT.len() <= MAX_FORMAT_BYTES, "{}", FORMAT.len());
        let sent = call(&json!({})).structured.to_string().len();
        assert!(sent <= MAX_FORMAT_BYTES, "{sent}");
    }

    /// R47: every problem a check can answer is named.
    #[test]
    fn format_names_every_problem() {
        for code in core_reporting::problem::codes() {
            assert!(FORMAT.contains(&format!("`{code}`")), "{code}");
        }
    }

    /// R47: six examples, each one a definition with nothing to say about it.
    #[test]
    fn examples_are_sound() {
        let world = sales(&json!({}));
        let examples: Vec<Value> = FORMAT
            .split("```json\n")
            .skip(1)
            .map(|rest| serde_json::from_str(rest.split("```").next().unwrap()).unwrap())
            .collect();
        assert_eq!(examples.len(), 6);
        for example in examples {
            let (checked, _) = world.check(&example);
            assert!(
                checked.problems.is_empty(),
                "{example}: {:?}",
                checked.problems
            );
            assert!(checked.sound.is_some(), "{example}");
            world.run(&example, &json!({})).unwrap();
        }
    }
}
