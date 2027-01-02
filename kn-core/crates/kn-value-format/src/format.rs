//! Formatting (kn-dev spec p2/46 R11, R33, C5; spec p8/45 R19): this crate decides what a value shows and how it is
//! rounded; the host's ICU draws the glyphs through `Locale::format(spec)`. The port of
//! `@kn/blocks`' `format/value.ts`: its semantic rules (null and unreadable values, exact
//! rounding, durations, byte scaling, zones) live here, and `format/value.json`'s texts are each
//! host's own test.
//!
//! A `spec` is `{kind, value, …}`:
//! - `number {value, digits}`: `value` already rounded half away from zero to `digits` (`Intl`'s
//!   default maximum of 3 when the format names none); draw it with at most `digits` fractional
//!   digits. `style: "fixed"` draws exactly `digits`.
//! - `integer {value}`: rounded to a whole number.
//! - `percent {value, digits}`: `value` is the fraction, rounded so `value × 100` has `digits`.
//! - `currency {value, currency, digits?}`: an ISO 4217 code; with `digits`, `value` is rounded and
//!   drawn with exactly that many, else the currency's own digits (the host's CLDR).
//! - `datetime {value, timeZone, style?}`: a UTC instant, drawn as a medium date and short time in
//!   the zone.
//! - `date {value, style?}`: a calendar date (`YYYY-MM-DD`), drawn as a medium date with no zone.
//!
//! - `unit {value, unit, digits, unitDisplay?}`: an ECMA-402 simple unit (kn-protocol
//!   `ui/units.json`), drawn `short` unless `unitDisplay` says `narrow` or `long`.
//!
//! A date's or a datetime's `style` asks for another form: `time` (hour and minute), `monthDay`,
//! `monthYear`, `year`, `weekday` (short), or the date `short`, `long` or `full`. The format's
//! `dateForm` (kn-dev spec p8/14 R14) is sent as this `style`; `medium` sends none. A datetime's
//! `style` is its date alone, and with `time: true` (kn-dev spec p8/45 R17) that date with hours
//! and minutes: sent with `short`, `long`, `full` and `monthDay`, since a medium one has them.
//! A `datetime` with no `timeZone` is drawn on the clock it is written in (`Zone::Local`).
//!
//! Kn-dev spec p8/14 R15 adds optional members, sent only when the format names them:
//! `minDigits` (number, integer, percent, currency, unit: at least that many fractional digits),
//! `grouping: false`, `signDisplay` (`always`, `exceptZero`, `negative`; `auto` is the default and
//! is not sent), `notation: "compact"` (number, integer, currency: with no `digits` the core
//! sends none and the host rounds as its locale's compact form does), and for currency
//! `currencyDisplay` (`narrowSymbol`, `code`, `name`) and `accounting: true`. A percent's
//! `scale: points` is the core's: it divides by 100 before sending. kn-protocol
//! `ui/conformance/format/specs.json` fixes what each host draws for each spec.

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::exact::{Decimal, Rounding};
use crate::number::js_number;
use crate::zone::{Zone, local, time_zone};

/// What a missing or unreadable value shows.
pub const MISSING: &str = "—";

/// The fixture locale's name (R52).
pub const FIXTURE_LOCALE: &str = "x-fixture";

/// The two synchronous host functions (R11): pure lookups with no I/O, needed mid-render.
pub trait Locale {
    /// The display text of a format spec.
    fn format(&self, spec: &Value) -> String;
    /// The CLDR plural category of `n` (decimal text): `zero`, `one`, `two`, `few`, `many`, `other`.
    fn plural(&self, n: &str) -> String;
}

/// The fixture locale `x-fixture` (R52): `⟦<kind>:<value>[|key=value…]⟧`, the other members in key
/// order, and `one` only for 1, so a fixture is the same on every platform.
#[derive(Debug, Default, Clone, Copy)]
pub struct FixtureLocale;

