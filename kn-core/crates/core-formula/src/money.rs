//! Money in formulas (kn-dev spec p10/03 R16-R24): an exact amount in minor units with its
//! currency's exponent, the seven rounding modes, and rate resolution (R15).
//!
//! A money value is `{minor, code, exp}`; arithmetic never mixes codes and every product or
//! quotient rounds exactly once, from the exact rational, in a named mode. The exponents and the
//! rates are inputs of the evaluation ([`crate::Environment`]), like the clock: nothing is read
//! from the process.

use std::sync::Arc;

use num_bigint::{BigInt, Sign};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::error::{ErrorKind, FormulaError, Result};

/// A money value: minor units of one currency. `exp` is that currency's ISO 4217 exponent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Money {
    pub(crate) minor: i64,
    pub(crate) code: Arc<str>,
    pub(crate) exp: u8,
}

/// The rounding modes of R19: a closed set named by a literal text argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    HalfEven,
    HalfUp,
    HalfDown,
    Up,
    Down,
    Ceiling,
    Floor,
}

impl Mode {
    pub(crate) fn parse(name: &str) -> Option<Mode> {
        Some(match name {
            "HALF_EVEN" => Mode::HalfEven,
            "HALF_UP" => Mode::HalfUp,
            "HALF_DOWN" => Mode::HalfDown,
            "UP" => Mode::Up,
            "DOWN" => Mode::Down,
            "CEILING" => Mode::Ceiling,
            "FLOOR" => Mode::Floor,
            _ => return None,
        })
    }
}

fn err(kind: ErrorKind, message: &str) -> FormulaError {
    FormulaError::new(kind, message)
}

fn pow10(n: u32) -> BigInt {
    BigInt::from(10).pow(n)
}

/// `num / den` rounded once to an integer in `mode`. `den` must be non-zero.
pub(crate) fn round_div(num: BigInt, den: BigInt, mode: Mode) -> BigInt {
    let (num, den) = if den.sign() == Sign::Minus {
        (-num, -den)
    } else {
        (num, den)
    };
    let mut q = &num / &den;
    let mut r = &num % &den;
    if r.sign() == Sign::Minus {
        q -= 1;
        r += &den;
    }
    // Now `num = q * den + r` with `0 <= r < den`: `q` is the floor.
    if r.sign() == Sign::NoSign {
        return q;
    }
    let positive = num.sign() == Sign::Plus;
    let floor = q.clone();
    let ceil = q + 1;
    match mode {
        Mode::Floor => floor,
        Mode::Ceiling => ceil,
        Mode::Down => {
            if positive {
                floor
            } else {
                ceil
            }
        }
        Mode::Up => {
            if positive {
                ceil
            } else {
                floor
            }
        }
        Mode::HalfEven | Mode::HalfUp | Mode::HalfDown => {
            let twice: BigInt = &r * 2;
            match twice.cmp(&den) {
                std::cmp::Ordering::Less => floor,
                std::cmp::Ordering::Greater => ceil,
                std::cmp::Ordering::Equal => match mode {
                    Mode::HalfUp => {
                        if positive {
                            ceil
                        } else {
                            floor
                        }
                    }
                    Mode::HalfDown => {
                        if positive {
                            floor
                        } else {
                            ceil
                        }
                    }
                    _ => {
                        if (&floor % BigInt::from(2)).sign() == Sign::NoSign {
                            floor
                        } else {
                            ceil
                        }
                    }
                },
            }
        }
    }
}

fn to_minor(value: BigInt) -> Result<i64> {
    i64::try_from(&value).map_err(|_| FormulaError::overflow())
}

fn decimal_parts(d: Decimal) -> (BigInt, u32) {
    (BigInt::from(d.mantissa()), d.scale())
}

