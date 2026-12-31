//! The list grammar's conditions evaluated in memory on a record image (spec p2/02 → The
//! per-event check), with the semantics of their SQL form in [`crate::sql`]: text compares
//! byte-wise and folds ASCII only (the database's collation and ctype are `C`, spec p1/08 X10),
//! a null value matches nothing but `isnull`, numbers, dates and instants compare as values,
//! decimals exactly.
//!
//! An answer the image cannot give is `None` (undecidable): a field absent from the image (a
//! server-only field, or a slim event), and any condition on a `JSON` field, whose SQL form
//! compares jsonb's own text rendering. The caller re-reads the record instead. The corpus test
//! (`tests::sql_and_memory_agree`) runs every operator of the matrix through both forms.

use std::cmp::Ordering;

use core_catalogs::StorageType;
use jiff::civil::Date;
use jiff::{RoundMode, Timestamp, TimestampRound, Unit};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::grammar::{Condition, QueryField, Typed};
use crate::operator::Operator;

/// A record image: field name → served value, with `id` (the event's `data` and
/// `previousData`, a store record).
pub type Image = Map<String, Value>;

/// Whether `image` matches every condition (ANDed, as SQL's `WHERE`): `Some(false)` as soon as
/// one condition is false, else `None` when one is undecidable, else `Some(true)`. A
/// [`Condition::Reach`] has no answer here, so it is undecidable (kn-dev spec p9/05 R19): use
/// [`matches_in_reach`] with the answer a statement or the realtime probe gave.
pub fn matches(conditions: &[Condition], image: &Image) -> Option<bool> {
    matches_in_reach(conditions, image, None)
}

/// [`matches`] with `reach` the answer for the image's reach (kn-dev spec p9/05 R19): every
/// [`Condition::Reach`] takes it, and `None` (no `orgNode` on the image, a failed probe, no
/// answer at all) is undecidable, never satisfied. The realtime check keeps no `Reach` in a
/// subscription's scope and passes the probe's answer for each image with the scope's other
/// conditions; a locked row read by a statement that carried the reach passes `Some(true)`.
pub fn matches_in_reach(conditions: &[Condition], image: &Image, reach: Option<bool>) -> Option<bool> {
    let mut decided = true;
    for c in conditions {
        match condition_in_reach(c, image, reach) {
            Some(false) => return Some(false),
            Some(true) => {}
            None => decided = false,
        }
    }
    decided.then_some(true)
}

/// Whether an image is admitted by a scope whose reach was answered apart (kn-dev spec p9/05
/// R19): `reach` the probe's answer, `rest` the scope's other conditions on the image. In reach
/// **and** the rest: false as soon as either is false, undecidable while either has no answer.
pub fn in_reach_and(reach: Option<bool>, rest: Option<bool>) -> Option<bool> {
    match (reach, rest) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

/// One condition on `image`; `None` when the image cannot decide it.
pub fn condition(condition: &Condition, image: &Image) -> Option<bool> {
    condition_in_reach(condition, image, None)
}

fn condition_in_reach(condition: &Condition, image: &Image, reach: Option<bool>) -> Option<bool> {
    match condition {
        Condition::Nothing => Some(false),
        // Kn-dev spec p9/03 R21, C12; p9/05 R19: reach is decided in SQL or by the realtime probe,
        // never from the image, which holds no closure. Without an answer it is undecidable.
        // Kn-dev spec p9/07 R10, R14, R16: a node admin's conditions over the org tree's system
        // collections are decided in SQL only too: true where the image came from a statement
        // that carried them (`reach` answered true), undecidable without an answer, so realtime
        // never delivers on them from the image.
        Condition::Reach(_) | Condition::Subtree { .. } | Condition::Directory { .. } | Condition::Column { .. } => {
            reach
        }
        Condition::Any(conditions) => {
            let mut decided = true;
            for c in conditions {
                match condition_in_reach(c, image, reach) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => decided = false,
                }
            }
            decided.then_some(false)
        }
        Condition::PendingApprover { pending, .. } => {
            let pending = pending.as_ref()?;
            let id = image.get("id")?.as_str()?;
            Some(Uuid::parse_str(id).is_ok_and(|id| pending.contains(&id)))
        }
        // The request's assignments are no part of its image.
        Condition::Assigned { .. } => None,
        // Kn-dev spec p11/02 R8: the owner is on the image, a share is not.
        // `reach` is true where the image came from a statement that carried the condition.
        Condition::Shared(shared) => match image.get(&shared.sharing.owner) {
            Some(Value::Null) => Some(shared.ownerless),
            Some(Value::String(owner)) if Uuid::parse_str(owner).is_ok_and(|owner| owner == shared.user) => Some(true),
            _ => reach,
        },
        // A walk reads other records (kn-dev spec p2/42): no image decides it.
        Condition::Hierarchy(_) => None,
        Condition::Array { field, op, values } => {
            let stored = value_of(field, image)?;
            if stored.is_null() {
                return Some(false);
            }
            let stored = stored
                .as_array()?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()?;
            let contains = |v: &String| stored.contains(&v.as_str());
            Some(match op {
                Operator::Eq => stored.iter().copied().eq(values.iter().map(String::as_str)),
                Operator::Neq => !stored.iter().copied().eq(values.iter().map(String::as_str)),
                Operator::Contains | Operator::ContainsAll => values.iter().all(contains),
                Operator::ContainsAny => values.iter().any(contains),
                _ => return None,
            })
        }
        Condition::IsNull { field, null } => Some(value_of(field, image)?.is_null() == *null),
        Condition::In { field, values } => {
            let value = value_of(field, image)?;
            if value.is_null() {
                return Some(false);
            }
            let mut decided = true;
            for v in values {
                match compare(field, Operator::Eq, &value, v) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => decided = false,
                }
            }
            decided.then_some(false)
        }
        Condition::Compare { field, op, value: v } => {
            let value = value_of(field, image)?;
            if value.is_null() {
                // SQL: any comparison with NULL is unknown, which `WHERE` treats as false.
                return Some(false);
            }
            compare(field, *op, &value, v)
        }
    }
}

