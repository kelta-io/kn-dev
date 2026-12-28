//! The value rules of a data mapping (kn-dev spec p7/03 → The mapping file), pure: a source row
//! and a field's source in, the target value or a refusal's code out. Nothing is rounded, guessed
//! or defaulted: a change of type that could lose something is `VALUE_NOT_EXACT`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use rust_decimal::Decimal;
use serde_json::value::RawValue;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::mapping::{self, Import, Source};

pub(crate) const NOT_EXACT: &str = "VALUE_NOT_EXACT";
pub(crate) const REQUIRED: &str = "REQUIRED_VALUE_MISSING";
pub(crate) const DANGLING: &str = "REFERENCE_NOT_IMPORTED";
const SHAPE: &str = "SOURCE_VALUE_UNSUPPORTED";

type Code = &'static str;

/// The SQL types of a source table's columns, by name.
pub(crate) type Columns = BTreeMap<String, String>;

/// One source row: each column's own JSON text, so a number is never re-encoded.
pub(crate) struct Row(BTreeMap<String, Box<RawValue>>);

impl Row {
    pub(crate) fn parse(json: &str) -> Result<Self, Code> {
        serde_json::from_str(json).map(Self).map_err(|_| SHAPE)
    }

    fn raw(&self, column: &str) -> Result<&str, Code> {
        self.0.get(column).map(|raw| raw.get()).ok_or(SHAPE)
    }

    /// The columns that hold a value.
    pub(crate) fn filled(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(|(_, raw)| raw.get() != "null")
            .map(|(name, _)| name.as_str())
    }

    /// Only `columns`, for a row other rows read as their parent.
    pub(crate) fn keep(mut self, columns: &std::collections::BTreeSet<String>) -> Self {
        self.0.retain(|name, _| columns.contains(name));
        self
    }

    /// An id column's text.
    pub(crate) fn id(&self, column: &str) -> Result<Option<String>, Code> {
        serde_json::from_str(self.raw(column)?).map_err(|_| SHAPE)
    }

    /// An audit date: `timestamp` columns hold UTC (P7.01), `timestamptz` ones an instant.
    pub(crate) fn instant(&self, columns: &Columns, column: &str) -> Result<Option<Timestamp>, Code> {
        if !self.0.contains_key(column) {
            return Ok(None);
        }
        match self.scalar(columns, column)? {
            Scalar::Null => Ok(None),
            Scalar::Instant(instant) => Ok(Some(instant)),
            _ => Err(SHAPE),
        }
    }

    fn scalar(&self, columns: &Columns, column: &str) -> Result<Scalar, Code> {
        read(self.raw(column)?, columns.get(column).ok_or(SHAPE)?)
    }
}

/// A source value with its meaning.
#[derive(Clone, Debug, PartialEq)]
enum Scalar {
    Null,
    Text(String),
    Integer(i64),
    Decimal(Decimal),
    Float(f64),
    Bool(bool),
    Date(Date),
    Instant(Timestamp),
    List(Vec<String>),
    Json(Value),
}

