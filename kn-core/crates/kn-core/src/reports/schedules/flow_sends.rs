//! What the flow tool `report.send` begins (kn-dev spec p11/07 R17, R17a, R17b): one run of a
//! delivery, in the step's own commit. **Security path.** Everything a schedule's owner needs, the
//! run's person needs here, and [`super::opening`] asks for it again before each message. The flow
//! gets the run's id and nothing else, now or later.

use std::sync::Arc;

use core_api::records::Gate as _;
use core_authz::RecordGate;
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, ToolCall};
use core_model::SystemCollectionRegistry;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_settings::View;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::super::extension::SHARE_REPORTS;
use super::super::report_tools::{Acting, Asked, FORBIDDEN, LIMIT_REACHED, admitted, refusal, workspace_report, wrong};
use super::super::{Ready, Records, ai, internal, no_report};
use super::form::{Data, Recipient, What};
use super::terms::Request;
use super::{MAX_RECIPIENTS, api, clock, copies, is_portal, store, turns};

const MAX_SENDS: &str = "reports.flow.max-sends-per-day";

/// A run the person may begin, waiting for the step's transaction.
pub(in crate::reports) struct Sending {
    view: View,
    flow: String,
    report: Uuid,
    owner: Uuid,
    node: Uuid,
    assignment: Option<Uuid>,
    data: Data,
    agreed: Option<Vec<u8>>,
    request: Value,
    registry: Arc<SystemCollectionRegistry>,
}

fn forbidden(why: &str) -> FlowError {
    FlowError::new(FORBIDDEN, why)
}

fn failed(error: &sqlx::Error) -> FlowError {
    refusal(&internal(error))
}

/// Everything that is asked before the step commits.
pub(in crate::reports) async fn admit(
    records: &Records,
    call: &ToolCall<'_>,
    acting: Acting,
    asked: Asked,
) -> Result<Sending, FlowError> {
    let Acting { user, identity, view } = acting;
    // R18: whoever acts for the person reads what both may, and sends nothing in their name.
    if call.actor_via.is_some() || ai::is_stand_in(&identity) {
        return Err(forbidden(
            "an assistant or an app may not send reports for the run's user",
        ));
    }
    let (data, mut what) = terms(&asked)?;
    let recipients = people(records, &asked.rest, view.u64_or(MAX_RECIPIENTS, 50))?;
    let ready = admitted(records, (user, identity.clone(), &view), &asked.report).await?;
    let mut ready = ready.ready;
    what.time_zone.clone_from(&ready.facts.clock.time_zone);
    api::fits(&ready, &what).map_err(|error| refusal(&error))?;
    is_sender(&mut ready, user, &recipients).await?;
    let tx = &mut ready.session.tx;
    let report = workspace_report(tx, &asked.report)
        .await
        .map_err(|error| failed(&error))?;
    let report = report.ok_or_else(|| refusal(&no_report()))?;
    let flow: Option<(String, Option<String>)> = match call.flow_id {
        Some(id) => sqlx::query_as("SELECT name, run_as FROM flow WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| failed(&error))?,
        None => None,
    };
    let (flow, run_as) = flow.ok_or_else(|| FlowError::new(errors::TASK_FAILED, "the run's flow is gone"))?;
    let agreed = match data {
        Data::Own => None,
        Data::Copy => {
            may_copy(&mut ready, user, run_as.as_deref(), &what).await?;
            let (title, _) = api::of_report(&mut ready.session.tx, report)
                .await
                .map_err(|error| refusal(&error))?;
            let named: Vec<Recipient> = recipients.iter().copied().map(Recipient::User).collect();
            Some(copies::hash(&title, &ready.hash, &what, &named))
        }
    };
    let place = ai::place(records, &mut ready.session.tx, &identity, user)
        .await
        .map_err(|error| refusal(&error))?;
    Ok(Sending {
        flow,
        report,
        owner: user,
        node: place.node(),
        assignment: place.assignment(),
        data,
        agreed,
        request: json!(Request { what, recipients }),
        registry: records.engine().pipeline().registry_arc(),
        view,
    })
}

/// What a call says beside the report and the people.
fn terms(asked: &Asked) -> Result<(Data, What), FlowError> {
    let data = match asked.rest.get("data").and_then(Value::as_str) {
        None if !asked.rest.contains_key("data") => Data::Own,
        Some("own") => Data::Own,
        Some("copy") => Data::Copy,
        _ => return Err(wrong("data", "this is own or copy")),
    };
    let mut given = Map::from_iter([("parameters".to_owned(), json!(asked.parameters))]);
    for member in ["channels", "attach", "summary"] {
        if let Some(value) = asked.rest.get(member) {
            given.insert(member.to_owned(), value.clone());
        }
    }
    let mut what = What::new();
    // A flow can choose whom it sends to by what it found, so nobody gets words they did not ask for.
    what.summary = false;
    what.take(&given).map_err(|error| refusal(&error))?;
    Ok((data, what))
}

/// The people a call names, each once.
fn people(records: &Records, rest: &Map<String, Value>, most: u64) -> Result<Vec<Uuid>, FlowError> {
    let named = rest.get("recipients").and_then(Value::as_array);
    let named = named
        .filter(|named| !named.is_empty())
        .ok_or_else(|| wrong("recipients", "name at least one user, by id"))?;
    let mut out: Vec<Uuid> = Vec::with_capacity(named.len());
    for one in named {
        let id = one
            .as_str()
            .and_then(|id| records.stored_id(core_model::kernel::USERS, id))
            .ok_or_else(|| wrong("recipients", "these are ids of users"))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    if out.len() as u64 > most {
        return Err(wrong("recipients", &format!("name at most {most} users")));
    }
    Ok(out)
}

/// Whether the person may send a report to `recipients` at all. Who of them cannot be reached is the
/// run's to find out, and not the flow's to hear; an id of nobody is a mistake of the flow.
async fn is_sender(ready: &mut Ready<'_, RecordGate>, user: Uuid, recipients: &[Uuid]) -> Result<(), FlowError> {
    if is_portal(&ready.session.caller) {
        return Err(forbidden("the run's user may not send reports"));
    }
    if recipients.iter().any(|one| *one != user) {
        let gate = ready.session.gate;
        let shares = gate.permission_result(&ready.session.caller, SHARE_REPORTS);
        if !shares.map_err(|error| refusal(&error))? {
            return Err(forbidden(
                "the run's user may not share reports, which sending one to others needs",
            ));
        }
    }
    let tx = &mut ready.session.tx;
    let known: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND id = ANY($2)")
        .bind(tx.tenant().as_uuid())
        .bind(recipients)
        .fetch_one(tx.conn())
        .await
        .map_err(|error| failed(&error))?;
    if usize::try_from(known).ok() != Some(recipients.len()) {
        return Err(wrong("recipients", "one of these is no user of the workspace"));
    }
    Ok(())
}

/// R17a: a copy holds the person's own figures, so they agreed to it: by their permission, and by the
/// flow that names them as the one it runs as.
async fn may_copy(
    ready: &mut Ready<'_, RecordGate>,
    user: Uuid,
    run_as: Option<&str>,
    what: &What,
) -> Result<(), FlowError> {
    api::copies_allowed(ready, what).map_err(|error| refusal(&error))?;
    let tx = &mut ready.session.tx;
    let named: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2 AND lower(email) = lower($3))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .bind(run_as)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| failed(&error))?;
    if !named {
        return Err(forbidden(
            "a flow sends a copy only of the figures of the user it names in runAs",
        ));
    }
    Ok(())
}

