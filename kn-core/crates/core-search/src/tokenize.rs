//! Tokenizing (spec p2/32 §9.2, C9, C10). Index values and query text go through one function:
//! NFC, `str::to_lowercase`, then a split on every character that is neither alphanumeric nor a
//! Unicode mark, so accents and Indic vowel signs stay inside their word. It runs in Rust because
//! the databases have ctype `C`, where PostgreSQL's character classes drop non-ASCII letters.
//! Only token characters ever reach `to_tsvector` or a tsquery, so no user character can reach
//! tsquery syntax.

use core_model::search::Mode;
use serde_json::Value;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization as _;

/// Whether `c` stays inside a token.
fn is_token_char(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            get_general_category(c),
            GeneralCategory::NonspacingMark | GeneralCategory::SpacingMark | GeneralCategory::EnclosingMark
        )
}

/// The tokens of `text`, in order. Punctuation alone gives none.
pub fn tokens(text: &str) -> Vec<String> {
    let normalized: String = text.nfc().collect::<String>().to_lowercase();
    normalized
        .split(|c: char| !is_token_char(c))
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `value` cut to at most `max_bytes` bytes on a character boundary, and whether it was cut
/// (C21).
pub fn cut(value: &str, max_bytes: usize) -> (&str, bool) {
    if value.len() <= max_bytes {
        return (value, false);
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    (&value[..end], true)
}

/// The text of the text nodes of `html`: tag names, attribute values, comments, and the content
/// of `script` and `style` are left out; the common entities are decoded.
pub fn html_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    let mut skipping: Option<&'static str> = None;
    while let Some(open) = rest.find('<') {
        if skipping.is_none() {
            out.push_str(&decode_entities(&rest[..open]));
            out.push(' ');
        }
        rest = &rest[open..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |end| &after[end + 3..]);
            continue;
        }
        let Some(close) = rest.find('>') else {
            rest = "";
            break;
        };
        let tag = rest[1..close].trim_start().to_ascii_lowercase();
        rest = &rest[close + 1..];
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect();
        match (skipping, name.as_str()) {
            (None, "script") => skipping = Some("/script"),
            (None, "style") => skipping = Some("/style"),
            (Some(end), name) if name == end => skipping = None,
            _ => {}
        }
    }
    if skipping.is_none() {
        out.push_str(&decode_entities(rest));
    }
    out
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';').filter(|semi| *semi <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What one field value gives the index: the text `to_tsvector` reads, and whether it was cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexText {
    /// Tokens joined by spaces; for an `exact` field, each element's concatenated alphanumerics
    /// follow as one more lexeme.
    pub text: String,
    /// The value was cut at `search.index.max-field-bytes` (C21).
    pub truncated: bool,
}

/// How a field's value is read before tokenizing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// The index mode.
    pub mode: Mode,
    /// The value is markup (its type's renderer is `rich_text`): only text nodes are indexed.
    pub markup: bool,
}

/// The index text of `value` (a string, or an array of strings for a multi-valued field), `None`
/// when it is blank: no element has a token (§9.2).
pub fn index_text(value: &Value, shape: Shape, max_bytes: usize) -> Option<IndexText> {
    let elements: Vec<&str> = match value {
        Value::String(text) => vec![text.as_str()],
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let mut words: Vec<String> = Vec::new();
    let mut joined: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut budget = max_bytes;
    for element in elements {
        let (element, cut_here) = cut(element, budget);
        truncated |= cut_here;
        budget = budget.saturating_sub(element.len());
        let text = if shape.markup {
            html_text(element)
        } else {
            element.to_owned()
        };
        let tokens = tokens(&text);
        if tokens.is_empty() {
            continue;
        }
        if shape.mode == Mode::Exact && tokens.len() > 1 {
            joined.push(tokens.concat());
        }
        words.extend(tokens);
        if budget == 0 {
            truncated = true;
            break;
        }
    }
    if words.is_empty() {
        return None;
    }
    words.extend(joined);
    Some(IndexText {
        text: words.join(" "),
        truncated,
    })
}

/// A query's tsquery text (§9.2): the first `max_terms` tokens ORed, the last one a prefix when
/// it has at least `min_prefix` characters, and, for more than one token, their concatenation as
/// one more term. `None` when the text has no token.
pub fn query(text: &str, max_terms: usize, min_prefix: usize) -> Option<String> {
    let mut terms = tokens(text);
    terms.truncate(max_terms.max(1));
    let last = terms.len().checked_sub(1)?;
    let mut parts: Vec<String> = terms
        .iter()
        .enumerate()
        .map(|(i, term)| {
            if i == last && term.chars().count() >= min_prefix {
                format!("'{term}':*")
            } else {
                format!("'{term}'")
            }
        })
        .collect();
    if terms.len() > 1 {
        parts.push(format!("'{}'", terms.concat()));
    }
    Some(parts.join(" | "))
}
