//! HTML into the document's subset (R28). It never fails on markup.
//!
//! - `p` is a paragraph; `h1`–`h3` a heading of that level, `h4`–`h6` of level 3; `blockquote` a
//!   quote (its blocks become paragraphs); `ul` and `ol` a list whose `li` are its items (other
//!   content in a list is an item of its own), and a list deeper than [`MAX_LIST_DEPTH`] gives its
//!   items' blocks to its parent; `br` a break.
//! - `strong`/`b` bold, `em`/`i` italic, `u` underline, `s`/`del`/`strike` strike, `code` code;
//!   `a` a link when its `href` (trimmed, its scheme lower-cased) passes [`href_is_valid`], else
//!   its text.
//! - Any other element is unwrapped to its content; one of [`BLOCK`] also ends the paragraph
//!   before and after it. Scripts, styles, comments and the raw-text elements are dropped.
//! - Text is kept as written. Inline content outside a `p` or heading is a paragraph of its own,
//!   unless it is only HTML white space (the space between blocks).

use std::collections::BTreeSet;

use crate::html::{Node, parse};
use crate::{Block, Document, Inline, MAX_LIST_DEPTH, Mark, Text, canonicalize, href_is_valid, inlines};

/// Elements that end the paragraph before and after them (the `html.ts` set, plus the table
/// cells and `center`).
const BLOCK: [&str; 32] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "ul",
];

/// `html` as a canonical document.
pub fn import_html(html: &str) -> Document {
    let mut builder = Builder::default();
    builder.walk(&parse(html), &Context::default());
    builder.flush();
    canonicalize(Document {
        children: builder.blocks,
    })
}

/// The `href` of an `a`, if the document takes it: trimmed of HTML white space, its scheme
/// lower-cased.
fn link_target(href: Option<String>) -> Option<String> {
    let href = href?;
    let href = href.trim_matches(is_html_space);
    let href = match href.find(':') {
        Some(colon) => format!("{}{}", href[..colon].to_ascii_lowercase(), &href[colon..]),
        None => href.to_owned(),
    };
    href_is_valid(&href).then_some(href)
}

fn is_html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn mark_of(tag: &str) -> Option<Mark> {
    Some(match tag {
        "strong" | "b" => Mark::Bold,
        "em" | "i" => Mark::Italic,
        "u" => Mark::Underline,
        "s" | "del" | "strike" => Mark::Strike,
        "code" => Mark::Code,
        _ => return None,
    })
}

/// What the walk carries down.
#[derive(Clone, Debug, Default)]
struct Context {
    marks: BTreeSet<Mark>,
    href: Option<String>,
    /// How many lists enclose the content.
    depth: usize,
}

/// One piece of inline content.
enum Atom {
    Text(String, BTreeSet<Mark>, Option<String>),
    Break,
}

impl Atom {
    fn blank(&self) -> bool {
        matches!(self, Atom::Text(text, _, _) if text.chars().all(is_html_space))
    }
}

/// What the inline content being gathered will become.
#[derive(Clone, Copy, Debug, Default)]
enum Pending {
    /// Content outside a `p` or heading: a paragraph unless it is only white space.
    #[default]
    Implicit,
    Paragraph,
    Heading(u8),
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    atoms: Vec<Atom>,
    pending: Pending,
}

impl Builder {
    fn flush(&mut self) {
        let atoms = std::mem::take(&mut self.atoms);
        match std::mem::take(&mut self.pending) {
            Pending::Implicit => {
                if atoms.iter().any(|a| !a.blank()) {
                    self.blocks.push(Block::Paragraph(build_inlines(atoms)));
                }
            }
            Pending::Paragraph => self.blocks.push(Block::Paragraph(build_inlines(atoms))),
            Pending::Heading(level) => self.blocks.push(Block::Heading {
                level,
                children: build_inlines(atoms),
            }),
        }
    }

    /// The inline content of `children` as a block of kind `pending`.
    fn gathered(&mut self, pending: Pending, children: &[Node], context: &Context) {
        self.flush();
        self.pending = pending;
        self.walk(children, context);
        self.flush();
    }

