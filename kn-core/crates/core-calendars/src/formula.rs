//! The calendar functions of the formula language (kn-dev spec p10/20 R25-R27): `ISWORKINGDAY`,
//! `ADDWORKINGDAYS`, `ROLLDATE`, `WORKINGDAYSBETWEEN` and `CUTOFFREACHED` read their calendar
//! through the same evaluation core as `POST /api/calendar-evaluations`, under the request's own
//! transaction. A validation rule and the condition of a seal rule are the only formula surfaces
//! that compile them (R26).

use core_formula::{CalendarCall, CalendarFn, HostAnswer};
use core_metadata::lookups::CalendarReader;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::{Map, Value};

use crate::evaluate::{self, Operation};
use crate::pg::PgStore;
use crate::settings::DEFAULT;
use crate::{CalendarError, Evaluator, Limits};

/// The reader the formula engine's host asks.
#[derive(Clone, Debug)]
pub struct FormulaCalendars {
    settings: Settings,
}

impl FormulaCalendars {
    /// A reader that resolves `calendar.default` and the limits through `settings`.
    pub fn new(settings: Settings) -> Self {
        Self { settings }
    }
}

/// The operation and attributes of one call (R10).
fn request(call: &CalendarCall) -> (Operation, Map<String, Value>) {
    let mut attributes = Map::new();
    let operation = match call.function {
        CalendarFn::IsWorkingDay => {
            attributes.insert("date".into(), call.first.clone());
            Operation::IsWorkingDay
        }
        CalendarFn::AddWorkingDays => {
            attributes.insert("date".into(), call.first.clone());
            attributes.insert("days".into(), call.second.clone());
            Operation::AddWorkingDays
        }
        CalendarFn::RollDate => {
            attributes.insert("date".into(), call.first.clone());
            attributes.insert("convention".into(), call.second.clone());
            Operation::Roll
        }
        CalendarFn::WorkingDaysBetween => {
            attributes.insert("from".into(), call.first.clone());
            attributes.insert("to".into(), call.second.clone());
            Operation::WorkingDaysBetween
        }
        CalendarFn::CutoffReached => {
            attributes.insert("rule".into(), call.first.clone());
            attributes.insert("referenceDate".into(), call.second.clone());
            attributes.insert("at".into(), Value::String(call.at.clone()));
            Operation::CutoffReached
        }
    };
    if let Some(calendar) = &call.calendar {
        attributes.insert("calendar".into(), Value::String(calendar.clone()));
    }
    (operation, attributes)
}

/// The formula error code of a refusal: stable, and free of any value.
fn code(error: &CalendarError) -> &'static str {
    match error {
        CalendarError::NotDefined { .. } | CalendarError::NoWorkingDay { .. } => "CALENDAR_NOT_DEFINED",
        CalendarError::RangeTooLarge { .. } => "CALENDAR_LIMIT",
        CalendarError::UnknownCalendar(_)
        | CalendarError::UnknownSchedule(_)
        | CalendarError::UnknownRule(_)
        | CalendarError::NotSpecified => "CALENDAR_UNKNOWN",
        CalendarError::Argument { .. } => "CALENDAR_ARGUMENT",
        CalendarError::Store(_) => "CALENDAR_UNAVAILABLE",
    }
}

impl CalendarReader for FormulaCalendars {
    fn read<'a, 'b>(&'a self, tx: &'a mut TenantTx<'b>, call: &'a CalendarCall) -> BoxFuture<'a, HostAnswer>
    where
        'b: 'a,
    {
        async move {
            let (operation, attributes) = request(call);
            let Ok(now) = call.at.parse::<jiff::Timestamp>() else {
                return HostAnswer::Failed("CALENDAR_ARGUMENT");
            };
            let tenant = tx.tenant();
            let limits = Limits::of(&self.settings, tenant).await;
            // R2: `calendar.default` at the write's node (the nearest node's value wins).
            let node = tx.node();
            let default = match self.settings.tenant(tenant).await {
                Ok(view) => {
                    let path = core_settings::nodes::path_in(tx, node)
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    view.with_nodes(path).get_or::<Option<String>>(DEFAULT, None)
                }
                Err(_) => None,
            };
            let mut evaluator = Evaluator::new(PgStore::new(tx), limits);
            match evaluate::run(&mut evaluator, operation, &attributes, default.as_deref(), now).await {
                Ok(answer) => HostAnswer::Found(answer.result),
                Err(error) => HostAnswer::Failed(code(&error)),
            }
        }
        .boxed()
    }

    fn exists<'a, 'b>(&'a self, tx: &'a mut TenantTx<'b>, key: &'a str) -> BoxFuture<'a, bool>
    where
        'b: 'a,
    {
        async move {
            let mut evaluator = Evaluator::new(PgStore::new(tx), Limits::default());
            evaluator.chain(key).await.is_ok()
        }
        .boxed()
    }
}
