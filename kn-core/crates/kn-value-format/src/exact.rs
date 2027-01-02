//! Exact decimal arithmetic for display logic (kn-dev spec p2/43 R24, p2/46 R33, R35): a value is
//! `coefficient × 10^-scale` in a big integer, so `0.3 − 0.1` is `0.2`. Values arrive as JSON
//! numbers (read through their JavaScript text) or decimal strings (p2/03 measures). The port of
//! `@kn/blocks`' `decimal-exact.ts`.

use std::cmp::Ordering;

use num_bigint::BigInt;
use serde_json::Value;

use crate::number::js_number;

/// Exponents past this are refused, so a hostile `1e999999999` cannot allocate a huge integer.
const MAX_EXPONENT: i64 = 1000;

/// How a value is rounded to fewer fractional digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
    /// Ties to even (the stat delta, p2/43 R24).
    HalfEven,
    /// Ties away from zero (ICU's and `Intl`'s default, `halfExpand`).
    HalfExpand,
}

/// `format/value.ts`'s `DECIMAL_TEXT`: `[+-]digits[.digits][e[+-]digits]`, with no limit on the
/// exponent (a value `Decimal::parse` refuses can still be a numeric input).
pub fn is_decimal_text(text: &str) -> bool {
    let rest = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (body, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    let body_ok = match body.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction) && !(whole.is_empty() && fraction.is_empty()),
        None => !body.is_empty() && digits(body),
    };
    let exponent_ok = exponent.is_none_or(|exponent| {
        let unsigned = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !unsigned.is_empty() && digits(unsigned)
    });
    body_ok && exponent_ok
}

/// A decimal number, exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decimal {
    coefficient: BigInt,
    /// Digits after the point; never negative.
    scale: u32,
}

fn ten_pow(exponent: u32) -> BigInt {
    BigInt::from(10_u8).pow(exponent)
}

impl Decimal {
    /// Zero.
    pub fn zero() -> Self {
        Self {
            coefficient: BigInt::ZERO,
            scale: 0,
        }
    }

    /// A whole number.
    pub fn from_int(value: i64) -> Self {
        Self {
            coefficient: BigInt::from(value),
            scale: 0,
        }
    }

