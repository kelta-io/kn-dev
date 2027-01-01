//! A run (kn-dev spec p11/01 R24–R40): a checked definition, the reader's choices and the
//! statements' answers, made into `report-result.v1`.
//!
//! The host runs the statements: [`Reads`] has one method per kind (R43), each on the caller's one
//! snapshot (R25). A statement names only what a [`crate::check`] admitted for this caller.

use std::collections::BTreeSet;

use core_query::report::{Extent, Group, Groups, Pick, Records, Row, Top};
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::access::Facts;
use crate::model::{DateRange, ParameterType};
use crate::params::{self, ParameterProblem, Values};
use crate::problem;
use crate::sound::{Body, Dataset, Hidden, Sound, Stop};
use crate::{blend, filter, plan};

/// Why a statement gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped<E> {
    /// The run's time ended (R40).
    TimedOut,
    /// The host failed.
    Failed(E),
}

/// The values whose labels a table prints (R35).
#[derive(Clone, Debug, PartialEq)]
pub struct Labels {
    /// The collection that holds the field.
    pub collection: String,
    /// The field.
    pub field: String,
    /// The values, `null` for the empty group.
    pub values: Vec<Value>,
}

/// The statements of a run, each under the caller's scopes and on one snapshot.
pub trait Reads: Send {
    /// The host's error.
    type Error: Send;

    /// The smallest and largest value of dates.
    fn extent<'a>(&'a mut self, extent: &'a Extent) -> Answer<'a, Vec<Option<(String, String)>>, Self::Error>;

    /// The first outermost groups, in order.
    fn top<'a>(&'a mut self, top: &'a Top) -> Answer<'a, Vec<Pick>, Self::Error>;

    /// The groups; those a limit left out too ("Other").
    fn groups<'a>(&'a mut self, groups: &'a Groups) -> Answer<'a, Vec<Group>, Self::Error>;

    /// The rows of a detail list.
    fn records<'a>(&'a mut self, records: &'a Records) -> Answer<'a, Vec<Row>, Self::Error>;

    /// The labels, one per value, in the caller's language.
    fn labels<'a>(&'a mut self, labels: &'a [Labels]) -> Answer<'a, Vec<Vec<String>>, Self::Error>;
}

/// A statement's answer to come.
pub type Answer<'a, T, E> = BoxFuture<'a, Result<T, Stopped<E>>>;

/// Why a run gave no result at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError<E> {
    /// The parameters are refused.
    Parameters(Vec<ParameterProblem>),
    /// A dataset asked for by place that the report does not have.
    UnknownDataset(usize),
    /// The member of a drill request that names no cell of the report (kn-dev spec p11/02 R30).
    Cell(&'static str),
    /// The host failed.
    Failed(E),
}

/// What a dataset became.
#[derive(Clone, Debug)]
pub(crate) enum Outcome {
    Table(Box<plan::Table>),
    List(plan::List),
    Refused,
    NoAccess,
    TooLarge(u64),
    TimedOut,
}

impl From<Stop> for Outcome {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::NoAccess => Outcome::NoAccess,
            Stop::Refused => Outcome::Refused,
        }
    }
}

/// How a run went, for the host's metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct Ran {
    /// `report-result.v1`.
    pub result: Value,
    /// Whether the run's time ended before its work.
    pub timed_out: bool,
}

/// Runs the datasets `asked` names (every one for `None`) and what they blend.
pub async fn run<R: Reads>(
    sound: &Sound,
    given: &Map<String, Value>,
    asked: Option<&[String]>,
    facts: &Facts,
    reads: &mut R,
) -> Result<Ran, RunError<R::Error>> {
    let ran = noting(sound, given, asked, facts, reads, None).await?;
    Ok(ran.0)
}

