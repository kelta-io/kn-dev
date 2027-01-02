//! Values to text, by locale (spec p6/12 C12): what a value looks like is `kn-value-format`'s, as on
//! a screen and in a report (spec p8/45 R19). Here are the format a value of each type has with
//! none of its own, a boolean's words, the joining of a picklist, and the reading of dates. Dates
//! and times are already local to the document's time zone (C14): they are drawn on the clock they
//! are written in, and no zone rule is applied.

use std::str::FromStr;

use icu::datetime::input::{Date, Time};
use icu::list::ListFormatter;
use icu::list::options::ListFormatterOptions;
use icu::locale::Locale;
use kn_value_format::{Glyphs, Zone, format_value};
use serde_json::{Value, json};

use crate::template::{Format, Labels};
use crate::values::Member;

/// The most fraction digits a decimal shows by default (a rollup's `numeric(28,10)` `6` prints
/// `6`, not `6.0000000000`).
const DEFAULT_MAX_FRACTION_DIGITS: u8 = 6;

/// Why a value cannot be formatted: kn-core's validator refuses each before the render, so the
/// render answers it as a `layout` error at the inline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unformattable;

/// How a template asks for a value: its format, and a boolean's words.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look<'a>(pub Option<&'a Format>, pub Option<&'a Labels>);

/// The formatters of one locale.
pub struct Formatter {
    locale: Locale,
    glyphs: Glyphs,
}

impl Formatter {
    /// `locale` is `^[a-z]{2,3}(_[A-Z]{2})?$`; one ICU4X does not know formats by its root data.
    pub fn new(locale: &str) -> Self {
        Self {
            locale: Locale::from_str(&locale.replace('_', "-")).unwrap_or(Locale::UNKNOWN),
            glyphs: Glyphs::new(locale),
        }
    }

    /// The locale's language, for Typst's `text(lang:)`: hyphenation and quotes.
    pub fn language(&self) -> String {
        self.locale.id.language.as_str().to_owned()
    }

    /// The locale's region, when it has one.
    pub fn region(&self) -> Option<String> {
        self.locale.id.region.map(|region| region.as_str().to_owned())
    }

    /// The text of one value member. Records and lists have none.
    pub fn value(&self, member: &Member, Look(format, labels): Look<'_>) -> Result<String, Unformattable> {
        const NUMBERS: [&str; 7] = ["number", "integer", "percent", "currency", "unit", "bytes", "duration"];
        if labels.is_some() != matches!(member, Member::Boolean { .. }) {
            return Err(Unformattable);
        }
        match member {
            Member::Record { .. } | Member::List { .. } | Member::RichText { .. } => Err(Unformattable),
            Member::Text { value } => plain(format, || value.clone()),
            Member::Picklist { value, .. } => plain(format, || self.list(value)),
            Member::Boolean { value } => plain(format, || {
                labels.map_or_else(String::new, |labels| {
                    if *value { &labels.yes } else { &labels.no }.clone()
                })
            }),
            Member::Integer { value } => self.drawn(value, format, &NUMBERS, || json!({"kind": "integer"})),
            Member::Decimal { value } => self.drawn(
                value,
                format,
                &NUMBERS,
                || json!({"kind": "number", "digits": DEFAULT_MAX_FRACTION_DIGITS}),
            ),
            Member::Currency { value, currency } => {
                let mut format = format.cloned().unwrap_or_else(|| json!({"kind": "currency"}));
                if format["kind"] == "currency" && format.get("currency").is_none() {
                    match currency {
                        Some(code) => format["currency"] = json!(code),
                        // An amount with no currency at all is a decimal with two digits.
                        None if format.get("digits").is_none() => format["digits"] = json!(2),
                        None => {}
                    }
                }
                self.drawn(value, Some(&format), &NUMBERS, || Value::Null)
            }
            Member::Date { value } => {
                parse_date(value).ok_or(Unformattable)?;
                self.drawn(value, format, &["date"], || json!({"kind": "date"}))
            }
            Member::Datetime { value } => self.datetime(value, format),
        }
    }

    /// The generation time, `now` (a local date-time with its offset).
    pub fn now(&self, now: &str, format: Option<&Format>) -> Result<String, Unformattable> {
        self.datetime(now, format)
    }

    fn datetime(&self, value: &str, format: Option<&Format>) -> Result<String, Unformattable> {
        parse_datetime(value).ok_or(Unformattable)?;
        self.drawn(value, format, &["datetime", "date"], || json!({"kind": "datetime"}))
    }

    /// `value` by `format`, one of `kinds`, or by its type's `default`.
    fn drawn(
        &self,
        value: &str,
        format: Option<&Format>,
        kinds: &[&str],
        default: impl FnOnce() -> Value,
    ) -> Result<String, Unformattable> {
        let format = format.cloned().unwrap_or_else(default);
        if !format["kind"].as_str().is_some_and(|kind| kinds.contains(&kind)) {
            return Err(Unformattable);
        }
        Ok(format_value(
            &Value::from(value),
            Some(&format),
            Zone::Local,
            &self.glyphs,
        ))
    }

