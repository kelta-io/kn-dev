//! The 21 built-in functions of both references. `IF`, `AND`, `OR` and `BLANKVALUE` are
//! compiled lazily (only the taken branch runs, D-02); the eager forms here serve direct calls.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use regex::{Regex, RegexBuilder};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};

use crate::coerce::{is_blank, is_ws, to_bool, to_number, to_text, utf16_len};
use crate::env::{Env, to_date};
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Builtin {
    Today,
    Now,
    IsBlank,
    BlankValue,
    If,
    And,
    Or,
    Not,
    Len,
    Contains,
    Upper,
    Lower,
    Trim,
    Text,
    Value,
    Round,
    Abs,
    Max,
    Min,
    Regex,
    DateDiff,
    /// `MONEY(amount, currency [, mode])` (spec p10/03 R20).
    Money,
    /// `AMOUNT(m)`: the exact amount in major units.
    Amount,
    /// `MINORUNITS(m)`.
    MinorUnits,
    /// `CURRENCYOF(m)`.
    CurrencyOf,
    /// `MULTIPLY(m, factor, mode)`.
    Multiply,
    /// `DIVIDE(m, divisor, mode)`.
    Divide,
    /// `CONVERT(m, to, asOf, mode [, source])`.
    Convert,
    /// `FXRATE(from, to, asOf [, source])`.
    FxRate,
    /// The rule-only comparison `ISCHANGED(field)` compiles to: the new value, then the stored one
    /// (kn-dev spec p2/47 R16). Not in [`ALL`]: no expression names it outside a rule.
    IsChanged,
    /// `LOOKUP(...)` after the compile pass (kn-dev spec p10/05): host functions, see [`crate::host`].
    /// Not in [`ALL`]: no expression names the private spelling.
    Lookup,
    /// `LOOKUPREQUIRED(...)` after the compile pass.
    LookupRequired,
    /// `DECIDE(...)` after the compile pass.
    Decide,
    /// `ISWORKINGDAY(...)` and the other calendar functions after the compile pass (kn-dev spec
    /// p10/20 R25): the function's name, its two operands, the calendar or `NULL`, then the tag.
    Calendar,
}

pub(crate) const ALL: [Builtin; 29] = [
    Builtin::Today,
    Builtin::Now,
    Builtin::IsBlank,
    Builtin::BlankValue,
    Builtin::If,
    Builtin::And,
    Builtin::Or,
    Builtin::Not,
    Builtin::Len,
    Builtin::Contains,
    Builtin::Upper,
    Builtin::Lower,
    Builtin::Trim,
    Builtin::Text,
    Builtin::Value,
    Builtin::Round,
    Builtin::Abs,
    Builtin::Max,
    Builtin::Min,
    Builtin::Regex,
    Builtin::DateDiff,
    Builtin::Money,
    Builtin::Amount,
    Builtin::MinorUnits,
    Builtin::CurrencyOf,
    Builtin::Multiply,
    Builtin::Divide,
    Builtin::Convert,
    Builtin::FxRate,
];

