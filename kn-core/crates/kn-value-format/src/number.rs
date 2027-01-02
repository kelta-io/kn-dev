//! A number as JavaScript prints it: a value reads the same on the web, on Apple and on paper.

/// A number as JavaScript's `String()` prints it.
pub fn js_number(number: &serde_json::Number) -> String {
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
pub fn js_float(float: f64) -> String {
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
