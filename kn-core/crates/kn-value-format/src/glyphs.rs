//! The [`Locale`] on ICU4X's compiled CLDR data (kn-dev spec p11/05 R4; spec p8/45 R19), so a
//! number, a date or a plural reads on paper as on the page.
//!
//! ICU4X has no single formatter for every form of `value-format.v1`. Each form is therefore drawn
//! in two parts: the digits, by the decimal formatter, and what stands around them (a sign, a
//! currency, a percent sign, a unit), taken from a sample ICU4X draws. What it cannot draw in a
//! language is drawn in full, and is never left out; `tests::EXCEPTIONS` lists those forms.

use std::str::FromStr;

use fixed_decimal::{Sign, SignedRoundingMode, UnsignedRoundingMode};
use icu::datetime::DateTimeFormatter;
use icu::datetime::fieldsets::{E, M, MD, MDT, T, Y, YM, YMD, YMDE, YMDET, YMDT};
use icu::datetime::input::{Date, DateTime, Time};
use icu::datetime::options::TimePrecision;
use icu::decimal::input::Decimal;
use icu::decimal::options::{CompactDecimalFormatterOptions, DecimalFormatterOptions, GroupingStrategy};
use icu::decimal::{CompactDecimalFormatter, DecimalFormatter};
use icu::plurals::{PluralCategory, PluralOperands, PluralRules, PluralRulesOptions};
use icu_experimental::dimension::currency::CurrencyType;
use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
use icu_experimental::dimension::currency::options::{CurrencyFormatterOptions, CurrencyUsage};
use icu_experimental::dimension::percent::formatter::PercentFormatter;
use icu_experimental::dimension::units::categorized_formatter::CategorizedFormatter;
use icu_experimental::dimension::units::options::{UnitsFormatterOptions, Width};
use icu_experimental::measure::category::{Duration, Length, Mass, Volume};
use serde_json::Value;

use crate::format::Locale;
use crate::zone::{local, time_zone};

/// The texts of one language.
#[derive(Clone, Debug)]
pub struct Glyphs(icu::locale::Locale);

/// What stands around the digits of a number.
struct Around {
    before: String,
    after: String,
}

impl Around {
    /// The sample `text` without its digits.
    fn of(text: &str) -> Option<(Self, String)> {
        let from = text.find(char::is_numeric)?;
        let last = text.rfind(char::is_numeric)?;
        let to = last + text[last..].chars().next()?.len_utf8();
        let around = Self {
            before: text[..from].to_owned(),
            after: text[to..].to_owned(),
        };
        Some((around, text[from..to].to_owned()))
    }

    fn with(&self, digits: &str) -> String {
        format!("{}{digits}{}", self.before, self.after)
    }
}

fn is_minus(c: char) -> bool {
    matches!(c, '-' | '\u{2212}')
}

/// The symbol of a unit ICU4X gives no formatter for: the international one, in every language.
#[must_use]
pub fn symbol(unit: &str) -> &str {
    match unit {
        "acre" => "ac",
        "bit" => "bit",
        "byte" => "B",
        "celsius" => "°C",
        "centimeter" => "cm",
        "degree" => "°",
        "fahrenheit" => "°F",
        "fluid-ounce" => "fl oz",
        "foot" => "ft",
        "gallon" => "gal",
        "gigabit" => "Gb",
        "gigabyte" => "GB",
        "hectare" => "ha",
        "inch" => "in",
        "kilobit" => "kb",
        "kilobyte" => "kB",
        "kilometer" => "km",
        "megabit" => "Mb",
        "megabyte" => "MB",
        "mile" => "mi",
        "mile-scandinavian" => "smi",
        "milliliter" => "mL",
        "millimeter" => "mm",
        "ounce" => "oz",
        "percent" => "%",
        "petabyte" => "PB",
        "pound" => "lb",
        "stone" => "st",
        "terabit" => "Tb",
        "terabyte" => "TB",
        "yard" => "yd",
        other => other,
    }
}

