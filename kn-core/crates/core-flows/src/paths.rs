//! JSONPath queries (RFC 9535), the subset the engine accepts (spec p3/02 C2): the root
//! identifier, child and descendant segments, and the name, wildcard, index and slice selectors.
//! Filter selectors and function extensions are refused, so a query never runs code of the
//! run state's choosing. [`Query::parse`] decides a flow's paths on save; slice p3/03 reads the
//! run state with [`Query::select`].

use serde_json::Value;

/// The largest and smallest index RFC 9535 accepts (I-JSON's exact integers).
const MAX_INDEX: i64 = (1 << 53) - 1;

/// One parsed query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    segments: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Segment {
    descendant: bool,
    selectors: Vec<Selector>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Selector {
    Name(String),
    Wildcard,
    Index(i64),
    Slice {
        start: Option<i64>,
        end: Option<i64>,
        step: Option<i64>,
    },
}

/// Why a string is not a query the engine accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathError {
    /// The byte offset of the problem.
    pub at: usize,
    /// What is wrong, for `detail`.
    pub message: String,
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at offset {}", self.message, self.at)
    }
}

impl Query {
    /// Parses `text` as an RFC 9535 query of the accepted subset.
    pub fn parse(text: &str) -> Result<Self, PathError> {
        Parser { text, pos: 0 }.query()
    }

    /// Whether this is a singular query: names and indexes only, one per segment, no descendant
    /// segment (RFC 9535 §2.3.5.1). `resultPath` and a choice's `variable` must be one.
    pub fn is_singular(&self) -> bool {
        self.segments.iter().all(|segment| {
            !segment.descendant
                && segment.selectors.len() == 1
                && matches!(segment.selectors[0], Selector::Name(_) | Selector::Index(_))
        })
    }

    /// The nodelist the query selects from `root`, in RFC 9535 order.
    pub fn select<'v>(&self, root: &'v Value) -> Vec<&'v Value> {
        let mut nodes = vec![root];
        for segment in &self.segments {
            let mut next = Vec::new();
            for node in nodes {
                if segment.descendant {
                    let mut stack = Vec::new();
                    descendants(node, &mut stack);
                    for inner in stack {
                        apply(&segment.selectors, inner, &mut next);
                    }
                } else {
                    apply(&segment.selectors, node, &mut next);
                }
            }
            nodes = next;
        }
        nodes
    }

    /// What a run reads through the query (spec p3/03 C7): a singular query's one node, `None`
    /// when it selects nothing (`States.PathNotFound`); any other query's nodelist as an array,
    /// which may be empty.
    pub fn read(&self, root: &Value) -> Option<Value> {
        let nodes = self.select(root);
        if self.is_singular() {
            nodes.into_iter().next().cloned()
        } else {
            Some(Value::Array(nodes.into_iter().cloned().collect()))
        }
    }

    /// Writes `value` where the singular query points in `root` (a `resultPath`, spec p3/03 C7):
    /// `$` replaces `root`; a missing member is created, with any object above it; an index must
    /// name an existing item of an array. A query that is not singular, or a step through a value
    /// of another type, is an error.
    pub fn set(&self, root: &mut Value, value: Value) -> Result<(), PathError> {
        if !self.is_singular() {
            return Err(PathError {
                at: 0,
                message: "a result path is a singular query".into(),
            });
        }
        let mut node = root;
        for (at, segment) in self.segments.iter().enumerate() {
            node = match &segment.selectors[0] {
                Selector::Name(name) => {
                    if node.is_null() {
                        *node = Value::Object(serde_json::Map::new());
                    }
                    match node {
                        Value::Object(members) => members.entry(name.clone()).or_insert(Value::Null),
                        _ => {
                            return Err(PathError {
                                at,
                                message: format!("'{name}' is a member of a value that is not an object"),
                            });
                        }
                    }
                }
                Selector::Index(index) => match node {
                    Value::Array(items) => {
                        let len = items.len();
                        match normalize(*index, len) {
                            Some(i) => &mut items[i],
                            None => {
                                return Err(PathError {
                                    at,
                                    message: format!("index {index} is outside an array of {len}"),
                                });
                            }
                        }
                    }
                    _ => {
                        return Err(PathError {
                            at,
                            message: format!("index {index} of a value that is not an array"),
                        });
                    }
                },
                Selector::Wildcard | Selector::Slice { .. } => {
                    return Err(PathError {
                        at,
                        message: "a result path is a singular query".into(),
                    });
                }
            };
        }
        *node = value;
        Ok(())
    }
}

