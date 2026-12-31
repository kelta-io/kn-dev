//! The record tools (kn-dev spec p3/06): `record.create`, `record.update`, `record.delete`,
//! `record.query` and `record.aggregate`, the flow engine's step tools (spec p3/03) that read and
//! write records as the run's actor.
//!
//! Each call goes through the record entry the API uses, split at the transaction (C3): before
//! the step's transaction, the run's identity (`RecordGate::run_identity`, C2) and
//! `core_api::records::tool_ready` (authorization converged now, never a wait); in a savepoint of
//! it, `core_api::records::tool_call`, which runs the matching route's own stages and commits
//! nothing. A refusal is the flow error its record answer names (C6), with `details` and a cause
//! of codes and pointers, never a value. This module is the only caller of `run_identity`
//! (`core_authz::run_identity::only_the_record_tools_build_it`), which [`projection`] also uses
//! for a record run's state (kn-dev spec p3/07 C6): the values its actor reads, and
//! [`principal_projection`] for a module delivery's record (kn-dev spec p4/05 C12). A module's
//! wasm capability reads and writes as its install's principal through [`principal_read`] and
//! [`principal_writes`] (kn-dev spec p4/11 → Host functions).
//!
//! `approval.submit` (kn-dev spec p3/11 C15) is a record tool too: a `POST /api/approval-requests`
//! naming the record, as the run's actor, after the record's collection's flow access (`write`)
//! and its process, named by `name`, resolved in the step's transaction. Its approval refusals
//! are `Approval.NotApplicable` and `Approval.OutcomeRefused`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use core_api::ApiError;
use core_api::records::{self as entry, ToolOperation, ToolReady};
use core_authz::records::{Identity, RecordGate};
use core_flow_runs::errors::{self, Detail, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall, Tools};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{TenantScope, TenantTx};
use kn_rate::policy::API_CALLS_PER_DAY;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use core_api::RecordsState;

use crate::admission::ledger::{self, Spend};

pub mod audit_record;
pub mod documents;
pub mod forms;
pub mod literals;
pub mod posting;
pub mod transaction;

/// The six keys, each a `flow-tools` core entry of kn-core's package (C1).
pub const KEYS: [&str; 6] = [CREATE, UPDATE, DELETE, QUERY, AGGREGATE, TRANSACTION];
/// `record.transaction` (kn-dev spec p10/02 R25).
pub const TRANSACTION: &str = transaction::KEY;
/// `record.create`.
pub const CREATE: &str = "record.create";
/// `record.update`.
pub const UPDATE: &str = "record.update";
/// `record.delete`.
pub const DELETE: &str = "record.delete";
/// `record.query`.
pub const QUERY: &str = "record.query";
/// `record.aggregate`.
pub const AGGREGATE: &str = "record.aggregate";
/// Submits a record for approval (kn-dev spec p3/11 C15).
pub const SUBMIT: &str = "approval.submit";
/// `record.transition` (kn-dev spec p10/01 R21).
pub const TRANSITION: &str = "record.transition";
/// The submit's collection.
const REQUESTS: &str = "approval-requests";

/// `404`: a missing collection or record, one outside the actor's owner scope, another tenant's.
pub const NOT_FOUND: &str = "Record.NotFound";
/// `403` of any code, and a collection without the tool's flow access.
pub const FORBIDDEN: &str = "Record.Forbidden";
/// `details.reason` of a [`FORBIDDEN`] for a `root` collection named by a run below the root
/// (kn-dev spec p9/06 R18).
pub const ROOT_COLLECTION: &str = "root-collection";
/// `400` field codes and `ROLLUP_OVERFLOW`.
pub const INVALID: &str = "Record.Invalid";
/// `VALIDATION_RULE_FAILED`, `VALIDATION_RULE_ERROR`.
pub const RULE_FAILED: &str = "Record.RuleFailed";
/// `STALE_WRITE`, `UNIQUE_VIOLATION`, `REFERENCED_RECORD`, `CASCADE_TOO_LARGE`,
/// `CONFIRMATION_REQUIRED`, `IN_USE`, `RECORD_LOCKED`.
pub const CONFLICT: &str = "Record.Conflict";
/// `QUOTA_EXCEEDED`.
pub const QUOTA_EXCEEDED: &str = "Record.QuotaExceeded";
/// `INVALID_QUERY`, `AGGREGATE_TOO_LARGE`.
pub const QUERY_INVALID: &str = "Record.QueryInvalid";
/// `DATABASE_BUSY`, `AUDIT_LIMIT_EXCEEDED`, authorization not converged, an exhausted admission
/// budget (D5).
pub const BUSY: &str = "Record.Busy";
/// The run's actor is no `ACTIVE` user of a routable tenant with `API_ACCESS` (C2).
pub const ACTOR_UNAVAILABLE: &str = "Record.ActorUnavailable";
/// No process applies, the record has a pending request, or a step has no approver (C15).
pub const NOT_APPLICABLE: &str = "Approval.NotApplicable";
/// The record refused the submit's field updates (C15).
pub const OUTCOME_REFUSED: &str = "Approval.OutcomeRefused";

