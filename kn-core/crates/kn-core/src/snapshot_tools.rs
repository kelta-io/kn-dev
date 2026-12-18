//! The flow tools `snapshot.capture` and `snapshot.read` (kn-dev spec p10/07 R22, R23).
//!
//! `snapshot.capture` is R9's steps 1-6 as the run's identity in `prepare`, under the smaller of
//! the task's deadline and the capture deadline, in a read-only transaction at snapshot isolation
//! of its own (so the pin is one point in time even though the step's own transaction is `READ
//! COMMITTED`); `call` runs step 7 in the step's savepoint, so the snapshot commits with the step
//! or not at all and a retried step never makes a second one. `snapshot.read` reads the items of a
//! snapshot as the run's identity under R16 and R17.

use std::sync::Arc;

use core_api::ApiError;
use core_authz::records::Identity;
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use uuid::Uuid;

use crate::data_snapshots::capture::{self, Body};
use crate::data_snapshots::{SnapshotSettings, Snapshots, codes, read};

/// `snapshot.capture`.
pub const CAPTURE: &str = "snapshot.capture";
/// `snapshot.read`.
pub const READ: &str = "snapshot.read";

/// A named item of the spec is not readable by the run's identity (R10).
pub const HIDDEN: &str = "Snapshot.Hidden";
/// A size limit or the tenant's snapshot storage (R11, R29).
pub const TOO_LARGE: &str = "Snapshot.TooLarge";
/// The spec, the parameters or the subject are not valid (R9 step 1).
pub const INVALID: &str = "Snapshot.Invalid";
/// The run's identity may not capture, or may not read the subject (R9 steps 2, 3).
pub const FORBIDDEN: &str = "Record.Forbidden";

/// The tool of `key`, one of [`CAPTURE`], [`READ`].
///
/// # Panics
/// On another key.
pub fn tool(key: &str, snapshots: Snapshots) -> Arc<dyn StepTool> {
    match key {
        CAPTURE => Arc::new(CaptureTool { snapshots }),
        READ => Arc::new(ReadTool { snapshots }),
        other => panic!("{other} is not a snapshot tool"),
    }
}

/// An `ApiError` as the tool's flow error (R22).
fn refusal(error: &ApiError) -> FlowError {
    let name = match error.code() {
        codes::ITEM_HIDDEN | codes::CONTENT_WITHHELD => HIDDEN,
        codes::TOO_LARGE | codes::STORAGE_FULL => TOO_LARGE,
        "REQUEST_TIMEOUT" => errors::TIMEOUT,
        _ => match error.status().as_u16() {
            400 | 409 | 422 => INVALID,
            401 | 403 | 404 => FORBIDDEN,
            _ => errors::TASK_FAILED,
        },
    };
    let detail = match name {
        HIDDEN => "an item the snapshot names is not readable by the run",
        TOO_LARGE => "the snapshot is too large",
        INVALID => "the snapshot request is not valid",
        FORBIDDEN => "the run may not do that",
        _ => "the snapshot could not be made",
    };
    FlowError::new(name, detail)
}

fn identity_of(snapshots: &Snapshots, call: &ToolCall<'_>) -> Result<Identity, FlowError> {
    call.actor
        .and_then(|actor| {
            let binding = call.context.and_then(|context| {
                context.assignment().map(|assignment| kn_service::assertion::Binding {
                    node: context.node(),
                    assignment,
                })
            });
            crate::record_tools::run_identity_for_documents(
                &snapshots.records,
                call.tenant.id(),
                actor,
                call.actor_via,
                binding,
            )
        })
        .ok_or_else(|| FlowError::new(crate::record_tools::ACTOR_UNAVAILABLE, "the run has no user to act as"))
}

struct CaptureTool {
    snapshots: Snapshots,
}

struct Ready {
    snapshots: Snapshots,
    identity: Identity,
    prepared: capture::Prepared,
    limits: SnapshotSettings,
    correlation: Uuid,
}

