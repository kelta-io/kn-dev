//! The flow tools `report.run` and `report.send` (kn-dev spec p11/07 R15 to R18). **Security path.**
//! Both act as the run's person, at the run's node: [`run`](RUN) reads a workspace report as they
//! would and answers its figures to the flow; [`send`](SEND) begins one run of the delivery spec
//! ([`super::schedules::flow_sends`]) in the step's own commit.
//!
//! Like `document.generate`, both need `flowAccess` `read` on every collection whose fields the
//! report reads, asked at every run; for a literal name also when the flow is saved
//! ([`literal_report`]). A flow never branches on a figure that is missing: a dataset the person may
//! not read, one that is too large and one that ran out of time are errors.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_api::error::ApiError;
use core_api::records::Gate as _;
use core_authz::records::Identity;
use core_documents::templates::Model;
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_metadata::hooks::HookContext;
use core_metadata::store::Tx;
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use core_reporting::Halt;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_settings::View;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::concurrency::{Limits, Runs};
use super::facts::Counted;
use super::schedules::flow_sends;
use super::{Definition, Ready, Records, bound, broken, internal, live_until, measured, ready, refused};
use crate::record_tools;

/// Answers the figures of a report to the flow.
pub const RUN: &str = "report.run";
/// Sends a report to people.
pub const SEND: &str = "report.send";

/// No workspace report of this name that the run's person may open.
const NOT_FOUND: &str = "Report.NotFound";
/// A permission, a collection without flow access, or a run that someone else started for them.
pub(super) const FORBIDDEN: &str = "Report.Forbidden";
/// The report no longer fits the collections it reads.
const INVALID: &str = "Report.Invalid";
/// A value the report's parameters, or this tool, do not take.
pub(super) const PARAMETERS_INVALID: &str = "Report.ParametersInvalid";
/// More groups than a report may have, or an answer over [`MOST_BYTES`].
const TOO_LARGE: &str = "Report.TooLarge";
/// The report took longer than a run that someone waits for may.
const TIMED_OUT: &str = "Report.TimedOut";
/// No place to run in, or the tenant's admission is spent: retried by the row's default `retry`.
const BUSY: &str = "Report.Busy";
/// The workspace's flows sent as many reports in a day as they may.
pub(super) const LIMIT_REACHED: &str = "Report.LimitReached";

const MAX_GROUPS: &str = "reports.flow.max-groups";
/// The most an answer holds: it stays in the flow's run.
const MOST_BYTES: usize = 64 * 1024;
const TOO_SLOW: &str = "The report took too long. Narrow it, or send it with report.send, which waits for it.";

/// Both tools over `records`; `runs` are the runs of this process, whose places they share.
pub fn tools(records: &Records, runs: &Arc<Runs>) -> [(&'static str, Arc<dyn StepTool>); 2] {
    let tool = |sends: bool| -> Arc<dyn StepTool> {
        Arc::new(ReportTool {
            records: records.clone(),
            runs: runs.clone(),
            sends,
        })
    };
    [(RUN, tool(false)), (SEND, tool(true))]
}

struct ReportTool {
    records: Records,
    runs: Arc<Runs>,
    sends: bool,
}

/// An answer that needs nothing of the step's transaction.
struct Answered(Value);

impl Prepared for Answered {
    fn call<'t, 'db>(self: Box<Self>, _tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            Ok(StepAnswer {
                output: self.0,
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}

impl StepTool for ReportTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let asked = Asked::read(call.parameters)?;
            let acting = acting(&self.records, &call).await?;
            let ends = live_until(&acting.view).min(call.deadline);
            let work = async {
                let prepared: Box<dyn Prepared + 'a> = if self.sends {
                    Box::new(flow_sends::admit(&self.records, &call, acting, asked).await?)
                } else {
                    Box::new(Answered(figures(&self.records, &self.runs, acting, asked, ends).await?))
                };
                Ok(prepared)
            };
            tokio::time::timeout_at(ends, work)
                .await
                .map_err(|_| FlowError::new(TIMED_OUT, TOO_SLOW))?
        }
        .boxed()
    }
}

/// The members of a call: the report's name, its values, and the rest.
pub(super) struct Asked {
    pub(super) report: String,
    pub(super) parameters: Map<String, Value>,
    pub(super) rest: Map<String, Value>,
}

/// A member of a call that does not fit.
pub(super) fn wrong(member: &str, detail: &str) -> FlowError {
    FlowError::new(PARAMETERS_INVALID, format!("{member}: {detail}"))
}

impl Asked {
    fn read(given: &Value) -> Result<Asked, FlowError> {
        let mut rest = given.as_object().cloned().unwrap_or_default();
        let Some(Value::String(report)) = rest.remove("report") else {
            return Err(wrong("report", "name a report of the workspace"));
        };
        let parameters = match rest.remove("parameters") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(parameters)) => parameters,
            Some(_) => return Err(wrong("parameters", "these are an object, by key")),
        };
        Ok(Asked {
            report,
            parameters,
            rest,
        })
    }
}

