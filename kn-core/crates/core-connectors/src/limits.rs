//! Per-connector limits (spec p10/16 R31, R33): fixed windows counted in one row per (tenant,
//! connector) under the row's lock, shared by every pod, plus the vendor's own pause. Pure: the
//! row is [`Usage`], the lock and the write are kn-core's.

use serde::Deserialize;

/// The connector's `limits` member; each is optional.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Limits {
    /// Calls per minute, 1 to 100000.
    pub per_minute: Option<u32>,
    /// Calls per day, 1 to 10,000,000.
    pub per_day: Option<u32>,
    /// In-flight (`SENDING`) requests, 1 to 1000.
    pub concurrent: Option<u32>,
    /// Inbound deliveries per minute, 1 to 100000.
    pub inbound_per_minute: Option<u32>,
}

impl Limits {
    /// The save check: the member's pointer when out of range.
    pub fn check(&self) -> Result<(), &'static str> {
        let ok = |value: Option<u32>, max: u32| value.is_none_or(|v| (1..=max).contains(&v));
        if !ok(self.per_minute, 100_000) {
            return Err("/limits/perMinute");
        }
        if !ok(self.per_day, 10_000_000) {
            return Err("/limits/perDay");
        }
        if !ok(self.concurrent, 1000) {
            return Err("/limits/concurrent");
        }
        if !ok(self.inbound_per_minute, 100_000) {
            return Err("/limits/inboundPerMinute");
        }
        Ok(())
    }
}

/// One row of usage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Start of the minute window, Unix seconds.
    pub minute_started: i64,
    /// Calls in it.
    pub minute_count: u32,
    /// Start of the day window.
    pub day_started: i64,
    /// Calls in it.
    pub day_count: u32,
    /// `SENDING` requests now.
    pub in_flight: u32,
    /// Start of the inbound minute window.
    pub inbound_started: i64,
    /// Deliveries in it.
    pub inbound_count: u32,
    /// The vendor asked us to wait until this time (R33).
    pub paused_until: Option<i64>,
}

fn roll(started: &mut i64, count: &mut u32, now: i64, length: i64) {
    let window = now - now.rem_euclid(length);
    if *started != window {
        *started = window;
        *count = 0;
    }
}

impl Usage {
    /// R31, R33: admits one call or answers the seconds to wait. Counts it when admitted and takes
    /// one in-flight slot (release it with [`Usage::release`]). `honor_pause` is
    /// `connectors.call.honor-retry-after`.
    pub fn admit(&mut self, limits: &Limits, now: i64, honor_pause: bool) -> Result<(), u64> {
        if honor_pause && let Some(until) = self.paused_until {
            if until > now {
                return Err(u64::try_from(until - now).unwrap_or(1).max(1));
            }
            self.paused_until = None;
        }
        roll(&mut self.minute_started, &mut self.minute_count, now, 60);
        roll(&mut self.day_started, &mut self.day_count, now, 86_400);
        if limits.concurrent.is_some_and(|max| self.in_flight >= max) {
            return Err(1);
        }
        if limits.per_minute.is_some_and(|max| self.minute_count >= max) {
            return Err(u64::try_from(self.minute_started + 60 - now).unwrap_or(1).max(1));
        }
        if limits.per_day.is_some_and(|max| self.day_count >= max) {
            return Err(u64::try_from(self.day_started + 86_400 - now).unwrap_or(1).max(1));
        }
        self.minute_count += 1;
        self.day_count += 1;
        self.in_flight += 1;
        Ok(())
    }

    /// Gives back the in-flight slot.
    pub fn release(&mut self) {
        self.in_flight = self.in_flight.saturating_sub(1);
    }

