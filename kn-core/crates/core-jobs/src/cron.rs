//! Schedules (spec p3/01 C4, C5): a 5-field cron expression (minute, hour, day of month, month,
//! day of week) or one of the macros `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`, read
//! in an IANA time zone.
//!
//! Each field takes `*`, numbers, lists (`1,15`), ranges (`1-5`) and steps (`*/15`, `10-50/10`,
//! `5/15`); months and days take their English names (`JAN`, `MON`, case-insensitive). The day
//! of month also takes `L` (the month's last day); the day of week takes `0`–`7` (both `0` and
//! `7` are Sunday), `<day>L` (the month's last such day) and `<day>#<n>` (its n-th). When both
//! day fields are restricted a day matching either runs, as in every cron.
//!
//! Slots are local times of the zone: a local time a DST change skips does not run that day, and
//! a local time it repeats runs once, at its first instant.

use std::fmt;

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Timestamp, ToSpan as _};

/// How far ahead a schedule must fire at least once (`0 0 30 2 *` never does).
const HORIZON_YEARS: i16 = 10;

/// Why an expression or a zone is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronError(pub String);

impl fmt::Display for CronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CronError {}

/// A checked cron expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    /// The day of month is `L`: the month's last day (with any listed days).
    last_day: bool,
    months: u16,
    weekdays: u8,
    /// `<day>#<n>` items: (Sunday-zero weekday, n).
    nth: Vec<(u8, u8)>,
    /// `<day>L` items: Sunday-zero weekdays.
    last_weekday: Vec<u8>,
    day_restricted: bool,
    weekday_restricted: bool,
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

impl Cron {
    /// Parses `expression`; refuses one that never fires within ten years.
    pub fn parse(expression: &str) -> Result<Self, CronError> {
        let expression = expression.trim();
        let expanded = match expression.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" => "0 0 1 1 *",
            _ if expression.starts_with('@') => {
                return Err(CronError(format!("{expression} is not a cron macro")));
            }
            _ => expression,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields.as_slice() else {
            return Err(CronError(format!(
                "a cron expression has 5 fields (minute hour day-of-month month day-of-week), not {}",
                fields.len()
            )));
        };
        let minutes = bits(minute, 0, 59, &[], "minute")?;
        let hours = bits(hour, 0, 23, &[], "hour")?;
        let months = bits(month, 1, 12, &MONTHS, "month")?;
        let (days, last_day) = day_of_month(day)?;
        let (weekdays, nth, last_weekday) = day_of_week(weekday)?;
        let cron = Self {
            minutes,
            hours: u32::try_from(hours).unwrap_or(0),
            days: u32::try_from(days).unwrap_or(0),
            last_day,
            months: u16::try_from(months).unwrap_or(0),
            weekdays,
            nth,
            last_weekday,
            day_restricted: *day != "*",
            weekday_restricted: *weekday != "*",
        };
        let start = Timestamp::UNIX_EPOCH;
        if cron.first_day_after(start.to_zoned(TimeZone::UTC).date()).is_none() {
            return Err(CronError("the expression never fires".to_owned()));
        }
        Ok(cron)
    }

    /// The first slot strictly after `after`, read in `zone`; `None` when there is none within
    /// ten years.
    pub fn next_after(&self, after: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let local = after.to_zoned(zone.clone()).datetime();
        let mut date = local.date();
        let end = date.checked_add(HORIZON_YEARS.years()).ok()?;
        while date <= end {
            date = self.first_day_after(date)?;
            if date > end {
                return None;
            }
            for hour in 0..24_i8 {
                if self.hours & (1 << hour) == 0 {
                    continue;
                }
                for minute in 0..60_i8 {
                    if self.minutes & (1 << minute) == 0 {
                        continue;
                    }
                    let civil = DateTime::from_parts(date, Time::constant(hour, minute, 0, 0));
                    if civil < local.with().second(0).subsec_nanosecond(0).build().ok()? {
                        continue;
                    }
                    let ambiguous = zone.to_ambiguous_timestamp(civil);
                    if matches!(ambiguous.offset(), AmbiguousOffset::Gap { .. }) {
                        continue;
                    }
                    let Ok(instant) = ambiguous.earlier() else { continue };
                    if instant > after {
                        return Some(instant);
                    }
                }
            }
            date = date.tomorrow().ok()?;
        }
        None
    }

    /// The first day on or after `from` (within ten years) whose month and days match.
    fn first_day_after(&self, from: Date) -> Option<Date> {
        let end = from.checked_add(HORIZON_YEARS.years()).ok()?;
        let mut date = from;
        while date <= end {
            if self.months & (1 << date.month()) == 0 {
                date = date.first_of_month().checked_add(1.month()).ok()?;
                continue;
            }
            if self.day_matches(date) {
                return Some(date);
            }
            date = date.tomorrow().ok()?;
        }
        None
    }

