//! Event runs (kn-dev spec p3/09 C6–C10): an event of a triggerable `event-types` entry starts
//! one run of each active flow of its tenant whose trigger names the entry. The consumer of
//! `KELTA_EVENTS` (kn-core's `flow_events`) opens the event tenant's `TenantTx` and calls
//! [`EventRuns::start`], which reads the flows through an indexed query (no cache, so rule 3
//! holds trivially) and inserts every run in that one transaction.
//!
//! A run records its event (`trigger_event`, unique per flow), so a redelivered event starts no
//! second run. It acts as the flow's `runAs` (`RUN_AS`); when that user is not active, or the run
//! would pass `flows.trigger.max-chain-depth`, it is created `FAILED` with no input and nothing
//! runs (C8, C10, D6).

use core_flows::state::{self, RunInfo};
use jiff::Timestamp;
use kn_db::TenantTx;
use kn_jobs::{JobError, JobQueue};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::RunLimits;
use crate::engine::{begin, definition_of};
use crate::store::{self, NewRun, RefusedRun};
use crate::wire_input::wire_input;

/// The trigger type of an event flow.
pub const TRIGGER_TYPE: &str = "event";

/// The run error of a run whose run-as user is not active at the event (C8).
pub const RUN_AS_INACTIVE: &str = "Flow.RunAsInactive";

/// The run error of a run past `flows.trigger.max-chain-depth` (C10).
pub const CHAIN_DEPTH_EXCEEDED: &str = "Flow.ChainDepthExceeded";

/// The `event-types` entry an event flow's trigger names.
pub fn event_of(trigger: &Value) -> Option<&str> {
    (trigger.get("type").and_then(Value::as_str) == Some(TRIGGER_TYPE))
        .then(|| trigger.get("config")?.get("event")?.as_str())
        .flatten()
}

/// One event, as its `PlatformEvent` envelope carries it.
#[derive(Clone, Debug)]
pub struct Event {
    /// The envelope's `eventId`.
    pub id: Uuid,
    /// The `event-types` entry.
    pub event_type: String,
    /// The envelope's `timestamp`.
    pub occurred_at: String,
    /// The envelope's `correlationId`: a flow's writes carry their root run's id (spec p3/06 C11).
    pub correlation_id: Option<String>,
    /// The payload, its ids stored UUIDs: the runs' `$.input` holds them as wire ids.
    pub payload: Value,
    /// The envelope's `orgNodeId` (kn-dev spec p9/06 R12, R36): the node the event is about;
    /// `None`: the root.
    pub org_node: Option<Uuid>,
}

/// What an event did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    /// Nothing to start: the reason is the ignored counter's label (C6).
    Ignored(&'static str),
    /// The runs it created, refused ones included; a redelivery creates none.
    Runs(usize),
}

/// Why starting failed: the consumer retries, then dead-letters (C6).
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// A database error.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// The first step could not be queued.
    #[error("queueing a run: {0}")]
    Queue(#[from] JobError),
    /// A flow without a version.
    #[error("the flow {0} has no version")]
    NoVersion(String),
}

/// One active event flow.
#[derive(sqlx::FromRow)]
struct EventFlow {
    id: Uuid,
    name: String,
    run_as: Option<String>,
    run_at: String,
}

const ENTRY: &str = "SELECT triggerable, scope, input_schema FROM event_type WHERE tenant_id = $1 AND name = $2";

/// The partial index `flow_event_trigger` answers it.
const FLOWS: &str = "SELECT id, name, run_as, run_at FROM flow \
     WHERE tenant_id = $1 AND active AND trigger ->> 'type' = 'event' AND trigger -> 'config' ->> 'event' = $2 \
     ORDER BY name";

/// Starts the runs of events.
#[derive(Clone)]
pub struct EventRuns {
    queue: JobQueue,
}

impl std::fmt::Debug for EventRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventRuns").finish_non_exhaustive()
    }
}

impl EventRuns {
    /// Runs start on `queue`.
    pub fn new(queue: JobQueue) -> Self {
        Self { queue }
    }

    /// The queue the runs' steps go to; the caller wakes it after commit.
    pub fn queue(&self) -> &JobQueue {
        &self.queue
    }

