//! The evaluation environment: the clock and the time zone are inputs, never ambient.
//!
//! Java's `TODAY()`/`NOW()` used the JVM default zone (the pod's, usually UTC); TS used the
//! browser's local zone for `TODAY()` and UTC for `NOW()`. So one formula gave different dates
//! on the server and in the UI around midnight. Here the caller passes `now` and `tz` (the
//! tenant's or the user's — a spec decision), and both sides compute the same answer.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::{Offset, TimeZone};

use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::Value;

#[derive(Debug, Clone)]
pub(crate) struct Env {
    pub(crate) now: Timestamp,
    pub(crate) tz: TimeZone,
    /// The host's currency exponents, code to exponent (spec p10/03 R21); `None` when it passed none.
    pub(crate) currencies: Option<std::sync::Arc<std::collections::BTreeMap<String, u8>>>,
    /// The host's `fx-rates` rows (R13) and the default source setting (R15).
    pub(crate) rates: std::sync::Arc<[crate::money::RateRow]>,
    pub(crate) default_source: Option<std::sync::Arc<str>>,
    /// The host that answers `LOOKUP` and `DECIDE` (kn-dev spec p10/05 C1); `None` on a pure surface.
    pub(crate) host: Option<std::sync::Arc<dyn crate::host::FormulaHost>>,
}

impl Env {
    /// A fixed instant in UTC (tests, and wasm before the host sets a clock).
    #[cfg(test)]
    pub(crate) fn epoch_utc() -> Env {
        Env {
            now: Timestamp::UNIX_EPOCH,
            tz: TimeZone::UTC,
            currencies: None,
            rates: std::sync::Arc::from(Vec::new()),
            default_source: None,
            host: None,
        }
    }

    pub(crate) fn from_millis(millis: i64, tz: &str) -> Result<Env> {
        let now = Timestamp::from_millisecond(millis)
            .map_err(|e| FormulaError::new(ErrorKind::InvalidDate, format!("Invalid clock: {e}")))?;
        Ok(Env {
            now,
            tz: time_zone(tz)?,
            currencies: None,
            rates: std::sync::Arc::from(Vec::new()),
            default_source: None,
            host: None,
        })
    }

    pub(crate) fn today(&self) -> Date {
        self.now.to_zoned(self.tz.clone()).date()
    }
}

/// `UTC`, a fixed offset (`+05:30`, `-08:00`), or an IANA name (needs a tzdb feature on wasm).
pub(crate) fn time_zone(name: &str) -> Result<TimeZone> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("utc") || name == "Z" {
        return Ok(TimeZone::UTC);
    }
    if let Some(off) = parse_fixed_offset(name) {
        return Ok(TimeZone::fixed(off));
    }
    let (canonical, bytes) =
        jiff_tzdb::get(name).ok_or_else(|| FormulaError::new(ErrorKind::InvalidDate, "Unknown time zone"))?;
    TimeZone::tzif(canonical, bytes).map_err(|_| FormulaError::new(ErrorKind::InvalidDate, "Invalid bundled time zone"))
}

fn parse_fixed_offset(s: &str) -> Option<Offset> {
    let b = s.as_bytes();
    if b.len() != 6 || !(b[0] == b'+' || b[0] == b'-') || b[3] != b':' {
        return None;
    }
    let digit = |i: usize| (b[i] as char).to_digit(10).map(|d| d as i32);
    let h = digit(1)? * 10 + digit(2)?;
    let m = digit(4)? * 10 + digit(5)?;
    if h > 23 || m > 59 {
        return None;
    }
    let secs = (h * 3600 + m * 60) * if b[0] == b'-' { -1 } else { 1 };
    Offset::from_seconds(secs).ok()
}

/// Strict `YYYY-MM-DD` with a real calendar date (`2026-02-30` is rejected; the TS reference
/// silently rolled it over to March 2nd).
pub(crate) fn parse_date_text(s: &str) -> Option<Date> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i32> {
        let mut n = 0i32;
        for &c in &b[r] {
            if !c.is_ascii_digit() {
                return None;
            }
            n = n * 10 + (c - b'0') as i32;
        }
        Some(n)
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    Date::new(y as i16, m as i8, d as i8).ok()
}

/// A timestamp string: RFC 3339 with an offset or `Z` (an instant), or a zone-less ISO
/// date-time / date read in the evaluation zone.
pub(crate) fn parse_timestamp_text(s: &str, tz: &TimeZone) -> Option<Timestamp> {
    if let Ok(ts) = s.parse::<Timestamp>() {
        return Some(ts);
    }
    if let Some(d) = parse_date_text(s) {
        return d.to_zoned(tz.clone()).ok().map(|z| z.timestamp());
    }
    if looks_like_iso_datetime(s)
        && let Ok(dt) = s.parse::<DateTime>()
    {
        return dt.to_zoned(tz.clone()).ok().map(|z| z.timestamp());
    }
    None
}

fn looks_like_iso_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 16
        && s.get(..10).and_then(parse_date_text).is_some()
        && (b[10] == b'T' || b[10] == b't' || b[10] == b' ')
}

/// The date a value denotes, for `DATEDIFF`. Text may be a date, a zone-less date-time (its
/// date part) or an instant (its date in the evaluation zone).
pub(crate) fn to_date(v: &Value, env: &Env) -> Result<Date> {
    match v {
        Value::Date(d) => Ok(*d),
        Value::DateTime(t) => Ok(t.to_zoned(env.tz.clone()).date()),
        Value::Text(s) => {
            if let Some(d) = parse_date_text(s) {
                return Ok(d);
            }
            if let Ok(ts) = s.parse::<Timestamp>() {
                return Ok(ts.to_zoned(env.tz.clone()).date());
            }
            if looks_like_iso_datetime(s)
                && let Ok(dt) = s.parse::<DateTime>()
            {
                return Ok(dt.date());
            }
            Err(cannot_date())
        }
        Value::Null => Err(cannot_date()),
        _ => Err(cannot_date()),
    }
}

/// The instant a value denotes, for comparing with a `DateTime`.
pub(crate) fn to_timestamp(v: &Value, env: &Env) -> Result<Timestamp> {
    match v {
        Value::DateTime(t) => Ok(*t),
        Value::Date(d) => d
            .to_zoned(env.tz.clone())
            .map(|z| z.timestamp())
            .map_err(|e| FormulaError::new(ErrorKind::InvalidDate, e.to_string())),
        Value::Text(s) => parse_timestamp_text(s, &env.tz).ok_or_else(cannot_date),
        Value::Null => Err(cannot_date()),
        _ => Err(cannot_date()),
    }
}

fn cannot_date() -> FormulaError {
    FormulaError::new(ErrorKind::InvalidDate, "Cannot convert value to date")
}

#[cfg(test)]
mod zone_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn time_zones_come_from_the_pinned_bundle() {
        assert!(jiff_tzdb::VERSION.is_some());
        let env = Env::from_millis(0, "America/New_York").unwrap();
        assert_eq!(env.today().to_string(), "1969-12-31");
        assert!(time_zone("Imaginary/Nowhere").is_err());
    }

    #[test]
    fn fixed_offsets_validate_each_component() {
        assert!(time_zone("+01:59").is_ok());
        assert!(time_zone("-23:59").is_ok());
        assert!(time_zone("+01:90").is_err());
        assert!(time_zone("+24:00").is_err());
    }
}
