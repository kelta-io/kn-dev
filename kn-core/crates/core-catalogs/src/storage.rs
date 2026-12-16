//! The closed set of storage types (spec p1/03 → Field-type catalog contract; C7). Code works per
//! storage type: one coercer, one acceptance check, one normal form and one column mapper each.
//! Nothing switches on a field-type key; a field type is catalog data over one of these.
//! Adding a storage type is a kn-core release (Q3).

use std::fmt;

use std::str::FromStr as _;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use rust_decimal::{Decimal, RoundingStrategy};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

/// A column kind a field type is built on (Appendix B).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StorageType {
    /// `TEXT` (`TEXT[]` with `many`); `maxLength` is a validator rule.
    String,
    /// `TEXT`.
    Text,
    /// `INTEGER` (`bits: 32`) or `BIGINT` (`bits: 64`).
    Integer,
    /// `DOUBLE PRECISION`.
    Float,
    /// `NUMERIC(precision, scale)`.
    Decimal,
    /// `BOOLEAN`.
    Boolean,
    /// `DATE`.
    Date,
    /// `TIMESTAMPTZ`.
    Datetime,
    /// `JSONB`.
    Json,
    /// `UUID`.
    Uuid,
    /// `vector(dimension)`.
    Vector,
    /// `BYTEA`, never served.
    Bytes,
    /// `UUID` with a composite foreign key to the target's table.
    Reference,
    /// A money amount (spec p10/03 C1): two columns, `bigint` minor units and `character(3)`
    /// currency code, written and read as one `{amount, currency}` object.
    Money,
}

impl StorageType {
    /// Every storage type, in declaration order.
    pub const ALL: [StorageType; 14] = [
        StorageType::String,
        StorageType::Text,
        StorageType::Integer,
        StorageType::Float,
        StorageType::Decimal,
        StorageType::Boolean,
        StorageType::Date,
        StorageType::Datetime,
        StorageType::Json,
        StorageType::Uuid,
        StorageType::Vector,
        StorageType::Bytes,
        StorageType::Reference,
        StorageType::Money,
    ];

