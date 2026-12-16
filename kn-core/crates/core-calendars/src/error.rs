//! Why an evaluation is refused (spec p10/20 R7, R11, R17).

use jiff::civil::Date;

/// A calendar evaluation's refusal.
#[derive(Debug, thiserror::Error)]
pub enum CalendarError {
    /// `422 CALENDAR_NOT_DEFINED` (R7): no rule of the chain covers the date. Never a guess.
    #[error("calendar {calendar} has no work week covering {date}")]
    NotDefined {
        /// The calendar's key.
        calendar: String,
        /// The date nothing covers.
        date: Date,
    },
    /// `422 CALENDAR_NO_WORKING_DAY` (R11): a search found no working day within the shift bound.
    #[error("calendar {calendar} has no working day within {limit} days of {from}")]
    NoWorkingDay {
        /// The calendar's key.
        calendar: String,
        /// Where the search started.
        from: Date,
        /// `calendar.max-shift-days`.
        limit: u32,
    },
    /// `400 calendarRangeTooLarge` (R11): the walk is longer than `calendar.max-range-days`.
    #[error("the evaluation would look at more than {limit} days")]
    RangeTooLarge {
        /// `calendar.max-range-days`.
        limit: u32,
    },
    /// `400 reference` (R17): no active calendar has the key.
    #[error("no active calendar has the key {0}")]
    UnknownCalendar(String),
    /// `400 reference` (R17): no period schedule of the chain has the key.
    #[error("no period schedule has the key {0}")]
    UnknownSchedule(String),
    /// `400 reference` (R17): no cutoff rule of the chain has the key.
    #[error("no cutoff rule has the key {0}")]
    UnknownRule(String),
    /// `400 calendarNotSpecified` (R2): no calendar was named and `calendar.default` is empty.
    #[error("no calendar was named and calendar.default is not set")]
    NotSpecified,
    /// `400` on one argument: the field, its constraint code and a message.
    #[error("{message}")]
    Argument {
        /// The argument's name.
        field: &'static str,
        /// The constraint code (`required`, `notApplicable`, `invalid`, …).
        code: &'static str,
        /// What is wrong.
        message: String,
    },
    /// The data layer failed (a busy database, a decode error): not the caller's fault.
    #[error("calendar data could not be read: {0}")]
    Store(#[source] crate::eval::StoreError),
}

impl CalendarError {
    /// An argument refusal.
    pub fn argument(field: &'static str, code: &'static str, message: impl Into<String>) -> Self {
        Self::Argument {
            field,
            code,
            message: message.into(),
        }
    }

    /// The flow error name of a refusal (R19), `None` for one a flow never sees as its own.
    pub fn flow_name(&self) -> Option<&'static str> {
        match self {
            Self::NotDefined { .. } => Some("Calendar.NotDefined"),
            Self::NoWorkingDay { .. } => Some("Calendar.NoWorkingDay"),
            Self::RangeTooLarge { .. } => Some("Calendar.RangeTooLarge"),
            Self::UnknownCalendar(_) | Self::UnknownSchedule(_) | Self::UnknownRule(_) | Self::NotSpecified => {
                Some("Calendar.Unknown")
            }
            Self::Argument { .. } | Self::Store(_) => None,
        }
    }
}