impl Glyphs {
    /// The texts of `locale`, `en-US` or `en_US`; CLDR's root for one it does not know.
    #[must_use]
    pub fn new(locale: &str) -> Self {
        Self(icu::locale::Locale::from_str(&locale.replace('_', "-")).unwrap_or(icu::locale::Locale::UNKNOWN))
    }

    fn digits(&self, value: &Decimal, grouping: bool) -> Option<String> {
        let mut options = DecimalFormatterOptions::default();
        if !grouping {
            options.grouping_strategy = Some(GroupingStrategy::Never);
        }
        let formatter = DecimalFormatter::try_new((&self.0).into(), options).ok()?;
        Some(formatter.format(value).to_string())
    }

    /// `sample` as `spec`'s currency: in its usual form, or the compact one.
    fn money(&self, spec: &Value, sample: &Decimal, is_compact: bool) -> Option<String> {
        let code = CurrencyType::try_from_str(spec["currency"].as_str()?).ok()?;
        let prefs = (&self.0).into();
        let mut options = CurrencyFormatterOptions::default();
        if spec["accounting"] == true {
            options.usage = CurrencyUsage::Accounting;
        }
        let display = spec["currencyDisplay"].as_str();
        if is_compact {
            let formatter = match display {
                Some("narrowSymbol") => CurrencyFormatter::try_new_compact_symbol_narrow(prefs, code, options),
                Some("code" | "name") => CurrencyFormatter::try_new_compact_code(prefs, code, options),
                _ => CurrencyFormatter::try_new_compact_symbol(prefs, code, options),
            };
            return Some(formatter.ok()?.format_fixed_decimal(sample).to_string());
        }
        if display == Some("name") {
            let formatter = CurrencyFormatter::try_new_name(prefs, code).ok()?;
            return Some(formatter.format_fixed_decimal(sample).to_string());
        }
        let formatter = match display {
            Some("narrowSymbol") => CurrencyFormatter::try_new_symbol_narrow(prefs, code, options),
            Some("code") => CurrencyFormatter::try_new_code(prefs, code, options),
            _ => CurrencyFormatter::try_new_symbol(prefs, code, options),
        };
        Some(formatter.ok()?.format_fixed_decimal(sample).to_string())
    }

    fn percent(&self, sample: &Decimal) -> Option<String> {
        let formatter = PercentFormatter::try_new((&self.0).into(), Default::default()).ok()?;
        Some(formatter.format(sample).to_string())
    }

    fn unit(&self, spec: &Value, sample: &Decimal) -> Option<String> {
        let (prefs, width) = (
            (&self.0).into(),
            match spec["unitDisplay"].as_str() {
                Some("long") => Width::Long,
                Some("narrow") => Width::Narrow,
                _ => Width::Short,
            },
        );
        let options = UnitsFormatterOptions::from(width);
        // The core data holds every unit below. The constructor with every unit of a category would put
        // 0.8 MB more into the document renderer, for units no format has (kn-dev spec p8/45 S1).
        macro_rules! drawn {
            ($unit:expr) => {
                CategorizedFormatter::try_new_core(prefs, $unit, options)
                    .ok()
                    .map(|formatter| formatter.format_fixed_decimal(sample).to_string())
            };
        }
        let unit = spec["unit"].as_str()?;
        match unit {
            "meter" => drawn!(Length::meter()),
            "gram" => drawn!(Mass::gram()),
            "kilogram" => drawn!(Mass::kilogram()),
            "liter" => drawn!(Volume::liter()),
            "nanosecond" => drawn!(Duration::nanosecond()),
            "microsecond" => drawn!(Duration::microsecond()),
            "millisecond" => drawn!(Duration::millisecond()),
            "second" => drawn!(Duration::second()),
            "minute" => drawn!(Duration::minute()),
            "hour" => drawn!(Duration::hour()),
            "day" => drawn!(Duration::day()),
            "week" => drawn!(Duration::week()),
            "month" => drawn!(Duration::month()),
            "year" => drawn!(Duration::year()),
            _ => None,
        }
        .or_else(|| {
            let digits = self.digits(sample, true)?;
            // Joined as SI has it: a space that does not break, but for an angle.
            let space = if unit == "degree" { "" } else { "\u{a0}" };
            Some(format!("{digits}{space}{}", symbol(unit)))
        })
    }

