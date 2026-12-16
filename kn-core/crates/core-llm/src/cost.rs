//! The cost of a call (R18): computed from the provider's token counts and the model's price at
//! call time, in `rust_decimal`, rounded half-even to six places.

use rust_decimal::{Decimal, RoundingStrategy};

/// A price: per million tokens, as decimal strings in the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Price {
    /// Per million input tokens.
    pub input_per_million: Decimal,
    /// Per million output tokens.
    pub output_per_million: Decimal,
}

impl Price {
    /// Parse the two decimal strings of a model's `pricing`. `None` when either is not a
    /// non-negative decimal.
    #[must_use]
    pub fn parse(input: &str, output: &str) -> Option<Self> {
        let a: Decimal = input.parse().ok()?;
        let b: Decimal = output.parse().ok()?;
        (a >= Decimal::ZERO && b >= Decimal::ZERO).then_some(Self {
            input_per_million: a,
            output_per_million: b,
        })
    }
}

/// `inputTokens × input ÷ 10⁶ + outputTokens × output ÷ 10⁶`, half-even at six places.
#[must_use]
pub fn cost(price: &Price, input_tokens: u64, output_tokens: u64) -> Decimal {
    let million = Decimal::from(1_000_000_u32);
    let total = Decimal::from(input_tokens) * price.input_per_million / million
        + Decimal::from(output_tokens) * price.output_per_million / million;
    let mut rounded = total.round_dp_with_strategy(6, RoundingStrategy::MidpointNearestEven);
    rounded.rescale(6);
    rounded
}

/// The tokens of `bytes` when the provider reports none: `ceil(bytes ÷ 4)` (R18).
#[must_use]
pub fn estimate_tokens(bytes: usize) -> u64 {
    u64::try_from(bytes.div_ceil(4)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_even_and_estimated_tokens() {
        let p = Price::parse("3", "15").unwrap();
        assert_eq!(cost(&p, 1_000, 500).to_string(), "0.010500");
        // 1 token at 0.5 per million = 0.0000005: a tie, half-even rounds to 0.000000.
        let tie = Price::parse("0.5", "0").unwrap();
        assert_eq!(cost(&tie, 1, 0).to_string(), "0.000000");
        // 3 tokens: 0.0000015 ties to the even 0.000002.
        assert_eq!(cost(&tie, 3, 0).to_string(), "0.000002");
        assert_eq!(estimate_tokens(0), 0);
        assert_eq!(estimate_tokens(1), 1);
        assert_eq!(estimate_tokens(9), 3);
        assert!(Price::parse("-1", "0").is_none());
        assert!(Price::parse("x", "0").is_none());
    }
}