impl Money {
    /// A money value from the wire object's members. `table` is the host's exponent table; with
    /// none, the exponent is the amount's own digit count (a served amount has exactly the
    /// exponent's digits, spec R5).
    pub(crate) fn from_wire(
        amount: &str,
        code: &str,
        table: Option<&std::collections::BTreeMap<String, u8>>,
    ) -> Result<Money> {
        let bad = || err(ErrorKind::Type, "Field value does not match its declared type");
        let (neg, digits) = match amount.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, amount),
        };
        let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
        let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || !numeric(whole) || !numeric(frac) || (digits.contains('.') && frac.is_empty()) {
            return Err(bad());
        }
        if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(bad());
        }
        let exp = match table {
            Some(table) => *table
                .get(code)
                .ok_or_else(|| err(ErrorKind::MoneyCurrency, "Unknown currency"))?,
            None => u8::try_from(frac.len()).map_err(|_| bad())?,
        };
        let exp_len = usize::from(exp);
        let (kept, extra) = if frac.len() > exp_len {
            frac.split_at(exp_len)
        } else {
            (frac, "")
        };
        if extra.bytes().any(|b| b != b'0') {
            return Err(err(
                ErrorKind::MoneyScale,
                "Amount has more digits than the currency's exponent",
            ));
        }
        let mut text = String::with_capacity(whole.len() + exp_len);
        text.push_str(whole);
        text.push_str(kept);
        for _ in kept.len()..exp_len {
            text.push('0');
        }
        let magnitude: i128 = text.parse().map_err(|_| FormulaError::overflow())?;
        let minor = i64::try_from(if neg { -magnitude } else { magnitude }).map_err(|_| FormulaError::overflow())?;
        Ok(Money {
            minor,
            code: Arc::from(code),
            exp,
        })
    }

    /// The amount as the wire text: exactly `exp` fraction digits.
    pub(crate) fn amount_text(&self) -> String {
        let negative = self.minor < 0;
        let digits = self.minor.unsigned_abs().to_string();
        let exp = usize::from(self.exp);
        let padded = if digits.len() <= exp {
            format!("{}{digits}", "0".repeat(exp + 1 - digits.len()))
        } else {
            digits
        };
        let (whole, frac) = padded.split_at(padded.len() - exp);
        let mut out = String::new();
        if negative && self.minor != 0 {
            out.push('-');
        }
        out.push_str(whole);
        if exp > 0 {
            out.push('.');
            out.push_str(frac);
        }
        out
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"amount": self.amount_text(), "currency": &*self.code})
    }

    /// The exact amount in major units.
    pub(crate) fn amount(&self) -> Decimal {
        Decimal::from_i128_with_scale(i128::from(self.minor), u32::from(self.exp))
    }

    pub(crate) fn same_currency(&self, other: &Money) -> Result<()> {
        if self.code == other.code {
            Ok(())
        } else {
            Err(err(
                ErrorKind::MoneyCurrencyMismatch,
                "Amounts are in different currencies",
            ))
        }
    }

    pub(crate) fn with_minor(&self, minor: i64) -> Money {
        Money {
            minor,
            code: self.code.clone(),
            exp: self.exp,
        }
    }

    /// `MONEY(amount, currency [, mode])`: exact unless a mode is given.
    pub(crate) fn from_amount(amount: Decimal, code: &str, exp: u8, mode: Option<Mode>) -> Result<Money> {
        let (mantissa, scale) = decimal_parts(amount);
        let num = mantissa * pow10(u32::from(exp));
        let den = pow10(scale);
        let minor = match mode {
            Some(mode) => round_div(num, den, mode),
            None => {
                if (&num % &den).sign() != Sign::NoSign {
                    return Err(err(
                        ErrorKind::MoneyScale,
                        "Amount has more digits than the currency's exponent",
                    ));
                }
                num / den
            }
        };
        Ok(Money {
            minor: to_minor(minor)?,
            code: Arc::from(code),
            exp,
        })
    }

    /// `MULTIPLY(m, factor, mode)`: rounds once.
    pub(crate) fn multiply(&self, factor: Decimal, mode: Mode) -> Result<Money> {
        let (mantissa, scale) = decimal_parts(factor);
        Ok(self.with_minor(to_minor(round_div(
            BigInt::from(self.minor) * mantissa,
            pow10(scale),
            mode,
        ))?))
    }

    /// `DIVIDE(m, divisor, mode)`: rounds once.
    pub(crate) fn divide(&self, divisor: Decimal, mode: Mode) -> Result<Money> {
        if divisor.is_zero() {
            return Err(err(ErrorKind::DivisionByZero, "Division by zero"));
        }
        let (mantissa, scale) = decimal_parts(divisor);
        Ok(self.with_minor(to_minor(round_div(
            BigInt::from(self.minor) * pow10(scale),
            mantissa,
            mode,
        ))?))
    }

    /// The exact ratio of two amounts of one currency, as a number.
    pub(crate) fn ratio(&self, other: &Money) -> Result<Decimal> {
        self.same_currency(other)?;
        crate::decimal::divide(Decimal::from(self.minor), Decimal::from(other.minor))
    }

    /// `CONVERT`: `to_exp` is the target's exponent; the rate is as stored, `inverse` when the
    /// pair is the stored one reversed (a division by the stored rate, never a rounded reciprocal).
    pub(crate) fn convert(&self, to: &str, to_exp: u8, rate: Decimal, inverse: bool, mode: Mode) -> Result<Money> {
        let (mantissa, scale) = decimal_parts(rate);
        let diff = i32::from(to_exp) - i32::from(self.exp);
        let up = pow10(diff.max(0).unsigned_abs());
        let down = pow10((-diff).max(0).unsigned_abs());
        let minor = BigInt::from(self.minor);
        let (num, den) = if inverse {
            (minor * pow10(scale) * up, mantissa * down)
        } else {
            (minor * mantissa * up, pow10(scale) * down)
        };
        if den.sign() == Sign::NoSign {
            return Err(err(ErrorKind::DivisionByZero, "Division by zero"));
        }
        Ok(Money {
            minor: to_minor(round_div(num, den, mode))?,
            code: Arc::from(to),
            exp: to_exp,
        })
    }
}

