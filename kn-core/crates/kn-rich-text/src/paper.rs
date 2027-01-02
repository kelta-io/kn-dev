//! Rich text as the renderer takes it (kn-dev spec p8/45 R22): a document's blocks as the
//! `richBlocks` of kn-protocol `schemas/documents/render-values.v1`, for a document and for a
//! report's words alike. Paragraphs, headings 1 to 3, lists, line breaks, bold, italic, underline,
//! strike, and links whose target is `https:` or `mailto:`. A quote's paragraphs say they are one's,
//! the `code` mark is plain text, and a link to any other target keeps only its text.

use serde_json::{Value, json};

use crate::{Block, Document, Inline, Mark, Text, href_is_valid};

/// Replaces every C0 and C1 control character but tab and line feed with U+FFFD: what a drawn text
/// holds (kn-dev spec p6/12 C19).
pub fn clean_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            let code = u32::from(c);
            let control = code < 0x20 || (0x7f..=0x9f).contains(&code);
            if control && c != '\t' && c != '\n' {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// A link target the renderer keeps: `https:` or `mailto:`, and valid rich text.
pub fn paper_href(href: &str) -> Option<String> {
    let kept = (href.starts_with("https://") || href.starts_with("mailto:")) && href_is_valid(href);
    kept.then(|| clean_text(href))
}

/// `document` as the renderer's `richBlocks`.
pub fn paper_blocks(document: &Document) -> Value {
    let mut out = Vec::new();
    for block in &document.children {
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
                out.push(json!({"type": "paragraph", "quote": true, "content": inlines(paragraph)}));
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
                match paper_href(href) {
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
