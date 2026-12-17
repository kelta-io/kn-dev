//! How periods repeat (spec p10/20 R8): a unit, a multiple, an anchor date and, for months, the
//! days periods start on. A weekly period is `week`/1, a fortnight `week`/2, a month `month`/1,
//! a quarter `month`/3, a year `year`/1.
//!
//! Periods are defined on both sides of the anchor; the anchor fixes the phase only. A start day
//! the month is too short for (`31`, `30`, `29`) is the month's last day.

use jiff::civil::Date;
use jiff::{ToSpan as _, Unit as JiffUnit};

use crate::model::{Period, Schedule, Unit};

/// Why a schedule row is refused (`400 anchorInvalid` and its kin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(pub String);

/// Checks a schedule row's own shape: `every`, `daysOfMonth` and the anchor (R8).
///
/// # Errors
/// What is wrong with the row.
pub fn check(schedule: &Schedule) -> Result<(), Invalid> {
    if schedule.every < 1 {
        return Err(Invalid("every must be at least 1".into()));
    }
    if !schedule.days_of_month.is_empty() {
        if schedule.unit != Unit::Month {
            return Err(Invalid("daysOfMonth is only for a monthly schedule".into()));
        }
        let ascending = schedule.days_of_month.windows(2).all(|w| w[0] < w[1]);
        let in_range = schedule.days_of_month.iter().all(|d| (1..=31).contains(d));
        if !ascending || !in_range {
            return Err(Invalid("daysOfMonth is 1 to 31, ascending, without repeats".into()));
        }
        if !month_starts(schedule.anchor, &schedule.days_of_month).contains(&schedule.anchor) {
            return Err(Invalid(format!(
                "anchorDate {} is not a start the pattern generates",
                schedule.anchor
            )));
        }
    }
    Ok(())
}

/// The starts inside the month of `in_month`, clamped to its length, ascending, without repeats.
fn month_starts(in_month: Date, days: &[u8]) -> Vec<Date> {
    let last = in_month.days_in_month();
    let mut starts: Vec<Date> = days
        .iter()
        .filter_map(|&d| {
            let day = i8::try_from(d).unwrap_or(31).min(last);
            Date::new(in_month.year(), in_month.month(), day).ok()
        })
        .collect();
    starts.dedup();
    starts
}

fn month_index(date: Date) -> i64 {
    i64::from(date.year()) * 12 + i64::from(date.month()) - 1
}

/// The first day of the month `index` months (`year * 12 + month - 1`) after year 0.
fn month_at(index: i64) -> Option<Date> {
    let year = i16::try_from(index.div_euclid(12)).ok()?;
    let month = i8::try_from(index.rem_euclid(12) + 1).ok()?;
    Date::new(year, month, 1).ok()
}

/// The date `months` after `anchor`, the day clamped to the month's length.
fn plus_months(anchor: Date, months: i64) -> Option<Date> {
    let first = month_at(month_index(anchor).checked_add(months)?)?;
    let day = anchor.day().min(first.days_in_month());
    first.with().day(day).build().ok()
}

fn days_between(from: Date, to: Date) -> Option<i64> {
    from.until((JiffUnit::Day, to))
        .ok()
        .map(|span| i64::from(span.get_days()))
}

