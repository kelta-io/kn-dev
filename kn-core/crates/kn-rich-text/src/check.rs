//! The check of a JSON value against `rich-text.v1` (R25): the typed document, or the first
//! violation in document order with its JSON pointer below the value. Within an object, `type` is
//! judged first, then an unknown member, then the members in the order the schema lists them.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::{Block, Document, Inline, MAX_HREF_CHARS, MAX_LIST_DEPTH, Mark, Text, VERSION};

/// The first way a value is not a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// A JSON pointer below the value (`""` for the value itself).
    pub path: String,
    /// What is wrong, for a log or a test; the record API answers its own detail.
    pub message: String,
}

type Result<T> = std::result::Result<T, Violation>;

fn violation(path: &str, message: impl Into<String>) -> Violation {
    Violation {
        path: path.to_owned(),
        message: message.into(),
    }
}

/// `value` as a document, or the first violation.
pub fn check(value: &Value) -> Result<Document> {
    let object = object(value, "", &["type", "version", "children"], "doc")?;
    match object.get("version") {
        Some(Value::Number(n)) if n.as_u64() == Some(VERSION) => {}
        Some(_) => return Err(violation("/version", "version must be 1")),
        None => return Err(violation("/version", "version is required")),
    }
    let children = array(object, "", "children")?;
    let children = children
        .iter()
        .enumerate()
        .map(|(i, child)| block(child, &format!("/children/{i}"), 1))
        .collect::<Result<_>>()?;
    Ok(Document { children })
}

/// An `http(s)` URL with a host and no userinfo, or a `mailto:` or `tel:` URL; lower-case scheme,
/// no control character or space, at most 2048 characters.
pub fn href_is_valid(href: &str) -> bool {
    if href.chars().count() > MAX_HREF_CHARS || href.chars().any(|c| c <= ' ' || c == '\u{7f}') {
        return false;
    }
    if let Some(rest) = href.strip_prefix("https://").or_else(|| href.strip_prefix("http://")) {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        return !authority.is_empty() && !authority.contains('@');
    }
    href.strip_prefix("mailto:")
        .or_else(|| href.strip_prefix("tel:"))
        .is_some_and(|rest| !rest.is_empty())
}

/// `~` and `/` escaped for a pointer segment.
fn segment(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// The object at `at` whose `type` is `kind` and whose members are among `members`.
fn object<'v>(value: &'v Value, at: &str, members: &[&str], kind: &str) -> Result<&'v Map<String, Value>> {
    let Value::Object(object) = value else {
        return Err(violation(at, format!("a {kind} is an object")));
    };
    match object.get("type") {
        Some(Value::String(t)) if t == kind => {}
        Some(_) => return Err(violation(&format!("{at}/type"), format!("type must be {kind}"))),
        None => return Err(violation(&format!("{at}/type"), "type is required")),
    }
    known(object, at, members)?;
    Ok(object)
}

/// Fails on the first member of `object` (in sorted order) that is not among `members`.
fn known(object: &Map<String, Value>, at: &str, members: &[&str]) -> Result<()> {
    let mut names: Vec<&String> = object.keys().collect();
    names.sort();
    match names.into_iter().find(|name| !members.contains(&name.as_str())) {
        Some(name) => Err(violation(
            &format!("{at}/{}", segment(name)),
            format!("{name} is not a member here"),
        )),
        None => Ok(()),
    }
}

fn array<'v>(object: &'v Map<String, Value>, at: &str, name: &str) -> Result<&'v Vec<Value>> {
    match object.get(name) {
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(violation(&format!("{at}/{name}"), format!("{name} is an array"))),
        None => Err(violation(&format!("{at}/{name}"), format!("{name} is required"))),
    }
}