impl Locale for FixtureLocale {
    fn format(&self, spec: &Value) -> String {
        let text = |value: &Value| match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => js_number(number),
            other => other.to_string(),
        };
        let mut out = format!(
            "⟦{}:{}",
            text(&spec["kind"]),
            spec.get("value").map(text).unwrap_or_default()
        );
        let mut rest: Vec<(&String, &Value)> = spec
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, _)| *name != "kind" && *name != "value")
            .collect();
        rest.sort_by(|a, b| a.0.cmp(b.0));
        for (name, value) in rest {
            out.push('|');
            out.push_str(name);
            out.push('=');
            out.push_str(&text(value));
        }
        out.push('⟧');
        out
    }

    fn plural(&self, n: &str) -> String {
        if Decimal::parse(n) == Some(Decimal::from_int(1)) {
            "one".to_owned()
        } else {
            "other".to_owned()
        }
    }
}

fn spec(kind: &str, value: String, extra: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut map = Map::new();
    map.insert("kind".to_owned(), Value::from(kind));
    map.insert("value".to_owned(), Value::from(value));
    for (name, value) in extra {
        map.insert(name.to_owned(), value);
    }
    Value::Object(map)
}

/// The most `digits` and `minDigits` (`value-format.v1`).
const MAX_DIGITS: u32 = 10;

/// A format's `digits`: 0–10, truncated; `None` when absent or not a number.
fn digits_of(format: Option<&Value>) -> Option<u32> {
    let digits = format?.get("digits")?.as_f64()?;
    if !digits.is_finite() {
        return None;
    }
    // Truncated toward zero, then clamped: a whole number in 0..=10, so the cast is exact.
    Some(digits.trunc().clamp(0.0, f64::from(MAX_DIGITS)) as u32)
}

/// The optional number members of `format` (R15) a spec of `kind` carries, in the host's terms.
fn number_members(format: Option<&Value>, kind: &str) -> Vec<(&'static str, Value)> {
    let Some(format) = format else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let numbers = ["number", "integer", "percent", "currency", "unit"];
    if numbers.contains(&kind) {
        if kind != "integer"
            && let Some(least) = format.get("minDigits").and_then(Value::as_u64)
        {
            out.push(("minDigits", Value::from(least.min(u64::from(MAX_DIGITS)))));
        }
        if format.get("grouping") == Some(&Value::Bool(false)) {
            out.push(("grouping", Value::Bool(false)));
        }
        if let Some(sign) = format
            .get("signDisplay")
            .and_then(Value::as_str)
            .filter(|sign| ["always", "exceptZero", "negative"].contains(sign))
        {
            out.push(("signDisplay", Value::from(sign)));
        }
    }
    if ["number", "integer", "currency"].contains(&kind) && compact(Some(format)) {
        out.push(("notation", Value::from("compact")));
    }
    if kind == "currency" {
        if let Some(display) = format
            .get("currencyDisplay")
            .and_then(Value::as_str)
            .filter(|display| ["narrowSymbol", "code", "name"].contains(display))
        {
            out.push(("currencyDisplay", Value::from(display)));
        }
        if format.get("accounting") == Some(&Value::Bool(true)) {
            out.push(("accounting", Value::Bool(true)));
        }
    }
    out
}

/// Whether `format` asks for the compact notation.
fn compact(format: Option<&Value>) -> bool {
    format.and_then(|f| f.get("notation")).and_then(Value::as_str) == Some("compact")
}

/// A date format's `dateForm` as the spec's `style` (R14): none for `medium`.
fn date_style(format: Option<&Value>) -> Option<(&'static str, Value)> {
    format
        .and_then(|f| f.get("dateForm"))
        .and_then(Value::as_str)
        .filter(|form| {
            [
                "short",
                "long",
                "full",
                "time",
                "monthDay",
                "monthYear",
                "year",
                "weekday",
            ]
            .contains(form)
        })
        .map(|form| ("style", Value::from(form)))
}

/// Whether `format` asks for hours and minutes beside a date form that has none (kn-dev spec p8/45
/// R17).
fn with_time(format: Option<&Value>) -> bool {
    let member = |name: &str| format.and_then(|f| f.get(name));
    member("time") == Some(&Value::Bool(true))
        && member("dateForm")
            .and_then(Value::as_str)
            .is_some_and(|form| ["short", "long", "full", "monthDay"].contains(&form))
}

/// `value` as JavaScript's `String()` would show it, for `text`.
fn plain_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => js_number(number),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

