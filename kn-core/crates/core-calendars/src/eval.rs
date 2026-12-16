//! The operations of spec p10/20 R10 and the cutoff of R14, over a [`Store`].
//!
//! An [`Evaluator`] belongs to one request (R16): it keeps a memo of the chains and day rows it
//! has read, and nothing else. A day row set is loaded for the window a walk needs, for the whole
//! chain, in one query (R11).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;

use jiff::civil::Date;
use jiff::{Timestamp, ToSpan as _};
use uuid::Uuid;

use crate::model::{Calendar, Chain, CutoffRule, DayKind, Exception, Period, Roll, Schedule, WorkRule};
use crate::{CalendarError, periods, tz};

/// A data layer's failure.
pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// The rows [`Store::rows`] answers: work rules, period schedules and cutoff rules.
pub type Rows = (Vec<WorkRule>, Vec<Schedule>, Vec<CutoffRule>);

/// Where an evaluation reads its rows (R16).
pub trait Store: Send {
    /// The calendar with `key`, active or not.
    fn calendar_by_key(&mut self, key: &str) -> impl Future<Output = Result<Option<Calendar>, StoreError>> + Send;

    /// The calendar with `id`.
    fn calendar_by_id(&mut self, id: Uuid) -> impl Future<Output = Result<Option<Calendar>, StoreError>> + Send;

    /// Every work rule, period schedule and cutoff rule of `calendars`.
    fn rows(&mut self, calendars: &[Uuid]) -> impl Future<Output = Result<Rows, StoreError>> + Send;

    /// The day exceptions of `calendars` from `from` to `to` inclusive: one query for all.
    fn days(
        &mut self,
        calendars: &[Uuid],
        from: Date,
        to: Date,
    ) -> impl Future<Output = Result<Vec<Exception>, StoreError>> + Send;
}

/// The bounds of R3 and R11, from settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `calendar.max-depth`.
    pub max_depth: u32,
    /// `calendar.max-range-days`.
    pub max_range_days: u32,
    /// `calendar.max-shift-days`.
    pub max_shift_days: u32,
    /// `calendar.max-list`.
    pub max_list: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 5,
            max_range_days: 3660,
            max_shift_days: 31,
            max_list: 366,
        }
    }
}

/// The days one query loads ahead of a walk.
const CHUNK_DAYS: i32 = 366;

/// The answer of R14.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cutoff {
    /// The instant.
    pub at: Timestamp,
    /// The period, when the rule has a schedule.
    pub period: Option<Period>,
    /// The anchor date before it rolls.
    pub anchor: Date,
    /// The anchor date after it rolls to a working day.
    pub rolled: Date,
    /// The calendar's zone, to format the instant.
    pub zone: jiff::tz::TimeZone,
}

/// The evaluator of one request.
pub struct Evaluator<S: Store> {
    store: S,
    limits: Limits,
    chains: HashMap<String, Chain>,
    days: HashMap<Uuid, BTreeMap<Date, DayKind>>,
    loaded: HashMap<Uuid, Vec<(Date, Date)>>,
}

impl<S: Store> Evaluator<S> {
    /// An evaluator over `store`.
    pub fn new(store: S, limits: Limits) -> Self {
        Self {
            store,
            limits,
            chains: HashMap::new(),
            days: HashMap::new(),
            loaded: HashMap::new(),
        }
    }

    /// The limits in force.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The store, to read other rows of the same request.
    pub fn store(&mut self) -> &mut S {
        &mut self.store
    }

