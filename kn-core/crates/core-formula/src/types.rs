//! Schema-aware type analysis over the private arena.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ast::{Ast, BinOp, Node, UnOp};
use crate::builtins::Builtin;
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::Value;

/// Logical types accepted at the formula boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ValueType {
    /// Text, including picklist codes and foreign-key UUIDs.
    Text,
    /// Exact decimal, transported as a number or an exact numeric string.
    Number,
    /// Boolean.
    Boolean,
    /// Civil calendar date.
    Date,
    /// Absolute timestamp.
    Datetime,
    /// Opaque JSON or many-valued attributes.
    Json,
    /// The null literal.
    Null,
    /// An unconstrained field in compilation without a schema.
    Unknown,
}

/// One active collection field available to a formula.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldType {
    /// Declared logical value type.
    #[serde(rename = "type")]
    pub value_type: ValueType,
    /// Whether the field can be null or missing.
    #[serde(default = "nullable_default")]
    pub nullable: bool,
}

fn nullable_default() -> bool {
    true
}

/// Active field definitions keyed by exact, case-sensitive field name.
pub type FieldSchema = BTreeMap<String, FieldType>;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Inferred {
    pub(crate) kind: ValueType,
    pub(crate) nullable: bool,
}

fn inferred(kind: ValueType, nullable: bool) -> Inferred {
    Inferred { kind, nullable }
}
fn type_error() -> FormulaError {
    FormulaError::new(ErrorKind::Type, "Formula has incompatible value types")
}

fn numeric(value: Inferred, strict: bool) -> Result<()> {
    if !strict
        || matches!(
            value.kind,
            ValueType::Number | ValueType::Text | ValueType::Null | ValueType::Unknown
        )
    {
        Ok(())
    } else {
        Err(type_error())
    }
}

fn branches(a: Inferred, b: Inferred, strict: bool) -> Result<Inferred> {
    let kind = match (a.kind, b.kind) {
        (ValueType::Null, kind) | (kind, ValueType::Null) => kind,
        (ValueType::Unknown, _) | (_, ValueType::Unknown) => ValueType::Unknown,
        (left, right) if left == right => left,
        _ if !strict => ValueType::Unknown,
        _ => return Err(type_error()),
    };
    Ok(inferred(kind, a.nullable || b.nullable))
}

pub(crate) fn analyze(ast: &Ast, schema: Option<&FieldSchema>, rule: bool) -> Result<Inferred> {
    use ValueType as T;
    let strict = schema.is_some();
    let mut types: Vec<Inferred> = Vec::with_capacity(ast.nodes.len());
    for node in &ast.nodes {
        let value = match node {
            Node::Literal(value) => inferred(
                match value {
                    Value::Null => T::Null,
                    Value::Bool(_) => T::Boolean,
                    Value::Number(_) => T::Number,
                    Value::Text(_) => T::Text,
                    Value::Date(_) => T::Date,
                    Value::DateTime(_) => T::Datetime,
                    Value::Json(_) => T::Json,
                },
                matches!(value, Value::Null),
            ),
            Node::Field(name) => match schema {
                None => inferred(T::Unknown, true),
                Some(schema) => {
                    let field = schema
                        .get(name.as_ref())
                        .ok_or_else(|| FormulaError::new(ErrorKind::UnknownField, format!("Unknown field: {name}")))?;
                    inferred(field.value_type, field.nullable)
                }
            },
            Node::Unary(op, child) => {
                if *op == UnOp::Neg {
                    numeric(types[*child as usize], strict)?;
                    inferred(T::Number, false)
                } else {
                    inferred(T::Boolean, false)
                }
            }
            Node::Binary(op, left, right) => {
                let (left, right) = (types[*left as usize], types[*right as usize]);
                match op {
                    BinOp::Add if left.kind == T::Text || right.kind == T::Text => inferred(T::Text, false),
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                        numeric(left, strict)?;
                        numeric(right, strict)?;
                        inferred(T::Number, false)
                    }
                    BinOp::Gt | BinOp::Ge | BinOp::Lt | BinOp::Le => {
                        if strict {
                            let compatible = !matches!((left.kind, right.kind), (T::Json, _) | (_, T::Json))
                                && matches!(
                                    (left.kind, right.kind),
                                    (T::Null, _)
                                        | (_, T::Null)
                                        | (T::Boolean, T::Boolean)
                                        | (T::Number, T::Number | T::Text)
                                        | (T::Text, T::Number)
                                        | (T::Text | T::Date | T::Datetime, T::Text | T::Date | T::Datetime)
                                );
                            if !compatible {
                                return Err(type_error());
                            }
                        }
                        inferred(T::Boolean, false)
                    }
                    _ => inferred(T::Boolean, false),
                }
            }
            Node::Call(name, args) => {
                let upper = name.to_ascii_uppercase();
                let found = if rule {
                    Builtin::lookup_rule(&upper)
                } else {
                    Builtin::lookup(&upper)
                };
                let builtin = found.ok_or_else(|| {
                    FormulaError::new(ErrorKind::UnknownFunction, format!("Unknown function: {name}"))
                })?;
                if args.len() < builtin.min_args() {
                    return Err(builtin.arity_error());
                }
                let arg = |i: usize| {
                    args.get(i)
                        .map(|id| types[*id as usize])
                        .unwrap_or(inferred(T::Null, true))
                };
                match builtin {
                    Builtin::If => branches(arg(1), arg(2), strict)?,
                    Builtin::BlankValue => branches(arg(0), arg(1), strict)?,
                    Builtin::Today => inferred(T::Date, false),
                    Builtin::Now => inferred(T::Datetime, false),
                    Builtin::Value | Builtin::Round | Builtin::Abs | Builtin::Max | Builtin::Min => {
                        numeric(arg(0), strict)?;
                        if matches!(builtin, Builtin::Round | Builtin::Max | Builtin::Min) {
                            numeric(arg(1), strict)?;
                        }
                        inferred(T::Number, false)
                    }
                    Builtin::DateDiff => {
                        for value in [arg(0), arg(1)] {
                            if strict && !matches!(value.kind, T::Date | T::Datetime | T::Text | T::Null | T::Unknown) {
                                return Err(type_error());
                            }
                        }
                        inferred(T::Number, false)
                    }
                    Builtin::Len => inferred(T::Number, false),
                    Builtin::Text => inferred(T::Text, false),
                    Builtin::Upper | Builtin::Lower | Builtin::Trim => inferred(T::Text, arg(0).nullable),
                    _ => inferred(T::Boolean, false),
                }
            }
        };
        types.push(value);
    }
    Ok(types[ast.root as usize])
}
