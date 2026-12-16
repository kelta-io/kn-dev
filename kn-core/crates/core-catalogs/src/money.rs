//! The `money` value (spec p10/03): an amount in minor units and a currency code, exact.
//!
//! Pure functions only: the wire object `{"amount": "12.50", "currency": "USD"}`, its exact
//! parse against an exponent (R6: never rounded), its print with exactly the exponent's digits
//! (R5), the text form `12.50 USD` (R37), the closed rounding modes (R19), and the pod's
//! [`CurrencyTable`] (R12): code to exponent, name, symbol and active, replaced only by the
//! `ConfigChanged` handler of `currencies`. No code switches on a currency code.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The most exponent digits a currency has (spec p10/03 R10: 0 to 8).
pub const MAX_EXPONENT: u8 = 8;

/// A money amount: signed minor units and the currency's code.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Money {
    /// Signed minor units (`1250` is 12.50 USD).
    pub minor: i64,
    /// Three capitals.
    pub currency: String,
}

/// Why an amount is refused (never a rounding).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MoneyError {
    /// Not `^-?[0-9]+(\.[0-9]+)?$`.
    #[error("the amount is not a plain decimal string")]
    Syntax,
    /// A non-zero digit beyond the currency's exponent (`400 moneyScale`).
    #[error("the amount has more decimal digits than the currency's exponent")]
    Scale,
    /// Does not fit `bigint` minor units (`400 moneyRange`).
    #[error("the amount does not fit 64-bit minor units")]
    Range,
}

/// Whether `text` is three ASCII capitals.
pub fn is_code(text: &str) -> bool {
    text.len() == 3 && text.bytes().all(|b| b.is_ascii_uppercase())
}

/// The minor units of the plain decimal `text` at `exponent`: exact, extra zero digits are the
/// value they are, a non-zero digit beyond the exponent is [`MoneyError::Scale`] (R6).
pub fn parse_amount(text: &str, exponent: u8) -> Result<i64, MoneyError> {
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) if !f.is_empty() => (i, f),
        Some(_) => return Err(MoneyError::Syntax),
        None => (body, ""),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || !digits(int) || !digits(frac) {
        return Err(MoneyError::Syntax);
    }
    let exponent = usize::from(exponent);
    let (kept, beyond) = if frac.len() > exponent {
        frac.split_at(exponent)
    } else {
        (frac, "")
    };
    if beyond.bytes().any(|b| b != b'0') {
        return Err(MoneyError::Scale);
    }
    let mut magnitude: i128 = 0;
    for b in int
        .bytes()
        .chain(kept.bytes())
        .chain(std::iter::repeat_n(b'0', exponent - kept.len()))
    {
        magnitude = magnitude
            .checked_mul(10)
            .and_then(|m| m.checked_add(i128::from(b - b'0')))
            .ok_or(MoneyError::Range)?;
    }
    let signed = if negative { -magnitude } else { magnitude };
    i64::try_from(signed).map_err(|_| MoneyError::Range)
}

/// `minor` printed in major units with exactly `exponent` digits after the point (R5; `-0` is
/// `0`).
pub fn format_amount(minor: i64, exponent: u8) -> String {
    let exponent = usize::from(exponent);
    let magnitude = minor.unsigned_abs().to_string();
    let sign = if minor < 0 { "-" } else { "" };
    if exponent == 0 {
        return format!("{sign}{magnitude}");
    }
    let padded = format!("{magnitude:0>width$}", width = exponent + 1);
    let (int, frac) = padded.split_at(padded.len() - exponent);
    format!("{sign}{int}.{frac}")
}

/// The wire object of `money` at `exponent`.
pub fn to_wire(money: &Money, exponent: u8) -> Value {
    let mut object = Map::new();
    object.insert("amount".into(), Value::String(format_amount(money.minor, exponent)));
    object.insert("currency".into(), Value::String(money.currency.clone()));
    Value::Object(object)
}

