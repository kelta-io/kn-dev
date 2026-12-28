//! A field's `pattern`: an RFC 9485 (I-Regexp) expression the whole value matches, so the
//! tenant's app and core agree on it. It is parsed here and compiled to the `regex` crate, which
//! runs in time linear in the text, whatever the expression.

use std::iter::Peekable;
use std::str::Chars;

/// The most nested groups.
const MAX_NESTING: usize = 32;
/// The compiled expression's size cap.
const MAX_COMPILED_BYTES: usize = 1 << 20;

/// A compiled expression.
#[derive(Clone, Debug)]
pub struct Pattern(regex::Regex);

impl Pattern {
    /// Parses and compiles `source`.
    ///
    /// # Errors
    /// What the admin wrote that RFC 9485 does not have, in a sentence.
    pub fn parse(source: &str) -> Result<Self, String> {
        if source.starts_with('^') || source.ends_with('$') && !source.ends_with("\\$") {
            return Err("The pattern always matches the whole value: leave out '^' and '$'".to_owned());
        }
        let mut parser = Parser {
            rest: source.chars().peekable(),
            out: String::with_capacity(source.len() + 16),
        };
        parser.alternatives(0)?;
        if parser.rest.next().is_some() {
            return Err("An unexpected ')'".to_owned());
        }
        regex::RegexBuilder::new(&format!("^(?:{})$", parser.out))
            .size_limit(MAX_COMPILED_BYTES)
            .dfa_size_limit(MAX_COMPILED_BYTES)
            .build()
            .map(Self)
            .map_err(|problem| match problem {
                regex::Error::CompiledTooBig(_) => "The pattern repeats too much".to_owned(),
                _ => "Not a regular expression of RFC 9485".to_owned(),
            })
    }

    /// Whether the whole of `text` matches.
    pub fn matches(&self, text: &str) -> bool {
        // `$` also matches before a last line feed only with `(?m)`, which is off.
        self.0.is_match(text)
    }
}

struct Parser<'s> {
    rest: Peekable<Chars<'s>>,
    out: String,
}