/// The field's value in the image; `None` when the image does not hold it. A member of a `MONEY`
/// field (kn-dev spec p10/03 R27, R30) is read from the money object: its amount in minor units
/// (the digits of the served amount, which has exactly the exponent's), its currency code.
pub fn value_of<'i>(field: &QueryField, image: &'i Image) -> Option<std::borrow::Cow<'i, Value>> {
    use std::borrow::Cow;
    if let Some(defined) = &field.defined {
        // R34: a declared key is read from the field's `values`.
        let (base, _) = field.name.rsplit_once('.')?;
        return image.get(base)?.get("values")?.get(&defined.key).map(Cow::Borrowed);
    }
    let Some(part) = field.money else {
        return image.get(&field.name).map(Cow::Borrowed);
    };
    let (base, _) = field.name.rsplit_once('.')?;
    let object = image.get(base)?;
    if object.is_null() {
        return Some(Cow::Borrowed(object));
    }
    match part {
        crate::grammar::MoneyPart::Currency => object.get("currency").map(Cow::Borrowed),
        crate::grammar::MoneyPart::Amount => {
            let text = object.get("amount")?.as_str()?;
            let negative = text.starts_with('-');
            let digits: String = text.chars().filter(char::is_ascii_digit).collect();
            let minor: i64 = digits.parse().ok()?;
            Some(Cow::Owned(Value::from(if negative { -minor } else { minor })))
        }
    }
}

/// `value <op> typed` for a non-null `value`.
fn compare(field: &QueryField, op: Operator, value: &Value, typed: &Typed) -> Option<bool> {
    if field.config.many {
        return None;
    }
    match field.storage {
        StorageType::String | StorageType::Text => {
            let Typed::Text(t) = typed else { return None };
            text(op, value.as_str()?, t)
        }
        StorageType::Integer => {
            let Typed::Integer(t) = typed else { return None };
            ordered(op, value.as_i64()?.cmp(t))
        }
        StorageType::Float => {
            let Typed::Float(t) = typed else { return None };
            ordered(op, float_cmp(value.as_f64()?, *t))
        }
        StorageType::Decimal => {
            let Typed::Decimal(t) = typed else { return None };
            let left = Decimal::parse(&number_text(value)?)?;
            ordered(op, left.cmp(&Decimal::parse(t)?))
        }
        StorageType::Boolean => {
            let Typed::Boolean(t) = typed else { return None };
            ordered(op, value.as_bool()?.cmp(t))
        }
        StorageType::Date => {
            let Typed::Date(t) = typed else { return None };
            let left: Date = value.as_str()?.parse().ok()?;
            ordered(op, left.cmp(&t.parse().ok()?))
        }
        StorageType::Datetime => {
            let Typed::Instant(t) = typed else { return None };
            let left = micros(value.as_str()?.parse().ok()?)?;
            ordered(op, left.cmp(&micros(t.parse().ok()?)?))
        }
        StorageType::Uuid | StorageType::Reference => {
            let Typed::Uuid(t) = typed else { return None };
            let left = Uuid::try_parse(value.as_str()?).ok()?;
            ordered(op, left.cmp(t))
        }
        // jsonb's text form is not the image's: the record is re-read.
        // Spec p10/03 R27 (money filters by minor units) is not built: a money filter is refused.
        StorageType::Json | StorageType::Vector | StorageType::Bytes | StorageType::Money => None,
    }
}