/// [`run`], and the facts of a summary (kn-dev spec p11/03 R30, R31): made with the run, so the
/// words are about the figures beside them.
pub async fn noting<R: Reads>(
    sound: &Sound,
    given: &Map<String, Value>,
    asked: Option<&[String]>,
    facts: &Facts,
    reads: &mut R,
    rules: Option<&crate::facts::Rules>,
) -> Result<(Ran, Option<crate::facts::Gathered>), RunError<R::Error>> {
    let values = params::chosen(&sound.parameters, given).map_err(RunError::Parameters)?;
    let printed = printed(sound, asked)?;
    let (outcomes, timed_out) = outcomes(sound, &printed, &values, facts, reads).await?;
    let gathered = rules.map(|rules| crate::facts::gather(sound, &printed, &outcomes, facts, rules));
    let datasets: Vec<Value> = printed
        .iter()
        .filter_map(|place| Some(written(&sound.datasets[*place], outcomes[*place].as_ref()?)))
        .collect();
    let ran = Ran {
        result: json!({
            "ranAt": facts.clock.now.to_string(),
            "timeZone": facts.clock.time_zone,
            "parameters": used(sound, &values, facts),
            "datasets": datasets,
        }),
        timed_out,
    };
    Ok((ran, gathered))
}

/// What [`run`] refuses before its first statement (kn-dev spec p11/02 R27): a run that waits in a
/// queue answers it at once.
pub fn admits<E>(
    sound: &Sound,
    given: &Map<String, Value>,
    asked: Option<&[String]>,
    facts: &Facts,
) -> Result<(), RunError<E>> {
    let values = params::chosen(&sound.parameters, given).map_err(RunError::Parameters)?;
    let needed = needed(sound, &printed(sound, asked)?);
    let problems = unfit(sound, &needed, &values, facts);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(RunError::Parameters(problems))
    }
}

/// The values a run of `sound` with `given` uses, as its result names them: defaults included, and a
/// date range with its ends (kn-dev spec p11/07 R5).
pub fn values(sound: &Sound, given: &Map<String, Value>, facts: &Facts) -> Result<Value, Vec<ParameterProblem>> {
    Ok(used(sound, &params::chosen(&sound.parameters, given)?, facts))
}

/// The places of the datasets `asked` names, every one for `None`.
pub(crate) fn printed<E>(sound: &Sound, asked: Option<&[String]>) -> Result<BTreeSet<usize>, RunError<E>> {
    let Some(keys) = asked else {
        return Ok((0..sound.datasets.len()).collect());
    };
    keys.iter()
        .enumerate()
        .map(|(i, key)| {
            let place = sound.datasets.iter().position(|dataset| dataset.key == *key);
            place.ok_or(RunError::UnknownDataset(i))
        })
        .collect()
}

/// `printed` and the datasets they blend.
fn needed(sound: &Sound, printed: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut needed = printed.clone();
    for place in printed {
        if let Body::Blend(blend) = &sound.datasets[*place].body {
            needed.extend(blend.of.iter().copied());
        }
    }
    needed
}

/// What the datasets `printed` and those they blend became, and whether the time ended.
pub(crate) async fn outcomes<R: Reads>(
    sound: &Sound,
    printed: &BTreeSet<usize>,
    values: &Values,
    facts: &Facts,
    reads: &mut R,
) -> Result<(Vec<Option<Outcome>>, bool), RunError<R::Error>> {
    let needed = needed(sound, printed);
    let problems = unfit(sound, &needed, values, facts);
    if !problems.is_empty() {
        return Err(RunError::Parameters(problems));
    }

    let mut outcomes: Vec<Option<Outcome>> = sound.datasets.iter().map(|_| None).collect();
    let mut timed_out = false;
    for place in &needed {
        let answer = match &sound.datasets[*place].body {
            Body::Blend(_) => continue,
            Body::Groups(Err(stop)) | Body::Records(Err(stop)) => Ok((*stop).into()),
            // The transaction is gone with the statement that ran out of time.
            _ if timed_out => Ok(Outcome::TimedOut),
            Body::Groups(Ok(groups)) => plan::groups(groups, &plan::Narrowed::default(), values, facts, reads).await,
            Body::Records(Ok(records)) => plan::records(records, values, facts, reads).await,
        };
        outcomes[*place] = Some(match answer {
            Ok(outcome) => outcome,
            Err(Stopped::TimedOut) => {
                timed_out = true;
                Outcome::TimedOut
            }
            Err(Stopped::Failed(error)) => return Err(RunError::Failed(error)),
        });
    }
    for place in printed {
        if let Body::Blend(blended) = &sound.datasets[*place].body {
            outcomes[*place] = Some(blend::blend(blended, &outcomes, facts));
        }
    }
    Ok((outcomes, timed_out))
}

