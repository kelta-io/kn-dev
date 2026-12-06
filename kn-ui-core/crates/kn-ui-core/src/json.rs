//! Plain-value helpers: JSON read the way the web runtime reads it (own members only, JavaScript's
//! `String()` of a scalar, numbers compared by value).

use serde_json::{Map, Value};

/// Names a binding, a path or a named map may never use.
pub(crate) const FORBIDDEN_NAMES: [&str; 3] = ["__proto__", "prototype", "constructor"];

pub(crate) fn is_forbidden(name: &str) -> bool {
    FORBIDDEN_NAMES.contains(&name)
}

/// An object with a `$` member is always read as a binding, valid or not.
pub(crate) fn is_binding(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().any(|name| name.starts_with('$')))
}

/// A relative value (`{"$user": "id"}`, `{"$today": "…"}`, `{"$now": "…"}`; kn-dev spec p3/12
/// D4, p8/18 R14): a literal the prop schema judges, never a binding. core-views' rule.
pub(crate) fn is_token(value: &Value) -> bool {
    core_views::relative::is_token(value)
}

/// A path segment, as the runtime reads one: a member name or an array index.
pub(crate) fn own_value<'a>(value: &'a Value, segment: &Value) -> Option<&'a Value> {
    let name = match segment {
        Value::String(text) => text.clone(),
        Value::Number(number) => js_number(number),
        _ => return None,
    };
    if is_forbidden(&name) {
        return None;
    }
    match value {
        Value::Object(map) => map.get(&name),
        Value::Array(items) => canonical_index(&name).and_then(|index| items.get(index)),
        _ => None,
    }
}

/// `"0"`, `"12"`: an array index as a property name (no sign, no leading zero).
fn canonical_index(name: &str) -> Option<usize> {
    if name == "0" {
        return Some(0);
    }
    if name.starts_with('0') || name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

/// A number as JavaScript's `String()` prints it.
pub(crate) fn js_number(number: &serde_json::Number) -> String {
    let text = number.to_string();
    if is_plain_integer(&text) {
        return text;
    }
    match text.parse::<f64>() {
        Ok(float) => js_float(float),
        Err(_) => text,
    }
}

fn is_plain_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
        && digits.len() <= 15
}

/// An `f64` as JavaScript prints it, for the values a view holds.
pub(crate) fn js_float(float: f64) -> String {
    if float.is_nan() {
        return "NaN".to_owned();
    }
    if float.is_infinite() {
        return if float > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if float == 0.0 {
        return "0".to_owned();
    }
    let text = format!("{float}");
    if float.abs() >= 1e21 || (float.abs() < 1e-6) {
        let exp = format!("{float:e}");
        // JavaScript writes `1e+21` and `1e-7`.
        return match exp.split_once('e') {
            Some((mantissa, power)) if !power.starts_with('-') => format!("{mantissa}e+{power}"),
            _ => exp,
        };
    }
    text
}

/// An `f64` as the JSON number JavaScript would write (`3`, not `3.0`); `null` when not finite.
pub(crate) fn js_value(float: f64) -> Value {
    if !float.is_finite() {
        return Value::Null;
    }
    serde_json::from_str(&js_float(float)).unwrap_or(Value::Null)
}

/// A row path as `@kn/blocks`' `valueAt` walks it: an index (a number) into an array, an own
/// member (a string) of an object; anything else, or a missing step, is `None`.
pub(crate) fn path_value<'a>(value: &'a Value, path: &[Value]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        current = match (current, segment) {
            (Value::Array(items), Value::Number(index)) => {
                let index = index
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())?;
                items.get(index)?
            }
            (Value::Object(map), Value::String(name)) if !is_forbidden(name) => map.get(name)?,
            _ => return None,
        };
    }
    Some(current)
}

/// A number as `f64`, when it has one.
pub(crate) fn as_f64(value: &Value) -> Option<f64> {
    value
        .as_number()
        .and_then(|number| number.to_string().parse::<f64>().ok())
}

/// JavaScript's `Number.isSafeInteger`.
pub(crate) fn is_safe_integer(value: &Value) -> bool {
    as_f64(value)
        .is_some_and(|float| float.fract() == 0.0 && float.abs() <= 9_007_199_254_740_991.0)
}

/// `String(value)` of a scalar: the text a node shows. Anything else is `''`.
pub(crate) fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => js_number(number),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

/// Two values as the same JSON (numbers by value, members in any order).
pub(crate) fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => as_f64(a) == as_f64(b),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_json(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(name, member)| y.get(name).is_some_and(|other| same_json(member, other)))
        }
        _ => a == b,
    }
}

/// JSON with sorted members at every level: the dedupe key of a read, and any document the core
/// hands out as text. Written by hand, not by `Value::to_string`: serde_json's map keeps insertion
/// order when another crate in the build turns on `preserve_order` (cedar-policy-core does, in the
/// workspace), so its text is not canonical in every build.
pub(crate) fn canonical(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut members: Vec<(&String, &Value)> = map.iter().collect();
            members.sort_by(|a, b| a.0.cmp(b.0));
            out.push('{');
            for (index, (name, member)) in members.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::from(name.as_str()).to_string());
                out.push(':');
                write_canonical(member, out);
            }
            out.push('}');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

pub(crate) fn object(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect::<Map<_, _>>(),
    )
}

pub(crate) fn str_of<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name).and_then(Value::as_str)
}

pub(crate) fn empty_object() -> Value {
    Value::Object(Map::new())
}

pub(crate) fn members(value: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    value
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|map| map.iter())
}

#[cfg(test)]
mod tests {
    #[test]
    fn canonical_text_sorts_members_whatever_the_map_order() {
        let mut map = serde_json::Map::new();
        map.insert("b".into(), serde_json::json!([{"z": 1, "a": "\"q\""}]));
        map.insert("a".into(), serde_json::json!(null));
        assert_eq!(
            super::canonical(&serde_json::Value::Object(map)),
            r#"{"a":null,"b":[{"a":"\"q\"","z":1}]}"#
        );
    }

    use super::*;

    #[test]
    fn numbers_print_as_javascript_does() {
        let n = |text: &str| {
            js_number(
                &serde_json::from_str::<serde_json::Number>(text).unwrap_or_else(|_| 0.into()),
            )
        };
        assert_eq!(n("20"), "20");
        assert_eq!(n("1.5"), "1.5");
        assert_eq!(n("1.0"), "1");
        assert_eq!(n("-3"), "-3");
        assert_eq!(n("1e21"), "1e+21");
    }
}
