//! The `flow.run` job type (spec p3/03 C14, C16): a scheduled job of it starts a run of the
//! flow its parameters name, with their input, acting as the job's `runAs` user. The job run
//! stays `RUNNING` without a worker until its flow run ends, then ends the same way
//! ([`crate::engine`] calls `core_jobs::run::finish`), so `overlap: skip` skips a slot while the
//! previous run is still going.

use core_flows::state::{self, RunInfo, Start};
use core_jobs::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::Db;
use kn_jobs::JobQueue;
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::RunLimits;
use crate::engine::{begin, definition_of};
use crate::store::{self, NewRun, StoredContext};

/// The `flow.run` engine.
pub struct FlowRunJob {
    db: Db,
    settings: Settings,
    queue: JobQueue,
}

impl FlowRunJob {
    /// The type on `queue`.
    pub fn new(db: Db, settings: Settings, queue: JobQueue) -> Self {
        Self { db, settings, queue }
    }

    async fn start(&self, run: TypeRun<'_>) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(e.to_string());
        let refused = |code: &'static str, detail: String| TypeFailure::Refused { code, detail };
        let limits = RunLimits::of(&self.settings, run.tenant.id()).await;
        let mut tx = self
            .db
            .begin_tenant(run.tenant, kn_db::NodeBinding::root("core-flow-runs:job"))
            .await
            .map_err(|e| transient(&e))?;
        // A repeated attempt after its commit: the flow run exists.
        if let Some(existing) = store::run_of_job(&mut tx, run.run_id)
            .await
            .map_err(|e| transient(&e))?
        {
            return Ok(output(existing));
        }
        let name = run.parameters.get("flow").and_then(Value::as_str).unwrap_or_default();
        let input = run.parameters.get("input").cloned().unwrap_or_else(|| json!({}));
        let Some(flow) = store::flow_by_name(&mut tx, name).await.map_err(|e| transient(&e))? else {
            return Err(refused("TARGET_MISSING", format!("no flow is named {name}")));
        };
        if !flow.active {
            return Err(refused("TARGET_INACTIVE", format!("the flow {name} is not active")));
        }
        let email = run.run_as.unwrap_or_default();
        let Some(actor) = store::active_user(&mut tx, email).await.map_err(|e| transient(&e))? else {
            return Err(TypeFailure::Failed(
                "the scheduled job's runAs is not an active user of the tenant".to_owned(),
            ));
        };
        let Some((version, snapshot)) = store::newest_version(&mut tx, flow.id)
            .await
            .map_err(|e| transient(&e))?
        else {
            return Err(refused("TARGET_MISSING", format!("the flow {name} has no version")));
        };
        let trigger = snapshot.get("trigger").cloned().unwrap_or(Value::Null);
        let schema = store::input_schema_of(&mut tx, snapshot.get("inputSchema"), &trigger)
            .await
            .map_err(|e| transient(&e))?;
        if let Some(schema) = schema.as_ref() {
            let problem = core_jobs::catalog::parameter_violations(schema, &input)
                .first()
                .map(|v| format!("input {} at {}", v.code, if v.path.is_empty() { "/" } else { &v.path }));
            if let Some(problem) = problem {
                return Err(refused("PARAMETERS_INVALID", problem));
            }
        }
        let pinned = Pinned {
            flow: &flow,
            version,
            snapshot: &snapshot,
            input: &input,
            actor,
        };
        if let Some(node_type) = run.fan_out {
            tx.commit().await.map_err(|e| transient(&e))?;
            return self.fan_out(&run, node_type, &pinned, limits).await;
        }
        // Kn-dev spec p9/06 R21: a schedule without a fan-out runs at the root, as runAs's root
        // assignment (R14 at the root).
        let root = tx.tenant().as_uuid();
        let Some((assignment, _)) = core_org_tree::hop::covering(&mut tx, actor, root)
            .await
            .map_err(|e| transient(&e))?
        else {
            return Err(TypeFailure::Failed(format!(
                "{}: the scheduled job's runAs holds no live assignment at the root",
                core_flows::errors::RUN_AS_OUT_OF_REACH
            )));
        };
        let context = StoredContext {
            node: root,
            assignment: Some(assignment),
            bound_us: now_us(),
        };
        let id = Uuid::now_v7();
        let trigger = Start::Schedule.to_json();
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        store::insert(
            &mut tx,
            NewRun {
                context,
                fan_out_job_run_id: None,
                id,
                flow_id: Some(flow.id),
                flow_name: &flow.name,
                flow_version: version,
                test: false,
                trigger: &trigger,
                input: &input,
                actor_id: Some(actor),
                actor_via: None,
                actor_source: "RUN_AS",
                parent_run_id: None,
                root_run_id: id,
                job_run_id: Some(run.run_id),
                depth: 0,
                machine: "",
                step_logging,
                parent_wait: None,
                child_index: None,
                chain_depth: None,
                trigger_event: None,
                record: None,
            },
        )
        .await
        .map_err(|e| transient(&e))?;
        let info = RunInfo {
            id: id.to_string(),
            flow: flow.name.clone(),
            version: i64::from(version),
            started_at: Timestamp::now().to_string(),
        };
        let run_state = state::initial(input, Start::Schedule, &info);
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
        .await
        .map_err(|e| transient(&e))?;
        tx.commit().await.map_err(|e| transient(&e))?;
        self.queue.wake();
        Ok(output(id))
    }
}