/// The block at `at`, in a list nesting of `depth` lists when it is a list (1 at the top).
fn block(value: &Value, at: &str, depth: usize) -> Result<Block> {
    let kind = match value {
        Value::Object(object) => match object.get("type") {
            Some(Value::String(kind)) => kind.as_str(),
            Some(_) => return Err(violation(&format!("{at}/type"), "type is a string")),
            None => return Err(violation(&format!("{at}/type"), "type is required")),
        },
        _ => return Err(violation(at, "a block is an object")),
    };
    match kind {
        "paragraph" => Ok(Block::Paragraph(paragraph(value, at)?)),
        "heading" => {
            let object = object(value, at, &["type", "level", "children"], "heading")?;
            let level = match object.get("level") {
                Some(Value::Number(n)) => n.as_u64().filter(|l| (1..=3).contains(l)),
                Some(_) => None,
                None => return Err(violation(&format!("{at}/level"), "level is required")),
            }
            .ok_or_else(|| violation(&format!("{at}/level"), "level is 1, 2 or 3"))?;
            Ok(Block::Heading {
                level: u8::try_from(level).unwrap_or(3),
                children: inlines(object, at)?,
            })
        }
        "quote" => {
            let object = object(value, at, &["type", "children"], "quote")?;
            let paragraphs = array(object, at, "children")?
                .iter()
                .enumerate()
                .map(|(i, p)| paragraph(p, &format!("{at}/children/{i}")))
                .collect::<Result<_>>()?;
            Ok(Block::Quote(paragraphs))
        }
        "list" => {
            let object = object(value, at, &["type", "ordered", "items"], "list")?;
            if depth > MAX_LIST_DEPTH {
                return Err(violation(at, format!("lists nest at most {MAX_LIST_DEPTH} deep")));
            }
            let ordered = match object.get("ordered") {
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err(violation(&format!("{at}/ordered"), "ordered is a boolean")),
                None => return Err(violation(&format!("{at}/ordered"), "ordered is required")),
            };
            let items = array(object, at, "items")?;
            if items.is_empty() {
                return Err(violation(&format!("{at}/items"), "a list has at least one item"));
            }
            let items = items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let at = format!("{at}/items/{i}");
                    let Value::Object(item) = item else {
                        return Err(violation(&at, "an item is an object"));
                    };
                    known(item, &at, &["children"])?;
                    array(item, &at, "children")?
                        .iter()
                        .enumerate()
                        .map(|(j, child)| block(child, &format!("{at}/children/{j}"), depth + 1))
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<_>>()?;
            Ok(Block::List { ordered, items })
        }
        other => Err(violation(&format!("{at}/type"), format!("{other} is not a block"))),
    }
}

fn paragraph(value: &Value, at: &str) -> Result<Vec<Inline>> {
    let object = object(value, at, &["type", "children"], "paragraph")?;
    inlines(object, at)
}

fn inlines(object: &Map<String, Value>, at: &str) -> Result<Vec<Inline>> {
    array(object, at, "children")?
        .iter()
        .enumerate()
        .map(|(i, child)| inline(child, &format!("{at}/children/{i}")))
        .collect()
}

fn inline(value: &Value, at: &str) -> Result<Inline> {
    let kind = match value {
        Value::Object(object) => match object.get("type") {
            Some(Value::String(kind)) => kind.as_str(),
            Some(_) => return Err(violation(&format!("{at}/type"), "type is a string")),
            None => return Err(violation(&format!("{at}/type"), "type is required")),
        },
        _ => return Err(violation(at, "an inline is an object")),
    };
    match kind {
        "text" => Ok(Inline::Text(text(value, at)?)),
        "link" => {
            let object = object(value, at, &["type", "href", "children"], "link")?;
            let href = match object.get("href") {
                Some(Value::String(href)) if href_is_valid(href) => href.clone(),
                Some(_) => {
                    return Err(violation(
                        &format!("{at}/href"),
                        "href is an http, https, mailto or tel URL without userinfo",
                    ));
                }
                None => return Err(violation(&format!("{at}/href"), "href is required")),
            };
            let children = array(object, at, "children")?
                .iter()
                .enumerate()
                .map(|(i, child)| text(child, &format!("{at}/children/{i}")))
                .collect::<Result<_>>()?;
            Ok(Inline::Link { href, children })
        }
        "break" => {
            object(value, at, &["type"], "break")?;
            Ok(Inline::Break)
        }
        other => Err(violation(&format!("{at}/type"), format!("{other} is not an inline"))),
    }
}

fn text(value: &Value, at: &str) -> Result<Text> {
    let object = object(value, at, &["type", "text", "marks"], "text")?;
    let text = match object.get("text") {
        Some(Value::String(text)) => text.clone(),
        Some(_) => return Err(violation(&format!("{at}/text"), "text is a string")),
        None => return Err(violation(&format!("{at}/text"), "text is required")),
    };
    let mut marks = BTreeSet::new();
    match object.get("marks") {
        None => {}
        Some(Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                let mark = item
                    .as_str()
                    .and_then(Mark::named)
                    .ok_or_else(|| violation(&format!("{at}/marks/{i}"), "not a mark"))?;
                if !marks.insert(mark) {
                    return Err(violation(&format!("{at}/marks/{i}"), "a mark is listed twice"));
                }
            }
        }
        Some(_) => return Err(violation(&format!("{at}/marks"), "marks is an array")),
    }
    Ok(Text { text, marks })
}
