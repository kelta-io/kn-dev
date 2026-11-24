//! Values to text, by locale, with CLDR data (spec p6/12 C12): ICU4X's compiled data, inside the
//! guest. A value is formatted from its type and the inline's `format`; with no `format`, by its
//! type's default. Dates and times are already local to the document's time zone (C14): the
//! formatter shows them as they are and applies no zone rule.

use std::str::FromStr;

use fixed_decimal::{SignedRoundingMode, UnsignedRoundingMode};
use icu::datetime::fieldsets::{T, YMD, YMDE, YMDET, YMDT};
use icu::datetime::input::{Date, DateTime, Time};
use icu::datetime::options::TimePrecision;
use icu::datetime::{DateTimeFormatter, DateTimeFormatterPreferences};
use icu::decimal::input::Decimal;
use icu::decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu::decimal::{DecimalFormatter, DecimalFormatterPreferences};
use icu::list::ListFormatter;
use icu::list::options::ListFormatterOptions;
use icu::locale::Locale;
use icu_experimental::dimension::currency::CurrencyType;
use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
use icu_experimental::dimension::percent::formatter::PercentFormatter;

use crate::template::{CurrencyDisplay, Format, Length};
use crate::values::Member;

/// The most fraction digits a decimal shows by default (a rollup's `numeric(28,10)` `6` prints
/// `6`, not `6.0000000000`).
const DEFAULT_MAX_FRACTION_DIGITS: u8 = 6;

/// Why a value cannot be formatted: kn-core's validator refuses each before the render, so the
/// render answers it as a `layout` error at the inline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unformattable;

/// The formatters of one locale.
pub struct Formatter {
    locale: Locale,
}

