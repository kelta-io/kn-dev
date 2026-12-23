//! The hooks this slice binds in `kn_core::wiring::bind` (spec p3/03):
//!
//! - `flow-runs` access: no delete except by the platform (runs go with retention, slice p3/04).
//! - `flow-runs` defaults: a launch (C1, C2, R2, C14, C18) or a retry (C13) fills the run: its
//!   flow's name and pinned version (C3), `QUEUED`, the trigger, the actor and why. Launching an
//!   inactive flow without `test` is `409 FLOW_INACTIVE`; an input outside the flow's
//!   `inputSchema` is `400` at `/data/attributes/input/…` with the constraint's code; a retry of
//!   a run that is not a `FAILED` or `CANCELLED` root run is `409 FLOW_RUN_NOT_RETRYABLE`.
//! - `flow-runs` validator: an update sets `status: CANCELLED` and nothing else (`400 enum`);
//!   a final run answers `409 FLOW_RUN_FINAL` (C12).
//! - `flow-runs` defaults, a launch against a record (kn-dev spec p3/07 C9): the relationship
//!   `record` is a record of the flow's collection (`400 reference`; a flow whose trigger config
//!   names none is `400 recordNotAllowed`), which the route read as the caller and hands over as
//!   the input-only value [`LAUNCH_RECORD`] (`null`: `404`). A retry keeps its original's record
//!   and record state (C8).
//! - `flow-runs` effect: a created run is placed at its first state with its first step job and
//!   deadline, `$.record` (and a record run's `$.trigger`) from its record state; a cancelled one
//!   stops, its children with it (C12).
//! - `flow-run-steps` access: the engine writes steps; the API only reads them.
//! - `flows` delete guard: `409 FLOW_HAS_ACTIVE_RUNS` with `meta.activeRuns` (C17).
//! - `scheduled-jobs` validator: a `flow.run` job names a flow (`reference` at
//!   `/data/attributes/parameters/flow`) and an input its `inputSchema` accepts (C16).
//! - `flow-signals`: see `crate::signals` (spec p3/08).

use std::sync::Arc;

use core_flows::state::{self, RunInfo, Start};
use core_metadata::hooks::{
    Access, AccessHook, DefaultsHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger,
    ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::TenantTx;
use kn_jobs::JobQueue;

/// `403`: the request's org node context ended before its run was queued (kn-dev spec p9/06 R2).
pub const ORG_CONTEXT_ENDED: &str = "ORG_CONTEXT_ENDED";
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::engine::{self, begin, definition_of};
use crate::{
    FLOW_HAS_ACTIVE_RUNS, FLOW_INACTIVE, FLOW_RUN_FINAL, FLOW_RUN_NOT_RETRYABLE, FLOW_RUN_STEPS, FLOW_RUNS, JOB_TYPE,
    RunLimits,
};
use crate::{records, store};

/// The event-types catalog (an event flow's input schema, spec p3/09 C9).
const EVENT_TYPES: &str = "event-types";
const FLOWS: &str = "flows";
const SCHEDULED_JOBS: &str = "scheduled-jobs";
/// The most run ids `FLOW_HAS_ACTIVE_RUNS` lists.
const ACTIVE_RUNS_LISTED: i64 = 50;

/// The input-only value of a launch that names a record (kn-dev spec p3/07 C9): the record as the
/// caller read it, in the record tools' shape, or `null` when they cannot read it. Only kn-core's
/// `POST /{slug}/api/flow-runs` route sets it, after its own read; no body carries it.
pub const LAUNCH_RECORD: &str = "launchRecord";

/// A launch naming a record of a flow that names no collection, or a retry naming one (spec
/// p3/07 C9).
pub const RECORD_NOT_ALLOWED: &str = "recordNotAllowed";

/// Binds every flow-run hook on `builder`.
pub fn bind(builder: HooksBuilder, settings: &Settings, queue: JobQueue) -> HooksBuilder {
    let builder = crate::signals::bind(builder, settings, queue.clone());
    builder
        .access(FLOW_RUNS, "flow-run-writes", Arc::new(RunWrites))
        .defaults(FLOW_RUNS, "launch-or-retry", Arc::new(LaunchOrRetry))
        .validator(FLOW_RUNS, "cancel-only", Arc::new(CancelOnly))
        .effect(
            FLOW_RUNS,
            "start-or-stop",
            Arc::new(StartOrStop {
                settings: settings.clone(),
                queue,
            }),
        )
        .access(FLOW_RUN_STEPS, "steps-read-only", Arc::new(StepsReadOnly))
        .delete_guard(FLOWS, "active-runs", Arc::new(ActiveRuns))
        .validator(SCHEDULED_JOBS, "flow-run-parameters", Arc::new(ScheduledFlow))
}

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Result<&'t mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "flow runs are written in a tenant transaction".into(),
        )),
    }
}