    fn day_matches(&self, date: Date) -> bool {
        let by_day = self.days & (1 << date.day()) != 0 || (self.last_day && date.day() == date.days_in_month());
        let weekday = u8::try_from(date.weekday().to_sunday_zero_offset()).unwrap_or(0);
        let by_weekday = self.weekdays & (1 << weekday) != 0
            || self
                .nth
                .iter()
                .any(|&(day, n)| day == weekday && (date.day() - 1) / 7 + 1 == i8::try_from(n).unwrap_or(0))
            || self
                .last_weekday
                .iter()
                .any(|&day| day == weekday && date.day() + 7 > date.days_in_month());
        match (self.day_restricted, self.weekday_restricted) {
            (true, true) => by_day || by_weekday,
            (true, false) => by_day,
            (false, true) => by_weekday,
            (false, false) => true,
        }
    }
}

/// Checks an IANA zone name.
pub fn zone(name: &str) -> Result<TimeZone, CronError> {
    if name == "UTC" {
        return Ok(TimeZone::UTC);
    }
    let unknown = || CronError(format!("{name} is not an IANA time zone"));
    let (canonical, bytes) = jiff_tzdb::get(name).ok_or_else(unknown)?;
    TimeZone::tzif(canonical, bytes).map_err(|_| unknown())
}

fn number(text: &str, names: &[&str], field: &str) -> Result<u32, CronError> {
    if let Some(at) = names.iter().position(|n| n.eq_ignore_ascii_case(text)) {
        // Months are 1-based, days of week 0-based.
        let base = if names.len() == 12 { 1 } else { 0 };
        return Ok(u32::try_from(at).unwrap_or(0) + base);
    }
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) || text.len() > 2 {
        return Err(CronError(format!("{text} is not a {field}")));
    }
    text.parse().map_err(|_| CronError(format!("{text} is not a {field}")))
}

/// The bits of a numeric field: `*`, lists, ranges and steps within `low..=high`.
fn bits(text: &str, low: u32, high: u32, names: &[&str], field: &str) -> Result<u64, CronError> {
    let mut set = 0_u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step = number(step, &[], "step")?;
                if step == 0 {
                    return Err(CronError(format!("a {field} step is at least 1")));
                }
                (range, step)
            }
            None => (item, 1),
        };
        let (from, to) = if range == "*" {
            (low, high)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a, names, field)?, number(b, names, field)?)
        } else {
            let at = number(range, names, field)?;
            // `5/15` runs from 5 to the end.
            (at, if item.contains('/') { high } else { at })
        };
        if from < low || to > high || from > to {
            return Err(CronError(format!("{item} is outside the {field}s {low}-{high}")));
        }
        let mut at = from;
        while at <= to {
            set |= 1 << at;
            at += step;
        }
    }
    Ok(set)
}

fn day_of_month(text: &str) -> Result<(u64, bool), CronError> {
    let mut last = false;
    let mut rest = Vec::new();
    for item in text.split(',') {
        if item.eq_ignore_ascii_case("L") {
            last = true;
        } else {
            rest.push(item);
        }
    }
    let days = if rest.is_empty() {
        0
    } else {
        bits(&rest.join(","), 1, 31, &[], "day of month")?
    };
    Ok((days, last))
}

type Weekdays = (u8, Vec<(u8, u8)>, Vec<u8>);

fn day_of_week(text: &str) -> Result<Weekdays, CronError> {
    let mut set = 0_u8;
    let mut nth = Vec::new();
    let mut last = Vec::new();
    for item in text.split(',') {
        if let Some((day, n)) = item.split_once('#') {
            let day = sunday_zero(number(day, &WEEKDAYS, "day of week")?)?;
            let n = number(n, &[], "week of month")?;
            if !(1..=5).contains(&n) {
                return Err(CronError(format!("{item}: the week of month is 1-5")));
            }
            nth.push((day, u8::try_from(n).unwrap_or(1)));
        } else if let Some(day) = item.strip_suffix(['L', 'l']).filter(|d| !d.is_empty()) {
            last.push(sunday_zero(number(day, &WEEKDAYS, "day of week")?)?);
        } else {
            let bits = bits(item, 0, 7, &WEEKDAYS, "day of week")?;
            // 7 is Sunday too.
            set |= u8::try_from(bits & 0x7f).unwrap_or(0) | u8::from(bits & 0x80 != 0);
        }
    }
    Ok((set, nth, last))
}

