//! Plaintext codec v1 (spec p2/21, Annex A): a value after `StorageType::normalize`, as bytes.
//! Fixed widths keep a `boolean`'s and an integer's length from showing in the column.

use core_catalogs::StorageType;
use serde_json::{Number, Value};

use crate::SealFailure;

/// The codec version the AAD binds.
pub const VERSION: u8 = 1;

/// The storage types an encrypted field may have (spec p2/21 R13); each value is its AAD tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StorageTag {
    /// `string`, UTF-8.
    String = 1,
    /// `text`, UTF-8.
    Text = 2,
    /// `integer`: 8 bytes, big-endian two's complement.
    Integer = 3,
    /// `float`: IEEE 754 binary64, big-endian, finite.
    Float = 4,
    /// `boolean`: one byte, 0 or 1.
    Boolean = 5,
    /// `decimal`: ASCII of the normalized text.
    Decimal = 6,
    /// `date`: ASCII `YYYY-MM-DD`.
    Date = 7,
    /// `datetime`: ASCII of the normalized text, rounded to microseconds.
    Datetime = 8,
    /// `json`: UTF-8 JSON text of the coerced value.
    Json = 9,
    /// `money`: UTF-8 JSON text of the wire object `{amount, currency}`; the amount and the
    /// currency are one value, sealed in one envelope under one field key (spec p10/03 R38).
    Money = 10,
}

impl StorageTag {
    /// The tag of `storage`; `None` for a storage type encryption refuses.
    pub fn of(storage: StorageType) -> Option<Self> {
        Some(match storage {
            StorageType::String => Self::String,
            StorageType::Text => Self::Text,
            StorageType::Integer => Self::Integer,
            StorageType::Float => Self::Float,
            StorageType::Boolean => Self::Boolean,
            StorageType::Decimal => Self::Decimal,
            StorageType::Date => Self::Date,
            StorageType::Datetime => Self::Datetime,
            StorageType::Json => Self::Json,
            StorageType::Money => Self::Money,
            StorageType::Uuid | StorageType::Reference | StorageType::Vector | StorageType::Bytes => return None,
        })
    }
}

/// `value` as plaintext bytes. It answers no value in its error.
pub fn encode(tag: StorageTag, value: &Value) -> Result<Vec<u8>, SealFailure> {
    let text = || match value {
        Value::String(s) => Ok(s.clone().into_bytes()),
        _ => Err(SealFailure::Value),
    };
    match tag {
        StorageTag::String | StorageTag::Text | StorageTag::Date => text(),
        StorageTag::Datetime => match value {
            Value::String(s) => Ok(micros(s).into_bytes()),
            _ => Err(SealFailure::Value),
        },
        StorageTag::Decimal => match value {
            Value::String(s) => Ok(s.clone().into_bytes()),
            Value::Number(n) => Ok(n.to_string().into_bytes()),
            _ => Err(SealFailure::Value),
        },
        StorageTag::Integer => value
            .as_i64()
            .map(|n| n.to_be_bytes().to_vec())
            .ok_or(SealFailure::Value),
        StorageTag::Float => value
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| n.to_be_bytes().to_vec())
            .ok_or(SealFailure::Value),
        StorageTag::Boolean => value.as_bool().map(|b| vec![u8::from(b)]).ok_or(SealFailure::Value),
        StorageTag::Json => serde_json::to_vec(value).map_err(|_| SealFailure::Value),
        StorageTag::Money => match value {
            Value::Object(members) if is_wire(members) => serde_json::to_vec(value).map_err(|_| SealFailure::Value),
            _ => Err(SealFailure::Value),
        },
    }
}

/// Whether `members` are exactly the wire object of a money value: an amount text and a
/// currency code, nothing else.
fn is_wire(members: &serde_json::Map<String, Value>) -> bool {
    members.len() == 2
        && members.get("amount").is_some_and(Value::is_string)
        && members.get("currency").is_some_and(Value::is_string)
}

/// A normalized instant rounded to microseconds, as `timestamptz` keeps it (R2).
fn micros(instant: &str) -> String {
    match instant.parse::<jiff::Timestamp>() {
        Ok(t) => t
            .round(jiff::TimestampRound::new().smallest(jiff::Unit::Microsecond))
            .map_or_else(|_| instant.to_owned(), |t| t.to_string()),
        Err(_) => instant.to_owned(),
    }
}

/// The value of plaintext `bytes`; `None` when they are not exactly one value of `tag`. A
/// `decimal` comes back as its text: the field's own `normalize` gives it its served form.
pub fn decode(tag: StorageTag, bytes: &[u8]) -> Option<Value> {
    let text = || std::str::from_utf8(bytes).ok().map(str::to_owned);
    match tag {
        StorageTag::String | StorageTag::Text => text().map(Value::String),
        StorageTag::Decimal | StorageTag::Date | StorageTag::Datetime => {
            text().filter(|s| !s.is_empty() && s.is_ascii()).map(Value::String)
        }
        StorageTag::Integer => {
            let bytes: [u8; 8] = bytes.try_into().ok()?;
            Some(Value::from(i64::from_be_bytes(bytes)))
        }
        StorageTag::Float => {
            let bytes: [u8; 8] = bytes.try_into().ok()?;
            Number::from_f64(f64::from_be_bytes(bytes)).map(Value::Number)
        }
        StorageTag::Boolean => match bytes {
            [0] => Some(Value::Bool(false)),
            [1] => Some(Value::Bool(true)),
            _ => None,
        },
        StorageTag::Json => serde_json::from_slice(bytes).ok(),
        StorageTag::Money => serde_json::from_slice(bytes)
            .ok()
            .filter(|value: &Value| value.as_object().is_some_and(is_wire)),
    }
}

#[cfg(test)]
mod tests;
