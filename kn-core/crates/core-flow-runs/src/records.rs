//! Record runs (kn-dev spec p3/07 C3–C8): a change of a record starts one run of each active flow
//! whose `record` trigger names the record's collection and matches the change. kn-core's
//! `flow_records` consumer of `KELTA_RECORDS` opens the event tenant's `TenantTx`, reads the flows
//! here ([`RecordRuns::flows`], an indexed query: no cache, so rule 3 holds trivially), matches
//! each (core-metadata's `record_triggers`), decides who each run acts as
//! ([`RecordRuns::acting`]), builds `$.record` as that user reads it, and starts the run
//! ([`RecordRuns::start`]): every run of the event in that one transaction.
//!
//! A run records its event (`trigger_event`, unique per flow), so a redelivered event starts no
//! second run ([`RecordRuns::started`]). A run whose actor is missing or inactive, or that would
//! pass `flows.trigger.max-chain-depth`, is created `FAILED` with no run state, and nothing runs
//! (C5, C7). Every run names its record (`record_collection`, `record_id`, C8); one that starts
//! also keeps its `$.record` and `$.trigger` (`record_state`), which a full retry runs on.

use core_flows::state::{self, RunInfo};
use jiff::Timestamp;
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::RunLimits;
use crate::engine::{begin, definition_of};
use crate::events::{CHAIN_DEPTH_EXCEEDED, RUN_AS_INACTIVE, StartError};
use crate::store::{self, NewRun, RefusedRun, RunRecord, StoredContext};

/// A run refused because its actor holds no live assignment that covers `node` (kn-dev spec p9/06
/// R14): `FAILED` with `Flow.RunAsOutOfReach`, sitting at the root.
fn out_of_reach(node: Uuid, source: &'static str) -> Acting {
    Acting::Refused {
        name: core_flows::errors::RUN_AS_OUT_OF_REACH,
        cause: "the run's actor holds no live assignment that covers its org node".to_owned(),
        source,
        details: Some(json!({"node": node, "reason": "no-assignment"})),
    }
}

/// Now, as a `boundAt` chosen now (R14).
fn now_us() -> i64 {
    i64::try_from(Timestamp::now().as_microsecond()).unwrap_or(i64::MAX)
}

pub use core_metadata::record_triggers::TRIGGER_TYPE;

/// The run error of a run that would act as the flow's `runAs` when the flow has none (C5).
pub const RUN_AS_REQUIRED: &str = "Flow.RunAsRequired";

/// `actorSource` of a run that acts as the writer of its record's change (C5).
pub const WRITER: &str = "WRITER";

/// `actorSource` of a run that acts as its flow's `runAs`.
pub const RUN_AS: &str = "RUN_AS";

/// One active record flow.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct RecordFlow {
    /// The flow's id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// The email of its run-as user.
    pub run_as: Option<String>,
    /// Its `trigger`: `{"type": "record", "config": …}`.
    pub trigger: Value,
    /// Its `runAt` (kn-dev spec p9/06 R16): `trigger` or `root`.
    pub run_at: String,
}

/// One record change, as its event names it.
#[derive(Clone, Debug)]
pub struct Change {
    /// The envelope's `eventId`.
    pub event_id: Uuid,
    /// The envelope's `timestamp`.
    pub occurred_at: String,
    /// The envelope's `correlationId`: a flow's writes carry their root run's id (spec p3/06 C11).
    pub correlation_id: Option<String>,
    /// The record's collection.
    pub collection: String,
    /// The record's id.
    pub record_id: Uuid,
    /// The envelope's `userId`: who wrote it, when a user did.
    pub writer: Option<Uuid>,
    /// The payload's `via` (kn-dev spec p5/01 C17): the service principal the writer acted
    /// through. A run the writer's change starts acts through it too (C21).
    pub via: Option<Uuid>,
    /// The payload names an approval request (spec p3/11 C10): the process made the change.
    pub approval: bool,
    /// The record's node after the write (a delete: the node it had), the envelope's `orgNodeId`
    /// (kn-dev spec p9/06 R11, R36); `None`: the root.
    pub org_node: Option<Uuid>,
    /// The writer's bound assignment, the payload's `actorOrgAssignment` (R11).
    pub writer_assignment: Option<Uuid>,
    /// When the write's transaction saw the writer's context alive, the payload's `actorBoundAt`,
    /// in microseconds (R11).
    pub writer_bound_us: Option<i64>,
}