/// An ordering or equality operator on a comparison's result; `None` for a text operator.
fn ordered(op: Operator, ord: Ordering) -> Option<bool> {
    Some(match op {
        Operator::Eq | Operator::In => ord == Ordering::Equal,
        Operator::Neq => ord != Ordering::Equal,
        Operator::Gt => ord == Ordering::Greater,
        Operator::Gte => ord != Ordering::Less,
        Operator::Lt => ord == Ordering::Less,
        Operator::Lte => ord != Ordering::Greater,
        _ => return None,
    })
}

/// A text operator, byte-wise; the `i` operators fold ASCII letters only (ctype `C`).
fn text(op: Operator, value: &str, t: &str) -> Option<bool> {
    let lower = |s: &str| s.to_ascii_lowercase();
    Some(match op {
        Operator::Contains => value.contains(t),
        Operator::Starts => value.starts_with(t),
        Operator::Ends => value.ends_with(t),
        Operator::IContains => lower(value).contains(&lower(t)),
        Operator::IStarts => lower(value).starts_with(&lower(t)),
        Operator::IEnds => lower(value).ends_with(&lower(t)),
        Operator::IEq => lower(value) == lower(t),
        // `str`'s order is byte order, the `C` collation's.
        _ => return ordered(op, value.as_bytes().cmp(t.as_bytes())),
    })
}

/// PostgreSQL's `double precision` order: `NaN` equals itself and sorts above every number.
fn float_cmp(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
    }
}

/// An instant as `timestamptz` holds it: rounded to the microsecond, half to even (`rint`).
fn micros(t: Timestamp) -> Option<Timestamp> {
    t.round(
        TimestampRound::new()
            .smallest(Unit::Microsecond)
            .mode(RoundMode::HalfEven),
    )
    .ok()
}

/// The text of a JSON number (or of a numeric string).
fn number_text(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// An exact decimal: sign, significant digits without leading or trailing zeros, and the
/// exponent of the last digit. Zero has no digits.
#[derive(Debug, PartialEq, Eq)]
struct Decimal {
    negative: bool,
    digits: Vec<u8>,
    exponent: i64,
}

impl Decimal {
    /// `[+-]digits[.digits][(e|E)[+-]digits]`, as `numeric` reads it.
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (negative, rest) = match text.as_bytes().first()? {
            b'-' => (true, &text[1..]),
            b'+' => (false, &text[1..]),
            _ => (false, text),
        };
        let (mantissa, exp) = match rest.find(['e', 'E']) {
            Some(i) => (&rest[..i], rest[i + 1..].parse::<i64>().ok()?),
            None => (rest, 0),
        };
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if int.is_empty() && frac.is_empty() {
            return None;
        }
        let mut digits = Vec::with_capacity(int.len() + frac.len());
        for b in int.bytes().chain(frac.bytes()) {
            if !b.is_ascii_digit() {
                return None;
            }
            digits.push(b - b'0');
        }
        let mut exponent = exp.checked_sub(i64::try_from(frac.len()).ok()?)?;
        while digits.last() == Some(&0) {
            digits.pop();
            exponent += 1;
        }
        let leading = digits.iter().take_while(|d| **d == 0).count();
        digits.drain(..leading);
        if digits.is_empty() {
            return Some(Self {
                negative: false,
                digits,
                exponent: 0,
            });
        }
        Some(Self {
            negative,
            digits,
            exponent,
        })
    }

    /// The exponent of the most significant digit.
    fn magnitude(&self) -> i64 {
        self.exponent + i64::try_from(self.digits.len()).unwrap_or(i64::MAX) - 1
    }

    fn cmp_abs(&self, other: &Self) -> Ordering {
        match (self.digits.is_empty(), other.digits.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            (false, false) => {}
        }
        self.magnitude()
            .cmp(&other.magnitude())
            .then_with(|| self.digits.cmp(&other.digits))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => self.cmp_abs(other),
            (true, true) => other.cmp_abs(self),
        }
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests;