    /// The name in package and catalog files.
    pub fn as_str(self) -> &'static str {
        match self {
            StorageType::String => "string",
            StorageType::Text => "text",
            StorageType::Integer => "integer",
            StorageType::Float => "float",
            StorageType::Decimal => "decimal",
            StorageType::Boolean => "boolean",
            StorageType::Date => "date",
            StorageType::Datetime => "datetime",
            StorageType::Json => "json",
            StorageType::Uuid => "uuid",
            StorageType::Vector => "vector",
            StorageType::Bytes => "bytes",
            StorageType::Reference => "reference",
            StorageType::Money => "money",
        }
    }

    /// The Postgres column type, as `format_type` prints it (spec p1/02 conventions: `text`,
    /// `timestamptz`, `uuid`; C28).
    pub fn column_type(self, config: &StorageConfig) -> String {
        match self {
            StorageType::String if config.many => "text[]".into(),
            StorageType::String | StorageType::Text => "text".into(),
            StorageType::Integer if config.bits() == 64 => "bigint".into(),
            StorageType::Integer => "integer".into(),
            StorageType::Float => "double precision".into(),
            StorageType::Decimal => format!("numeric({},{})", config.precision(), config.scale()),
            StorageType::Boolean => "boolean".into(),
            StorageType::Date => "date".into(),
            StorageType::Datetime => "timestamp with time zone".into(),
            StorageType::Json => "jsonb".into(),
            StorageType::Uuid | StorageType::Reference => "uuid".into(),
            StorageType::Vector => format!("vector({})", config.dimension.unwrap_or(DEFAULT_DIMENSION)),
            StorageType::Bytes => "bytea".into(),
            StorageType::Money => "bigint".into(),
        }
    }

    /// Coerces a value before validation (R13): numeric strings become numbers, `"true"` and
    /// `"false"` (any case, trimmed) booleans, date and date-time strings their normal form. A
    /// value that cannot be coerced is returned as sent, and the type check reports it.
    pub fn coerce(self, config: &StorageConfig, value: Value) -> Value {
        match (self, &value) {
            (StorageType::Integer, Value::Number(n)) => integral_number(n, config.bits()).map_or(value, Value::from),
            (StorageType::Integer, Value::String(s)) => {
                let s = s.trim();
                match s.parse::<i64>() {
                    Ok(i) if in_range(i, config.bits()) => Value::from(i),
                    Ok(_) => value,
                    Err(_) => integral(parse_double(s), config.bits()).map_or(value, Value::from),
                }
            }
            (StorageType::Decimal, Value::String(_) | Value::Number(_)) => {
                decimal_value(config, &value).map_or(value, |d| decimal_json(&d))
            }
            (StorageType::Float, Value::String(s)) => parse_double(s.trim())
                .and_then(Number::from_f64)
                .map_or(value, Value::Number),
            (StorageType::Boolean, Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => value,
            },
            (StorageType::Date, Value::String(s)) => {
                parse_date(s.trim()).map_or(value, |d| Value::String(d.to_string()))
            }
            (StorageType::Datetime, Value::String(s)) => {
                parse_instant(s.trim()).map_or(value, |t| Value::String(instant_string(t)))
            }
            _ => value,
        }
    }

    /// A spreadsheet cell's text as this storage type's JSON value, before [`Self::coerce`]
    /// (kn-dev spec p6/09 C8): a multi-value string's values split on `;`, a JSON or vector
    /// column's JSON text parsed; every other type keeps the text, which the coercer reads
    /// (numbers with `.`, `true`/`false`, ISO dates and RFC 3339 instants, a reference's id). Text
    /// that does not convert is kept, and the write's type check refuses it.
    pub fn from_text(self, config: &StorageConfig, text: &str) -> Value {
        match self {
            StorageType::String if config.many => {
                Value::Array(text.split(';').map(|item| Value::String(item.to_owned())).collect())
            }
            StorageType::Money => crate::money::from_text(text),
            StorageType::Json | StorageType::Vector => {
                serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
            }
            _ => Value::String(text.to_owned()),
        }
    }

    /// Whether a non-null value has an accepted JSON form for this storage type (R12). Call it on
    /// the coerced value.
    pub fn accepts(self, config: &StorageConfig, value: &Value) -> bool {
        match self {
            StorageType::String if config.many => {
                value.as_array().is_some_and(|items| items.iter().all(Value::is_string))
            }
            StorageType::String | StorageType::Text | StorageType::Bytes | StorageType::Reference => value.is_string(),
            StorageType::Integer => value
                .as_number()
                .is_some_and(|n| integral_number(n, config.bits()).is_some()),
            StorageType::Float => value.is_number(),
            // A number, or the exact text of a value a double cannot hold (`decimal_json`'s form).
            StorageType::Decimal => match value {
                Value::Number(_) => decimal_value(config, value).is_some(),
                Value::String(_) => decimal_value(config, value).is_some_and(|d| decimal_json(&d) == *value),
                _ => false,
            },
            StorageType::Boolean => value.is_boolean(),
            StorageType::Date => value.as_str().is_some_and(|s| parse_date(s).is_some()),
            StorageType::Datetime => value.as_str().is_some_and(|s| parse_instant(s).is_some()),
            StorageType::Json => !value.is_null(),
            StorageType::Uuid => value.as_str().is_some_and(is_canonical_uuid),
            StorageType::Vector => value.as_array().is_some_and(|items| items.iter().all(Value::is_number)),
            // The object's shape only (spec p10/03 R7): the exponent check needs the currency table.
            StorageType::Money => crate::money::wire_members(value).is_some(),
        }
    }

    /// The normal form of an accepted value, so a value from a package file, a request and a
    /// database read compare and hash alike: integers as integers, floats as floats, dates as
    /// `YYYY-MM-DD`, instants as RFC 3339 in UTC, ids in lower case. Anything else is returned
    /// unchanged.
    pub fn normalize(self, config: &StorageConfig, value: &Value) -> Value {
        match (self, value) {
            (StorageType::Integer, Value::Number(n)) => {
                integral_number(n, config.bits()).map_or_else(|| value.clone(), Value::from)
            }
            (StorageType::Float, Value::Number(n)) => n
                .as_f64()
                .and_then(Number::from_f64)
                .map_or_else(|| value.clone(), Value::Number),
            (StorageType::Decimal, Value::Number(_) | Value::String(_)) => {
                decimal_value(config, value).map_or_else(|| value.clone(), |d| decimal_json(&d))
            }
            (StorageType::Date, Value::String(s)) => {
                parse_date(s).map_or_else(|| value.clone(), |d| Value::String(d.to_string()))
            }
            (StorageType::Datetime, Value::String(s)) => {
                parse_instant(s).map_or_else(|| value.clone(), |t| Value::String(instant_string(t)))
            }
            (StorageType::Uuid | StorageType::Reference, Value::String(s)) => Value::String(s.to_ascii_lowercase()),
            _ => value.clone(),
        }
    }
}