/// Every name a record tool raises besides the engine's (`States.Timeout`, `States.TaskFailed`).
pub const NAMES: [&str; 10] = [
    NOT_FOUND,
    FORBIDDEN,
    INVALID,
    RULE_FAILED,
    CONFLICT,
    QUOTA_EXCEEDED,
    QUERY_INVALID,
    BUSY,
    ACTOR_UNAVAILABLE,
    errors::TIMEOUT,
];

/// How run actor `actor` of `tenant` reads `collection`, in `tx` (kn-dev spec p3/07 C6): what a
/// record run's `$.record` and `$.trigger` hold for it. `None`: the tenant answers no requests, or
/// the actor reads none of the collection; the state then names the record's type and id only.
///
/// # Errors
/// The gate's answer (authorization not converged, a database error).
///
/// `via` is the run's `actorVia` (kn-dev spec p5/01 C21): the projection is two-sided too, and a
/// delegation that no longer holds projects nothing (the run's first step is then refused).
pub(crate) async fn projection(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    actor: Uuid,
    via: Option<Uuid>,
    tx: &mut TenantTx<'_>,
    collection: &core_model::Collection,
) -> Result<Option<entry::ToolProjection>, ApiError> {
    let Some(identity) = records.gate().run_identity(tenant, actor, via) else {
        return Ok(None);
    };
    match entry::tool_projection(records, &identity, tx, collection).await {
        Err(error) if via.is_some() && error.status() == axum::http::StatusCode::FORBIDDEN => Ok(None),
        answer => answer,
    }
}

/// How module install principal `principal` of `tenant` reads `collection`, in `tx` (kn-dev spec
/// p4/05 C12): the fields and rows of a record event's delivery. `None`: the tenant answers no
/// requests, or the principal reads none of the collection.
///
/// # Errors
/// The gate's answer (authorization not converged, a database error).
pub(crate) async fn principal_projection(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    principal: Uuid,
    tx: &mut TenantTx<'_>,
    collection: &core_model::Collection,
) -> Result<Option<entry::ToolProjection>, ApiError> {
    let Some(identity) = records.gate().run_identity(tenant, principal, None) else {
        return Ok(None);
    };
    entry::reader_projection(records, &identity, tx, collection).await
}

/// The fields of `collection` that module install principal `principal` of `tenant` may write
/// now, in `tx` (kn-dev spec p4/11 → Stage 6b): what a hook's `change` may set. `None`: the tenant
/// answers no requests, or the principal may not write the collection.
///
/// # Errors
/// The gate's answer (authorization not converged, a database error).
pub(crate) async fn principal_writes(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    principal: Uuid,
    tx: &mut TenantTx<'_>,
    collection: &core_model::Collection,
    create: bool,
) -> Result<Option<BTreeSet<String>>, ApiError> {
    let Some(identity) = records.gate().run_identity(tenant, principal, None) else {
        return Ok(None);
    };
    entry::writer_fields(records, &identity, tx, collection, create).await
}

/// One record read of a module's wasm capability (kn-dev spec p4/11 → Host functions), as the
/// install's principal `principal`, in a savepoint of `tx`, the write's own transaction: the
/// record entry's list or get, so authorization, field security, owner scope and encryption apply
/// as on the public API. The answer is the route's document; a sealed value is never opened.
///
/// # Errors
/// The route's answer: the status and code it would serve. `401` when the tenant answers no
/// requests or the principal is no user of it.
pub(crate) async fn principal_read(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    principal: Uuid,
    tx: &mut TenantTx<'_>,
    collection: &str,
    operation: ToolOperation,
    correlation_id: Uuid,
) -> Result<Value, ApiError> {
    let Some(identity) = records.gate().run_identity(tenant, principal, None) else {
        return Err(ApiError::unauthorized());
    };
    let ready = entry::tool_ready(records, &identity).await?;
    let literal = BTreeSet::new();
    let call = entry::ToolCall {
        slug: identity.slug(),
        collection,
        operation,
        run: Uuid::nil(),
        correlation_id,
        literal: &literal,
        module_read: true,
    };
    let answer = entry::tool_call(records, &identity, &ready, tx, &call).await?;
    Ok(answer.document.unwrap_or(Value::Null))
}

/// What a record-access check asks of each record (kn-dev spec p6/04 C6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecordAccess {
    /// The decision of a `GET /{collection}/{id}`.
    Read,
    /// The decision of an empty `PATCH /{collection}/{id}`: read, then the update admission.
    Update,
}