fn internal(what: &str) -> impl Fn(sqlx::Error) -> WriteError + '_ {
    move |e| WriteError::Internal(format!("{what}: {e}"))
}

fn conflict(code: &'static str, detail: impl Into<String>) -> WriteError {
    WriteError::Conflict {
        code,
        detail: detail.into(),
        meta: Map::new(),
    }
}

fn is_final(status: Option<&str>) -> bool {
    status.is_some_and(|s| store::FINAL.contains(&s))
}

/// Each violation of `value` against `schema` as an error at `field` plus its pointer.
fn violations(field: &str, schema: &Value, value: &Value) -> Vec<FieldError> {
    core_jobs::catalog::parameter_violations(schema, value)
        .into_iter()
        .map(|v| FieldError::new(&format!("{field}{}", v.path), v.code, v.message))
        .collect()
}

struct RunWrites;

impl AccessHook for RunWrites {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            match (access, context.actor) {
                (Access::Create | Access::Update, _) | (_, Actor::Platform(_)) => Ok(()),
                _ => Err(WriteError::ReadOnly(FLOW_RUNS.to_owned())),
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct StepsReadOnly;

impl AccessHook for StepsReadOnly {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            match context.actor {
                Actor::Platform(_) => Ok(()),
                _ => Err(WriteError::ReadOnly(FLOW_RUN_STEPS.to_owned())),
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct LaunchOrRetry;

/// Kn-dev spec p5/16 C8: two launches stay closed to a delegated request whatever both sides
/// hold. A test run runs an inactive flow, and a flow an agent saved stays inactive until a person
/// activates it (spec p5/01 C12): `403 FORBIDDEN` `meta.reason` `delegatedTestRun`. A retry acts
/// as the original run's actor, not as the caller: `delegatedRetry`. A cancel stays allowed.
fn delegated_launch(actor: &Actor, record: &Record) -> Result<(), WriteError> {
    let Actor::User { via: Some(_), .. } = actor else {
        return Ok(());
    };
    let denied = |reason: &str, detail: &str| WriteError::Denied {
        detail: detail.to_owned(),
        meta: Map::from_iter([("reason".to_owned(), json!(reason))]),
    };
    if record.get("retryOf").is_some_and(|r| !r.is_null()) {
        return Err(denied(
            "delegatedRetry",
            "A module acting for the caller cannot retry a run: a retry acts as the original run's actor",
        ));
    }
    if record.get("test").and_then(Value::as_bool) == Some(true) {
        return Err(denied(
            "delegatedTestRun",
            "A module acting for the caller cannot start a test run",
        ));
    }
    Ok(())
}

impl LaunchOrRetry {
    async fn launch(context: HookContext<'_>, tx: &mut TenantTx<'_>, record: &mut Record) -> Result<(), WriteError> {
        if record.get("mode").is_some_and(|m| !m.is_null()) {
            return Err(WriteError::Validation(vec![FieldError::new(
                "retryOf",
                "required",
                "mode is a retry's: name the run in retryOf",
            )]));
        }
        let Some(flow_id) = id_of(record, "flow") else {
            return Err(WriteError::Validation(vec![FieldError::new(
                "flow",
                "required",
                "a launch names its flow",
            )]));
        };
        let Some(flow) = store::flow_by_id(tx, flow_id).await.map_err(internal("flow"))? else {
            return Err(WriteError::Validation(vec![FieldError::new(
                "flow",
                "reference",
                "no flow has that id",
            )]));
        };
        let test = record.get("test").and_then(Value::as_bool).unwrap_or(false);
        if !flow.active && !test {
            return Err(conflict(
                FLOW_INACTIVE,
                format!("the flow {} is not active; a test run may run it", flow.name),
            ));
        }
        let input = record
            .get("input")
            .filter(|i| !i.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));
        // Spec p3/09 C9: an event flow's input is checked against its event-types entry's schema.
        let schema = store::input_schema_of(tx, flow.input_schema.as_ref(), &flow.trigger)
            .await
            .map_err(internal("flow input schema"))?;
        if let Some(schema) = schema.as_ref() {
            let errors = violations("input", schema, &input);
            if !errors.is_empty() {
                return Err(WriteError::Validation(errors));
            }
        }
        if let Some(kept) = Self::launch_record(&context, &flow.trigger, record)? {
            record.insert("recordState".into(), json!({"record": kept}));
        }
        let Some((version, snapshot)) = store::newest_version(tx, flow.id)
            .await
            .map_err(internal("flow version"))?
        else {
            return Err(WriteError::Internal(format!("the flow {} has no version", flow.name)));
        };
        // Kn-dev spec p3/12 C7: the pinned version's displayName, else the flow's name.
        let display_name = snapshot
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(&flow.name)
            .to_owned();
        record.insert("flowName".into(), json!(flow.name));
        record.insert("flowDisplayName".into(), json!(display_name));
        record.insert("flowVersion".into(), json!(version));
        record.insert("input".into(), input);
        record.insert("test".into(), json!(test));
        record.insert("trigger".into(), Start::Launch.to_json());
        record.insert("actorSource".into(), json!("CALLER"));
        // Kn-dev spec p9/06 R10: a launch runs at the caller's binding, as their assignment there,
        // checked alive now (R2); placement stamps `orgNode` with the binding's node.
        let user = context.actor.stamp(tx.tenant());
        let bound = match core_org_tree::hop::caller_context(tx, user).await {
            Ok(bound) => bound,
            Err(kn_jobs::ContextError::Ended(reason)) => {
                return Err(WriteError::Refused {
                    code: ORG_CONTEXT_ENDED,
                    detail: format!("the org node context of this request has ended: {reason}"),
                });
            }
            Err(e) => return Err(WriteError::Internal(format!("the run's node context: {e}"))),
        };
        record.insert(
            "orgAssignment".into(),
            bound.assignment().map_or(Value::Null, |a| json!(a.to_string())),
        );
        record.insert("boundAt".into(), json!(bound.bound_at().to_string()));
        if let Actor::User { user_id, via, .. } = context.actor {
            record.insert("actor".into(), json!(user_id.to_string()));
            // Kn-dev spec p5/01 C21: a launch by a module acting for the caller runs through it.
            if let Some(via) = via {
                record.insert("actorVia".into(), json!(via.to_string()));
            }
        }
        Ok(())
    }