    /// A JSON number or a decimal string read exactly; `None` for anything else.
    pub fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => Self::parse(&js_number(number)),
            Value::String(text) => Self::parse(text),
            _ => None,
        }
    }

    /// Decimal text: `[+-]digits[.digits][e[+-]digits]`, as `decimal-exact.ts` reads it.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let mut index = 0;
        let negative = match bytes.first() {
            Some(b'-') => {
                index = 1;
                true
            }
            Some(b'+') => {
                index = 1;
                false
            }
            _ => false,
        };
        let rest = &text[index..];
        let (body, exponent) = match rest.find(['e', 'E']) {
            Some(at) => (&rest[..at], Some(&rest[at + 1..])),
            None => (rest, None),
        };
        let (whole, fraction) = match body.split_once('.') {
            Some((whole, fraction)) => (whole, fraction),
            None => (body, ""),
        };
        let digits_only = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if !digits_only(whole) || !digits_only(fraction) {
            return None;
        }
        // `1.` and `.5` are numbers; `.` alone and `` are not.
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }
        if whole.is_empty() && !body.contains('.') {
            return None;
        }
        let exponent: i64 = match exponent {
            None => 0,
            Some(text) => {
                let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
                if unsigned.is_empty() || !digits_only(unsigned) || unsigned.len() > 6 {
                    return None;
                }
                text.parse().ok()?
            }
        };
        if exponent.abs() > MAX_EXPONENT {
            return None;
        }
        let mut digits = format!("{whole}{fraction}");
        let mut scale = i64::try_from(fraction.len()).ok()? - exponent;
        if scale < 0 {
            digits.push_str(&"0".repeat(usize::try_from(-scale).ok()?));
            scale = 0;
        }
        let magnitude: BigInt = if digits.is_empty() {
            BigInt::ZERO
        } else {
            digits.parse().ok()?
        };
        Some(
            Self {
                coefficient: if negative { -magnitude } else { magnitude },
                scale: u32::try_from(scale).ok()?,
            }
            .normalized(),
        )
    }

    /// Trailing fractional zeros dropped, so equal values have equal parts.
    fn normalized(mut self) -> Self {
        let ten = BigInt::from(10_u8);
        while self.scale > 0 && (&self.coefficient % &ten) == BigInt::ZERO {
            self.coefficient /= &ten;
            self.scale -= 1;
        }
        if self.coefficient == BigInt::ZERO {
            self.scale = 0;
        }
        self
    }

    fn rescaled(&self, scale: u32) -> BigInt {
        &self.coefficient * ten_pow(scale - self.scale)
    }

    /// Whether it is zero.
    pub fn is_zero(&self) -> bool {
        self.coefficient == BigInt::ZERO
    }

    /// Whether it is below zero.
    pub fn is_negative(&self) -> bool {
        self.coefficient < BigInt::ZERO
    }

    /// Its distance from zero.
    pub fn abs(&self) -> Self {
        Self {
            coefficient: if self.is_negative() {
                -&self.coefficient
            } else {
                self.coefficient.clone()
            },
            scale: self.scale,
        }
    }

    /// `self + other`, exactly.
    pub fn add(&self, other: &Self) -> Self {
        let scale = self.scale.max(other.scale);
        Self {
            coefficient: self.rescaled(scale) + other.rescaled(scale),
            scale,
        }
        .normalized()
    }

    /// `self - other`, exactly.
    pub fn subtract(&self, other: &Self) -> Self {
        let scale = self.scale.max(other.scale);
        Self {
            coefficient: self.rescaled(scale) - other.rescaled(scale),
            scale,
        }
        .normalized()
    }

    /// `self × other`, exactly.
    pub fn multiply(&self, other: &Self) -> Self {
        Self {
            coefficient: &self.coefficient * &other.coefficient,
            scale: self.scale + other.scale,
        }
        .normalized()
    }

    /// `self × 10^-digits`, exactly (bytes to kilobytes, a percent to its fraction).
    pub fn shifted_down(&self, digits: u32) -> Self {
        Self {
            coefficient: self.coefficient.clone(),
            scale: self.scale + digits,
        }
        .normalized()
    }

    /// `self / other` rounded to `digits` fractional digits; `None` for a zero divisor.
    pub fn divide(&self, other: &Self, digits: u32, rounding: Rounding) -> Option<Self> {
        if other.is_zero() {
            return None;
        }
        // (cn / 10^sn) / (cd / 10^sd) scaled by 10^digits = cn × 10^(digits + sd − sn) / cd.
        let mut top = self.coefficient.clone();
        let mut bottom = other.coefficient.clone();
        let shift = i64::from(digits) + i64::from(other.scale) - i64::from(self.scale);
        let shift_by = u32::try_from(shift.unsigned_abs()).ok()?;
        if shift >= 0 {
            top *= ten_pow(shift_by);
        } else {
            bottom *= ten_pow(shift_by);
        }
        if bottom < BigInt::ZERO {
            top = -top;
            bottom = -bottom;
        }
        Some(
            Self {
                coefficient: round_quotient(&top, &bottom, rounding),
                scale: digits,
            }
            .normalized(),
        )
    }

    /// Rounded to at most `digits` fractional digits.
    pub fn round(&self, digits: u32, rounding: Rounding) -> Self {
        if self.scale <= digits {
            return self.clone();
        }
        Self {
            coefficient: round_quotient(&self.coefficient, &ten_pow(self.scale - digits), rounding),
            scale: digits,
        }
        .normalized()
    }

    /// `floor(self / other)` as a whole number, exactly; zero for a zero divisor.
    pub fn div_floor(&self, other: &Self) -> Self {
        if other.is_zero() {
            return Self::zero();
        }
        let scale = self.scale.max(other.scale);
        let (top, bottom) = (self.rescaled(scale), other.rescaled(scale));
        let mut quotient = &top / &bottom;
        if (&top % &bottom) != BigInt::ZERO && ((top < BigInt::ZERO) != (bottom < BigInt::ZERO)) {
            quotient -= 1;
        }
        Self {
            coefficient: quotient,
            scale: 0,
        }
    }

    /// The integer part, toward negative infinity.
    #[cfg(test)]
    pub fn floor(&self) -> Self {
        let divisor = ten_pow(self.scale);
        let mut quotient = &self.coefficient / &divisor;
        if self.is_negative() && (&self.coefficient % &divisor) != BigInt::ZERO {
            quotient -= 1;
        }
        Self {
            coefficient: quotient,
            scale: 0,
        }
    }

    /// Plain decimal text, no exponent: `-0.2`, `1`, `12.345`.
    pub fn text(&self) -> String {
        let negative = self.is_negative();
        let digits = self.coefficient.magnitude().to_string();
        if self.scale == 0 {
            return format!("{}{digits}", if negative { "-" } else { "" });
        }
        let scale = self.scale as usize;
        let padded = format!("{digits:0>width$}", width = scale + 1);
        let point = padded.len() - scale;
        format!(
            "{}{}.{}",
            if negative { "-" } else { "" },
            &padded[..point],
            &padded[point..]
        )
    }

    /// Text with exactly `digits` fractional digits (rounded half-even): `50.0`, `-12.3`.
    pub fn fixed_text(&self, digits: u32) -> String {
        let rounded = self.round(digits, Rounding::HalfEven);
        Self {
            coefficient: rounded.rescaled(digits),
            scale: digits,
        }
        .text()
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let scale = self.scale.max(other.scale);
        self.rescaled(scale).cmp(&other.rescaled(scale))
    }
}

