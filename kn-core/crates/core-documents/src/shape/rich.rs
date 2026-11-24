//! Rich text as the renderer takes it (kn-dev spec p6/12 C12): a `RICH_TEXT` value is stored
//! as written, HTML included, so it is read here by html5ever's tokenizer (inert: no script, no
//! fetch, no entity beyond HTML's) into an allow-listed tree of paragraphs, headings 1–3, lists,
//! line breaks, bold, italic, underline, strike and links whose target is `https:` or `mailto:`.
//! Any other link keeps only its text, any other element becomes its text, and the content of
//! `script` and `style` is dropped. The input is read up to `documents.max-data-bytes`.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use serde_json::{Value, json};

use super::clean_text;

/// A parsed node.
#[derive(Debug)]
enum Node {
    Text(String),
    Element {
        name: String,
        href: Option<String>,
        children: Vec<Node>,
    },
}

#[derive(Default)]
struct Tree {
    /// The open elements, innermost last; the root is index 0.
    stack: Vec<(String, Option<String>, Vec<Node>)>,
    /// Inside `script` or `style`: text is dropped.
    raw: bool,
}

#[derive(Default)]
struct Sink {
    tree: RefCell<Tree>,
}

const VOID: &[&str] = &[
    "br", "hr", "img", "input", "meta", "link", "wbr", "col", "area", "base", "source",
];

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut tree = self.tree.borrow_mut();
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.to_ascii_lowercase().to_string();
                match tag.kind {
                    TagKind::StartTag => {
                        if name == "script" || name == "style" {
                            tree.raw = !tag.self_closing;
                            return TokenSinkResult::Continue;
                        }
                        if VOID.contains(&name.as_str()) || tag.self_closing {
                            if let Some((_, _, children)) = tree.stack.last_mut() {
                                children.push(Node::Element {
                                    name,
                                    href: None,
                                    children: Vec::new(),
                                });
                            }
                            return TokenSinkResult::Continue;
                        }
                        let href = (name == "a")
                            .then(|| {
                                tag.attrs
                                    .iter()
                                    .find(|a| &*a.name.local == "href")
                                    .map(|a| a.value.to_string())
                            })
                            .flatten();
                        tree.stack.push((name, href, Vec::new()));
                    }
                    TagKind::EndTag => {
                        if name == "script" || name == "style" {
                            tree.raw = false;
                            return TokenSinkResult::Continue;
                        }
                        // Close only an element that is open; the root is never closed.
                        if let Some(at) = tree.stack.iter().skip(1).rposition(|(open, _, _)| *open == name) {
                            let at = at + 1;
                            while tree.stack.len() > at {
                                close(&mut tree);
                            }
                        }
                    }
                }
            }
            Token::CharacterTokens(text) => {
                if !tree.raw
                    && let Some((_, _, children)) = tree.stack.last_mut()
                {
                    children.push(Node::Text(text.to_string()));
                }
            }
            Token::NullCharacterToken => {
                if !tree.raw
                    && let Some((_, _, children)) = tree.stack.last_mut()
                {
                    children.push(Node::Text("\u{FFFD}".to_owned()));
                }
            }
            Token::CommentToken(_) | Token::DoctypeToken(_) | Token::EOFToken | Token::ParseError(_) => {}
        }
        TokenSinkResult::Continue
    }
}

fn close(tree: &mut Tree) {
    if let Some((name, href, children)) = tree.stack.pop()
        && let Some((_, _, parent)) = tree.stack.last_mut()
    {
        parent.push(Node::Element { name, href, children });
    }
}

/// `html`'s nodes, at most `max_bytes` of it read.
fn nodes(html: &str, max_bytes: u64) -> Vec<Node> {
    let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX).min(html.len());
    let mut end = limit;
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let sink = Sink::default();
    sink.tree.borrow_mut().stack.push((String::new(), None, Vec::new()));
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(&html[..end]));
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let mut tree = tokenizer.sink.tree.take();
    while tree.stack.len() > 1 {
        close(&mut tree);
    }
    tree.stack.pop().map(|(_, _, children)| children).unwrap_or_default()
}

const BLOCKS: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "blockquote",
    "section",
    "article",
    "header",
    "footer",
    "aside",
    "nav",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "pre",
    "hr",
    "figure",
    "figcaption",
    "dl",
    "dt",
    "dd",
    "main",
    "address",
    "details",
    "summary",
];

