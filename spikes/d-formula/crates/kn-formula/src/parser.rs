//! Tokenizer + recursive-descent parser. The grammar is exactly the references' (both had the
//! same hand-written parser), including its quirks:
//!
//! ```text
//! or      := and   (('||' | OR)  and)*
//! and     := cmp   (('&&' | AND) cmp)*
//! cmp     := add   (('>=' | '<=' | '!=' | '<>' | '==' | '>' | '<' | '=') add)?   -- non-associative
//! add     := mul   (('+' | '-') mul)*
//! mul     := unary (('*' | '/') unary)*
//! unary   := ('-' | '!' | NOT) primary | primary                 -- operand is a PRIMARY: `--x` is an error
//! primary := '(' or ')' | string | number | TRUE | FALSE | NULL | ident '(' args? ')' | ident
//! ```
//!
//! Keywords AND/OR/NOT/TRUE/FALSE/NULL are case-insensitive and whole-word (`orderTotal`,
//! `notes`, `andrew` are fields). In operand position `AND`/`OR` are plain field names, and
//! `NOT(` is the unary operator, not the `NOT` function — as in both references.
//!
//! Deviations (see RESULT.md): identifiers are ASCII (`[A-Za-z_][A-Za-z0-9_]*`, as TS; Java
//! accepted any Unicode letter, D-15); nesting is limited to [`MAX_DEPTH`] (D-16; Java overflowed
//! the stack with an uncaught `StackOverflowError`); error positions are UTF-16 offsets into the
//! original, untrimmed expression.

use std::str::FromStr;
use std::sync::Arc;

use rust_decimal::Decimal;

use crate::ast::{Ast, BinOp, Node, NodeId, UnOp};
use crate::coerce::is_ws;
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::Value;

