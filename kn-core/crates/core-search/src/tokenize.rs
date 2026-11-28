//! Tokenizing (spec p2/32 §9.2, C9, C10). Index values and query text go through one function:
//! NFC, `str::to_lowercase`, then a split on every character that is neither alphanumeric nor a
//! Unicode mark, so accents and Indic vowel signs stay inside their word. It runs in Rust because
//! the databases have ctype `C`, where PostgreSQL's character classes drop non-ASCII letters.
//! Only token characters ever reach `to_tsvector` or a tsquery, so no user character can reach
//! tsquery syntax.

use core_catalogs::Codec;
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
    /// The entry's value codec: its text is indexed (kn-dev spec ops/ui-portability R29: a
    /// rich-text document's text, never its structure or link targets).
    pub codec: Option<Codec>,
}

/// The index text of `value` (a string, or an array of strings for a multi-valued field), `None`
/// when it is blank: no element has a token (§9.2).
pub fn index_text(value: &Value, shape: Shape, max_bytes: usize) -> Option<IndexText> {
    let coded;
    let value = match shape.codec {
        Some(codec) => {
            coded = Value::String(codec.text(value));
            &coded
        }
        None => value,
    };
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
        let tokens = tokens(element);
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// Kn-dev spec ops/ui-portability R29: a rich-text value indexes its document's text through
    /// the codec: no markup, link target or script of a value still in HTML, and none of the
    /// document's structure.
    #[test]
    fn rich_text_indexes_document_text() {
        let shape = Shape {
            mode: Mode::Fulltext,
            codec: Some(Codec::RichText),
        };
        let document = json!({"type": "doc", "version": 1, "children": [
            {"type": "heading", "level": 1, "children": [{"type": "text", "text": "Hello"}]},
            {"type": "paragraph", "children": [
                {"type": "link", "href": "https://evil.example/secret", "children": [{"type": "text", "text": "world"}]},
                {"type": "text", "text": " & more", "marks": ["bold"]}
            ]}
        ]});
        assert_eq!(index_text(&document, shape, 4096).unwrap().text, "hello world more");
        let html = r#"<p class="lead">Hello <a href="https://evil.example/secret">world</a> &amp; more</p>
            <script>var hidden = "token";</script><style>.x{}</style><!-- note -->tail"#;
        assert_eq!(
            index_text(&json!(html), shape, 4096).unwrap().text,
            "hello world more tail"
        );
        assert_eq!(
            index_text(&json!({"type": "doc", "version": 1, "children": []}), shape, 4096),
            None
        );
    }
}
