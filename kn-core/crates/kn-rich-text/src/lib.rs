//! Rich text as a portable document (kn-dev spec ops/ui-portability R25–R30): the one
//! implementation of the `rich-text.v1` document (`kn-protocol/schemas/ui/rich-text.v1.schema.json`)
//! that every server surface uses.
//!
//! - [`import_html`]: HTML into the document's subset; it never fails on markup (R28).
//! - [`check`]: a JSON value as a document, or the first [`Violation`] with its JSON pointer (R25).
//! - [`canonicalize`]: the canonical form the server stores and serves (R26).
//! - [`to_html`]: the subset only, text escaped, every `href` checked again (R29). It is the only
//!   producer of HTML from rich text.
//! - [`to_text`]: the text, for search, formula text, CSV export and list cells (R29).
//! - [`paper_blocks`]: what the document renderer draws (kn-dev spec p8/45 R22).
//!
//! `import(to_html(d)) == d` for every canonical document (R30). The shared vectors
//! (`kn-protocol/schemas/ui/rich-text-vectors.json`) run here and in `@kn/blocks`' TS mirror. The
//! crate is pure: no I/O, no clock, no allocation bound beyond its input's.

mod check;
mod html;
mod import;
mod paper;
mod render;

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

pub use check::{Violation, check, href_is_valid};
pub use import::import_html;
pub use paper::{clean_text, paper_blocks, paper_href};
pub use render::{to_html, to_text};

/// The document's `version`.
pub const VERSION: u64 = 1;

/// The deepest a list nests (a list in a list item is one deeper).
pub const MAX_LIST_DEPTH: usize = 4;

/// The longest `href`, in characters.
pub const MAX_HREF_CHARS: usize = 2048;

/// A `rich-text.v1` document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    /// Its blocks, in order.
    pub children: Vec<Block>,
}

/// A block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// `paragraph`.
    Paragraph(Vec<Inline>),
    /// `heading`, `level` 1 to 3.
    Heading {
        /// 1, 2 or 3.
        level: u8,
        /// Its inlines.
        children: Vec<Inline>,
    },
    /// `quote`: paragraphs, each its inlines.
    Quote(Vec<Vec<Inline>>),
    /// `list`.
    List {
        /// Numbered.
        ordered: bool,
        /// At least one item, each its blocks.
        items: Vec<Vec<Block>>,
    },
}

/// An inline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    /// `text`.
    Text(Text),
    /// `link`: an `href` and its texts.
    Link {
        /// `http`, `https`, `mailto` or `tel`, at most 2048 characters, no userinfo.
        href: String,
        /// Its texts.
        children: Vec<Text>,
    },
    /// `break`: a line break inside a block.
    Break,
}

/// A run of text and its marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    /// The text, as written: white space is kept.
    pub text: String,
    /// Its marks, sorted and unique.
    pub marks: BTreeSet<Mark>,
}

impl Text {
    /// `text` without marks.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            marks: BTreeSet::new(),
        }
    }
}

/// A mark. The order is the sort order of `marks` (by name).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    /// `bold`.
    Bold,
    /// `code`.
    Code,
    /// `italic`.
    Italic,
    /// `strike`.
    Strike,
    /// `underline`.
    Underline,
}

impl Mark {
    /// Every mark, in sort order.
    pub const ALL: [Mark; 5] = [Mark::Bold, Mark::Code, Mark::Italic, Mark::Strike, Mark::Underline];

    /// The document's name of the mark.
    pub fn as_str(self) -> &'static str {
        match self {
            Mark::Bold => "bold",
            Mark::Code => "code",
            Mark::Italic => "italic",
            Mark::Strike => "strike",
            Mark::Underline => "underline",
        }
    }

    /// The mark named `name`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mark| mark.as_str() == name)
    }

    /// The element [`to_html`] writes for the mark.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Mark::Bold => "strong",
            Mark::Code => "code",
            Mark::Italic => "em",
            Mark::Strike => "s",
            Mark::Underline => "u",
        }
    }
}

/// The canonical form of `document` (R26): adjacent texts with equal marks merged, empty texts
/// dropped, marks sorted, adjacent links to the same `href` merged, links left without text
/// dropped, and no empty paragraph at the end of the document.
pub fn canonicalize(document: Document) -> Document {
    let mut children: Vec<Block> = document.children.into_iter().map(block).collect();
    while matches!(children.last(), Some(Block::Paragraph(inlines)) if inlines.is_empty()) {
        children.pop();
    }
    Document { children }
}

fn block(block: Block) -> Block {
    match block {
        Block::Paragraph(children) => Block::Paragraph(inlines(children)),
        Block::Heading { level, children } => Block::Heading {
            level,
            children: inlines(children),
        },
        Block::Quote(paragraphs) => Block::Quote(paragraphs.into_iter().map(inlines).collect()),
        Block::List { ordered, items } => Block::List {
            ordered,
            items: items
                .into_iter()
                .map(|blocks| blocks.into_iter().map(self::block).collect())
                .collect(),
        },
    }
}