    /// Starts `event`'s runs in `tx`, the event tenant's transaction; the caller commits.
    pub async fn start(&self, tx: &mut TenantTx<'_>, limits: &RunLimits, event: &Event) -> Result<Started, StartError> {
        let tenant = tx.tenant().as_uuid();
        let entry: Option<(bool, String, Option<Value>)> = sqlx::query_as(ENTRY)
            .bind(tenant)
            .bind(&event.event_type)
            .fetch_optional(tx.conn())
            .await?;
        let schema = match entry {
            None => return Ok(Started::Ignored("unknown-type")),
            Some((triggerable, scope, _)) if !triggerable || scope == "platform" => {
                return Ok(Started::Ignored("not-triggerable"));
            }
            Some((_, _, schema)) => schema,
        };
        let flows: Vec<EventFlow> = sqlx::query_as(FLOWS)
            .bind(tenant)
            .bind(&event.event_type)
            .fetch_all(tx.conn())
            .await?;
        if flows.is_empty() {
            return Ok(Started::Ignored("no-flow"));
        }
        let depth = store::chain_depth(tx, event.correlation_id.as_deref()).await?;
        let trigger = json!({
            "type": TRIGGER_TYPE,
            "event": event.event_type,
            "eventId": core_model::prefixes::register_wire("event", event.id),
            "occurredAt": event.occurred_at,
        });
        // Kn-dev spec p10/09 R37: the run state holds wire ids; the event kept its UUIDs.
        let input = wire_input(tx, schema.as_ref(), &event.payload).await?;
        let mut runs = 0;
        for flow in flows {
            if store::started(tx, flow.id, event.id).await? {
                continue;
            }
            self.start_one(tx, limits, event, (&trigger, &input), depth, &flow)
                .await?;
            runs += 1;
        }
        Ok(Started::Runs(runs))
    }

    async fn start_one(
        &self,
        tx: &mut TenantTx<'_>,
        limits: &RunLimits,
        event: &Event,
        (trigger, input): (&Value, &Value),
        depth: i32,
        flow: &EventFlow,
    ) -> Result<(), StartError> {
        let Some((version, snapshot)) = store::newest_version(tx, flow.id).await? else {
            return Err(StartError::NoVersion(flow.name.clone()));
        };
        let id = Uuid::now_v7();
        let too_deep = u64::try_from(depth).unwrap_or(u64::MAX) > limits.max_chain_depth;
        let actor = match flow.run_as.as_deref() {
            Some(email) if !too_deep => store::active_user(tx, email).await?,
            _ => None,
        };
        // Kn-dev spec p9/06 R12, R14, R16: the run binds the event's node (the root for a
        // `runAt: root` flow), as runAs's live assignment nearest above it.
        let root = tx.tenant().as_uuid();
        let node = if flow.run_at == "root" {
            root
        } else {
            event.org_node.unwrap_or(root)
        };
        let covering = match actor {
            Some(actor) => core_org_tree::hop::covering(tx, actor, node)
                .await?
                .map(|(a, _)| (actor, a)),
            None => None,
        };
        let Some((actor, assignment)) = covering else {
            let (name, cause, details) = if too_deep {
                (
                    CHAIN_DEPTH_EXCEEDED,
                    format!(
                        "the run would be {depth} events deep; the limit is {}",
                        limits.max_chain_depth
                    ),
                    None,
                )
            } else if actor.is_some() {
                (
                    core_flows::errors::RUN_AS_OUT_OF_REACH,
                    "the flow's run-as user holds no live assignment that covers the event's org node".to_owned(),
                    Some(json!({"node": node, "reason": "no-assignment"})),
                )
            } else {
                (
                    RUN_AS_INACTIVE,
                    "the flow's run-as user is not an active user of the tenant".to_owned(),
                    None,
                )
            };
            let mut error = json!({"name": name, "cause": cause});
            if let Some(details) = details {
                error["details"] = details;
            }
            store::insert_refused(
                tx,
                RefusedRun {
                    id,
                    flow_id: flow.id,
                    flow_name: &flow.name,
                    flow_version: version,
                    trigger,
                    error: &error,
                    chain_depth: depth,
                    trigger_event: event.id,
                    actor_source: "RUN_AS",
                    record: None,
                    context: None,
                },
            )
            .await?;
            return Ok(());
        };
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        store::insert(
            tx,
            NewRun {
                context: crate::store::StoredContext {
                    node,
                    assignment: Some(assignment),
                    bound_us: Timestamp::now().as_microsecond(),
                },
                fan_out_job_run_id: None,
                id,
                flow_id: Some(flow.id),
                flow_name: &flow.name,
                flow_version: version,
                test: false,
                trigger,
                input,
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
                chain_depth: Some(depth),
                trigger_event: Some(event.id),
                record: None,
            },
        )
        .await?;
        let info = RunInfo {
            id: id.to_string(),
            flow: flow.name.clone(),
            version: i64::from(version),
            started_at: Timestamp::now().to_string(),
        };
        let run_state = state::started(input.clone(), trigger.clone(), &info);
        let deadline = limits.timeout(snapshot.get("timeoutSeconds").and_then(Value::as_u64));
        begin(
            tx,
            &self.queue,
            id,
            &definition_of(&snapshot),
            None,
            &run_state,
            Some(deadline),
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_event_trigger_names_an_event() {
        assert_eq!(
            event_of(&json!({"type": "event", "config": {"event": "pat.created"}})),
            Some("pat.created")
        );
        assert_eq!(
            event_of(&json!({"type": "manual", "config": {"event": "pat.created"}})),
            None
        );
        assert_eq!(event_of(&json!({"type": "event", "config": {}})), None);
    }
}