impl Parser<'_> {
    fn alternatives(&mut self, depth: usize) -> Result<(), String> {
        if depth > MAX_NESTING {
            return Err("The pattern nests its groups too deep".to_owned());
        }
        loop {
            while let Some(&c) = self.rest.peek() {
                if c == '|' || c == ')' {
                    break;
                }
                self.atom(depth)?;
                self.quantifier()?;
            }
            if self.rest.next_if_eq(&'|').is_none() {
                return Ok(());
            }
            self.out.push('|');
        }
    }

    fn atom(&mut self, depth: usize) -> Result<(), String> {
        match self.rest.next() {
            Some('(') => {
                if self.rest.peek() == Some(&'?') {
                    return Err("RFC 9485 has no '(?' group".to_owned());
                }
                self.out.push_str("(?:");
                self.alternatives(depth + 1)?;
                if self.rest.next() != Some(')') {
                    return Err("A '(' is not closed".to_owned());
                }
                self.out.push(')');
            }
            Some('.') => self.out.push_str(r"[^\n\r]"),
            Some('[') => self.class()?,
            Some('\\') => self.escape()?,
            Some(c @ ('*' | '+' | '?' | '{' | '}' | ']')) => {
                return Err(format!("'{c}' stands alone: write '\\{c}' for the character"));
            }
            Some(c) => self.literal(c),
            None => {}
        }
        Ok(())
    }

    fn literal(&mut self, c: char) {
        self.out.push_str(&regex::escape(c.encode_utf8(&mut [0; 4])));
    }

    fn quantifier(&mut self) -> Result<(), String> {
        let Some(&c) = self.rest.peek() else { return Ok(()) };
        match c {
            '*' | '+' | '?' => {
                self.rest.next();
                self.out.push(c);
            }
            '{' => {
                self.rest.next();
                let bad = || "A repeat is '{2}', '{2,}' or '{2,5}'".to_owned();
                let mut body = String::new();
                loop {
                    match self.rest.next() {
                        Some('}') => break,
                        Some(c) if c.is_ascii_digit() || c == ',' => body.push(c),
                        _ => return Err(bad()),
                    }
                }
                let (low, high) = body
                    .split_once(',')
                    .map_or((body.as_str(), None), |(l, h)| (l, Some(h)));
                if low.is_empty() || high.is_some_and(|h| h.contains(',')) {
                    return Err(bad());
                }
                self.out.push('{');
                self.out.push_str(&body);
                self.out.push('}');
            }
            _ => return Ok(()),
        }
        if matches!(self.rest.peek(), Some('*' | '+' | '?' | '{')) {
            return Err("RFC 9485 has no lazy, possessive or double repeat".to_owned());
        }
        Ok(())
    }

    /// One escaped character, or a Unicode category.
    fn escape(&mut self) -> Result<(), String> {
        match self.rest.next() {
            Some(c @ ('(' | ')' | '*' | '+' | '-' | '.' | '?' | '[' | '\\' | ']' | '^' | '{' | '|' | '}')) => {
                self.out.push('\\');
                self.out.push(c);
                Ok(())
            }
            Some(c @ ('n' | 'r' | 't')) => {
                self.out.push('\\');
                self.out.push(c);
                Ok(())
            }
            Some(c @ ('p' | 'P')) => {
                if self.rest.next() != Some('{') {
                    return Err("A category is '\\p{Lu}'".to_owned());
                }
                let mut name = String::new();
                loop {
                    match self.rest.next() {
                        Some('}') => break,
                        Some(c) if c.is_ascii_alphabetic() && name.len() < 2 => name.push(c),
                        _ => return Err("A category is one of RFC 9485's, such as '\\p{Lu}'".to_owned()),
                    }
                }
                const CATEGORIES: &[&str] = &[
                    "L", "Ll", "Lm", "Lo", "Lt", "Lu", "M", "Mc", "Me", "Mn", "N", "Nd", "Nl", "No", "P", "Pc", "Pd",
                    "Pe", "Pf", "Pi", "Po", "Ps", "Z", "Zl", "Zp", "Zs", "S", "Sc", "Sk", "Sm", "So", "C", "Cc", "Cf",
                    "Cn", "Co",
                ];
                if !CATEGORIES.contains(&name.as_str()) {
                    return Err(format!("'{name}' is no Unicode category of RFC 9485"));
                }
                self.out.push('\\');
                self.out.push(c);
                self.out.push('{');
                self.out.push_str(&name);
                self.out.push('}');
                Ok(())
            }
            Some(c) => Err(format!(
                "RFC 9485 has no '\\{c}'{}",
                if c == 'd' { ": write '[0-9]'" } else { "" }
            )),
            None => Err("The pattern ends in a '\\'".to_owned()),
        }
    }

    /// A character class: ranges, escapes and categories; `[`, `]` and `-` are escaped, but a
    /// first or last `-` is itself.
    fn class(&mut self) -> Result<(), String> {
        self.out.push('[');
        if self.rest.next_if_eq(&'^').is_some() {
            self.out.push('^');
        }
        let mut empty = true;
        loop {
            match self.rest.next() {
                None => return Err("A '[' is not closed".to_owned()),
                Some(']') if empty => return Err("An empty '[]'".to_owned()),
                Some(']') => break,
                Some('[') => return Err("Write '\\[' inside '[…]'".to_owned()),
                Some('-') => {
                    if !empty && self.rest.peek() != Some(&']') {
                        return Err("Write '\\-' inside '[…]', or put it first or last".to_owned());
                    }
                    self.out.push_str("\\-");
                }
                Some('\\') => self.escape()?,
                Some(c) => self.literal_in_class(c),
            }
            empty = false;
            // A range: `a-z`, its end a character or an escape.
            if self.rest.peek() == Some(&'-') {
                let mut ahead = self.rest.clone();
                ahead.next();
                if matches!(ahead.peek(), Some(']') | None) {
                    continue;
                }
                self.rest.next();
                self.out.push('-');
                match self.rest.next() {
                    Some('\\') if !matches!(self.rest.peek(), Some('p' | 'P')) => self.escape()?,
                    Some(c) if !matches!(c, '[' | '-' | '\\') => self.literal_in_class(c),
                    _ => return Err("A range ends in a character".to_owned()),
                }
            }
        }
        self.out.push(']');
        Ok(())
    }

    /// `&&`, `~~` and `^` mean something to the `regex` crate inside a class.
    fn literal_in_class(&mut self, c: char) {
        if c.is_ascii_punctuation() {
            self.out.push('\\');
        }
        self.out.push(c);
    }
}