impl Builtin {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Builtin::Today => "TODAY",
            Builtin::Now => "NOW",
            Builtin::IsBlank => "ISBLANK",
            Builtin::BlankValue => "BLANKVALUE",
            Builtin::If => "IF",
            Builtin::And => "AND",
            Builtin::Or => "OR",
            Builtin::Not => "NOT",
            Builtin::Len => "LEN",
            Builtin::Contains => "CONTAINS",
            Builtin::Upper => "UPPER",
            Builtin::Lower => "LOWER",
            Builtin::Trim => "TRIM",
            Builtin::Text => "TEXT",
            Builtin::Value => "VALUE",
            Builtin::Round => "ROUND",
            Builtin::Abs => "ABS",
            Builtin::Max => "MAX",
            Builtin::Min => "MIN",
            Builtin::Regex => "REGEX",
            Builtin::DateDiff => "DATEDIFF",
            Builtin::Money => "MONEY",
            Builtin::Amount => "AMOUNT",
            Builtin::MinorUnits => "MINORUNITS",
            Builtin::CurrencyOf => "CURRENCYOF",
            Builtin::Multiply => "MULTIPLY",
            Builtin::Divide => "DIVIDE",
            Builtin::Convert => "CONVERT",
            Builtin::FxRate => "FXRATE",
            Builtin::IsChanged => "__ISCHANGED",
            Builtin::Lookup => "__LOOKUP",
            Builtin::LookupRequired => "__LOOKUPREQUIRED",
            Builtin::Decide => "__DECIDE",
            Builtin::Calendar => "__CALENDAR",
        }
    }

    /// Minimum argument count; extra arguments are ignored (both references), fewer is an
    /// arity error — raised at compile time, so `validate` catches it (D-12).
    pub(crate) fn min_args(self) -> usize {
        match self {
            Builtin::Today
            | Builtin::Now
            | Builtin::IsBlank
            | Builtin::And
            | Builtin::Or
            | Builtin::Len
            | Builtin::Upper
            | Builtin::Lower
            | Builtin::Trim
            | Builtin::Text
            | Builtin::Value => 0,
            Builtin::Not | Builtin::Abs | Builtin::Amount | Builtin::MinorUnits | Builtin::CurrencyOf => 1,
            Builtin::Money => 2,
            Builtin::Multiply | Builtin::Divide | Builtin::FxRate => 3,
            Builtin::Convert => 4,
            Builtin::BlankValue
            | Builtin::Contains
            | Builtin::Round
            | Builtin::Max
            | Builtin::Min
            | Builtin::Regex
            | Builtin::DateDiff
            | Builtin::IsChanged => 2,
            Builtin::If | Builtin::Decide => 3,
            Builtin::Lookup | Builtin::LookupRequired => 6,
            Builtin::Calendar => 5,
        }
    }

    pub(crate) fn lookup(upper_name: &str) -> Option<Builtin> {
        ALL.iter()
            .copied()
            .chain([
                Builtin::Lookup,
                Builtin::LookupRequired,
                Builtin::Decide,
                Builtin::Calendar,
            ])
            .find(|b| b.name() == upper_name)
    }

    /// [`Self::lookup`] inside a validation rule, where the prior-value comparison resolves too.
    pub(crate) fn lookup_rule(upper_name: &str) -> Option<Builtin> {
        if upper_name == Builtin::IsChanged.name() {
            Some(Builtin::IsChanged)
        } else {
            Self::lookup(upper_name)
        }
    }

    pub(crate) fn arity_error(self) -> FormulaError {
        let n = self.min_args();
        let noun = if n == 1 { "argument" } else { "arguments" };
        FormulaError::new(ErrorKind::Arity, format!("{} requires {n} {noun}", self.name()))
    }

    /// Bound input scanning and generated text before allocating built-in results.
    pub(crate) fn call_bounded(
        self,
        args: &[Value],
        env: &Env,
        regexes: &RegexCache,
        budget: &mut crate::limits::Budget,
    ) -> Result<Value> {
        if args.len() < self.min_args() {
            return Err(self.arity_error());
        }
        let first = args.first().unwrap_or(&Value::Null);
        match self {
            Builtin::Text | Builtin::Upper | Builtin::Lower | Builtin::Trim | Builtin::Len => {
                if matches!(first, Value::Null) {
                    return Ok(match self {
                        Builtin::Text => Value::text("null"),
                        Builtin::Len => Value::number(0),
                        _ => Value::Null,
                    });
                }
                let text = crate::text::input_text(first, budget)?;
                let result = match self {
                    Builtin::Len => return Ok(Value::number(utf16_len(&text) as i64)),
                    Builtin::Upper => {
                        let length = text.chars().flat_map(char::to_uppercase).map(char::len_utf8).sum();
                        budget.output(length)?;
                        text.to_uppercase()
                    }
                    Builtin::Lower => {
                        let length = text.chars().flat_map(char::to_lowercase).map(char::len_utf8).sum();
                        budget.output(length)?;
                        text.to_lowercase()
                    }
                    Builtin::Trim => {
                        let trimmed = text.trim_matches(is_ws);
                        budget.output(trimmed.len())?;
                        trimmed.to_string()
                    }
                    _ => {
                        budget.output(text.len())?;
                        text.into_owned()
                    }
                };
                Ok(Value::text(result))
            }
            Builtin::Contains | Builtin::Regex => {
                let text = if matches!(first, Value::Null) {
                    std::borrow::Cow::Borrowed("")
                } else {
                    crate::text::input_text(first, budget)?
                };
                let second = &args[1];
                let pattern = if matches!(second, Value::Null) {
                    std::borrow::Cow::Borrowed("")
                } else {
                    crate::text::input_text(second, budget)?
                };
                Ok(Value::Bool(if self == Builtin::Contains {
                    text.contains(pattern.as_ref())
                } else {
                    regexes.get(&pattern)?.is_match(&text)
                }))
            }
            _ => {
                for value in args {
                    if let Value::Text(text) = value {
                        budget.work(text.len())?;
                    }
                }
                self.call(args, env, regexes)
            }
        }
    }

    /// Eager call with already-evaluated arguments.
    pub(crate) fn call(self, args: &[Value], env: &Env, regexes: &RegexCache) -> Result<Value> {
        if args.len() < self.min_args() {
            return Err(self.arity_error());
        }
        let a0 = args.first().unwrap_or(&Value::Null);
        if let Some(result) = crate::money_fns::call(self, args, env) {
            return result;
        }
        if let Some(result) = crate::host::call(self, args, env) {
            return result;
        }
        Ok(match self {
            Builtin::Today => Value::Date(env.today()),
            Builtin::Now => Value::DateTime(env.now),
            Builtin::IsBlank => Value::Bool(args.is_empty() || is_blank(a0)),
            Builtin::BlankValue => {
                if is_blank(a0) {
                    args[1].clone()
                } else {
                    a0.clone()
                }
            }
            Builtin::If => {
                if to_bool(a0) {
                    args[1].clone()
                } else {
                    args[2].clone()
                }
            }
            Builtin::And => Value::Bool(args.iter().all(to_bool)),
            Builtin::Or => Value::Bool(args.iter().any(to_bool)),
            Builtin::Not => Value::Bool(!to_bool(a0)),
            Builtin::Len => match a0 {
                Value::Null => Value::number(0),
                v => Value::number(utf16_len(&to_text(v)) as i64),
            },
            Builtin::Contains => {
                let text = text_or_empty(a0);
                let search = text_or_empty(&args[1]);
                Value::Bool(text.contains(search.as_str()))
            }
            Builtin::Upper => map_text(a0, |s| s.to_uppercase()),
            Builtin::Lower => map_text(a0, |s| s.to_lowercase()),
            Builtin::Trim => map_text(a0, |s| s.trim_matches(is_ws).to_string()),
            Builtin::Text => match a0 {
                Value::Null => Value::text("null"),
                v => Value::text(to_text(v)),
            },
            Builtin::Value => Value::Number(to_number(a0)?),
            Builtin::Round => Value::Number(round_half_up(to_number(a0)?, places(&args[1])?)?),
            Builtin::Abs => Value::Number(to_number(a0)?.abs()),
            Builtin::Max => Value::Number(to_number(a0)?.max(to_number(&args[1])?)),
            Builtin::Min => Value::Number(to_number(a0)?.min(to_number(&args[1])?)),
            Builtin::Regex => {
                let text = text_or_empty(a0);
                let pattern = text_or_empty(&args[1]);
                Value::Bool(regexes.get(&pattern)?.is_match(&text))
            }
            Builtin::IsChanged => Value::Bool(!crate::coerce::equals(a0, &args[1], env)),
            Builtin::Money
            | Builtin::Amount
            | Builtin::MinorUnits
            | Builtin::CurrencyOf
            | Builtin::Multiply
            | Builtin::Divide
            | Builtin::Convert
            | Builtin::FxRate => return Err(FormulaError::type_err("Money function misrouted")),
            Builtin::Lookup | Builtin::LookupRequired | Builtin::Decide | Builtin::Calendar => {
                return Err(FormulaError::type_err("Host function misrouted"));
            }
            Builtin::DateDiff => {
                let d1 = to_date(a0, env)?;
                let d2 = to_date(&args[1], env)?;
                let span = d2
                    .until(d1)
                    .map_err(|e| FormulaError::new(ErrorKind::InvalidDate, e.to_string()))?;
                Value::number(span.get_days() as i64)
            }
        })
    }
}

