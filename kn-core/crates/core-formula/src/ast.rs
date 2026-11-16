//! The syntax tree, stored as an arena (`Vec<Node>` + indices): no recursive `Drop`, so a
//! 100 000-term sum cannot overflow the stack when freed. Children are always pushed before
//! their parent, so index order is a post-order and leaves appear in source order.
//!
//! [`Ast::to_ts_json`] / [`Ast::from_ts_json`] read and write the exact JSON shape of the
//! `@kelta/formula` `FormulaAst` type, so existing TS tooling and AST vectors keep working.

use std::sync::Arc;

#[cfg(any(test, feature = "conformance"))]
use serde_json::{Map, Value as Json};

#[cfg(any(test, feature = "conformance"))]
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::Value;
#[cfg(any(test, feature = "conformance"))]
use crate::value::{decimal_to_json, json_number_to_decimal};

pub(crate) type NodeId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Gt,
    Lt,
    Ge,
    Le,
    /// `=`
    Eq,
    /// `==`
    EqEq,
    /// `!=`
    Ne,
    /// `<>`
    LtGt,
    /// `&&` or `AND`
    And,
    /// `||` or `OR`
    Or,
}

impl BinOp {
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Gt => ">",
            BinOp::Lt => "<",
            BinOp::Ge => ">=",
            BinOp::Le => "<=",
            BinOp::Eq => "=",
            BinOp::EqEq => "==",
            BinOp::Ne => "!=",
            BinOp::LtGt => "<>",
            BinOp::And => "&&",
            BinOp::Or => "||",
        }
    }

    pub(crate) fn from_symbol(s: &str) -> Option<BinOp> {
        Some(match s {
            "+" => BinOp::Add,
            "-" => BinOp::Sub,
            "*" => BinOp::Mul,
            "/" => BinOp::Div,
            ">" => BinOp::Gt,
            "<" => BinOp::Lt,
            ">=" => BinOp::Ge,
            "<=" => BinOp::Le,
            "=" => BinOp::Eq,
            "==" => BinOp::EqEq,
            "!=" => BinOp::Ne,
            "<>" => BinOp::LtGt,
            "&&" => BinOp::And,
            "||" => BinOp::Or,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnOp {
    Neg,
    Not,
}

impl UnOp {
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            UnOp::Neg => "-",
            UnOp::Not => "!",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Node {
    Literal(Value),
    Field(Arc<str>),
    Binary(BinOp, NodeId, NodeId),
    Unary(UnOp, NodeId),
    /// Function name as written (lookup is case-insensitive).
    Call(Arc<str>, Vec<NodeId>),
}

#[derive(Debug, Clone)]
pub(crate) struct Ast {
    pub(crate) nodes: Vec<Node>,
    pub(crate) root: NodeId,
}

impl Ast {
    pub(crate) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    /// Field references in first-occurrence (source) order, de-duplicated — same order as the
    /// TS `extractFieldRefs` insertion-ordered `Set`.
    pub(crate) fn field_refs(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for n in &self.nodes {
            if let Node::Field(name) = n
                && seen.insert(name.as_ref())
            {
                out.push(name.to_string());
            }
        }
        out
    }

    /// Tree depth, computed without recursion (children precede parents in the arena).
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn depth(&self) -> u32 {
        let mut d = vec![0u32; self.nodes.len()];
        for (i, n) in self.nodes.iter().enumerate() {
            d[i] = 1 + match n {
                Node::Literal(_) | Node::Field(_) => 0,
                Node::Binary(_, l, r) => d[*l as usize].max(d[*r as usize]),
                Node::Unary(_, o) => d[*o as usize],
                Node::Call(_, args) => args.iter().map(|a| d[*a as usize]).max().unwrap_or(0),
            };
        }
        d[self.root as usize]
    }

    /// The `@kelta/formula` JSON shape: `{kind:'literal',value}`, `{kind:'fieldRef',fieldName}`,
    /// `{kind:'binaryOp',operator,left,right}`, `{kind:'unaryOp',operator,operand}`,
    /// `{kind:'functionCall',functionName,arguments}`.
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn to_ts_json(&self) -> Result<Json> {
        if self.depth() > 512 {
            return Err(FormulaError::new(ErrorKind::Limit, "AST too deep to export as JSON"));
        }
        Ok(self.node_json(self.root))
    }

    /// Builds the JSON by moving owned subtrees into maps. (`json!` would `to_value(&subtree)`
    /// every interpolated child, deep-cloning it: O(nodes × depth), 19 ms for a 200-deep IF.)
    #[cfg(any(test, feature = "conformance"))]
    fn node_json(&self, id: NodeId) -> Json {
        let obj = |pairs: Vec<(&str, Json)>| Json::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        match self.node(id) {
            Node::Literal(v) => {
                let value = match v {
                    Value::Number(d) => decimal_to_json(*d),
                    other => other.to_json(),
                };
                obj(vec![("kind", "literal".into()), ("value", value)])
            }
            Node::Field(name) => obj(vec![("kind", "fieldRef".into()), ("fieldName", Json::from(&**name))]),
            Node::Binary(op, l, r) => obj(vec![
                ("kind", "binaryOp".into()),
                ("operator", op.symbol().into()),
                ("left", self.node_json(*l)),
                ("right", self.node_json(*r)),
            ]),
            Node::Unary(op, o) => obj(vec![
                ("kind", "unaryOp".into()),
                ("operator", op.symbol().into()),
                ("operand", self.node_json(*o)),
            ]),
            Node::Call(name, args) => obj(vec![
                ("kind", "functionCall".into()),
                ("functionName", Json::from(&**name)),
                (
                    "arguments",
                    Json::Array(args.iter().map(|a| self.node_json(*a)).collect()),
                ),
            ]),
        }
    }

    /// Reads a TS-shaped AST (for `evaluateAst` / `extractFieldRefs(ast)` parity).
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn from_ts_json(j: &Json) -> Result<Ast> {
        let mut nodes = Vec::new();
        let root = push_json(&mut nodes, j, 0)?;
        Ok(Ast { nodes, root })
    }
}

#[cfg(any(test, feature = "conformance"))]
fn bad(msg: &str) -> FormulaError {
    FormulaError::new(ErrorKind::Syntax, format!("Invalid AST: {msg}"))
}

#[cfg(any(test, feature = "conformance"))]
fn push_json(nodes: &mut Vec<Node>, j: &Json, depth: u32) -> Result<NodeId> {
    if depth > 512 {
        return Err(FormulaError::new(ErrorKind::Limit, "AST too deep"));
    }
    let o: &Map<String, Json> = j.as_object().ok_or_else(|| bad("node is not an object"))?;
    let kind = o
        .get("kind")
        .and_then(Json::as_str)
        .ok_or_else(|| bad("missing kind"))?;
    let node = match kind {
        "literal" => {
            let v = o.get("value").unwrap_or(&Json::Null);
            Node::Literal(match v {
                Json::Number(n) => Value::Number(json_number_to_decimal(n)?),
                other => Value::from_json(other)?,
            })
        }
        "fieldRef" => Node::Field(Arc::from(
            o.get("fieldName")
                .and_then(Json::as_str)
                .ok_or_else(|| bad("missing fieldName"))?,
        )),
        "binaryOp" => {
            let op = o
                .get("operator")
                .and_then(Json::as_str)
                .and_then(BinOp::from_symbol)
                .ok_or_else(|| bad("unknown binary operator"))?;
            let l = push_json(nodes, o.get("left").ok_or_else(|| bad("missing left"))?, depth + 1)?;
            let r = push_json(nodes, o.get("right").ok_or_else(|| bad("missing right"))?, depth + 1)?;
            Node::Binary(op, l, r)
        }
        "unaryOp" => {
            let op = match o.get("operator").and_then(Json::as_str) {
                Some("-") => UnOp::Neg,
                Some("!") => UnOp::Not,
                _ => return Err(bad("unknown unary operator")),
            };
            let x = push_json(
                nodes,
                o.get("operand").ok_or_else(|| bad("missing operand"))?,
                depth + 1,
            )?;
            Node::Unary(op, x)
        }
        "functionCall" => {
            let name = o
                .get("functionName")
                .and_then(Json::as_str)
                .ok_or_else(|| bad("missing functionName"))?;
            let mut args = Vec::new();
            for a in o
                .get("arguments")
                .and_then(Json::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                args.push(push_json(nodes, a, depth + 1)?);
            }
            Node::Call(Arc::from(name), args)
        }
        other => return Err(bad(&format!("unknown kind {other}"))),
    };
    nodes.push(node);
    Ok((nodes.len() - 1) as NodeId)
}
