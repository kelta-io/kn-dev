//! One evaluation as a request (spec p10/20 R10, R18, R19): the operation, its attributes checked
//! (`required`, `notApplicable`, a date's format), the answer as JSON. The route
//! `POST /api/calendar-evaluations` and the `calendar.*` flow tools both call [`run`], so they
//! answer the same value (R19).

use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Map, Value, json};

use crate::model::{Period, Roll};
use crate::{CalendarError, Evaluator, Store, tz};

/// The operations of R10, as named on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// `is-working-day`.
    IsWorkingDay,
    /// `roll`.
    Roll,
    /// `add-working-days`.
    AddWorkingDays,
    /// `working-days-between`.
    WorkingDaysBetween,
    /// `period`.
    Period,
    /// `periods`.
    Periods,
    /// `cutoff`.
    Cutoff,
    /// `cutoff-reached`.
    CutoffReached,
}

impl Operation {
    /// Every operation.
    pub const ALL: [Operation; 8] = [
        Operation::IsWorkingDay,
        Operation::Roll,
        Operation::AddWorkingDays,
        Operation::WorkingDaysBetween,
        Operation::Period,
        Operation::Periods,
        Operation::Cutoff,
        Operation::CutoffReached,
    ];

    /// The wire name.
    pub fn name(self) -> &'static str {
        match self {
            Self::IsWorkingDay => "is-working-day",
            Self::Roll => "roll",
            Self::AddWorkingDays => "add-working-days",
            Self::WorkingDaysBetween => "working-days-between",
            Self::Period => "period",
            Self::Periods => "periods",
            Self::Cutoff => "cutoff",
            Self::CutoffReached => "cutoff-reached",
        }
    }

    /// The operation named `text`.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.name() == text)
    }

    /// The attributes the operation needs, and those it may take (besides `calendar`).
    fn attributes(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Self::IsWorkingDay => (&["date"], &[]),
            Self::Roll => (&["date"], &["convention"]),
            Self::AddWorkingDays => (&["date", "days"], &["convention"]),
            Self::WorkingDaysBetween => (&["from", "to"], &[]),
            Self::Period => (&["schedule", "date"], &[]),
            Self::Periods => (&["schedule", "from", "to"], &["limit"]),
            Self::Cutoff => (&["rule", "referenceDate"], &[]),
            Self::CutoffReached => (&["rule", "referenceDate"], &["at"]),
        }
    }
}

/// Every attribute a request can carry: anything else is not this resource's.
const ALL_ATTRIBUTES: [&str; 13] = [
    "operation",
    "calendar",
    "date",
    "days",
    "from",
    "to",
    "limit",
    "convention",
    "schedule",
    "rule",
    "referenceDate",
    "at",
    "meta",
];

/// An answer: the value and `meta.chain`, the calendars consulted (R10).
#[derive(Clone, Debug, PartialEq)]
pub struct Evaluation {
    /// `result`.
    pub result: Value,
    /// `meta.chain`.
    pub chain: Vec<String>,
    /// Extra `meta` members (a cutoff's `period`, `anchor` and `rolled`, R14).
    pub meta: Map<String, Value>,
}

/// The attribute `name` as a present, non-null value.
fn given<'a>(attributes: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    attributes.get(name).filter(|v| !v.is_null())
}

fn text<'a>(attributes: &'a Map<String, Value>, name: &'static str) -> Result<&'a str, CalendarError> {
    match given(attributes, name) {
        Some(Value::String(s)) => Ok(s),
        Some(_) => Err(CalendarError::argument(name, "type", format!("{name} is a string"))),
        None => Err(CalendarError::argument(name, "required", format!("{name} is required"))),
    }
}

fn date(attributes: &Map<String, Value>, name: &'static str) -> Result<Date, CalendarError> {
    let value = text(attributes, name)?;
    let invalid = || CalendarError::argument(name, "invalidDate", format!("{name} is a civil date, YYYY-MM-DD"));
    if value.len() != 10 {
        return Err(invalid());
    }
    value.parse::<Date>().map_err(|_| invalid())
}

