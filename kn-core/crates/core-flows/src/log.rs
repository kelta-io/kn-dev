//! Step snapshots (spec p3/03 R5, R6): a step keeps its input and output, each capped at
//! `flows.step-log.max-snapshot-bytes` as compact JSON and marked when cut.

use serde_json::{Value, json};

/// `flows.step-log.max-snapshot-bytes`.
pub const MAX_SNAPSHOT_KEY: &str = "flows.step-log.max-snapshot-bytes";

/// The seeded cap.
pub const DEFAULT_MAX_SNAPSHOT_BYTES: usize = 65_536;

/// `value` as a step keeps it, and whether it was cut: a value larger than `cap` bytes of compact
/// JSON becomes a note of its size.
pub fn snapshot(value: &Value, cap: usize) -> (Value, bool) {
    let bytes = value.to_string().len();
    if bytes <= cap {
        (value.clone(), false)
    } else {
        (json!({"truncated": true, "bytes": bytes, "limit": cap}), true)
    }
}

/// The step-logging level of a flow (`stepLogging`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Every step.
    Full,
    /// Failed steps only.
    Errors,
    /// Only the step whose error ends the run (D2).
    None,
}

impl Level {
    /// The level `stepLogging` names; `full` by default.
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("errors") => Level::Errors,
            Some("none") => Level::None,
            _ => Level::Full,
        }
    }

    /// Whether a step that ended this way is written: `failed` (it raised an error) and
    /// `ends_run` (nothing took the error, so the run fails with it).
    pub fn keeps(self, failed: bool, ends_run: bool) -> bool {
        match self {
            Level::Full => true,
            Level::Errors => failed,
            Level::None => failed && ends_run,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_over_the_cap_is_marked_truncated() {
        let small = json!({"a": 1});
        assert_eq!(snapshot(&small, 100), (small.clone(), false));
        let big = json!({"a": "x".repeat(200)});
        let (kept, truncated) = snapshot(&big, 100);
        assert!(truncated);
        assert_eq!(kept, json!({"truncated": true, "bytes": 208, "limit": 100}));
    }

    #[test]
    fn levels_keep_their_steps() {
        assert!(Level::Full.keeps(false, false));
        assert!(!Level::Errors.keeps(false, false));
        assert!(Level::Errors.keeps(true, false));
        assert!(
            !Level::None.keeps(true, false),
            "a caught or retried failure is not kept"
        );
        assert!(
            Level::None.keeps(true, true),
            "the failure that ends the run always is (D2)"
        );
        assert_eq!(Level::parse(Some("errors")), Level::Errors);
        assert_eq!(Level::parse(None), Level::Full);
    }
}
