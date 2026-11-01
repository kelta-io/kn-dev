//! The tenant-script contract both back ends implement: the request/result shapes of today's
//! `ScriptExecutor` SPI (`ScriptExecutionRequest` / `ScriptExecutionResult`), the error classes
//! `GraalVmScriptExecutor` returns, and the runner protocol shared with `runner/core.js`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `kelta.script.timeout-seconds` default (`FlowConfig.scriptExecutor`).
pub const DEFAULT_TIMEOUT_SECONDS: u32 = 30;

/// The runner core shared by the javy engine and the rquickjs fallback.
pub const RUNNER_CORE_JS: &str = include_str!("../../../runner/core.js");

/// Same fields as `ScriptExecutor.ScriptExecutionRequest`.
#[derive(Debug, Clone, Default)]
pub struct ScriptRequest {
    pub source: Option<String>,
    /// Plain JSON. JDBC-typed values are converted by the caller before they get here:
    /// numbers for NUMBER/CURRENCY/PERCENT, strings for DATE/UUID/text, and ISO-8601 strings
    /// for DATETIME, whose JSON Pointers are listed in `date_paths`.
    pub bindings: Option<Map<String, Value>>,
    /// 0 = use the executor's default.
    pub timeout_seconds: u32,
    /// JSON Pointers (RFC 6901) into `bindings` whose ISO-8601 strings the runner turns into
    /// JS `Date` objects, as GraalVM shows a `java.time.Instant` today (e.g. "/record/createdAt").
    pub date_paths: Vec<String>,
}

/// Same fields as `ScriptExecutor.ScriptExecutionResult`, plus captured console output.
#[derive(Debug, Clone, Serialize)]
pub struct ScriptResult {
    pub success: bool,
    /// `{"result": <value>}` on success, `{}` on failure (as today).
    pub output: Value,
    pub error_message: Option<String>,
    pub execution_time_ms: u64,
    /// console.* / print output. Today it goes to a null stream; here it is kept (capped) so a
    /// host can expose it as execution logs.
    pub logs: String,
}

impl ScriptResult {
    pub fn success(result: Value, elapsed_ms: u64, logs: String) -> Self {
        let mut output = Map::new();
        output.insert("result".to_owned(), result);
        Self {
            success: true,
            output: Value::Object(output),
            error_message: None,
            execution_time_ms: elapsed_ms,
            logs,
        }
    }

    pub fn failure(message: String, elapsed_ms: u64, logs: String) -> Self {
        Self {
            success: false,
            output: Value::Object(Map::new()),
            error_message: Some(message),
            execution_time_ms: elapsed_ms,
            logs,
        }
    }
}

/// The failure classes `GraalVmScriptExecutor.execute` can return, keyed by message prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorClass {
    /// "Script source is required"
    SourceRequired,
    /// "Script error: <PolyglotException message>" (guest exception, syntax error, guest OOM)
    Script,
    /// "Script execution timed out after N seconds"
    Timeout,
    /// "Execution error: <Throwable message>" (host-side failure)
    Execution,
    /// anything else (should not happen)
    Other,
}

impl ErrorClass {
    pub fn of(message: &str) -> Self {
        if message == messages::SOURCE_REQUIRED {
            Self::SourceRequired
        } else if message.starts_with(messages::SCRIPT_ERROR) {
            Self::Script
        } else if message.starts_with("Script execution timed out after ") {
            Self::Timeout
        } else if message.starts_with(messages::EXECUTION_ERROR) {
            Self::Execution
        } else {
            Self::Other
        }
    }
}

pub mod messages {
    pub const SOURCE_REQUIRED: &str = "Script source is required";
    pub const SCRIPT_ERROR: &str = "Script error: ";
    pub const EXECUTION_ERROR: &str = "Execution error: ";
    /// What GraalJS reports for a stack overflow; a Wasm call-stack trap is reported the same.
    pub const STACK_OVERFLOW: &str = "RangeError: Maximum call stack size exceeded";

    pub fn timed_out(timeout_seconds: u32) -> String {
        format!("Script execution timed out after {timeout_seconds} seconds")
    }

    /// Today a memory bomb exhausts the shared JVM heap and surfaces as
    /// "Script error: Java heap space". The sandbox reports its own cap in the same class.
    pub fn memory_limit(limit_bytes: usize) -> String {
        format!(
            "{SCRIPT_ERROR}memory limit exceeded ({} MiB)",
            limit_bytes / (1024 * 1024)
        )
    }
}