/// Who [`principal_record_access`] decides for: the principal, the install it acts through
/// (kn-dev spec p8/05 C9) and, for a user's route call, the node its request was bound to (kn-dev
/// spec p9/03 R39).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asker {
    pub(crate) principal: Uuid,
    pub(crate) via: Option<Uuid>,
    pub(crate) binding: Option<kn_service::assertion::Binding>,
}

/// **The record-access decision** of kn-dev spec p6/04 C6: for each of `ids`, whether
/// `principal` (a user of `tenant`, or an install's service principal) would be admitted by a
/// `GET` (`Read`) or an empty `PATCH` (`Update`) of that record of `collection`: the collection
/// grants, owner scope (spec p2/25) and row predicates (spec p2/14), through the steps the
/// credential test admits with (`core_api::records::admit_update`). One `TenantTx` of the tenant,
/// rolled back: nothing is written. A record that does not exist, an id that is not a UUID and a
/// record the principal cannot read all answer `false`, so they are never told apart; an
/// unknown collection or one the principal may not read answers `false` for every id.
///
/// # Errors
/// `401` when the tenant answers no requests or the principal is no active user of it; the
/// gate's `503` while authorization has not converged; a database error.
pub(crate) async fn principal_record_access(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    asker: Asker,
    collection: &str,
    ids: &[String],
    access: RecordAccess,
) -> Result<Vec<bool>, ApiError> {
    // Kn-dev spec p8/05 C9, p8/06 R7: with `via`, the identity is delegated, so the caller is
    // built two-sided (`principal::delegate`) and an install whose delegation no longer holds is
    // refused. Kn-dev spec p9/03 R39: with `binding`, it reads at that node, the assignment
    // checked live.
    let Asker {
        principal,
        via,
        binding,
    } = asker;
    let identity = match binding {
        Some(binding) => records.gate().bound_run_identity(tenant, principal, via, binding),
        None => records.gate().run_identity(tenant, principal, via),
    };
    let Some(identity) = identity else {
        return Err(ApiError::unauthorized());
    };
    identity_record_access(records, &identity, collection, ids, access).await
}

