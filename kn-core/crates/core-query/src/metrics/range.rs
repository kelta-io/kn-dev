//! A metric query's range (kn-dev spec p8/09 R10, R11): the date range presets of kn-protocol
//! `ui/date-range-presets.json` resolved by p2/43 R30's rules, a hand-set range, and the two
//! comparisons. The calendar presets reuse `_aggregate`'s bucket boundaries
//! ([`crate::aggregate::buckets`]), so "this month" and a month bucket share one definition, and
//! `metrics::tests::presets_match_date_range_vectors` runs the p2/43 vectors through
//! [`resolve_preset`] and [`resolve_custom`].
//!
//! Every `to` is exclusive. A `DATETIME` range is RFC 3339 UTC instants, second precision; a
//! `DATE` range is local dates in the zone, a `to` that is not a local midnight rounding up to the
//! next date.

use std::sync::LazyLock;

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan as _};
use serde_json::Value;

use crate::aggregate::buckets::{self, Unit};

/// The seeded catalog (p2/43 R29), read in place from kn-protocol through the link
/// `date-range-presets.json`.
static PRESETS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/date-range-presets.json"
    )))
    .ok()
    .and_then(|catalog| catalog.get("presets").and_then(Value::as_array).cloned())
    .unwrap_or_default()
});

/// The preset of the catalog with key `key`.
pub fn preset(key: &str) -> Option<&'static Value> {
    PRESETS
        .iter()
        .find(|preset| preset.get("key").and_then(Value::as_str) == Some(key))
}

/// One `[from, to)` range, as the filters of the time field read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The inclusive start.
    pub from: String,
    /// The exclusive end.
    pub to: String,
}

/// An instant range before it is written for the field's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Instants {
    from: Timestamp,
    to: Timestamp,
}

/// `PnW`, `PnD`, `PTnH`, `PTnM`, `PTnS` and their combinations, days as 24 hours (R29).
fn duration(text: &str) -> Option<SignedDuration> {
    let rest = text.strip_prefix('P')?;
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut seconds: i64 = 0;
    let mut read = |part: &str, units: &[(char, i64)]| -> Option<()> {
        let mut number = String::new();
        let mut seen = false;
        for c in part.chars() {
            if c.is_ascii_digit() {
                number.push(c);
                continue;
            }
            let (_, factor) = units.iter().find(|(unit, _)| *unit == c)?;
            let n: i64 = number.parse().ok()?;
            seconds = seconds.checked_add(n.checked_mul(*factor)?)?;
            number.clear();
            seen = true;
        }
        (number.is_empty() && (seen || part.is_empty())).then_some(())
    };
    read(date, &[('W', 7 * 86_400), ('D', 86_400)])?;
    if let Some(time) = time {
        if time.is_empty() {
            return None;
        }
        read(time, &[('H', 3600), ('M', 60), ('S', 1)])?;
    }
    (seconds > 0).then(|| SignedDuration::from_secs(seconds))
}

fn midnight(zone: &TimeZone, date: Date) -> Timestamp {
    buckets::instant_of(zone, date.to_datetime(Time::midnight()))
}

/// The local date of `instant`; with `round_up`, the next date unless it is a local midnight.
fn local_date(instant: Timestamp, zone: &TimeZone, round_up: bool) -> Date {
    let date = zone.to_datetime(instant).date();
    if round_up && midnight(zone, date) != instant {
        return date.saturating_add(1.day());
    }
    date
}

fn written(range: Instants, zone: &TimeZone, date: bool) -> Window {
    if date {
        Window {
            from: local_date(range.from, zone, false).to_string(),
            to: local_date(range.to, zone, true).to_string(),
        }
    } else {
        Window {
            from: range.from.to_string(),
            to: range.to.to_string(),
        }
    }
}

