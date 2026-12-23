//! `record.transaction` (kn-dev spec p10/02 R25): up to `atomic.max-operations` record writes of
//! one flow step, all or nothing. The step's own transaction is the group: each operation is the
//! matching `record.create`, `record.update` or `record.delete` through the record entry (flow
//! access per collection, the run's actor, every stage), the group's registered checks run once
//! after the last, and the first failure fails the task as the flow error its single write names,
//! with `details` for every failed operation (pointers into the tool's `operations`).

use std::collections::{BTreeMap, BTreeSet};

use core_api::ApiError;
use core_api::atomic::{self, Aborted, Finished, Kind, Limits, Operation, Runner, Step, Stepped, Style};
use core_api::records::{self as entry, ToolOperation, ToolReady};
use core_authz::records::{Identity, RecordGate};
use core_flow_runs::errors::FlowError;
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_metadata::EntryStamp;
use core_metadata::extensions::WriteSession;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use core_api::RecordsState;

use super::{ACTOR_UNAVAILABLE, refusal, spend};

/// `record.transaction`.
pub const KEY: &str = "record.transaction";

/// The tool, over the record entry.
pub(super) struct Transaction {
    pub(super) records: std::sync::Arc<RecordsState<RecordGate>>,
}

struct Ready<'a> {
    records: &'a RecordsState<RecordGate>,
    identity: Identity,
    ready: ToolReady,
    operations: Vec<Operation>,
    limits: Limits,
    run: Uuid,
    root: Uuid,
}

impl StepTool for Transaction {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let (identity, ready, limits) = acting(&self.records, &call).await?;
            let operations = atomic::parse_tool(call.parameters, limits.operations).map_err(|error| refusal(&error))?;
            if let Some(mixed) = atomic::ddl_mixed(&operations) {
                return Err(refusal(&mixed));
            }
            let prepared: Box<dyn Prepared + 'a> = Box::new(Ready {
                records: &self.records,
                identity,
                ready,
                operations,
                limits,
                run: call.run_id,
                root: call.root_run_id,
            });
            Ok(prepared)
        }
        .boxed()
    }
}

/// The run's identity for a write step, one unit of the tenant's admission spent for the group
/// (kn-dev spec p3/06 D5), and what the record entry reads before the step's transaction.
pub(super) async fn acting(
    records: &RecordsState<RecordGate>,
    call: &ToolCall<'_>,
) -> Result<(Identity, ToolReady, Limits), FlowError> {
    let binding = call.context.filter(|context| !context.is_system()).and_then(|context| {
        Some(kn_service::assertion::Binding {
            node: context.node(),
            assignment: context.assignment()?,
        })
    });
    let (actor, identity) = call
        .actor
        .and_then(|actor| {
            let gate = records.gate();
            let identity = match binding {
                Some(binding) => gate.bound_run_identity(call.tenant.id(), actor, call.actor_via, binding),
                None => gate.run_identity(call.tenant.id(), actor, call.actor_via),
            }?;
            Some((actor, identity))
        })
        .ok_or_else(|| FlowError::new(ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
    spend(records, call.tenant, actor, binding.map(|binding| binding.node)).await?;
    let view = records
        .settings()
        .tenant(call.tenant.id())
        .await
        .map_err(|_| FlowError::new(super::BUSY, "the tenant's settings could not be read"))?;
    let limits = Limits::of(&view);
    let ready = entry::tool_ready(records, &identity)
        .await
        .map_err(|error| refusal(&error))?;
    Ok((identity, ready, limits))
}

/// Runs each step as the matching record tool call, in the step's transaction.
pub(super) struct FlowRunner<'r, 't, 'db> {
    pub(super) records: &'r RecordsState<RecordGate>,
    pub(super) identity: &'r Identity,
    pub(super) ready: &'r ToolReady,
    pub(super) run: Uuid,
    pub(super) root: Uuid,
    pub(super) tx: &'t mut TenantTx<'db>,
    pub(super) pending: Vec<kn_outbox::PendingReceipt>,
    pub(super) literal: BTreeSet<String>,
    /// A ledger posting's one session and each entry's stamp (kn-dev spec p10/04 R10).
    pub(super) ledger: Option<(&'r WriteSession, &'r BTreeMap<usize, EntryStamp>)>,
}

impl Runner for FlowRunner<'_, '_, '_> {
    fn run<'a>(&'a mut self, step: Step<'a>) -> BoxFuture<'a, Result<Stepped, ApiError>> {
        Box::pin(async move {
            let call = entry::ToolCall {
                slug: self.identity.slug(),
                collection: step.collection,
                operation: step.operation.clone(),
                run: self.run,
                correlation_id: self.root,
                literal: &self.literal,
                module_read: false,
            };
            let answer = match self.ledger {
                Some((session, stamps)) => {
                    session.stamp_ledger_entry(stamps.get(&step.index).cloned());
                    let answer =
                        entry::session_tool_call(self.records, self.identity, self.ready, self.tx, &call, session)
                            .await;
                    session.stamp_ledger_entry(None);
                    answer?
                }
                None => entry::grouped_tool_call(self.records, self.identity, self.ready, self.tx, &call).await?,
            };
            let written = u64::try_from(answer.pending.len()).unwrap_or(u64::MAX);
            self.pending.extend(answer.pending);
            let resource = answer
                .document
                .and_then(|mut document| document.get_mut("data").map(Value::take));
            let id = match (&step.operation, &resource) {
                (ToolOperation::Update(id, _) | ToolOperation::Delete(id), _) => Some(id.clone()),
                (_, Some(resource)) => resource.get("id").and_then(Value::as_str).map(str::to_owned),
                _ => None,
            };
            Ok(Stepped {
                id,
                resource: resource.filter(|_| step.kind != Kind::Remove),
                written,
                warnings: answer.warnings,
            })
        })
    }
}

impl Prepared for Ready<'_> {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let mut runner = FlowRunner {
                records: self.records,
                identity: &self.identity,
                ready: &self.ready,
                run: self.run,
                root: self.root,
                tx,
                pending: Vec::new(),
                literal: BTreeSet::new(),
                ledger: None,
            };
            let finished = match atomic::run(&self.operations, self.limits, &mut runner).await {
                Ok(finished) => finished,
                Err(Aborted::TooLarge { limit }) => return Err(refusal(&atomic::too_large(limit))),
                Err(Aborted::Fault { index, error }) => {
                    let located = self
                        .operations
                        .iter()
                        .find(|operation| operation.index == index)
                        .map_or(error.clone(), |operation| atomic::locate(operation, error, Style::Tool));
                    return Err(refusal(&located));
                }
            };
            let pending = std::mem::take(&mut runner.pending);
            let tx = runner.tx;
            let Finished {
                resources,
                ids,
                failed,
                touched,
                ..
            } = finished;
            if let Some(error) = atomic::failure(&self.operations, failed, Style::Tool) {
                return Err(refusal(&error));
            }
            if let Err(refused) = entry::run_group_checks(self.records, tx, &touched).await {
                return Err(refusal(&atomic::refusal(refused, &self.operations, Style::Tool)));
            }
            let results: Vec<Value> = self
                .operations
                .iter()
                .map(|operation| {
                    let id = ids.get(operation.index).cloned().flatten().unwrap_or_default();
                    match resources.get(operation.index).cloned().flatten() {
                        Some(resource) => entry::tool_resource(&resource),
                        None => json!({"type": operation.collection, "id": id, "deleted": true}),
                    }
                })
                .collect();
            Ok(StepAnswer {
                output: json!({ "results": results }),
                pending,
            })
        }
        .boxed()
    }
}