/// [`principal_record_access`] for a verified request's own `identity` (kn-dev spec p8/19 R11: a
/// launch's record, as its caller, delegation included).
///
/// # Errors
/// As [`principal_record_access`].
pub(crate) async fn identity_record_access(
    records: &RecordsState<RecordGate>,
    identity: &core_authz::records::Identity,
    collection: &str,
    ids: &[String],
    access: RecordAccess,
) -> Result<Vec<bool>, ApiError> {
    use core_api::records::Gate as _;
    use core_api::records::Operation;
    use core_query::Fresh;

    let gate = records.gate();
    gate.ready(identity).await?;
    let scope = gate.scope(identity);
    // Kn-dev spec p9/03 R39: the identity's own node (the root for an unbound run).
    let mut tx = records
        .db()
        .begin_tenant(&scope, gate.binding(identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(identity, &mut tx).await?;
    let engine = records
        .engine()
        .with_user_authorization(gate.authorization(identity, &caller));
    let mut answers = vec![false; ids.len()];
    let Ok(resolved) = engine.resolve(&mut tx, collection, Fresh::Registry).await else {
        tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
        return Ok(answers);
    };
    let collection = resolved.collection.clone();
    let Ok(read) = gate.access(&caller, &mut tx, &collection, Operation::Read).await else {
        tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
        return Ok(answers);
    };
    for (id, answer) in ids.iter().zip(answers.iter_mut()) {
        // A display-field lookup never stands in for an id.
        if !kn_wire_id::is_wire_shaped(id) {
            continue;
        }
        let savepoint = tx.savepoint().await.map_err(|e| ApiError::internal(&e))?;
        let readable = engine.get(&mut tx, &collection, id, &read).await.is_ok();
        *answer = match access {
            RecordAccess::Read => readable,
            RecordAccess::Update => {
                if readable {
                    match entry::admit_update(gate, &engine, &mut tx, &caller, &collection, id, None, None).await {
                        // Kn-dev spec p9/12 R26: a record at a frozen node takes no update, so a
                        // native module (kn-files) adds and removes nothing there.
                        Ok(stored) => core_metadata::placement::stored_frozen(
                            &mut core_metadata::store::Tx::Tenant(&mut tx),
                            &collection,
                            &stored,
                            false,
                        )
                        .await
                        .is_ok(),
                        Err(_) => false,
                    }
                } else {
                    false
                }
            }
        };
        tx.rollback_to_savepoint(savepoint)
            .await
            .map_err(|e| ApiError::internal(&e))?;
    }
    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    Ok(answers)
}

/// Whether `collection` exists in the tenant of `scope` and, when it does, whether each of `ids`
/// names one of its records (kn-dev spec p6/04 C6 `exists`, a job's question): no principal, no
/// access decision, nothing written. An id that is not a UUID does not exist.
///
/// Only a definition the database does not hold is "gone": the asker deletes what is gone for good
/// (kn-files' sweep), so the registry, which may lag, never answers, and a lookup that fails is an
/// error, never `false`.
///
/// # Errors
/// A database error, or [`EngineError`](core_query::EngineError)'s while the tenant's
/// authorization snapshot is reloading.
pub(crate) async fn records_exist(
    records: &RecordsState<RecordGate>,
    scope: &TenantScope,
    collection: &str,
    ids: &[String],
) -> Result<(bool, Vec<bool>), ApiError> {
    use core_query::Fresh;

    let mut tx = records
        .db()
        .begin_tenant_read(scope, kn_db::NodeBinding::root("kn-core:record_tools"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let mut answers = vec![false; ids.len()];
    let resolved = match records
        .engine()
        .resolve(&mut tx, collection, Fresh::Database { lock: false })
        .await
    {
        Ok(resolved) => resolved,
        Err(core_query::EngineError::CollectionNotFound(_)) => {
            tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
            return Ok((false, answers));
        }
        Err(error) => return Err(error.into()),
    };
    for (id, answer) in ids.iter().zip(answers.iter_mut()) {
        // Kn-dev spec p10/09 R37: a record tool names a record by its wire id.
        if let Ok(uuid) = resolved.collection.prefixes.stored(collection, id) {
            *answer = core_metadata::store::exists(
                &mut core_metadata::store::Tx::Tenant(&mut tx),
                &resolved.collection,
                uuid,
            )
            .await
            .map_err(|e| ApiError::internal(&e))?;
        }
    }
    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    Ok((true, answers))
}

/// The run's identity for the documents tools `document.generate` and `form.start` (kn-dev spec
/// p6/12 C29, p6/17 R29), and a form's signer and `runAs` user where the caller is another (kn-dev
/// spec p6/17 R9, R11, R22: `form_documents::resolve::identity_of`), so the run-identity scan
/// (spec p3/06 C2) keeps its two paths. `None`:
/// the tenant answers no requests, or the actor is no user of it. With `binding` (a run below the
/// root, kn-dev spec p9/06 R18, R32), it reads at the run's node as its assignment.
pub(crate) fn run_identity_for_documents(
    records: &RecordsState<RecordGate>,
    tenant: kn_db::TenantId,
    actor: Uuid,
    via: Option<Uuid>,
    binding: Option<kn_service::assertion::Binding>,
) -> Option<Identity> {
    match binding {
        Some(binding) => records.gate().bound_run_identity(tenant, actor, via, binding),
        None => records.gate().run_identity(tenant, actor, via),
    }
}

/// The record tools over `records`, keyed for the engine's tool table.
pub fn tools(records: RecordsState<RecordGate>) -> Tools {
    let shared = Arc::new(records);
    [
        (CREATE, Kind::Create),
        (UPDATE, Kind::Update),
        (DELETE, Kind::Delete),
        (QUERY, Kind::Query),
        (AGGREGATE, Kind::Aggregate),
        (SUBMIT, Kind::Submit),
        (TRANSITION, Kind::Transition),
    ]
    .into_iter()
    .fold(Tools::new(), |tools, (key, kind)| {
        let tool: Arc<dyn StepTool> = Arc::new(RecordTool {
            kind,
            records: shared.clone(),
        });
        tools.with_step(key, tool)
    })
    .with_step(
        audit_record::KEY,
        Arc::new(audit_record::AuditRecord {
            records: shared.clone(),
        }) as Arc<dyn StepTool>,
    )
    .with_step(
        TRANSACTION,
        Arc::new(transaction::Transaction {
            records: shared.clone(),
        }) as Arc<dyn StepTool>,
    )
    .with_step(
        posting::POST,
        Arc::new(posting::Ledger {
            records: shared.clone(),
            reverse: false,
        }) as Arc<dyn StepTool>,
    )
    .with_step(
        posting::REVERSE,
        Arc::new(posting::Ledger {
            records: shared,
            reverse: true,
        }) as Arc<dyn StepTool>,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Create,
    Update,
    Delete,
    Query,
    Aggregate,
    Submit,
    Transition,
}

struct RecordTool {
    kind: Kind,
    records: Arc<RecordsState<RecordGate>>,
}

/// One call, ready for the step's transaction.
struct Ready<'a> {
    kind: Kind,
    records: &'a RecordsState<RecordGate>,
    identity: Identity,
    ready: ToolReady,
    collection: String,
    operation: ToolOperation,
    run: Uuid,
    root: Uuid,
    literal: BTreeSet<String>,
    parameters: Value,
}

impl StepTool for RecordTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            // C2: a run acts only as a user of its own tenant, never as a guest or the platform.
            // Kn-dev spec p9/06 R18: a run below the root acts through its stored assignment, at
            // its node: the step's transaction is bound there, and the caller read checks that
            // assignment live and takes its profile.
            let binding = call.context.filter(|context| !context.is_system()).and_then(|context| {
                Some(kn_service::assertion::Binding {
                    node: context.node(),
                    assignment: context.assignment()?,
                })
            });
            let (actor, identity) = call
                .actor
                .and_then(|actor| {
                    let gate = self.records.gate();
                    let identity = match binding {
                        Some(binding) => gate.bound_run_identity(call.tenant.id(), actor, call.actor_via, binding),
                        None => gate.run_identity(call.tenant.id(), actor, call.actor_via),
                    }?;
                    Some((actor, identity))
                })
                .ok_or_else(|| FlowError::new(ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
            spend(&self.records, call.tenant, actor, binding.map(|binding| binding.node)).await?;
            let (collection, operation) = operation(self.kind, call.parameters)?;
            let ready = entry::tool_ready(&self.records, &identity)
                .await
                .map_err(|error| refusal(&error))?;
            let literal = literal_names(call.written, &collection);
            let prepared: Box<dyn Prepared + 'a> = Box::new(Ready {
                kind: self.kind,
                records: &self.records,
                identity,
                ready,
                collection,
                operation,
                run: call.run_id,
                root: call.root_run_id,
                literal,
                parameters: call.parameters.clone(),
            });
            Ok(prepared)
        }
        .boxed()
    }
}

impl Prepared for Ready<'_> {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let operation = match self.kind {
                Kind::Submit => submission(self.records, tx, &self.parameters).await?,
                _ => self.operation.clone(),
            };
            let call = entry::ToolCall {
                slug: self.identity.slug(),
                collection: &self.collection,
                operation,
                run: self.run,
                correlation_id: self.root,
                literal: &self.literal,
                module_read: false,
            };
            let answer = entry::tool_call(self.records, &self.identity, &self.ready, tx, &call)
                .await
                .map_err(|error| match self.kind {
                    Kind::Submit => submit_refusal(&error),
                    _ => refusal(&error),
                })?;
            let output = output(self.kind, &self.collection, &call, answer.document.as_ref())?;
            Ok(StepAnswer {
                output,
                pending: answer.pending,
            })
        }
        .boxed()
    }
}