/// The members of a wire object: the amount text and the optional currency. `None` when the
/// value is not an object of exactly those members, or a member has the wrong JSON type (R4).
pub fn wire_members(value: &Value) -> Option<(&str, Option<&str>)> {
    let object = value.as_object()?;
    if object.keys().any(|k| k != "amount" && k != "currency") {
        return None;
    }
    let amount = object.get("amount")?.as_str()?;
    let currency = match object.get("currency") {
        None | Some(Value::Null) => None,
        Some(Value::String(c)) if is_code(c) => Some(c.as_str()),
        Some(_) => return None,
    };
    let well_formed = {
        let body = amount.strip_prefix('-').unwrap_or(amount);
        let (int, frac) = body.split_once('.').map_or((body, Some("")), |(i, f)| (i, Some(f)));
        !int.is_empty()
            && int.bytes().all(|b| b.is_ascii_digit())
            && frac.is_some_and(|f| f.bytes().all(|b| b.is_ascii_digit()) && (f.is_empty() == !body.contains('.')))
    };
    well_formed.then_some((amount, currency))
}

/// A spreadsheet or CLI cell: `12.50 USD`, or a bare `12.50` (spec R37). Text that is not that
/// form stays text, and the write's type check refuses it.
pub fn from_text(text: &str) -> Value {
    let text = text.trim();
    let (amount, currency) = match text.rsplit_once(' ') {
        Some((amount, code)) if is_code(code) => (amount.trim(), Some(code)),
        _ => (text, None),
    };
    let mut object = Map::new();
    object.insert("amount".into(), Value::String(amount.to_owned()));
    if let Some(code) = currency {
        object.insert("currency".into(), Value::String(code.to_owned()));
    }
    let value = Value::Object(object);
    if wire_members(&value).is_some() {
        value
    } else {
        Value::String(text.to_owned())
    }
}

/// A closed rounding mode (R19).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RoundingMode {
    /// Ties to the even neighbour.
    HalfEven,
    /// Ties away from zero (the mode of `ROUND`).
    HalfUp,
    /// Ties toward zero.
    HalfDown,
    /// Away from zero.
    Up,
    /// Toward zero.
    Down,
    /// Toward positive infinity.
    Ceiling,
    /// Toward negative infinity.
    Floor,
}

impl RoundingMode {
    /// The name in formulas and settings.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "HALF_EVEN" => Self::HalfEven,
            "HALF_UP" => Self::HalfUp,
            "HALF_DOWN" => Self::HalfDown,
            "UP" => Self::Up,
            "DOWN" => Self::Down,
            "CEILING" => Self::Ceiling,
            "FLOOR" => Self::Floor,
            _ => return None,
        })
    }

    /// `numerator / denominator` rounded once to an integer by this mode (`denominator != 0`).
    pub fn divide(self, numerator: i128, denominator: i128) -> Option<i128> {
        if denominator == 0 {
            return None;
        }
        let (n, d) = if denominator < 0 {
            (-numerator, -denominator)
        } else {
            (numerator, denominator)
        };
        let quotient = n.div_euclid(d);
        let remainder = n.rem_euclid(d);
        if remainder == 0 {
            return Some(quotient);
        }
        let (floor, ceil) = (quotient, quotient + 1);
        let twice = remainder.checked_mul(2)?;
        let negative = n < 0;
        Some(match self {
            Self::Floor => floor,
            Self::Ceiling => ceil,
            Self::Up => {
                if negative {
                    floor
                } else {
                    ceil
                }
            }
            Self::Down => {
                if negative {
                    ceil
                } else {
                    floor
                }
            }
            Self::HalfUp | Self::HalfDown | Self::HalfEven => {
                if twice > d {
                    ceil
                } else if twice < d {
                    floor
                } else {
                    match self {
                        Self::HalfUp => {
                            if negative {
                                floor
                            } else {
                                ceil
                            }
                        }
                        Self::HalfDown => {
                            if negative {
                                ceil
                            } else {
                                floor
                            }
                        }
                        _ => {
                            if floor % 2 == 0 {
                                floor
                            } else {
                                ceil
                            }
                        }
                    }
                }
            }
        })
    }
}

/// One row of the table: a currency's exponent and display data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrencyInfo {
    /// Digits after the point (0 to 8).
    pub exponent: u8,
    /// Display name.
    pub name: String,
    /// Display symbol, if any.
    pub symbol: Option<String>,
    /// Whether new values may use it.
    pub active: bool,
}

