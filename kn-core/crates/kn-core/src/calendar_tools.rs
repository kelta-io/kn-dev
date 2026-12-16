//! The flow tools `calendar.*` (kn-dev spec p10/20 R19, R20): each is the matching operation of
//! [`core_calendars::evaluate`] over the step's own transaction, so a tool and the route
//! `POST /api/calendar-evaluations` answer the same value.
//!
//! The rows are read in the step's savepoint, at the node the run's job binds, and nothing is
//! written. `at` defaults to the instant the attempt started (R15). A refusal is a catchable flow
//! error named by [`CalendarError::flow_name`].

use std::sync::Arc;

use core_calendars::evaluate::{self, Operation};
use core_calendars::pg::PgStore;
use core_calendars::{CalendarError, Evaluator, Limits};
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::{Map, Value};

/// The tools' keys and the operation each runs; `calendar.cutoff` is the one with its own answer.
pub const KEYS: [&str; 6] = [
    "calendar.is-working-day",
    "calendar.roll",
    "calendar.add-working-days",
    "calendar.working-days-between",
    "calendar.period",
    "calendar.cutoff",
];

/// The setting that names the calendar a caller gets when it names none (R2).
const DEFAULT: &str = "calendar.default";

#[derive(Clone, Copy)]
enum Kind {
    Operation(Operation),
    Cutoff,
}

/// The tool of `key`, one of [`KEYS`].
///
/// # Panics
/// On a key that is not one of [`KEYS`].
pub fn tool(key: &str, settings: Settings) -> Arc<dyn StepTool> {
    let kind = match key {
        "calendar.is-working-day" => Kind::Operation(Operation::IsWorkingDay),
        "calendar.roll" => Kind::Operation(Operation::Roll),
        "calendar.add-working-days" => Kind::Operation(Operation::AddWorkingDays),
        "calendar.working-days-between" => Kind::Operation(Operation::WorkingDaysBetween),
        "calendar.period" => Kind::Operation(Operation::Period),
        "calendar.cutoff" => Kind::Cutoff,
        other => panic!("{other} is not a calendar tool"),
    };
    Arc::new(CalendarTool { kind, settings })
}

struct CalendarTool {
    kind: Kind,
    settings: Settings,
}

struct Call {
    kind: Kind,
    settings: Settings,
    attributes: Map<String, Value>,
    started: jiff::Timestamp,
}

impl StepTool for CalendarTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let attributes = call
                .parameters
                .as_object()
                .cloned()
                .ok_or_else(|| FlowError::new(errors::PARAMETERS_INVALID, "the parameters are an object"))?;
            let prepared: Box<dyn Prepared + 'a> = Box::new(Call {
                kind: self.kind,
                settings: self.settings.clone(),
                attributes,
                started: jiff::Timestamp::now(),
            });
            Ok(prepared)
        }
        .boxed()
    }
}

fn refused(error: CalendarError) -> FlowError {
    match error.flow_name() {
        Some(name) => FlowError::new(name, error.to_string()),
        None => match error {
            // An argument the flow wrote wrongly is its parameters' fault, not a calendar's.
            CalendarError::Argument { message, .. } => FlowError::new(errors::PARAMETERS_INVALID, message),
            other => FlowError::new(errors::TASK_FAILED, other.to_string()),
        },
    }
}

impl Prepared for Call {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let unavailable = |_| FlowError::new(errors::TASK_FAILED, "calendar settings could not be read");
            let tenant = tx.tenant();
            let limits = Limits::of(&self.settings, tenant).await;
            let view = self.settings.tenant(tenant).await.map_err(unavailable)?;
            let node = tx.node();
            let path = core_settings::nodes::path_in(tx, node)
                .await
                .map_err(|_| FlowError::new(errors::TASK_FAILED, "the run's node could not be read"))?
                .unwrap_or_default();
            let default: Option<String> = view.with_nodes(path).get_or(DEFAULT, None);
            let mut evaluator = Evaluator::new(PgStore::new(tx), limits);
            let answer = match self.kind {
                Kind::Operation(operation) => {
                    evaluate::run(
                        &mut evaluator,
                        operation,
                        &self.attributes,
                        default.as_deref(),
                        self.started,
                    )
                    .await
                }
                Kind::Cutoff => {
                    evaluate::run_tool_cutoff(&mut evaluator, &self.attributes, default.as_deref(), self.started).await
                }
            }
            .map_err(refused)?;
            Ok(StepAnswer {
                output: answer.result,
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}
