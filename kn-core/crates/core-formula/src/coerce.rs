//! Coercion, equality and ordering — the semantics that decide most cross-implementation drift.
//! Each rule names the divergence (D-xx in RESULT.md) it settles.

use std::cmp::Ordering;

use rust_decimal::Decimal;

use crate::env::{self, Env};
use crate::error::{FormulaError, Result};
use crate::value::{Value, format_date, format_number, format_timestamp};

/// Whitespace for the parser, `TRIM` and `ISBLANK`: exactly ECMAScript `WhiteSpace` ∪
/// `LineTerminator` — what `String.prototype.trim` strips, so the TS reference's behavior
/// carries over (D-14). Java mixed three definitions (`trim()` strips every char ≤ U+0020
/// including control characters; `isBlank()`/`isWhitespace()` exclude NBSP).
pub(crate) fn is_ws(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// Number coercion. `null` → 0 (both references). Text must be a decimal literal, optionally
/// signed, with optional exponent and surrounding whitespace (D-04): `""`, `"0x10"`, `"NaN"`,
/// `"Infinity"`, `"5d"` are errors. Booleans, dates and JSON are errors (D-03; TS made
/// `true` 1).
pub(crate) fn to_number(v: &Value) -> Result<Decimal> {
    match v {
        Value::Null => Ok(Decimal::ZERO),
        Value::Number(d) => Ok(*d),
        Value::Text(s) => parse_number_text(s).ok_or_else(|| FormulaError::type_err("Cannot convert value to number")),
        _ => Err(FormulaError::type_err("Cannot convert value to number")),
    }
}

pub(crate) fn parse_number_text(s: &str) -> Option<Decimal> {
    let t = s.trim_matches(is_ws);
    let b = t.as_bytes();
    if b.is_empty() {
        return None;
    }
    // Shape check: [+-]? digits? (. digits?)? ([eE] [+-]? digits)? with at least one mantissa digit.
    let mut i = 0;
    if b[i] == b'+' || b[i] == b'-' {
        i += 1;
    }
    let mant_start = i;
    let mut digits = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    let mant_end = i;
    let mut exp = false;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        exp = true;
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let e0 = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == e0 {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    let mut mantissa = t[..mant_end].to_string();
    // rust_decimal does not take "1." or ".5" / "-.5"; normalise them.
    if mantissa.ends_with('.') {
        mantissa.pop();
    }
    let sign_len = mant_start;
    if mantissa[sign_len..].starts_with('.') {
        mantissa.insert(sign_len, '0');
    }
    if mantissa.starts_with('+') {
        mantissa.remove(0);
    }
    if exp {
        let e: i64 = t[mant_end + 1..].parse().ok()?;
        let base = Decimal::from_str_exact(&mantissa).ok()?;
        return scale_by_pow10(base, e);
    }
    Decimal::from_str_exact(&mantissa).ok()
}

fn scale_by_pow10(base: Decimal, e: i64) -> Option<Decimal> {
    if base.is_zero() {
        return Some(Decimal::ZERO);
    }
    let ten = Decimal::from(10);
    let mut v = base;
    if e >= 0 {
        if e > 60 {
            return None;
        }
        for _ in 0..e {
            v = v.checked_mul(ten)?;
        }
    } else {
        if e < -60 {
            return Some(Decimal::ZERO);
        }
        for _ in 0..(-e) {
            v = v.checked_div(ten)?;
        }
    }
    Some(v)
}

/// Truthiness: `null` false, numbers ≠ 0, text only `"true"` (any ASCII case). Both refs agree.
pub(crate) fn to_bool(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(d) => !d.is_zero(),
        Value::Text(s) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// Text form used by `+` concatenation, `LEN`, `CONTAINS`, `UPPER`, `TEXT`, `REGEX` (D-01).
pub(crate) fn to_text(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(d) => format_number(*d),
        Value::Text(s) => s.to_string(),
        Value::Date(d) => format_date(*d),
        Value::DateTime(t) => format_timestamp(*t),
        Value::Json(j) => j.to_string(),
        Value::Money(m) => format!("{} {}", m.amount_text(), m.code),
    }
}

/// `ISBLANK` / `BLANKVALUE`: null, or text that is empty or all whitespace.
pub(crate) fn is_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Text(s) => s.chars().all(is_ws),
        _ => false,
    }
}

/// `=` / `==` and `!=` / `<>`.
pub(crate) fn equals(a: &Value, b: &Value, env: &Env) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::Text(x), Value::Text(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Date(x), Value::Date(y)) => x == y,
        (Value::DateTime(x), Value::DateTime(y)) => x == y,
        // D-09: a date equals the ISO text of that date (TS compared strings; Java's
        // LocalDate.equals(String) was always false).
        (Value::Date(d), Value::Text(s)) | (Value::Text(s), Value::Date(d)) => {
            env::parse_date_text(s).is_some_and(|p| p == *d)
        }
        (Value::DateTime(_), _) | (_, Value::DateTime(_)) | (Value::Date(_), _) | (_, Value::Date(_)) => {
            match (env::to_timestamp(a, env), env::to_timestamp(b, env)) {
                (Ok(x), Ok(y)) => x == y,
                _ => false,
            }
        }
        (Value::Json(x), Value::Json(y)) => x == y,
        (Value::Money(x), Value::Money(y)) => x == y,
        // Number vs text, boolean vs number, … are never equal (both references agree).
        _ => false,
    }
}

/// `<`, `<=`, `>`, `>=`. Null on either side compares as equal (both references: so
/// `null >= 0` is true and `null > 0` false).
pub(crate) fn compare(a: &Value, b: &Value, env: &Env) -> Result<Ordering> {
    Ok(match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ordering::Equal,
        (Value::Number(x), Value::Number(y)) => x.cmp(y),
        // D-06: numeric text compares numerically with a number (TS); Java threw
        // ClassCastException.
        (Value::Number(x), Value::Text(_)) => x.cmp(&to_number(b)?),
        (Value::Text(_), Value::Number(y)) => to_number(a)?.cmp(y),
        // D-07: UTF-16 code-unit order, which is what both String.compareTo and JS `<` use.
        (Value::Text(x), Value::Text(y)) => x.encode_utf16().cmp(y.encode_utf16()),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Money(x), Value::Money(y)) => {
            x.same_currency(y)?;
            x.minor.cmp(&y.minor)
        }
        (Value::Date(x), Value::Date(y)) => x.cmp(y),
        // D-08: a date/instant against ISO text parses the text (TS compared strings; Java threw).
        (Value::Date(d), Value::Text(s)) if env::parse_date_text(s).is_some() => d.cmp(&text_date(s)?),
        (Value::Text(s), Value::Date(d)) if env::parse_date_text(s).is_some() => text_date(s)?.cmp(d),
        (Value::DateTime(_) | Value::Date(_), Value::DateTime(_) | Value::Date(_) | Value::Text(_))
        | (Value::Text(_), Value::DateTime(_) | Value::Date(_)) => {
            env::to_timestamp(a, env)?.cmp(&env::to_timestamp(b, env)?)
        }
        _ => {
            return Err(FormulaError::type_err(format!(
                "Cannot compare {} with {}",
                a.type_name(),
                b.type_name()
            )));
        }
    })
}

fn text_date(s: &str) -> Result<jiff::civil::Date> {
    env::parse_date_text(s).ok_or_else(|| {
        FormulaError::new(
            crate::error::ErrorKind::InvalidDate,
            format!("Cannot convert to date: {s}"),
        )
    })
}

/// UTF-16 length, the unit both references count in (`String.length()` / `.length`).
pub(crate) fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}
