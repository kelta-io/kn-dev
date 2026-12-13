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
use crate::store::{self, NewRun};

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
        let id = Uuid::now_v7();
        let trigger = Start::Schedule.to_json();
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        store::insert(
            &mut tx,
            NewRun {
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

impl TypeHandler for FlowRunJob {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        self.start(run).boxed()
    }

    fn detached(&self) -> bool {
        true
    }
}