impl Formatter {
    /// `locale` is `^[a-z]{2,3}(_[A-Z]{2})?$`; one ICU4X does not know formats by its root data.
    pub fn new(locale: &str) -> Self {
        let locale = Locale::from_str(&locale.replace('_', "-")).unwrap_or(Locale::UNKNOWN);
        Self { locale }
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
    pub fn value(&self, member: &Member, format: Option<&Format>) -> Result<String, Unformattable> {
        match member {
            Member::Record { .. } | Member::List { .. } | Member::RichText { .. } => Err(Unformattable),
            Member::Text { value } => match format {
                None => Ok(value.clone()),
                Some(_) => Err(Unformattable),
            },
            Member::Integer { value } => self.number(value, format, Some(0)),
            Member::Decimal { value } => self.number(value, format, None),
            Member::Currency { value, currency } => match format {
                None => self.currency(value, currency.as_deref(), CurrencyDisplay::Symbol),
                Some(Format::Currency {
                    display,
                    currency: code,
                }) => self.currency(
                    value,
                    code.as_deref().or(currency.as_deref()),
                    display.unwrap_or(CurrencyDisplay::Symbol),
                ),
                Some(_) => self.number(value, format, None),
            },
            Member::Boolean { value } => match format {
                Some(Format::Boolean { yes, no }) => Ok(if *value { yes.clone() } else { no.clone() }),
                _ => Err(Unformattable),
            },
            Member::Date { value } => {
                let date = parse_date(value).ok_or(Unformattable)?;
                match format {
                    None => self.date(&date, Length::Medium),
                    Some(Format::Date { length }) => self.date(&date, length.unwrap_or(Length::Medium)),
                    Some(_) => Err(Unformattable),
                }
            }
            Member::Datetime { value } => {
                let (date, time, _) = parse_datetime(value).ok_or(Unformattable)?;
                self.datetime(&date, &time, format)
            }
            Member::Picklist { value, .. } => match format {
                None => Ok(self.list(value)),
                Some(_) => Err(Unformattable),
            },
        }
    }

    /// The generation time, `now` (a local date-time with its offset).
    pub fn now(&self, now: &str, format: Option<&Format>) -> Result<String, Unformattable> {
        let (date, time, _) = parse_datetime(now).ok_or(Unformattable)?;
        self.datetime(&date, &time, format)
    }

    fn datetime(
        &self,
        date: &Date<icu::calendar::Iso>,
        time: &Time,
        format: Option<&Format>,
    ) -> Result<String, Unformattable> {
        match format {
            None => self.date_time(date, time, Length::Medium),
            Some(Format::Datetime { length }) => self.date_time(date, time, length.unwrap_or(Length::Medium)),
            Some(Format::Date { length }) => self.date(date, length.unwrap_or(Length::Medium)),
            Some(Format::Time { length }) => self.time(time, length.unwrap_or(Length::Medium)),
            Some(_) => Err(Unformattable),
        }
    }

    fn decimal_formatter(&self, grouping: bool) -> Result<DecimalFormatter, Unformattable> {
        let mut options = DecimalFormatterOptions::default();
        if !grouping {
            options.grouping_strategy = Some(GroupingStrategy::Never);
        }
        DecimalFormatter::try_new(DecimalFormatterPreferences::from(&self.locale), options).map_err(|_| Unformattable)
    }

    /// A decimal or an integer: `integer_digits` is `Some(0)` for an integer's default.
    fn number(
        &self,
        value: &str,
        format: Option<&Format>,
        integer_digits: Option<u8>,
    ) -> Result<String, Unformattable> {
        let mut decimal = Decimal::from_str(value).map_err(|_| Unformattable)?;
        match format {
            None => {
                fraction_digits(
                    &mut decimal,
                    integer_digits,
                    integer_digits.or(Some(DEFAULT_MAX_FRACTION_DIGITS)),
                );
                Ok(self.decimal_formatter(true)?.format(&decimal).to_string())
            }
            Some(Format::Decimal {
                min_fraction_digits,
                max_fraction_digits,
                grouping,
            }) => {
                fraction_digits(
                    &mut decimal,
                    *min_fraction_digits,
                    max_fraction_digits.or(Some(DEFAULT_MAX_FRACTION_DIGITS)),
                );
                Ok(self
                    .decimal_formatter(grouping.unwrap_or(true))?
                    .format(&decimal)
                    .to_string())
            }
            Some(Format::Percent {
                min_fraction_digits,
                max_fraction_digits,
                grouping,
            }) => {
                fraction_digits(
                    &mut decimal,
                    *min_fraction_digits,
                    max_fraction_digits.or(Some(DEFAULT_MAX_FRACTION_DIGITS)),
                );
                let formatter = PercentFormatter::try_new_with_decimal_formatter(
                    (&self.locale).into(),
                    self.decimal_formatter(grouping.unwrap_or(true))?,
                    Default::default(),
                )
                .map_err(|_| Unformattable)?;
                Ok(formatter.format(&decimal).to_string())
            }
            Some(_) => Err(Unformattable),
        }
    }

    /// An amount: with its currency's CLDR fraction digits; with no currency at all, a decimal
    /// with two.
    fn currency(&self, value: &str, code: Option<&str>, display: CurrencyDisplay) -> Result<String, Unformattable> {
        let decimal = Decimal::from_str(value).map_err(|_| Unformattable)?;
        let Some(code) = code else {
            let mut decimal = decimal;
            fraction_digits(&mut decimal, Some(2), Some(2));
            return Ok(self.decimal_formatter(true)?.format(&decimal).to_string());
        };
        let currency = CurrencyType::try_from_str(code).map_err(|_| Unformattable)?;
        let prefs = (&self.locale).into();
        let text = match display {
            CurrencyDisplay::Symbol => CurrencyFormatter::try_new_symbol(prefs, currency, Default::default())
                .map_err(|_| Unformattable)?
                .format_fixed_decimal(&decimal)
                .to_string(),
            CurrencyDisplay::Code => CurrencyFormatter::try_new_code(prefs, currency, Default::default())
                .map_err(|_| Unformattable)?
                .format_fixed_decimal(&decimal)
                .to_string(),
            CurrencyDisplay::Name => CurrencyFormatter::try_new_name(prefs, currency)
                .map_err(|_| Unformattable)?
                .format_fixed_decimal(&decimal)
                .to_string(),
        };
        Ok(text)
    }

    fn prefs(&self) -> DateTimeFormatterPreferences {
        (&self.locale).into()
    }

    fn date(&self, date: &Date<icu::calendar::Iso>, length: Length) -> Result<String, Unformattable> {
        let text = match length {
            Length::Short => DateTimeFormatter::try_new(self.prefs(), YMD::short()).map(|f| f.format(date).to_string()),
            Length::Medium => {
                DateTimeFormatter::try_new(self.prefs(), YMD::medium()).map(|f| f.format(date).to_string())
            }
            Length::Long => DateTimeFormatter::try_new(self.prefs(), YMD::long()).map(|f| f.format(date).to_string()),
            Length::Full => DateTimeFormatter::try_new(self.prefs(), YMDE::long()).map(|f| f.format(date).to_string()),
        };
        text.map_err(|_| Unformattable)
    }

    fn time(&self, time: &Time, length: Length) -> Result<String, Unformattable> {
        let set = match length {
            Length::Short => T::short(),
            Length::Medium => T::medium(),
            Length::Long | Length::Full => T::long(),
        }
        .with_time_precision(TimePrecision::Minute);
        DateTimeFormatter::try_new(self.prefs(), set)
            .map(|f| f.format(time).to_string())
            .map_err(|_| Unformattable)
    }

    fn date_time(&self, date: &Date<icu::calendar::Iso>, time: &Time, length: Length) -> Result<String, Unformattable> {
        let input = DateTime {
            date: *date,
            time: *time,
        };
        let text = match length {
            Length::Short => {
                DateTimeFormatter::try_new(self.prefs(), YMDT::short().with_time_precision(TimePrecision::Minute))
                    .map(|f| f.format(&input).to_string())
            }
            Length::Medium => {
                DateTimeFormatter::try_new(self.prefs(), YMDT::medium().with_time_precision(TimePrecision::Minute))
                    .map(|f| f.format(&input).to_string())
            }
            Length::Long => {
                DateTimeFormatter::try_new(self.prefs(), YMDT::long().with_time_precision(TimePrecision::Minute))
                    .map(|f| f.format(&input).to_string())
            }
            Length::Full => {
                DateTimeFormatter::try_new(self.prefs(), YMDET::long().with_time_precision(TimePrecision::Minute))
                    .map(|f| f.format(&input).to_string())
            }
        };
        text.map_err(|_| Unformattable)
    }

    /// A picklist's labels, joined by the locale's list format.
    pub fn list(&self, labels: &[String]) -> String {
        match ListFormatter::try_new_and((&self.locale).into(), ListFormatterOptions::default()) {
            Ok(formatter) => formatter.format(labels.iter().map(String::as_str)).to_string(),
            Err(_) => labels.join(", "),
        }
    }
}

/// Rounds to at most `max` fraction digits, half away from zero (commercial rounding: `2.5` is
/// `3`, `-2.5` is `-3`), drops trailing zeros, then pads to at least `min`.
fn fraction_digits(decimal: &mut Decimal, min: Option<u8>, max: Option<u8>) {
    if let Some(max) = max {
        decimal.round_with_mode(
            -i16::from(max),
            SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand),
        );
    }
    decimal.absolute.trim_end();
    if let Some(min) = min {
        decimal.absolute.pad_end(-i16::from(min));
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
        Formatter::new(locale).value(member, format).unwrap()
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
        let two = Format::Decimal {
            min_fraction_digits: Some(2),
            max_fraction_digits: Some(2),
            grouping: Some(false),
        };
        assert_eq!(fmt("en_US", &decimal("1234.5"), Some(&two)), "1234.50");
        assert_eq!(fmt("nl_NL", &decimal("1234.555"), Some(&two)), "1234,56");
        let none = Format::Decimal {
            min_fraction_digits: None,
            max_fraction_digits: Some(0),
            grouping: None,
        };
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
        let percent = Format::Percent {
            min_fraction_digits: None,
            max_fraction_digits: Some(1),
            grouping: None,
        };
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
        let code = Format::Currency {
            display: Some(CurrencyDisplay::Code),
            currency: None,
        };
        assert_eq!(
            fmt("en_US", &money("-1234.5", "USD"), Some(&code)),
            "-USD\u{a0}1,234.50"
        );
        let usd = Format::Currency {
            display: None,
            currency: Some("USD".to_owned()),
        };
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
        let short = Format::Date {
            length: Some(Length::Short),
        };
        assert_eq!(fmt("en_US", &date, Some(&short)), "11/24/26");
        assert_eq!(fmt("de_DE", &date, Some(&short)), "24.11.26");
        let long = Format::Date {
            length: Some(Length::Long),
        };
        assert_eq!(fmt("fr_FR", &date, Some(&long)), "24 novembre 2026");
        assert_eq!(fmt("ja_JP", &date, Some(&long)), "2026年11月24日");
        let full = Format::Date {
            length: Some(Length::Full),
        };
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
        let short = Format::Datetime {
            length: Some(Length::Short),
        };
        assert_eq!(fmt("nl_NL", &before, Some(&short)), "29-03-2026, 01:30");
        assert_eq!(fmt("nl_NL", &after, Some(&short)), "29-03-2026, 03:30");
        assert_eq!(fmt("en_US", &after, None), "Mar 29, 2026, 3:30\u{202f}AM");
        let time = Format::Time { length: None };
        assert_eq!(fmt("de_DE", &after, Some(&time)), "03:30");
    }

    #[test]
    fn booleans_need_their_labels() {
        let labels = Format::Boolean {
            yes: "Ja".to_owned(),
            no: "Nee".to_owned(),
        };
        assert_eq!(fmt("nl_NL", &Member::Boolean { value: true }, Some(&labels)), "Ja");
        assert_eq!(fmt("nl_NL", &Member::Boolean { value: false }, Some(&labels)), "Nee");
        assert_eq!(
            Formatter::new("nl_NL").value(&Member::Boolean { value: true }, None),
            Err(Unformattable)
        );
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