    /// The chain of the active calendar `key` (R3, R17).
    ///
    /// # Errors
    /// `UnknownCalendar` for none or an inactive one, a store failure.
    pub async fn chain(&mut self, key: &str) -> Result<Chain, CalendarError> {
        if let Some(chain) = self.chains.get(key) {
            return Ok(chain.clone());
        }
        let head = self
            .store
            .calendar_by_key(key)
            .await
            .map_err(CalendarError::Store)?
            .filter(|c| c.active)
            .ok_or_else(|| CalendarError::UnknownCalendar(key.to_owned()))?;
        let mut calendars = vec![head];
        // A chain is at most `max_depth` long (R3); a longer one or a loop cannot be written, so
        // stop at the bound rather than trust the data.
        while let Some(parent) = calendars.last().and_then(|c| c.parent) {
            if calendars.len() >= self.limits.max_depth as usize || calendars.iter().any(|c| c.id == parent) {
                break;
            }
            let Some(next) = self.store.calendar_by_id(parent).await.map_err(CalendarError::Store)? else {
                break;
            };
            calendars.push(next);
        }
        let ids: Vec<Uuid> = calendars.iter().map(|c| c.id).collect();
        let (work_rules, schedules, cutoff_rules) = self.store.rows(&ids).await.map_err(CalendarError::Store)?;
        let chain = Chain {
            calendars,
            work_rules,
            schedules,
            cutoff_rules,
        };
        self.chains.insert(key.to_owned(), chain.clone());
        Ok(chain)
    }

    /// Loads the day exceptions of the whole chain for `from..=to`, once for a window already
    /// loaded.
    async fn load(&mut self, chain: &Chain, from: Date, to: Date) -> Result<(), CalendarError> {
        let head = chain.head().id;
        let covered = self
            .loaded
            .get(&head)
            .is_some_and(|windows| windows.iter().any(|(a, b)| *a <= from && to <= *b));
        if covered {
            return Ok(());
        }
        let rows = self
            .store
            .days(&chain.ids(), from, to)
            .await
            .map_err(CalendarError::Store)?;
        for row in rows {
            self.days.entry(row.calendar).or_default().insert(row.date, row.kind);
        }
        self.loaded.entry(head).or_default().push((from, to));
        Ok(())
    }

    /// Whether `date` is a working day, ensuring the chunk of days around it (towards `step`) is
    /// loaded (R7).
    async fn working(&mut self, chain: &Chain, date: Date, step: i32) -> Result<bool, CalendarError> {
        let head = chain.head().id;
        let covered = self
            .loaded
            .get(&head)
            .is_some_and(|windows| windows.iter().any(|(a, b)| *a <= date && date <= *b));
        if !covered {
            let (from, to) = if step >= 0 {
                (date, date.checked_add(CHUNK_DAYS.days()).unwrap_or(date))
            } else {
                (date.checked_sub(CHUNK_DAYS.days()).unwrap_or(date), date)
            };
            self.load(chain, from, to).await?;
        }
        self.resolve(chain, date)
    }

    /// R7 over loaded rows.
    fn resolve(&self, chain: &Chain, date: Date) -> Result<bool, CalendarError> {
        // (1) The first calendar of the chain with a day row for the date decides.
        for calendar in &chain.calendars {
            if let Some(kind) = self.days.get(&calendar.id).and_then(|days| days.get(&date)) {
                return Ok(*kind == DayKind::Working);
            }
        }
        // (2) The work week of the first calendar with a rule covering the date.
        for calendar in &chain.calendars {
            if let Some(rule) = chain
                .work_rules
                .iter()
                .find(|rule| rule.calendar == calendar.id && rule.covers(date))
            {
                return Ok(rule.works(date));
            }
        }
        // (3) Not defined, never a guess.
        Err(CalendarError::NotDefined {
            calendar: chain.head().key.clone(),
            date,
        })
    }

    /// `is-working-day(date)`.
    ///
    /// # Errors
    /// `NotDefined` when no rule covers the date.
    pub async fn is_working_day(&mut self, chain: &Chain, date: Date) -> Result<bool, CalendarError> {
        self.working(chain, date, 1).await
    }

    /// The nearest working day strictly after (`step` 1) or before (`step` −1) `from`, at most
    /// `calendar.max-shift-days` away and at most `budget` days of the request's range.
    async fn step_to_working(
        &mut self,
        chain: &Chain,
        from: Date,
        step: i32,
        budget: &mut u32,
    ) -> Result<Date, CalendarError> {
        let mut date = from;
        for _ in 0..self.limits.max_shift_days {
            date = date
                .checked_add(step.days())
                .map_err(|_| CalendarError::RangeTooLarge {
                    limit: self.limits.max_range_days,
                })?;
            if *budget == 0 {
                return Err(CalendarError::RangeTooLarge {
                    limit: self.limits.max_range_days,
                });
            }
            *budget -= 1;
            if self.working(chain, date, step).await? {
                return Ok(date);
            }
        }
        Err(CalendarError::NoWorkingDay {
            calendar: chain.head().key.clone(),
            from,
            limit: self.limits.max_shift_days,
        })
    }