/// The parameters whose value a condition cannot take: judged before anything runs, so an answer
/// never depends on which dataset came first.
fn unfit(sound: &Sound, needed: &BTreeSet<usize>, values: &Values, facts: &Facts) -> Vec<ParameterProblem> {
    let bind = filter::Bind {
        values,
        clock: &facts.clock,
        in_max: facts.limits.in_max,
        compare: None,
    };
    let mut keys = BTreeSet::new();
    for place in needed {
        for tree in plan::trees(&sound.datasets[*place].body) {
            let mut leaves = Vec::new();
            tree.leaves(&mut leaves);
            for leaf in leaves {
                if let (Err(_), crate::model::Operand::Param(key)) = (leaf.bind(bind), &leaf.value) {
                    keys.insert(key.clone());
                }
            }
        }
    }
    keys.into_iter().map(ParameterProblem::Invalid).collect()
}

/// The values used, defaults included, a date range with its resolved ends.
fn used(sound: &Sound, values: &Values, facts: &Facts) -> Value {
    let mut out = Map::new();
    for parameter in &sound.parameters {
        let value = values.get(&parameter.key).cloned().flatten().unwrap_or(Value::Null);
        let value = match DateRange::read(&value).filter(|_| parameter.kind == ParameterType::DateRange) {
            Some(range) => {
                let mut shown = value.as_object().cloned().unwrap_or_default();
                if let Some(window) = filter::window(&range, true, &facts.clock, None) {
                    shown.insert("from".into(), json!(window.from));
                    shown.insert("to".into(), json!(window.to));
                }
                Value::Object(shown)
            }
            None => value,
        };
        out.insert(parameter.key.clone(), value);
    }
    Value::Object(out)
}

pub(crate) fn hidden(hidden: Hidden) -> Value {
    json!({"rows": hidden.rows, "columns": hidden.columns, "values": hidden.values})
}

/// A dataset of `report-result.v1`.
fn written(dataset: &Dataset, outcome: &Outcome) -> Value {
    let kind = match dataset.body {
        Body::Groups(_) => "groups",
        Body::Records(_) => "records",
        Body::Blend(_) => "blend",
    };
    written_as(dataset, kind, outcome)
}

/// [`written`] as a dataset of kind `kind`.
pub(crate) fn written_as(dataset: &Dataset, kind: &str, outcome: &Outcome) -> Value {
    let mut out = Map::new();
    out.insert("key".into(), json!(dataset.key));
    if let Some(title) = &dataset.title {
        out.insert("title".into(), json!(title));
    }
    out.insert("kind".into(), json!(kind));
    let mut stopped = |status: &str| out.insert("status".into(), json!(status));
    match outcome {
        Outcome::Table(table) => {
            stopped("ok");
            table.write(&mut out);
        }
        Outcome::List(list) => {
            stopped("ok");
            list.write(&mut out);
        }
        Outcome::Refused => {
            stopped("refused");
            out.insert("reason".into(), json!("HIDDEN_FIELD_DECIDES"));
        }
        Outcome::NoAccess => {
            stopped("noAccess");
        }
        Outcome::TooLarge(limit) => {
            stopped("tooLarge");
            out.insert("meta".into(), json!({"limit": limit}));
            out.insert("hint".into(), json!(problem::TOO_LARGE_HINT));
        }
        Outcome::TimedOut => {
            stopped("timedOut");
            out.insert("hint".into(), json!(problem::TIMED_OUT_HINT));
        }
    }
    Value::Object(out)
}