impl Scalar {
    /// The value as text: what `enum`, `skip` and an id compare.
    fn text(&self) -> Option<String> {
        Some(match self {
            Self::Text(text) => text.clone(),
            Self::Integer(n) => n.to_string(),
            Self::Decimal(n) => n.to_string(),
            Self::Float(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Date(date) => date.to_string(),
            Self::Instant(instant) => instant.to_string(),
            Self::Json(value) => return printed(value),
            Self::Null | Self::List(_) => return None,
        })
    }
}

fn printed(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn micros(instant: Timestamp) -> Result<Scalar, Code> {
    if instant.as_nanosecond() % 1000 == 0 {
        Ok(Scalar::Instant(instant))
    } else {
        Err(NOT_EXACT)
    }
}

/// A column's JSON text (`row_to_json`) read by its SQL type.
fn read(raw: &str, sql_type: &str) -> Result<Scalar, Code> {
    if raw == "null" {
        return Ok(Scalar::Null);
    }
    let base = sql_type.split('(').next().unwrap_or(sql_type).trim();
    let text = || serde_json::from_str::<String>(raw).map_err(|_| SHAPE);
    Ok(match base {
        "text" | "character varying" | "character" | "uuid" => Scalar::Text(text()?),
        "smallint" | "integer" | "bigint" => Scalar::Integer(raw.parse().map_err(|_| SHAPE)?),
        "numeric" => Scalar::Decimal(Decimal::from_str_exact(raw).map_err(|_| NOT_EXACT)?),
        "real" | "double precision" => {
            // `row_to_json` prints NaN and the infinities as strings; no target type holds them.
            let number: f64 = raw.parse().map_err(|_| NOT_EXACT)?;
            if !number.is_finite() || (number == 0.0 && number.is_sign_negative()) {
                return Err(NOT_EXACT);
            }
            Scalar::Float(number)
        }
        "boolean" => Scalar::Bool(raw.parse().map_err(|_| SHAPE)?),
        "date" => Scalar::Date(text()?.parse().map_err(|_| NOT_EXACT)?),
        "timestamp without time zone" => {
            let text = text()?;
            // The pinned runtime stored UTC; a value with an offset is not such a column's.
            let civil: DateTime = text.parse().map_err(|_| NOT_EXACT)?;
            if text
                .get(10..)
                .is_none_or(|clock| clock.contains(['+', '-', 'Z', 'z', '[']))
            {
                return Err(SHAPE);
            }
            let zoned = civil.to_zoned(jiff::tz::TimeZone::UTC).map_err(|_| NOT_EXACT)?;
            return micros(zoned.timestamp());
        }
        "timestamp with time zone" => return micros(text()?.parse().map_err(|_| NOT_EXACT)?),
        "json" | "jsonb" => {
            exact_numbers(raw)?;
            Scalar::Json(serde_json::from_str(raw).map_err(|_| SHAPE)?)
        }
        "text[]" => Scalar::List(serde_json::from_str(raw).map_err(|_| SHAPE)?),
        _ => return Err(SHAPE),
    })
}

/// Refuses JSON text with a number this program's JSON values cannot hold exactly.
fn exact_numbers(raw: &str) -> Result<(), Code> {
    let bytes = raw.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = at;
                while at < bytes.len() && matches!(bytes[at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    at += 1;
                }
                let token = &raw[start..at];
                if token.parse::<i64>().is_err() && token.parse::<u64>().is_err() {
                    let float: f64 = token.parse().map_err(|_| NOT_EXACT)?;
                    let exact = decimal(token).ok_or(NOT_EXACT)?;
                    if decimal(&float.to_string()) != Some(exact) {
                        return Err(NOT_EXACT);
                    }
                }
            }
            _ => at += 1,
        }
    }
    Ok(())
}

fn decimal(token: &str) -> Option<Decimal> {
    if token.contains(['e', 'E']) {
        // `from_scientific` rounds without saying so; print it back through the plain form.
        let value = Decimal::from_scientific(token).ok()?;
        return (value.to_string().parse::<f64>().ok()? == token.parse::<f64>().ok()?).then_some(value);
    }
    Decimal::from_str_exact(token).ok()
}

/// What a target field stores, as far as an exact conversion needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    TextList,
    Integer {
        bits: u8,
    },
    Decimal {
        precision: u8,
        scale: u8,
    },
    Float,
    Boolean,
    Date,
    Instant,
    Json,
    RichText,
    Money,
    /// Takes a mapped or bound id only.
    Reference,
    /// A type no mapping can fill (a vector).
    Unsupported,
}

/// One target field a mapping may fill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) kind: Kind,
    pub(crate) required: bool,
}

/// What the import knows of a source row another row names.
pub(crate) enum Named {
    Imported(Uuid),
    /// Left out by its table's `skip`.
    Skipped,
    Unknown,
}

/// The rest of the source and the target, as one row's evaluation sees it.
pub(crate) trait World {
    /// The row `id` of the source table `table`.
    fn named(&self, table: &str, id: &str) -> Named;
    /// A row read through `parent`, with its table's column types.
    fn parent(&self, table: &str, id: &str) -> Option<(&Row, &Columns)>;
    /// The target row of `collection` equal in every field of `key` (R9), when it was resolved.
    fn bound(&self, collection: &str, key: &Map<String, Value>) -> Result<Option<Uuid>, Code>;
    /// How a field of `collection` that a `bind` compares is stored.
    fn target(&self, collection: &str, field: &str) -> Option<Target>;
}

/// What evaluating rows changed or left out, for the report.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Tally {
    /// References written as null by `onMissing`.
    pub(crate) missing: u64,
    /// List items an `enum` left out.
    pub(crate) omitted: u64,
    /// Values an `enum` changed, by the entry's position in `values`.
    pub(crate) changed: BTreeMap<usize, u64>,
}

