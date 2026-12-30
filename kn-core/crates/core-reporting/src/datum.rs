//! One value of a table: exact numbers, amounts with their currency, anything else as a record
//! serves it (K3, K6: no binary float anywhere).

use std::cmp::Ordering;

use core_catalogs::money::RoundingMode;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};

use crate::access::Kind;

/// A value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Datum {
    /// A number.
    Number(Decimal),
    /// An amount, with the currency's own number of decimals.
    Money(Decimal, String),
    /// Text, a date, a boolean.
    Other(Value),
}

/// `value` rounded half-even to `scale`, as `_aggregate` rounds an average.
pub(crate) fn rounded(value: Decimal, scale: u32) -> Decimal {
    value
        .round_dp_with_strategy(scale, RoundingStrategy::MidpointNearestEven)
        .normalize()
}

/// `amount / divisor` in whole units of the currency.
pub(crate) fn money_over(amount: Decimal, divisor: i128, mode: RoundingMode) -> Option<Decimal> {
    let minor = mode.divide(amount.mantissa(), divisor)?;
    Decimal::try_from_i128_with_scale(minor, amount.scale()).ok()
}

impl Datum {
    /// A number from its text; text no `Decimal` holds stays text.
    pub(crate) fn number(text: &str) -> Datum {
        text.parse()
            .map_or_else(|_| Datum::Other(Value::String(text.to_owned())), Datum::Number)
    }

    /// The amount of `minor` units.
    pub(crate) fn money(minor: i128, exponent: u8, currency: &str) -> Option<Datum> {
        let amount = Decimal::try_from_i128_with_scale(minor, u32::from(exponent)).ok()?;
        Some(Datum::Money(amount, currency.to_owned()))
    }

    /// The number, an amount's too.
    pub(crate) fn magnitude(&self) -> Option<Decimal> {
        match self {
            Datum::Number(number) | Datum::Money(number, _) => Some(*number),
            Datum::Other(_) => None,
        }
    }

    /// Both magnitudes, unless they are amounts of two currencies (R13).
    pub(crate) fn both(&self, other: &Datum) -> Option<(Decimal, Decimal)> {
        match (self, other) {
            (Datum::Money(_, a), Datum::Money(_, b)) if a != b => None,
            _ => Some((self.magnitude()?, other.magnitude()?)),
        }
    }

    /// The same kind of value with another number.
    pub(crate) fn with(&self, number: Decimal) -> Datum {
        match self {
            Datum::Money(_, currency) => Datum::Money(number, currency.clone()),
            _ => Datum::Number(number.normalize()),
        }
    }

    /// The wire form: a number as text.
    pub(crate) fn json(&self) -> Value {
        match self {
            Datum::Number(number) => json!(number.normalize().to_string()),
            Datum::Money(amount, currency) => json!({"amount": amount.to_string(), "currency": currency}),
            Datum::Other(value) => value.clone(),
        }
    }

    /// A formula's answer.
    pub(crate) fn read(value: &Value, kind: Kind, scale: u32) -> Option<Datum> {
        match (value, kind) {
            (Value::Null, _) => None,
            (Value::Object(money), _) => Some(Datum::Money(
                money.get("amount")?.as_str()?.parse().ok()?,
                money.get("currency")?.as_str()?.to_owned(),
            )),
            (value, Kind::Number) => {
                let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
                let number: Decimal = text.parse().or_else(|_| Decimal::from_scientific(&text)).ok()?;
                Some(Datum::Number(rounded(number, scale)))
            }
            (value, _) => Some(Datum::Other(value.clone())),
        }
    }
}

/// Text in the order of what it says: a number, an instant, else its bytes.
pub(crate) fn text_order(a: &str, b: &str) -> Ordering {
    if let (Ok(a), Ok(b)) = (a.parse::<jiff::Timestamp>(), b.parse::<jiff::Timestamp>()) {
        return a.cmp(&b);
    }
    a.as_bytes().cmp(b.as_bytes())
}

/// The order of two cells: empty ones last, amounts by currency and then amount (K3).
pub(crate) fn order(a: Option<&Datum>, b: Option<&Datum>, descending: bool) -> Ordering {
    let turned = |ordering: Ordering| if descending { ordering.reverse() } else { ordering };
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(Datum::Money(a, x)), Some(Datum::Money(b, y))) => x.cmp(y).then_with(|| turned(a.cmp(b))),
        (Some(Datum::Other(a)), Some(Datum::Other(b))) => turned(match (a, b) {
            (Value::String(a), Value::String(b)) => text_order(a, b),
            (a, b) => a.as_bool().cmp(&b.as_bool()),
        }),
        (Some(a), Some(b)) => turned(a.magnitude().cmp(&b.magnitude())),
    }
}