/// One `fx-rates` row as the evaluation environment carries it (spec R13): one unit of `base`
/// is `rate` units of `quote` on every day from `valid_from` to `valid_to` (open-ended if absent).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RateRow {
    /// The currency one unit of which the rate states.
    pub base: String,
    /// The currency the rate is in.
    pub quote: String,
    /// The stored rate, decimal text.
    pub rate: String,
    /// The publisher's name.
    pub source: String,
    /// First day of validity, `YYYY-MM-DD`.
    pub valid_from: String,
    /// Last day of validity, `YYYY-MM-DD`; absent means open-ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
}

/// The rate resolution of R15: the direct pair, else the inverse pair; never a third currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateMatch {
    /// The stored rate of the matched row.
    pub rate: String,
    /// True when the row is the reverse pair and the rate applies as a division.
    pub inverse: bool,
    /// The matched row's `validFrom`.
    pub valid_from: String,
    /// The source the match was made under.
    pub source: String,
}

/// Why a rate could not be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateError {
    /// No row of the pair is valid on the day, directly or inversely.
    NotFound,
    /// Neither an argument nor the default setting names a source.
    SourceRequired,
}

/// The one rate resolution function (spec p10/03 R15): used by `CONVERT`, `FXRATE` and the flow
/// tool `money.convert`. `rows` may hold more than the pair; dates compare as `YYYY-MM-DD` text.
pub fn resolve_rate(
    rows: &[RateRow],
    from: &str,
    to: &str,
    as_of: &str,
    source: Option<&str>,
    default_source: Option<&str>,
) -> std::result::Result<RateMatch, RateError> {
    let source = source.or(default_source).ok_or(RateError::SourceRequired)?;
    let find = |base: &str, quote: &str| {
        rows.iter().find(|row| {
            row.base == base
                && row.quote == quote
                && row.source == source
                && row.valid_from.as_str() <= as_of
                && row.valid_to.as_deref().is_none_or(|end| as_of <= end)
        })
    };
    let (row, inverse) = match find(from, to) {
        Some(row) => (row, false),
        None => (find(to, from).ok_or(RateError::NotFound)?, true),
    };
    Ok(RateMatch {
        rate: row.rate.clone(),
        inverse,
        valid_from: row.valid_from.clone(),
        source: row.source.clone(),
    })
}

/// What `money.convert` returns beside the converted amount (R22): the rate applied as stored, the
/// source and the day of the matched row, and whether the pair was the stored one reversed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    /// The converted amount, in minor units of the target currency.
    pub minor: i64,
    /// The target currency's exponent.
    pub exponent: u8,
    /// The stored rate of the matched row (`"1"` when the currency did not change).
    pub rate: String,
    /// True when the stored pair is the reverse of the requested one (a division).
    pub inverse: bool,
    /// The source the match was made under; `None` when the currency did not change.
    pub source: Option<String>,
    /// The matched row's `validFrom`; `None` when the currency did not change.
    pub rate_date: Option<String>,
}

/// Why [`convert_amount`] could not convert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    /// The rate resolution failed (R15).
    Rate(RateError),
    /// The rounding mode is none of R19's.
    Mode,
    /// The result does not fit a `bigint`.
    Overflow,
}