/// D5: a call takes one unit of the tenant's admission, as the actor, when the budget is finite.
/// The tenant's settings view skips the authority on an unlimited budget, as the edge's view
/// does; the authority reads the policy again under its guards. Exhausted, the next attempt
/// waits for the budget's retry time; an authority that cannot answer is busy too, as its `503`.
pub(crate) async fn spend(
    records: &RecordsState<RecordGate>,
    tenant: &TenantScope,
    actor: Uuid,
    node: Option<Uuid>,
) -> Result<(), FlowError> {
    let finite = match records.settings().tenant(tenant.id()).await {
        Ok(view) => !matches!(view.get::<Option<u64>>(API_CALLS_PER_DAY), Ok(None)),
        Err(_) => true,
    };
    if !finite {
        return Ok(());
    }
    match ledger::spend(records.db(), tenant, actor, node).await {
        Ok(Spend::Unlimited | Spend::Spent) => Ok(()),
        Ok(Spend::Exhausted { retry_ms }) => {
            Err(FlowError::new(BUSY, "the tenant's admission budget is spent")
                .retry_after(Duration::from_millis(retry_ms)))
        }
        Ok(Spend::Zero) => Err(FlowError::new(BUSY, "the tenant's admission budget is zero")),
        Err(refusal) => Err(FlowError::new(BUSY, format!("admission is unavailable: {refusal}"))),
    }
}

/// `parameters` as the matching route's request (C1, C9, C10). The engine checked them against
/// the tool's `inputSchema`; names that would leave their query parameter are refused here.
fn operation(kind: Kind, parameters: &Value) -> Result<(String, ToolOperation), FlowError> {
    let text = |key: &str| parameters.get(key).and_then(Value::as_str).map(str::to_owned);
    let collection = text("collection").ok_or_else(|| invalid_parameters("collection"))?;
    let id = || text("id").ok_or_else(|| invalid_parameters("id"));
    let operation = match kind {
        Kind::Create => ToolOperation::Create(document(&collection, None, parameters)),
        Kind::Update => {
            let id = id()?;
            if parameters.get("attributes").is_none() && parameters.get("references").is_none() {
                return Err(
                    FlowError::new(INVALID, "required at /data/attributes").with_details(vec![Detail {
                        code: "required".to_owned(),
                        pointer: Some("/data/attributes".to_owned()),
                        parameter: None,
                        rule: None,
                    }]),
                );
            }
            ToolOperation::Update(id.clone(), document(&collection, Some(&id), parameters))
        }
        Kind::Delete => ToolOperation::Delete(id()?),
        Kind::Transition => {
            let id = id()?;
            let transition = text("transition").ok_or_else(|| invalid_parameters("transition"))?;
            let mut attributes = Map::new();
            attributes.insert("transition".into(), json!(transition));
            for key in ["lifecycle", "reason", "effectiveDate", "fields"] {
                if let Some(value) = parameters.get(key) {
                    attributes.insert(key.into(), value.clone());
                }
            }
            let document = json!({"data": {
                "type": "record-transitions",
                "attributes": attributes,
                "relationships": {"record": {"data": {"type": collection, "id": id}}},
            }});
            ToolOperation::Transition(id, Bytes::from(document.to_string()))
        }
        Kind::Query => ToolOperation::List(query_params(&collection, parameters)?),
        Kind::Aggregate => ToolOperation::Aggregate(aggregate_params(parameters)?),
        // Built in the step's transaction ([`submission`]): its process is named by key.
        Kind::Submit => return Ok((REQUESTS.to_owned(), ToolOperation::Create(Bytes::new()))),
    };
    Ok((collection, operation))
}

