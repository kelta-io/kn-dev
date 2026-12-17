//! Calendars and cutoffs (kn-dev spec p10/20): working days, holidays, periods and cutoff times
//! read as effective-dated data. One evaluation core serves `POST /api/calendar-evaluations`, the
//! `calendar.*` flow tools, scheduled jobs and the formula functions.
//!
//! Nothing here names a country, a region or a holiday (rule 0): every date comes from the
//! tenant's `calendars`, `calendar-rules`, `calendar-days`, `period-schedules` and `cutoff-rules`
//! rows, read inside the caller's transaction and kept only for the request (R16).
//!
//! - [`tz`]: dates and instants in a calendar's zone, a skipped or repeated local time (R12, R13).
//! - [`periods`]: how a period schedule repeats and which period holds a date (R8).
//! - [`Evaluator`]: the operations of R10, the cutoff of R14, over a [`Store`].
//! - `pg`: the Postgres [`Store`] and the writes' own checks (chain, cycle, anchors).

pub mod error;
mod eval;
pub mod evaluate;
pub mod formula;
pub mod hooks;
pub mod model;
pub mod periods;
pub mod pg;
pub mod rescan;
pub mod settings;
pub mod slots;
pub mod tz;

pub use error::CalendarError;
pub use eval::{Cutoff, Evaluator, Limits, Rows, Store, StoreError};
pub use model::{Anchor, Calendar, Chain, CutoffRule, DayKind, Exception, Period, Roll, Schedule, Unit, WorkRule};