    fn compact(&self, sample: &Decimal) -> Option<String> {
        let formatter =
            CompactDecimalFormatter::try_new_short((&self.0).into(), CompactDecimalFormatterOptions::default()).ok()?;
        Some(formatter.format(sample).to_string())
    }

    /// `spec`'s number with no sign of its own.
    fn sample(&self, spec: &Value, value: &Decimal, is_compact: bool) -> Option<String> {
        match spec["kind"].as_str()? {
            "percent" => self.percent(value),
            "currency" => self.money(spec, value, is_compact),
            "unit" => self.unit(spec, value),
            _ if is_compact => self.compact(value),
            _ => self.digits(value, true),
        }
    }

    fn number(&self, spec: &Value) -> Option<String> {
        let mut value = Decimal::from_str(spec["value"].as_str()?).ok()?;
        let digits = spec["digits"].as_i64().and_then(|d| i16::try_from(d).ok());
        let least = spec["minDigits"].as_i64().and_then(|d| i16::try_from(d).ok());
        let is_currency = spec["kind"] == "currency";
        if spec["kind"] == "percent" {
            value.multiply_pow10(2);
        }
        value.absolute.trim_end();
        value.absolute.trim_start();
        let sign = value.sign();
        value.set_sign(Sign::None);

        let is_compact = spec["notation"] == "compact";
        let (around, drawn) = if is_compact {
            self.shortened(spec, &value, digits)?
        } else {
            let sample = self.sample(spec, &value, false)?;
            let (around, drawn) = Around::of(&sample)?;
            let most = digits.or_else(|| (!is_currency).then_some(i16::MAX));
            let drawn = match most {
                // The currency's own digits, as ICU4X drew them.
                None if spec["grouping"] != false => drawn,
                None => {
                    let own = self.own_digits(spec)?;
                    round(&mut value, own);
                    value.absolute.pad_end(-own);
                    self.digits(&value, false)?
                }
                Some(most) => {
                    if most < i16::MAX {
                        round(&mut value, most);
                        if spec["style"] == "fixed" || (is_currency && least.is_none()) {
                            value.absolute.pad_end(-most);
                        }
                    }
                    if let Some(least) = least {
                        value.absolute.pad_end(-least);
                    }
                    self.digits(&value, spec["grouping"] != false)?
                }
            };
            (around, drawn)
        };
        Some(self.signed(spec, sign, value.absolute.is_zero(), &around, &drawn))
    }

    /// How many digits ICU4X gives a currency after its separator.
    #[must_use]
    pub fn own_digits(&self, spec: &Value) -> Option<i16> {
        // In ASCII digits, whatever the language has.
        let sample = Self::new("en").money(spec, &Decimal::from(1_u32), false)?;
        let (_, drawn) = Around::of(&sample)?;
        i16::try_from(drawn.split_once('.').map_or(0, |(_, part)| part.len())).ok()
    }

    /// The compact form of `value`, and with `digits` at most that many after the separator.
    fn shortened(&self, spec: &Value, value: &Decimal, digits: Option<i16>) -> Option<(Around, String)> {
        let (around, drawn) = Around::of(&self.sample(spec, value, true)?)?;
        let Some(digits) = digits else {
            return Some((around, drawn));
        };
        // How far the form moved the separator: by the figures left before it in the smallest
        // number of this length, which no rounding lengthens.
        let magnitude = value.absolute.nonzero_magnitude_start();
        let mut least = Decimal::from(1_u32);
        least.multiply_pow10(magnitude);
        let (around, drawn) = Around::of(&self.sample(spec, &least, true)?)?;
        let whole = i16::try_from(drawn.chars().filter(|c| c.is_numeric()).count()).ok()?;
        let moved = magnitude + 1 - whole;
        if moved < 1 {
            let mut value = value.clone();
            round(&mut value, digits);
            return Some((around, self.digits(&value, true)?));
        }
        let mut short = value.clone();
        short.multiply_pow10(-moved);
        round(&mut short, digits);
        // One that rounds up by a figure ("1,000K") is drawn in the next form.
        if short.absolute.nonzero_magnitude_start() >= whole {
            short.multiply_pow10(moved);
            return Around::of(&self.sample(spec, &short, true)?);
        }
        Some((around, self.digits(&short, true)?))
    }