/// `node` and every value below it, depth first, a parent before its children.
fn descendants<'v>(node: &'v Value, out: &mut Vec<&'v Value>) {
    out.push(node);
    match node {
        Value::Array(items) => items.iter().for_each(|item| descendants(item, out)),
        Value::Object(members) => members.values().for_each(|member| descendants(member, out)),
        _ => {}
    }
}

fn apply<'v>(selectors: &[Selector], node: &'v Value, out: &mut Vec<&'v Value>) {
    for selector in selectors {
        match (selector, node) {
            (Selector::Name(name), Value::Object(members)) => out.extend(members.get(name)),
            (Selector::Wildcard, Value::Object(members)) => out.extend(members.values()),
            (Selector::Wildcard, Value::Array(items)) => out.extend(items.iter()),
            (Selector::Index(index), Value::Array(items)) => {
                out.extend(normalize(*index, items.len()).and_then(|i| items.get(i)))
            }
            (Selector::Slice { start, end, step }, Value::Array(items)) => {
                slice(items, *start, *end, *step, out);
            }
            _ => {}
        }
    }
}

/// An index from the end made absolute; `None` outside the array.
fn normalize(index: i64, len: usize) -> Option<usize> {
    let len = i64::try_from(len).ok()?;
    let at = if index < 0 { len + index } else { index };
    usize::try_from(at).ok().filter(|_| at < len)
}

/// RFC 9535 §2.3.4.2.2.
fn slice<'v>(items: &'v [Value], start: Option<i64>, end: Option<i64>, step: Option<i64>, out: &mut Vec<&'v Value>) {
    let step = step.unwrap_or(1);
    if step == 0 {
        return;
    }
    let len = i64::try_from(items.len()).unwrap_or(i64::MAX);
    let norm = |i: i64| if i >= 0 { i } else { len + i };
    let (lower, upper) = if step > 0 {
        let start = start.map_or(0, norm);
        let end = end.map_or(len, norm);
        (start.clamp(0, len), end.clamp(0, len))
    } else {
        let start = start.map_or(len - 1, norm);
        let end = end.map_or(-len - 1, norm);
        (end.clamp(-1, len - 1), start.clamp(-1, len - 1))
    };
    let mut push = |i: i64| {
        if let Some(item) = usize::try_from(i).ok().and_then(|i| items.get(i)) {
            out.push(item);
        }
    };
    if step > 0 {
        let mut i = lower;
        while i < upper {
            push(i);
            i = i.saturating_add(step);
        }
    } else {
        let mut i = upper;
        while lower < i {
            push(i);
            i = i.saturating_add(step);
        }
    }
}

struct Parser<'t> {
    text: &'t str,
    pos: usize,
}

