//! Slot arithmetic for a scheduled job that follows a calendar (spec p10/20 R22, R23).
//!
//! A cron slot's civil date in the job's own zone is the date the calendar is asked about; the
//! calendar's zone does not matter, the date is a label. The result is what the scheduler does
//! with that slot.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::eval::{Evaluator, Store};
use crate::model::{Chain, Roll};
use crate::{CalendarError, tz};

/// What a scheduled job does on a non-working day (R21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnNonWorkingDay {
    /// Runs as the cron says; no calendar is read.
    Run,
    /// Records one `SKIPPED` run.
    Skip,
    /// The same local time on the next working day.
    Next,
    /// The same local time on the previous working day.
    Previous,
}

impl OnNonWorkingDay {
    /// The stored word.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "run" => Self::Run,
            "skip" => Self::Skip,
            "next" => Self::Next,
            "previous" => Self::Previous,
            _ => return None,
        })
    }
}

/// What the scheduler does with one cron slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effective {
    /// Runs at this instant: the slot itself on a working day, else its shifted time.
    Run(Timestamp),
    /// One `SKIPPED` run, reason `NON_WORKING_DAY`.
    Skip,
    /// The date is outside every rule: `FAILED`, `CALENDAR_NOT_DEFINED`.
    Undefined,
}

/// The civil date of `slot` in the job's zone.
pub fn local_date(zone: &TimeZone, slot: Timestamp) -> Date {
    slot.to_zoned(zone.clone()).date()
}

/// The effect of `slot` (R22). `floor` is the previous slot's own date: `previous` never goes
/// before it, and a slot that would is skipped.
///
/// # Errors
/// A store failure, `RangeTooLarge` or a shift that finds no working day within
/// `calendar.max-shift-days` (reported as `Undefined` for the caller to record, not an error).
pub async fn effective<S: Store>(
    evaluator: &mut Evaluator<S>,
    chain: &Chain,
    mode: OnNonWorkingDay,
    zone: &TimeZone,
    slot: Timestamp,
    floor: Option<Date>,
) -> Result<Effective, CalendarError> {
    if mode == OnNonWorkingDay::Run {
        return Ok(Effective::Run(slot));
    }
    let date = local_date(zone, slot);
    match evaluator.is_working_day(chain, date).await {
        Ok(true) => return Ok(Effective::Run(slot)),
        Ok(false) => {}
        Err(CalendarError::NotDefined { .. }) => return Ok(Effective::Undefined),
        Err(e) => return Err(e),
    }
    let convention = match mode {
        OnNonWorkingDay::Skip | OnNonWorkingDay::Run => return Ok(Effective::Skip),
        OnNonWorkingDay::Next => Roll::Following,
        OnNonWorkingDay::Previous => Roll::Preceding,
    };
    let moved = match evaluator.roll(chain, date, convention).await {
        Ok(d) => d,
        Err(CalendarError::NotDefined { .. } | CalendarError::NoWorkingDay { .. }) => return Ok(Effective::Undefined),
        Err(e) => return Err(e),
    };
    if floor.is_some_and(|floor| moved < floor) {
        return Ok(Effective::Skip);
    }
    let time = slot.to_zoned(zone.clone()).time();
    Ok(Effective::Run(tz::instant(zone, moved, time)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use crate::eval::fake::Fake;

    async fn run(mode: OnNonWorkingDay, at: &str, floor: Option<&str>) -> Effective {
        let (fake, _) = Fake::from_vectors();
        let mut evaluator = Evaluator::new(fake, Limits::default());
        let chain = evaluator.chain("base").await.expect("chain");
        let zone = tz::zone("Europe/Amsterdam").expect("zone");
        let slot: Timestamp = at.parse().expect("instant");
        effective(
            &mut evaluator,
            &chain,
            mode,
            &zone,
            slot,
            floor.map(|f| f.parse().expect("date")),
        )
        .await
        .expect("effective")
    }

    #[tokio::test]
    async fn a_working_day_runs_as_the_cron_says() {
        // 2026-03-02 is a Monday.
        let slot = "2026-03-02T08:00:00Z";
        assert_eq!(
            run(OnNonWorkingDay::Skip, slot, None).await,
            Effective::Run(slot.parse().unwrap())
        );
    }

    #[tokio::test]
    async fn saturday_skips_or_moves_with_the_same_local_time() {
        // 2026-02-28 is a Saturday, 09:00 in Amsterdam (UTC+1).
        let slot = "2026-02-28T08:00:00Z";
        assert_eq!(run(OnNonWorkingDay::Skip, slot, None).await, Effective::Skip);
        assert_eq!(
            run(OnNonWorkingDay::Next, slot, None).await,
            Effective::Run("2026-03-02T08:00:00Z".parse().unwrap())
        );
        assert_eq!(
            run(OnNonWorkingDay::Previous, slot, None).await,
            Effective::Run("2026-02-27T08:00:00Z".parse().unwrap())
        );
        // The previous slot's own date is a floor.
        assert_eq!(
            run(OnNonWorkingDay::Previous, slot, Some("2026-02-28")).await,
            Effective::Skip
        );
    }

    #[tokio::test]
    async fn a_date_outside_every_rule_is_undefined() {
        assert_eq!(
            run(OnNonWorkingDay::Skip, "1990-01-06T08:00:00Z", None).await,
            Effective::Undefined
        );
    }
}