    fn signed(&self, spec: &Value, sign: Sign, is_zero: bool, around: &Around, drawn: &str) -> String {
        let is_negative = sign == Sign::Negative;
        let shows = match spec["signDisplay"].as_str() {
            Some("always") => true,
            Some("exceptZero") => !is_zero,
            Some("negative") => is_negative && !is_zero,
            _ => is_negative,
        };
        if !shows {
            return around.with(drawn);
        }
        // Where the language puts a minus, from a sample with one.
        let mut asked = spec.clone();
        if !is_negative && let Some(asked) = asked.as_object_mut() {
            asked.remove("accounting");
        }
        let mut sample = Decimal::from(1_u32);
        sample.set_sign(Sign::Negative);
        let is_compact = spec["notation"] == "compact";
        let marked = self
            .sample(&asked, &sample, is_compact)
            .and_then(|sample| Around::of(&sample))
            .map(|(marked, _)| marked);
        let plain = Decimal::from(1_u32);
        let bare = self
            .sample(&asked, &plain, is_compact)
            .and_then(|sample| Around::of(&sample))
            .map(|(bare, _)| bare);
        // What the sample adds to the same one without a sign goes round this number's own text:
        // the unit, the currency and the compact form are this number's.
        let (before, after) = match (marked, bare) {
            (Some(marked), Some(bare)) => (
                added(&marked.before, &bare.before, &around.before),
                added(&marked.after, &bare.after, &around.after),
            ),
            _ => (format!("-{}", around.before), around.after.clone()),
        };
        let text = format!("{before}{drawn}{after}");
        if is_negative {
            return text;
        }
        text.chars().map(|c| if is_minus(c) { '+' } else { c }).collect()
    }

    fn day(&self, date: &Date<icu::calendar::Iso>, style: Option<&str>) -> Option<String> {
        let prefs = (&self.0).into();
        macro_rules! drawn {
            ($fields:expr) => {
                DateTimeFormatter::try_new(prefs, $fields)
                    .ok()?
                    .format(date)
                    .to_string()
            };
        }
        Some(match style {
            Some("short") => drawn!(YMD::short()),
            Some("long") => drawn!(YMD::long()),
            Some("full") => drawn!(YMDE::long()),
            Some("monthDay") => drawn!(MD::medium()),
            Some("monthYear") => drawn!(YM::long()),
            Some("month") => drawn!(M::long()),
            Some("year") => drawn!(Y::medium()),
            Some("weekday") => drawn!(E::medium()),
            _ => drawn!(YMD::medium()),
        })
    }

    fn instant(&self, spec: &Value) -> Option<String> {
        let text = spec["value"].as_str()?;
        let at = match spec["timeZone"].as_str() {
            Some(name) => text
                .parse::<jiff::Timestamp>()
                .ok()?
                .to_zoned(time_zone(name)?)
                .datetime(),
            None => local(text)?,
        };
        let part = |n: i8| u8::try_from(n).ok();
        let date = Date::try_new_iso(i32::from(at.year()), part(at.month())?, part(at.day())?).ok()?;
        let time = Time::try_new(part(at.hour())?, part(at.minute())?, part(at.second())?, 0).ok()?;
        let prefs = (&self.0).into();
        macro_rules! drawn {
            ($fields:expr, $input:expr) => {
                DateTimeFormatter::try_new(prefs, $fields.with_time_precision(TimePrecision::Minute))
                    .ok()
                    .map(|formatter| formatter.format($input).to_string())
            };
        }
        let both = DateTime { date, time };
        match (spec["style"].as_str(), spec["time"] == true) {
            (Some("time"), _) => drawn!(T::short(), &time),
            (None, _) => drawn!(YMDT::medium(), &both),
            (Some("short"), true) => drawn!(YMDT::short(), &both),
            (Some("long"), true) => drawn!(YMDT::long(), &both),
            (Some("full"), true) => drawn!(YMDET::long(), &both),
            (Some("monthDay"), true) => drawn!(MDT::medium(), &both),
            (style, _) => self.day(&date, style),
        }
    }
}

