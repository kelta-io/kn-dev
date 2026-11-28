//! Rich text as the renderer takes it (kn-dev spec p6/12 C12, ops/ui-portability R29): a
//! `RICH_TEXT` value is a `rich-text.v1` document (a value stored before the `rich-text-ast` step
//! converted its column is HTML, imported by `kn-rich-text` first, at most
//! `documents.max-data-bytes` of it read). The document maps onto the renderer's `richBlocks`
//! (kn-protocol `documents/render-values.v1`), whose shape is unchanged: paragraphs, headings 1–3,
//! lists, line breaks, bold, italic, underline, strike and links whose target is `https:` or
//! `mailto:`. A quote's paragraphs are paragraphs, the `code` mark is plain text, and a link to
//! any other target keeps only its text.

use kn_rich_text::{Block, Document, Inline, Mark, Text};
use serde_json::{Value, json};

use super::clean_text;

/// A link target the renderer keeps: `https:` or `mailto:`, and valid rich text.
pub fn allowed_href(href: &str) -> Option<String> {
    let kept = (href.starts_with("https://") || href.starts_with("mailto:")) && kn_rich_text::href_is_valid(href);
    kept.then(|| clean_text(href))
}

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
    let mut out = Vec::new();
    for block in &document(raw, max_bytes).children {
        block_value(block, &mut out);
    }
    Value::Array(out)
}

fn block_value(block: &Block, out: &mut Vec<Value>) {
    match block {
        Block::Paragraph(children) => out.push(json!({"type": "paragraph", "content": inlines(children)})),
        Block::Heading { level, children } => {
            out.push(json!({"type": "heading", "level": level, "content": inlines(children)}));
        }
        Block::Quote(paragraphs) => {
            for paragraph in paragraphs {
                out.push(json!({"type": "paragraph", "content": inlines(paragraph)}));
            }
        }
        Block::List { ordered, items } => {
            let items: Vec<Value> = items
                .iter()
                .map(|blocks| {
                    let mut item = Vec::new();
                    for block in blocks {
                        block_value(block, &mut item);
                    }
                    Value::Array(item)
                })
                .collect();
            out.push(json!({"type": "list", "ordered": ordered, "items": items}));
        }
    }
}

fn inlines(children: &[Inline]) -> Vec<Value> {
    let mut out = Vec::new();
    for inline in children {
        match inline {
            Inline::Text(text) => out.push(text_value(text)),
            Inline::Break => out.push(json!({"type": "lineBreak"})),
            Inline::Link { href, children } => {
                let content: Vec<Value> = children.iter().map(text_value).collect();
                match allowed_href(href) {
                    Some(href) => out.push(json!({"type": "link", "href": href, "content": content})),
                    None => out.extend(content),
                }
            }
        }
    }
    out
}

fn text_value(text: &Text) -> Value {
    let marks: Vec<&str> = text
        .marks
        .iter()
        .filter(|mark| **mark != Mark::Code)
        .map(|mark| mark.as_str())
        .collect();
    let mut value = json!({"type": "text", "text": clean_text(&text.text)});
    if !marks.is_empty() {
        value["marks"] = json!(marks);
    }
    value
}

#[cfg(test)]
mod tests;
