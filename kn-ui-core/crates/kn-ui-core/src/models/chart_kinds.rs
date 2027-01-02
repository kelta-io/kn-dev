//! What `kn.chart` 1.4.0 adds to the series (kn-dev spec p11/04 R26, R27, R29): the parts of a
//! share, each part of a percent stack, and the reference line.

use serde_json::{Map, Value};

use crate::format::{Locale, format_value};
use crate::json::{js_value, object};
use kn_value_format::Decimal;

/// A ring has at most six parts: five and "Other" when there are more.
const PARTS: usize = 6;
/// The key of a report's own group for the rest.
const OTHER: &str = "$other";

pub(crate) fn percent_format(digits: u8) -> Value {
    serde_json::json!({"kind": "percent", "digits": digits})
}

fn list<'v>(value: &'v Value, name: &str) -> &'v [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

/// Why `model` cannot be a ring; `None` when it can.
pub(crate) fn no_share(model: &Value, additive: Option<bool>) -> Option<&'static str> {
    let [one] = list(model, "series") else {
        return Some("series");
    };
    let values = || list(one, "values").iter().filter_map(Value::as_f64);
    if additive == Some(false) {
        Some("additive")
    } else if values().any(|value| value < 0.0) {
        Some("negative")
    } else if !model["truncated"].is_null() {
        // The rest is not here, so the parts would be of a wrong whole.
        Some("many")
    } else if values().sum::<f64>() <= 0.0 {
        Some("zero")
    } else {
        None
    }
}

/// The exact sum of some of a series' values; its floating one where a value is no decimal.
fn sum(raw: &[&Value], values: &[f64]) -> Value {
    let exact = raw.iter().try_fold(Decimal::zero(), |sum, value| {
        Some(sum.add(&Decimal::from_json(value)?))
    });
    exact.map_or_else(
        || js_value(values.iter().sum()),
        |sum| Value::from(sum.text()),
    )
}

/// `{parts, total}` of a ring: in the order of the data, or the five largest and the rest.
pub(crate) fn share(model: &Value, zone: &str, locale: &dyn Locale) -> Value {
    let one = &model["series"][0];
    let xs = list(model, "xValues");
    let (raw, values) = (list(one, "raw"), list(one, "values"));
    let text = |value: &Value| Value::from(format_value(value, one.get("format"), zone, locale));
    let mut own: Vec<(usize, f64)> = Vec::new();
    let mut rest: Vec<(usize, f64)> = Vec::new();
    for (at, value) in values.iter().enumerate() {
        let Some(value) = value.as_f64().filter(|value| *value > 0.0) else {
            continue;
        };
        if xs[at]["key"] == OTHER {
            rest.push((at, value));
        } else {
            own.push((at, value));
        }
    }
    let room = PARTS - usize::from(!rest.is_empty());
    if own.len() > room {
        own.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        rest.extend(own.split_off(PARTS - 1));
    }
    let whole: f64 = own.iter().chain(&rest).map(|(_, value)| value).sum();
    let sum_of = |parts: &[(usize, f64)]| {
        let (at, values): (Vec<&Value>, Vec<f64>) =
            parts.iter().map(|(at, value)| (&raw[*at], *value)).unzip();
        sum(&at, &values)
    };
    let part = |x_index: Value, label: Value, value: &Value, share: f64, other: bool| {
        object([
            ("xIndex", x_index),
            ("label", label),
            ("text", text(value)),
            (
                "percent",
                Value::from(format_value(
                    &js_value(share),
                    Some(&percent_format(1)),
                    zone,
                    locale,
                )),
            ),
            ("share", js_value(share)),
            ("other", Value::Bool(other)),
        ])
    };
    let mut parts: Vec<Value> = own
        .iter()
        .map(|(at, value)| {
            let label = xs[*at]["text"].clone();
            part(Value::from(*at), label, &raw[*at], value / whole, false)
        })
        .collect();
    if !rest.is_empty() {
        let share = rest.iter().map(|(_, value)| value).sum::<f64>() / whole;
        // One group for the rest is a group of the data; several are only the ring's.
        let x_index = match rest[..] {
            [(at, _)] => Value::from(at),
            _ => Value::Null,
        };
        parts.push(part(x_index, Value::Null, &sum_of(&rest), share, true));
    }
    own.extend(rest);
    object([
        ("parts", Value::Array(parts)),
        ("total", text(&sum_of(&own))),
    ])
}

/// Each series' part of its column, as words; none for a hidden series or a missing value.
pub(crate) fn shares(
    series: &[Value],
    hidden: &[String],
    count: usize,
    zone: &str,
    locale: &dyn Locale,
) -> Vec<Value> {
    let is_hidden = |one: &Value| hidden.iter().any(|id| one["id"] == id.as_str());
    let mut whole = vec![0.0_f64; count];
    for one in series.iter().filter(|one| !is_hidden(one)) {
        for (whole, value) in whole.iter_mut().zip(list(one, "values")) {
            *whole += value.as_f64().unwrap_or(0.0).abs();
        }
    }
    let format = percent_format(1);
    let of = |one: &Value| {
        let words = list(one, "values")
            .iter()
            .zip(&whole)
            .map(|(value, whole)| {
                match value.as_f64().filter(|_| *whole > 0.0 && !is_hidden(one)) {
                    Some(value) => {
                        let share = js_value(value / whole);
                        Value::from(format_value(&share, Some(&format), zone, locale))
                    }
                    None => Value::Null,
                }
            });
        Value::Array(words.collect())
    };
    series.iter().map(of).collect()
}

/// The reference line: the number asked for, or the average of what is drawn (of the columns, when
/// they are stacked). Nothing drawn has no average.
pub(crate) fn reference(
    asked: &Value,
    props: &Map<String, Value>,
    shown: &[&Value],
    stacked: bool,
    count: usize,
) -> Option<Value> {
    let (kind, value) = if asked == "average" {
        let mut columns: Vec<Option<f64>> = vec![None; count];
        let mut all = Vec::new();
        for one in shown {
            for (at, value) in list(one, "values").iter().enumerate() {
                if let Some(value) = value.as_f64() {
                    all.push(value);
                    if let Some(column) = columns.get_mut(at) {
                        *column = Some(column.unwrap_or(0.0) + value);
                    }
                }
            }
        }
        if stacked {
            all = columns.into_iter().flatten().collect();
        }
        if all.is_empty() {
            return None;
        }
        let average = all.iter().sum::<f64>() / all.len() as f64;
        ("average", crate::models::chart_axes::clean(average))
    } else {
        ("value", crate::json::as_f64(asked)?)
    };
    Some(object([
        ("kind", Value::from(kind)),
        ("value", js_value(value)),
        ("text", Value::Null),
        (
            "label",
            props.get("referenceLabel").cloned().unwrap_or(Value::Null),
        ),
    ]))
}

#[cfg(test)]
mod tests;