/// The person a call acts as, once the tenant's admission let it in.
pub(super) struct Acting {
    pub(super) user: Uuid,
    pub(super) identity: Identity,
    pub(super) view: View,
}

/// R18: a run acts only as a person of its own workspace.
async fn acting(records: &Records, call: &ToolCall<'_>) -> Result<Acting, FlowError> {
    let found = call.actor.and_then(|user| {
        // Kn-dev spec p9/06 R18, R32: at the run's node, as its assignment there.
        let binding = call.context.and_then(|context| {
            context.assignment().map(|assignment| kn_service::assertion::Binding {
                node: context.node(),
                assignment,
            })
        });
        let tenant = call.tenant.id();
        let identity = record_tools::run_identity_for_documents(records, tenant, user, call.actor_via, binding)?;
        Some((user, identity))
    });
    let (user, identity) =
        found.ok_or_else(|| FlowError::new(record_tools::ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
    let node = call
        .context
        .filter(|context| !context.is_system())
        .map(|context| context.node());
    let spent = record_tools::spend(records, call.tenant, user, node).await;
    spent.map_err(|mut busy| {
        BUSY.clone_into(&mut busy.name);
        busy
    })?;
    core_api::records::tool_ready(records, &identity)
        .await
        .map_err(|error| refusal(&error))?;
    let view = records.settings().tenant(call.tenant.id()).await;
    let view = view.map_err(|_| FlowError::new(BUSY, "the settings cannot be read"))?;
    Ok(Acting { user, identity, view })
}

/// A refusal of the report engine as the flow reads it (R16).
pub(super) fn refusal(error: &ApiError) -> FlowError {
    let mut told = record_tools::refusal(error);
    let name = match (error.status().as_u16(), error.code()) {
        (_, "REPORT_INVALID") => INVALID,
        (_, "QUERY_TIMEOUT") => TIMED_OUT,
        (401, _) => record_tools::ACTOR_UNAVAILABLE,
        (403, _) => FORBIDDEN,
        (404, _) => NOT_FOUND,
        (429 | 503, _) => BUSY,
        (400..=499, _) => PARAMETERS_INVALID,
        _ => errors::TASK_FAILED,
    };
    name.clone_into(&mut told.name);
    if name == TIMED_OUT {
        told.cause = Some(TOO_SLOW.to_owned());
    }
    told
}

fn failed(error: &sqlx::Error) -> FlowError {
    refusal(&internal(error))
}

/// The workspace report `name`, ready to run as the person, once flows may read what it reads.
/// `names` is every collection whose records a flow may be told the names of.
pub(super) struct Admitted<'s> {
    pub(super) ready: Ready<'s, core_authz::RecordGate>,
    names: BTreeSet<String>,
}

pub(super) async fn admitted<'s>(
    records: &'s Records,
    (user, identity, view): (Uuid, Identity, &View),
    name: &str,
) -> Result<Admitted<'s>, FlowError> {
    let named = Definition::Named(name.to_owned());
    let mut ready = ready(records, identity, user, view, named, None, super::rules::RUNS)
        .await
        .map_err(|error| refusal(&error))?;
    if ready.checked.sound.is_none() {
        return Err(refusal(&broken()));
    }
    let registry = records.engine().pipeline().registry();
    let model = Model::load(registry, &mut Tx::Tenant(&mut ready.session.tx)).await;
    let model = model.map_err(|_| FlowError::new(BUSY, "the collections cannot be read"))?;
    let closed = closed(&model, &mut ready.session.tx, &ready.definition)
        .await
        .map_err(|error| failed(&error))?;
    if let Some(name) = closed {
        return Err(FlowError::new(FORBIDDEN, no_flow_access(&name)));
    }
    let names = ready.facts.collections.keys().filter(|name| reads(&model, name));
    Ok(Admitted {
        names: names.cloned().collect(),
        ready,
    })
}

fn no_flow_access(collection: &str) -> String {
    format!("Flows may not read {collection} records")
}

fn reads(model: &Model, collection: &str) -> bool {
    model.get(collection).is_some_and(|c| c.spec.flow_access.reads())
}

/// The first collection whose fields `definition` reads and flows may not. A collection that is
/// gone is for the report's own check.
async fn closed(model: &Model, tx: &mut TenantTx<'_>, definition: &Value) -> Result<Option<String>, sqlx::Error> {
    let metrics: Vec<(String, String)> =
        sqlx::query_as("SELECT name, collection FROM metric WHERE tenant_id = $1 AND name = ANY($2)")
            .bind(tx.tenant().as_uuid())
            .bind(metrics_of(definition))
            .fetch_all(tx.conn())
            .await?;
    let metrics: BTreeMap<String, String> = metrics.into_iter().collect();
    Ok(closed_in(model, definition, &metrics))
}

fn closed_in(model: &Model, definition: &Value, metrics: &BTreeMap<String, String>) -> Option<String> {
    let of = |name: &str| -> Option<&Collection> { model.get(name) };
    core_reporting::collections_read(definition, &of, &|name| metrics.get(name).cloned())
        .into_iter()
        .find(|name| model.get(name).is_some() && !reads(model, name))
}