fn text_or_empty(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        v => to_text(v),
    }
}

fn map_text(v: &Value, f: impl Fn(&str) -> String) -> Value {
    match v {
        Value::Null => Value::Null,
        v => Value::text(f(&to_text(v))),
    }
}

fn places(v: &Value) -> Result<i64> {
    let d = to_number(v)?.trunc();
    Ok(d.to_i64()
        .unwrap_or(if d.is_sign_negative() { i64::MIN } else { i64::MAX }))
}

/// Exact `ROUND`, with midpoint ties away from zero for either sign.
pub(crate) fn round_half_up(n: Decimal, places: i64) -> Result<Decimal> {
    let strategy = RoundingStrategy::MidpointAwayFromZero;
    if places >= 0 {
        if places > 28 {
            return Ok(n);
        }
        return Ok(n.round_dp_with_strategy(places as u32, strategy));
    }
    let p = places.unsigned_abs();
    if p > 28 {
        return Ok(Decimal::ZERO);
    }
    let factor = Decimal::from_i128_with_scale(10i128.pow(p as u32), 0);
    let q = n.checked_div(factor).ok_or_else(FormulaError::overflow)?;
    q.round_dp_with_strategy(0, strategy)
        .checked_mul(factor)
        .ok_or_else(FormulaError::overflow)
}

