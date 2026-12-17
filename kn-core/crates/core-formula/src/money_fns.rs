//! The money functions of the formula language (kn-dev spec p10/03 R17-R22), called from
//! [`crate::builtins::Builtin::call`].

use rust_decimal::Decimal;

use crate::builtins::Builtin;
use crate::coerce::to_number;
use crate::env::{Env, to_date};
use crate::error::{ErrorKind, FormulaError, Result};
use crate::money::{Mode, Money, RateError, resolve_rate};
use crate::value::{Value, format_date};

fn err(kind: ErrorKind, message: &str) -> FormulaError {
    FormulaError::new(kind, message)
}

fn money(v: &Value) -> Result<Option<&Money>> {
    match v {
        Value::Null => Ok(None),
        Value::Money(m) => Ok(Some(m)),
        _ => Err(FormulaError::type_err("Expected a money value")),
    }
}

fn text(v: &Value) -> Result<&str> {
    match v {
        Value::Text(s) => Ok(s),
        _ => Err(FormulaError::type_err("Expected text")),
    }
}

fn mode(v: &Value) -> Result<Mode> {
    match v {
        Value::Text(s) => Mode::parse(s).ok_or_else(|| err(ErrorKind::MoneyRoundingMode, "Unknown rounding mode")),
        _ => Err(err(ErrorKind::MoneyRoundingMode, "A rounding mode is a literal")),
    }
}

fn table(env: &Env) -> Result<&std::collections::BTreeMap<String, u8>> {
    env.currencies
        .as_deref()
        .ok_or_else(|| err(ErrorKind::MoneyCurrenciesUnavailable, "No currency table was supplied"))
}

fn exponent(env: &Env, code: &str) -> Result<u8> {
    table(env)?
        .get(code)
        .copied()
        .ok_or_else(|| err(ErrorKind::MoneyCurrency, "Unknown currency"))
}

/// The day an `asOf` argument names, as `YYYY-MM-DD`.
fn as_of(v: &Value, env: &Env) -> Result<String> {
    to_date(v, env).map(format_date)
}

struct Resolved {
    rate: Decimal,
    inverse: bool,
}

fn rate_for(env: &Env, from: &str, to: &str, day: &str, source: Option<&Value>) -> Result<Resolved> {
    let source = match source {
        None | Some(Value::Null) => None,
        Some(v) => Some(text(v)?),
    };
    let found =
        resolve_rate(&env.rates, from, to, day, source, env.default_source.as_deref()).map_err(|e| match e {
            RateError::NotFound => err(ErrorKind::FxRateNotFound, "No exchange rate is valid for that day"),
            RateError::SourceRequired => err(ErrorKind::FxSourceRequired, "No exchange-rate source was named"),
        })?;
    let rate = Decimal::from_str_exact(&found.rate).map_err(|_| FormulaError::overflow())?;
    Ok(Resolved {
        rate,
        inverse: found.inverse,
    })
}

/// `None` when `function` is not a money function and its first argument is not money.
pub(crate) fn call(function: Builtin, args: &[Value], env: &Env) -> Option<Result<Value>> {
    let a0 = args.first().unwrap_or(&Value::Null);
    let is_money = |v: &Value| matches!(v, Value::Money(_));
    match function {
        Builtin::Abs | Builtin::Max | Builtin::Min if is_money(a0) || args.get(1).is_some_and(is_money) => {
            Some(fold(function, a0, &args[1.min(args.len() - 1)..]))
        }
        Builtin::Money
        | Builtin::Amount
        | Builtin::MinorUnits
        | Builtin::CurrencyOf
        | Builtin::Multiply
        | Builtin::Divide
        | Builtin::Convert
        | Builtin::FxRate => Some(run(function, args, env)),
        _ => None,
    }
}

fn fold(function: Builtin, a0: &Value, rest: &[Value]) -> Result<Value> {
    let Some(a) = money(a0)? else {
        return Ok(Value::Null);
    };
    if function == Builtin::Abs {
        return Ok(Value::Money(
            a.with_minor(a.minor.checked_abs().ok_or_else(FormulaError::overflow)?),
        ));
    }
    let Some(b) = rest.first().map(money).transpose()?.flatten() else {
        return Ok(Value::Null);
    };
    a.same_currency(b)?;
    let pick = if function == Builtin::Max {
        a.minor.max(b.minor)
    } else {
        a.minor.min(b.minor)
    };
    Ok(Value::Money(a.with_minor(pick)))
}