    /// `roll(date, convention)`.
    ///
    /// # Errors
    /// `NotDefined`, `NoWorkingDay`, `RangeTooLarge`.
    pub async fn roll(&mut self, chain: &Chain, date: Date, convention: Roll) -> Result<Date, CalendarError> {
        if self.working(chain, date, 1).await? {
            return Ok(date);
        }
        let mut budget = self.limits.max_range_days;
        match convention {
            Roll::Following => self.step_to_working(chain, date, 1, &mut budget).await,
            Roll::Preceding => self.step_to_working(chain, date, -1, &mut budget).await,
            Roll::ModifiedFollowing => {
                let next = self.step_to_working(chain, date, 1, &mut budget).await?;
                if (next.year(), next.month()) == (date.year(), date.month()) {
                    Ok(next)
                } else {
                    self.step_to_working(chain, date, -1, &mut budget).await
                }
            }
        }
    }

    /// `add-working-days(date, n, roll?)`: the n-th working day strictly after (`n > 0`) or before
    /// (`n < 0`) `date`; for `n = 0` the date rolled by `roll` (default `following`).
    ///
    /// # Errors
    /// `NotDefined`, `NoWorkingDay`, `RangeTooLarge`.
    pub async fn add_working_days(
        &mut self,
        chain: &Chain,
        date: Date,
        n: i64,
        roll: Option<Roll>,
    ) -> Result<Date, CalendarError> {
        if n == 0 {
            return self.roll(chain, date, roll.unwrap_or_default()).await;
        }
        let step = if n > 0 { 1 } else { -1 };
        let mut budget = self.limits.max_range_days;
        let mut at = date;
        for _ in 0..n.unsigned_abs() {
            if budget == 0 {
                return Err(CalendarError::RangeTooLarge {
                    limit: self.limits.max_range_days,
                });
            }
            at = self.step_to_working(chain, at, step, &mut budget).await?;
        }
        Ok(at)
    }

    /// `working-days-between(from, to)`: the working days `d` with `from < d <= to`, negative when
    /// `to < from` (the days `to < d <= from`, negated).
    ///
    /// # Errors
    /// `RangeTooLarge` past `calendar.max-range-days`, `NotDefined`.
    pub async fn working_days_between(&mut self, chain: &Chain, from: Date, to: Date) -> Result<i64, CalendarError> {
        let (low, high, sign) = if to >= from { (from, to, 1) } else { (to, from, -1) };
        let span = low
            .until((jiff::Unit::Day, high))
            .map(|s| i64::from(s.get_days()))
            .unwrap_or(i64::MAX);
        if span > i64::from(self.limits.max_range_days) {
            return Err(CalendarError::RangeTooLarge {
                limit: self.limits.max_range_days,
            });
        }
        let mut count = 0_i64;
        let mut date = low;
        while date < high {
            date = date.tomorrow().map_err(|_| CalendarError::RangeTooLarge {
                limit: self.limits.max_range_days,
            })?;
            if self.working(chain, date, 1).await? {
                count += 1;
            }
        }
        Ok(count * sign)
    }

