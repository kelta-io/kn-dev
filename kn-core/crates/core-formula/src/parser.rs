//! Tokenizer + iterative expression parser. The grammar is exactly the references' (both had the
//! same hand-written parser), including its quirks:
//!
//! ```text
//! or      := and   (('||' | OR)  and)*
//! and     := cmp   (('&&' | AND) cmp)*
//! cmp     := add   (('>=' | '<=' | '!=' | '<>' | '==' | '>' | '<' | '=') add)?   -- non-associative
//! add     := mul   (('+' | '-') mul)*
//! mul     := unary (('*' | '/') unary)*
//! unary   := ('-' | '!' | NOT) primary | primary                 -- operand is a PRIMARY: `--x` is an error
//! primary := '(' or ')' | string | number | TRUE | FALSE | NULL | ident '(' args? ')' | path
//! path    := ident ('.' ident)*                                 -- no spaces around a dot
//! ```
//!
//! A path (`account.region`, kn-dev spec p8/40 R40) is one field name to everything after the
//! tokenizer: [`crate::engine`] decides whether the surface can read it.
//!
//! Keywords AND/OR/NOT/TRUE/FALSE/NULL are case-insensitive and whole-word (`orderTotal`,
//! `notes`, `andrew` are fields). In operand position `AND`/`OR` are plain field names, and
//! `NOT(` is the unary operator, not the `NOT` function — as in both references.
//!
//! Deviations (see RESULT.md): identifiers are ASCII (`[A-Za-z_][A-Za-z0-9_]*`, as TS; Java
//! accepted any Unicode letter, D-15); nesting is limited to 512 levels (D-16; Java overflowed
//! the stack with an uncaught `StackOverflowError`); error positions are UTF-16 offsets into the
//! original, untrimmed expression.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::ast::{Ast, BinOp, Node, NodeId, UnOp};
use crate::coerce::is_ws;
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::Value;

/// Maximum nesting of parentheses / function calls. Long flat chains (`a + b + … `) are not
/// nesting and are unlimited.
#[cfg(any(test, feature = "conformance"))]
pub(crate) const MAX_DEPTH: u32 = 512;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(Decimal),
    Str(String),
    Ident(Arc<str>),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    /// Byte offset into the source.
    at: usize,
}

const OPS: [&str; 17] = [
    ">=", "<=", "!=", "<>", "==", "&&", "||", ">", "<", "=", "+", "-", "*", "/", "!", "&", "|",
];

fn utf16_offset(src: &str, byte: usize) -> u32 {
    src[..byte.min(src.len())].encode_utf16().count() as u32
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn tokenize(src: &str) -> Result<Vec<Token>> {
    let mut out = Vec::new();
    let mut it = src.char_indices().peekable();
    let syntax = |msg: String, at: usize| FormulaError::at(ErrorKind::Syntax, msg, utf16_offset(src, at));
    while let Some(&(at, c)) = it.peek() {
        if is_ws(c) {
            it.next();
            continue;
        }
        if c == '\'' || c == '"' {
            it.next();
            let mut s = String::new();
            let mut closed = false;
            while let Some((_, ch)) = it.next() {
                if ch == c {
                    closed = true;
                    break;
                }
                if ch == '\\' {
                    // A backslash takes the next character literally ('\n' is "n"), as both refs.
                    match it.next() {
                        Some((_, esc)) => s.push(esc),
                        None => {
                            s.push('\\');
                            break;
                        }
                    }
                } else {
                    s.push(ch);
                }
            }
            if !closed {
                return Err(syntax("Unterminated string literal".into(), src.len()));
            }
            out.push(Token { tok: Tok::Str(s), at });
            continue;
        }
        let next_is_digit = src[at + c.len_utf8()..]
            .chars()
            .next()
            .is_some_and(|n| n.is_ascii_digit());
        if c.is_ascii_digit() || (c == '.' && next_is_digit) {
            let start = at;
            let mut end = at;
            while let Some(&(i, ch)) = it.peek() {
                if ch.is_ascii_digit() || ch == '.' {
                    end = i + 1;
                    it.next();
                } else {
                    break;
                }
            }
            let text = &src[start..end];
            let n = parse_number_literal(text).ok_or_else(|| syntax(format!("Invalid number: {text}"), start))?;
            out.push(Token {
                tok: Tok::Num(n),
                at: start,
            });
            continue;
        }
        if is_ident_start(c) {
            let start = at;
            let mut end = at;
            while let Some(&(i, ch)) = it.peek() {
                // A dot goes on with the name only before another name: `a.b`, never `a.`, `a. b`
                // or `a.5`.
                if is_ident_char(ch) || (ch == '.' && src[i + 1..].chars().next().is_some_and(is_ident_start)) {
                    end = i + 1;
                    it.next();
                } else {
                    break;
                }
            }
            out.push(Token {
                tok: Tok::Ident(Arc::from(&src[start..end])),
                at: start,
            });
            continue;
        }
        match c {
            '(' => {
                it.next();
                out.push(Token { tok: Tok::LParen, at });
                continue;
            }
            ')' => {
                it.next();
                out.push(Token { tok: Tok::RParen, at });
                continue;
            }
            ',' => {
                it.next();
                out.push(Token { tok: Tok::Comma, at });
                continue;
            }
            _ => {}
        }
        let rest = &src[at..];
        if let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) {
            for _ in 0..op.len() {
                it.next();
            }
            out.push(Token { tok: Tok::Op(op), at });
            continue;
        }
        return Err(syntax(
            format!("Unexpected character at position {}: '{c}'", utf16_offset(src, at)),
            at,
        ));
    }
    out.push(Token {
        tok: Tok::Eof,
        at: src.trim_end_matches(is_ws).len(),
    });
    Ok(out)
}