/// The metrics `definition` names.
fn metrics_of(definition: &Value) -> Vec<String> {
    let datasets = definition["datasets"].as_array().into_iter().flatten();
    datasets
        .flat_map(|dataset| dataset["values"].as_array().into_iter().flatten())
        .filter_map(|value| value["metric"].as_str().map(str::to_owned))
        .collect()
}

/// R16 on save: every collection that the report a literal `name` names reads needs flow access,
/// `422 FLOW_PARAMETERS_INVALID` at the name of the task at `at`. A name of no workspace report is
/// the reference walker's `400 reference`.
pub(crate) async fn literal_report(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    at: &str,
    name: &str,
) -> Result<Vec<FieldError>, WriteError> {
    let Tx::Tenant(tenant) = tx else {
        return Ok(Vec::new());
    };
    let Some(report) = workspace_report(tenant, name).await? else {
        return Ok(Vec::new());
    };
    let definition: Value = sqlx::query_scalar("SELECT definition FROM report WHERE tenant_id = $1 AND id = $2")
        .bind(tenant.tenant().as_uuid())
        .bind(report)
        .fetch_one(tenant.conn())
        .await?;
    let model = Model::load(context.registry, tx).await?;
    let Tx::Tenant(tenant) = tx else {
        return Ok(Vec::new());
    };
    let closed = closed(&model, tenant, &definition).await?;
    let problem = closed.map(|collection| {
        record_tools::literals::problem(format!("definition{at}/parameters/report"), no_flow_access(&collection))
    });
    Ok(problem.into_iter().collect())
}

/// The id of the workspace report `name`.
pub(super) async fn workspace_report(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM report WHERE tenant_id = $1 AND name = $2 AND owner_id IS NULL")
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await
}

/// R15: the figures of the datasets asked for. Nothing of it stands in the person's history.
async fn figures(
    records: &Records,
    runs: &Runs,
    acting: Acting,
    asked: Asked,
    ends: tokio::time::Instant,
) -> Result<Value, FlowError> {
    let datasets = datasets(&asked.rest)?;
    let Acting { user, identity, view } = acting;
    let tenant = records.gate().scope(&identity).id();
    let most = usize::try_from(view.u64_or(MAX_GROUPS, 200)).unwrap_or(usize::MAX);
    let mut halted = None;
    let halt = &mut halted;
    let work = async {
        // Before the transaction, as for a run that someone waits for.
        let _place = runs.enter(tenant, user, &Limits::of(&view)).await?;
        let admitted = match admitted(records, (user, identity, &view), &asked.report).await {
            Ok(admitted) => admitted,
            Err(error) => {
                *halt = Some(error);
                return Ok((Value::Null, false));
            }
        };
        let Admitted { ready, names } = admitted;
        let Ready {
            mut session,
            checked,
            facts,
            ..
        } = ready;
        let sound = checked.sound.as_ref().ok_or_else(broken)?;
        bound(&mut session, ends).await?;
        let mut reads = Counted::new(&mut session);
        let names = |collection: &str| names.contains(collection);
        let given = &asked.parameters;
        let answer = core_reporting::answer(sound, given, datasets.as_deref(), &facts, &mut reads, most, &names);
        Ok(match answer.await.map_err(refused)? {
            Ok(answer) => (answer, false),
            Err(why) => {
                *halt = Some(halted_by(&why));
                (Value::Null, why == Halt::TimedOut)
            }
        })
    };
    let answer = measured(tenant, work).await.map_err(|error| refusal(&error))?;
    if let Some(error) = halted {
        return Err(error);
    }
    if serde_json::to_vec(&answer).map_or(usize::MAX, |bytes| bytes.len()) > MOST_BYTES {
        return Err(FlowError::new(
            TOO_LARGE,
            "The answer is over 64 KB. Name the datasets the flow needs, or narrow the report.",
        ));
    }
    Ok(answer)
}

/// The datasets a call names; `None` for every one.
fn datasets(rest: &Map<String, Value>) -> Result<Option<Vec<String>>, FlowError> {
    match rest.get("datasets") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(keys)) => {
            let keys: Option<Vec<String>> = keys.iter().map(|key| key.as_str().map(str::to_owned)).collect();
            keys.map(Some)
                .ok_or_else(|| wrong("datasets", "these are keys of the report's datasets"))
        }
        Some(_) => Err(wrong("datasets", "these are keys of the report's datasets")),
    }
}

fn halted_by(why: &Halt) -> FlowError {
    match why {
        Halt::Refused(dataset) => FlowError::new(
            FORBIDDEN,
            format!("The run's user may not read what the dataset {dataset} needs"),
        ),
        Halt::TooLarge(dataset, most) => FlowError::new(
            TOO_LARGE,
            format!("The dataset {dataset} has more than {most} groups: narrow the report"),
        ),
        Halt::TimedOut => FlowError::new(TIMED_OUT, TOO_SLOW),
    }
}

#[cfg(test)]
mod tests;