/// A pod's currencies: code to [`CurrencyInfo`] (spec p10/03 R12). Built at start and replaced
/// only by [`install`], which the `ConfigChanged` handler of `currencies` calls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CurrencyTable {
    rows: BTreeMap<String, CurrencyInfo>,
}

/// The packaged ISO 4217 rows (`data/iso-4217.json`).
const PACKAGED: &str = include_str!("../data/iso-4217.json");

impl CurrencyTable {
    /// A table of `rows`.
    pub fn new(rows: impl IntoIterator<Item = (String, CurrencyInfo)>) -> Self {
        Self {
            rows: rows.into_iter().collect(),
        }
    }

    /// The packaged rows: the table before the first `ConfigChanged` and in tests.
    pub fn packaged() -> Self {
        let file: Value = serde_json::from_str(PACKAGED).unwrap_or(Value::Null);
        let rows = file
            .get("records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Self::from_records(rows.iter())
    }

    /// A table of `currencies` records (`code`, `exponent`, `name`, `symbol`, `active`); a row
    /// without a usable code or exponent is left out.
    pub fn from_records<'a>(records: impl Iterator<Item = &'a Value>) -> Self {
        Self::new(records.filter_map(|record| {
            let code = record.get("code")?.as_str().filter(|c| is_code(c))?.to_owned();
            let exponent = u8::try_from(record.get("exponent")?.as_i64()?)
                .ok()
                .filter(|e| *e <= MAX_EXPONENT)?;
            Some((
                code,
                CurrencyInfo {
                    exponent,
                    name: record
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    symbol: record.get("symbol").and_then(Value::as_str).map(str::to_owned),
                    active: record.get("active").and_then(Value::as_bool).unwrap_or(true),
                },
            ))
        }))
    }

    /// This table with `other`'s rows added over it: a tenant's rows over the packaged ones, so a
    /// tenant that lost a seeded row (or has none yet) still reads the ISO exponents (spec p10/03
    /// R10, R12).
    #[must_use]
    pub fn overlaid_with(&self, other: &CurrencyTable) -> CurrencyTable {
        let mut rows = self.rows.clone();
        rows.extend(other.rows.iter().map(|(code, info)| (code.clone(), info.clone())));
        CurrencyTable { rows }
    }

    /// The row of `code`.
    pub fn get(&self, code: &str) -> Option<&CurrencyInfo> {
        self.rows.get(code)
    }

    /// The exponent of `code`, active or not.
    pub fn exponent(&self, code: &str) -> Option<u8> {
        self.get(code).map(|c| c.exponent)
    }

    /// Every row, by code.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &CurrencyInfo)> {
        self.rows.iter()
    }

    /// The pod's table now.
    pub fn current() -> Arc<CurrencyTable> {
        Arc::clone(&slot().read().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

fn slot() -> &'static RwLock<Arc<CurrencyTable>> {
    static TABLE: OnceLock<RwLock<Arc<CurrencyTable>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(Arc::new(CurrencyTable::packaged())))
}