impl fmt::Display for StorageType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `decimal` precision when an entry gives none.
const DEFAULT_PRECISION: u8 = 18;
/// `decimal` scale when an entry gives none.
const DEFAULT_SCALE: u8 = 2;
/// `vector` dimension when an entry gives none.
pub const DEFAULT_DIMENSION: u16 = 1536;

/// A storage type's parameters (`storageConfig` of a `field-types` entry).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageConfig {
    /// `string`: the longest value (a validator rule, not `VARCHAR(n)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
    /// `integer`: 32 or 64 (default 32).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 32, max = 64))]
    pub bits: Option<u8>,
    /// `decimal`: total digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<u8>,
    /// `decimal`: digits after the point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u8>,
    /// `vector`: 1–16000 (default 1536).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 16000))]
    pub dimension: Option<u16>,
    /// `string`: an array of strings (`TEXT[]`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub many: bool,
}

impl StorageConfig {
    /// `integer` width: 64 when set so, else 32.
    pub fn bits(&self) -> u8 {
        if self.bits == Some(64) { 64 } else { 32 }
    }

    /// `decimal` total digits (default 18).
    pub fn precision(&self) -> u8 {
        self.precision.unwrap_or(DEFAULT_PRECISION)
    }

    /// `decimal` digits after the point (default 2).
    pub fn scale(&self) -> u8 {
        self.scale.unwrap_or(DEFAULT_SCALE)
    }
}

/// A `decimal` value as PostgreSQL's `numeric(precision, scale)` stores it (spec p2/05 D9): read
/// from the number's decimal text or from a numeric string, rounded half away from zero to
/// `scale`; `None` when it is not a number or has more than `precision − scale` integer digits.
pub fn decimal_value(config: &StorageConfig, value: &Value) -> Option<Decimal> {
    let text = match value {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_owned(),
        _ => return None,
    };
    let parsed = Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()?;
    let rounded = parsed.round_dp_with_strategy(u32::from(config.scale()), RoundingStrategy::MidpointAwayFromZero);
    let integer_digits = rounded.trunc().abs().to_string().trim_start_matches('0').len();
    let allowed = usize::from(config.precision().saturating_sub(config.scale()));
    (integer_digits <= allowed).then_some(rounded)
}

/// A decimal as a JSON number (integral values as integers, so `100.00` serves as `100`). A value
/// a double cannot hold exactly (more than 15 significant digits) stays its exact decimal text,
/// so the column gets what was sent (spec p2/05 D9).
fn decimal_json(d: &Decimal) -> Value {
    let normal = d.normalize();
    if normal.scale() == 0
        && let Ok(i) = i64::try_from(normal.mantissa())
    {
        return Value::from(i);
    }
    let text = normal.to_string();
    match serde_json::from_str::<Number>(&text) {
        Ok(n) if n.as_f64().and_then(|f| Decimal::from_str(&f.to_string()).ok()) == Some(normal) => Value::Number(n),
        _ => Value::String(text),
    }
}