fn convention(attributes: &Map<String, Value>) -> Result<Option<Roll>, CalendarError> {
    match given(attributes, "convention") {
        None => Ok(None),
        Some(Value::String(s)) => Roll::parse(s).map(Some).ok_or_else(|| {
            CalendarError::argument(
                "convention",
                "enum",
                "convention is following, preceding or modified-following",
            )
        }),
        Some(_) => Err(CalendarError::argument("convention", "type", "convention is a string")),
    }
}

fn integer(attributes: &Map<String, Value>, name: &'static str) -> Result<i64, CalendarError> {
    match given(attributes, name) {
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| CalendarError::argument(name, "type", format!("{name} is an integer"))),
        Some(_) => Err(CalendarError::argument(name, "type", format!("{name} is an integer"))),
        None => Err(CalendarError::argument(name, "required", format!("{name} is required"))),
    }
}

fn period_json(period: Period) -> Value {
    json!({"start": period.start.to_string(), "end": period.end.to_string()})
}

/// Checks `attributes` against `operation`'s table: what it needs is there (`required`), nothing
/// else but `calendar` is (`notApplicable`, R18).
///
/// # Errors
/// The first attribute (in the table's order) that fails.
pub fn check(operation: Operation, attributes: &Map<String, Value>) -> Result<(), CalendarError> {
    let (required, optional) = operation.attributes();
    for name in required {
        if given(attributes, name).is_none() {
            return Err(CalendarError::argument(name, "required", format!("{name} is required")));
        }
    }
    for name in ALL_ATTRIBUTES {
        if matches!(name, "operation" | "calendar" | "meta") {
            continue;
        }
        if given(attributes, name).is_some() && !required.contains(&name) && !optional.contains(&name) {
            return Err(CalendarError::argument(
                name,
                "notApplicable",
                format!("{name} is not used by {}", operation.name()),
            ));
        }
    }
    Ok(())
}

/// Evaluates one request. `default_calendar` is `calendar.default` at the caller's node (R2);
/// `now` is the request's start time, `at`'s default (R15).
///
/// # Errors
/// An argument refusal, or what the operation answers.
pub async fn run<S: Store>(
    evaluator: &mut Evaluator<S>,
    operation: Operation,
    attributes: &Map<String, Value>,
    default_calendar: Option<&str>,
    now: Timestamp,
) -> Result<Evaluation, CalendarError> {
    check(operation, attributes)?;
    // Read every argument before any row is read: a bad one is a 400 whatever the data says.
    let calendar = match given(attributes, "calendar") {
        Some(Value::String(key)) => key.as_str(),
        Some(_) => return Err(CalendarError::argument("calendar", "type", "calendar is a string")),
        None => default_calendar.ok_or(CalendarError::NotSpecified)?,
    };
    let mut meta = Map::new();
    let result;
    match operation {
        Operation::IsWorkingDay => {
            let date = date(attributes, "date")?;
            let chain = evaluator.chain(calendar).await?;
            result = Value::Bool(evaluator.is_working_day(&chain, date).await?);
            return Ok(done(&chain, result, meta));
        }
        Operation::Roll => {
            let date = date(attributes, "date")?;
            let convention = convention(attributes)?.unwrap_or_default();
            let chain = evaluator.chain(calendar).await?;
            result = Value::String(evaluator.roll(&chain, date, convention).await?.to_string());
            return Ok(done(&chain, result, meta));
        }
        Operation::AddWorkingDays => {
            let date = date(attributes, "date")?;
            let days = integer(attributes, "days")?;
            let convention = convention(attributes)?;
            let chain = evaluator.chain(calendar).await?;
            result = Value::String(
                evaluator
                    .add_working_days(&chain, date, days, convention)
                    .await?
                    .to_string(),
            );
            return Ok(done(&chain, result, meta));
        }
        Operation::WorkingDaysBetween => {
            let (from, to) = (date(attributes, "from")?, date(attributes, "to")?);
            let chain = evaluator.chain(calendar).await?;
            result = json!(evaluator.working_days_between(&chain, from, to).await?);
            return Ok(done(&chain, result, meta));
        }
        Operation::Period => {
            let schedule = text(attributes, "schedule")?;
            let date = date(attributes, "date")?;
            let chain = evaluator.chain(calendar).await?;
            result = period_json(evaluator.period(&chain, schedule, date)?);
            return Ok(done(&chain, result, meta));
        }
        Operation::Periods => {
            let schedule = text(attributes, "schedule")?;
            let (from, to) = (date(attributes, "from")?, date(attributes, "to")?);
            let max = evaluator.limits().max_list;
            let limit = match given(attributes, "limit") {
                None => max,
                Some(_) => {
                    let limit = integer(attributes, "limit")?;
                    u32::try_from(limit)
                        .ok()
                        .filter(|l| (1..=max).contains(l))
                        .ok_or_else(|| {
                            CalendarError::argument("limit", "range", format!("limit is 1 to {max}"))
                        })?
                }
            };
            let chain = evaluator.chain(calendar).await?;
            let list = evaluator.periods(&chain, schedule, from, to, limit)?;
            result = Value::Array(list.into_iter().map(period_json).collect());
            return Ok(done(&chain, result, meta));
        }
        Operation::Cutoff | Operation::CutoffReached => {}
    }
    let rule = text(attributes, "rule")?;
    let reference = date(attributes, "referenceDate")?;
    let at = match (operation, given(attributes, "at")) {
        (Operation::CutoffReached, Some(_)) => Some(tz::parse_instant("at", text(attributes, "at")?)?),
        _ => None,
    };
    let chain = evaluator.chain(calendar).await?;
    let cutoff = evaluator.cutoff(&chain, rule, reference).await?;
    meta.insert("anchor".into(), Value::String(cutoff.anchor.to_string()));
    meta.insert("rolled".into(), Value::String(cutoff.rolled.to_string()));
    if let Some(period) = cutoff.period {
        meta.insert("period".into(), period_json(period));
    }
    let result = if operation == Operation::Cutoff {
        let (instant, utc) = tz::both(&cutoff.zone, cutoff.at);
        json!({"instant": instant, "utc": utc})
    } else {
        Value::Bool(at.unwrap_or(now) >= cutoff.at)
    };
    Ok(done(&chain, result, meta))
}