fn output(run: Uuid) -> TypeOutput {
    TypeOutput {
        output: json!({"flowRun": run}),
        dry_run: None,
    }
}

/// The flow version a scheduled run starts, and as whom.
struct Pinned<'a> {
    flow: &'a store::FlowRow,
    version: i32,
    snapshot: &'a Value,
    input: &'a Value,
    actor: Uuid,
}

/// The fan-out label (kn-dev spec p9/06 R23, R65): each batch is one root-labelled transaction
/// that starts a run at each node of the type, narrowed to it.
const FAN_OUT: &str = "fan-out";

/// The database clock's stand-in for a `boundAt` checked now (kn-dev spec p9/06 R14: a `runAs`
/// context is chosen now).
fn now_us() -> i64 {
    i64::try_from(Timestamp::now().as_microsecond()).unwrap_or(i64::MAX)
}

/// One page of a type's nodes after the cursor: id, whether it or an ancestor is suspended.
const NODES_PAGE: &str = "SELECT n.id, EXISTS (SELECT 1 FROM org_node_closure c \
       JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
       WHERE c.tenant_id = n.tenant_id AND c.descendant_id = n.id AND s.status = 'SUSPENDED') \
     FROM org_node n WHERE n.tenant_id = $1 AND n.node_type = $2 AND ($3::uuid IS NULL OR n.id > $3) \
     ORDER BY n.id LIMIT $4";