fn in_range(i: i64, bits: u8) -> bool {
    bits == 64 || i32::try_from(i).is_ok()
}

/// A JSON number as an `i64` when it is integral and fits `bits`; exact for every `i64`.
fn integral_number(n: &Number, bits: u8) -> Option<i64> {
    if let Some(i) = n.as_i64() {
        return in_range(i, bits).then_some(i);
    }
    if n.is_u64() {
        return None;
    }
    integral(n.as_f64(), bits)
}

/// The value as an `i64` when it is integral and fits `bits`.
fn integral(value: Option<f64>, bits: u8) -> Option<i64> {
    let d = value?;
    if !d.is_finite() || d.fract() != 0.0 {
        return None;
    }
    let (min, max) = if bits == 64 {
        (i64::MIN as f64, i64::MAX as f64)
    } else {
        (f64::from(i32::MIN), f64::from(i32::MAX))
    };
    // Within range, the cast is exact for every integral double below 2^53 and saturates above.
    #[allow(clippy::cast_possible_truncation)]
    ((min..=max).contains(&d)).then_some(d as i64)
}

/// A finite double in Java's `Double.parseDouble` syntax, minus its type suffixes.
fn parse_double(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|d| d.is_finite())
}

/// `YYYY-MM-DD`, an RFC 3339 instant or a local date-time; the date part.
fn parse_date(s: &str) -> Option<Date> {
    if let Ok(date) = s.parse::<Date>()
        && s.len() == 10
    {
        return Some(date);
    }
    if let Ok(instant) = s.parse::<Timestamp>() {
        return Some(instant.to_zoned(jiff::tz::TimeZone::UTC).date());
    }
    s.parse::<DateTime>()
        .ok()
        .filter(|_| s.contains('T'))
        .map(|dt| dt.date())
}

/// An RFC 3339 instant, a local date-time (taken as UTC) or a date (its start, UTC).
fn parse_instant(s: &str) -> Option<Timestamp> {
    if s.is_empty() {
        return None;
    }
    if let Ok(instant) = s.parse::<Timestamp>() {
        return Some(instant);
    }
    if s.contains('T')
        && let Ok(local) = s.parse::<DateTime>()
    {
        return local.to_zoned(jiff::tz::TimeZone::UTC).ok().map(|z| z.timestamp());
    }
    if s.len() == 10
        && let Ok(date) = s.parse::<Date>()
    {
        return date.to_zoned(jiff::tz::TimeZone::UTC).ok().map(|z| z.timestamp());
    }
    None
}

/// An instant as served: RFC 3339 in UTC, fractional seconds only when present.
fn instant_string(t: Timestamp) -> String {
    t.to_string()
}