/// `own` with what `marked` has more than `bare`.
fn added(marked: &str, bare: &str, own: &str) -> String {
    match marked.find(bare) {
        Some(at) => format!("{}{own}{}", &marked[..at], &marked[at + bare.len()..]),
        None => marked.to_owned(),
    }
}

fn round(value: &mut Decimal, digits: i16) {
    value.round_with_mode(-digits, SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand));
    value.absolute.trim_end();
}

/// The day `text` names, `YYYY-MM-DD`.
fn day_of(text: &str) -> Option<Date<icu::calendar::Iso>> {
    let day: jiff::civil::Date = text.parse().ok()?;
    let part = |n: i8| u8::try_from(n).ok();
    Date::try_new_iso(i32::from(day.year()), part(day.month())?, part(day.day())?).ok()
}

impl Locale for Glyphs {
    fn format(&self, spec: &Value) -> String {
        let text = match spec["kind"].as_str() {
            Some("date") => spec["value"]
                .as_str()
                .and_then(day_of)
                .and_then(|date| self.day(&date, spec["style"].as_str())),
            Some("datetime") => self.instant(spec),
            _ => self.number(spec),
        };
        text.unwrap_or_else(|| spec["value"].as_str().unwrap_or_default().to_owned())
    }

    fn plural(&self, n: &str) -> String {
        let operands = Decimal::from_str(n).map_or_else(|_| PluralOperands::from(0_u32), |d| PluralOperands::from(&d));
        let category = PluralRules::try_new((&self.0).into(), PluralRulesOptions::default())
            .map_or(PluralCategory::Other, |rules| rules.category_for(operands));
        match category {
            PluralCategory::Zero => "zero",
            PluralCategory::One => "one",
            PluralCategory::Two => "two",
            PluralCategory::Few => "few",
            PluralCategory::Many => "many",
            PluralCategory::Other => "other",
        }
        .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Zone, format_value};

    const SPECS: &str = include_str!("../../../../kn-protocol/ui/conformance/format/specs.json");
    const VALUES: &str = include_str!("../../../../kn-protocol/ui/conformance/format/value.json");
    const VALUE_EXCEPTIONS: [(&str, &str, &str); 3] = [
        ("a unit, long", "en-US", "2.5 km"),
        ("a unit, long, German", "de-DE", "2,5 km"),
        ("a datetime, monthDay with its time", "de-DE", "29. März, 09:05"),
    ];

    /// The forms ICU4X cannot draw as the vectors have them, and what is drawn instead (R4). A
    /// plural is never one of them.
    const EXCEPTIONS: [(&str, &str, &str); 7] = [
        ("style monthDay with its time", "de-DE", "29. März, 09:05"),
        ("style time", "de-DE", "09:05"),
        ("a unit, long", "en-US", "2.5\u{a0}km"),
        ("a unit, long", "de-DE", "2,5\u{a0}km"),
        ("a unit, narrow", "en-US", "21\u{a0}°C"),
        ("a unit, narrow", "de-DE", "21\u{a0}°C"),
        ("a unit, by default short", "en-US", "1.5 l"),
    ];

