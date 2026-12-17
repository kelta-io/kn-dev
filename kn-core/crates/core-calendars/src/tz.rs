//! Dates and instants in a calendar's zone (spec p10/20 R12, R13).
//!
//! A cutoff's local time is a wall-clock time in the calendar's zone on the cutoff date. A local
//! time a DST change **skips** resolves to the first instant after the gap; one it **repeats**
//! resolves to its first occurrence. (A scheduled job may miss a run in a gap, spec p3/01 C5; a
//! cutoff must still exist.)

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};

use crate::CalendarError;

/// Checks an IANA zone name.
pub fn zone(name: &str) -> Option<TimeZone> {
    if name == "UTC" {
        return Some(TimeZone::UTC);
    }
    let (canonical, bytes) = jiff_tzdb::get(name)?;
    TimeZone::tzif(canonical, bytes).ok()
}

/// The instant of wall-clock `time` on `date` in `zone` (R13).
pub fn instant(zone: &TimeZone, date: Date, time: Time) -> Timestamp {
    let civil = date.to_datetime(time);
    let ambiguous = zone.to_ambiguous_timestamp(civil);
    match ambiguous.offset() {
        AmbiguousOffset::Unambiguous { .. } => ambiguous.earlier().unwrap_or(Timestamp::UNIX_EPOCH),
        // A repeated local time: its first occurrence.
        AmbiguousOffset::Fold { .. } => ambiguous.earlier().unwrap_or(Timestamp::UNIX_EPOCH),
        // A skipped local time: the first instant after the gap. Read with the offset that holds
        // after the change, the time falls before the change; the next transition is the gap's end.
        AmbiguousOffset::Gap { after, .. } => {
            let before_change = after.to_timestamp(civil).unwrap_or(Timestamp::UNIX_EPOCH);
            zone.following(before_change)
                .next()
                .map(|transition| transition.timestamp())
                .unwrap_or_else(|| ambiguous.later().unwrap_or(before_change))
        }
    }
}

/// The civil date of `at` in `zone`.
pub fn date_of(zone: &TimeZone, at: Timestamp) -> Date {
    at.to_zoned(zone.clone()).date()
}

/// RFC 3339 `at` with an offset (R12): `Z` or `±hh:mm`, never a bare local time.
///
/// # Errors
/// `400` on `field` when `text` is no RFC 3339 instant with an offset.
pub fn parse_instant(field: &'static str, text: &str) -> Result<Timestamp, CalendarError> {
    let has_offset = text.ends_with('Z')
        || text.ends_with('z')
        || text
            .rfind(['+', '-'])
            .is_some_and(|at| at > 10 && text[at + 1..].bytes().all(|b| b.is_ascii_digit() || b == b':'));
    if !has_offset || !text.contains('T') && !text.contains('t') {
        return Err(CalendarError::argument(
            field,
            "format",
            "an instant is RFC 3339 with an offset, such as 2026-03-27T17:00:00Z",
        ));
    }
    text.parse::<Timestamp>().map_err(|_| {
        CalendarError::argument(
            field,
            "format",
            "an instant is RFC 3339 with an offset, such as 2026-03-27T17:00:00Z",
        )
    })
}

/// `{instant, utc}` of `at` (R12): RFC 3339 in `zone`'s offset at that moment, and in UTC.
pub fn both(zone: &TimeZone, at: Timestamp) -> (String, String) {
    let local = at.to_zoned(zone.clone()).strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
    let utc = at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    (local, utc)
}

/// A `HH:MM[:SS]` wall-clock time.
pub fn parse_time(text: &str) -> Option<Time> {
    let mut parts = text.split(':');
    let hour: i8 = parts.next()?.parse().ok()?;
    let minute: i8 = parts.next()?.parse().ok()?;
    let second: i8 = parts.next().map_or(Some(0), |s| s.parse().ok())?;
    if parts.next().is_some() || text.len() > 8 || text.len() < 5 {
        return None;
    }
    Time::new(hour, minute, second, 0).ok()
}