    /// The record a launch names (spec p3/07 C9), after the launch's own checks: `None` when it
    /// names none.
    fn launch_record(context: &HookContext<'_>, trigger: &Value, record: &Record) -> Result<Option<Value>, WriteError> {
        let Some(named) = text(record, "record") else {
            return Ok(None);
        };
        let Some(collection) = trigger.pointer("/config/collection").and_then(Value::as_str) else {
            return Err(WriteError::Validation(vec![FieldError::new(
                "record",
                RECORD_NOT_ALLOWED,
                "the flow's trigger names no collection, so its runs name no record",
            )]));
        };
        if text(record, "collection") != Some(collection) {
            return Err(WriteError::Validation(vec![FieldError::new(
                "record",
                "reference",
                format!("the flow runs against records of {collection}"),
            )]));
        }
        let wire_id = context.collection.prefixes.wire(collection, named);
        let read = context
            .pipeline
            .input_only(FLOW_RUNS)
            .and_then(|input| input.get(LAUNCH_RECORD))
            .map(|value| value.expose().clone())
            .filter(|value| value.get("id").and_then(Value::as_str) == Some(wire_id.as_str()));
        read.map(Some).ok_or(WriteError::NotFound)
    }

    async fn retry(
        context: &HookContext<'_>,
        tx: &mut TenantTx<'_>,
        record: &mut Record,
        original: Uuid,
    ) -> Result<(), WriteError> {
        if record.get("record").is_some_and(|r| !r.is_null()) {
            return Err(WriteError::Validation(vec![FieldError::new(
                "record",
                RECORD_NOT_ALLOWED,
                "a retry runs against its original run's record",
            )]));
        }
        let sent: Vec<FieldError> = ["flow", "input", "test"]
            .iter()
            .filter(|f| record.get(**f).is_some_and(|v| !v.is_null()))
            .map(|f| {
                FieldError::new(
                    f,
                    "immutable",
                    "a retry runs its original run's flow, input and test flag",
                )
            })
            .collect();
        if !sent.is_empty() {
            return Err(WriteError::Validation(sent));
        }
        let mode = text(record, "mode").unwrap_or("full").to_owned();
        let Some(source) = store::retry_source(tx, original)
            .await
            .map_err(internal("retried run"))?
        else {
            return Err(WriteError::Validation(vec![FieldError::new(
                "retryOf",
                "reference",
                "no flow run has that id",
            )]));
        };
        if source.parent_run_id.is_some() || !matches!(source.status.as_str(), "FAILED" | "CANCELLED") {
            return Err(conflict(
                FLOW_RUN_NOT_RETRYABLE,
                "only a FAILED or CANCELLED run that no other run started is retried",
            ));
        }
        let Some(flow) = source.flow_id else {
            return Err(conflict(FLOW_RUN_NOT_RETRYABLE, "the run's flow was deleted"));
        };
        if mode == "from-failure" && source.resume_at.is_none() {
            return Err(conflict(
                FLOW_RUN_NOT_RETRYABLE,
                "the run stopped before any state; retry it in full",
            ));
        }
        record.insert("mode".into(), json!(mode));
        record.insert("flow".into(), json!(flow.to_string()));
        record.insert("flowName".into(), json!(source.flow_name));
        record.insert("flowDisplayName".into(), json!(source.flow_display_name));
        record.insert("flowVersion".into(), json!(source.flow_version));
        record.insert("input".into(), source.input);
        record.insert("test".into(), json!(source.test));
        record.insert("trigger".into(), Start::Retry.to_json());
        record.insert("actorSource".into(), json!("ORIGINAL"));
        // Kn-dev spec p9/06 R5: a retry keeps its original's node and assignment and takes
        // `boundAt` = now; its first hop runs only if that context is alive now.
        record.insert("orgNode".into(), json!(source.org_node_id.to_string()));
        record.insert(
            "orgAssignment".into(),
            source.org_assignment_id.map_or(Value::Null, |a| json!(a.to_string())),
        );
        record.insert("boundAt".into(), json!(Timestamp::now().to_string()));
        // Spec p3/09 C10: a retry keeps its original's chain depth.
        record.insert("chainDepth".into(), json!(source.chain_depth));
        // Spec p3/07 C8: and its record, with the record state it ran on.
        if let (Some(collection), Some(id)) = (source.record_collection, source.record_id) {
            record.insert("collection".into(), json!(collection));
            record.insert("record".into(), json!(id.to_string()));
            record.insert("recordState".into(), source.record_state.unwrap_or(Value::Null));
        }
        record.insert(
            "actor".into(),
            source.actor_id.map_or(Value::Null, |a| json!(a.to_string())),
        );
        // Kn-dev spec p5/01 C21: a retry keeps its original's module, and a retry a delegated
        // request asks for runs through the module that asked.
        let via = match context.actor {
            Actor::User { via: Some(via), .. } => Some(*via),
            _ => source.actor_via,
        };
        if let Some(via) = via {
            record.insert("actorVia".into(), json!(via.to_string()));
        }
        Ok(())
    }
}

impl DefaultsHook for LaunchOrRetry {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let tx = tenant_tx(tx)?;
            delegated_launch(context.actor, record)?;
            match id_of(record, "retryOf") {
                Some(original) => Self::retry(&context, tx, record, original).await?,
                None => Self::launch(context, tx, record).await?,
            }
            record.insert("status".into(), json!("QUEUED"));
            record.insert("queuedAt".into(), json!(Timestamp::now().to_string()));
            record.insert("stepCount".into(), json!(0));
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A launch reads its flow (and an event flow's event-types entry); a retry its original run.
        let mut reads = StoredRead::each(
            &Trigger::AnyCreate,
            FLOWS,
            &["name", "displayName", "active", "inputSchema", "trigger"],
        );
        reads.extend(StoredRead::each(
            &Trigger::AnyCreate,
            EVENT_TYPES,
            &["name", "inputSchema"],
        ));
        reads.extend(StoredRead::each(
            &Trigger::AnyCreate,
            FLOW_RUNS,
            &[
                "status",
                "parentRun",
                "flow",
                "flowName",
                "flowDisplayName",
                "flowVersion",
                "input",
                "test",
                "actor",
                "collection",
                "record",
            ],
        ));
        reads
    }
}

struct CancelOnly;

impl ValidatorHook for CancelOnly {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(before) = before else { return Ok(Vec::new()) };
            let (was, is) = (text(before, "status"), text(after, "status"));
            if was != is && is != Some("CANCELLED") {
                return Ok(vec![FieldError::new(
                    "status",
                    "enum",
                    "an update sets status CANCELLED and nothing else",
                )]);
            }
            if is_final(was) {
                return Err(conflict(FLOW_RUN_FINAL, "the run has ended; it cannot be cancelled"));
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, FLOW_RUNS, &["status"])
    }
}

struct StartOrStop {
    settings: Settings,
    queue: JobQueue,
}

impl StartOrStop {
    /// Places a created run at its first state (C1) or, for a retry from failure, at the state
    /// it failed at with the run state before it (C13).
    async fn start(&self, tx: &mut TenantTx<'_>, stored: &Record) -> Result<(), WriteError> {
        let enqueue = |e: kn_jobs::JobError| WriteError::Internal(format!("start the flow run: {e}"));
        let run = id_of(stored, "id").ok_or_else(|| WriteError::Internal("a run without an id".into()))?;
        let flow = id_of(stored, "flow").ok_or_else(|| WriteError::Internal("a run without a flow".into()))?;
        let version = stored
            .get("flowVersion")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        let snapshot = store::version(tx, flow, version)
            .await
            .map_err(internal("flow version"))?
            .ok_or_else(|| WriteError::Internal(format!("flow version {version} is not in the history")))?;
        let step_logging = snapshot.get("stepLogging").and_then(Value::as_str).unwrap_or("full");
        store::adopt(tx, run, step_logging)
            .await
            .map_err(internal("flow run"))?;
        let limits = RunLimits::of(&self.settings, tx.tenant()).await;
        let deadline = limits.timeout(snapshot.get("timeoutSeconds").and_then(Value::as_u64));
        let info = RunInfo {
            id: run.to_string(),
            flow: text(stored, "flowName").unwrap_or_default().to_owned(),
            version: i64::from(version),
            started_at: Timestamp::now().to_string(),
        };
        let input = stored.get("input").cloned().unwrap_or_else(|| json!({}));
        let definition = definition_of(&snapshot);
        let kept = store::record_state(tx, run).await.map_err(internal("record state"))?;
        let kept = |state: Value| match &kept {
            Some(kept) => records::with_record(state, kept),
            None => state,
        };
        let retried = id_of(stored, "retryOf");
        match (retried, text(stored, "mode")) {
            (Some(original), Some("from-failure")) => {
                let source = store::retry_source(tx, original)
                    .await
                    .map_err(internal("retried run"))?
                    .ok_or_else(|| WriteError::Internal("the retried run is gone".into()))?;
                let at = source.resume_at.unwrap_or_default();
                let resumed = kept(state::resumed(
                    source.resume_state.unwrap_or_else(|| json!({})),
                    Start::Retry,
                    &info,
                ));
                begin(tx, &self.queue, run, &definition, Some(&at), &resumed, Some(deadline))
                    .await
                    .map_err(enqueue)
            }
            (retried, _) => {
                let start = if retried.is_some() { Start::Retry } else { Start::Launch };
                let initial = kept(state::initial(input, start, &info));
                begin(tx, &self.queue, run, &definition, None, &initial, Some(deadline))
                    .await
                    .map_err(enqueue)
            }
        }
    }