/// `top / bottom` (bottom > 0) to an integer.
fn round_quotient(top: &BigInt, bottom: &BigInt, rounding: Rounding) -> BigInt {
    let negative = *top < BigInt::ZERO;
    let magnitude = if negative { -top } else { top.clone() };
    let mut quotient: BigInt = &magnitude / bottom;
    let twice: BigInt = (&magnitude % bottom) * 2;
    let up = match twice.cmp(bottom) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match rounding {
            Rounding::HalfExpand => true,
            Rounding::HalfEven => (&quotient % 2) == BigInt::from(1_u8),
        },
    };
    if up {
        quotient += 1;
    }
    if negative { -quotient } else { quotient }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap()
    }

    #[test]
    fn reads_and_writes_exactly() {
        assert_eq!(d("0.3").subtract(&d("0.1")).text(), "0.2");
        assert_eq!(d("1.2300").text(), "1.23");
        assert_eq!(d("-0.0").text(), "0");
        assert_eq!(d("1e3").text(), "1000");
        assert_eq!(d("1.5e-3").text(), "0.0015");
        assert_eq!(d(".5").text(), "0.5");
        assert_eq!(d("5.").text(), "5");
        assert_eq!(d("12345678901234567890.123").text(), "12345678901234567890.123");
        for bad in ["", ".", "abc", "1e", "1e9999", "--1", "1.2.3", " 1", "1_0"] {
            assert!(Decimal::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn rounds_both_ways() {
        assert_eq!(d("2.5").round(0, Rounding::HalfEven).text(), "2");
        assert_eq!(d("2.5").round(0, Rounding::HalfExpand).text(), "3");
        assert_eq!(d("-2.5").round(0, Rounding::HalfExpand).text(), "-3");
        assert_eq!(d("0.125").fixed_text(2), "0.12");
        assert_eq!(
            d("1").divide(&d("3"), 12, Rounding::HalfEven).unwrap().text(),
            "0.333333333333"
        );
        assert_eq!(d("-1.5").floor().text(), "-2");
        assert_eq!(d("1.5").floor().text(), "1");
    }
}
