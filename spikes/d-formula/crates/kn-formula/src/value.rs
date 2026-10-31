//! Runtime values and the field-value source.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::error::{FormulaError, Result};

/// A formula value. Numbers are exact decimals (`rust_decimal`), never binary floats.
#[derive(Debug, Clone)]
pub enum Value {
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
    pub fn text(s: impl Into<Arc<str>>) -> Value {
        Value::Text(s.into())
    }

    pub fn number(n: i64) -> Value {
        Value::Number(Decimal::from(n))
    }

    pub fn type_name(&self) -> &'static str {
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
    pub fn from_json(v: &serde_json::Value) -> Result<Value> {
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
    pub fn to_json(&self) -> serde_json::Value {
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

/// JSON number → decimal. Integers are exact. Floats go through their shortest round-trip
/// decimal form (`0.1` stays `0.1`, not `0.1000000000000000055…`), which is also what a
/// browser's `JSON.stringify` produces, so browser and server read the same decimal.
pub fn json_number_to_decimal(n: &serde_json::Number) -> Result<Decimal> {
    if let Some(i) = n.as_i64() {
        return Ok(Decimal::from(i));
    }
    if let Some(u) = n.as_u64() {
        return Ok(Decimal::from(u));
    }
    let f = n.as_f64().ok_or_else(FormulaError::overflow)?;
    f64_to_decimal(f)
}

pub fn f64_to_decimal(f: f64) -> Result<Decimal> {
    if !f.is_finite() {
        return Err(FormulaError::overflow());
    }
    let shortest = format!("{f}");
    if let Ok(d) = Decimal::from_str(&shortest) {
        return Ok(d);
    }
    // Very small magnitudes: Display prints more than 28 fractional digits.
    Decimal::from_scientific(&format!("{f:e}")).map_err(|_| FormulaError::overflow())
}

pub fn decimal_to_json(d: Decimal) -> serde_json::Value {
    let n = d.normalize();
    if n.scale() == 0
        && let Some(i) = n.to_i64()
    {
        return serde_json::Value::Number(i.into());
    }
    match n.to_f64().and_then(serde_json::Number::from_f64) {
        Some(num) => serde_json::Value::Number(num),
        None => serde_json::Value::String(format_number(n)),
    }
}

/// Canonical text form of a number: shortest decimal, no exponent, no trailing zeros, no `-0`.
/// `5` → `"5"` (Java printed `"5.0"`), `0.1 + 0.2` → `"0.3"`, `1e21` → `"1000000000000000000000"`.
pub fn format_number(d: Decimal) -> String {
    let n = d.normalize();
    if n.is_zero() {
        "0".to_string()
    } else {
        n.to_string()
    }
}

pub fn format_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

pub fn format_timestamp(t: Timestamp) -> String {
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
pub trait Fields {
    fn get(&self, name: &str) -> Result<Value>;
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
pub struct NoFields;

impl Fields for NoFields {
    fn get(&self, _name: &str) -> Result<Value> {
        Ok(Value::Null)
    }
}
