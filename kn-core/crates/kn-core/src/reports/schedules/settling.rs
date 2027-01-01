//! What became of a run's messages (kn-dev spec p11/06 R11, R15): the queue kind
//! `core.report.settle`, one job for a run that is over, asks kn-notify after 1, 5, 20 and 60
//! minutes. A settled message loses its files and its address. Then the run is counted, once: one
//! that did not work is said to its owner, and the fifth in a row pauses the schedule.

use std::sync::Arc;
use std::time::Duration;

use core_modules::api::ModulesState;
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, NewJob, NodeContext, Outcome};
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

use super::turns::Failed;
use super::{api, masked, notices, opening, store};
use crate::documents::Documents;

/// The queue kind.
pub(crate) const KIND: &str = "core.report.settle";
/// The waits before each time it asks: 1, 5, 20 and 60 minutes after the run was over.
const WAITS: [Duration; 4] = [
    Duration::from_mins(1),
    Duration::from_mins(4),
    Duration::from_mins(15),
    Duration::from_mins(40),
];
/// How many runs in a row may not work (R15).
const IN_A_ROW: i32 = 5;
const COPY_SENT: &str = "report.copy-sent";
const FAILING: &str = "report.delivery-failed";

async fn enqueue(tx: &mut TenantTx<'_>, run: Uuid, step: usize) -> kn_jobs::Result<()> {
    let wait = WAITS.get(step).copied().unwrap_or(Duration::ZERO);
    let job = NewJob::new(KIND, json!({"run": run, "step": step}))
        .with_policy(JobPolicy {
            max_attempts: 5,
            backoff: Duration::from_secs(30),
            timeout: Duration::from_mins(2),
        })
        .after(wait);
    let nobody = NodeContext::system(tx.tenant(), KIND);
    core_jobs::engine::queue().enqueue(tx, &nobody, job).await?;
    Ok(())
}

/// The run `run` has just handed over its last message.
pub(super) async fn over(
    documents: &Documents,
    tx: &mut TenantTx<'_>,
    run: Uuid,
) -> Result<Vec<PendingReceipt>, Failed> {
    settle(tx, run, false).await?;
    if is_settled(tx, run).await? {
        return conclude(documents, tx, run).await;
    }
    enqueue(tx, run, 0).await?;
    Ok(Vec::new())
}

async fn is_settled(tx: &mut TenantTx<'_>, run: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM report_delivery WHERE tenant_id = $1 AND run_id = $2 AND NOT settled)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .fetch_one(tx.conn())
    .await
}

/// Settles the messages of `run` that have nothing on the way, or `all`.
async fn settle(tx: &mut TenantTx<'_>, run: Uuid, all: bool) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let settled: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE report_delivery SET settled = true WHERE tenant_id = $1 AND run_id = $2 AND NOT settled \
         AND ($3 OR status <> 'sent' OR notification_id IS NULL) RETURNING id",
    )
    .bind(tenant)
    .bind(run)
    .bind(all)
    .fetch_all(tx.conn())
    .await?;
    forget_parts(tx, run, &settled).await
}

/// Deletes the files of the settled messages and masks their addresses; with the last message of a
/// copy its own files go too.
async fn forget_parts(tx: &mut TenantTx<'_>, run: Uuid, ids: &[Uuid]) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "DELETE FROM report_delivery_part WHERE tenant_id = $1 AND run_id = $2 AND (delivery_id = ANY($3) \
         OR (delivery_id IS NULL AND NOT EXISTS (SELECT 1 FROM report_delivery d \
             WHERE d.tenant_id = $1 AND d.run_id = $2 AND NOT d.settled)))",
    )
    .bind(tenant)
    .bind(run)
    .bind(ids)
    .execute(tx.conn())
    .await?;
    sqlx::query(concat!(
        "UPDATE report_delivery d SET address = ",
        masked!("d.address"),
        " WHERE d.tenant_id = $1 AND d.id = ANY($2) AND d.address IS NOT NULL"
    ))
    .bind(tenant)
    .bind(ids)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A run as it is counted.
#[derive(sqlx::FromRow)]
struct Counted {
    schedule_id: Option<Uuid>,
    flow: Option<String>,
    report_id: Uuid,
    owner_id: Uuid,
    data: String,
    status: String,
    sent: i64,
    people: i64,
    addresses: i64,
    channels: i64,
    records: bool,
    /// Whether what is the owner's to know of did not work: their own message, or every message of
    /// a copy. Waiting for the budget is no failure.
    broken: bool,
    /// Whether it says nothing of whether the schedule works.
    silent: bool,
}