fn is_date_only(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// An RFC 3339 instant with a `Z` or an offset (as `format/value.ts`'s `INSTANT`), or epoch
/// milliseconds; `None` otherwise.
pub fn instant_of(value: &Value) -> Option<Timestamp> {
    match value {
        Value::Number(number) => {
            let ms = number.as_f64()?;
            if !ms.is_finite() || ms.fract() != 0.0 {
                return None;
            }
            // A whole number of milliseconds inside jiff's range, so the cast is exact.
            Timestamp::from_millisecond(ms as i64).ok()
        }
        Value::String(text) => {
            let bytes = text.as_bytes();
            let shape = bytes.len() >= 17
                && bytes.get(10).is_some_and(|byte| byte.eq_ignore_ascii_case(&b't'))
                && is_date_only(&text[..10])
                && (text.ends_with(['Z', 'z'])
                    || text
                        .get(text.len().saturating_sub(6)..)
                        .is_some_and(|tail| tail.starts_with(['+', '-']) && tail.as_bytes()[3] == b':'));
            if !shape {
                return None;
            }
            text.parse().ok()
        }
        _ => None,
    }
}

/// Milliseconds as `850 ms`, `1.25 s`, `3 min 5 s`, `2 h 4 min` (`format/value.ts`'s
/// `formatDuration`): the numbers below a minute go through the host; the whole minutes, seconds
/// and hours are written as digits, as today.
fn duration(ms: &Decimal, locale: &dyn Locale) -> String {
    let sign = if ms.is_negative() { "-" } else { "" };
    let abs = ms.abs();
    let thousand = Decimal::from_int(1000);
    let minute = Decimal::from_int(60_000);
    let hour = Decimal::from_int(3_600_000);
    let number = |value: &Decimal, digits: u32| {
        locale.format(&spec(
            "number",
            value.round(digits, Rounding::HalfExpand).text(),
            [("digits", Value::from(digits))],
        ))
    };
    if abs < thousand {
        let digits = if abs < Decimal::from_int(10) { 2 } else { 0 };
        return format!("{sign}{} ms", number(&abs, digits));
    }
    if abs < minute {
        return format!("{sign}{} s", number(&abs.shifted_down(3), 2));
    }
    let (big, small, big_unit, small_unit) = if abs < hour {
        (&minute, &thousand, "min", "s")
    } else {
        (&hour, &minute, "h", "min")
    };
    // floor(abs / big) and Math.round(remainder / small), exactly.
    let whole = abs.div_floor(big);
    let remainder = abs.subtract(&whole.multiply(big));
    let part = remainder
        .divide(small, 0, Rounding::HalfExpand)
        .unwrap_or_else(Decimal::zero)
        .text();
    if part == "0" {
        format!("{sign}{} {big_unit}", whole.text())
    } else {
        format!("{sign}{} {big_unit} {part} {small_unit}", whole.text())
    }
}

const BYTE_UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];

/// Bytes in decimal (1000-based) units: `512 B`, `1.5 KB`, `2.25 GB`.
fn bytes(value: &Decimal, digits: Option<u32>, locale: &dyn Locale) -> String {
    let mut scaled = value.abs();
    let mut unit = 0;
    let thousand = Decimal::from_int(1000);
    while scaled >= thousand && unit < BYTE_UNITS.len() - 1 {
        scaled = scaled.shifted_down(3);
        unit += 1;
    }
    let digits = if unit == 0 { 0 } else { digits.unwrap_or(2) };
    let shown = locale.format(&spec(
        "number",
        scaled.round(digits, Rounding::HalfExpand).text(),
        [("digits", Value::from(digits))],
    ));
    format!(
        "{}{shown} {}",
        if value.is_negative() { "-" } else { "" },
        BYTE_UNITS[unit]
    )
}

