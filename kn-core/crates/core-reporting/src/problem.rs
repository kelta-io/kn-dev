//! A definition's problems (kn-dev spec p11/01 R19, R23): the closed list is kn-protocol's
//! `schemas/reporting/report-problems.json`, read in place.

use std::sync::LazyLock;

use serde_json::{Value, json};

static CATALOG: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!("../../../schemas/reporting/report-problems.json"))
        .ok()
        .and_then(|file| file.get("problems").and_then(Value::as_array).cloned())
        .unwrap_or_default()
});

/// How bad a problem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The report cannot run.
    Error,
    /// It runs, without a part or with a number that may surprise.
    Warning,
    /// Worth knowing.
    Notice,
}

impl Severity {
    /// The wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Notice => "notice",
        }
    }
}

/// One problem.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// A JSON pointer into the definition.
    pub pointer: String,
    /// A code of the catalog.
    pub code: &'static str,
    /// Its severity.
    pub severity: Severity,
    /// What is wrong, naming labels.
    pub detail: String,
    /// What to do.
    pub hint: Option<String>,
}

impl Problem {
    /// The problem `code` at `pointer`, its text's names filled in from `names`.
    pub fn new(pointer: impl Into<String>, code: &'static str, names: &[(&str, &str)]) -> Self {
        let entry = CATALOG
            .iter()
            .find(|entry| entry.get("code").and_then(Value::as_str) == Some(code));
        let text = |member: &str| -> Option<String> { Some(filled(entry?.get(member)?.as_str()?, names)) };
        Self {
            pointer: pointer.into(),
            code,
            severity: match entry.and_then(|e| e.get("severity")).and_then(Value::as_str) {
                Some("warning") => Severity::Warning,
                Some("notice") => Severity::Notice,
                _ => Severity::Error,
            },
            detail: text("detail").unwrap_or_else(|| code.to_owned()),
            hint: text("hint"),
        }
    }

    /// The problem as the check's answer lists it.
    pub fn json(&self) -> Value {
        let mut out = json!({
            "pointer": self.pointer,
            "code": self.code,
            "severity": self.severity.as_str(),
            "detail": self.detail,
        });
        if let (Some(hint), Some(map)) = (&self.hint, out.as_object_mut()) {
            map.insert("hint".into(), json!(hint));
        }
        out
    }
}

/// `{name}` replaced once per name, in one pass: a filled-in name is never read again.
pub(crate) fn filled(text: &str, names: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + end];
        match names.iter().find(|(key, _)| *key == name) {
            Some((_, value)) => out.push_str(value),
            None => out.push_str(&rest[start..=start + end]),
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// What helps when a dataset has too many groups (R38).
pub(crate) const TOO_LARGE_HINT: &str = "Choose a shorter range or larger buckets, or add a limit.";
/// What helps when a run's time ended (R40).
pub(crate) const TIMED_OUT_HINT: &str = "Choose a shorter range, or run fewer tables at once.";

/// The codes of the catalog.
#[cfg(any(test, feature = "testing"))]
pub fn codes() -> Vec<String> {
    CATALOG
        .iter()
        .filter_map(|entry| entry.get("code")?.as_str().map(str::to_owned))
        .collect()
}

/// `~` and `/` escaped for a JSON pointer.
pub(crate) fn token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}