fn is_block(node: &Node) -> bool {
    matches!(node, Node::Element { name, .. } if BLOCKS.contains(&name.as_str()))
}

fn mark_of(name: &str) -> Option<&'static str> {
    match name {
        "b" | "strong" => Some("bold"),
        "i" | "em" => Some("italic"),
        "u" | "ins" => Some("underline"),
        "s" | "strike" | "del" => Some("strike"),
        _ => None,
    }
}

/// A link target the renderer may keep: `https:` or `mailto:`.
pub fn allowed_href(href: &str) -> Option<String> {
    let trimmed = href.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("mailto:")).then(|| clean_text(trimmed))
}

fn push_text(out: &mut Vec<Value>, text: &str, marks: &[&'static str]) {
    if text.is_empty() {
        return;
    }
    let text = clean_text(text);
    if let Some(last) = out.last_mut()
        && last.get("type").and_then(Value::as_str) == Some("text")
        && marks_of(last) == marks
        && let Some(Value::String(existing)) = last.get_mut("text")
    {
        existing.push_str(&text);
        return;
    }
    let mut inline = json!({"type": "text", "text": text});
    if !marks.is_empty() {
        inline["marks"] = json!(marks);
    }
    out.push(inline);
}

fn marks_of(inline: &Value) -> Vec<&str> {
    inline
        .get("marks")
        .and_then(Value::as_array)
        .map(|m| m.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn inlines(nodes: &[Node], marks: &[&'static str], out: &mut Vec<Value>) {
    for node in nodes {
        match node {
            Node::Text(text) => push_text(out, text, marks),
            Node::Element { name, href, children } => {
                if name == "br" {
                    out.push(json!({"type": "lineBreak"}));
                    continue;
                }
                if name == "a" {
                    if let Some(href) = href.as_deref().and_then(allowed_href) {
                        let mut content = Vec::new();
                        inlines(children, marks, &mut content);
                        out.push(json!({"type": "link", "href": href, "content": content}));
                    } else {
                        inlines(children, marks, out);
                    }
                    continue;
                }
                let mut inner: Vec<&'static str> = marks.to_vec();
                if let Some(mark) = mark_of(name)
                    && !inner.contains(&mark)
                {
                    inner.push(mark);
                    inner.sort_unstable();
                }
                inlines(children, &inner, out);
            }
        }
    }
}

fn flush(pending: &mut Vec<&Node>, out: &mut Vec<Value>) {
    if pending.is_empty() {
        return;
    }
    let mut content = Vec::new();
    for node in pending.drain(..) {
        inlines(std::slice::from_ref(node), &[], &mut content);
    }
    let blank = content.iter().all(|i| {
        i.get("type").and_then(Value::as_str) == Some("text") && i["text"].as_str().is_some_and(|t| t.trim().is_empty())
    });
    if !blank {
        out.push(json!({"type": "paragraph", "content": content}));
    }
}

fn blocks(nodes: &[Node]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pending: Vec<&Node> = Vec::new();
    for node in nodes {
        if !is_block(node) {
            pending.push(node);
            continue;
        }
        flush(&mut pending, &mut out);
        let Node::Element { name, children, .. } = node else {
            continue;
        };
        match name.as_str() {
            "h1" | "h2" | "h3" => {
                let mut content = Vec::new();
                inlines(children, &[], &mut content);
                let level: u8 = name[1..].parse().unwrap_or(1);
                out.push(json!({"type": "heading", "level": level, "content": content}));
            }
            "ul" | "ol" => {
                let items: Vec<Value> = children
                    .iter()
                    .filter(|child| !matches!(child, Node::Text(t) if t.trim().is_empty()))
                    .map(|child| match child {
                        Node::Element { name, children, .. } if name == "li" => Value::Array(blocks(children)),
                        other => Value::Array(blocks(std::slice::from_ref(other))),
                    })
                    .collect();
                out.push(json!({"type": "list", "ordered": name == "ol", "items": items}));
            }
            "hr" => {}
            _ => out.extend(blocks(children)),
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// `html` as the renderer's `richBlocks`, at most `max_bytes` of it read.
pub fn parse(html: &str, max_bytes: u64) -> Value {
    Value::Array(blocks(&nodes(html, max_bytes)))
}

#[cfg(test)]
mod tests;
