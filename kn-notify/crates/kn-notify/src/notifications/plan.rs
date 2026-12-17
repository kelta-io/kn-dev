//! The pure decisions of one notification send (kn-dev spec p10/13 R17-R23, R50): whether a
//! person wants a message on a channel, when quiet hours release it, and what it costs. No I/O.

use std::collections::BTreeMap;

use jiff::{Timestamp, ToSpan, civil, tz::TimeZone};
use rust_decimal::Decimal;

use crate::channels::{Category, Channel};

/// One preference row of a user (`notification-preferences`, R19): `event` is a template key or a
/// category key, `channel` a channel key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preference {
    /// A category key or a template key.
    pub event: String,
    /// A channel key.
    pub channel: String,
    /// On or off.
    pub enabled: bool,
}

/// The user's quiet-hours window (R22), as stored in `window`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// `HH:MM`, 24-hour.
    pub start: String,
    /// `HH:MM`, 24-hour.
    pub end: String,
    /// An IANA zone name.
    pub timezone: String,
}

/// Whether `channel` is on for this notification (R20): a mandatory category first, then the
/// user's row for the template key, then for the category, then the category's default, then the
/// channel's own.
pub fn enabled(
    preferences: &[Preference],
    channel: &Channel,
    category_key: &str,
    category: Option<&Category>,
    template_key: &str,
) -> bool {
    if category.is_some_and(|category| category.mandatory) {
        return true;
    }
    let row = |event: &str| {
        preferences
            .iter()
            .find(|row| row.event == event && row.channel == channel.key)
            .map(|row| row.enabled)
    };
    row(template_key)
        .or_else(|| row(category_key))
        .or_else(|| category.and_then(|category| category.defaults.get(&channel.key).copied()))
        .unwrap_or(channel.default_enabled)
}

fn clock(value: &str) -> Option<civil::Time> {
    let (hour, minute) = value.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    civil::Time::new(hour.parse().ok()?, minute.parse().ok()?, 0, 0).ok()
}

/// The instant a quiet-hours `window` ends if `now` falls inside it, else `None` (R22). The window
/// may span midnight (`22:00`-`07:00`). Computed in the user's zone with `jiff`, so a DST change
/// inside the window lands on the wall-clock end. An unknown zone or a malformed time is no window.
pub fn quiet_until(window: &Window, now: Timestamp) -> Option<Timestamp> {
    let zone = TimeZone::get(&window.timezone).ok()?;
    let (start, end) = (clock(&window.start)?, clock(&window.end)?);
    if start == end {
        return None;
    }
    let local = now.to_zoned(zone.clone());
    let today = local.date();
    let at = |date: civil::Date, time: civil::Time| {
        date.to_datetime(time)
            .to_zoned(zone.clone())
            .ok()
            .map(|zoned| zoned.timestamp())
    };
    let tomorrow = today.checked_add(1.day()).ok()?;
    let yesterday = today.checked_sub(1.day()).ok()?;
    // The windows that could cover `now`: the one starting yesterday and the one starting today.
    for day in [yesterday, today] {
        let begin = at(day, start)?;
        let finish = if end > start {
            at(day, end)?
        } else {
            at(day.checked_add(1.day()).ok()?, end)?
        };
        if begin <= now && now < finish {
            return Some(finish);
        }
    }
    let _ = tomorrow;
    None
}

/// When a delivery that quiet hours hold may go: `None` sends now (R22). `urgent` categories and
/// channels whose catalog row has `quietHours: false` ignore the window, and a deferral is never
/// longer than `max_defer_hours` (the delivery then goes at the cap).
pub fn defer_until(
    window: Option<&Window>,
    channel: &Channel,
    urgent: bool,
    now: Timestamp,
    max_defer_hours: i64,
) -> Option<Timestamp> {
    if urgent || !channel.quiet_hours {
        return None;
    }
    let end = quiet_until(window?, now)?;
    let cap = now
        .checked_add(jiff::SignedDuration::from_hours(max_defer_hours))
        .ok()?;
    Some(end.min(cap))
}

/// The units an SMS counts (R50): one per `segment_chars` characters, or per 70 when the text is
/// not GSM-7. At least one.
pub fn sms_units(text: &str, segment_chars: usize) -> i32 {
    let unicode = !text.chars().all(is_gsm);
    let size = if unicode { 70 } else { segment_chars.max(1) };
    let segments = text.chars().count().div_ceil(size).max(1);
    i32::try_from(segments).unwrap_or(i32::MAX)
}

fn is_gsm(c: char) -> bool {
    c.is_ascii() && (!c.is_ascii_control() || matches!(c, '\n' | '\r'))
        || "£¥èéùìòÇØøÅåΔ_ΦΓΛΩΠΨΣΘΞÆæßÉ¤¡ÄÖÑÜ§¿äöñüà€".contains(c)
}

/// The cost of one accepted attempt (R50): the provider's unit cost times the units.
pub fn cost(unit_cost: Decimal, units: i32) -> Decimal {
    unit_cost * Decimal::from(units)
}

/// A masked address for the log (R45): for a number, the country-code digit and the last four.
pub fn mask(address: &str) -> String {
    crate::destinations::mask(address)
}

/// The preference rows grouped for the user, with the quiet window if any (R19, R22).
#[derive(Clone, Debug, Default)]
pub struct Preferences {
    /// The `(event, channel)` rows.
    pub rows: Vec<Preference>,
    /// The `quiet-hours` window.
    pub quiet: Option<Window>,
}