/// Who a run acts as (C5, C7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Acting {
    /// The run acts as `user`; `source` is its `actorSource`.
    As {
        /// The user.
        user: Uuid,
        /// `WRITER` or `RUN_AS`.
        source: &'static str,
        /// The service principal a `WRITER` acted through (kn-dev spec p5/01 C21); never on a
        /// `RUN_AS` run, which acts as the flow's own user.
        via: Option<Uuid>,
        /// The run's node context (kn-dev spec p9/06 R11, R14, R16).
        context: StoredContext,
    },
    /// No run: it is created `FAILED` with this run error.
    Refused {
        /// The error's name.
        name: &'static str,
        /// Its cause.
        cause: String,
        /// Who it would have acted as.
        source: &'static str,
        /// The error's `details` object (kn-dev spec p9/06 R14), when it has one.
        details: Option<Value>,
    },
}

/// One run to start.
#[derive(Clone, Debug)]
pub struct RecordRun<'a> {
    /// The flow.
    pub flow: &'a RecordFlow,
    /// The change.
    pub change: &'a Change,
    /// Its chain depth ([`RecordRuns::depth`]).
    pub depth: i32,
    /// `$.trigger` ([`trigger`]); the run's `trigger` attribute is it without `previous`.
    pub trigger: Value,
    /// `$.record`, as the run's actor reads it; a refused run keeps none.
    pub record: Value,
}

/// `$.trigger` of a record run (C6): the change, the changed fields the actor reads, the values
/// before an update as the actor reads them (`null` otherwise), the event, and `payloadOmitted`
/// when the event was slim and the record was read again.
pub fn trigger(change: &Change, kind: &str, changed: &[String], previous: Option<Value>, omitted: bool) -> Value {
    let mut trigger = json!({
        "type": TRIGGER_TYPE,
        "change": kind,
        "changedFields": changed,
        "previous": previous.unwrap_or(Value::Null),
        "eventId": change.event_id,
        "occurredAt": change.occurred_at,
    });
    if omitted {
        trigger["payloadOmitted"] = Value::Bool(true);
    }
    trigger
}

/// The partial index `flow_record_trigger` answers it.
const FLOWS: &str = "SELECT id, name, run_as, trigger, run_at FROM flow \
     WHERE tenant_id = $1 AND active AND trigger ->> 'type' = 'record' \
       AND trigger -> 'config' ->> 'collection' = $2 \
     ORDER BY name";

/// Starts the runs of record changes.
#[derive(Clone)]
pub struct RecordRuns {
    queue: kn_jobs::JobQueue,
}

impl std::fmt::Debug for RecordRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordRuns").finish_non_exhaustive()
    }
}

impl RecordRuns {
    /// Runs start on `queue`.
    pub fn new(queue: kn_jobs::JobQueue) -> Self {
        Self { queue }
    }

    /// The queue the runs' steps go to; the caller wakes it after commit.
    pub fn queue(&self) -> &kn_jobs::JobQueue {
        &self.queue
    }

    /// The tenant's active record flows on `collection`, by name.
    ///
    /// # Errors
    /// A database error.
    pub async fn flows(&self, tx: &mut TenantTx<'_>, collection: &str) -> Result<Vec<RecordFlow>, StartError> {
        Ok(sqlx::query_as(FLOWS)
            .bind(tx.tenant().as_uuid())
            .bind(collection)
            .fetch_all(tx.conn())
            .await?)
    }

    /// Whether `change` already started a run of `flow`: a redelivery starts none (C3).
    ///
    /// # Errors
    /// A database error.
    pub async fn started(&self, tx: &mut TenantTx<'_>, flow: &RecordFlow, change: &Change) -> Result<bool, StartError> {
        Ok(store::started(tx, flow.id, change.event_id).await?)
    }

    /// The chain depth of the runs `change` starts (C7): one past the run its correlation id
    /// names, else `0`.
    ///
    /// # Errors
    /// A database error.
    pub async fn depth(&self, tx: &mut TenantTx<'_>, change: &Change) -> Result<i32, StartError> {
        Ok(store::chain_depth(tx, change.correlation_id.as_deref()).await?)
    }