/// `CONVERT` as the flow tool `money.convert` runs it (R22): the same rate resolution and the same
/// exact, once-rounded arithmetic as the formula function, with the evidence of the match.
///
/// # Errors
/// See [`ConvertError`].
#[allow(clippy::too_many_arguments)] // the function's own arguments, as `CONVERT` has them
pub fn convert_amount(
    minor: i64,
    from: (&str, u8),
    to: (&str, u8),
    rows: &[RateRow],
    as_of: &str,
    source: Option<&str>,
    default_source: Option<&str>,
    mode: &str,
) -> std::result::Result<Conversion, ConvertError> {
    let mode = Mode::parse(mode).ok_or(ConvertError::Mode)?;
    if from.0 == to.0 {
        return Ok(Conversion {
            minor,
            exponent: to.1,
            rate: "1".to_owned(),
            inverse: false,
            source: None,
            rate_date: None,
        });
    }
    let found = resolve_rate(rows, from.0, to.0, as_of, source, default_source).map_err(ConvertError::Rate)?;
    let rate = Decimal::from_str_exact(&found.rate).map_err(|_| ConvertError::Overflow)?;
    let money = Money {
        minor,
        code: Arc::from(from.0),
        exp: from.1,
    };
    let converted = money
        .convert(to.0, to.1, rate, found.inverse, mode)
        .map_err(|_| ConvertError::Overflow)?;
    Ok(Conversion {
        minor: converted.minor,
        exponent: to.1,
        rate: found.rate,
        inverse: found.inverse,
        source: Some(found.source),
        rate_date: Some(found.valid_from),
    })
}

