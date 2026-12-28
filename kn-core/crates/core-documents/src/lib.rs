//! Documents (kn-dev spec p6/12): PDFs of records, rendered from `document-templates` by the
//! sandboxed renderer `documents-render`.
//!
//! - [`engine`]: the vendored renderer component, checked by its digest at startup (C17).
//! - [`fonts`]: the vendored fonts, each pinned by its digest (C20).
//! - [`settings`]: the `wasm.render.*` readers (C21).
//! - [`templates`]: the save check of `document-templates` (C5, C6).
//! - [`assets`]: the save check of `document-assets` (C9).
//! - [`forms`]: the save check of `form-templates`, a form's answers and its signed content (spec
//!   p6/17).
//! - [`shape`]: the snapshot as the renderer's typed values (C11–C14, C19).
//! - [`prepare`]: the template as the renderer takes it: theme tokens, the default name, the
//!   locale and zone sources (C14, C15).

pub mod assets;
pub mod engine;
pub mod fonts;
pub mod forms;
pub mod prepare;
pub mod settings;
pub mod shape;
pub mod templates;

/// A lower-case hex `sha256`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}
