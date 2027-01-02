//! `kn.stat`'s delta (kn-dev spec p2/43 R24, p2/46 R48), exact in decimal: `absolute = value −
//! compare`, `ratio = absolute / |compare|` (12 fractional digits, half-even), the percent with one
//! fractional digit rounded half-even once from the exact quotient. The port of `stat/delta.ts`,
//! on kn-protocol `ui/conformance/stat/delta.json`.

use serde_json::Value;

use crate::format::{Locale, MISSING, format_value};
use crate::json::object;
use kn_value_format::{Decimal, Rounding, is_decimal_text};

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

/// Where `kn.stat`'s comparison stands (R26): none written, a value, still reading, or failed.
pub(crate) enum Compare {
    None,
    Value(Value),
    Pending,
    Error,
}

/// `kn.stat`'s model (`render-models/kn.stat.v1`, R24, R25): the value with its text, the
/// comparison's status, and the delta with its formatted absolute. The words around them
/// (`blocks.stat.delta`, `blocks.stat.percent`) are the renderer's messages.
pub(crate) fn stat_model(
    props: &serde_json::Map<String, Value>,
    compare: Compare,
    time_zone: &str,
    locale: &dyn Locale,
) -> Value {
    let value = props.get("value").cloned().unwrap_or(Value::Null);
    let format = props.get("format");
    let readable = match &value {
        Value::Null | Value::Number(_) => true,
        Value::String(text) => is_decimal_text(text),
        _ => false,
    };
    let text = if readable {
        format_value(&value, format, time_zone, locale)
    } else {
        MISSING.to_owned()
    };
    let mode = props
        .get("delta")
        .and_then(Value::as_str)
        .unwrap_or("percent");
    let good = props
        .get("goodDirection")
        .and_then(Value::as_str)
        .unwrap_or("up");
    let (status, delta) = match compare {
        Compare::None => ("none", Value::Null),
        Compare::Pending => ("pending", Value::Null),
        Compare::Error => ("error", Value::Null),
        Compare::Value(against) => {
            let mut delta = if readable {
                stat_delta(&value, &against, mode, good)
            } else {
                Value::Null
            };
            if let Some(map) = delta.as_object_mut() {
                let sign = if map.get("trend").and_then(Value::as_str) == Some("up") {
                    "+"
                } else {
                    ""
                };
                let absolute = map.get("absolute").cloned().unwrap_or(Value::Null);
                let shown = format_value(&absolute, format, time_zone, locale);
                map.insert("absoluteText".into(), Value::from(format!("{sign}{shown}")));
            }
            ("value", delta)
        }
    };
    object([
        (
            "value",
            object([
                ("raw", value),
                ("text", Value::from(text)),
                ("readable", Value::Bool(readable)),
            ]),
        ),
        ("compare", Value::from(status)),
        ("delta", delta),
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