/// The submit's `POST /api/approval-requests` (kn-dev spec p3/11 C15), in the step's transaction:
/// the record's collection needs flow access `write` (`Record.Forbidden`), and the process its
/// name resolves to (`Approval.NotApplicable` when none has it).
async fn submission(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    parameters: &Value,
) -> Result<ToolOperation, FlowError> {
    let text = |key: &str| parameters.get(key).and_then(Value::as_str);
    let collection = text("collection").ok_or_else(|| invalid_parameters("collection"))?;
    let id = text("id").ok_or_else(|| invalid_parameters("id"))?;
    match records
        .engine()
        .resolve(tx, collection, core_query::Fresh::Registry)
        .await
    {
        Ok(resolved) if resolved.collection.spec.flow_access.writes() => {}
        Ok(_) => {
            return Err(FlowError::new(
                FORBIDDEN,
                format!("Flows may not submit {collection} records"),
            ));
        }
        Err(error) => return Err(refusal(&ApiError::from(error))),
    }
    let mut relationships = Map::new();
    relationships.insert("record".into(), json!({"data": {"type": collection, "id": id}}));
    if let Some(name) = text("process") {
        let process: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM approval_process WHERE tenant_id = $1 AND name = $2")
                .bind(tx.tenant().as_uuid())
                .bind(name)
                .fetch_optional(tx.conn())
                .await
                .map_err(|_| FlowError::new(BUSY, "the process could not be read"))?;
        let process = process.ok_or_else(|| FlowError::new(NOT_APPLICABLE, "no approval process has that name"))?;
        let process_id = records.wire_id("approval-processes", process);
        relationships.insert(
            "process".into(),
            json!({"data": {"type": "approval-processes", "id": process_id}}),
        );
    }
    let mut data = Map::new();
    data.insert("type".into(), json!(REQUESTS));
    if let Some(comment) = parameters.get("comment") {
        data.insert("attributes".into(), json!({ "comment": comment }));
    }
    data.insert("relationships".into(), Value::Object(relationships));
    Ok(ToolOperation::Create(Bytes::from(json!({ "data": data }).to_string())))
}

/// A submit's refusal (C15): the approval codes by their tool names, the rest as a record tool's.
fn submit_refusal(error: &ApiError) -> FlowError {
    let mut refused = refusal(error);
    match error.code() {
        "APPROVAL_NOT_APPLICABLE" | "APPROVAL_PENDING" | "APPROVER_UNAVAILABLE" => {
            NOT_APPLICABLE.clone_into(&mut refused.name)
        }
        "APPROVAL_OUTCOME_REFUSED" => OUTCOME_REFUSED.clone_into(&mut refused.name),
        _ => {}
    }
    refused
}

fn invalid_parameters(member: &str) -> FlowError {
    FlowError::new(errors::PARAMETERS_INVALID, format!("the parameters need {member}"))
}

/// A `POST` or `PATCH` document: the task's `attributes` as given, and each of its `references`
/// as the linkage `data.relationships.<field>.data`. The route checks both as a request's.
fn document(collection: &str, id: Option<&str>, parameters: &Value) -> Bytes {
    let mut data = Map::new();
    data.insert("type".into(), json!(collection));
    if let Some(id) = id {
        data.insert("id".into(), json!(id));
    }
    if let Some(attributes) = parameters.get("attributes") {
        data.insert("attributes".into(), attributes.clone());
    }
    match parameters.get("references") {
        Some(Value::Object(references)) => {
            let relationships: Map<String, Value> = references
                .iter()
                .map(|(field, identifier)| (field.clone(), json!({ "data": identifier })))
                .collect();
            data.insert("relationships".into(), Value::Object(relationships));
        }
        // Not an object: the route answers it as a body whose relationships are not one.
        Some(other) => {
            data.insert("relationships".into(), other.clone());
        }
        None => {}
    }
    Bytes::from(json!({ "data": data }).to_string())
}