/// Counts per channel, for the frequency cap (R23).
pub type Counts = BTreeMap<String, i64>;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn channel(key: &str, quiet: bool, default: bool) -> Channel {
        Channel {
            key: key.into(),
            addressing: crate::channels::Addressing::User,
            parts: vec![],
            quiet_hours: quiet,
            default_enabled: default,
        }
    }

    fn category(mandatory: bool, defaults: &[(&str, bool)]) -> Category {
        Category {
            key: "activity".into(),
            mandatory,
            defaults: defaults
                .iter()
                .map(|(k, v)| ((*k).to_owned(), *v))
                .collect(),
            urgent: false,
        }
    }

    fn row(event: &str, channel: &str, enabled: bool) -> Preference {
        Preference {
            event: event.into(),
            channel: channel.into(),
            enabled,
        }
    }

    /// R18, R20: a mandatory category is on whatever any row says.
    #[test]
    fn mandatory_ignores_a_users_off_row() {
        let sms = channel("sms", true, false);
        let rows = [row("security", "sms", false), row("a.b", "sms", false)];
        let cat = category(true, &[("sms", false)]);
        assert!(enabled(&rows, &sms, "security", Some(&cat), "a.b"));
    }

    /// R20: template row beats category row beats the category default beats the channel default.
    #[test]
    fn template_row_beats_category_row_beats_default() {
        let sms = channel("sms", true, true);
        let cat = category(false, &[("sms", false)]);
        let none: [Preference; 0] = [];
        assert!(
            !enabled(&none, &sms, "activity", Some(&cat), "a.b"),
            "category default"
        );
        let rows = [row("activity", "sms", true)];
        assert!(
            enabled(&rows, &sms, "activity", Some(&cat), "a.b"),
            "category row"
        );
        let rows = [row("activity", "sms", true), row("a.b", "sms", false)];
        assert!(
            !enabled(&rows, &sms, "activity", Some(&cat), "a.b"),
            "template row"
        );
        let plain = category(false, &[]);
        assert!(
            enabled(&none, &sms, "activity", Some(&plain), "a.b"),
            "channel default"
        );
        assert!(!enabled(
            &none,
            &channel("sms", true, false),
            "activity",
            None,
            "a.b"
        ));
    }

    fn window(start: &str, end: &str, zone: &str) -> Window {
        Window {
            start: start.into(),
            end: end.into(),
            timezone: zone.into(),
        }
    }

    fn ts(value: &str) -> Timestamp {
        value.parse().unwrap()
    }

    /// R22: a window across midnight holds before and after it, and releases at its end.
    #[test]
    fn quiet_hours_hold_until_the_window_ends() {
        let w = window("22:00", "07:00", "UTC");
        assert_eq!(
            quiet_until(&w, ts("2026-03-10T23:30:00Z")),
            Some(ts("2026-03-11T07:00:00Z"))
        );
        assert_eq!(
            quiet_until(&w, ts("2026-03-11T03:00:00Z")),
            Some(ts("2026-03-11T07:00:00Z"))
        );
        assert_eq!(quiet_until(&w, ts("2026-03-11T12:00:00Z")), None);
        assert_eq!(
            quiet_until(&window("08:00", "09:00", "UTC"), ts("2026-03-11T08:30:00Z")),
            Some(ts("2026-03-11T09:00:00Z"))
        );
        assert_eq!(
            quiet_until(
                &window("22:00", "07:00", "Nowhere/Land"),
                ts("2026-03-10T23:30:00Z")
            ),
            None
        );
    }

    /// R22: the end is the wall-clock end across a DST change (New York springs forward on
    /// 2026-03-08 at 02:00, so 07:00 local is 11:00Z that day and 12:00Z before it).
    #[test]
    fn across_dst() {
        let w = window("22:00", "07:00", "America/New_York");
        // 23:00 on 7 March EST (04:00Z on the 8th) -> 07:00 EDT on the 8th is 11:00Z.
        assert_eq!(
            quiet_until(&w, ts("2026-03-08T04:00:00Z")),
            Some(ts("2026-03-08T11:00:00Z"))
        );
        // The night before: 07:00 EST on the 7th is 12:00Z.
        assert_eq!(
            quiet_until(&w, ts("2026-03-07T04:00:00Z")),
            Some(ts("2026-03-07T12:00:00Z"))
        );
    }

    /// R22: an urgent category and a channel without quiet hours go now; the deferral is capped.
    #[test]
    fn urgent_ignores_and_max_defer_caps() {
        let now = ts("2026-03-10T23:30:00Z");
        let w = window("22:00", "07:00", "UTC");
        let sms = channel("sms", true, true);
        assert_eq!(defer_until(Some(&w), &sms, true, now, 24), None);
        assert_eq!(
            defer_until(Some(&w), &channel("push", false, true), false, now, 24),
            None
        );
        assert_eq!(defer_until(None, &sms, false, now, 24), None);
        assert_eq!(
            defer_until(Some(&w), &sms, false, now, 24),
            Some(ts("2026-03-11T07:00:00Z"))
        );
        assert_eq!(
            defer_until(Some(&w), &sms, false, now, 2),
            Some(ts("2026-03-11T01:30:00Z"))
        );
    }

    /// R50: segments of 160 for GSM text and 70 otherwise.
    #[test]
    fn sms_units_count_segments() {
        assert_eq!(sms_units("hello", 160), 1);
        assert_eq!(sms_units(&"a".repeat(161), 160), 2);
        assert_eq!(sms_units(&"é".repeat(70), 160), 1);
        assert_eq!(sms_units(&"日".repeat(71), 160), 2);
        assert_eq!(sms_units("", 160), 1);
        assert_eq!(cost(Decimal::new(25, 2), 3), Decimal::new(75, 2));
    }
}