/// `FXRATE` for an inverse pair: the stored rate's reciprocal, rounded half-even to 12 digits.
pub(crate) fn reciprocal(rate: Decimal) -> Result<Decimal> {
    if rate.is_zero() {
        return Err(err(ErrorKind::DivisionByZero, "Division by zero"));
    }
    let (mantissa, scale) = decimal_parts(rate);
    let q = round_div(pow10(12 + scale), mantissa, Mode::HalfEven);
    let q = i128::try_from(&q).map_err(|_| FormulaError::overflow())?;
    Ok(Decimal::from_i128_with_scale(q, 12).normalize())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    /// R22: the tool's conversion is the formula's, with the matched row as evidence.
    #[test]
    fn convert_amount_returns_the_evidence() {
        let rows = vec![RateRow {
            base: "EUR".into(),
            quote: "USD".into(),
            rate: "1.10".into(),
            source: "ecb".into(),
            valid_from: "2026-01-01".into(),
            valid_to: None,
        }];
        let direct = convert_amount(
            1000,
            ("EUR", 2),
            ("USD", 2),
            &rows,
            "2026-01-15",
            Some("ecb"),
            None,
            "HALF_EVEN",
        )
        .unwrap();
        assert_eq!((direct.minor, direct.inverse), (1100, false));
        assert_eq!(direct.rate_date.as_deref(), Some("2026-01-01"));
        let inverse = convert_amount(
            1100,
            ("USD", 2),
            ("EUR", 2),
            &rows,
            "2026-01-15",
            None,
            Some("ecb"),
            "HALF_EVEN",
        )
        .unwrap();
        assert_eq!(
            (inverse.minor, inverse.inverse, inverse.rate.as_str()),
            (1000, true, "1.10")
        );
        let same = convert_amount(5, ("USD", 2), ("USD", 2), &rows, "2026-01-15", None, None, "UP").unwrap();
        assert_eq!((same.minor, same.source), (5, None));
        assert_eq!(
            convert_amount(1, ("EUR", 2), ("USD", 2), &rows, "2026-01-15", None, None, "UP"),
            Err(ConvertError::Rate(RateError::SourceRequired))
        );
        assert_eq!(
            convert_amount(1, ("EUR", 2), ("USD", 2), &rows, "2025-12-31", Some("ecb"), None, "UP"),
            Err(ConvertError::Rate(RateError::NotFound))
        );
        assert_eq!(
            convert_amount(
                1,
                ("EUR", 2),
                ("USD", 2),
                &rows,
                "2026-01-15",
                Some("ecb"),
                None,
                "ROUND"
            ),
            Err(ConvertError::Mode)
        );
    }

    fn d(s: &str) -> Decimal {
        Decimal::from_str_exact(s).unwrap()
    }
    fn usd(minor: i64) -> Money {
        Money {
            minor,
            code: Arc::from("USD"),
            exp: 2,
        }
    }

    #[test]
    fn rounding_modes_table() {
        // value 2.5, 3.5, -2.5, 2.4, 2.6 at each mode
        let cases: [(&str, [i64; 5]); 7] = [
            ("HALF_EVEN", [2, 4, -2, 2, 3]),
            ("HALF_UP", [3, 4, -3, 2, 3]),
            ("HALF_DOWN", [2, 3, -2, 2, 3]),
            ("UP", [3, 4, -3, 3, 3]),
            ("DOWN", [2, 3, -2, 2, 2]),
            ("CEILING", [3, 4, -2, 3, 3]),
            ("FLOOR", [2, 3, -3, 2, 2]),
        ];
        let inputs = [(25, 10), (35, 10), (-25, 10), (24, 10), (26, 10)];
        for (name, expected) in cases {
            let mode = Mode::parse(name).unwrap();
            for ((n, den), want) in inputs.iter().zip(expected) {
                let got = round_div(BigInt::from(*n), BigInt::from(*den), mode);
                assert_eq!(got, BigInt::from(want), "{name} {n}/{den}");
            }
        }
    }

    #[test]
    fn multiply_divide_round_once() {
        // 10.00 USD * 0.333333 HALF_EVEN = 3.33
        assert_eq!(usd(1000).multiply(d("0.333333"), Mode::HalfEven).unwrap().minor, 333);
        // 100.00 / 3 HALF_UP = 33.33; UP = 33.34
        assert_eq!(usd(10000).divide(d("3"), Mode::HalfUp).unwrap().minor, 3333);
        assert_eq!(usd(10000).divide(d("3"), Mode::Up).unwrap().minor, 3334);
        assert_eq!(
            usd(1).divide(d("0"), Mode::Up).unwrap_err().kind,
            ErrorKind::DivisionByZero
        );
    }

    #[test]
    fn wire_form_round_trips_with_exponent_digits() {
        let m = Money::from_wire("-0.05", "USD", None).unwrap();
        assert_eq!((m.minor, m.exp), (-5, 2));
        assert_eq!(m.amount_text(), "-0.05");
        assert_eq!(Money::from_wire("1200", "JPY", None).unwrap().amount_text(), "1200");
        let table = std::collections::BTreeMap::from([("JPY".to_string(), 0u8), ("KWD".to_string(), 3u8)]);
        assert_eq!(Money::from_wire("5.0", "JPY", Some(&table)).unwrap().minor, 5);
        assert_eq!(
            Money::from_wire("0.5", "JPY", Some(&table)).unwrap_err().kind,
            ErrorKind::MoneyScale
        );
        assert_eq!(
            Money::from_wire("1.234", "KWD", Some(&table)).unwrap().amount_text(),
            "1.234"
        );
        assert_eq!(
            Money::from_wire("1", "XXX", Some(&table)).unwrap_err().kind,
            ErrorKind::MoneyCurrency
        );
    }

    #[test]
    fn convert_direct_and_inverse_exact() {
        // 100.00 USD -> JPY at 150.5: 15050 JPY
        let direct = usd(10000).convert("JPY", 0, d("150.5"), false, Mode::HalfEven).unwrap();
        assert_eq!((direct.minor, direct.exp), (15050, 0));
        // 15050 JPY -> USD by the inverse of USD/JPY 150.5: 100.00 exactly
        let jpy = Money {
            minor: 15050,
            code: Arc::from("JPY"),
            exp: 0,
        };
        let back = jpy.convert("USD", 2, d("150.5"), true, Mode::HalfEven).unwrap();
        assert_eq!(back.minor, 10000);
        assert_eq!(reciprocal(d("4")).unwrap().to_string(), "0.25");
    }

    #[test]
    fn rates_resolve_direct_then_inverse() {
        let row = |base: &str, quote: &str, from: &str, to: Option<&str>| RateRow {
            base: base.into(),
            quote: quote.into(),
            rate: "1.1".into(),
            source: "ecb".into(),
            valid_from: from.into(),
            valid_to: to.map(Into::into),
        };
        let rows = [row("EUR", "USD", "2026-01-01", Some("2026-01-31"))];
        let hit = resolve_rate(&rows, "EUR", "USD", "2026-01-15", Some("ecb"), None).unwrap();
        assert!(!hit.inverse);
        assert!(
            resolve_rate(&rows, "USD", "EUR", "2026-01-15", None, Some("ecb"))
                .unwrap()
                .inverse
        );
        assert_eq!(
            resolve_rate(&rows, "EUR", "USD", "2026-02-01", Some("ecb"), None),
            Err(RateError::NotFound)
        );
        assert_eq!(
            resolve_rate(&rows, "EUR", "USD", "2026-01-15", None, None),
            Err(RateError::SourceRequired)
        );
    }
}