/// `value` as display text (`format/value.ts`'s `formatValue`). `null` is `—`; so is a value a
/// numeric kind cannot read. With no format, a JSON number or a decimal string is a `number` and
/// anything else is `text`.
pub fn format_value(value: &Value, format: Option<&Value>, zone: Zone<'_>, locale: &dyn Locale) -> String {
    if value.is_null() {
        return MISSING.to_owned();
    }
    let format = format.filter(|format| format.is_object());
    let number = Decimal::from_json(value);
    let kind = format
        .and_then(|format| format.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or(if number.is_some() { "number" } else { "text" });
    let digits = digits_of(format);
    let style = date_style(format);
    match kind {
        "datetime" => {
            if let Value::String(text) = value
                && is_date_only(text)
            {
                return if text.parse::<jiff::civil::Date>().is_ok() {
                    locale.format(&spec(
                        "date",
                        text.clone(),
                        style.clone().filter(|(_, s)| s.as_str() != Some("time")),
                    ))
                } else {
                    MISSING.to_owned()
                };
            }
            match instant_of(value) {
                Some(instant) => {
                    let (shown, mut extra) = match (zone, value) {
                        (Zone::Named(name), _) => (instant.to_string(), vec![("timeZone", Value::from(name))]),
                        (Zone::Local, Value::String(text)) => (text.clone(), Vec::new()),
                        (Zone::Local, _) => (instant.to_string(), Vec::new()),
                    };
                    extra.extend(style);
                    if with_time(format) {
                        extra.push(("time", Value::Bool(true)));
                    }
                    locale.format(&spec("datetime", shown, extra))
                }
                None => MISSING.to_owned(),
            }
        }
        // Kn-dev spec p8/14 R14: a calendar date; an instant shows its day in the zone.
        "date" => {
            let day = match value {
                Value::String(text) if is_date_only(text) => text.parse::<jiff::civil::Date>().ok(),
                other => instant_of(other).and_then(|instant| match (zone, other) {
                    (Zone::Local, Value::String(text)) => local(text).map(|at| at.date()),
                    (Zone::Local, _) => Some(instant.to_zoned(jiff::tz::TimeZone::UTC).date()),
                    (Zone::Named(name), _) => {
                        let zone = time_zone(name).unwrap_or(jiff::tz::TimeZone::UTC);
                        Some(instant.to_zoned(zone).date())
                    }
                }),
            };
            match day {
                Some(day) => locale.format(&spec(
                    "date",
                    day.to_string(),
                    style.clone().filter(|(_, s)| s.as_str() != Some("time")),
                )),
                None => MISSING.to_owned(),
            }
        }
        "unit" => {
            let (Some(number), Some(unit)) = (number, format.and_then(|f| f.get("unit")).and_then(Value::as_str))
            else {
                return MISSING.to_owned();
            };
            let digits = digits.unwrap_or(3);
            let mut extra = vec![("unit", Value::from(unit)), ("digits", Value::from(digits))];
            if let Some(display) = format
                .and_then(|f| f.get("unitDisplay"))
                .and_then(Value::as_str)
                .filter(|display| ["narrow", "long"].contains(display))
            {
                extra.push(("unitDisplay", Value::from(display)));
            }
            extra.extend(number_members(format, "unit"));
            locale.format(&spec("unit", number.round(digits, Rounding::HalfExpand).text(), extra))
        }
        "duration" => {
            let Some(number) = number else {
                return MISSING.to_owned();
            };
            let factor = match format.and_then(|f| f.get("unit")).and_then(Value::as_str) {
                Some("s") => 1000,
                Some("min") => 60_000,
                Some("h") => 3_600_000,
                _ => 1,
            };
            duration(&number.multiply(&Decimal::from_int(factor)), locale)
        }
        "bytes" => match number {
            Some(number) => bytes(&number, digits, locale),
            None => MISSING.to_owned(),
        },
        "currency" => {
            let Some(number) = number else {
                return MISSING.to_owned();
            };
            let code = format
                .and_then(|f| f.get("currency"))
                .and_then(Value::as_str)
                .filter(|code| code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic()));
            let rounded = digits.map_or_else(|| number.clone(), |digits| number.round(digits, Rounding::HalfExpand));
            match code {
                Some(code) => {
                    let mut extra = vec![("currency", Value::from(code.to_ascii_uppercase()))];
                    if let Some(digits) = digits {
                        extra.push(("digits", Value::from(digits)));
                    }
                    extra.extend(number_members(format, "currency"));
                    locale.format(&spec("currency", rounded.text(), extra))
                }
                None if compact(format) => {
                    let mut extra: Vec<(&str, Value)> =
                        digits.map(|d| ("digits", Value::from(d))).into_iter().collect();
                    extra.extend(number_members(format, "number"));
                    locale.format(&spec("number", rounded.text(), extra))
                }
                None => match digits {
                    Some(digits) => locale.format(&spec(
                        "number",
                        rounded.text(),
                        [("digits", Value::from(digits)), ("style", Value::from("fixed"))],
                    )),
                    None => locale.format(&spec(
                        "number",
                        number.round(3, Rounding::HalfExpand).text(),
                        [("digits", Value::from(3))],
                    )),
                },
            }
        }
        "percent" => match number {
            Some(number) => {
                let digits = digits.unwrap_or(1);
                // R14: `scale: points` reads 12.5 as 12.5%.
                let fraction = if format.and_then(|f| f.get("scale")).and_then(Value::as_str) == Some("points") {
                    number.shifted_down(2)
                } else {
                    number
                };
                let mut extra = vec![("digits", Value::from(digits))];
                extra.extend(number_members(format, "percent"));
                locale.format(&spec(
                    "percent",
                    fraction.round(digits + 2, Rounding::HalfExpand).text(),
                    extra,
                ))
            }
            None => MISSING.to_owned(),
        },
        "integer" => match number {
            Some(number) => locale.format(&spec(
                "integer",
                number.round(0, Rounding::HalfExpand).text(),
                number_members(format, "integer"),
            )),
            None => MISSING.to_owned(),
        },
        "number" => match number {
            // R15: compact with no digits leaves the rounding to the host's compact form.
            Some(number) if digits.is_none() && compact(format) => {
                locale.format(&spec("number", number.text(), number_members(format, "number")))
            }
            Some(number) => {
                let digits = digits.unwrap_or(3);
                let mut extra = vec![("digits", Value::from(digits))];
                extra.extend(number_members(format, "number"));
                locale.format(&spec(
                    "number",
                    number.round(digits, Rounding::HalfExpand).text(),
                    extra,
                ))
            }
            None => MISSING.to_owned(),
        },
        _ => plain_text(value),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn shown(value: Value, format: Value) -> String {
        format_value(&value, Some(&format), Zone::Named("UTC"), &FixtureLocale)
    }

    #[test]
    fn null_and_unreadable_values_are_a_dash() {
        assert_eq!(shown(Value::Null, json!({"kind": "number"})), MISSING);
        assert_eq!(shown(json!("abc"), json!({"kind": "number"})), MISSING);
        assert_eq!(shown(json!(true), json!({"kind": "integer"})), MISSING);
        assert_eq!(shown(json!("soon"), json!({"kind": "datetime"})), MISSING);
        assert_eq!(shown(json!("2026-02-30"), json!({"kind": "datetime"})), MISSING);
    }

    #[test]
    fn rounding_is_exact_and_half_away_from_zero() {
        assert_eq!(
            shown(json!(2.5), json!({"kind": "number", "digits": 0})),
            "⟦number:3|digits=0⟧"
        );
        assert_eq!(
            shown(json!(1.23456), json!({"kind": "number", "digits": 2})),
            "⟦number:1.23|digits=2⟧"
        );
        assert_eq!(shown(json!(1234.5), json!(null)), "⟦number:1234.5|digits=3⟧");
        assert_eq!(
            format_value(
                &json!("12345678901234567890.123"),
                None,
                Zone::Named("UTC"),
                &FixtureLocale
            ),
            "⟦number:12345678901234567890.123|digits=3⟧"
        );
        assert_eq!(shown(json!("41.6"), json!({"kind": "integer"})), "⟦integer:42⟧");
        assert_eq!(
            shown(json!(0.125), json!({"kind": "percent", "digits": 0})),
            "⟦percent:0.13|digits=0⟧"
        );
        assert_eq!(
            shown(json!(0.125), json!({"kind": "percent"})),
            "⟦percent:0.125|digits=1⟧"
        );
        assert_eq!(
            shown(
                json!("1234.5"),
                json!({"kind": "currency", "currency": "eur", "digits": 0})
            ),
            "⟦currency:1235|currency=EUR|digits=0⟧"
        );
        assert_eq!(
            shown(json!(1234.5), json!({"kind": "currency", "currency": "USD"})),
            "⟦currency:1234.5|currency=USD⟧"
        );
        assert_eq!(
            shown(json!(1234.5), json!({"kind": "currency"})),
            "⟦number:1234.5|digits=3⟧"
        );
    }

    #[test]
    fn durations() {
        assert_eq!(
            shown(json!(850), json!({"kind": "duration"})),
            "⟦number:850|digits=0⟧ ms"
        );
        assert_eq!(
            shown(json!(1.25), json!({"kind": "duration", "unit": "s"})),
            "⟦number:1.25|digits=2⟧ s"
        );
        assert_eq!(shown(json!(3), json!({"kind": "duration", "unit": "min"})), "3 min");
        assert_eq!(shown(json!(185_000), json!({"kind": "duration"})), "3 min 5 s");
        assert_eq!(
            shown(json!("2.5"), json!({"kind": "duration", "unit": "h"})),
            "2 h 30 min"
        );
        assert_eq!(
            shown(json!(-1500), json!({"kind": "duration"})),
            "-⟦number:1.5|digits=2⟧ s"
        );
    }

    #[test]
    fn bytes_are_1000_based() {
        assert_eq!(shown(json!(512), json!({"kind": "bytes"})), "⟦number:512|digits=0⟧ B");
        assert_eq!(
            shown(json!(1_500_000), json!({"kind": "bytes"})),
            "⟦number:1.5|digits=2⟧ MB"
        );
        assert_eq!(
            shown(json!(1_234_567), json!({"kind": "bytes", "digits": 1})),
            "⟦number:1.2|digits=1⟧ MB"
        );
    }

    #[test]
    fn instants_and_dates() {
        assert_eq!(
            format_value(
                &json!("2026-03-10T12:00:00Z"),
                Some(&json!({"kind": "datetime"})),
                Zone::Named("Europe/Berlin"),
                &FixtureLocale
            ),
            "⟦datetime:2026-03-10T12:00:00Z|timeZone=Europe/Berlin⟧"
        );
        assert_eq!(
            format_value(
                &json!("2026-03-10T01:30:00+01:00"),
                Some(&json!({"kind": "datetime"})),
                Zone::Named("UTC"),
                &FixtureLocale
            ),
            "⟦datetime:2026-03-10T00:30:00Z|timeZone=UTC⟧"
        );
        assert_eq!(
            shown(json!("2026-03-01"), json!({"kind": "datetime"})),
            "⟦date:2026-03-01⟧"
        );
    }

    #[test]
    fn text() {
        assert_eq!(shown(json!(42), json!({"kind": "text"})), "42");
        assert_eq!(shown(json!("<b>x</b>"), json!({"kind": "text"})), "<b>x</b>");
        assert_eq!(
            format_value(&json!(false), None, Zone::Named("UTC"), &FixtureLocale),
            "false"
        );
    }

    /// Kn-dev spec p8/14 R14, R15: the new members reach the host spec, in key order on the
    /// fixture locale; `scale: points` and `dateForm` are the core's.
    #[test]
    fn value_format_members() {
        assert_eq!(
            shown(json!(1_234_567), json!({"kind": "number", "notation": "compact"})),
            "⟦number:1234567|notation=compact⟧"
        );
        assert_eq!(
            shown(
                json!(2),
                json!({"kind": "number", "digits": 3, "minDigits": 1, "grouping": false})
            ),
            "⟦number:2|digits=3|grouping=false|minDigits=1⟧"
        );
        assert_eq!(
            shown(
                json!(-1234.5),
                json!({"kind": "currency", "currency": "EUR", "digits": 2, "accounting": true, "currencyDisplay": "code"})
            ),
            "⟦currency:-1234.5|accounting=true|currency=EUR|currencyDisplay=code|digits=2⟧"
        );
        assert_eq!(
            shown(
                json!(15_300),
                json!({"kind": "integer", "notation": "compact", "signDisplay": "always"})
            ),
            "⟦integer:15300|notation=compact|signDisplay=always⟧"
        );
        assert_eq!(
            shown(json!(12.5), json!({"kind": "percent", "scale": "points"})),
            "⟦percent:0.125|digits=1⟧"
        );
        assert_eq!(
            shown(json!(5), json!({"kind": "unit", "unit": "kilogram"})),
            "⟦unit:5|digits=3|unit=kilogram⟧"
        );
        assert_eq!(
            shown(
                json!(2.5),
                json!({"kind": "unit", "unit": "kilometer", "unitDisplay": "long"})
            ),
            "⟦unit:2.5|digits=3|unit=kilometer|unitDisplay=long⟧"
        );
        assert_eq!(
            shown(json!("2026-03-01"), json!({"kind": "date", "dateForm": "monthYear"})),
            "⟦date:2026-03-01|style=monthYear⟧"
        );
        assert_eq!(
            format_value(
                &json!("2026-03-29T22:00:00Z"),
                Some(&json!({"kind": "date"})),
                Zone::Named("Europe/Berlin"),
                &FixtureLocale
            ),
            "⟦date:2026-03-30⟧"
        );
        assert_eq!(
            shown(
                json!("2026-03-29T13:05:00Z"),
                json!({"kind": "datetime", "dateForm": "time"})
            ),
            "⟦datetime:2026-03-29T13:05:00Z|style=time|timeZone=UTC⟧"
        );
    }

    /// Kn-dev spec p8/45 R17: the forms a document had, and hours and minutes beside one.
    #[test]
    fn document_members() {
        let at = json!("2026-03-29T13:05:00Z");
        for (format, expected) in [
            (
                json!({"kind": "datetime", "dateForm": "short"}),
                "⟦datetime:2026-03-29T13:05:00Z|style=short|timeZone=UTC⟧",
            ),
            (
                json!({"kind": "datetime", "dateForm": "long", "time": true}),
                "⟦datetime:2026-03-29T13:05:00Z|style=long|time=true|timeZone=UTC⟧",
            ),
            (
                json!({"kind": "datetime", "dateForm": "medium", "time": true}),
                "⟦datetime:2026-03-29T13:05:00Z|timeZone=UTC⟧",
            ),
            (
                json!({"kind": "datetime", "time": true}),
                "⟦datetime:2026-03-29T13:05:00Z|timeZone=UTC⟧",
            ),
            (
                json!({"kind": "datetime", "dateForm": "year", "time": true}),
                "⟦datetime:2026-03-29T13:05:00Z|style=year|timeZone=UTC⟧",
            ),
            (
                json!({"kind": "date", "dateForm": "long"}),
                "⟦date:2026-03-29|style=long⟧",
            ),
        ] {
            assert_eq!(shown(at.clone(), format), expected);
        }
        assert_eq!(
            shown(
                json!("0.12345678909"),
                json!({"kind": "number", "digits": 10, "minDigits": 10})
            ),
            "⟦number:0.1234567891|digits=10|minDigits=10⟧"
        );
        assert_eq!(
            shown(json!("0.12345678909"), json!({"kind": "number", "digits": 99})),
            "⟦number:0.1234567891|digits=10⟧"
        );
    }

    /// A value already in local time is drawn on its own clock, whatever its offset.
    #[test]
    fn a_local_value_keeps_its_clock() {
        let local =
            |value: &str, format: Value| format_value(&json!(value), Some(&format), Zone::Local, &FixtureLocale);
        assert_eq!(
            local("2026-03-29T23:30:00+14:00", json!({"kind": "datetime"})),
            "⟦datetime:2026-03-29T23:30:00+14:00⟧"
        );
        assert_eq!(
            local("2026-03-29T23:30:00.5-10:00", json!({"kind": "date"})),
            "⟦date:2026-03-29⟧"
        );
        assert_eq!(
            local("2026-03-29T00:30:00Z", json!({"kind": "date"})),
            "⟦date:2026-03-29⟧"
        );
    }

    #[test]
    fn the_fixture_plural() {
        assert_eq!(FixtureLocale.plural("1"), "one");
        assert_eq!(FixtureLocale.plural("1.0"), "one");
        assert_eq!(FixtureLocale.plural("2"), "other");
        assert_eq!(FixtureLocale.plural("0"), "other");
    }
}