    /// Stops a run a user cancelled (C12): its open step is `CANCELLED` and its pending signals
    /// `DISCARDED` (spec p3/08 C6, C13), its children are cancelled, its parent is woken and its
    /// job run ends `CANCELLED`.
    async fn stop(&self, tx: &mut TenantTx<'_>, run: Uuid) -> Result<(), WriteError> {
        store::stop_cancelled(tx, run).await.map_err(internal("cancel"))?;
        store::close_steps(tx, &[run], "CANCELLED", None)
            .await
            .map_err(internal("cancel"))?;
        store::discard_signals(tx, run).await.map_err(internal("cancel"))?;
        store::cancel_below(tx, run).await.map_err(internal("cancel"))?;
        let Some(stopped) = store::lock(tx, run).await.map_err(internal("cancel"))? else {
            return Ok(());
        };
        // Kn-dev spec p4/04 C15a: a cancelled run's module tasks end with it.
        crate::module_tasks::cancel_ended(tx, stopped.root())
            .await
            .map_err(internal("cancel"))?;
        engine::ended(tx, &self.queue, &stopped, "CANCELLED", None)
            .await
            .map_err(|e| WriteError::Internal(format!("cancel: {e}")))
    }
}

impl EffectHook for StartOrStop {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let tx = tenant_tx(tx)?;
            match previous {
                None => self.start(tx, stored).await?,
                Some(previous) => {
                    let cancelled =
                        text(stored, "status") == Some("CANCELLED") && text(previous, "status") != Some("CANCELLED");
                    if cancelled && let Some(run) = id_of(stored, "id") {
                        self.stop(tx, run).await?;
                    }
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

struct ActiveRuns;

impl DeleteGuard for ActiveRuns {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(flow) = id_of(record, "id") else { return Ok(()) };
            let Some(tenant) = tx.tenant() else { return Ok(()) };
            let active = match tx {
                Tx::Tenant(t) => store::active_runs(t.conn(), tenant.as_uuid(), flow, ACTIVE_RUNS_LISTED).await,
                Tx::PlatformFor(t, _) | Tx::Platform(t) => {
                    store::active_runs(t.conn(), tenant.as_uuid(), flow, ACTIVE_RUNS_LISTED).await
                }
            }
            .map_err(internal("active runs"))?;
            if active.is_empty() {
                return Ok(());
            }
            let mut meta = Map::new();
            meta.insert(
                "activeRuns".into(),
                Value::Array(
                    active
                        .iter()
                        .map(|id| json!(context.pipeline.wire_id(FLOW_RUNS, id)))
                        .collect(),
                ),
            );
            Err(WriteError::Conflict {
                code: FLOW_HAS_ACTIVE_RUNS,
                detail: format!("the flow has {} run(s) that have not ended", active.len()),
                meta,
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, FLOW_RUNS, &["status", "flow"])
    }
}

struct ScheduledFlow;

impl ValidatorHook for ScheduledFlow {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if text(after, "jobType") != Some(JOB_TYPE) {
                return Ok(Vec::new());
            }
            let Tx::Tenant(tx) = tx else { return Ok(Vec::new()) };
            let parameters = after.get("parameters").cloned().unwrap_or_else(|| json!({}));
            // A missing or malformed name is the type's parametersSchema's.
            let Some(name) = parameters.get("flow").and_then(Value::as_str) else {
                return Ok(Vec::new());
            };
            let Some(flow) = store::flow_by_name(tx, name).await.map_err(internal("flow"))? else {
                return Ok(vec![FieldError::new(
                    "parameters/flow",
                    "reference",
                    format!("no flow is named {name}"),
                )]);
            };
            let input = parameters.get("input").cloned().unwrap_or_else(|| json!({}));
            let schema = store::input_schema_of(tx, flow.input_schema.as_ref(), &flow.trigger)
                .await
                .map_err(internal("flow input schema"))?;
            Ok(match schema.as_ref() {
                Some(schema) => violations("parameters/input", schema, &input),
                None => Vec::new(),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::AnyUpdate, SCHEDULED_JOBS, &["jobType", "parameters"]);
        for trigger in [Trigger::AnyCreate, Trigger::AnyUpdate] {
            reads.extend(StoredRead::each(&trigger, FLOWS, &["name", "inputSchema", "trigger"]));
            reads.extend(StoredRead::each(&trigger, EVENT_TYPES, &["name", "inputSchema"]));
        }
        reads
    }
}
