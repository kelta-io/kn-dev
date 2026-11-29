//! The UI core for native apps (kn-dev spec p2/46 R5, R36; a security path, R60): a uniffi object
//! in proc-macro mode, so Swift (and later Kotlin) bindings are generated from this file and no
//! UDL. Documents cross as JSON text, as on the web (R20). The crate is built with
//! `panic = "unwind"`, so uniffi turns a panic at the boundary into a `CoreError` instead of
//! aborting the app (p8/02 R13); the core holds no token and calls no host (R43).
//!
//! This is the minimal boundary of PR 2: `new`, `handle` and `tree`. The `Host` foreign trait and
//! the async session loop of R15 come with the Apple runner.

use std::sync::Mutex;

use serde_json::Value;

uniffi::setup_scaffolding!();

/// A document that did not parse, or a core the boundary could not reach.
#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    /// The named document is not JSON.
    Json {
        /// Which document: the catalog, the manifest, the context or the input.
        what: String,
    },
    /// A previous call panicked inside the core: its state is unknown, so it answers nothing.
    Poisoned,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json { what } => write!(out, "{what} is not JSON"),
            Self::Poisoned => out.write_str("the core is unusable after a failure"),
        }
    }
}

fn parse(json: &str, what: &str) -> Result<Value, CoreError> {
    serde_json::from_str(json).map_err(|_| CoreError::Json {
        what: what.to_owned(),
    })
}

/// One workspace's core (R36).
#[derive(uniffi::Object)]
pub struct UiCore {
    core: Mutex<kn_ui_core::UiCore>,
}

#[uniffi::export]
impl UiCore {
    /// A core for the compiled catalog (an array of entries), the UI manifest and R10's context.
    #[uniffi::constructor]
    pub fn new(catalog: String, manifest: String, context: String) -> Result<Self, CoreError> {
        Ok(Self {
            core: Mutex::new(kn_ui_core::UiCore::new(
                &parse(&catalog, "the catalog")?,
                parse(&manifest, "the manifest")?,
                parse(&context, "the context")?,
            )),
        })
    }

    /// Handles one `core-input.v1` document at `now` (RFC 3339; absent, the context's) and
    /// answers `{patches, effects}` as JSON.
    pub fn handle(&self, input: String, now: Option<String>) -> Result<String, CoreError> {
        let input = parse(&input, "the input")?;
        let mut core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.handle(&input, now.as_deref()).to_json().to_string())
    }

    /// The current tree of `session`, as JSON.
    pub fn tree(&self, session: String) -> Result<Option<String>, CoreError> {
        let core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.tree(&session).map(Value::to_string))
    }
}

#[cfg(test)]
mod tests {
    use super::{CoreError, UiCore};

    #[test]
    fn a_document_that_is_not_json_is_an_error() {
        assert!(matches!(
            UiCore::new("[".into(), "{}".into(), "{}".into()),
            Err(CoreError::Json { .. })
        ));
        let core = UiCore::new(
            "[]".into(),
            "{}".into(),
            r#"{"now":"2026-11-28T00:00:00Z","timeZone":"UTC","locale":"en","renderer":"apple"}"#
                .into(),
        )
        .unwrap();
        assert!(matches!(
            core.handle("{".into(), None),
            Err(CoreError::Json { .. })
        ));
        let output: serde_json::Value = serde_json::from_str(
            &core
                .handle(r#"{"kind":"close","session":"s9"}"#.into(), None)
                .unwrap(),
        )
        .unwrap();
        assert!(output["patches"].is_array() && output["effects"].is_array());
    }
}
