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
    /// An amount in one currency (kn-dev spec p10/03 R16): minor units and a code.
    Money,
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

fn rounding_required() -> FormulaError {
    FormulaError::new(
        ErrorKind::MoneyRoundingRequired,
        "A product or quotient of money needs a rounding mode: use MULTIPLY or DIVIDE",
    )
}

fn money_ok(value: Inferred) -> bool {
    matches!(value.kind, ValueType::Money | ValueType::Null | ValueType::Unknown)
}

/// The rounding mode argument is a literal of the closed set (R19).
fn literal_mode(ast: &Ast, id: Option<&u32>) -> Result<()> {
    let ok = id.is_some_and(|id| match &ast.nodes[*id as usize] {
        Node::Literal(Value::Text(name)) => crate::money::Mode::parse(name).is_some(),
        _ => false,
    });
    if ok {
        Ok(())
    } else {
        Err(FormulaError::new(
            ErrorKind::MoneyRoundingMode,
            "A rounding mode is one of HALF_EVEN, HALF_UP, HALF_DOWN, UP, DOWN, CEILING, FLOOR, written as text",
        ))
    }
}

fn literal_mode_opt(ast: &Ast, id: Option<&u32>) -> Result<()> {
    match id {
        None => Ok(()),
        Some(_) => literal_mode(ast, id),
    }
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
                    Value::Money(_) => T::Money,
                },
                matches!(value, Value::Null),
            ),
            Node::Field(name) => match schema {
                None => inferred(T::Unknown, true),
                Some(schema) => {
                    let field = schema.get(name.as_ref()).ok_or_else(|| {
                        FormulaError::new(ErrorKind::UnknownField, format!("Unknown field: {name}")).about(name)
                    })?;
                    inferred(field.value_type, field.nullable)
                }
            },
            Node::Unary(op, child) => {
                if *op == UnOp::Neg && types[*child as usize].kind == T::Money {
                    inferred(T::Money, types[*child as usize].nullable)
                } else if *op == UnOp::Neg {
                    numeric(types[*child as usize], strict)?;
                    inferred(T::Number, false)
                } else {
                    inferred(T::Boolean, false)
                }
            }
            Node::Binary(op, left, right) => {
                let (left, right) = (types[*left as usize], types[*right as usize]);
                let any_money = left.kind == T::Money || right.kind == T::Money;
                match op {
                    BinOp::Add | BinOp::Sub if any_money => {
                        if strict && !(money_ok(left) && money_ok(right)) {
                            return Err(type_error());
                        }
                        let both = left.kind == T::Money && right.kind == T::Money;
                        inferred(if both || strict { T::Money } else { T::Unknown }, true)
                    }
                    BinOp::Mul if any_money => return Err(rounding_required()),
                    BinOp::Div if any_money => {
                        if left.kind == T::Money && right.kind == T::Money {
                            inferred(T::Number, true)
                        } else if left.kind == T::Money {
                            return Err(rounding_required());
                        } else {
                            return Err(type_error());
                        }
                    }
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
                                        | (T::Money, T::Money)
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
                    Builtin::Lookup | Builtin::LookupRequired | Builtin::Decide | Builtin::Calendar => {
                        let kinds: Vec<T> = types.iter().map(|t| t.kind).collect();
                        inferred(crate::host::check_types(builtin, ast, args, &kinds, strict)?, true)
                    }
                    Builtin::Money => {
                        literal_mode_opt(ast, args.get(2))?;
                        inferred(T::Money, true)
                    }
                    Builtin::Amount | Builtin::MinorUnits | Builtin::CurrencyOf => {
                        if strict && !money_ok(arg(0)) {
                            return Err(type_error());
                        }
                        inferred(
                            if builtin == Builtin::CurrencyOf {
                                T::Text
                            } else {
                                T::Number
                            },
                            true,
                        )
                    }
                    Builtin::Multiply | Builtin::Divide => {
                        if strict && !money_ok(arg(0)) {
                            return Err(type_error());
                        }
                        numeric(arg(1), strict)?;
                        literal_mode(ast, args.get(2))?;
                        inferred(T::Money, true)
                    }
                    Builtin::Convert => {
                        if strict && !money_ok(arg(0)) {
                            return Err(type_error());
                        }
                        literal_mode(ast, args.get(3))?;
                        inferred(T::Money, true)
                    }
                    Builtin::FxRate => inferred(T::Number, true),
                    Builtin::Abs | Builtin::Max | Builtin::Min
                        if arg(0).kind == T::Money || (builtin != Builtin::Abs && arg(1).kind == T::Money) =>
                    {
                        if strict && !(money_ok(arg(0)) && (builtin == Builtin::Abs || money_ok(arg(1)))) {
                            return Err(type_error());
                        }
                        inferred(T::Money, true)
                    }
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