/// The period of `schedule` that contains `date`, or `None` when the dates run out of the
/// calendar's range (year 9999 or −9999).
pub fn period_of(schedule: &Schedule, date: Date) -> Option<Period> {
    let every = i64::from(schedule.every.max(1));
    match schedule.unit {
        Unit::Day | Unit::Week => {
            let step = if schedule.unit == Unit::Week { every * 7 } else { every };
            let k = days_between(schedule.anchor, date)?.div_euclid(step);
            let start = schedule.anchor.checked_add((k * step).days()).ok()?;
            let end = start.checked_add((step - 1).days()).ok()?;
            Some(Period { start, end })
        }
        Unit::Month | Unit::Year => {
            let block = if schedule.unit == Unit::Year { every * 12 } else { every };
            if schedule.days_of_month.is_empty() {
                let diff = month_index(date) - month_index(schedule.anchor);
                let mut q = diff.div_euclid(block);
                let mut start = plus_months(schedule.anchor, q * block)?;
                if start > date {
                    q -= 1;
                    start = plus_months(schedule.anchor, q * block)?;
                }
                let next = plus_months(schedule.anchor, (q + 1) * block)?;
                return Some(Period {
                    start,
                    end: next.yesterday().ok()?,
                });
            }
            // Blocks of months aligned to the anchor's month; each holds its starts.
            let diff = month_index(date) - month_index(schedule.anchor);
            let q = diff.div_euclid(block);
            let starts_of = |q: i64| -> Option<Vec<Date>> {
                let first = month_at(month_index(schedule.anchor) + q * block)?;
                Some(month_starts(first, &schedule.days_of_month))
            };
            let current = starts_of(q)?;
            let (start, next) = match current.iter().rposition(|s| *s <= date) {
                Some(at) => {
                    let next = match current.get(at + 1) {
                        Some(next) => *next,
                        None => *starts_of(q + 1)?.first()?,
                    };
                    (current[at], next)
                }
                None => {
                    // Before this block's first start: the previous block's last.
                    let previous = starts_of(q - 1)?;
                    (*previous.last()?, *current.first()?)
                }
            };
            Some(Period {
                start,
                end: next.yesterday().ok()?,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn d(text: &str) -> Date {
        text.parse().expect("date")
    }

    fn schedule(unit: Unit, every: i32, anchor: &str, days: &[u8]) -> Schedule {
        Schedule {
            calendar: Uuid::nil(),
            key: "s".into(),
            from: d("2000-01-01"),
            to: None,
            unit,
            every,
            anchor: d(anchor),
            days_of_month: days.to_vec(),
        }
    }

    fn period(s: &Schedule, date: &str) -> String {
        let p = period_of(s, d(date)).expect("period");
        format!("{}..{}", p.start, p.end)
    }

    /// Spec p10/20 R8: weekly, fortnight, monthly, quarterly, `[1,16]`, a month-end anchor, a
    /// leap year.
    #[test]
    fn vectors() {
        // Weeks from a Monday.
        let week = schedule(Unit::Week, 1, "2026-01-05", &[]);
        assert_eq!(period(&week, "2026-01-05"), "2026-01-05..2026-01-11");
        assert_eq!(period(&week, "2026-01-11"), "2026-01-05..2026-01-11");
        assert_eq!(period(&week, "2026-01-04"), "2025-12-29..2026-01-04");
        // A fortnight.
        let fortnight = schedule(Unit::Week, 2, "2026-01-05", &[]);
        assert_eq!(period(&fortnight, "2026-01-19"), "2026-01-19..2026-02-01");
        assert_eq!(period(&fortnight, "2026-01-18"), "2026-01-05..2026-01-18");
        // Months.
        let month = schedule(Unit::Month, 1, "2026-01-01", &[]);
        assert_eq!(period(&month, "2026-02-15"), "2026-02-01..2026-02-28");
        assert_eq!(period(&month, "2028-02-29"), "2028-02-01..2028-02-29");
        assert_eq!(period(&month, "2025-12-31"), "2025-12-01..2025-12-31");
        // Quarters from a January anchor, read in a December before the anchor.
        let quarter = schedule(Unit::Month, 3, "2026-01-01", &[]);
        assert_eq!(period(&quarter, "2026-05-10"), "2026-04-01..2026-06-30");
        assert_eq!(period(&quarter, "2025-12-31"), "2025-10-01..2025-12-31");
        // Two a month: the 1st and the 16th.
        let twice = schedule(Unit::Month, 1, "2026-01-01", &[1, 16]);
        assert_eq!(period(&twice, "2026-01-15"), "2026-01-01..2026-01-15");
        assert_eq!(period(&twice, "2026-01-16"), "2026-01-16..2026-01-31");
        assert_eq!(period(&twice, "2026-02-28"), "2026-02-16..2026-02-28");
        assert_eq!(period(&twice, "2026-03-01"), "2026-03-01..2026-03-15");
        // 31 means the last day when the month is shorter.
        let last = schedule(Unit::Month, 1, "2026-01-31", &[15, 31]);
        assert_eq!(period(&last, "2026-02-20"), "2026-02-15..2026-02-27");
        assert_eq!(period(&last, "2026-02-28"), "2026-02-28..2026-03-14");
        assert_eq!(period(&last, "2028-02-29"), "2028-02-29..2028-03-14");
        // A month-end anchor with no days list keeps the month's end.
        let month_end = schedule(Unit::Month, 1, "2026-01-31", &[]);
        assert_eq!(period(&month_end, "2026-02-27"), "2026-01-31..2026-02-27");
        assert_eq!(period(&month_end, "2026-02-28"), "2026-02-28..2026-03-30");
        assert_eq!(period(&month_end, "2026-03-31"), "2026-03-31..2026-04-29");
        // Years, from a leap day.
        let year = schedule(Unit::Year, 1, "2028-02-29", &[]);
        assert_eq!(period(&year, "2029-03-01"), "2029-02-28..2030-02-27");
        assert_eq!(period(&year, "2032-02-29"), "2032-02-29..2033-02-27");
        // Every three days.
        let days = schedule(Unit::Day, 3, "2026-01-01", &[]);
        assert_eq!(period(&days, "2026-01-06"), "2026-01-04..2026-01-06");
        assert_eq!(period(&days, "2025-12-31"), "2025-12-29..2025-12-31");
        // Every two months with two starts: blocks of two months.
        let bimonthly = schedule(Unit::Month, 2, "2026-01-01", &[1, 20]);
        assert_eq!(period(&bimonthly, "2026-02-25"), "2026-01-20..2026-02-28");
        assert_eq!(period(&bimonthly, "2026-03-05"), "2026-03-01..2026-03-19");
    }

    /// Spec p10/20 R8: an anchor the pattern cannot generate is refused.
    #[test]
    fn anchors_are_checked() {
        assert!(check(&schedule(Unit::Month, 1, "2026-01-16", &[1, 16])).is_ok());
        assert!(check(&schedule(Unit::Month, 1, "2026-01-10", &[1, 16])).is_err());
        assert!(check(&schedule(Unit::Month, 1, "2026-02-28", &[1, 31])).is_ok());
        assert!(check(&schedule(Unit::Week, 1, "2026-01-10", &[1])).is_err());
        assert!(check(&schedule(Unit::Month, 1, "2026-01-01", &[16, 1])).is_err());
        assert!(check(&schedule(Unit::Month, 1, "2026-01-01", &[0])).is_err());
        assert!(check(&schedule(Unit::Day, 0, "2026-01-01", &[])).is_err());
        assert!(check(&schedule(Unit::Month, 1, "2026-01-10", &[])).is_ok());
    }
}
