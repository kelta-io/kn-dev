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
pub struct Env {
    pub now: Timestamp,
    pub tz: TimeZone,
}

impl Env {
    pub fn new(now: Timestamp, tz: TimeZone) -> Env {
        Env { now, tz }
    }

    /// The wall clock in UTC. Native only: on `wasm32-unknown-unknown` the host passes `now`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn system_utc() -> Env {
        Env {
            now: Timestamp::now(),
            tz: TimeZone::UTC,
        }
    }

    /// A fixed instant in UTC (tests, and wasm before the host sets a clock).
    pub fn epoch_utc() -> Env {
        Env {
            now: Timestamp::UNIX_EPOCH,
            tz: TimeZone::UTC,
        }
    }

    pub fn from_millis(millis: i64, tz: &str) -> Result<Env> {
        let now = Timestamp::from_millisecond(millis).map_err(|e| {
            FormulaError::new(ErrorKind::InvalidDate, format!("Invalid clock: {e}"))
        })?;
        Ok(Env {
            now,
            tz: time_zone(tz)?,
        })
    }

    pub fn today(&self) -> Date {
        self.now.to_zoned(self.tz.clone()).date()
    }
}

/// `UTC`, a fixed offset (`+05:30`, `-08:00`), or an IANA name (needs a tzdb feature on wasm).
pub fn time_zone(name: &str) -> Result<TimeZone> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("utc") || name == "Z" {
        return Ok(TimeZone::UTC);
    }
    if let Some(off) = parse_fixed_offset(name) {
        return Ok(TimeZone::fixed(off));
    }
    TimeZone::get(name).map_err(|e| {
        FormulaError::new(
            ErrorKind::InvalidDate,
            format!("Unknown time zone '{name}': {e}"),
        )
    })
}

fn parse_fixed_offset(s: &str) -> Option<Offset> {
    let b = s.as_bytes();
    if b.len() != 6 || !(b[0] == b'+' || b[0] == b'-') || b[3] != b':' {
        return None;
    }
    let digit = |i: usize| (b[i] as char).to_digit(10).map(|d| d as i32);
    let h = digit(1)? * 10 + digit(2)?;
    let m = digit(4)? * 10 + digit(5)?;
    let secs = (h * 3600 + m * 60) * if b[0] == b'-' { -1 } else { 1 };
    Offset::from_seconds(secs).ok()
}

/// Strict `YYYY-MM-DD` with a real calendar date (`2026-02-30` is rejected; the TS reference
/// silently rolled it over to March 2nd).
pub fn parse_date_text(s: &str) -> Option<Date> {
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
pub fn parse_timestamp_text(s: &str, tz: &TimeZone) -> Option<Timestamp> {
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
        && parse_date_text(&s[..10]).is_some()
        && (b[10] == b'T' || b[10] == b't' || b[10] == b' ')
}

/// The date a value denotes, for `DATEDIFF`. Text may be a date, a zone-less date-time (its
/// date part) or an instant (its date in the evaluation zone).
pub fn to_date(v: &Value, env: &Env) -> Result<Date> {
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
            Err(cannot_date(s))
        }
        Value::Null => Err(cannot_date("null")),
        other => Err(cannot_date(&crate::coerce::to_text(other))),
    }
}

/// The instant a value denotes, for comparing with a `DateTime`.
pub fn to_timestamp(v: &Value, env: &Env) -> Result<Timestamp> {
    match v {
        Value::DateTime(t) => Ok(*t),
        Value::Date(d) => d
            .to_zoned(env.tz.clone())
            .map(|z| z.timestamp())
            .map_err(|e| FormulaError::new(ErrorKind::InvalidDate, e.to_string())),
        Value::Text(s) => parse_timestamp_text(s, &env.tz).ok_or_else(|| cannot_date(s)),
        Value::Null => Err(cannot_date("null")),
        other => Err(cannot_date(&crate::coerce::to_text(other))),
    }
}

fn cannot_date(s: &str) -> FormulaError {
    FormulaError::new(
        ErrorKind::InvalidDate,
        format!("Cannot convert to date: {s}"),
    )
}
