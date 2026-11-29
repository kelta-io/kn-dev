//! The UI core for the web (kn-dev spec p2/46 R4, R11, R16; a security path, R60): one
//! synchronous call per input. Every document crosses as JSON text (R20): the catalog, the
//! manifest and the host context at construction, then `core-input.v1` in and
//! `{patches, effects}` out. There is no future, no callback and no host import: the TS driver
//! carries out each effect and hands the answer back as the next input.

use serde_json::Value;
use wasm_bindgen::prelude::*;

fn parse(json: &str, what: &str) -> Result<Value, JsError> {
    serde_json::from_str(json).map_err(|_| JsError::new(&format!("{what} is not JSON")))
}

/// One workspace's core (R36).
#[wasm_bindgen]
pub struct UiCore {
    core: kn_ui_core::UiCore,
}

#[wasm_bindgen]
impl UiCore {
    /// A core for the compiled catalog (an array of entries), the UI manifest and R10's context.
    #[wasm_bindgen(constructor)]
    pub fn new(catalog: &str, manifest: &str, context: &str) -> Result<UiCore, JsError> {
        Ok(Self {
            core: kn_ui_core::UiCore::new(
                &parse(catalog, "the catalog")?,
                parse(manifest, "the manifest")?,
                parse(context, "the context")?,
            ),
        })
    }

    /// Handles one `core-input.v1` document at `now` (an RFC 3339 instant; absent, the context's)
    /// and answers `{patches, effects}`.
    pub fn handle(&mut self, input: &str, now: Option<String>) -> Result<String, JsError> {
        let input = parse(input, "the input")?;
        Ok(self
            .core
            .handle(&input, now.as_deref())
            .to_json()
            .to_string())
    }

    /// The current tree of `session`, as JSON, for a host that mounts late.
    pub fn tree(&self, session: &str) -> Option<String> {
        self.core.tree(session).map(Value::to_string)
    }
}