    /// Who a run of `flow` for `change` at chain depth `depth` acts as (C5, C7): the writer when
    /// they are an active user of the tenant and no approval made the change, else the flow's
    /// `runAs`; a missing or inactive `runAs`, or a chain too deep, refuses the run.
    ///
    /// # Errors
    /// A database error.
    pub async fn acting(
        &self,
        tx: &mut TenantTx<'_>,
        limits: &RunLimits,
        flow: &RecordFlow,
        change: &Change,
        depth: i32,
    ) -> Result<Acting, StartError> {
        let root = tx.tenant().as_uuid();
        // Kn-dev spec p9/06 R11, R16: the run binds the record's node, or the root for a
        // `runAt: root` flow, which always acts as its runAs.
        let at_root = flow.run_at == "root";
        let node = if at_root { root } else { change.org_node.unwrap_or(root) };
        let writer = match change.writer {
            Some(writer) if !change.approval && !at_root => store::active_user_id(tx, writer).await?,
            _ => None,
        };
        let source = if writer.is_some() { WRITER } else { RUN_AS };
        if u64::try_from(depth).unwrap_or(u64::MAX) > limits.max_chain_depth {
            return Ok(Acting::Refused {
                name: CHAIN_DEPTH_EXCEEDED,
                cause: format!(
                    "the run would be {depth} events deep; the limit is {}",
                    limits.max_chain_depth
                ),
                source,
                details: None,
            });
        }
        if let Some(user) = writer {
            // R11: the writer's bound assignment and the instant its write saw it alive; a write
            // could only reach the record's node from that assignment. Without them (an event
            // written before the payload carried them), the writer's nearest covering assignment.
            let assignment = match change.writer_assignment {
                Some(assignment) => Some(assignment),
                None => core_org_tree::hop::covering(tx, user, node).await?.map(|(a, _)| a),
            };
            let Some(assignment) = assignment else {
                return Ok(out_of_reach(node, source));
            };
            return Ok(Acting::As {
                user,
                source,
                via: change.via,
                context: StoredContext {
                    node,
                    assignment: Some(assignment),
                    bound_us: change.writer_bound_us.unwrap_or_else(now_us),
                },
            });
        }
        let Some(email) = flow.run_as.as_deref() else {
            return Ok(Acting::Refused {
                name: RUN_AS_REQUIRED,
                cause: "no active user of the tenant made the change, or an approval did; the flow has no run-as \
                        user to act as"
                    .to_owned(),
                source,
                details: None,
            });
        };
        let Some(user) = store::active_user(tx, email).await? else {
            return Ok(Acting::Refused {
                name: RUN_AS_INACTIVE,
                cause: "the flow's run-as user is not an active user of the tenant".to_owned(),
                source,
                details: None,
            });
        };
        // R14: runAs acts through its live assignment nearest above the run's node.
        let Some((assignment, _)) = core_org_tree::hop::covering(tx, user, node).await? else {
            return Ok(out_of_reach(node, source));
        };
        Ok(Acting::As {
            user,
            source,
            via: None,
            context: StoredContext {
                node,
                assignment: Some(assignment),
                bound_us: now_us(),
            },
        })
    }

