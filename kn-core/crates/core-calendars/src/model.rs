//! The rows an evaluation reads, as values (spec p10/20 R1, R5, R6, R8, R9).

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use uuid::Uuid;

/// A `calendars` row (R1).
#[derive(Clone, Debug)]
pub struct Calendar {
    /// The row's id.
    pub id: Uuid,
    /// The calendar's key.
    pub key: String,
    /// Its own time zone, never inherited (R3).
    pub zone: TimeZone,
    /// The zone's IANA name.
    pub time_zone: String,
    /// The parent calendar, if any.
    pub parent: Option<Uuid>,
    /// Whether it can be evaluated.
    pub active: bool,
}

/// A calendar and its ancestors, nearest first (R3).
#[derive(Clone, Debug)]
pub struct Chain {
    /// The calendar itself first, then its parent, and so on.
    pub calendars: Vec<Calendar>,
    /// Every row of the chain's work weeks, schedules and cutoff rules, loaded once per request.
    pub work_rules: Vec<WorkRule>,
    /// The chain's period schedules.
    pub schedules: Vec<Schedule>,
    /// The chain's cutoff rules.
    pub cutoff_rules: Vec<CutoffRule>,
}

impl Chain {
    /// The evaluated calendar.
    pub fn head(&self) -> &Calendar {
        &self.calendars[0]
    }

    /// The keys of the calendars consulted, nearest first (`meta.chain`, R10).
    pub fn keys(&self) -> Vec<String> {
        self.calendars.iter().map(|c| c.key.clone()).collect()
    }

    /// The ids, nearest first.
    pub fn ids(&self) -> Vec<Uuid> {
        self.calendars.iter().map(|c| c.id).collect()
    }
}

/// A `calendar-rules` row (R5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkRule {
    /// The calendar it belongs to.
    pub calendar: Uuid,
    /// First date it covers.
    pub from: Date,
    /// Last date it covers; `None` is open-ended.
    pub to: Option<Date>,
    /// ISO weekdays 1–7 as bits 1–7.
    pub work_days: u8,
}

impl WorkRule {
    /// Whether the rule covers `date`.
    pub fn covers(&self, date: Date) -> bool {
        self.from <= date && self.to.is_none_or(|to| date <= to)
    }

    /// Whether the work week names `date`'s weekday.
    pub fn works(&self, date: Date) -> bool {
        let day = u8::try_from(date.weekday().to_monday_one_offset()).unwrap_or(0);
        self.work_days & (1 << day) != 0
    }

    /// The bit set of a list of ISO weekdays.
    pub fn bits(days: impl IntoIterator<Item = u8>) -> u8 {
        days.into_iter()
            .filter(|d| (1..=7).contains(d))
            .fold(0, |bits, d| bits | (1 << d))
    }
}

/// What a `calendar-days` row says (R6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayKind {
    /// Not a working day.
    Holiday,
    /// A working day even if the work week says no.
    Working,
}

/// A `calendar-days` row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exception {
    /// The calendar it belongs to.
    pub calendar: Uuid,
    /// The date.
    pub date: Date,
    /// Holiday or working.
    pub kind: DayKind,
}

/// A period schedule's unit (R8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// Every `every` days.
    Day,
    /// Every `every` weeks.
    Week,
    /// Every `every` months.
    Month,
    /// Every `every` years.
    Year,
}

impl Unit {
    /// The stored word.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "day" => Self::Day,
            "week" => Self::Week,
            "month" => Self::Month,
            "year" => Self::Year,
            _ => return None,
        })
    }
}

/// A `period-schedules` row (R8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// The calendar it belongs to.
    pub calendar: Uuid,
    /// Its key, unique per calendar and effective range.
    pub key: String,
    /// First date it covers.
    pub from: Date,
    /// Last date it covers.
    pub to: Option<Date>,
    /// The unit.
    pub unit: Unit,
    /// The multiple of the unit, at least 1.
    pub every: i32,
    /// The first day of one period.
    pub anchor: Date,
    /// With `Unit::Month`, the days of the month periods start on, ascending.
    pub days_of_month: Vec<u8>,
}

impl Schedule {
    /// Whether the row covers `date`.
    pub fn covers(&self, date: Date) -> bool {
        self.from <= date && self.to.is_none_or(|to| date <= to)
    }
}

/// A period: both ends inclusive dates (R8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period {
    /// The first date.
    pub start: Date,
    /// The last date.
    pub end: Date,
}

/// Where a cutoff counts from (R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// The period's first date.
    PeriodStart,
    /// The period's last date.
    PeriodEnd,
    /// The reference date itself, a rule without a schedule.
    ReferenceDate,
}

impl Anchor {
    /// The stored word.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "period-start" => Self::PeriodStart,
            "period-end" => Self::PeriodEnd,
            "reference-date" => Self::ReferenceDate,
            _ => return None,
        })
    }
}

/// How a non-working date moves to a working one (R9, R10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Roll {
    /// The next working day.
    #[default]
    Following,
    /// The previous working day.
    Preceding,
    /// The next working day unless it falls in the next month, then the previous.
    ModifiedFollowing,
}

impl Roll {
    /// The stored word.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "following" => Self::Following,
            "preceding" => Self::Preceding,
            "modified-following" => Self::ModifiedFollowing,
            _ => return None,
        })
    }
}

/// A `cutoff-rules` row (R9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutoffRule {
    /// The calendar it belongs to.
    pub calendar: Uuid,
    /// Its key, unique per calendar and effective range.
    pub key: String,
    /// First date it covers.
    pub from: Date,
    /// Last date it covers.
    pub to: Option<Date>,
    /// The period schedule's key, in the same chain.
    pub schedule: Option<String>,
    /// Where it counts from.
    pub anchor: Anchor,
    /// Working days from the rolled anchor; negative is before.
    pub offset: i32,
    /// How the anchor rolls.
    pub roll: Roll,
    /// The wall-clock time in the calendar's zone.
    pub local_time: Time,
}

impl CutoffRule {
    /// Whether the row covers `date`.
    pub fn covers(&self, date: Date) -> bool {
        self.from <= date && self.to.is_none_or(|to| date <= to)
    }
}
