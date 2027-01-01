//! What the owner of a schedule is told in their inbox (kn-dev spec p11/06 R15, R16): that it paused,
//! or that a run did not work, and never whose figures or which. The queue kind
//! `core.report.schedule-notice` sends it, and [`notify`] is the one call to kn-notify of this module.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use core_modules::api::ModulesState;
use core_modules::ports::{self, Answer, PortError, PortRequest, Requester, Sensitive};
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantId, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, NewJob, NodeContext, Outcome};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::Records;
use super::super::rules::REPORTS;
use super::store;
use super::turns::Failed;
use crate::connectors::sender::CORE_CALLER;

/// The queue kind.
pub(crate) const KIND: &str = "core.report.schedule-notice";
const PORT: &str = "kn-notify.send";
const PORT_VERSION: u64 = 6;
const TEMPLATE: &str = "report.schedule_problem";
const CALL: Duration = Duration::from_secs(20);

/// Tells the owner of `schedule` about `problem`.
pub(super) async fn tell(tx: &mut TenantTx<'_>, schedule: Uuid, problem: &str) -> kn_jobs::Result<()> {
    let job = NewJob::new(KIND, json!({"schedule": schedule, "problem": problem})).with_policy(JobPolicy {
        max_attempts: 5,
        backoff: Duration::from_secs(30),
        timeout: Duration::from_mins(1),
    });
    let nobody = NodeContext::system(tx.tenant(), KIND);
    core_jobs::engine::queue().enqueue(tx, &nobody, job).await?;
    Ok(())
}

/// One operation of the port, as core itself; its refusal by name, whose cause may quote what was
/// sent and is not logged.
pub(super) async fn call(
    modules: &ModulesState,
    tenants: &TenantRegistry,
    tenant: TenantId,
    op: &str,
    key: Uuid,
    input: &Value,
) -> Result<Result<Value, String>, Failed> {
    let entry = tenants.get(tenant);
    let entry = entry.ok_or_else(|| Failed::Again("the workspace is not known yet".to_owned()))?;
    let request = PortRequest {
        port: PORT.to_owned(),
        op: op.to_owned(),
        input: Sensitive::new(Bytes::from(input.to_string())),
        idempotency_key: Some(key.to_string()),
        timeout_ms: u64::try_from(CALL.as_millis()).ok(),
    };
    let requester = Requester::System {
        module_id: CORE_CALLER.to_owned(),
    };
    match ports::call(modules, &entry, &requester, PORT_VERSION, &request, None).await {
        Ok(outcome) => match outcome.answer {
            Answer::Output(bytes) => serde_json::from_slice(bytes.expose())
                .map(Ok)
                .map_err(|_| Failed::Again("the answer cannot be read".to_owned())),
            Answer::Error { name, .. } if name == "Notify.LimitExceeded" => Err(Failed::Budget),
            Answer::Error { name, .. } => Ok(Err(name)),
        },
        Err(PortError::UnknownOperation) => Ok(Err("unknown-operation".to_owned())),
        Err(error) => Err(Failed::Again(error.outcome().to_owned())),
    }
}

/// The handler.
pub(crate) struct NoticeHandler {
    records: Records,
    modules: ModulesState,
    tenants: TenantRegistry,
}

impl NoticeHandler {
    pub(crate) fn new(records: Records, modules: ModulesState, tenants: TenantRegistry) -> Arc<Self> {
        Arc::new(Self {
            records,
            modules,
            tenants,
        })
    }

    async fn send(&self, job: &Job) -> Result<(), Failed> {
        let id = job.payload["schedule"].as_str().and_then(|id| id.parse().ok());
        let (Some(id), Some(problem)) = (id, job.payload["problem"].as_str()) else {
            return Ok(());
        };
        let schedule = {
            let binding = NodeBinding::root("kn-core:reports/schedules");
            let mut tx = self.records.db().begin_tenant_read(&job.tenant, binding).await?;
            store::any(&mut tx, id).await?
        };
        let Some(schedule) = schedule else { return Ok(()) };
        // Somebody who left has no inbox to look in.
        let title: String = schedule.title.chars().take(200).collect();
        let input = json!({
            "recipient": schedule.owner_id,
            "templateKey": TEMPLATE,
            "variables": {"report": title, "problem": problem},
            "channels": ["in-app"],
            "params": {"id": self.records.wire_id(REPORTS, schedule.report_id)},
        });
        let tenant = job.tenant.id();
        let answer = call(&self.modules, &self.tenants, tenant, "notify", job.id, &input).await?;
        if let Err(why) = answer {
            tracing::info!(%why, "the owner of a report schedule was not told");
        }
        Ok(())
    }
}

impl Handler for NoticeHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.send(job).await {
                Ok(()) | Err(Failed::For(_)) => Outcome::Done,
                Err(Failed::Again(error)) => Outcome::Retry(error),
                Err(Failed::Budget) => Outcome::Retry("Notify.LimitExceeded".to_owned()),
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        _job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        _why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The schedule itself says why it stands still.
        Box::pin(async { Ok(()) })
    }
}