/// `request.scriptSource() == null || request.scriptSource().isBlank()`.
pub fn source_is_blank(source: Option<&str>) -> bool {
    // Java's String.isBlank: every char is Character.isWhitespace. Rust's char::is_whitespace is
    // the Unicode White_Space set; the two differ only for U+00A0, U+2007, U+202F (not Java
    // whitespace) and U+001C..U+001F (Java whitespace).
    match source {
        None => true,
        Some(s) => s.chars().all(|c| {
            matches!(c, '\u{1c}'..='\u{1f}')
                || (c.is_whitespace()
                    && !matches!(c, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}'))
        }),
    }
}

pub fn effective_timeout(request: &ScriptRequest, default_seconds: u32) -> u32 {
    if request.timeout_seconds > 0 {
        request.timeout_seconds
    } else {
        default_seconds
    }
}

/// The JSON the runner reads.
pub fn runner_request_json(request: &ScriptRequest) -> String {
    let mut m = Map::new();
    m.insert(
        "source".to_owned(),
        Value::String(request.source.clone().unwrap_or_default()),
    );
    m.insert(
        "bindings".to_owned(),
        Value::Object(request.bindings.clone().unwrap_or_default()),
    );
    // Math.random seed. QuickJS seeds its generator from the clock when an instance starts, so
    // instances that start in the same tick (from one shared snapshot) would repeat each
    // other's sequence; the runner reseeds from the host's OS random source instead.
    let mut seed = [0u8; 16];
    if getrandom::fill(&mut seed).is_ok() {
        let words: Vec<Value> = seed
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| Value::from(u32::from_le_bytes(*c)))
            .collect();
        m.insert("seed".to_owned(), Value::Array(words));
    }
    if !request.date_paths.is_empty() {
        m.insert(
            "datePaths".to_owned(),
            Value::Array(
                request
                    .date_paths
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }
    Value::Object(m).to_string()
}

/// What the runner wrote back.
#[derive(Debug, Clone, PartialEq)]
pub enum RunnerOutcome {
    Ok(Value),
    ScriptError(String),
    ExecutionError(String),
}

#[derive(Debug, thiserror::Error)]
#[error("runner response is not valid: {0}")]
pub struct BadResponse(pub String);

#[derive(Deserialize)]
struct RawResponse {
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

/// Maximum nesting the runner serializes (`MAX_DEPTH` in `runner/core.js`); deeper results are
/// rejected in the guest, so the host parser may lift serde_json's 128-level default safely.
pub const MAX_RESULT_DEPTH: usize = 1000;

/// Parses JSON without serde_json's 128-level recursion cap (results nest up to
/// [`MAX_RESULT_DEPTH`]; GraalVM converts a 200-deep object without complaint).
pub fn from_str_deep<T: serde::de::DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let v = T::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}

pub fn parse_runner_response(text: &str) -> Result<RunnerOutcome, BadResponse> {
    let raw: RawResponse =
        from_str_deep(text).map_err(|e| BadResponse(format!("{e}: {text:.200}")))?;
    if raw.ok {
        return Ok(RunnerOutcome::Ok(raw.result));
    }
    let message = raw.message.unwrap_or_default();
    match raw.kind.as_deref() {
        Some("execution") => Ok(RunnerOutcome::ExecutionError(message)),
        _ => Ok(RunnerOutcome::ScriptError(message)),
    }
}

/// Maps a runner outcome to the result today's executor returns.
pub fn outcome_to_result(outcome: RunnerOutcome, elapsed_ms: u64, logs: String) -> ScriptResult {
    match outcome {
        RunnerOutcome::Ok(v) => ScriptResult::success(v, elapsed_ms, logs),
        RunnerOutcome::ScriptError(m) => {
            ScriptResult::failure(format!("{}{m}", messages::SCRIPT_ERROR), elapsed_ms, logs)
        }
        RunnerOutcome::ExecutionError(m) => ScriptResult::failure(
            format!("{}{m}", messages::EXECUTION_ERROR),
            elapsed_ms,
            logs,
        ),
    }
}

/// One script runtime (the Wasm sandbox or the rquickjs fallback).
pub trait ScriptBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn execute(&self, request: &ScriptRequest) -> ScriptResult;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_classes_follow_the_graalvm_prefixes() {
        assert_eq!(
            ErrorClass::of("Script source is required"),
            ErrorClass::SourceRequired
        );
        assert_eq!(
            ErrorClass::of("Script error: Error: oops"),
            ErrorClass::Script
        );
        assert_eq!(
            ErrorClass::of("Script execution timed out after 1 seconds"),
            ErrorClass::Timeout
        );
        assert_eq!(
            ErrorClass::of("Execution error: null"),
            ErrorClass::Execution
        );
    }

    #[test]
    fn blank_matches_java_is_blank() {
        assert!(source_is_blank(None));
        assert!(source_is_blank(Some("")));
        assert!(source_is_blank(Some(" \t\n\u{1f}")));
        assert!(!source_is_blank(Some("\u{a0}")));
        assert!(!source_is_blank(Some(" 1 ")));
    }

    #[test]
    fn runner_response_round_trip() {
        assert_eq!(
            parse_runner_response(r#"{"ok":true,"result":{"a":-0.0}}"#).unwrap(),
            RunnerOutcome::Ok(serde_json::json!({"a": -0.0}))
        );
        assert_eq!(
            parse_runner_response(r#"{"ok":false,"kind":"execution","message":"null"}"#).unwrap(),
            RunnerOutcome::ExecutionError("null".into())
        );
    }
}