impl FlowRunJob {
    /// Kn-dev spec p9/06 R22–R25: one run per active node of `node_type`, each at its node as
    /// runAs's nearest covering assignment, in batches of `jobs.fan-out.batch-size`. A node runAs
    /// does not cover, or that is effectively suspended, gets no run and is counted. A batch
    /// retried after a crash starts no second run at a node (the unique fan-out index).
    async fn fan_out(
        &self,
        run: &TypeRun<'_>,
        node_type: &str,
        pinned: &Pinned<'_>,
        limits: RunLimits,
    ) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(e.to_string());
        let batch = match self.settings.tenant(run.tenant.id()).await {
            Ok(view) => view.u64_or(FAN_OUT_BATCH_KEY, FAN_OUT_BATCH_DEFAULT),
            Err(_) => FAN_OUT_BATCH_DEFAULT,
        }
        .clamp(1, 1000);
        let (mut started, mut suspended, mut out_of_reach) = (0_u64, 0_u64, 0_u64);
        let mut cursor: Option<Uuid> = None;
        loop {
            let mut tx = self
                .db
                .begin_tenant(run.tenant, kn_db::NodeBinding::root(FAN_OUT))
                .await
                .map_err(|e| transient(&e))?;
            let nodes: Vec<(Uuid, bool)> = sqlx::query_as(NODES_PAGE)
                .bind(run.tenant.id().as_uuid())
                .bind(node_type)
                .bind(cursor)
                .bind(i64::try_from(batch).unwrap_or(200))
                .fetch_all(tx.conn())
                .await
                .map_err(|e| transient(&e))?;
            let Some(last) = nodes.last().map(|(id, _)| *id) else {
                tx.commit().await.map_err(|e| transient(&e))?;
                break;
            };
            for (node, is_suspended) in &nodes {
                if *is_suspended {
                    suspended += 1;
                    continue;
                }
                let Some((assignment, _)) = core_org_tree::hop::covering(&mut tx, pinned.actor, *node)
                    .await
                    .map_err(|e| transient(&e))?
                else {
                    out_of_reach += 1;
                    continue;
                };
                let context = StoredContext {
                    node: *node,
                    assignment: Some(assignment),
                    bound_us: now_us(),
                };
                if self
                    .start_at(&mut tx, run, pinned, context, limits)
                    .await
                    .map_err(|e| transient(&e))?
                {
                    started += 1;
                }
            }
            tx.commit().await.map_err(|e| transient(&e))?;
            self.queue.wake();
            cursor = Some(last);
            if nodes.len() < usize::try_from(batch).unwrap_or(200) {
                break;
            }
        }
        Ok(TypeOutput {
            output: json!({"started": started, "skipped": {"suspended": suspended, "outOfReach": out_of_reach}}),
            dry_run: None,
        })
    }

    /// Starts one fan-out run at `context`'s node, unless this tick already started one there.
    async fn start_at(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        run: &TypeRun<'_>,
        pinned: &Pinned<'_>,
        context: StoredContext,
        limits: RunLimits,
    ) -> Result<bool, kn_jobs::JobError> {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM flow_run WHERE tenant_id = $1 AND fan_out_job_run_id = $2 AND org_node_id = $3)",
        )
        .bind(tx.tenant().as_uuid())
        .bind(run.run_id)
        .bind(context.node)
        .fetch_one(tx.conn())
        .await?;
        if exists {
            return Ok(false);
        }
        let id = Uuid::now_v7();
        let trigger = Start::Schedule.to_json();
        let step_logging = pinned
            .snapshot
            .get("stepLogging")
            .and_then(Value::as_str)
            .unwrap_or("full");
        store::insert(
            tx,
            NewRun {
                context,
                fan_out_job_run_id: Some(run.run_id),
                id,
                flow_id: Some(pinned.flow.id),
                flow_name: &pinned.flow.name,
                flow_version: pinned.version,
                test: false,
                trigger: &trigger,
                input: pinned.input,
                actor_id: Some(pinned.actor),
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
                chain_depth: None,
                trigger_event: None,
                record: None,
            },
        )
        .await?;
        let info = RunInfo {
            id: id.to_string(),
            flow: pinned.flow.name.clone(),
            version: i64::from(pinned.version),
            started_at: Timestamp::now().to_string(),
        };
        let run_state = state::initial(pinned.input.clone(), Start::Schedule, &info);
        let deadline = limits.timeout(pinned.snapshot.get("timeoutSeconds").and_then(Value::as_u64));
        begin(
            tx,
            &self.queue,
            id,
            &definition_of(pinned.snapshot),
            None,
            &run_state,
            Some(deadline),
        )
        .await?;
        Ok(true)
    }
}

/// `jobs.fan-out.batch-size` (kn-dev spec p9/06 R23).
pub const FAN_OUT_BATCH_KEY: &str = "jobs.fan-out.batch-size";
/// Its seeded default.
pub const FAN_OUT_BATCH_DEFAULT: u64 = 200;

impl TypeHandler for FlowRunJob {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        self.start(run).boxed()
    }

    fn detached(&self) -> bool {
        true
    }
}
