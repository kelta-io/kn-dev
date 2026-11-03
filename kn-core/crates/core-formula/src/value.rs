//! Runtime values and the field-value source.

use std::collections::HashMap;
use std::sync::Arc;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use rust_decimal::Decimal;

use crate::error::{FormulaError, Result};

/// A formula value. Numbers are exact decimals (`rust_decimal`), never binary floats.
#[derive(Debug, Clone)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(Decimal),
    Text(Arc<str>),
    /// A calendar date (no zone). `TODAY()` returns one.
    Date(Date),
    /// An instant. `NOW()` returns one.
    DateTime(Timestamp),
    /// Arrays / objects from the record (multi-picklists, JSON fields, geolocation). Opaque:
    /// they can be compared for equality, blank-checked and turned into text, nothing else.
    Json(Arc<serde_json::Value>),
}

impl Value {
    pub(crate) fn text(s: impl Into<Arc<str>>) -> Value {
        Value::Text(s.into())
    }

    pub(crate) fn number(n: i64) -> Value {
        Value::Number(Decimal::from(n))
    }

    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::Text(_) => "text",
            Value::Date(_) => "date",
            Value::DateTime(_) => "datetime",
            Value::Json(_) => "json",
        }
    }

    /// Converts a JSON value (a record field, a literal in a vector) into a formula value.
    /// Strings stay text — dates arrive as ISO strings and are coerced where a date is needed.
    pub(crate) fn from_json(v: &serde_json::Value) -> Result<Value> {
        Ok(match v {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => Value::Number(json_number_to_decimal(n)?),
            serde_json::Value::String(s) => Value::Text(Arc::from(s.as_str())),
            other => Value::Json(Arc::new(other.clone())),
        })
    }

    /// Converts a result back to JSON. Dates become `YYYY-MM-DD`, instants RFC 3339 UTC with
    /// milliseconds (the shape of JavaScript's `toISOString`), numbers JSON numbers.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Number(d) => decimal_to_json(*d),
            Value::Text(s) => serde_json::Value::String(s.to_string()),
            Value::Date(d) => serde_json::Value::String(format_date(*d)),
            Value::DateTime(t) => serde_json::Value::String(format_timestamp(*t)),
            Value::Json(j) => (**j).clone(),
        }
    }
}

/// Parse the lossless JSON lexical representation without a binary floating-point hop.
pub(crate) fn json_number_to_decimal(n: &serde_json::Number) -> Result<Decimal> {
    let text = n.to_string();
    Decimal::from_str_exact(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .map_err(|_| FormulaError::overflow())
}

/// The JSON boundary preserves decimals with more than fifteen significant digits as text.
pub(crate) fn decimal_to_json(d: Decimal) -> serde_json::Value {
    let normalized = d.normalize();
    let text = format_number(normalized);
    let significant_digits = normalized.mantissa().unsigned_abs().to_string().len();
    if significant_digits <= 15 {
        if let Ok(number) = text.parse::<serde_json::Number>() {
            return serde_json::Value::Number(number);
        }
    }
    serde_json::Value::String(text)
}

/// Canonical text form of a number: shortest decimal, no exponent, no trailing zeros, no `-0`.
/// `5` → `"5"` (Java printed `"5.0"`), `0.1 + 0.2` → `"0.3"`, `1e21` → `"1000000000000000000000"`.
pub(crate) fn format_number(d: Decimal) -> String {
    let n = d.normalize();
    if n.is_zero() { "0".to_string() } else { n.to_string() }
}

pub(crate) fn format_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

pub(crate) fn format_timestamp(t: Timestamp) -> String {
    let z = t.to_zoned(TimeZone::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        z.year(),
        z.month(),
        z.day(),
        z.hour(),
        z.minute(),
        z.second(),
        z.subsec_nanosecond() / 1_000_000
    )
}

/// A source of field values for one evaluation. Missing fields are `Null`.
pub(crate) trait Fields {
    fn get(&self, name: &str) -> Result<Value>;
    fn get_bounded(&self, name: &str, _budget: &mut crate::limits::Budget) -> Result<Value> {
        self.get(name)
    }
}

impl Fields for serde_json::Map<String, serde_json::Value> {
    fn get(&self, name: &str) -> Result<Value> {
        match serde_json::Map::get(self, name) {
            Some(v) => Value::from_json(v),
            None => Ok(Value::Null),
        }
    }
}

impl Fields for HashMap<String, Value> {
    fn get(&self, name: &str) -> Result<Value> {
        Ok(HashMap::get(self, name).cloned().unwrap_or(Value::Null))
    }
}

/// No fields at all.
#[cfg(test)]
pub(crate) struct NoFields;

#[cfg(test)]
impl Fields for NoFields {
    fn get(&self, _name: &str) -> Result<Value> {
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod boundary_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn json_decimal_input_never_round_trips_through_float() {
        let input: serde_json::Number = "1234567890123456.1234567890123".parse().unwrap();
        assert_eq!(
            format_number(json_number_to_decimal(&input).unwrap()),
            "1234567890123456.1234567890123"
        );
    }

    #[test]
    fn json_result_boundary_counts_significant_digits() {
        for (input, expected) in [
            ("123456789012345", serde_json::json!(123456789012345_i64)),
            ("1234567890123456", serde_json::json!("1234567890123456")),
            ("1.2300", serde_json::json!(1.23)),
            ("-0.000", serde_json::json!(0)),
        ] {
            assert_eq!(decimal_to_json(Decimal::from_str_exact(input).unwrap()), expected);
        }
        let tiny = Decimal::from_str_exact("0.0000000000000000000000000001").unwrap();
        assert!(decimal_to_json(tiny).is_number());
    }
}