fn done(chain: &crate::Chain, result: Value, meta: Map<String, Value>) -> Evaluation {
    Evaluation {
        result,
        chain: chain.keys(),
        meta,
    }
}

/// `calendar.cutoff` (R19): `{instant, utc, reached, period}`, `reached` judged at `at` (the
/// step's start by default, R15).
///
/// # Errors
/// As [`run`].
pub async fn run_tool_cutoff<S: Store>(
    evaluator: &mut Evaluator<S>,
    attributes: &Map<String, Value>,
    default_calendar: Option<&str>,
    step_start: Timestamp,
) -> Result<Evaluation, CalendarError> {
    // The tool takes `at` too: the same table as `cutoff-reached`, with the cutoff's answer.
    check(Operation::CutoffReached, attributes)?;
    let calendar = match given(attributes, "calendar") {
        Some(Value::String(key)) => key.as_str(),
        Some(_) => return Err(CalendarError::argument("calendar", "type", "calendar is a string")),
        None => default_calendar.ok_or(CalendarError::NotSpecified)?,
    };
    let rule = text(attributes, "rule")?;
    let reference = date(attributes, "referenceDate")?;
    let at = match given(attributes, "at") {
        Some(_) => tz::parse_instant("at", text(attributes, "at")?)?,
        None => step_start,
    };
    let chain = evaluator.chain(calendar).await?;
    let cutoff = evaluator.cutoff(&chain, rule, reference).await?;
    let (instant, utc) = tz::both(&cutoff.zone, cutoff.at);
    let mut meta = Map::new();
    meta.insert("anchor".into(), Value::String(cutoff.anchor.to_string()));
    meta.insert("rolled".into(), Value::String(cutoff.rolled.to_string()));
    let period = cutoff.period.map_or(Value::Null, period_json);
    let result = json!({"instant": instant, "utc": utc, "reached": at >= cutoff.at, "period": period});
    Ok(done(&chain, result, meta))
}