    #[test]
    fn the_shared_format_vectors() {
        let vectors: Value = serde_json::from_str(SPECS).unwrap();
        let mut failed = Vec::new();
        for case in vectors["cases"].as_array().unwrap() {
            let (name, locale) = (case["name"].as_str().unwrap(), case["locale"].as_str().unwrap());
            let expected = EXCEPTIONS
                .iter()
                .find(|(at, of, _)| *at == name && *of == locale)
                .map_or_else(|| case["expected"].as_str().unwrap(), |(_, _, instead)| instead);
            // CLDR's narrow space before AM and PM, which the vectors write as a space.
            let got = Glyphs::new(locale).format(&case["spec"]).replace('\u{202f}', " ");
            if got != expected {
                failed.push(format!("{locale} {name}: {got:?}, not {expected:?}"));
            }
        }
        for case in vectors["plurals"].as_array().unwrap() {
            let (locale, n) = (case["locale"].as_str().unwrap(), case["n"].as_str().unwrap());
            let got = Glyphs::new(locale).plural(n);
            if case["expected"] != got {
                failed.push(format!("{locale} plural of {n}: {got}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// The same vectors the web and Apple read, from a value and its format to the text.
    #[test]
    fn the_shared_value_vectors() {
        let vectors: Value = serde_json::from_str(VALUES).unwrap();
        let mut failed = Vec::new();
        for case in vectors["cases"].as_array().unwrap() {
            let (name, locale) = (case["name"].as_str().unwrap(), case["locale"].as_str().unwrap());
            let expected = VALUE_EXCEPTIONS
                .iter()
                .find(|(at, of, _)| *at == name && *of == locale)
                .map_or_else(|| case["expected"].as_str().unwrap(), |(_, _, instead)| instead);
            let plain = |text: &str| text.replace(['\u{202f}', '\u{a0}'], " ");
            let zone = Zone::Named(case["timeZone"].as_str().unwrap());
            let format = Some(&case["format"]).filter(|format| !format.is_null());
            let got = plain(&format_value(&case["value"], format, zone, &Glyphs::new(locale)));
            if got != plain(expected) {
                failed.push(format!("{locale} {name}: {got:?}, not {expected:?}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    fn drawn(locale: &str, spec: Value) -> String {
        Glyphs::new(locale).format(&spec)
    }

    #[test]
    fn a_compact_number_that_rounds_up_takes_the_next_form() {
        let spec = |value: &str, digits: u8| serde_json::json!({"kind": "number", "value": value, "notation": "compact", "digits": digits});
        assert_eq!(drawn("en-US", spec("999999", 1)), "1M");
        assert_eq!(drawn("en-US", spec("12", 1)), "12");
        assert_eq!(drawn("en-US", spec("123456", 1)), "123.5K");
        assert_eq!(drawn("de-DE", spec("15300", 1)), "15.300");
    }

    #[test]
    fn a_sign_goes_where_the_language_has_it() {
        let money = |sign: &str, value: &str| {
            serde_json::json!({"kind": "currency", "value": value, "currency": "EUR", "digits": 2, "signDisplay": sign,
                "accounting": true})
        };
        assert_eq!(drawn("en-US", money("always", "12")), "+€12.00");
        assert_eq!(drawn("en-US", money("always", "-12")), "(€12.00)");
        assert_eq!(drawn("de-DE", money("exceptZero", "0")), "0,00\u{a0}€");
        let unit = serde_json::json!({"kind": "unit", "value": "-5", "unit": "kilometer", "digits": 1});
        assert_eq!(drawn("en-US", unit), "-5\u{a0}km");
        let compact = serde_json::json!({"kind": "currency", "value": "-1234567", "currency": "USD",
            "notation": "compact"});
        assert_eq!(drawn("en-US", compact), "-$1.2M");
    }

    /// Every unit of the contract is drawn with something beside its number.
    #[test]
    fn no_unit_is_left_out() {
        let units: Value = serde_json::from_str(include_str!("../../../../kn-protocol/ui/units.json")).unwrap();
        for unit in units["units"].as_array().unwrap() {
            for display in ["short", "narrow", "long"] {
                let text = drawn(
                    "en-US",
                    serde_json::json!({"kind": "unit", "value": "3", "unit": unit, "unitDisplay": display}),
                );
                assert!(text.starts_with('3') && text.len() > 1, "{unit} {display}: {text}");
            }
        }
    }

    #[test]
    fn what_cannot_be_read_is_shown_as_it_is() {
        assert_eq!(
            drawn("en-US", serde_json::json!({"kind": "number", "value": "n/a"})),
            "n/a"
        );
        assert_eq!(
            drawn("xx-Nope", serde_json::json!({"kind": "integer", "value": "1200"})).replace(',', ""),
            "1200"
        );
    }
}