impl Prepared for Sending {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let run = self.begin(tx).await?;
            // As the API names the run: its reader asks for it by this id.
            let run = self.registry.prefixes().wire(super::RUNS, &run.to_string());
            Ok(StepAnswer {
                output: json!({"run": run}),
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}

impl Sending {
    async fn begin(&self, tx: &mut TenantTx<'_>) -> Result<Uuid, FlowError> {
        let most = self.view.u64_or(MAX_SENDS, 500);
        let sent = sent_today(tx).await.map_err(|error| failed(&error))?;
        if u64::try_from(sent).is_ok_and(|sent| sent >= most) {
            return Err(FlowError::new(
                LIMIT_REACHED,
                format!("flows of this workspace may send {most} reports a day"),
            ));
        }
        let begun = async {
            let sender = store::sender(tx, &self.flow, self.report).await?;
            let new = clock::New {
                schedule: None,
                sender: Some(sender),
                report: self.report,
                owner: self.owner,
                node: self.node,
                assignment: self.assignment,
                slot: None,
                conditional: false,
                data: self.data.name(),
                agreed: self.agreed.as_deref(),
                request: Some(self.request.clone()),
            };
            clock::begin(tx, &new, None).await
        };
        let run = begun.await.map_err(|error| failed(&error))?;
        turns::ensure(tx, &self.view, None)
            .await
            .map_err(|_| FlowError::new(errors::TASK_FAILED, "the report could not be queued"))?;
        Ok(run)
    }
}

/// How many runs the workspace's flows began in the last day. From here to its end, `tx` alone
/// counts them.
async fn sent_today(tx: &mut TenantTx<'_>) -> Result<i64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('report-flow-sends/' || $1::text, 0))")
        .bind(tenant)
        .execute(tx.conn())
        .await?;
    sqlx::query_scalar(
        "SELECT count(*) FROM report_schedule_run WHERE tenant_id = $1 AND sender_id IS NOT NULL \
         AND created_at > now() - interval '1 day'",
    )
    .bind(tenant)
    .fetch_one(tx.conn())
    .await
}