/// Maximum nesting of parentheses / function calls. Long flat chains (`a + b + … `) are not
/// nesting and are unlimited.
pub const MAX_DEPTH: u32 = 512;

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
    let syntax =
        |msg: String, at: usize| FormulaError::at(ErrorKind::Syntax, msg, utf16_offset(src, at));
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
            out.push(Token {
                tok: Tok::Str(s),
                at,
            });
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
            let n = parse_number_literal(text)
                .ok_or_else(|| syntax(format!("Invalid number: {text}"), start))?;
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
                if is_ident_char(ch) {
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
                out.push(Token {
                    tok: Tok::LParen,
                    at,
                });
                continue;
            }
            ')' => {
                it.next();
                out.push(Token {
                    tok: Tok::RParen,
                    at,
                });
                continue;
            }
            ',' => {
                it.next();
                out.push(Token {
                    tok: Tok::Comma,
                    at,
                });
                continue;
            }
            _ => {}
        }
        let rest = &src[at..];
        if let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) {
            for _ in 0..op.len() {
                it.next();
            }
            out.push(Token {
                tok: Tok::Op(op),
                at,
            });
            continue;
        }
        return Err(syntax(
            format!(
                "Unexpected character at position {}: '{c}'",
                utf16_offset(src, at)
            ),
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
    Decimal::from_str(&t).ok()
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    i: usize,
    nodes: Vec<Node>,
    depth: u32,
    max_depth: u32,
}

/// Parses an expression into an [`Ast`]. Empty / whitespace-only input is an error.
pub fn parse(src: &str) -> Result<Ast> {
    parse_with_limit(src, MAX_DEPTH)
}

/// [`parse`] with a different nesting limit (stack-capacity measurements only).
pub fn parse_with_limit(src: &str, max_depth: u32) -> Result<Ast> {
    if src.chars().all(is_ws) {
        return Err(FormulaError::new(
            ErrorKind::Syntax,
            "Formula expression cannot be empty",
        ));
    }
    let toks = tokenize(src)?;
    let mut p = Parser {
        src,
        toks,
        i: 0,
        nodes: Vec::new(),
        depth: 0,
        max_depth,
    };
    let root = p.parse_or()?;
    if p.peek() != &Tok::Eof {
        let at = p.toks[p.i].at;
        let c = src[at..].chars().next().unwrap_or(' ');
        return Err(p.err(
            format!(
                "Unexpected character at position {}: '{c}'",
                utf16_offset(src, at)
            ),
            at,
        ));
    }
    Ok(Ast {
        nodes: p.nodes,
        root,
    })
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }

    fn advance(&mut self) {
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
    }

    fn err(&self, msg: String, at: usize) -> FormulaError {
        FormulaError::at(ErrorKind::Syntax, msg, utf16_offset(self.src, at))
    }

    fn push(&mut self, n: Node) -> NodeId {
        self.nodes.push(n);
        (self.nodes.len() - 1) as NodeId
    }

    fn is_keyword(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s.eq_ignore_ascii_case(kw))
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if *o == op)
    }

    fn parse_or(&mut self) -> Result<NodeId> {
        let mut left = self.parse_and()?;
        while self.is_op("||") || self.is_keyword("OR") {
            self.advance();
            let right = self.parse_and()?;
            left = self.push(Node::Binary(BinOp::Or, left, right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<NodeId> {
        let mut left = self.parse_comparison()?;
        while self.is_op("&&") || self.is_keyword("AND") {
            self.advance();
            let right = self.parse_comparison()?;
            left = self.push(Node::Binary(BinOp::And, left, right));
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<NodeId> {
        let left = self.parse_add()?;
        let op = match self.peek() {
            Tok::Op(o) => match *o {
                ">=" => Some(BinOp::Ge),
                "<=" => Some(BinOp::Le),
                "!=" => Some(BinOp::Ne),
                "<>" => Some(BinOp::LtGt),
                "==" => Some(BinOp::EqEq),
                ">" => Some(BinOp::Gt),
                "<" => Some(BinOp::Lt),
                "=" => Some(BinOp::Eq),
                _ => None,
            },
            _ => None,
        };
        if let Some(op) = op {
            self.advance();
            let right = self.parse_add()?;
            return Ok(self.push(Node::Binary(op, left, right)));
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<NodeId> {
        let mut left = self.parse_mul()?;
        loop {
            let op = if self.is_op("+") {
                BinOp::Add
            } else if self.is_op("-") {
                BinOp::Sub
            } else {
                break;
            };
            self.advance();
            let right = self.parse_mul()?;
            left = self.push(Node::Binary(op, left, right));
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<NodeId> {
        let mut left = self.parse_unary()?;
        loop {
            let op = if self.is_op("*") {
                BinOp::Mul
            } else if self.is_op("/") {
                BinOp::Div
            } else {
                break;
            };
            self.advance();
            let right = self.parse_unary()?;
            left = self.push(Node::Binary(op, left, right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<NodeId> {
        let op = if self.is_op("-") {
            Some(UnOp::Neg)
        } else if self.is_op("!") || self.is_keyword("NOT") {
            Some(UnOp::Not)
        } else {
            None
        };
        match op {
            Some(op) => {
                self.advance();
                let operand = self.parse_primary()?;
                Ok(self.push(Node::Unary(op, operand)))
            }
            None => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<NodeId> {
        let at = self.toks[self.i].at;
        match self.peek().clone() {
            Tok::Eof => Err(self.err("Unexpected end of expression".into(), at)),
            Tok::LParen => {
                self.enter(at)?;
                self.advance();
                let e = self.parse_or()?;
                self.expect_rparen()?;
                self.depth -= 1;
                Ok(e)
            }
            Tok::Str(s) => {
                self.advance();
                Ok(self.push(Node::Literal(Value::Text(Arc::from(s.as_str())))))
            }
            Tok::Num(n) => {
                self.advance();
                Ok(self.push(Node::Literal(Value::Number(n))))
            }
            Tok::Ident(name) => {
                self.advance();
                if name.eq_ignore_ascii_case("true") {
                    return Ok(self.push(Node::Literal(Value::Bool(true))));
                }
                if name.eq_ignore_ascii_case("false") {
                    return Ok(self.push(Node::Literal(Value::Bool(false))));
                }
                if name.eq_ignore_ascii_case("null") {
                    return Ok(self.push(Node::Literal(Value::Null)));
                }
                if self.peek() == &Tok::LParen {
                    self.enter(at)?;
                    self.advance();
                    let mut args = Vec::new();
                    if self.peek() != &Tok::RParen {
                        args.push(self.parse_or()?);
                        while self.peek() == &Tok::Comma {
                            self.advance();
                            args.push(self.parse_or()?);
                        }
                    }
                    self.expect_rparen()?;
                    self.depth -= 1;
                    return Ok(self.push(Node::Call(name, args)));
                }
                Ok(self.push(Node::Field(name)))
            }
            _ => {
                let c = self.src[at..].chars().next().unwrap_or(' ');
                Err(self.err(
                    format!(
                        "Unexpected character at position {}: '{c}'",
                        utf16_offset(self.src, at)
                    ),
                    at,
                ))
            }
        }
    }

    fn enter(&mut self, at: usize) -> Result<()> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(FormulaError::at(
                ErrorKind::Limit,
                format!("Expression nested deeper than {} levels", self.max_depth),
                utf16_offset(self.src, at),
            ));
        }
        Ok(())
    }

    fn expect_rparen(&mut self) -> Result<()> {
        if self.peek() == &Tok::RParen {
            self.advance();
            return Ok(());
        }
        let at = self.toks[self.i].at;
        Err(self.err(
            format!("Expected ')' at position {}", utf16_offset(self.src, at)),
            at,
        ))
    }
}