    /// Starts `run` in `tx`, as `acting` says: a `QUEUED` run at its first state, or a refused
    /// run `FAILED` without state. The caller commits.
    ///
    /// # Errors
    /// A database or queue error, or a flow without a version.
    pub async fn start(
        &self,
        tx: &mut TenantTx<'_>,
        limits: &RunLimits,
        acting: &Acting,
        run: RecordRun<'_>,
    ) -> Result<(), StartError> {
        let flow = run.flow;
        let Some((version, snapshot)) = store::newest_version(tx, flow.id).await? else {
            return Err(StartError::NoVersion(flow.name.clone()));
        };
        let id = Uuid::now_v7();
        let mut shown = run.trigger.clone();
        if let Value::Object(members) = &mut shown {
            members.remove("previous");
        }
        let (user, source, via, context) = match acting {
            Acting::As {
                user,
                source,
                via,
                context,
            } => (*user, *source, *via, *context),
            Acting::Refused {
                name,
                cause,
                source,
                details,
            } => {
                let mut error = json!({"name": name, "cause": cause});
                if let Some(details) = details {
                    error["details"] = details.clone();
                }
                store::insert_refused(
                    tx,
                    RefusedRun {
                        id,
                        flow_id: flow.id,
                        flow_name: &flow.name,
                        flow_version: version,
                        trigger: &shown,
                        error: &error,
                        chain_depth: run.depth,
                        trigger_event: run.change.event_id,
                        actor_source: source,
                        record: Some(RunRecord {
                            collection: &run.change.collection,
                            id: run.change.record_id,
                            state: None,
                        }),
                        context: None,
                    },
                )
                .await?;
                return Ok(());
            }
        };
        let kept = json!({"record": run.record, "trigger": run.trigger});
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        let input = json!({});
        store::insert(
            tx,
            NewRun {
                context,
                fan_out_job_run_id: None,
                id,
                flow_id: Some(flow.id),
                flow_name: &flow.name,
                flow_version: version,
                test: false,
                trigger: &shown,
                input: &input,
                actor_id: Some(user),
                actor_via: via,
                actor_source: source,
                parent_run_id: None,
                root_run_id: id,
                job_run_id: None,
                depth: 0,
                machine: "",
                step_logging,
                parent_wait: None,
                child_index: None,
                chain_depth: Some(run.depth),
                trigger_event: Some(run.change.event_id),
                record: Some(RunRecord {
                    collection: &run.change.collection,
                    id: run.change.record_id,
                    state: Some(&kept),
                }),
            },
        )
        .await?;
        let info = RunInfo {
            id: id.to_string(),
            flow: flow.name.clone(),
            version: i64::from(version),
            started_at: Timestamp::now().to_string(),
        };
        let run_state = with_record(state::started(input, run.trigger, &info), &kept);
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

/// `state` with the record state `kept` (C6, C8, C9): its `record` as `$.record` and, a record
/// run's, its `trigger` as `$.trigger`.
pub(crate) fn with_record(mut state: Value, kept: &Value) -> Value {
    if let Value::Object(members) = &mut state {
        for member in ["record", "trigger"] {
            if let Some(value) = kept.get(member) {
                members.insert(member.into(), value.clone());
            }
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change() -> Change {
        Change {
            event_id: Uuid::nil(),
            occurred_at: "2026-11-09T08:00:00Z".to_owned(),
            correlation_id: None,
            collection: "invoices".to_owned(),
            record_id: Uuid::nil(),
            writer: None,
            via: None,
            approval: false,
            org_node: None,
            writer_assignment: None,
            writer_bound_us: None,
        }
    }

    /// C6: `payloadOmitted` only when true; `previous` always present.
    #[test]
    fn the_trigger_names_the_change_and_the_event() {
        let updated = trigger(
            &change(),
            "UPDATED",
            &["status".to_owned()],
            Some(json!({"attributes": {}})),
            false,
        );
        assert_eq!(updated["type"], "record");
        assert_eq!(updated["changedFields"], json!(["status"]));
        assert_eq!(updated["previous"], json!({"attributes": {}}));
        assert!(updated.get("payloadOmitted").is_none());
        let slim = trigger(&change(), "CREATED", &[], None, true);
        assert_eq!(slim["previous"], Value::Null);
        assert_eq!(slim["payloadOmitted"], true);
    }

    /// C8, C9: a launch's record state holds `record` only, so its `$.trigger` stays the launch's.
    #[test]
    fn the_kept_record_state_sets_record_and_a_record_runs_trigger() {
        let state = json!({"input": {}, "trigger": {"type": "launch"}, "run": {}});
        let launched = with_record(state.clone(), &json!({"record": {"type": "invoices", "id": "1"}}));
        assert_eq!(launched["trigger"], json!({"type": "launch"}));
        assert_eq!(launched["record"]["type"], "invoices");
        let retried = with_record(
            state,
            &json!({"record": {"type": "invoices", "id": "1"}, "trigger": {"type": "record", "change": "CREATED"}}),
        );
        assert_eq!(retried["trigger"]["change"], "CREATED");
    }
}