/// A field, operator or measure name: what the API's query parameters can carry.
fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A field name, or a `MONEY` field's member `<name>.amount` or `<name>.currency` (spec p10/03
/// R27); whether the name exists is the record API's to answer.
fn is_field_name(name: &str) -> bool {
    let base = name
        .strip_suffix(".amount")
        .or_else(|| name.strip_suffix(".currency"))
        .unwrap_or(name);
    is_name(base)
}

fn query_invalid(parameter: &str, cause: &str) -> FlowError {
    FlowError::new(QUERY_INVALID, format!("INVALID_QUERY at {parameter}: {cause}")).with_details(vec![Detail {
        code: "INVALID_QUERY".to_owned(),
        pointer: None,
        parameter: Some(parameter.to_owned()),
        rule: None,
    }])
}

/// `filter`: `{"<field>": {"<op>": value}}` as `filter[<field>][<op>]=value` (spec p2/03). A list
/// value (`in`, `containsAny`, `containsAll`) is comma-joined, so no item may hold a comma.
fn filter_params(parameters: &Value, params: &mut Vec<(String, String)>) -> Result<(), FlowError> {
    let Some(filter) = parameters.get("filter").and_then(Value::as_object) else {
        return Ok(());
    };
    // By name, so the query is the same whatever order the map keeps.
    let mut fields: Vec<_> = filter.iter().collect();
    fields.sort_by_key(|(field, _)| *field);
    for (field, conditions) in fields {
        let Some(conditions) = conditions.as_object().filter(|_| is_field_name(field)) else {
            return Err(query_invalid(
                &format!("filter[{field}]"),
                "a field takes an object of operators",
            ));
        };
        let mut conditions: Vec<_> = conditions.iter().collect();
        conditions.sort_by_key(|(op, _)| *op);
        for (op, value) in conditions {
            let parameter = format!("filter[{field}][{op}]");
            if !is_name(op) {
                return Err(query_invalid(&parameter, "an operator is a name"));
            }
            let text = match value {
                Value::Array(items) => {
                    let items = items.iter().map(scalar).collect::<Option<Vec<_>>>();
                    match items {
                        Some(items) if items.iter().all(|item| !item.contains(',')) => items.join(","),
                        _ => return Err(query_invalid(&parameter, "a list holds scalars without commas")),
                    }
                }
                other => scalar(other).ok_or_else(|| query_invalid(&parameter, "a value is a scalar"))?,
            };
            params.push((parameter, text));
        }
    }
    Ok(())
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// A list of names as one comma-joined parameter value.
fn names(parameters: &Value, member: &str, parameter: &str) -> Result<Option<String>, FlowError> {
    let Some(items) = parameters.get(member).and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut joined = Vec::with_capacity(items.len());
    for item in items {
        let name = item.as_str().unwrap_or_default();
        let bare = name.strip_prefix('-').filter(|_| member == "sort").unwrap_or(name);
        if !is_field_name(bare) {
            return Err(query_invalid(parameter, "a name holds letters, digits and underscores"));
        }
        joined.push(name);
    }
    Ok((!joined.is_empty()).then(|| joined.join(",")))
}

/// `record.query`'s parameters as `GET /{collection}`'s (C9).
fn query_params(collection: &str, parameters: &Value) -> Result<Vec<(String, String)>, FlowError> {
    let mut params = Vec::new();
    filter_params(parameters, &mut params)?;
    if let Some(sort) = names(parameters, "sort", "sort")? {
        params.push(("sort".into(), sort));
    }
    let fieldset = format!("fields[{collection}]");
    if let Some(fields) = names(parameters, "fields", &fieldset)? {
        params.push((fieldset, fields));
    }
    for (member, parameter) in [("pageSize", "page[size]"), ("page", "page[number]")] {
        if let Some(n) = parameters.get(member).and_then(Value::as_u64) {
            params.push((parameter.into(), n.to_string()));
        }
    }
    Ok(params)
}

/// `record.aggregate`'s parameters as `GET /{collection}/_aggregate`'s (C10).
fn aggregate_params(parameters: &Value) -> Result<Vec<(String, String)>, FlowError> {
    let mut params = Vec::new();
    filter_params(parameters, &mut params)?;
    for member in core_query::aggregate::PARAMETERS {
        if let Some(value) = names(parameters, member, member)? {
            params.push((member.into(), value));
        }
    }
    Ok(params)
}

/// The names the task writes literally under `attributes`: the system-maintained fields its
/// write may hold (C5). A dynamic object (`attributes.$`) names none, and neither does a task
/// whose `collection` is not the literal `collection`: the author named fields of a collection
/// they chose, never of one a launcher passes in.
fn literal_names(written: Option<&Value>, collection: &str) -> BTreeSet<String> {
    let written = written.filter(|written| written.get("collection").and_then(Value::as_str) == Some(collection));
    written
        .and_then(|written| written.get("attributes"))
        .and_then(Value::as_object)
        .map(|attributes| attributes.keys().filter(|key| !key.ends_with(".$")).cloned().collect())
        .unwrap_or_default()
}

/// A record as the tool answers it (C8): [`entry::tool_resource`].
fn resource(value: &Value) -> Value {
    entry::tool_resource(value)
}

/// The tool's output from the route's answer (C1, C4, C9, C10).
fn output(
    kind: Kind,
    collection: &str,
    call: &entry::ToolCall<'_>,
    document: Option<&Value>,
) -> Result<Value, FlowError> {
    let defect = || FlowError::new(errors::TASK_FAILED, "the record entry answered no document");
    match kind {
        Kind::Delete => {
            let ToolOperation::Delete(id) = &call.operation else {
                return Err(defect());
            };
            Ok(json!({"type": collection, "id": id, "deleted": true}))
        }
        Kind::Create | Kind::Update | Kind::Submit | Kind::Transition => {
            Ok(resource(document.and_then(|d| d.get("data")).ok_or_else(defect)?))
        }
        Kind::Query => {
            let document = document.ok_or_else(defect)?;
            let records = document
                .get("data")
                .and_then(Value::as_array)
                .map(|data| data.iter().map(resource).collect::<Vec<_>>())
                .unwrap_or_default();
            let meta = document.get("meta").ok_or_else(defect)?;
            Ok(json!({"records": records, "page": meta["page"], "hasMore": meta["hasMore"]}))
        }
        Kind::Aggregate => document
            .and_then(|d| d.pointer("/data/attributes"))
            .cloned()
            .ok_or_else(defect),
    }
}

/// The flow error a record answer names (C6): its name, `details` from each error object's
/// code, source and rule, and a cause listing them, never a value.
pub(crate) fn refusal(error: &ApiError) -> FlowError {
    // Kn-dev spec p9/06 R18: a run below the root names a `root` collection, which 03 R36
    // refuses over HTTP the same way.
    if error.code() == core_settings::api::ORG_NODE_NOT_ENFORCED {
        return FlowError::new(
            FORBIDDEN,
            "the run's org node is below the root, and the collection is read and written only at the root",
        )
        .with_facts([("reason", Value::String(ROOT_COLLECTION.to_owned()))]);
    }
    let name = name_of(error.status().as_u16(), error.code());
    if name == errors::TIMEOUT {
        return FlowError::new(errors::TIMEOUT, "a statement passed the task's timeout");
    }
    let details: Vec<Detail> = error
        .errors()
        .iter()
        .map(|object| {
            let text = |pointer: &str| object.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
            Detail {
                code: text("/code").unwrap_or_default(),
                pointer: text("/source/pointer"),
                parameter: text("/source/parameter"),
                rule: text("/meta/rule"),
            }
        })
        .collect();
    let cause = details
        .iter()
        .map(|detail| {
            let mut part = detail.code.clone();
            if let Some(at) = detail.pointer.as_ref().or(detail.parameter.as_ref()) {
                part.push_str(" at ");
                part.push_str(at);
            }
            if let Some(rule) = &detail.rule {
                part.push_str(" (rule ");
                part.push_str(rule);
                part.push(')');
            }
            part
        })
        .collect::<Vec<_>>()
        .join("; ");
    FlowError::new(name, cause).with_details(details)
}

/// The flow error name of a record answer's status and first code (C6).
pub(crate) fn name_of(status: u16, code: &str) -> &'static str {
    match code {
        "QUERY_TIMEOUT" => errors::TIMEOUT,
        "DATABASE_BUSY" | "AUDIT_LIMIT_EXCEEDED" => BUSY,
        core_metadata::quota::QUOTA_EXCEEDED => QUOTA_EXCEEDED,
        "VALIDATION_RULE_FAILED" | "VALIDATION_RULE_ERROR" => RULE_FAILED,
        "INVALID_QUERY" | "AGGREGATE_TOO_LARGE" => QUERY_INVALID,
        "STALE_WRITE"
        | "UNIQUE_VIOLATION"
        | "REFERENCED_RECORD"
        | "CASCADE_TOO_LARGE"
        | "CONFIRMATION_REQUIRED"
        | "IN_USE"
        | "RECORD_LOCKED" => CONFLICT,
        "ROLLUP_OVERFLOW" => INVALID,
        _ => match status {
            401 => ACTOR_UNAVAILABLE,
            403 => FORBIDDEN,
            404 => NOT_FOUND,
            400 | 422 => INVALID,
            409 => CONFLICT,
            429 | 503 => BUSY,
            _ => errors::TASK_FAILED,
        },
    }
}

#[cfg(test)]
mod tests;
