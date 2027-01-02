//! `kn.slider-input`'s value model (kn-dev spec p2/45 R7, R8): `sliderValue(raw, min, max, step)`
//! exact in decimal, and the keyboard's moves. The spec named a TS model
//! (`@kn/blocks/src/slider/model.ts`); since p2/46 R48 it lives in the core, with its vectors in
//! kn-protocol `ui/conformance/slider/value.json`.

use serde_json::Value;

use kn_value_format::{Decimal, Rounding};

/// `a + b`, exactly.
fn add(a: &Decimal, b: &Decimal) -> Decimal {
    a.subtract(&Decimal::zero().subtract(b))
}

/// The slider's range: `min`, `max` and `step` read exactly. `None` when one is not a number, the
/// step is not positive, or `max < min`.
#[derive(Debug, Clone)]
pub(crate) struct Range {
    pub(crate) min: Decimal,
    pub(crate) max: Decimal,
    pub(crate) step: Decimal,
}

impl Range {
    pub(crate) fn of(min: &Value, max: &Value, step: Option<&Value>) -> Option<Self> {
        let min = Decimal::from_json(min)?;
        let max = Decimal::from_json(max)?;
        let step = match step {
            None | Some(Value::Null) => Decimal::from_int(1),
            Some(step) => Decimal::from_json(step)?,
        };
        (!step.is_negative() && !step.is_zero() && max >= min).then_some(Self { min, max, step })
    }

    /// `sliderValue`: `raw` clamped to the range and snapped to the nearest step from `min`, ties
    /// up; a snap past `max` (a range that is not a whole number of steps) falls one step back.
    pub(crate) fn value(&self, raw: &Decimal) -> Decimal {
        let clamped = if raw < &self.min {
            self.min.clone()
        } else if raw > &self.max {
            self.max.clone()
        } else {
            raw.clone()
        };
        let steps = clamped
            .subtract(&self.min)
            .divide(&self.step, 0, Rounding::HalfExpand)
            .unwrap_or_else(Decimal::zero);
        let snapped = add(&self.min, &steps.multiply(&self.step));
        if snapped > self.max {
            snapped.subtract(&self.step)
        } else {
            snapped
        }
    }

    /// A tenth of the range, at least one step (Page Up and Page Down, R8).
    fn page(&self) -> Decimal {
        let tenth = self
            .max
            .subtract(&self.min)
            .divide(&Decimal::from_int(10), 12, Rounding::HalfExpand)
            .unwrap_or_else(Decimal::zero);
        if tenth < self.step {
            self.step.clone()
        } else {
            tenth
        }
    }

    /// The value a key moves `current` to; `None` for a key the slider does not take. In a
    /// right-to-left layout Left and Right swap (R8).
    pub(crate) fn key(&self, current: &Decimal, key: &str, rtl: bool) -> Option<Decimal> {
        let key = match (key, rtl) {
            ("ArrowLeft", true) => "ArrowRight",
            ("ArrowRight", true) => "ArrowLeft",
            (key, _) => key,
        };
        let moved = match key {
            "ArrowRight" | "ArrowUp" => add(current, &self.step),
            "ArrowLeft" | "ArrowDown" => current.subtract(&self.step),
            "PageUp" => add(current, &self.page()),
            "PageDown" => current.subtract(&self.page()),
            "Home" => self.min.clone(),
            "End" => self.max.clone(),
            _ => return None,
        };
        Some(self.value(&moved))
    }
}

/// A decimal as a JSON number: an integer when it is whole.
pub(crate) fn number(value: &Decimal) -> Value {
    serde_json::from_str(&value.text()).unwrap_or(Value::Null)
}

#[cfg(test)]
/// `sliderValue(raw, min, max, step)` over JSON values; `None` when the range or `raw` is not
/// numeric.
pub(crate) fn slider_value(
    raw: &Value,
    min: &Value,
    max: &Value,
    step: Option<&Value>,
) -> Option<Value> {
    let range = Range::of(min, max, step)?;
    Some(number(&range.value(&Decimal::from_json(raw)?)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::models::tests::vectors;

    /// Spec p2/45 §6 R7: `conformance/slider/value.json` (clamp, snap, decimals), the core's.
    #[test]
    fn slider_value_vectors() {
        for case in vectors("slider/value.json") {
            let got = slider_value(&case["raw"], &case["min"], &case["max"], case.get("step"));
            assert_eq!(
                got.unwrap_or(Value::Null),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }

    /// R8: arrows move a step, Page a tenth of the range, Home and End the ends; RTL mirrors.
    #[test]
    fn keys_move_by_step_page_and_ends() {
        let range = Range::of(&json!(0), &json!(10), None).unwrap();
        let at = |value: i64, key: &str, rtl: bool| {
            number(&range.key(&Decimal::from_int(value), key, rtl).unwrap())
        };
        assert_eq!(at(0, "ArrowRight", false), json!(1));
        assert_eq!(at(1, "PageUp", false), json!(2));
        assert_eq!(at(2, "End", false), json!(10));
        assert_eq!(at(10, "ArrowUp", false), json!(10));
        assert_eq!(at(5, "Home", false), json!(0));
        assert_eq!(at(5, "ArrowRight", true), json!(4));
        assert_eq!(at(5, "PageDown", false), json!(4));
        assert!(range.key(&Decimal::zero(), "Tab", false).is_none());
        let fine = Range::of(&json!(0), &json!(1), Some(&json!(0.25))).unwrap();
        // A tenth (0.1) is less than a step: Page moves one step.
        assert_eq!(
            number(&fine.key(&Decimal::zero(), "PageUp", false).unwrap()),
            json!(0.25)
        );
    }
}
