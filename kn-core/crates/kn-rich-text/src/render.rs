//! A document out (R29): [`to_html`], the only producer of HTML from rich text, and [`to_text`].

use crate::{Block, Document, Inline, Text, href_is_valid};

/// The document as HTML of the subset only: `p`, `h1`–`h3`, `blockquote`, `ul`/`ol`/`li`, `a href`,
/// `strong`, `code`, `em`, `s`, `u` (marks nested in that order) and `br`; no attribute but `href`,
/// no white space between elements. Text and the `href` are escaped, and an `href` that fails the
/// check is written as its text alone.
pub fn to_html(document: &Document) -> String {
    let mut out = String::new();
    for block in &document.children {
        block_html(block, &mut out);
    }
    out
}

fn block_html(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph(children) => wrapped("p", children, out),
        Block::Heading { level, children } => {
            let tag = match level {
                1 => "h1",
                2 => "h2",
                _ => "h3",
            };
            wrapped(tag, children, out);
        }
        Block::Quote(paragraphs) => {
            out.push_str("<blockquote>");
            for paragraph in paragraphs {
                wrapped("p", paragraph, out);
            }
            out.push_str("</blockquote>");
        }
        Block::List { ordered, items } => {
            let tag = if *ordered { "ol" } else { "ul" };
            out.push('<');
            out.push_str(tag);
            out.push('>');
            for item in items {
                out.push_str("<li>");
                for block in item {
                    block_html(block, out);
                }
                out.push_str("</li>");
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
    }
}

fn wrapped(tag: &str, children: &[Inline], out: &mut String) {
    out.push('<');
    out.push_str(tag);
    out.push('>');
    for inline in children {
        match inline {
            Inline::Text(text) => text_html(text, out),
            Inline::Link { href, children } if href_is_valid(href) => {
                out.push_str("<a href=\"");
                escape(href, true, out);
                out.push_str("\">");
                for text in children {
                    text_html(text, out);
                }
                out.push_str("</a>");
            }
            Inline::Link { children, .. } => {
                for text in children {
                    text_html(text, out);
                }
            }
            Inline::Break => out.push_str("<br>"),
        }
    }
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn text_html(text: &Text, out: &mut String) {
    for mark in &text.marks {
        out.push('<');
        out.push_str(mark.tag());
        out.push('>');
    }
    escape(&text.text, false, out);
    for mark in text.marks.iter().rev() {
        out.push_str("</");
        out.push_str(mark.tag());
        out.push('>');
    }
}

fn escape(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// The document's text: each paragraph, heading, quote paragraph and list item block on its own
/// line, a break a line break, a link its text; marks and list numbering are not text.
pub fn to_text(document: &Document) -> String {
    let mut lines: Vec<String> = Vec::new();
    for block in &document.children {
        block_text(block, &mut lines);
    }
    lines.join("\n")
}

fn block_text(block: &Block, lines: &mut Vec<String>) {
    match block {
        Block::Paragraph(children) | Block::Heading { children, .. } => lines.push(inline_text(children)),
        Block::Quote(paragraphs) => lines.extend(paragraphs.iter().map(|p| inline_text(p))),
        Block::List { items, .. } => {
            for block in items.iter().flatten() {
                block_text(block, lines);
            }
        }
    }
}

fn inline_text(children: &[Inline]) -> String {
    let mut out = String::new();
    for inline in children {
        match inline {
            Inline::Text(text) => out.push_str(&text.text),
            Inline::Link { children, .. } => children.iter().for_each(|t| out.push_str(&t.text)),
            Inline::Break => out.push('\n'),
        }
    }
    out
}