/// A wall-clock time as stored: `HH:MM:SS`.
pub fn format_time(time: Time) -> String {
    format!("{:02}:{:02}:{:02}", time.hour(), time.minute(), time.second())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(zone: &str, date: &str, time: &str) -> String {
        let zone = super::zone(zone).expect("zone");
        let ts = instant(&zone, date.parse().expect("date"), parse_time(time).expect("time"));
        let (local, utc) = both(&zone, ts);
        format!("{local} = {utc}")
    }

    /// Spec p10/20 R13: a skipped local time resolves to the first instant after the gap, a
    /// repeated one to its first occurrence, on both zones' spring and autumn days.
    #[test]
    fn gap_and_overlap() {
        // New York: 2026-03-08 02:00 -> 03:00, 2026-11-01 02:00 -> 01:00.
        assert_eq!(
            at("America/New_York", "2026-03-08", "02:30"),
            "2026-03-08T03:00:00-04:00 = 2026-03-08T07:00:00Z"
        );
        assert_eq!(
            at("America/New_York", "2026-03-08", "03:30"),
            "2026-03-08T03:30:00-04:00 = 2026-03-08T07:30:00Z"
        );
        assert_eq!(
            at("America/New_York", "2026-03-08", "01:59:59"),
            "2026-03-08T01:59:59-05:00 = 2026-03-08T06:59:59Z"
        );
        assert_eq!(
            at("America/New_York", "2026-11-01", "01:30"),
            "2026-11-01T01:30:00-04:00 = 2026-11-01T05:30:00Z"
        );
        assert_eq!(
            at("America/New_York", "2026-11-01", "02:30"),
            "2026-11-01T02:30:00-05:00 = 2026-11-01T07:30:00Z"
        );
        // Amsterdam: 2026-03-29 02:00 -> 03:00, 2026-10-25 03:00 -> 02:00.
        assert_eq!(
            at("Europe/Amsterdam", "2026-03-29", "02:30"),
            "2026-03-29T03:00:00+02:00 = 2026-03-29T01:00:00Z"
        );
        assert_eq!(
            at("Europe/Amsterdam", "2026-10-25", "02:30"),
            "2026-10-25T02:30:00+02:00 = 2026-10-25T00:30:00Z"
        );
        assert_eq!(
            at("Europe/Amsterdam", "2026-10-25", "23:59:59"),
            "2026-10-25T23:59:59+01:00 = 2026-10-25T22:59:59Z"
        );
        assert_eq!(
            at("UTC", "2026-06-01", "23:59:59"),
            "2026-06-01T23:59:59+00:00 = 2026-06-01T23:59:59Z"
        );
    }

    /// Spec p10/20 R12: an instant is read as a date in the calendar's zone.
    #[test]
    fn instant_to_date_in_the_calendars_zone() {
        let ts = parse_instant("at", "2026-03-27T23:30:00Z").expect("instant");
        assert_eq!(date_of(&zone("UTC").expect("utc"), ts).to_string(), "2026-03-27");
        assert_eq!(
            date_of(&zone("Europe/Amsterdam").expect("zone"), ts).to_string(),
            "2026-03-28"
        );
        assert_eq!(
            date_of(&zone("America/New_York").expect("zone"), ts).to_string(),
            "2026-03-27"
        );
        let offset = parse_instant("at", "2026-03-27T23:30:00-07:00").expect("offset");
        assert_eq!(offset.to_string(), "2026-03-28T06:30:00Z");
    }

    /// Spec p10/20 R12: an instant without an offset is refused.
    #[test]
    fn instant_without_offset_is_refused() {
        for bad in [
            "2026-03-27T23:30:00",
            "2026-03-27",
            "tomorrow",
            "2026-03-27 23:30:00",
            "",
        ] {
            assert!(parse_instant("at", bad).is_err(), "{bad}");
        }
        assert!(zone("Not/AZone").is_none());
    }

    #[test]
    fn times_parse() {
        assert_eq!(format_time(parse_time("09:05").expect("time")), "09:05:00");
        assert_eq!(format_time(parse_time("23:59:59").expect("time")), "23:59:59");
        assert!(parse_time("24:00").is_none());
        assert!(parse_time("9").is_none());
        assert!(parse_time("09:00:00:00").is_none());
    }
}