/// The value of one target field for `row`.
pub(crate) fn value(
    source: &Source,
    row: &Row,
    columns: &Columns,
    target: &Target,
    world: &dyn World,
    tally: &mut Tally,
) -> Result<Value, Code> {
    let value = evaluate(source, row, columns, target, world, tally)?;
    if target.required && value.is_null() {
        return Err(REQUIRED);
    }
    Ok(value)
}

fn evaluate(
    source: &Source,
    row: &Row,
    columns: &Columns,
    target: &Target,
    world: &dyn World,
    tally: &mut Tally,
) -> Result<Value, Code> {
    match source {
        Source::Column { column, zone } => convert(row.scalar(columns, column)?, target, zone.as_deref()),
        Source::Json {
            json,
            path,
            encoded,
            zone,
        } => convert(
            member(row.scalar(columns, json)?, path, *encoded)?,
            target,
            zone.as_deref(),
        ),
        Source::Ref {
            column,
            table,
            null_if_missing,
        } => {
            let Some(id) = row.id(column)? else {
                return Ok(Value::Null);
            };
            match world.named(table, &id) {
                Named::Imported(id) if matches!(target.kind, Kind::Reference | Kind::Text) => {
                    Ok(Value::String(id.to_string()))
                }
                Named::Imported(_) => Err(NOT_EXACT),
                Named::Skipped | Named::Unknown => missing(table, *null_if_missing, target, tally),
            }
        }
        Source::Parent {
            parent,
            table,
            value,
            null_if_missing,
        } => {
            let Some(id) = row.id(parent)? else {
                return Ok(Value::Null);
            };
            match world.parent(table, &id) {
                Some((row, columns)) => evaluate(value, row, columns, target, world, tally),
                None => missing(table, *null_if_missing, target, tally),
            }
        }
        Source::Bind { bind, on } => {
            let mut key = Map::new();
            for (field, source) in on {
                let target = world.target(bind, field).ok_or("BIND_KEY_UNSUPPORTED")?;
                let value = evaluate(source, row, columns, &target, world, tally)?;
                if value.is_null() {
                    // Nothing to match by is no match, unless the whole key is empty.
                    continue;
                }
                key.insert(field.clone(), value);
            }
            if key.is_empty() {
                return Ok(Value::Null);
            }
            if key.len() != on.len() {
                return Err("BIND_NO_MATCH");
            }
            if !matches!(target.kind, Kind::Reference | Kind::Text) {
                return Err(NOT_EXACT);
            }
            Ok(world
                .bound(bind, &key)?
                .map_or(Value::Null, |id| Value::String(id.to_string())))
        }
        Source::Enum {
            column,
            path,
            encoded,
            values,
            omit,
        } => {
            let mut one = |text: String| -> Result<Value, Code> {
                let place = values
                    .keys()
                    .position(|key| *key == text)
                    .ok_or("ENUM_VALUE_UNLISTED")?;
                let mapped = &values[&text];
                if printed(mapped).as_deref() != Some(text.as_str()) {
                    *tally.changed.entry(place).or_default() += 1;
                }
                Ok(mapped.clone())
            };
            let items = match member(row.scalar(columns, column)?, path, *encoded)? {
                Scalar::Null => return Ok(Value::Null),
                Scalar::List(items) => items,
                Scalar::Json(Value::Array(items)) => items
                    .iter()
                    .map(|item| printed(item).ok_or("ENUM_VALUE_UNLISTED"))
                    .collect::<Result<_, _>>()?,
                scalar => {
                    let mapped = one(scalar.text().ok_or("ENUM_VALUE_UNLISTED")?)?;
                    return convert(Scalar::Json(mapped), target, None);
                }
            };
            let mut mapped = Vec::new();
            for item in items {
                if omit.contains(&item) {
                    tally.omitted += 1;
                } else {
                    mapped.push(one(item)?);
                }
            }
            if mapped.is_empty() && target.required {
                return Err("REQUIRED_LIST_EMPTY");
            }
            convert(Scalar::Json(Value::Array(mapped)), target, None)
        }
        Source::Constant { constant } => convert(Scalar::Json(constant.clone()), target, None),
    }
}

fn missing(table: &str, null_if_missing: bool, target: &Target, tally: &mut Tally) -> Result<Value, Code> {
    if mapping::file_table(table) {
        return Err("FILE_BYTES_REQUIRED");
    }
    if null_if_missing && !target.required {
        tally.missing += 1;
        return Ok(Value::Null);
    }
    Err(DANGLING)
}