/// Compiled `REGEX` patterns. Whole-string match (`^(?:p)$`, Java `String.matches`
/// semantics; the TS `^p$` broke on alternation — D-11). The `regex` crate is linear-time, so a
/// tenant pattern cannot ReDoS the server (Java's backtracking engine could); lookaround and
/// back-references are rejected as invalid.
#[derive(Default)]
pub(crate) struct RegexCache {
    map: Mutex<HashMap<String, Arc<Regex>>>,
}

const REGEX_CACHE_MAX: usize = 256;
const REGEX_SIZE_LIMIT: usize = 1 << 20;

impl RegexCache {
    pub(crate) fn get(&self, pattern: &str) -> Result<Arc<Regex>> {
        if let Some(r) = self.map.lock().map_err(|_| poisoned())?.get(pattern) {
            return Ok(r.clone());
        }
        let invalid = |_: regex::Error| FormulaError::new(ErrorKind::InvalidRegex, "Invalid regular expression");
        // Validate the pattern on its own first, so `a)|(b` cannot escape the anchoring group.
        RegexBuilder::new(pattern)
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
            .map_err(invalid)?;
        let re = RegexBuilder::new(&format!("^(?:{pattern})$"))
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
            .map_err(invalid)?;
        let re = Arc::new(re);
        let mut map = self.map.lock().map_err(|_| poisoned())?;
        if map.len() >= REGEX_CACHE_MAX {
            map.clear();
        }
        map.insert(pattern.to_string(), re.clone());
        Ok(re)
    }
}

fn poisoned() -> FormulaError {
    FormulaError::new(ErrorKind::Limit, "regex cache poisoned")
}