fn run(function: Builtin, args: &[Value], env: &Env) -> Result<Value> {
    let a0 = &args[0];
    match function {
        Builtin::Money => {
            if matches!(a0, Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let code = text(&args[1])?;
            let exp = exponent(env, code)?;
            let amount = to_number(a0)?;
            let rounding = match args.get(2) {
                None | Some(Value::Null) => None,
                Some(v) => Some(mode(v)?),
            };
            Money::from_amount(amount, code, exp, rounding).map(Value::Money)
        }
        Builtin::Amount => Ok(money(a0)?.map_or(Value::Null, |m| Value::Number(m.amount().normalize()))),
        Builtin::MinorUnits => Ok(money(a0)?.map_or(Value::Null, |m| Value::Number(Decimal::from(m.minor)))),
        Builtin::CurrencyOf => Ok(money(a0)?.map_or(Value::Null, |m| Value::text(m.code.clone()))),
        Builtin::Multiply | Builtin::Divide => {
            let rounding = mode(&args[2])?;
            let Some(m) = money(a0)? else {
                return Ok(Value::Null);
            };
            if matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let n = to_number(&args[1])?;
            let out = if function == Builtin::Multiply {
                m.multiply(n, rounding)?
            } else {
                m.divide(n, rounding)?
            };
            Ok(Value::Money(out))
        }
        Builtin::Convert => {
            let rounding = mode(&args[3])?;
            let Some(m) = money(a0)? else {
                return Ok(Value::Null);
            };
            if matches!(args[2], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let to = text(&args[1])?;
            let to_exp = exponent(env, to)?;
            if *m.code == *to {
                return Ok(Value::Money(m.clone()));
            }
            let day = as_of(&args[2], env)?;
            let found = rate_for(env, &m.code, to, &day, args.get(4))?;
            m.convert(to, to_exp, found.rate, found.inverse, rounding)
                .map(Value::Money)
        }
        _ => {
            // FXRATE(from, to, asOf [, source])
            if args[..3].iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (from, to) = (text(&args[0])?, text(&args[1])?);
            if from == to {
                return Ok(Value::number(1));
            }
            let day = as_of(&args[2], env)?;
            let found = rate_for(env, from, to, &day, args.get(3))?;
            let rate = if found.inverse {
                crate::money::reciprocal(found.rate)?
            } else {
                found.rate.normalize()
            };
            Ok(Value::Number(rate))
        }
    }
}

/// Binary operators with a money operand: `+`, `-` (same currency), `*` and `/` (refused unless
/// it is the ratio of two amounts of one currency).
pub(crate) fn binary(op: crate::ast::BinOp, l: &Value, r: &Value) -> Result<Value> {
    use crate::ast::BinOp;
    match (l, r) {
        (Value::Null, _) | (_, Value::Null) if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Div) => Ok(Value::Null),
        (Value::Money(a), Value::Money(b)) => match op {
            BinOp::Add | BinOp::Sub => {
                a.same_currency(b)?;
                let minor = if op == BinOp::Add {
                    a.minor.checked_add(b.minor)
                } else {
                    a.minor.checked_sub(b.minor)
                };
                Ok(Value::Money(a.with_minor(minor.ok_or_else(FormulaError::overflow)?)))
            }
            BinOp::Div => a.ratio(b).map(Value::Number),
            _ => Err(err(
                ErrorKind::MoneyRoundingRequired,
                "Multiplying money needs an explicit rounding mode",
            )),
        },
        _ if matches!(op, BinOp::Mul | BinOp::Div) => Err(err(
            ErrorKind::MoneyRoundingRequired,
            "Multiplying or dividing money needs an explicit rounding mode: use MULTIPLY or DIVIDE",
        )),
        _ => Err(FormulaError::type_err("Cannot combine money with another type")),
    }
}