/// One member of a JSON column. With `encoded`, text that holds JSON is read as that JSON, up to
/// three layers deep.
fn member(scalar: Scalar, path: &[String], encoded: bool) -> Result<Scalar, Code> {
    let mut value = match scalar {
        Scalar::Null => return Ok(Scalar::Null),
        Scalar::Json(value) => value,
        Scalar::Text(text) if encoded => Value::String(text),
        other if path.is_empty() && !encoded => return Ok(other),
        _ => return Err(SHAPE),
    };
    if encoded {
        for _ in 0..3 {
            let Value::String(text) = &value else { break };
            exact_numbers(text)?;
            value = serde_json::from_str(text).map_err(|_| SHAPE)?;
        }
        if value.is_string() && !path.is_empty() {
            return Err(SHAPE);
        }
    }
    for step in path {
        value = match value {
            Value::Object(mut map) => map.remove(step).unwrap_or(Value::Null),
            Value::Null => return Ok(Scalar::Null),
            _ => return Err(SHAPE),
        };
    }
    Ok(if value.is_null() {
        Scalar::Null
    } else {
        Scalar::Json(value)
    })
}

/// The scalar inside a JSON value.
fn unwrap_json(value: Value) -> Result<Scalar, Code> {
    Ok(match value {
        Value::Null => Scalar::Null,
        Value::Bool(b) => Scalar::Bool(b),
        Value::String(text) => Scalar::Text(text),
        Value::Number(n) => match n.as_i64() {
            Some(n) => Scalar::Integer(n),
            None => Scalar::Decimal(decimal(&n.to_string()).ok_or(NOT_EXACT)?),
        },
        other => Scalar::Json(other),
    })
}

/// Doubles hold every integer up to here.
const EXACT_DOUBLE: u64 = 1 << 53;

fn convert(scalar: Scalar, target: &Target, zone: Option<&str>) -> Result<Value, Code> {
    let from_json = matches!(scalar, Scalar::Json(_));
    let scalar = match (scalar, &target.kind) {
        (Scalar::Null, _) => return Ok(Value::Null),
        (Scalar::Json(value), Kind::Json) => return Ok(value),
        (Scalar::Json(value), _) => unwrap_json(value)?,
        (other, _) => other,
    };
    let text = |value: String| Ok(Value::String(value));
    match (&target.kind, scalar) {
        (_, Scalar::Null) => Ok(Value::Null),
        (Kind::Text, Scalar::Text(value)) => text(value),
        (Kind::TextList | Kind::Json, Scalar::List(items)) => Ok(Value::from(items)),
        (Kind::TextList, Scalar::Json(Value::Array(items))) if items.iter().all(Value::is_string) => {
            Ok(Value::Array(items))
        }
        (Kind::Integer { bits }, Scalar::Integer(n)) => integer(n, *bits),
        (Kind::Integer { bits }, Scalar::Text(value)) => {
            let n: i64 = value.parse().map_err(|_| NOT_EXACT)?;
            if n.to_string() != value {
                return Err(NOT_EXACT);
            }
            integer(n, *bits)
        }
        (Kind::Decimal { precision, scale }, value) => {
            let number = match value {
                Scalar::Decimal(n) => n,
                Scalar::Integer(n) => Decimal::from(n),
                Scalar::Text(value) => {
                    let n = Decimal::from_str_exact(&value).map_err(|_| NOT_EXACT)?;
                    if n.to_string() != value {
                        return Err(NOT_EXACT);
                    }
                    n
                }
                _ => return Err(NOT_EXACT),
            };
            let short = number.normalize();
            let digits = short.trunc().abs().to_string();
            let whole = if digits == "0" { 0 } else { digits.len() };
            if short.scale() > u32::from(*scale) || whole > usize::from(precision.saturating_sub(*scale)) {
                return Err(NOT_EXACT);
            }
            let mut stored = short;
            stored.rescale(u32::from(*scale));
            if stored != number {
                return Err(NOT_EXACT);
            }
            text(stored.to_string())
        }
        (Kind::Float, Scalar::Float(n)) => serde_json::Number::from_f64(n).map(Value::Number).ok_or(NOT_EXACT),
        (Kind::Float, Scalar::Integer(n)) if n.unsigned_abs() <= EXACT_DOUBLE => serde_json::Number::from_f64(n as f64)
            .map(Value::Number)
            .ok_or(NOT_EXACT),
        (Kind::Float, Scalar::Decimal(n)) => {
            let float: f64 = n.to_string().parse().map_err(|_| NOT_EXACT)?;
            if decimal(&float.to_string()) != Some(n) {
                return Err(NOT_EXACT);
            }
            serde_json::Number::from_f64(float).map(Value::Number).ok_or(NOT_EXACT)
        }
        (Kind::Boolean, Scalar::Bool(b)) => Ok(Value::Bool(b)),
        (Kind::Date, Scalar::Date(date)) => text(date.to_string()),
        (Kind::Date, Scalar::Text(value)) => {
            let date: Date = value.parse().map_err(|_| NOT_EXACT)?;
            if date.to_string() != value {
                return Err(NOT_EXACT);
            }
            text(value)
        }
        (Kind::Date, Scalar::Instant(instant)) => {
            let zone = jiff::tz::TimeZone::get(zone.ok_or(NOT_EXACT)?).map_err(|_| "MAPPING_ZONE_UNKNOWN")?;
            let local = instant.to_zoned(zone);
            if local.time() != Time::midnight() {
                return Err(NOT_EXACT);
            }
            text(local.date().to_string())
        }
        (Kind::Instant, Scalar::Instant(instant)) => text(instant.to_string()),
        (Kind::Instant, Scalar::Text(value)) => {
            // An instant only when the text itself says so: an offset, and no finer than stored.
            let instant: Timestamp = value.parse().map_err(|_| NOT_EXACT)?;
            micros(instant)?;
            text(instant.to_string())
        }
        (Kind::RichText, Scalar::Text(value)) => {
            let document = kn_rich_text::import_html(&value);
            let plain = !value.contains(['<', '>', '&']);
            if kn_rich_text::to_html(&document) == value || (plain && kn_rich_text::to_text(&document) == value) {
                Ok(kn_rich_text::to_value(&document))
            } else {
                Err(NOT_EXACT)
            }
        }
        (Kind::RichText, Scalar::Json(value)) => kn_rich_text::check(&value)
            .map(|_| value.clone())
            .map_err(|_| NOT_EXACT),
        (Kind::Money, Scalar::Json(Value::Object(money))) if money.len() == 2 => {
            let amount = money.get("amount").and_then(printed).ok_or(NOT_EXACT)?;
            let currency = money.get("currency").and_then(Value::as_str).ok_or(NOT_EXACT)?;
            let amount = decimal(&amount).ok_or(NOT_EXACT)?;
            Ok(serde_json::json!({"amount": amount.to_string(), "currency": currency}))
        }
        // A member of a JSON column may be any JSON; a plain column is no JSON document.
        (Kind::Json, Scalar::Text(value)) if from_json => text(value),
        _ => Err(NOT_EXACT),
    }
}

