//! The zone a date-time is shown in.

use jiff::tz::TimeZone;

/// Where a date-time's clock comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone<'a> {
    /// An IANA zone name: the instant is drawn on that zone's clock.
    Named(&'a str),
    /// The value is already local (its offset says by how much): it is drawn as it is written.
    Local,
}

/// The zone `name`: of the vendored data with the feature `zones`, else `UTC` alone.
#[must_use]
pub fn time_zone(name: &str) -> Option<TimeZone> {
    if name == "UTC" {
        return Some(TimeZone::UTC);
    }
    #[cfg(feature = "zones")]
    {
        let (canonical, bytes) = jiff_tzdb::get(name)?;
        TimeZone::tzif(canonical, bytes).ok()
    }
    #[cfg(not(feature = "zones"))]
    None
}

/// The clock `text` shows, its offset left aside: `2026-03-29T03:30:00+02:00` is half past three.
pub(crate) fn local(text: &str) -> Option<jiff::civil::DateTime> {
    let clock = text.get(10..)?;
    let end = clock.find(['+', '-', 'Z', 'z']).map_or(text.len(), |at| at + 10);
    text[..end].parse().ok()
}
