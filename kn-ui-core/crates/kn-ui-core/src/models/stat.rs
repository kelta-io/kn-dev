//! `kn.stat`'s delta (kn-dev spec p2/43 R24, p2/46 R48), exact in decimal: `absolute = value −
//! compare`, `ratio = absolute / |compare|` (12 fractional digits, half-even), the percent with one
//! fractional digit rounded half-even once from the exact quotient. The port of `stat/delta.ts`,
//! on kn-protocol `ui/conformance/stat/delta.json`.

use serde_json::Value;

use crate::exact::{Decimal, Rounding};
use crate::json::object;

/// Fractional digits kept in `ratio` (a quotient like 1/3 does not terminate).
pub(crate) const RATIO_DIGITS: u32 = 12;

/// The delta of `value` against `compare` as the model's `delta` member; `Null` when either side
/// is null, missing or not a number or decimal string. `mode` is `percent` or `absolute`,
/// `good` is `up`, `down` or `none`.
pub(crate) fn stat_delta(value: &Value, compare: &Value, mode: &str, good: &str) -> Value {
    let (Some(current), Some(previous)) = (Decimal::from_json(value), Decimal::from_json(compare))
    else {
        return Value::Null;
    };
    let difference = current.subtract(&previous);
    let trend = if difference.is_zero() {
        "flat"
    } else if difference.is_negative() {
        "down"
    } else {
        "up"
    };
    let tone = if trend == "flat" || good == "none" {
        "neutral"
    } else if trend == good {
        "positive"
    } else {
        "negative"
    };
    let absolute = Value::from(difference.text());
    if previous.is_zero() {
        return object([
            ("absolute", absolute),
            ("ratio", Value::Null),
            ("shown", Value::from("absolute")),
            ("percentText", Value::Null),
            ("trend", Value::from(trend)),
            ("tone", Value::from(tone)),
        ]);
    }
    let magnitude = previous.abs();
    let ratio = difference.divide(&magnitude, RATIO_DIGITS, Rounding::HalfEven);
    // The percent from the exact numerator (×100), so it is rounded once, not after the ratio's.
    let percent =
        difference
            .multiply(&Decimal::from_int(100))
            .divide(&magnitude, 1, Rounding::HalfEven);
    let shown = if mode == "absolute" {
        "absolute"
    } else {
        "percent"
    };
    object([
        ("absolute", absolute),
        (
            "ratio",
            ratio.map_or(Value::Null, |ratio| Value::from(ratio.text())),
        ),
        ("shown", Value::from(shown)),
        (
            "percentText",
            percent.map_or(Value::Null, |percent| Value::from(percent.fixed_text(1))),
        ),
        ("trend", Value::from(trend)),
        ("tone", Value::from(tone)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::tests::vectors;

    #[test]
    fn delta_vectors() {
        for case in vectors("stat/delta.json") {
            let mode = case["mode"].as_str().unwrap_or("percent");
            let good = case["goodDirection"].as_str().unwrap_or("up");
            let value = case.get("value").cloned().unwrap_or(Value::Null);
            let compare = case.get("compare").cloned().unwrap_or(Value::Null);
            assert_eq!(
                stat_delta(&value, &compare, mode, good),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }
}