fn sunday_zero(day: u32) -> Result<u8, CronError> {
    match day {
        0..=6 => Ok(u8::try_from(day).unwrap_or(0)),
        7 => Ok(0),
        _ => Err(CronError(format!("{day} is not a day of week"))),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn next(cron: &str, zone_name: &str, after: &str) -> String {
        let zone = zone(zone_name).unwrap();
        Cron::parse(cron)
            .unwrap()
            .next_after(at(after), &zone)
            .unwrap()
            .to_string()
    }

    /// Spec p3/01 C4: the accepted and refused expressions.
    #[test]
    fn grammar_vectors() {
        for good in [
            "* * * * *",
            "0 0 * * *",
            "*/15 * * * *",
            "0 9-17 * * MON-FRI",
            "30 9 1,15 * *",
            "0 0 L * *",
            "0 0 * * 5L",
            "0 0 * * FRI#3",
            "0 0 1 JAN *",
            "0 12 * * 7",
            "5/15 * * * *",
            "10-50/10 * * * *",
            "@hourly",
            "@daily",
            "@weekly",
            "@monthly",
            "@yearly",
            "0 0 29 2 *",
        ] {
            assert!(Cron::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "61 * * * *",
            "* * * *",
            "0 0 0 * * *",
            "every day",
            "",
            "* 24 * * *",
            "* * 0 * *",
            "* * 32 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "5-1 * * * *",
            "0 0 * * FRI#6",
            "@reboot",
            "@every 5m",
            "0 0 30 2 *",
            "a b c d e",
            "-1 * * * *",
            "1,,2 * * * *",
        ] {
            assert!(Cron::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slots_follow_each_field() {
        assert_eq!(next("* * * * *", "UTC", "2026-11-08T10:15:30Z"), "2026-11-08T10:16:00Z");
        assert_eq!(
            next("17 3 * * *", "UTC", "2026-11-08T03:17:00Z"),
            "2026-11-09T03:17:00Z"
        );
        assert_eq!(next("0 0 L * *", "UTC", "2026-02-10T00:00:00Z"), "2026-02-28T00:00:00Z");
        assert_eq!(
            next("0 0 * * 5L", "UTC", "2026-11-01T00:00:00Z"),
            "2026-11-27T00:00:00Z"
        );
        assert_eq!(
            next("0 0 * * FRI#1", "UTC", "2026-11-08T00:00:00Z"),
            "2026-12-04T00:00:00Z"
        );
        assert_eq!(next("@weekly", "UTC", "2026-11-08T00:00:00Z"), "2026-11-15T00:00:00Z");
        // Both day fields restricted: either matches (the 1st, or a Monday).
        assert_eq!(
            next("0 0 1 * MON", "UTC", "2026-11-08T00:00:00Z"),
            "2026-11-09T00:00:00Z"
        );
        assert_eq!(
            next("30 9 * * *", "Europe/Amsterdam", "2026-11-08T12:00:00Z"),
            "2026-11-09T08:30:00Z"
        );
        assert_eq!(
            next("0 0 29 2 *", "UTC", "2026-03-01T00:00:00Z"),
            "2028-02-29T00:00:00Z"
        );
    }

    /// Spec p3/01 C5: a skipped local time does not run that day; a repeated one runs once.
    #[test]
    fn dst_gap_skips_and_repeat_runs_once() {
        // New York springs forward at 2026-03-08 02:00 EST: 02:30 does not exist that day.
        assert_eq!(
            next("30 2 * * *", "America/New_York", "2026-03-07T08:00:00Z"),
            "2026-03-09T06:30:00Z"
        );
        // Amsterdam springs forward at 2026-03-29 02:00 CET.
        assert_eq!(
            next("30 2 * * *", "Europe/Amsterdam", "2026-03-28T02:00:00Z"),
            "2026-03-30T00:30:00Z"
        );
        // New York falls back at 2026-11-01 02:00 EDT: 01:30 happens twice; it runs at the first.
        let first = next("30 1 * * *", "America/New_York", "2026-11-01T04:00:00Z");
        assert_eq!(first, "2026-11-01T05:30:00Z");
        assert_eq!(
            next("30 1 * * *", "America/New_York", &first),
            "2026-11-02T06:30:00Z",
            "the repeat is not a second slot"
        );
        // Every-15-minute slots through the Amsterdam fall-back hour run once per local time.
        let zone = zone("Europe/Amsterdam").unwrap();
        let cron = Cron::parse("*/15 2 * * *").unwrap();
        let mut slots = Vec::new();
        let mut after = at("2026-10-24T23:59:00Z");
        while let Some(slot) = cron.next_after(after, &zone) {
            if slot > at("2026-10-25T03:00:00Z") {
                break;
            }
            slots.push(slot.to_string());
            after = slot;
        }
        assert_eq!(
            slots,
            [
                "2026-10-25T00:00:00Z",
                "2026-10-25T00:15:00Z",
                "2026-10-25T00:30:00Z",
                "2026-10-25T00:45:00Z"
            ]
        );
    }

    #[test]
    fn zones_are_iana_names() {
        assert!(zone("UTC").is_ok());
        assert!(zone("Europe/Amsterdam").is_ok());
        assert!(zone("Mars/Olympus_Mons").is_err());
        assert!(zone("").is_err());
    }
}