    /// The schedule row of `key` covering `date` (R8, R17).
    fn schedule_row<'c>(&self, chain: &'c Chain, key: &str, date: Date) -> Result<&'c Schedule, CalendarError> {
        let mut any = false;
        for calendar in &chain.calendars {
            for row in chain
                .schedules
                .iter()
                .filter(|s| s.calendar == calendar.id && s.key == key)
            {
                any = true;
                if row.covers(date) {
                    return Ok(row);
                }
            }
        }
        if any {
            Err(CalendarError::NotDefined {
                calendar: chain.head().key.clone(),
                date,
            })
        } else {
            Err(CalendarError::UnknownSchedule(key.to_owned()))
        }
    }

    /// `period(schedule, date)`.
    ///
    /// # Errors
    /// `UnknownSchedule`, `NotDefined` when no schedule row covers the date.
    pub fn period(&self, chain: &Chain, schedule: &str, date: Date) -> Result<Period, CalendarError> {
        let row = self.schedule_row(chain, schedule, date)?;
        periods::period_of(row, date).ok_or(CalendarError::RangeTooLarge {
            limit: self.limits.max_range_days,
        })
    }

    /// `periods(schedule, from, to, limit)`: the periods overlapping `from..=to`, at most `limit`.
    ///
    /// # Errors
    /// `RangeTooLarge`, `UnknownSchedule`, `NotDefined`.
    pub fn periods(
        &self,
        chain: &Chain,
        schedule: &str,
        from: Date,
        to: Date,
        limit: u32,
    ) -> Result<Vec<Period>, CalendarError> {
        let span = from
            .until((jiff::Unit::Day, to))
            .map(|s| i64::from(s.get_days()))
            .unwrap_or(i64::MAX);
        if span < 0 || span > i64::from(self.limits.max_range_days) {
            return Err(CalendarError::RangeTooLarge {
                limit: self.limits.max_range_days,
            });
        }
        let limit = limit.min(self.limits.max_list) as usize;
        let mut out = Vec::new();
        let mut at = from;
        while at <= to && out.len() < limit {
            let period = self.period(chain, schedule, at)?;
            out.push(period);
            at = match period.end.tomorrow() {
                Ok(next) => next,
                Err(_) => break,
            };
        }
        Ok(out)
    }

    /// The cutoff rule `key` covering `reference` (R9, R17).
    fn cutoff_row<'c>(&self, chain: &'c Chain, key: &str, reference: Date) -> Result<&'c CutoffRule, CalendarError> {
        let mut any = false;
        for calendar in &chain.calendars {
            for row in chain
                .cutoff_rules
                .iter()
                .filter(|r| r.calendar == calendar.id && r.key == key)
            {
                any = true;
                if row.covers(reference) {
                    return Ok(row);
                }
            }
        }
        if any {
            Err(CalendarError::NotDefined {
                calendar: chain.head().key.clone(),
                date: reference,
            })
        } else {
            Err(CalendarError::UnknownRule(key.to_owned()))
        }
    }

    /// `cutoff(rule, referenceDate)` (R14).
    ///
    /// # Errors
    /// `UnknownRule`, `NotDefined`, `NoWorkingDay`, `RangeTooLarge`.
    pub async fn cutoff(&mut self, chain: &Chain, rule: &str, reference: Date) -> Result<Cutoff, CalendarError> {
        let row = self.cutoff_row(chain, rule, reference)?.clone();
        // (1) The period, or the reference date itself.
        let period = match &row.schedule {
            Some(schedule) => Some(self.period(chain, schedule, reference)?),
            None => None,
        };
        // (2) The anchor date.
        let anchor = match (row.anchor, period) {
            (crate::model::Anchor::PeriodStart, Some(p)) => p.start,
            (crate::model::Anchor::PeriodEnd, Some(p)) => p.end,
            _ => reference,
        };
        // (3) Roll it to a working day, (4) move by the offset.
        let rolled = self.roll(chain, anchor, row.roll).await?;
        let date = if row.offset == 0 {
            rolled
        } else {
            self.add_working_days(chain, rolled, i64::from(row.offset), None)
                .await?
        };
        // (5) Combine with the local time in the calendar's zone.
        let zone = chain.head().zone.clone();
        let at = tz::instant(&zone, date, row.local_time);
        Ok(Cutoff {
            at,
            period,
            anchor,
            rolled,
            zone,
        })
    }

    /// `cutoff-reached(rule, referenceDate, at)`: `at >= cutoff`.
    ///
    /// # Errors
    /// As [`Self::cutoff`].
    pub async fn cutoff_reached(
        &mut self,
        chain: &Chain,
        rule: &str,
        reference: Date,
        at: Timestamp,
    ) -> Result<bool, CalendarError> {
        Ok(at >= self.cutoff(chain, rule, reference).await?.at)
    }
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
