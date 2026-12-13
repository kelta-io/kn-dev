//! Starting a run from a verified webhook delivery (spec p3/14 C9, C10, C12). kn-core's receiver
//! calls [`WebhookStart::start`] only after the delivery's signature verified (C8); the checks
//! here run in one `TenantTx`, in order: the flow is still an active webhook flow whose row names
//! the credential that verified the delivery (both rows `FOR SHARE`); a run of it
//! already holds the delivery's id (`202`, nothing started); the body passes the flow's
//! `inputSchema` (`400` at each pointer); the run-as user is active (`503`); the flow has fewer
//! than `flows.webhook.max-queued-runs` runs `QUEUED` (`503`). Then one run starts, `QUEUED`, on
//! the flow's current version, with `trigger` and `triggerDelivery`, and its first step job.
//!
//! The queue bound is a count under the flow's `FOR SHARE` lock, not a reservation: concurrent
//! deliveries of one flow may each see room, so the bound can be passed by at most the tenant's
//! verifications in flight (`flows.webhook.max-concurrent-verifications`).

use core_flows::state::{self, RunInfo};
use core_flows::webhooks::{MAX_QUEUED_RUNS, TRIGGER_TYPE};
use jiff::Timestamp;
use kn_db::{Db, TenantScope};
use kn_jobs::JobQueue;
use kn_settings::Settings;
use serde_json::Value;
use uuid::Uuid;

use crate::RunLimits;
use crate::engine::{begin, definition_of};
use crate::store::{self, NewRun};

/// Why a start failed: the database or the queue, never the delivery.
pub type StartError = Box<dyn std::error::Error + Send + Sync>;

/// A verified delivery to start a run from.
#[derive(Clone, Debug)]
pub struct Delivery<'a> {
    /// The flow's name, from the URL.
    pub flow: &'a str,
    /// The credential whose secret verified the delivery: the run starts only while the flow's
    /// row names it.
    pub credential: Uuid,
    /// `webhook-id`, as verified.
    pub webhook_id: &'a str,
    /// `webhook-timestamp`.
    pub sent_at: Timestamp,
    /// When the receiver took the delivery.
    pub received_at: Timestamp,
    /// The body, an I-JSON object: `$.input`.
    pub input: Value,
}