/// Digits and dots, as the references scan them: `1.2.3` is invalid, `1.` and `.5` are fine.
/// More than 28 significant digits do not fit a decimal: an error (Java errored past `Long`
/// for integers; TS silently became a float — D-05).
fn parse_number_literal(text: &str) -> Option<Decimal> {
    if text.matches('.').count() > 1 {
        return None;
    }
    let mut t = text.to_string();
    if t.ends_with('.') {
        t.pop();
    }
    if t.starts_with('.') {
        t.insert(0, '0');
    }
    Decimal::from_str_exact(&t).ok()
}

// Explicit expression frames keep all permitted nesting off the native/WASM call stack.
struct Frame {
    call: Option<Arc<str>>,
    args: Vec<NodeId>,
    values: Vec<NodeId>,
    operators: Vec<BinOp>,
    unary: Option<UnOp>,
    expect_operand: bool,
}

impl Frame {
    fn new(call: Option<Arc<str>>) -> Self {
        Self {
            call,
            args: Vec::new(),
            values: Vec::new(),
            operators: Vec::new(),
            unary: None,
            expect_operand: true,
        }
    }

    fn value(&mut self, mut id: NodeId, nodes: &mut Vec<Node>) {
        if let Some(op) = self.unary.take() {
            id = push(nodes, Node::Unary(op, id));
        }
        self.values.push(id);
        self.expect_operand = false;
    }

    fn reduce(&mut self, nodes: &mut Vec<Node>) -> Result<()> {
        let op = self.operators.pop().ok_or_else(invalid_expression)?;
        let right = self.values.pop().ok_or_else(invalid_expression)?;
        let left = self.values.pop().ok_or_else(invalid_expression)?;
        self.values.push(push(nodes, Node::Binary(op, left, right)));
        Ok(())
    }

    fn finish(&mut self, nodes: &mut Vec<Node>) -> Result<NodeId> {
        while !self.operators.is_empty() {
            self.reduce(nodes)?;
        }
        self.values.pop().ok_or_else(invalid_expression)
    }
}

fn invalid_expression() -> FormulaError {
    FormulaError::new(ErrorKind::Syntax, "Invalid expression")
}

fn push(nodes: &mut Vec<Node>, node: Node) -> NodeId {
    let id = nodes.len() as NodeId;
    nodes.push(node);
    id
}

fn precedence(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 1,
        BinOp::And => 2,
        BinOp::Add | BinOp::Sub => 4,
        BinOp::Mul | BinOp::Div => 5,
        _ => 3,
    }
}

/// The UTF-16 offset where the field or path `name` first stands in `src`, for a diagnostic that
/// is about a name.
pub(crate) fn position_of(src: &str, name: &str) -> Option<u32> {
    let toks = tokenize(src).ok()?;
    toks.iter()
        .find(|token| matches!(&token.tok, Tok::Ident(found) if found.as_ref() == name))
        .map(|token| utf16_offset(src, token.at))
}

#[cfg(any(test, feature = "conformance"))]
pub(crate) fn parse(src: &str) -> Result<Ast> {
    parse_with_limit(src, MAX_DEPTH)
}