const COUNTED: &str = "SELECT r.schedule_id, \
     (SELECT f.flow FROM report_flow_sender f WHERE f.tenant_id = r.tenant_id AND f.id = r.sender_id) AS flow, r.report_id, r.owner_id, r.data, r.status, d.sent, d.people, d.addresses, \
     d.channels, d.records, \
     CASE WHEN r.data = 'copy' THEN d.sent = 0 AND d.broken ELSE d.own_broken END AS broken, \
     CASE WHEN r.data = 'copy' THEN d.sent = 0 ELSE NOT d.own_sent END AS silent \
     FROM report_schedule_run r, LATERAL (SELECT \
         count(*) FILTER (WHERE d.status = 'sent') AS sent, \
         count(*) FILTER (WHERE d.status = 'sent' AND d.user_id IS NOT NULL) AS people, \
         count(*) FILTER (WHERE d.status = 'sent' AND d.address IS NOT NULL) AS addresses, \
         count(*) FILTER (WHERE d.status = 'sent' AND d.chat IS NOT NULL) AS channels, \
         coalesce(bool_or(d.records) FILTER (WHERE d.status = 'sent'), false) AS records, \
         coalesce(bool_or(d.status = 'failed' AND d.reason <> 'late'), false) AS broken, \
         coalesce(bool_or(d.user_id = r.owner_id AND d.status = 'failed' AND d.reason <> 'late'), false) AS own_broken, \
         coalesce(bool_or(d.user_id = r.owner_id AND d.status IN ('sent', 'notSent')), false) AS own_sent \
         FROM report_delivery d WHERE d.tenant_id = r.tenant_id AND d.run_id = r.id) d \
     WHERE r.tenant_id = $1 AND r.id = $2";

/// Counts the run `run`, whose messages are settled (R15, R24).
async fn conclude(documents: &Documents, tx: &mut TenantTx<'_>, run: Uuid) -> Result<Vec<PendingReceipt>, Failed> {
    let tenant = tx.tenant().as_uuid();
    let counted: Option<Counted> = sqlx::query_as(COUNTED)
        .bind(tenant)
        .bind(run)
        .fetch_optional(tx.conn())
        .await?;
    let Some(counted) = counted else { return Ok(Vec::new()) };
    let mut pending = Vec::new();
    let is_copy = counted.data == "copy";
    if is_copy && counted.sent > 0 {
        let addresses: Vec<String> = sqlx::query_scalar(
            "SELECT address FROM report_delivery WHERE tenant_id = $1 AND run_id = $2 AND status = 'sent' \
             AND address IS NOT NULL",
        )
        .bind(tenant)
        .bind(run)
        .fetch_all(tx.conn())
        .await?;
        let details = json!({
            "schedule": counted.schedule_id,
            "flow": counted.flow,
            "run": run,
            "people": counted.people,
            "addresses": counted.addresses,
            "channels": counted.channels,
            "domains": api::domains_of(addresses.iter().map(String::as_str)),
            "records": counted.records,
        });
        let event = api::audit(
            documents,
            tx,
            counted.owner_id,
            COPY_SENT,
            counted.report_id,
            run,
            &details,
        );
        pending.push(event.await?);
    }
    let did_not_open = counted.status == "failed";
    let Some(schedule) = counted.schedule_id else {
        if counted.broken {
            fail(tx, run).await?;
        }
        return Ok(pending);
    };
    if !(counted.broken || did_not_open) {
        if !counted.silent {
            sqlx::query("UPDATE report_schedule SET failures = 0 WHERE tenant_id = $1 AND id = $2 AND failures > 0")
                .bind(tenant)
                .bind(schedule)
                .execute(tx.conn())
                .await?;
        }
        return Ok(pending);
    }
    fail(tx, run).await?;
    let failures: Option<i32> = sqlx::query_scalar(
        "UPDATE report_schedule SET failures = failures + 1 WHERE tenant_id = $1 AND id = $2 RETURNING failures",
    )
    .bind(tenant)
    .bind(schedule)
    .fetch_optional(tx.conn())
    .await?;
    match failures {
        Some(1) => notices::tell(tx, schedule, "failed").await?,
        Some(failures) if failures >= IN_A_ROW => {
            let runs = store::any(tx, schedule).await?.is_some_and(|schedule| schedule.active);
            opening::pause(tx, schedule, "failing").await?;
            if runs {
                let details = json!({"failures": failures, "copy": is_copy});
                let owner = counted.owner_id;
                let event = api::audit(documents, tx, owner, FAILING, counted.report_id, schedule, &details);
                pending.push(event.await?);
            }
        }
        _ => {}
    }
    Ok(pending)
}