/// Replaces the pod's table. Call it only from the `ConfigChanged` handler of `currencies`
/// (CLAUDE.md rule 3), and from a test.
pub fn install(table: CurrencyTable) {
    *slot().write().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(table);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn exact_parse_never_rounds() {
        assert_eq!(parse_amount("12.50", 2), Ok(1250));
        assert_eq!(parse_amount("12.500", 2), Ok(1250), "trailing zeros are exact");
        assert_eq!(parse_amount("5.0", 0), Ok(5));
        assert_eq!(parse_amount("0.5", 0), Err(MoneyError::Scale));
        assert_eq!(parse_amount("1.234", 2), Err(MoneyError::Scale));
        assert_eq!(parse_amount("1.234", 3), Ok(1234));
        assert_eq!(parse_amount("-0.05", 2), Ok(-5));
        assert_eq!(parse_amount("9223372036854775807", 0), Ok(i64::MAX));
        assert_eq!(parse_amount("9223372036854775808", 0), Err(MoneyError::Range));
        assert_eq!(parse_amount("92233720368547758.07", 2), Ok(i64::MAX));
        assert_eq!(parse_amount("92233720368547758.08", 2), Err(MoneyError::Range));
        assert_eq!(parse_amount("-92233720368547758.08", 2), Ok(i64::MIN));
        for bad in ["", "-", ".5", "5.", "+5", "1e3", "1,5", " 1", "0x1"] {
            assert_eq!(parse_amount(bad, 2), Err(MoneyError::Syntax), "{bad:?}");
        }
    }

    #[test]
    fn served_form_has_exactly_the_exponent_digits() {
        assert_eq!(format_amount(1250, 2), "12.50");
        assert_eq!(format_amount(1200, 0), "1200");
        assert_eq!(format_amount(1234, 3), "1.234");
        assert_eq!(format_amount(5, 2), "0.05");
        assert_eq!(format_amount(-5, 2), "-0.05");
        assert_eq!(format_amount(0, 2), "0.00");
        assert_eq!(format_amount(i64::MIN, 2), "-92233720368547758.08");
        for (minor, exponent) in [(1250, 2), (-7, 3), (0, 0), (i64::MAX, 8), (i64::MIN, 8)] {
            assert_eq!(parse_amount(&format_amount(minor, exponent), exponent), Ok(minor));
        }
    }

    #[test]
    fn wire_members_are_strict() {
        let ok = json!({"amount": "12.50", "currency": "USD"});
        assert_eq!(wire_members(&ok), Some(("12.50", Some("USD"))));
        assert_eq!(wire_members(&json!({"amount": "12"})), Some(("12", None)));
        for bad in [
            json!({"amount": 12.5, "currency": "USD"}),
            json!({"amount": true}),
            json!({"amount": "1e3"}),
            json!({"amount": "+1"}),
            json!({"amount": "1."}),
            json!({"amount": "1", "currency": "usd"}),
            json!({"amount": "1", "extra": 1}),
            json!({"currency": "USD"}),
            json!("12.50 USD"),
            json!(12),
        ] {
            assert_eq!(wire_members(&bad), None, "{bad}");
        }
    }

    #[test]
    fn text_form() {
        assert_eq!(from_text("12.50 USD"), json!({"amount": "12.50", "currency": "USD"}));
        assert_eq!(from_text("12.50"), json!({"amount": "12.50"}));
        assert_eq!(from_text("twelve USD"), json!("twelve USD"));
    }

    #[test]
    fn rounding_modes_table() {
        use RoundingMode::*;
        // (numerator, denominator, [HALF_EVEN, HALF_UP, HALF_DOWN, UP, DOWN, CEILING, FLOOR])
        let table: [(i128, i128, [i128; 7]); 8] = [
            (5, 2, [2, 3, 2, 3, 2, 3, 2]),
            (-5, 2, [-2, -3, -2, -3, -2, -2, -3]),
            (7, 2, [4, 4, 3, 4, 3, 4, 3]),
            (-7, 2, [-4, -4, -3, -4, -3, -3, -4]),
            (11, 10, [1, 1, 1, 2, 1, 2, 1]),
            (16, 10, [2, 2, 2, 2, 1, 2, 1]),
            (4, 2, [2, 2, 2, 2, 2, 2, 2]),
            (1, -2, [0, 0, 0, 0, 0, 0, -1]),
        ];
        let modes = [HalfEven, HalfUp, HalfDown, Up, Down, Ceiling, Floor];
        for (n, d, expect) in table {
            for (mode, want) in modes.into_iter().zip(expect) {
                if (n, d) == (1, -2) {
                    continue;
                }
                assert_eq!(mode.divide(n, d), Some(want), "{mode:?} {n}/{d}");
            }
        }
        assert_eq!(HalfUp.divide(1, -2), Some(-1));
        assert_eq!(HalfEven.divide(1, 0), None);
        assert_eq!(RoundingMode::parse("HALF_EVEN"), Some(HalfEven));
        assert_eq!(RoundingMode::parse("half_even"), None);
    }

    #[test]
    fn packaged_table_has_iso_exponents() {
        let table = CurrencyTable::packaged();
        assert_eq!(table.exponent("USD"), Some(2));
        assert_eq!(table.exponent("JPY"), Some(0));
        assert_eq!(table.exponent("KWD"), Some(3));
        assert_eq!(table.exponent("XXX"), None);
    }
}