    fn walk(&mut self, nodes: &[Node], context: &Context) {
        for node in nodes {
            match node {
                Node::Text(text) => {
                    self.atoms
                        .push(Atom::Text(text.clone(), context.marks.clone(), context.href.clone()));
                }
                Node::Element {
                    tag,
                    attributes,
                    children,
                } => match tag.as_str() {
                    "br" => self.atoms.push(Atom::Break),
                    "p" => self.gathered(Pending::Paragraph, children, context),
                    "h1" => self.gathered(Pending::Heading(1), children, context),
                    "h2" => self.gathered(Pending::Heading(2), children, context),
                    "h3" | "h4" | "h5" | "h6" => self.gathered(Pending::Heading(3), children, context),
                    "blockquote" => {
                        self.flush();
                        let mut inner = Builder::default();
                        inner.walk(children, context);
                        inner.flush();
                        self.blocks.push(Block::Quote(paragraphs(inner.blocks)));
                    }
                    "ul" | "ol" => {
                        self.flush();
                        let inner = Context {
                            depth: context.depth + 1,
                            ..context.clone()
                        };
                        let items = items(children, &inner);
                        if inner.depth > MAX_LIST_DEPTH {
                            self.blocks.extend(items.into_iter().flatten());
                        } else if !items.is_empty() {
                            self.blocks.push(Block::List {
                                ordered: tag == "ol",
                                items,
                            });
                        }
                    }
                    "a" => {
                        let inner = Context {
                            href: link_target(Node::attribute(attributes, "href")),
                            ..context.clone()
                        };
                        self.walk(children, &inner);
                    }
                    other => {
                        if let Some(mark) = mark_of(other) {
                            let mut inner = context.clone();
                            inner.marks.insert(mark);
                            self.walk(children, &inner);
                        } else if BLOCK.contains(&other) {
                            self.flush();
                            self.walk(children, context);
                            self.flush();
                        } else {
                            self.walk(children, context);
                        }
                    }
                },
            }
        }
    }
}

/// The items of a list's `children`: each `li`, and each run of other content that gives a block.
fn items(children: &[Node], context: &Context) -> Vec<Vec<Block>> {
    fn end_stray(stray: &mut Builder, items: &mut Vec<Vec<Block>>) {
        stray.flush();
        if !stray.blocks.is_empty() {
            items.push(std::mem::take(&mut stray.blocks));
        }
    }
    let mut items = Vec::new();
    let mut stray = Builder::default();
    for node in children {
        match node {
            Node::Element { tag, children, .. } if tag == "li" => {
                end_stray(&mut stray, &mut items);
                let mut item = Builder::default();
                item.walk(children, context);
                item.flush();
                items.push(item.blocks);
            }
            other => stray.walk(std::slice::from_ref(other), context),
        }
    }
    end_stray(&mut stray, &mut items);
    items
}

/// Blocks as a quote's paragraphs: a heading's inlines, a quote's paragraphs and a list's items'
/// paragraphs, in order.
fn paragraphs(blocks: Vec<Block>) -> Vec<Vec<Inline>> {
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph(children) | Block::Heading { children, .. } => out.push(children),
            Block::Quote(inner) => out.extend(inner),
            Block::List { items, .. } => out.extend(items.into_iter().flat_map(paragraphs)),
        }
    }
    out
}

/// Atoms as inlines: consecutive texts under one `href` are one link.
fn build_inlines(atoms: Vec<Atom>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for atom in atoms {
        match atom {
            Atom::Break => out.push(Inline::Break),
            Atom::Text(text, marks, None) => out.push(Inline::Text(Text { text, marks })),
            Atom::Text(text, marks, Some(href)) => {
                let text = Text { text, marks };
                match out.last_mut() {
                    Some(Inline::Link { href: last, children }) if *last == href => children.push(text),
                    _ => out.push(Inline::Link {
                        href,
                        children: vec![text],
                    }),
                }
            }
        }
    }
    inlines(out)
}