async fn fail(tx: &mut TenantTx<'_>, run: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE report_schedule_run SET status = 'failed' WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The handler.
pub(crate) struct SettleHandler {
    documents: Documents,
    modules: ModulesState,
    tenants: TenantRegistry,
}

fn payload(job: &Job) -> Option<(Uuid, usize)> {
    let run = job.payload["run"].as_str()?.parse().ok()?;
    let step = usize::try_from(job.payload["step"].as_u64()?).ok()?;
    Some((run, step))
}

impl SettleHandler {
    pub(crate) fn new(documents: Documents, modules: ModulesState, tenants: TenantRegistry) -> Arc<Self> {
        Arc::new(Self {
            documents,
            modules,
            tenants,
        })
    }

    async fn begin(&self, job: &Job) -> Result<TenantTx<'_>, kn_db::DbError> {
        let binding = NodeBinding::root("kn-core:reports/schedules");
        self.documents.records.db().begin_tenant(&job.tenant, binding).await
    }

    async fn attempt(&self, job: &Job) -> Result<(), Failed> {
        let Some((run, step)) = payload(job) else { return Ok(()) };
        let waiting: Vec<(Uuid, Uuid)> = {
            let mut tx = self.begin(job).await?;
            sqlx::query_as(
                "SELECT id, notification_id FROM report_delivery WHERE tenant_id = $1 AND run_id = $2 \
                 AND status = 'sent' AND NOT settled AND notification_id IS NOT NULL ORDER BY position",
            )
            .bind(tx.tenant().as_uuid())
            .bind(run)
            .fetch_all(tx.conn())
            .await?
        };
        let mut told = Vec::new();
        // Past the last step it ends with what is known.
        if step < WAITS.len() {
            for chunk in waiting.chunks(200) {
                let ids: Vec<Uuid> = chunk.iter().map(|(_, notification)| *notification).collect();
                let input = json!({"notifications": ids});
                let tenant = job.tenant.id();
                let answer = notices::call(&self.modules, &self.tenants, tenant, "statuses", job.id, &input).await?;
                let answer = answer.map_err(Failed::Again)?;
                told.extend(answer["notifications"].as_array().cloned().unwrap_or_default());
            }
        }
        let mut tx = self.begin(job).await?;
        for (delivery, notification) in &waiting {
            let found = told.iter().find(|one| one["id"] == json!(notification));
            let Some(found) = found else { continue };
            self.apply(&mut tx, run, *delivery, &found["channels"]).await?;
        }
        if step + 1 >= WAITS.len() {
            settle(&mut tx, run, true).await?;
        }
        let pending = if is_settled(&mut tx, run).await? {
            conclude(&self.documents, &mut tx, run).await?
        } else {
            enqueue(&mut tx, run, step + 1).await?;
            Vec::new()
        };
        job.complete(&mut tx).await?;
        let committed = self.documents.emitter.outbox().commit(tx, pending).await;
        committed.map_err(|error| Failed::Again(error.to_string()))?;
        core_jobs::engine::queue().wake();
        Ok(())
    }

    /// Writes what became of one message.
    async fn apply(
        &self,
        tx: &mut TenantTx<'_>,
        run: Uuid,
        delivery: Uuid,
        channels: &Value,
    ) -> Result<(), sqlx::Error> {
        let channels = channels.as_array().map(Vec::as_slice).unwrap_or_default();
        let status = |one: &Value| one["status"].as_str().unwrap_or_default().to_owned();
        let on_the_way = channels
            .iter()
            .any(|one| matches!(status(one).as_str(), "QUEUED" | "SENDING"));
        // A mail the server did not take is what the one who chose mail has to know (R11).
        let refused = channels
            .iter()
            .any(|one| one["channel"] == "email" && matches!(status(one).as_str(), "FAILED" | "BOUNCED"));
        let shown: Vec<Value> = channels
            .iter()
            .map(|one| {
                let status = match status(one).as_str() {
                    "FAILED" | "BOUNCED" => "failed",
                    "SKIPPED" => "skipped",
                    _ => "sent",
                };
                json!({"channel": one["channel"], "status": status})
            })
            .collect();
        let written = sqlx::query(
            "UPDATE report_delivery SET channels = $3, settled = NOT $4, \
             status = CASE WHEN $5 THEN 'failed' ELSE status END, \
             reason = CASE WHEN $5 THEN 'mailRefused' ELSE reason END \
             WHERE tenant_id = $1 AND id = $2 AND NOT settled",
        )
        .bind(tx.tenant().as_uuid())
        .bind(delivery)
        .bind(json!(shown))
        .bind(on_the_way)
        .bind(refused)
        .execute(tx.conn())
        .await?;
        if written.rows_affected() == 1 && !on_the_way {
            forget_parts(tx, run, &[delivery]).await?;
        }
        Ok(())
    }
}

impl Handler for SettleHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(Failed::Again(error)) => Outcome::Retry(error),
                Err(Failed::For(reason)) => Outcome::Retry(reason.to_owned()),
                Err(Failed::Budget) => Outcome::Retry("Notify.LimitExceeded".to_owned()),
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            tracing::warn!(?why, "what became of a report's messages could not be asked");
            match payload(job) {
                // The run is counted in any case, in the end.
                Some((run, step)) => enqueue(tx, run, (step + 1).min(WAITS.len())).await,
                None => Ok(()),
            }
        })
    }
}