impl Parser<'_> {
    fn error<T>(&self, message: &str) -> Result<T, PathError> {
        Err(PathError {
            at: self.pos,
            message: message.to_owned(),
        })
    }

    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    /// RFC 9535 `S`: blank space.
    fn blank(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn query(mut self) -> Result<Query, PathError> {
        if !self.eat('$') {
            return self.error("a query starts with $");
        }
        let mut segments = Vec::new();
        loop {
            let before = self.pos;
            self.blank();
            match self.peek() {
                None if self.pos == before => break,
                None => return self.error("blank space ends the query"),
                Some('[') => {
                    self.pos += 1;
                    segments.push(Segment {
                        descendant: false,
                        selectors: self.bracketed()?,
                    });
                }
                Some('.') if self.rest().starts_with("..") => {
                    self.pos += 2;
                    let selectors = match self.peek() {
                        Some('[') => {
                            self.pos += 1;
                            self.bracketed()?
                        }
                        Some('*') => {
                            self.pos += 1;
                            vec![Selector::Wildcard]
                        }
                        _ => vec![Selector::Name(self.shorthand()?)],
                    };
                    segments.push(Segment {
                        descendant: true,
                        selectors,
                    });
                }
                Some('.') => {
                    self.pos += 1;
                    let selector = if self.eat('*') {
                        Selector::Wildcard
                    } else {
                        Selector::Name(self.shorthand()?)
                    };
                    segments.push(Segment {
                        descendant: false,
                        selectors: vec![selector],
                    });
                }
                Some(_) => return self.error("expected a segment"),
            }
        }
        Ok(Query { segments })
    }

    /// `member-name-shorthand`.
    fn shorthand(&mut self) -> Result<String, PathError> {
        let start = self.pos;
        match self.peek() {
            Some(c) if name_first(c) => {
                self.bump();
            }
            _ => return self.error("expected a member name"),
        }
        while let Some(c) = self.peek() {
            if name_first(c) || c.is_ascii_digit() {
                self.bump();
            } else {
                break;
            }
        }
        Ok(self.text[start..self.pos].to_owned())
    }

    /// The selectors of a bracketed selection, after `[`.
    fn bracketed(&mut self) -> Result<Vec<Selector>, PathError> {
        let mut selectors = Vec::new();
        loop {
            self.blank();
            selectors.push(self.selector()?);
            self.blank();
            if self.eat(']') {
                return Ok(selectors);
            }
            if !self.eat(',') {
                return self.error("expected , or ]");
            }
        }
    }

    fn selector(&mut self) -> Result<Selector, PathError> {
        match self.peek() {
            Some('\'' | '"') => Ok(Selector::Name(self.string()?)),
            Some('*') => {
                self.pos += 1;
                Ok(Selector::Wildcard)
            }
            Some('?') => self.error("filter selectors are not supported"),
            Some(c) if c == ':' || c == '-' || c.is_ascii_digit() => self.index_or_slice(),
            _ => self.error("expected a selector"),
        }
    }

    fn index_or_slice(&mut self) -> Result<Selector, PathError> {
        let start = self.int_opt()?;
        self.blank();
        if !self.eat(':') {
            return match start {
                Some(index) => Ok(Selector::Index(index)),
                None => self.error("expected an index"),
            };
        }
        self.blank();
        let end = self.int_opt()?;
        self.blank();
        let step = if self.eat(':') {
            self.blank();
            self.int_opt()?
        } else {
            None
        };
        Ok(Selector::Slice { start, end, step })
    }

    /// An `int` when one starts here.
    fn int_opt(&mut self) -> Result<Option<i64>, PathError> {
        match self.peek() {
            Some(c) if c == '-' || c.is_ascii_digit() => self.int().map(Some),
            _ => Ok(None),
        }
    }

    /// `int = "0" / (["-"] DIGIT1 *DIGIT)`, within I-JSON's range.
    fn int(&mut self) -> Result<i64, PathError> {
        let start = self.pos;
        let negative = self.eat('-');
        let digits = self.pos;
        while matches!(self.peek(), Some('0'..='9')) {
            self.pos += 1;
        }
        let text = &self.text[digits..self.pos];
        if text.is_empty() || (text.starts_with('0') && (text.len() > 1 || negative)) {
            self.pos = start;
            return self.error("not an integer (no leading zeros, no -0)");
        }
        match self.text[start..self.pos].parse::<i64>() {
            Ok(n) if (-MAX_INDEX..=MAX_INDEX).contains(&n) => Ok(n),
            _ => {
                self.pos = start;
                self.error("integer out of range")
            }
        }
    }

    /// A single- or double-quoted string literal.
    fn string(&mut self) -> Result<String, PathError> {
        let Some(quote) = self.bump() else {
            return self.error("expected a string");
        };
        let mut out = String::new();
        loop {
            let Some(c) = self.bump() else {
                return self.error("unterminated string");
            };
            match c {
                c if c == quote => return Ok(out),
                '\\' => {
                    let Some(escaped) = self.bump() else {
                        return self.error("unterminated escape");
                    };
                    match escaped {
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '/' => out.push('/'),
                        '\\' => out.push('\\'),
                        '\'' if quote == '\'' => out.push('\''),
                        '"' if quote == '"' => out.push('"'),
                        'u' => out.push(self.unicode()?),
                        _ => return self.error("invalid escape"),
                    }
                }
                c if (c as u32) < 0x20 => return self.error("control character in a string"),
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, PathError> {
        let text = self.text.get(self.pos..self.pos + 4).unwrap_or("");
        if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return self.error("expected four hex digits");
        }
        self.pos += 4;
        u32::from_str_radix(text, 16).or_else(|_| self.error("expected four hex digits"))
    }

    /// The code point of `\uXXXX`, a surrogate pair included.
    fn unicode(&mut self) -> Result<char, PathError> {
        let high = self.hex4()?;
        let code = match high {
            0xD800..=0xDBFF => {
                if !self.rest().starts_with("\\u") {
                    return self.error("a high surrogate needs its low surrogate");
                }
                self.pos += 2;
                let low = self.hex4()?;
                if !(0xDC00..=0xDFFF).contains(&low) {
                    return self.error("invalid low surrogate");
                }
                0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00)
            }
            0xDC00..=0xDFFF => return self.error("a lone low surrogate"),
            code => code,
        };
        char::from_u32(code).map_or_else(|| self.error("invalid code point"), Ok)
    }
}

/// `name-first`: ALPHA, `_` or any non-ASCII character.
fn name_first(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || (c as u32) >= 0x80
}

#[cfg(test)]
mod tests;