/// The range a preset stands for at `now` in `zone`, with its previous range (p2/43 R28, R30):
/// `(current, previous)`. `None` for an unknown key or a week start outside 1–7.
pub fn resolve_preset(
    key: &str,
    now: Timestamp,
    zone: &TimeZone,
    week_start: i8,
    date: bool,
) -> Option<(Window, Window)> {
    if !(1..=7).contains(&week_start) {
        return None;
    }
    let preset = preset(key)?;
    let now = Timestamp::from_second(now.as_second()).ok()?;
    let (current, previous) = if let Some(unit) = preset.get("calendar").and_then(Value::as_str) {
        // Kn-dev spec p11/01 R18: a half year is two quarters. It is a preset's unit only, never a
        // bucket's.
        let half = unit == "half";
        let (unit, size) = if half {
            (Unit::Quarter, 2)
        } else {
            (Unit::parse(unit)?, 1)
        };
        let offset = preset.get("offset").and_then(Value::as_i64)?;
        if offset > 0 {
            return None;
        }
        let to_date = preset.get("toDate") == Some(&Value::Bool(true));
        let start = buckets::floor(now, unit, zone, week_start);
        let mut local = zone.to_datetime(start).date();
        if half {
            local = Date::new(local.year(), if local.month() < 7 { 1 } else { 7 }, 1).ok()?;
        }
        let from = midnight(zone, buckets::shift_date(local, unit, offset * size));
        let previous_from = midnight(zone, buckets::shift_date(local, unit, (offset - 1) * size));
        let to = if to_date {
            now
        } else if half {
            midnight(zone, buckets::shift_date(local, unit, (offset + 1) * size))
        } else {
            buckets::next(from, unit, zone, week_start)
        };
        let previous_to = if to_date {
            let local_now = zone.to_datetime(now);
            buckets::instant_of(
                zone,
                buckets::shift_date(local_now.date(), unit, -size).to_datetime(local_now.time()),
            )
        } else {
            from
        };
        (
            Instants { from, to },
            Instants {
                from: previous_from,
                to: previous_to,
            },
        )
    } else {
        let length = duration(preset.get("rolling").and_then(Value::as_str)?)?;
        let from = now.checked_sub(length).ok()?;
        (
            Instants { from, to: now },
            Instants {
                from: from.checked_sub(length).ok()?,
                to: from,
            },
        )
    };
    Some((written(current, zone, date), written(previous, zone, date)))
}

/// A hand-set range and the one of the same length before it (p2/43 R28): instants for a
/// `DATETIME` field, dates for a `DATE` one. `None` when a bound does not parse or `from` is not
/// before `to`.
pub fn resolve_custom(from: &str, to: &str, date: bool) -> Option<(Window, Window)> {
    if date {
        let (start, end) = (from.parse::<Date>().ok()?, to.parse::<Date>().ok()?);
        if start >= end {
            return None;
        }
        let days = start.until(end).ok()?.get_days();
        let previous = start.checked_sub(i64::from(days).days()).ok()?;
        return Some((
            Window {
                from: start.to_string(),
                to: end.to_string(),
            },
            Window {
                from: previous.to_string(),
                to: start.to_string(),
            },
        ));
    }
    let (start, end) = (from.parse::<Timestamp>().ok()?, to.parse::<Timestamp>().ok()?);
    if start >= end {
        return None;
    }
    let length = start.duration_until(end);
    let previous = start.checked_sub(length).ok()?;
    Some((
        Window {
            from: start.to_string(),
            to: end.to_string(),
        },
        Window {
            from: previous.to_string(),
            to: start.to_string(),
        },
    ))
}

/// `compareTo=previous-year` (R11): `window` moved back one calendar year in `zone`, the day of
/// month clamped (29 February is 28 February).
pub fn previous_year(window: &Window, zone: &TimeZone, date: bool) -> Option<Window> {
    let back = |text: &str| -> Option<String> {
        if date {
            let day = text.parse::<Date>().ok()?;
            return Some(day.checked_sub(1.year()).ok()?.to_string());
        }
        let local = zone.to_datetime(text.parse::<Timestamp>().ok()?);
        let earlier = local.checked_sub(1.year()).ok()?;
        Some(buckets::instant_of(zone, earlier).to_string())
    };
    Some(Window {
        from: back(&window.from)?,
        to: back(&window.to)?,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn durations_read_days_as_24_hours() {
        assert_eq!(duration("PT1H"), Some(SignedDuration::from_hours(1)));
        assert_eq!(duration("P7D"), Some(SignedDuration::from_hours(168)));
        assert_eq!(duration("P1DT2H"), Some(SignedDuration::from_hours(26)));
        assert_eq!(duration("P"), None);
        assert_eq!(duration("PT"), None);
        assert_eq!(duration("P1X"), None);
    }

    #[test]
    fn every_preset_resolves() {
        let now: Timestamp = "2026-03-10T12:00:00Z".parse().unwrap();
        for preset in PRESETS.iter() {
            let key = preset["key"].as_str().unwrap();
            assert!(resolve_preset(key, now, &TimeZone::UTC, 1, false).is_some(), "{key}");
        }
        assert!(PRESETS.len() >= 10);
        assert!(resolve_preset("nope", now, &TimeZone::UTC, 1, false).is_none());
    }
}
