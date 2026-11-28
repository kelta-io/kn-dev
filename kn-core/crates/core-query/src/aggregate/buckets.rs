//! Time buckets on `_aggregate` (kn-dev spec p2/43 R1–R8): the units, the calendar of a zone
//! and a week start, and the buckets that overlap a request's bounds.
//!
//! The buckets are decided here, once, and only binned in SQL (`width_bucket` over their
//! starts), so DST, the week start and the fill (R5) have one definition. The date range input's
//! calendar presets (`@kn/blocks` `date-range/model.ts`) run the same vectors against
//! [`floor`] and [`next`] (`tests::matches_date_range_vectors`).
//!
//! - A bucket is the interval from the local start of its unit in the zone to the local start of
//!   the next one (R2). A local start that does not exist (a DST gap) is the first instant after
//!   it; a repeated one (a fold) is its first occurrence.
//! - `minute` and `hour` are absolute: the instant less its local minutes and seconds, so a day
//!   with a DST switch has 23 or 25 hour buckets.
//! - A week starts on `week_start` (ISO weekday, 1 = Monday); quarters start in January, April,
//!   July and October.

use jiff::civil::{Date, DateTime};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Timestamp, ToSpan as _};

/// A calendar unit of `timeBucket` (R1), in ladder order (R6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    /// `minute`.
    Minute,
    /// `hour`.
    Hour,
    /// `day`.
    Day,
    /// `week`.
    Week,
    /// `month`.
    Month,
    /// `quarter`.
    Quarter,
    /// `year`.
    Year,
}

impl Unit {
    /// The ladder `auto` climbs (R6).
    pub const LADDER: [Unit; 7] = [
        Unit::Minute,
        Unit::Hour,
        Unit::Day,
        Unit::Week,
        Unit::Month,
        Unit::Quarter,
        Unit::Year,
    ];

    /// The parameter value.
    pub fn name(self) -> &'static str {
        match self {
            Unit::Minute => "minute",
            Unit::Hour => "hour",
            Unit::Day => "day",
            Unit::Week => "week",
            Unit::Month => "month",
            Unit::Quarter => "quarter",
            Unit::Year => "year",
        }
    }

    /// The unit a parameter value names.
    pub fn parse(value: &str) -> Option<Unit> {
        Unit::LADDER.into_iter().find(|unit| unit.name() == value)
    }

    /// Whether the unit applies to a `DATE` (no time of day).
    pub fn applies_to_date(self) -> bool {
        !matches!(self, Unit::Minute | Unit::Hour)
    }
}

/// The start of the calendar unit holding `date` (day and coarser units).
pub fn floor_date(date: Date, unit: Unit, week_start: i8) -> Date {
    match unit {
        Unit::Minute | Unit::Hour | Unit::Day => date,
        Unit::Week => {
            let back = (date.weekday().to_monday_one_offset() - week_start).rem_euclid(7);
            date.saturating_sub(i64::from(back).days())
        }
        Unit::Month => date.first_of_month(),
        Unit::Quarter => {
            let month = (date.month() - 1) / 3 * 3 + 1;
            Date::new(date.year(), month, 1).unwrap_or(date)
        }
        Unit::Year => Date::new(date.year(), 1, 1).unwrap_or(date),
    }
}

/// The start of the unit after the one that starts on `date` (day and coarser units).
pub fn next_date(date: Date, unit: Unit) -> Date {
    match unit {
        Unit::Minute | Unit::Hour | Unit::Day => date.saturating_add(1.day()),
        Unit::Week => date.saturating_add(7.days()),
        Unit::Month => date.saturating_add(1.month()),
        Unit::Quarter => date.saturating_add(3.months()),
        Unit::Year => date.saturating_add(1.year()),
    }
}

/// `date` moved `units` whole units (negative is back), by calendar arithmetic, the day of month
/// clamped (R28).
pub fn shift_date(date: Date, unit: Unit, units: i64) -> Date {
    match unit {
        Unit::Minute | Unit::Hour | Unit::Day => date.saturating_add(units.days()),
        Unit::Week => date.saturating_add((units * 7).days()),
        Unit::Month => date.saturating_add(units.months()),
        Unit::Quarter => date.saturating_add((units * 3).months()),
        Unit::Year => date.saturating_add(units.years()),
    }
}

/// The instant of a local date-time in `zone` (R2): a gap is the first instant after it, a fold
/// its first occurrence.
pub fn instant_of(zone: &TimeZone, local: DateTime) -> Timestamp {
    match zone.to_ambiguous_timestamp(local).offset() {
        AmbiguousOffset::Unambiguous { offset } | AmbiguousOffset::Fold { before: offset, .. } => {
            offset.to_timestamp(local).unwrap_or(Timestamp::MAX)
        }
        AmbiguousOffset::Gap { after, .. } => {
            let earlier = after.to_timestamp(local).unwrap_or(Timestamp::MAX);
            zone.following(earlier)
                .next()
                .map_or(earlier, |transition| transition.timestamp())
        }
    }
}