/// Inlines in canonical form.
pub(crate) fn inlines(children: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(children.len());
    for inline in children {
        match inline {
            Inline::Text(text) => {
                if text.text.is_empty() {
                    continue;
                }
                if let Some(Inline::Text(last)) = out.last_mut()
                    && last.marks == text.marks
                {
                    last.text.push_str(&text.text);
                } else {
                    out.push(Inline::Text(text));
                }
            }
            Inline::Link { href, children } => {
                let children = texts(children);
                if children.is_empty() {
                    continue;
                }
                if let Some(Inline::Link {
                    href: last_href,
                    children: last,
                }) = out.last_mut()
                    && *last_href == href
                {
                    let merged = std::mem::take(last).into_iter().chain(children).collect();
                    *last = texts(merged);
                } else {
                    out.push(Inline::Link { href, children });
                }
            }
            Inline::Break => out.push(Inline::Break),
        }
    }
    out
}

fn texts(children: Vec<Text>) -> Vec<Text> {
    let mut out: Vec<Text> = Vec::with_capacity(children.len());
    for text in children {
        if text.text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.marks == text.marks => last.text.push_str(&text.text),
            _ => out.push(text),
        }
    }
    out
}

/// `document` as its JSON value.
pub fn to_value(document: &Document) -> Value {
    json!({
        "type": "doc",
        "version": VERSION,
        "children": document.children.iter().map(block_value).collect::<Vec<_>>(),
    })
}

fn block_value(block: &Block) -> Value {
    match block {
        Block::Paragraph(children) => paragraph_value(children),
        Block::Heading { level, children } => json!({
            "type": "heading",
            "level": level,
            "children": children.iter().map(inline_value).collect::<Vec<_>>(),
        }),
        Block::Quote(paragraphs) => json!({
            "type": "quote",
            "children": paragraphs.iter().map(|p| paragraph_value(p)).collect::<Vec<_>>(),
        }),
        Block::List { ordered, items } => json!({
            "type": "list",
            "ordered": ordered,
            "items": items
                .iter()
                .map(|blocks| json!({"children": blocks.iter().map(block_value).collect::<Vec<_>>()}))
                .collect::<Vec<_>>(),
        }),
    }
}

fn paragraph_value(children: &[Inline]) -> Value {
    json!({"type": "paragraph", "children": children.iter().map(inline_value).collect::<Vec<_>>()})
}

fn inline_value(inline: &Inline) -> Value {
    match inline {
        Inline::Text(text) => text_value(text),
        Inline::Link { href, children } => json!({
            "type": "link",
            "href": href,
            "children": children.iter().map(text_value).collect::<Vec<_>>(),
        }),
        Inline::Break => json!({"type": "break"}),
    }
}

fn text_value(text: &Text) -> Value {
    let mut object = Map::new();
    object.insert("type".into(), Value::from("text"));
    object.insert("text".into(), Value::from(text.text.as_str()));
    if !text.marks.is_empty() {
        object.insert(
            "marks".into(),
            Value::Array(text.marks.iter().map(|m| Value::from(m.as_str())).collect()),
        );
    }
    Value::Object(object)
}

/// A value written to a rich-text field, before it is checked (R27): a string is HTML and is
/// imported; a document is put in canonical form; anything else is returned as sent, for the check
/// to refuse.
pub fn coerce(value: Value) -> Value {
    match &value {
        Value::String(html) => to_value(&import_html(html)),
        Value::Object(_) => match check(&value) {
            Ok(document) => to_value(&canonicalize(document)),
            Err(_) => value,
        },
        _ => value,
    }
}

/// A stored value as it is served (R31, release N): a document in canonical form; a string, the
/// form a field had before the `rich-text-ast` step converted its column, as its document. A
/// string that holds a document's JSON (written to such a column by release N) is that document;
/// any other string is HTML.
pub fn served(value: &Value) -> Value {
    match value {
        Value::String(text) => {
            let stored = serde_json::from_str::<Value>(text)
                .ok()
                .filter(Value::is_object)
                .and_then(|v| check(&v).ok());
            to_value(&canonicalize(stored.unwrap_or_else(|| import_html(text))))
        }
        Value::Object(_) => check(value).map_or_else(|_| value.clone(), |d| to_value(&canonicalize(d))),
        _ => value.clone(),
    }
}

/// The text of a stored or served value ([`served`] first): empty for anything else.
pub fn value_text(value: &Value) -> String {
    match served(value) {
        value @ Value::Object(_) => check(&value).map(|d| to_text(&d)).unwrap_or_default(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests;