    /// R31: one inbound delivery, after authentication.
    pub fn admit_inbound(&mut self, limits: &Limits, now: i64) -> Result<(), u64> {
        roll(&mut self.inbound_started, &mut self.inbound_count, now, 60);
        if limits.inbound_per_minute.is_some_and(|max| self.inbound_count >= max) {
            return Err(u64::try_from(self.inbound_started + 60 - now).unwrap_or(1).max(1));
        }
        self.inbound_count += 1;
        Ok(())
    }

    /// R33: a vendor `429`/`503` with `Retry-After` pauses the connector, at most `max_pause`.
    pub fn pause(&mut self, now: i64, retry_after_seconds: u64, max_pause: u64) {
        let seconds = i64::try_from(retry_after_seconds.min(max_pause)).unwrap_or(0);
        let until = now.saturating_add(seconds);
        self.paused_until = Some(self.paused_until.map_or(until, |old| old.max(until)));
    }
}

/// `Retry-After`: delta seconds or an HTTP date (RFC 9110), as seconds from `now`.
pub fn retry_after_seconds(header: &str, now: i64) -> Option<u64> {
    let header = header.trim();
    if !header.is_empty() && header.bytes().all(|b| b.is_ascii_digit()) {
        return header.parse().ok();
    }
    let at = jiff::fmt::rfc2822::parse(header).ok()?.timestamp().as_second();
    Some(u64::try_from(at - now).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec p10/16 R31: minute, day and concurrency limits refuse with the seconds to wait.
    #[test]
    fn per_minute_per_day_and_concurrent_refuse_with_retry_after() {
        let limits = Limits {
            per_minute: Some(2),
            per_day: Some(3),
            concurrent: Some(2),
            ..Limits::default()
        };
        let mut usage = Usage::default();
        assert_eq!(usage.admit(&limits, 100, true), Ok(()));
        assert_eq!(usage.admit(&limits, 101, true), Ok(()));
        assert_eq!(usage.admit(&limits, 102, true), Err(1), "two in flight");
        usage.release();
        assert_eq!(usage.admit(&limits, 102, true), Err(18), "the minute window of 60..120");
        usage.release();
        usage.release();
        assert_eq!(usage.admit(&limits, 125, true), Ok(()));
        usage.release();
        let late = 86_400 - 5;
        assert_eq!(usage.admit(&limits, late, true), Err(5), "three calls today");
        assert_eq!(usage.admit(&limits, late + 5, true), Ok(()), "a new day");
        assert_eq!(
            Limits {
                per_minute: Some(0),
                ..limits
            }
            .check(),
            Err("/limits/perMinute")
        );
        assert_eq!(limits.check(), Ok(()));
    }

    /// R31: inbound deliveries have their own minute window.
    #[test]
    fn inbound_window() {
        let limits = Limits {
            inbound_per_minute: Some(1),
            ..Limits::default()
        };
        let mut usage = Usage::default();
        assert_eq!(usage.admit_inbound(&limits, 10), Ok(()));
        assert_eq!(usage.admit_inbound(&limits, 11), Err(49));
        assert_eq!(usage.admit_inbound(&limits, 61), Ok(()));
    }

    /// R33: a vendor pause fails fast, is capped, and ends.
    #[test]
    fn a_vendor_429_pauses_the_connector() {
        let mut usage = Usage::default();
        usage.pause(1000, 10_000, 300);
        assert_eq!(usage.admit(&Limits::default(), 1100, true), Err(200));
        assert_eq!(usage.admit(&Limits::default(), 1100, false), Ok(()));
        usage.release();
        assert_eq!(usage.admit(&Limits::default(), 1301, true), Ok(()));
        assert_eq!(usage.paused_until, None);
    }

    /// R14, R33: `Retry-After` as seconds or as an HTTP date.
    #[test]
    fn retry_after_forms() {
        assert_eq!(retry_after_seconds("120", 0), Some(120));
        assert_eq!(
            retry_after_seconds("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_777 - 30),
            Some(30)
        );
        assert_eq!(retry_after_seconds("soon", 0), None);
    }
}