/// The canonical 36-character hyphenated form, either case.
pub fn is_canonical_uuid(s: &str) -> bool {
    s.len() == 36 && uuid::Uuid::try_parse(s).is_ok() && s.as_bytes()[8] == b'-'
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn bits(n: u8) -> StorageConfig {
        StorageConfig {
            bits: Some(n),
            ..StorageConfig::default()
        }
    }

    /// C7: the set is closed; this match has no wildcard, so a new storage type fails to compile
    /// here until its column is decided.
    #[test]
    fn storage_set_is_closed() {
        let names: Vec<&str> = StorageType::ALL
            .iter()
            .map(|t| match t {
                StorageType::String
                | StorageType::Text
                | StorageType::Integer
                | StorageType::Float
                | StorageType::Decimal
                | StorageType::Boolean
                | StorageType::Date
                | StorageType::Datetime
                | StorageType::Json
                | StorageType::Uuid
                | StorageType::Vector
                | StorageType::Bytes
                | StorageType::Money
                | StorageType::Reference => t.as_str(),
            })
            .collect();
        insta::assert_snapshot!(names.join("\n"));
    }

    /// C28: the column of every storage type follows spec p1/02's conventions.
    #[test]
    fn column_types_follow_conventions() {
        let mut lines = Vec::new();
        for t in StorageType::ALL {
            lines.push(format!("{t}: {}", t.column_type(&StorageConfig::default())));
        }
        lines.push(format!(
            "integer bits 64: {}",
            StorageType::Integer.column_type(&bits(64))
        ));
        let many = StorageConfig {
            many: true,
            ..StorageConfig::default()
        };
        lines.push(format!("string many: {}", StorageType::String.column_type(&many)));
        insta::assert_snapshot!(lines.join("\n"));
        for t in StorageType::ALL {
            let column = t.column_type(&StorageConfig::default());
            assert!(!column.starts_with("character"), "{t}: no varchar");
            assert_ne!(column, "timestamp without time zone", "{t}: timestamptz");
        }
    }

    fn decimal(precision: u8, scale: u8) -> StorageConfig {
        StorageConfig {
            precision: Some(precision),
            scale: Some(scale),
            ..StorageConfig::default()
        }
    }

    /// D9: decimals round half away from zero to their scale (PostgreSQL's `numeric` rule) and
    /// refuse more integer digits than `precision − scale`.
    #[test]
    fn decimals_round_half_away_from_zero_and_refuse_overflow() {
        let d = StorageType::Decimal;
        let money = decimal(18, 2);
        assert_eq!(d.coerce(&money, json!(1234.567)), json!(1234.57));
        assert_eq!(d.coerce(&money, json!("99.999")), json!(100));
        assert_eq!(d.coerce(&money, json!(-0.005)), json!(-0.01));
        assert_eq!(d.coerce(&money, json!(0.125)), json!(0.13));
        assert_eq!(d.coerce(&money, json!("-12.345")), json!(-12.35));
        assert_eq!(d.coerce(&money, json!("abc")), json!("abc"));
        assert!(
            !d.accepts(&money, &json!(99_999_999_999_999_999_i64)),
            "17 integer digits"
        );
        assert!(
            d.accepts(&money, &json!(9_999_999_999_999_999_i64)),
            "16 integer digits"
        );
        assert!(!d.accepts(&money, &json!("12")), "a string after coercion failed");
        assert!(!d.accepts(&money, &json!(true)));
        let percent = decimal(8, 4);
        assert_eq!(d.coerce(&percent, json!(12.34567)), json!(12.3457));
        assert!(d.accepts(&percent, &json!(9999.99994)));
        assert!(!d.accepts(&percent, &json!(9999.99995)), "rounds to 5 integer digits");
        assert!(!d.accepts(&percent, &json!(12345)));
        assert_eq!(d.column_type(&percent), "numeric(8,4)");
    }

    /// D9: a value a double cannot hold keeps its exact decimal text, is accepted and normalizes
    /// to itself; one a double holds stays a number.
    #[test]
    fn decimals_beyond_a_double_stay_exact() {
        let d = StorageType::Decimal;
        let money = decimal(18, 2);
        let max = d.coerce(&money, json!("9999999999999999.99"));
        assert_eq!(max, json!("9999999999999999.99"));
        assert!(d.accepts(&money, &max));
        assert_eq!(d.normalize(&money, &max), max);
        assert_eq!(d.normalize(&money, &json!("1234.50")), json!(1234.5));
        assert_eq!(d.coerce(&money, json!("-0.10")), json!(-0.1));
        assert!(!d.accepts(&money, &json!("10000000000000000.00")), "17 integer digits");
        assert!(!d.accepts(&money, &json!("abc")));
    }

    proptest::proptest! {
        /// D9: the stored value is the value rounded to the scale; coercing twice changes
        /// nothing; within range every value is accepted.
        #[test]
        fn decimal_coercion_is_rounding(cents in -10_000_000_000_i64..10_000_000_000, extra in 0_i64..1000) {
            let money = decimal(18, 2);
            let text = format!("{}.{:02}{:03}", cents / 100, (cents % 100).abs(), extra);
            let text = if cents < 0 && cents / 100 == 0 { format!("-{text}") } else { text };
            let once = StorageType::Decimal.coerce(&money, json!(text));
            proptest::prop_assert!(StorageType::Decimal.accepts(&money, &once), "{text} → {once}");
            let twice = StorageType::Decimal.coerce(&money, once.clone());
            proptest::prop_assert_eq!(&once, &twice);
            let expected = Decimal::from_str(&text).unwrap().round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
            let got = Decimal::from_str(&once.as_str().map_or_else(|| once.to_string(), str::to_owned)).unwrap();
            proptest::prop_assert_eq!(got, expected.normalize());
        }
    }

    #[test]
    fn integers_coerce_like_the_reference() {
        let int = StorageType::Integer;
        let c32 = bits(32);
        assert_eq!(int.coerce(&c32, json!("10")), json!(10));
        assert_eq!(int.coerce(&c32, json!(" 10 ")), json!(10));
        assert_eq!(int.coerce(&c32, json!("10.0")), json!(10));
        assert_eq!(int.coerce(&c32, json!(10.0)), json!(10));
        assert_eq!(int.coerce(&c32, json!("10.5")), json!("10.5"));
        assert_eq!(int.coerce(&c32, json!("abc")), json!("abc"));
        assert_eq!(int.coerce(&c32, json!("3000000000")), json!("3000000000"));
        assert_eq!(int.coerce(&bits(64), json!("3000000000")), json!(3_000_000_000_i64));
        assert!(!int.accepts(&c32, &json!(3_000_000_000_i64)));
        assert!(int.accepts(&bits(64), &json!(3_000_000_000_i64)));
        assert!(!int.accepts(&c32, &json!(1.5)));
    }

    /// Kn-dev spec p6/09 C8: a cell's text by storage type, then the coercer.
    #[test]
    fn from_text_vectors() {
        let plain = StorageConfig::default();
        let many = StorageConfig {
            many: true,
            ..StorageConfig::default()
        };
        let text = |storage: StorageType, config: &StorageConfig, cell: &str| {
            storage.coerce(config, storage.from_text(config, cell))
        };
        assert_eq!(text(StorageType::String, &many, "a;b"), json!(["a", "b"]));
        assert_eq!(text(StorageType::String, &plain, "a;b"), json!("a;b"));
        assert_eq!(text(StorageType::Integer, &plain, "42"), json!(42));
        assert_eq!(text(StorageType::Integer, &plain, "4,2"), json!("4,2"), "no grouping");
        assert_eq!(text(StorageType::Float, &plain, "1.5"), json!(1.5));
        assert_eq!(text(StorageType::Boolean, &plain, "true"), json!(true));
        assert_eq!(text(StorageType::Boolean, &plain, "yes"), json!("yes"));
        assert_eq!(text(StorageType::Date, &plain, "2026-11-23"), json!("2026-11-23"));
        assert_eq!(
            text(StorageType::Datetime, &plain, "2026-11-23T10:00:00+01:00"),
            json!("2026-11-23T09:00:00Z")
        );
        assert_eq!(text(StorageType::Json, &plain, r#"{"a":1}"#), json!({"a": 1}));
        assert_eq!(text(StorageType::Json, &plain, "not json"), json!("not json"));
        let id = "0190c7a4-0000-7000-8000-000000000001";
        assert_eq!(text(StorageType::Reference, &plain, id), json!(id));
        for storage in StorageType::ALL {
            let value = text(storage, &plain, "\u{1}garbage");
            assert!(
                value.is_string() || value.is_array(),
                "{storage:?} keeps text it cannot read"
            );
        }
    }
}
