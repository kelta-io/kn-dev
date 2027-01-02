//! Rich text as the renderer takes it (kn-dev spec p6/12 C12, ops/ui-portability R29): a
//! `RICH_TEXT` value is a `rich-text.v1` document (a value stored before the `rich-text-ast` step
//! converted its column is HTML, imported by `kn-rich-text` first, at most
//! `documents.max-data-bytes` of it read). `kn_rich_text::paper_blocks` maps it, as it maps a
//! report's words (kn-dev spec p8/45 R22).

use kn_rich_text::Document;
use serde_json::Value;

/// The stored value as a document: a document as it is served, a legacy HTML string imported
/// from at most `max_bytes` of it, anything else empty.
fn document(raw: &Value, max_bytes: u64) -> Document {
    let value = match raw {
        Value::String(html) => {
            let mut end = usize::try_from(max_bytes).unwrap_or(usize::MAX).min(html.len());
            while !html.is_char_boundary(end) {
                end -= 1;
            }
            kn_rich_text::served(&Value::String(html[..end].to_owned()))
        }
        other => kn_rich_text::served(other),
    };
    kn_rich_text::check(&value)
        .map(kn_rich_text::canonicalize)
        .unwrap_or_default()
}

/// The stored value as the renderer's `richBlocks`.
pub fn shape(raw: &Value, max_bytes: u64) -> Value {
    kn_rich_text::paper_blocks(&document(raw, max_bytes))
}

#[cfg(test)]
mod tests;