/// What a delivery did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    /// A run started: its id.
    Accepted(Uuid),
    /// A run of the flow already holds this id: nothing started.
    Replayed,
    /// The flow is gone, inactive, no longer a webhook flow, or no longer names the credential
    /// that verified the delivery.
    NotAWebhookFlow,
    /// The body is outside the flow's `inputSchema`: each problem's pointer into the body and
    /// its constraint code.
    Invalid(Vec<(String, &'static str)>),
    /// The run-as user is not an active user of the tenant.
    RunAsInactive,
    /// The flow has `flows.webhook.max-queued-runs` runs `QUEUED`.
    QueueFull,
}

/// Starts webhook runs.
#[derive(Clone)]
pub struct WebhookStart {
    db: Db,
    settings: Settings,
    queue: JobQueue,
}

impl WebhookStart {
    /// On `queue`, the job workers' queue.
    pub fn new(db: Db, settings: Settings, queue: JobQueue) -> Self {
        Self { db, settings, queue }
    }

    /// See the module docs.
    pub async fn start(&self, tenant: &TenantScope, delivery: Delivery<'_>) -> Result<Started, StartError> {
        let limits = RunLimits::of(&self.settings, tenant.id()).await;
        let view = match self.settings.tenant(tenant.id()).await {
            Ok(view) => view,
            Err(_) => self.settings.platform(),
        };
        let max_queued = i64::try_from(view.u64_or(MAX_QUEUED_RUNS, 1000).clamp(1, 100_000)).unwrap_or(1000);
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-flow-runs:webhook"))
            .await?;
        let Some(flow) = store::webhook_flow(&mut tx, delivery.flow).await? else {
            return Ok(Started::NotAWebhookFlow);
        };
        if !flow.active || flow.trigger.get("type").and_then(Value::as_str) != Some(TRIGGER_TYPE) {
            return Ok(Started::NotAWebhookFlow);
        }
        // The receiver verified with the credential its registry names. The flow's locked row
        // must still name that credential, also locked: else an earlier secret would start a run
        // as a run-as user its setter was never checked against (C4).
        let Some(named) = flow.trigger.pointer("/config/secret").and_then(Value::as_str) else {
            return Ok(Started::NotAWebhookFlow);
        };
        if store::credential_for_share(&mut tx, named).await? != Some(delivery.credential) {
            return Ok(Started::NotAWebhookFlow);
        }
        if store::delivered(&mut tx, flow.id, delivery.webhook_id).await? {
            return Ok(Started::Replayed);
        }
        let Some((version, snapshot)) = store::newest_version(&mut tx, flow.id).await? else {
            return Ok(Started::NotAWebhookFlow);
        };
        if let Some(schema) = snapshot.get("inputSchema").filter(|s| !s.is_null()) {
            let problems: Vec<(String, &'static str)> =
                core_jobs::catalog::parameter_violations(schema, &delivery.input)
                    .into_iter()
                    .map(|v| (v.path, v.code))
                    .collect();
            if !problems.is_empty() {
                return Ok(Started::Invalid(problems));
            }
        }
        let email = flow.run_as.as_deref().unwrap_or_default();
        let Some(actor) = store::active_user(&mut tx, email).await? else {
            return Ok(Started::RunAsInactive);
        };
        // Kn-dev spec p9/06 R13: a webhook run binds the root, as runAs's root assignment.
        let root = tx.tenant().as_uuid();
        let Some((assignment, _)) = core_org_tree::hop::covering(&mut tx, actor, root).await? else {
            return Ok(Started::RunAsInactive);
        };
        if store::queued(&mut tx, flow.id, max_queued).await? >= max_queued {
            return Ok(Started::QueueFull);
        }
        let id = Uuid::now_v7();
        let trigger = core_flows::webhooks::trigger(delivery.webhook_id, delivery.sent_at, delivery.received_at);
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        let inserted = store::insert_delivered(
            &mut tx,
            NewRun {
                context: store::StoredContext {
                    node: root,
                    assignment: Some(assignment),
                    bound_us: i64::try_from(Timestamp::now().as_microsecond()).unwrap_or(i64::MAX),
                },
                fan_out_job_run_id: None,
                id,
                flow_id: Some(flow.id),
                flow_name: &flow.name,
                flow_version: version,
                test: false,
                trigger: &trigger,
                input: &delivery.input,
                actor_id: Some(actor),
                actor_via: None,
                actor_source: "RUN_AS",
                parent_run_id: None,
                root_run_id: id,
                job_run_id: None,
                depth: 0,
                machine: "",
                step_logging,
                parent_wait: None,
                child_index: None,
                // Spec p3/09 C10: a delivery no run caused starts a chain, at 0.
                chain_depth: Some(0),
                trigger_event: None,
                record: None,
            },
            delivery.webhook_id,
        )
        .await?;
        if !inserted {
            return Ok(Started::Replayed);
        }
        let info = RunInfo {
            id: id.to_string(),
            flow: flow.name.clone(),
            version: i64::from(version),
            started_at: Timestamp::now().to_string(),
        };
        let run_state = state::started(delivery.input, trigger, &info);
        let deadline = limits.timeout(snapshot.get("timeoutSeconds").and_then(Value::as_u64));
        begin(
            &mut tx,
            &self.queue,
            id,
            &definition_of(&snapshot),
            None,
            &run_state,
            Some(deadline),
        )
        .await?;
        tx.commit().await?;
        self.queue.wake();
        Ok(Started::Accepted(id))
    }
}