fn integer(n: i64, bits: u8) -> Result<Value, Code> {
    if bits < 64 && i32::try_from(n).is_err() {
        return Err(NOT_EXACT);
    }
    Ok(Value::from(n))
}

/// Whether the mapping's own `skip` list leaves the row out (R8a).
pub(crate) fn skipped(import: &Import, row: &Row, columns: &Columns) -> Result<bool, Code> {
    for skip in &import.skip {
        if row.scalar(columns, &skip.column)?.text() == printed(&skip.equals) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether two values of a field are the same value: decimals by number, instants by moment.
pub(crate) fn same(kind: &Kind, stored: &Value, expected: &Value) -> bool {
    if stored.is_null() || expected.is_null() {
        return stored == expected;
    }
    let number = |value: &Value| printed(value).and_then(|text| decimal(&text));
    match kind {
        Kind::Decimal { .. } => number(stored).is_some() && number(stored) == number(expected),
        Kind::Float => stored.as_f64().is_some() && stored.as_f64() == expected.as_f64(),
        Kind::Instant => {
            let instant = |value: &Value| value.as_str().and_then(|text| text.parse::<Timestamp>().ok());
            instant(stored).is_some() && instant(stored) == instant(expected)
        }
        Kind::Money => {
            stored.get("currency") == expected.get("currency")
                && stored.get("amount").and_then(number).is_some()
                && stored.get("amount").and_then(number) == expected.get("amount").and_then(number)
        }
        Kind::RichText => match (kn_rich_text::check(stored), kn_rich_text::check(expected)) {
            (Ok(a), Ok(b)) => {
                kn_rich_text::to_value(&kn_rich_text::canonicalize(a))
                    == kn_rich_text::to_value(&kn_rich_text::canonicalize(b))
            }
            _ => false,
        },
        _ => stored == expected,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    struct Fixture {
        ids: BTreeMap<(String, String), Option<Uuid>>,
        parents: BTreeMap<(String, String), (Row, Columns)>,
        bound: Option<Uuid>,
    }

    impl World for Fixture {
        fn named(&self, table: &str, id: &str) -> Named {
            match self.ids.get(&(table.to_owned(), id.to_owned())) {
                Some(Some(id)) => Named::Imported(*id),
                Some(None) => Named::Skipped,
                None => Named::Unknown,
            }
        }
        fn parent(&self, table: &str, id: &str) -> Option<(&Row, &Columns)> {
            self.parents
                .get(&(table.to_owned(), id.to_owned()))
                .map(|(row, columns)| (row, columns))
        }
        fn bound(&self, _: &str, key: &Map<String, Value>) -> Result<Option<Uuid>, Code> {
            assert_eq!(Value::Object(key.clone()), json!({"code": "A"}));
            Ok(self.bound)
        }
        fn target(&self, _: &str, _: &str) -> Option<Target> {
            Some(optional(Kind::Text))
        }
    }

    fn world() -> Fixture {
        Fixture {
            ids: BTreeMap::new(),
            parents: BTreeMap::new(),
            bound: None,
        }
    }

    fn optional(kind: Kind) -> Target {
        Target { kind, required: false }
    }

    fn required(kind: Kind) -> Target {
        Target { kind, required: true }
    }

    fn columns(of: &[(&str, &str)]) -> Columns {
        of.iter()
            .map(|(name, kind)| ((*name).to_owned(), (*kind).to_owned()))
            .collect()
    }

    fn source(value: Value) -> Source {
        serde_json::from_value(value).unwrap()
    }

    /// One column `c` of `sql_type` holding `raw`, mapped as it is into `kind`.
    fn plain(sql_type: &str, raw: &str, kind: Kind) -> Result<Value, Code> {
        let row = Row::parse(&format!("{{\"c\":{raw}}}")).unwrap();
        let from = source(json!({"column": "c"}));
        value(
            &from,
            &row,
            &columns(&[("c", sql_type)]),
            &optional(kind),
            &world(),
            &mut Tally::default(),
        )
    }

    #[test]
    fn every_source_kind_maps_exactly() {
        let row = Row::parse(
            r#"{"name":"Ada","doc":{"a":{"b":7},"big":12.50},"text":"\"{\\\"k\\\":\\\"v\\\"}\"","owner":"u1",
                "state":"OPEN","tags":["x","y","old"],"none":null}"#,
        )
        .unwrap();
        let types = columns(&[
            ("name", "text"),
            ("doc", "jsonb"),
            ("text", "text"),
            ("owner", "character varying(36)"),
            ("state", "character varying(255)"),
            ("tags", "text[]"),
            ("none", "text"),
        ]);
        let mut world = world();
        let (owner, bound) = (Uuid::now_v7(), Uuid::now_v7());
        world
            .ids
            .insert(("public.platform_user".into(), "u1".into()), Some(owner));
        world.bound = Some(bound);
        let mut tally = Tally::default();
        let mut eval = |from: Value, target: Target| value(&source(from), &row, &types, &target, &world, &mut tally);
        assert_eq!(eval(json!({"column": "name"}), required(Kind::Text)), Ok(json!("Ada")));
        assert_eq!(eval(json!({"column": "none"}), optional(Kind::Text)), Ok(Value::Null));
        assert_eq!(eval(json!({"column": "none"}), required(Kind::Text)), Err(REQUIRED));
        assert_eq!(
            eval(
                json!({"json": "doc", "path": ["a", "b"]}),
                optional(Kind::Integer { bits: 32 })
            ),
            Ok(json!(7))
        );
        assert_eq!(
            eval(json!({"json": "doc", "path": ["no", "b"]}), optional(Kind::Text)),
            Ok(Value::Null)
        );
        assert_eq!(
            eval(json!({"json": "text", "encoded": true}), optional(Kind::Json)),
            Ok(json!({"k": "v"}))
        );
        assert_eq!(
            eval(
                json!({"json": "text", "encoded": true, "path": ["k"]}),
                optional(Kind::Text)
            ),
            Ok(json!("v"))
        );
        assert!(eval(json!({"json": "name", "encoded": true}), optional(Kind::Json)).is_err());
        assert!(eval(json!({"json": "text", "path": ["k"]}), optional(Kind::Text)).is_err());
        let user = json!({"ref": "owner", "table": "public.platform_user"});
        assert_eq!(eval(user.clone(), required(Kind::Reference)), Ok(json!(owner)));
        assert_eq!(eval(user.clone(), optional(Kind::Text)), Ok(json!(owner)));
        assert_eq!(eval(user, optional(Kind::Json)), Err(NOT_EXACT));
        assert_eq!(
            eval(
                json!({"bind": "sites", "on": {"code": {"constant": "A"}}}),
                required(Kind::Reference)
            ),
            Ok(json!(bound))
        );
        assert_eq!(
            eval(
                json!({"enum": "state", "values": {"DONE": "closed", "OPEN": "open"}}),
                required(Kind::Text)
            ),
            Ok(json!("open"))
        );
        assert_eq!(
            eval(
                json!({"enum": "state", "values": {"DONE": "closed"}}),
                optional(Kind::Text)
            ),
            Err("ENUM_VALUE_UNLISTED")
        );
        assert_eq!(
            eval(
                json!({"enum": "tags", "values": {"x": "x", "y": "why"}, "omit": ["old"]}),
                required(Kind::TextList)
            ),
            Ok(json!(["x", "why"]))
        );
        assert_eq!(
            eval(
                json!({"enum": "tags", "values": {"z": "z"}, "omit": ["x", "y", "old"]}),
                required(Kind::TextList)
            ),
            Err("REQUIRED_LIST_EMPTY")
        );
        assert_eq!(
            eval(json!({"constant": true}), required(Kind::Boolean)),
            Ok(json!(true))
        );
        assert_eq!(tally.omitted, 4);
        assert_eq!(tally.changed.values().sum::<u64>(), 2, "OPEN and y");
    }

    #[test]
    fn a_lossless_type_change_keeps_the_value() {
        let decimal = Kind::Decimal {
            precision: 12,
            scale: 4,
        };
        for (sql_type, raw, kind, expected) in [
            (
                "bigint",
                "9007199254740993",
                Kind::Integer { bits: 64 },
                json!(9_007_199_254_740_993_i64),
            ),
            ("integer", "5", decimal.clone(), json!("5.0000")),
            ("numeric(18,2)", "12.50", decimal.clone(), json!("12.5000")),
            ("text", "\"12.50\"", decimal.clone(), json!("12.5000")),
            ("text", "\"42\"", Kind::Integer { bits: 32 }, json!(42)),
            ("text", "\"2026-02-03\"", Kind::Date, json!("2026-02-03")),
            ("date", "\"2026-02-03\"", Kind::Date, json!("2026-02-03")),
            (
                "timestamp without time zone",
                "\"2026-01-02T03:04:05.123456\"",
                Kind::Instant,
                json!("2026-01-02T03:04:05.123456Z"),
            ),
            (
                "timestamp with time zone",
                "\"2026-01-02T03:04:05+02:00\"",
                Kind::Instant,
                json!("2026-01-02T01:04:05Z"),
            ),
            (
                "text",
                "\"2026-01-02T03:04:05+02:00\"",
                Kind::Instant,
                json!("2026-01-02T01:04:05Z"),
            ),
            ("double precision", "0.1", Kind::Float, json!(0.1)),
            (
                "jsonb",
                "{\"amount\": 12.5, \"currency\": \"USD\"}",
                Kind::Money,
                json!({"amount": "12.5", "currency": "USD"}),
            ),
        ] {
            assert_eq!(
                plain(sql_type, raw, kind.clone()),
                Ok(expected),
                "{sql_type} {raw} {kind:?}"
            );
        }
        let row = Row::parse(r#"{"c":"2026-06-01T04:00:00"}"#).unwrap();
        let types = columns(&[("c", "timestamp without time zone")]);
        let day = |zone: &str| {
            let from = source(json!({"column": "c", "zone": zone}));
            value(
                &from,
                &row,
                &types,
                &optional(Kind::Date),
                &world(),
                &mut Tally::default(),
            )
        };
        assert_eq!(day("America/New_York"), Ok(json!("2026-06-01")));
        assert_eq!(day("UTC"), Err(NOT_EXACT));
        assert_eq!(day("Nowhere/Here"), Err("MAPPING_ZONE_UNKNOWN"));
        let html = "<p>Hello <strong>you</strong></p>";
        let rich = plain("text", &json!(html).to_string(), Kind::RichText).unwrap();
        assert_eq!(kn_rich_text::to_html(&kn_rich_text::check(&rich).unwrap()), html);
        assert!(plain("text", "\"one line\"", Kind::RichText).is_ok());
    }

    #[test]
    fn a_lossy_type_change_blocks() {
        let narrow = Kind::Decimal { precision: 5, scale: 2 };
        for (sql_type, raw, kind) in [
            ("bigint", "9007199254740993", Kind::Integer { bits: 32 }),
            ("bigint", "9007199254740993", Kind::Float),
            ("numeric(8,4)", "1.2345", narrow.clone()),
            ("integer", "1000", narrow.clone()),
            ("numeric(8,4)", "5.0000", Kind::Integer { bits: 32 }),
            ("double precision", "1.5", narrow),
            ("double precision", "\"NaN\"", Kind::Float),
            ("double precision", "-0", Kind::Float),
            ("text", "\"012\"", Kind::Integer { bits: 32 }),
            ("text", "\" 12\"", Kind::Integer { bits: 32 }),
            ("text", "\"2026-2-3\"", Kind::Date),
            ("text", "\"2026-01-02T03:04:05\"", Kind::Instant),
            ("text", "\"yes\"", Kind::Boolean),
            ("text", "\"{}\"", Kind::Json),
            ("integer", "1", Kind::Boolean),
            ("integer", "1", Kind::Text),
            ("timestamp without time zone", "\"2026-01-02T00:00:00\"", Kind::Date),
            (
                "timestamp without time zone",
                "\"2026-01-02T00:00:00.1234567\"",
                Kind::Instant,
            ),
            ("jsonb", "0.12345678901234567890123", Kind::Json),
            ("jsonb", "{\"n\": 12345678901234567890123}", Kind::Json),
            ("jsonb", "[1]", Kind::TextList),
            (
                "jsonb",
                "{\"amount\": 1, \"currency\": \"USD\", \"rate\": 2}",
                Kind::Money,
            ),
            ("character varying(36)", "\"some-id\"", Kind::Reference),
            ("text", "\"<p onclick=\\\"x\\\">a</p>\"", Kind::RichText),
        ] {
            assert_eq!(
                plain(sql_type, raw, kind.clone()),
                Err(NOT_EXACT),
                "{sql_type} {raw} {kind:?}"
            );
        }
    }

    #[test]
    fn a_parent_value_is_read_one_step_away() {
        let mut world = world();
        let customer = Uuid::now_v7();
        world
            .ids
            .insert(("collection:customers".into(), "c9".into()), Some(customer));
        world.ids.insert(("collection:customers".into(), "gone".into()), None);
        world.parents.insert(
            ("collection:orders".into(), "o1".into()),
            (
                Row::parse(r#"{"region":"north","customer":"c9"}"#).unwrap(),
                columns(&[("region", "text"), ("customer", "character varying(36)")]),
            ),
        );
        let row = Row::parse(r#"{"order_id":"o1","lost":"o2","customer":"gone"}"#).unwrap();
        let types = columns(&[
            ("order_id", "character varying(36)"),
            ("lost", "character varying(36)"),
            ("customer", "character varying(36)"),
        ]);
        let mut tally = Tally::default();
        let mut eval = |from: Value, target: Target| value(&source(from), &row, &types, &target, &world, &mut tally);
        assert_eq!(
            eval(
                json!({"parent": "order_id", "table": "collection:orders", "value": {"column": "region"}}),
                required(Kind::Text)
            ),
            Ok(json!("north"))
        );
        assert_eq!(
            eval(
                json!({"parent": "order_id", "table": "collection:orders",
                    "value": {"ref": "customer", "table": "collection:customers"}}),
                required(Kind::Reference)
            ),
            Ok(json!(customer))
        );
        let lost = json!({"parent": "lost", "table": "collection:orders", "value": {"column": "region"}});
        assert_eq!(eval(lost.clone(), optional(Kind::Text)), Err(DANGLING));
        let mut allowed = lost;
        allowed["onMissing"] = Value::Null;
        assert_eq!(eval(allowed.clone(), optional(Kind::Text)), Ok(Value::Null));
        assert_eq!(
            eval(allowed, required(Kind::Text)),
            Err(DANGLING),
            "a required field is never emptied"
        );
        let skipped = json!({"ref": "customer", "table": "collection:customers", "onMissing": null});
        assert_eq!(eval(skipped, optional(Kind::Reference)), Ok(Value::Null));
        assert_eq!(
            eval(
                json!({"ref": "lost", "table": "public.file_attachment", "onMissing": null}),
                optional(Kind::Text)
            ),
            Err("FILE_BYTES_REQUIRED")
        );
        assert_eq!(tally.missing, 2);
    }
}