/// The start of the bucket holding `instant` in `zone`.
pub fn floor(instant: Timestamp, unit: Unit, zone: &TimeZone, week_start: i8) -> Timestamp {
    let local = zone.to_datetime(instant);
    match unit {
        Unit::Minute | Unit::Hour => {
            let mut seconds = i64::from(local.second());
            if unit == Unit::Hour {
                seconds += i64::from(local.minute()) * 60;
            }
            instant
                .saturating_sub(seconds.seconds())
                .and_then(|t| t.saturating_sub(i64::from(local.subsec_nanosecond()).nanoseconds()))
                .unwrap_or(instant)
        }
        _ => instant_of(
            zone,
            floor_date(local.date(), unit, week_start).to_datetime(jiff::civil::Time::midnight()),
        ),
    }
}

/// The start of the bucket after the one that starts at `start`.
pub fn next(start: Timestamp, unit: Unit, zone: &TimeZone, week_start: i8) -> Timestamp {
    match unit {
        Unit::Minute => floor(
            start.saturating_add(1.minute()).unwrap_or(Timestamp::MAX),
            unit,
            zone,
            week_start,
        ),
        Unit::Hour => floor(
            start.saturating_add(1.hour()).unwrap_or(Timestamp::MAX),
            unit,
            zone,
            week_start,
        ),
        _ => {
            let date = floor_date(zone.to_datetime(start).date(), unit, week_start);
            instant_of(zone, next_date(date, unit).to_datetime(jiff::civil::Time::midnight()))
        }
    }
}

/// A bound of the bucketed field: an instant (`DATETIME`) or a date (`DATE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Point {
    /// A `DATETIME` value.
    Instant(Timestamp),
    /// A `DATE` value.
    Date(Date),
}

impl Point {
    /// The value as the field's record values render it: RFC 3339 UTC, or `YYYY-MM-DD`.
    pub fn text(self) -> String {
        match self {
            Point::Instant(t) => t.to_string(),
            Point::Date(d) => d.to_string(),
        }
    }
}

/// The bounds of the bucketed field (R3): the lower one inclusive or not, the upper one
/// exclusive or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// `gte` or `gt`.
    pub lower: Point,
    /// `lt` (`false`) or `lte` (`true`).
    pub upper: Point,
    /// Whether the upper bound is `lte`.
    pub upper_inclusive: bool,
}

/// The calendar buckets are read in.
#[derive(Clone, Debug)]
pub struct Calendar {
    /// The zone (`UTC` for a `DATE`, which has none).
    pub zone: TimeZone,
    /// `calendar.week-start`, 1–7.
    pub week_start: i8,
}

/// The buckets that overlap `bounds`, as their starts plus the end of the last one (`n + 1`
/// thresholds); `None` when there are more than `max`.
pub fn thresholds(bounds: &Bounds, unit: Unit, calendar: &Calendar, max: u64) -> Option<Vec<Point>> {
    let past = |start: Point| {
        if bounds.upper_inclusive {
            start > bounds.upper
        } else {
            start >= bounds.upper
        }
    };
    let step = |point: Point| match point {
        Point::Instant(t) => Point::Instant(next(t, unit, &calendar.zone, calendar.week_start)),
        Point::Date(d) => Point::Date(next_date(floor_date(d, unit, calendar.week_start), unit)),
    };
    let mut start = match bounds.lower {
        Point::Instant(t) => Point::Instant(floor(t, unit, &calendar.zone, calendar.week_start)),
        Point::Date(d) => Point::Date(floor_date(d, unit, calendar.week_start)),
    };
    let mut out = Vec::new();
    while !past(start) {
        if out.len() as u64 >= max {
            return None;
        }
        out.push(start);
        let after = step(start);
        if after <= start {
            break;
        }
        start = after;
    }
    out.push(start);
    Some(out)
}

/// The number of buckets over `bounds`, counted up to `cap + 1`.
pub fn count(bounds: &Bounds, unit: Unit, calendar: &Calendar, cap: u64) -> u64 {
    thresholds(bounds, unit, calendar, cap).map_or(cap + 1, |t| t.len() as u64 - 1)
}

/// `auto` (R6): the smallest unit of the ladder with at most `max` buckets over `bounds`
/// (`minute` and `hour` only for a `DATETIME`); `year` when none has.
pub fn auto(bounds: &Bounds, calendar: &Calendar, max: u64) -> Unit {
    let dated = matches!(bounds.lower, Point::Date(_));
    Unit::LADDER
        .into_iter()
        .filter(|unit| !dated || unit.applies_to_date())
        .find(|unit| count(bounds, *unit, calendar, max) <= max)
        .unwrap_or(Unit::Year)
}

#[cfg(test)]
mod tests;
