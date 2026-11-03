//! Exact division with the language's half-away-from-zero rule.
use num_bigint::BigUint;
use rust_decimal::Decimal;

use crate::error::{ErrorKind, FormulaError, Result};

pub(crate) fn divide(a: Decimal, b: Decimal) -> Result<Decimal> {
    if b.is_zero() {
        return Err(FormulaError::new(ErrorKind::DivisionByZero, "Division by zero"));
    }
    let ten = BigUint::from(10_u8);
    let numerator = BigUint::from(a.mantissa().unsigned_abs()) * ten.pow(b.scale());
    let denominator = BigUint::from(b.mantissa().unsigned_abs()) * ten.pow(a.scale());
    let maximum = (BigUint::from(1_u8) << 96_usize) - BigUint::from(1_u8);
    for scale in (0..=28).rev() {
        let scaled = &numerator * ten.pow(scale);
        let mut quotient = &scaled / &denominator;
        let remainder = &scaled % &denominator;
        if remainder * BigUint::from(2_u8) >= denominator {
            quotient += BigUint::from(1_u8);
        }
        if quotient <= maximum {
            let digits = quotient.to_u32_digits();
            return Ok(Decimal::from_parts(
                digits.first().copied().unwrap_or(0),
                digits.get(1).copied().unwrap_or(0),
                digits.get(2).copied().unwrap_or(0),
                a.is_sign_negative() != b.is_sign_negative(),
                scale,
            )
            .normalize());
        }
    }
    Err(FormulaError::overflow())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn halfway_rounds_away_at_the_last_representable_digit() {
        for (left, expected) in [
            ("1", "0.0000000000000000000000000001"),
            ("-1", "-0.0000000000000000000000000001"),
        ] {
            let a = Decimal::from_str_exact(left).unwrap();
            let b = Decimal::from_str_exact("20000000000000000000000000000").unwrap();
            assert_eq!(divide(a, b).unwrap().to_string(), expected);
        }
    }

    #[test]
    fn division_reports_zero_and_overflow() {
        assert_eq!(
            divide(Decimal::ONE, Decimal::ZERO).unwrap_err().kind,
            ErrorKind::DivisionByZero
        );
        assert_eq!(
            divide(Decimal::MAX, Decimal::from_str_exact("0.1").unwrap())
                .unwrap_err()
                .kind,
            ErrorKind::Overflow
        );
        assert_eq!(
            divide(Decimal::ONE, Decimal::from(3)).unwrap().to_string(),
            "0.3333333333333333333333333333"
        );
    }
}