pub(crate) fn parse_with_limit(src: &str, max_depth: u32) -> Result<Ast> {
    if src.chars().all(is_ws) {
        return Err(FormulaError::new(
            ErrorKind::Syntax,
            "Formula expression cannot be empty",
        ));
    }
    let toks = tokenize(src)?;
    let mut nodes = Vec::new();
    let mut frames = vec![Frame::new(None)];
    let mut i = 0;
    loop {
        let token = &toks[i];
        let syntax = || FormulaError::at(ErrorKind::Syntax, "Unexpected token", utf16_offset(src, token.at));
        let frame = frames.last_mut().ok_or_else(invalid_expression)?;
        if frame.expect_operand {
            let unary = match &token.tok {
                Tok::Op("-") => Some(UnOp::Neg),
                Tok::Op("!") => Some(UnOp::Not),
                Tok::Ident(name) if name.eq_ignore_ascii_case("NOT") => Some(UnOp::Not),
                _ => None,
            };
            if let Some(op) = unary {
                if frame.unary.is_some() {
                    return Err(syntax());
                }
                frame.unary = Some(op);
                i += 1;
                continue;
            }
            let mut open = None;
            let node = match &token.tok {
                Tok::Num(n) => Some(Node::Literal(Value::Number(*n))),
                Tok::Str(s) => Some(Node::Literal(Value::text(s.as_str()))),
                Tok::Ident(name) if name.eq_ignore_ascii_case("true") => Some(Node::Literal(Value::Bool(true))),
                Tok::Ident(name) if name.eq_ignore_ascii_case("false") => Some(Node::Literal(Value::Bool(false))),
                Tok::Ident(name) if name.eq_ignore_ascii_case("null") => Some(Node::Literal(Value::Null)),
                Tok::Ident(name) if !name.contains('.') && toks.get(i + 1).is_some_and(|t| t.tok == Tok::LParen) => {
                    open = Some(Some(name.clone()));
                    i += 1;
                    None
                }
                Tok::Ident(name) => Some(Node::Field(name.clone())),
                Tok::LParen => {
                    open = Some(None);
                    None
                }
                // Only an empty call may close while expecting its first operand.
                Tok::RParen
                    if frame.call.is_some()
                        && frame.args.is_empty()
                        && frame.values.is_empty()
                        && frame.unary.is_none() =>
                {
                    None
                }
                _ => return Err(syntax()),
            };
            if let Some(call) = open {
                if frames.len() > max_depth as usize {
                    return Err(FormulaError::at(
                        ErrorKind::Limit,
                        "Expression nesting limit exceeded",
                        utf16_offset(src, token.at),
                    ));
                }
                frames.push(Frame::new(call));
                i += 1;
                continue;
            }
            if let Some(node) = node {
                let id = push(&mut nodes, node);
                frames.last_mut().ok_or_else(invalid_expression)?.value(id, &mut nodes);
                i += 1;
                continue;
            }
        }
        let frame_count = frames.len();
        let frame = frames.last_mut().ok_or_else(invalid_expression)?;
        match &token.tok {
            Tok::RParen if frame_count > 1 => {
                let mut done = frames.pop().ok_or_else(invalid_expression)?;
                let id = if let Some(name) = done.call.take() {
                    if !done.values.is_empty() {
                        let arg = done.finish(&mut nodes)?;
                        done.args.push(arg);
                    }
                    push(&mut nodes, Node::Call(name, done.args))
                } else {
                    done.finish(&mut nodes)?
                };
                frames.last_mut().ok_or_else(invalid_expression)?.value(id, &mut nodes);
            }
            Tok::Comma if frame.call.is_some() && !frame.expect_operand => {
                let arg = frame.finish(&mut nodes)?;
                frame.args.push(arg);
                frame.expect_operand = true;
            }
            Tok::Eof if frame_count == 1 && !frame.expect_operand => {
                let root = frames[0].finish(&mut nodes)?;
                return Ok(Ast { nodes, root });
            }
            _ if !frame.expect_operand => {
                let op = match &token.tok {
                    Tok::Op(s) => BinOp::from_symbol(s),
                    Tok::Ident(s) if s.eq_ignore_ascii_case("AND") => Some(BinOp::And),
                    Tok::Ident(s) if s.eq_ignore_ascii_case("OR") => Some(BinOp::Or),
                    _ => None,
                }
                .ok_or_else(syntax)?;
                while let Some(&previous) = frame.operators.last() {
                    if precedence(previous) < precedence(op) {
                        break;
                    }
                    if precedence(previous) == 3 && precedence(op) == 3 {
                        return Err(syntax());
                    }
                    frame.reduce(&mut nodes)?;
                }
                frame.operators.push(op);
                frame.expect_operand = true;
            }
            _ => return Err(syntax()),
        }
        i += 1;
    }
}

#[cfg(test)]
mod nesting_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn all_512_levels_parse_without_recursion() {
        let source = format!("{}1{}", "(".repeat(512), ")".repeat(512));
        assert!(parse(&source).is_ok());
        assert!(parse(&format!("({source})")).is_err());
    }

    #[test]
    fn grammar_keeps_non_associative_comparisons_and_single_unary() {
        for source in ["1 < 2 < 3", "--1", "NOT NOT true", "IF(1,)", "()"] {
            assert!(parse(source).is_err(), "{source}");
        }
        for source in ["1 < 2 AND 2 < 3", "-(-1)", "IF(true, 1, 2)", "NOW()"] {
            assert!(parse(source).is_ok(), "{source}");
        }
    }
}