/// The call's parameters as R8's body.
fn body(value: &Value) -> Result<Body, FlowError> {
    let invalid = |member: &str| FlowError::new(errors::PARAMETERS_INVALID, format!("the parameters need {member}"));
    let spec = value
        .get("spec")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("spec"))?
        .to_owned();
    let params = match value.get("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(invalid("params as an object")),
    };
    let label = value.get("label").and_then(Value::as_str).map(str::to_owned);
    let subject = match value.get("subject") {
        None | Some(Value::Null) => None,
        Some(s) => {
            let collection = s.get("collection").and_then(Value::as_str);
            let id = s
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| core_api::body::stored_uuid(id).is_some());
            match (collection, id) {
                (Some(c), Some(id)) => Some((c.to_owned(), id.to_owned())),
                _ => return Err(invalid("subject as {collection, id}")),
            }
        }
    };
    Ok(Body {
        spec,
        params,
        label,
        retain_days: None,
        subject,
    })
}

impl StepTool for CaptureTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let body = body(call.parameters)?;
            let identity = identity_of(&self.snapshots, &call)?;
            let records = &self.snapshots.records;
            let actor_id = call.actor.ok_or_else(|| {
                FlowError::new(crate::record_tools::ACTOR_UNAVAILABLE, "the run has no user to act as")
            })?;
            let node = call
                .context
                .filter(|context| !context.is_system())
                .map(|context| context.node());
            crate::record_tools::spend(records, call.tenant, actor_id, node).await?;
            let view = match records.settings().tenant(call.tenant.id()).await {
                Ok(view) => view,
                Err(_) => records.settings().platform(),
            };
            let limits = SnapshotSettings::of_view(&view);
            let deadline = call.deadline.min(Instant::now() + limits.deadline);
            let slug = identity.slug().to_owned();
            let prepared = tokio::time::timeout_at(
                deadline,
                capture::prepare(
                    &self.snapshots,
                    &identity,
                    call.tenant,
                    &slug,
                    body,
                    &limits,
                    &view,
                    true,
                ),
            )
            .await
            .map_err(|_| FlowError::new(errors::TIMEOUT, "the capture took too long"))?
            .map_err(|e| refusal(&e))?;
            let ready: Box<dyn Prepared + 'a> = Box::new(Ready {
                snapshots: self.snapshots.clone(),
                identity,
                prepared,
                limits,
                correlation: call.root_run_id,
            });
            Ok(ready)
        }
        .boxed()
    }
}

impl Prepared for Ready {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let Self {
                snapshots,
                identity,
                prepared,
                limits,
                correlation,
            } = *self;
            let pending = capture::write(
                &snapshots,
                tx,
                &identity,
                &correlation.to_string(),
                None,
                &limits,
                &prepared,
            )
            .await
            .map_err(|e| refusal(&e))?;
            let at = jiff::Timestamp::from_microsecond(prepared.snap.captured_micros)
                .map(|t| t.to_string())
                .unwrap_or_default();
            Ok(StepAnswer {
                output: json!({
                    "id": prepared.snap.id.to_string(),
                    "digest": prepared.snap.digest,
                    "itemCount": prepared.snap.item_count,
                    "capturedAt": at,
                }),
                pending,
            })
        }
        .boxed()
    }
}

struct ReadTool {
    snapshots: Snapshots,
}

struct Answer(Value);

impl StepTool for ReadTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let text = |key: &str| call.parameters.get(key).and_then(Value::as_str).map(str::to_owned);
            let id = text("id").ok_or_else(|| FlowError::new(errors::PARAMETERS_INVALID, "the parameters need id"))?;
            let id = core_api::body::stored_uuid(&id)
                .ok_or_else(|| FlowError::new(FORBIDDEN, "the snapshot does not exist or cannot be read"))?;
            let identity = identity_of(&self.snapshots, &call)?;
            let items = tokio::time::timeout_at(
                call.deadline,
                read::read_items(
                    &self.snapshots,
                    identity,
                    call.tenant,
                    id,
                    text("kind").as_deref(),
                    text("collection").as_deref(),
                ),
            )
            .await
            .map_err(|_| FlowError::new(errors::TIMEOUT, "the read took too long"))?
            .map_err(|e| refusal(&e))?;
            let key = call.parameters.get("key").and_then(Value::as_object);
            let items: Vec<Value> = items
                .iter()
                .filter(|i| key.is_none_or(|k| k.iter().all(|(name, v)| i.key.get(name) == Some(v))))
                .map(read::item_json)
                .collect();
            let prepared: Box<dyn Prepared + 'a> = Box::new(Answer(json!({"items": items})));
            Ok(prepared)
        }
        .boxed()
    }
}

impl Prepared for Answer {
    fn call<'t, 'db>(self: Box<Self>, _tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            Ok(StepAnswer {
                output: self.0,
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}