    /// A picklist's labels, joined by the locale's list format.
    pub fn list(&self, labels: &[String]) -> String {
        match ListFormatter::try_new_and((&self.locale).into(), ListFormatterOptions::default()) {
            Ok(formatter) => formatter.format(labels.iter().map(String::as_str)).to_string(),
            Err(_) => labels.join(", "),
        }
    }
}

/// The text of a value no format changes.
fn plain(format: Option<&Format>, text: impl FnOnce() -> String) -> Result<String, Unformattable> {
    match format {
        None => Ok(text()),
        Some(_) => Err(Unformattable),
    }
}

/// `YYYY-MM-DD`.
pub fn parse_date(value: &str) -> Option<Date<icu::calendar::Iso>> {
    let mut parts = value.splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    Date::try_new_iso(year, month, day).ok()
}

/// `YYYY-MM-DDThh:mm:ss[.f]±hh:mm`: the local date, the local time and the offset in minutes.
pub fn parse_datetime(value: &str) -> Option<(Date<icu::calendar::Iso>, Time, i32)> {
    let (date, rest) = value.split_once('T')?;
    let date = parse_date(date)?;
    let split = rest.rfind(['+', '-'])?;
    let (clock, offset) = rest.split_at(split);
    let clock = clock.split('.').next()?;
    let mut parts = clock.splitn(3, ':');
    let hour: u8 = parts.next()?.parse().ok()?;
    let minute: u8 = parts.next()?.parse().ok()?;
    let second: u8 = parts.next()?.parse().ok()?;
    let time = Time::try_new(hour, minute, second, 0).ok()?;
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let (oh, om) = offset[1..].split_once(':')?;
    let oh: i32 = oh.parse().ok()?;
    let om: i32 = om.parse().ok()?;
    Some((date, time, sign * (oh * 60 + om)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Member {
        Member::Text {
            value: value.to_owned(),
        }
    }

    fn decimal(value: &str) -> Member {
        Member::Decimal {
            value: value.to_owned(),
        }
    }

    fn integer(value: &str) -> Member {
        Member::Integer {
            value: value.to_owned(),
        }
    }

    fn money(value: &str, code: &str) -> Member {
        Member::Currency {
            value: value.to_owned(),
            currency: Some(code.to_owned()),
        }
    }

    fn fmt(locale: &str, member: &Member, format: Option<&Format>) -> String {
        Formatter::new(locale).value(member, Look(format, None)).unwrap()
    }

    #[test]
    fn decimals_by_locale() {
        let value = decimal("1234567.891");
        assert_eq!(fmt("en_US", &value, None), "1,234,567.891");
        assert_eq!(fmt("nl_NL", &value, None), "1.234.567,891");
        assert_eq!(fmt("de_DE", &value, None), "1.234.567,891");
        assert_eq!(fmt("fr_FR", &value, None), "1\u{202f}234\u{202f}567,891");
        assert_eq!(fmt("ja_JP", &value, None), "1,234,567.891");
    }

    #[test]
    fn a_decimal_shows_the_fewest_digits_at_most_six() {
        assert_eq!(fmt("en_US", &decimal("6.0000000000"), None), "6");
        assert_eq!(fmt("en_US", &decimal("0.1234567890"), None), "0.123457");
        assert_eq!(fmt("en_US", &decimal("-2.50"), None), "-2.5");
    }

    #[test]
    fn decimal_options() {
        let two = json!({"kind": "number", "minDigits": 2, "digits": 2, "grouping": false});
        assert_eq!(fmt("en_US", &decimal("1234.5"), Some(&two)), "1234.50");
        assert_eq!(fmt("nl_NL", &decimal("1234.555"), Some(&two)), "1234,56");
        let none = json!({"kind": "number", "digits": 0});
        assert_eq!(fmt("en_US", &decimal("1234.5"), Some(&none)), "1,235");
        assert_eq!(fmt("en_US", &decimal("-2.5"), Some(&none)), "-3", "half away from zero");
    }

    #[test]
    fn an_integer_has_no_fraction_digits() {
        assert_eq!(fmt("en_US", &integer("1042"), None), "1,042");
        assert_eq!(fmt("nl_NL", &integer("-1042"), None), "-1.042");
    }

    #[test]
    fn percent() {
        let percent = json!({"kind": "percent", "scale": "points", "digits": 1});
        assert_eq!(fmt("en_US", &decimal("15.55"), Some(&percent)), "15.6%");
        assert_eq!(fmt("nl_NL", &decimal("15"), Some(&percent)), "15%");
        assert_eq!(fmt("de_DE", &decimal("15"), Some(&percent)), "15\u{a0}%");
        assert_eq!(fmt("fr_FR", &decimal("15"), Some(&percent)), "15\u{a0}%");
    }

    #[test]
    fn currencies_with_zero_two_and_three_minor_digits() {
        assert_eq!(fmt("en_US", &money("1234.5", "EUR"), None), "€1,234.50");
        assert_eq!(fmt("nl_NL", &money("1234.5", "EUR"), None), "€\u{a0}1.234,50");
        assert_eq!(fmt("de_DE", &money("1234.5", "EUR"), None), "1.234,50\u{a0}€");
        assert_eq!(fmt("fr_FR", &money("1234.5", "EUR"), None), "1\u{202f}234,50\u{a0}€");
        assert_eq!(fmt("ja_JP", &money("1234.5", "JPY"), None), "￥1,235");
        assert_eq!(fmt("en_US", &money("1234.5", "JPY"), None), "¥1,235");
        assert_eq!(fmt("en_US", &money("1234.5", "KWD"), None), "KWD\u{a0}1,234.500");
    }

    #[test]
    fn currency_display_and_override() {
        let code = json!({"kind": "currency", "currencyDisplay": "code"});
        assert_eq!(
            fmt("en_US", &money("-1234.5", "USD"), Some(&code)),
            "-USD\u{a0}1,234.50"
        );
        let usd = json!({"kind": "currency", "currency": "USD"});
        assert_eq!(fmt("en_US", &money("10", "EUR"), Some(&usd)), "$10.00");
        let none = Member::Currency {
            value: "10".to_owned(),
            currency: None,
        };
        assert_eq!(fmt("en_US", &none, None), "10.00");
    }

    #[test]
    fn dates() {
        let date = Member::Date {
            value: "2026-11-24".to_owned(),
        };
        assert_eq!(fmt("en_US", &date, None), "Nov 24, 2026");
        assert_eq!(fmt("nl_NL", &date, None), "24 nov 2026");
        let short = json!({"kind": "date", "dateForm": "short"});
        assert_eq!(fmt("en_US", &date, Some(&short)), "11/24/26");
        assert_eq!(fmt("de_DE", &date, Some(&short)), "24.11.26");
        let long = json!({"kind": "date", "dateForm": "long"});
        assert_eq!(fmt("fr_FR", &date, Some(&long)), "24 novembre 2026");
        assert_eq!(fmt("ja_JP", &date, Some(&long)), "2026年11月24日");
        let full = json!({"kind": "date", "dateForm": "full"});
        assert_eq!(fmt("nl_NL", &date, Some(&full)), "dinsdag 24 november 2026");
    }

    #[test]
    fn datetimes_across_a_dst_change() {
        // kn-core converts to the document's zone (C14): Amsterdam's last winter hour of 2026
        // and its first summer hour, one real hour apart, show their local clocks.
        let before = Member::Datetime {
            value: "2026-03-29T01:30:00+01:00".to_owned(),
        };
        let after = Member::Datetime {
            value: "2026-03-29T03:30:00+02:00".to_owned(),
        };
        let short = json!({"kind": "datetime", "dateForm": "short", "time": true});
        assert_eq!(fmt("nl_NL", &before, Some(&short)), "29-03-2026, 01:30");
        assert_eq!(fmt("nl_NL", &after, Some(&short)), "29-03-2026, 03:30");
        assert_eq!(fmt("en_US", &after, None), "Mar 29, 2026, 3:30\u{202f}AM");
        let time = json!({"kind": "datetime", "dateForm": "time"});
        assert_eq!(fmt("de_DE", &after, Some(&time)), "03:30");
    }

    #[test]
    fn booleans_need_their_labels() {
        let labels = Labels {
            yes: "Ja".to_owned(),
            no: "Nee".to_owned(),
        };
        let words = |value, labels| Formatter::new("nl_NL").value(&Member::Boolean { value }, Look(None, labels));
        assert_eq!(words(true, Some(&labels)), Ok("Ja".to_owned()));
        assert_eq!(words(false, Some(&labels)), Ok("Nee".to_owned()));
        assert_eq!(words(true, None), Err(Unformattable));
        let on_text = Formatter::new("nl_NL").value(&text("x"), Look(None, Some(&labels)));
        assert_eq!(on_text, Err(Unformattable));
    }

    #[test]
    fn picklists_join_by_the_locale() {
        let picks = Member::Picklist {
            value: vec!["Red".to_owned(), "Green".to_owned(), "Blue".to_owned()],
            codes: vec!["r".to_owned(), "g".to_owned(), "b".to_owned()],
        };
        assert_eq!(fmt("en_US", &picks, None), "Red, Green, and Blue");
        assert_eq!(fmt("nl_NL", &picks, None), "Red, Green en Blue");
    }

    #[test]
    fn text_is_as_stored() {
        assert_eq!(fmt("en_US", &text("#pagebreak()"), None), "#pagebreak()");
    }

    #[test]
    fn an_unknown_locale_formats_by_the_root() {
        assert_eq!(fmt("xx_XX", &decimal("1234.5"), None), "1,234.5");
    }

    #[test]
    fn datetimes_parse_with_their_offset() {
        let (_, _, offset) = parse_datetime("2026-11-24T10:15:00.123+01:00").unwrap();
        assert_eq!(offset, 60);
        let (_, _, offset) = parse_datetime("2026-11-24T10:15:00-05:30").unwrap();
        assert_eq!(offset, -330);
        assert!(parse_datetime("2026-11-24T10:15:00").is_none());
    }
}
