//! The flow tool `form.start` (kn-dev spec p6/17 R29): starts a form for a record as the run's
//! identity, as a step tool (spec p3/06 §10). `prepare` runs the checks of
//! `POST /api/form-documents` outside the step's transaction, under the smaller of the task's
//! deadline and the documents deadline; `call` stores the row in the step's savepoint, so the form
//! commits with the step or not at all. An open form of the same template, record and signer is
//! the answer, so a retried or resumed step never starts a second one.
//!
//! No tool answers, reviews or signs. Like `document.generate`, it needs `flowAccess` on the root
//! collection and on every collection a path of the template crosses, checked on every run
//! (`Form.Forbidden`) and, for a literal `template`, at the flow's save ([`super::literals`]).

use std::sync::Arc;
use std::time::Duration;

use core_api::ApiError;
use core_documents::forms;
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_metadata::hooks::HookContext;
use core_metadata::store::Tx;
use core_metadata::{FieldError, WriteError};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Value, json};
use tokio::time::Instant;
use uuid::Uuid;

use super::documents::{Parameters, check_flow_access, parameters};
use crate::documents::{DocumentSettings, codes as documents};
use crate::form_documents::start::{self, Ready, Starter, Stored};
use crate::form_documents::store::FormRow;
use crate::form_documents::{FORM_DOCUMENTS, Forms, codes, events, wire};

/// The tool's key, a `flow-tools` core entry of kn-core's package.
pub const KEY: &str = "form.start";

/// No usable template of that key for that collection.
pub const TEMPLATE_UNAVAILABLE: &str = "Form.TemplateUnavailable";
/// No `START_FORM_DOCUMENTS`, or a collection without flow access.
pub const FORBIDDEN: &str = "Form.Forbidden";
/// The record does not exist or the run's identity cannot read it.
pub const NOT_FOUND: &str = "Form.NotFound";
/// The template's signer path reaches no active person.
pub const SIGNER_UNAVAILABLE: &str = "Form.SignerUnavailable";
/// The signer cannot read a value the form shows locked.
pub const SIGNER_CANNOT_READ: &str = "Form.SignerCannotRead";
/// A path names a field that no longer exists or changed its type.
pub const TEMPLATE_STALE: &str = "Form.TemplateStale";
/// No render slot, a busy database, or the tenant's admission spent: retried by the row's
/// default `retry`.
pub const BUSY: &str = "Form.Busy";

/// Every name the tool raises besides the engine's.
pub const NAMES: [&str; 8] = [
    TEMPLATE_UNAVAILABLE,
    FORBIDDEN,
    NOT_FOUND,
    SIGNER_UNAVAILABLE,
    SIGNER_CANNOT_READ,
    TEMPLATE_STALE,
    BUSY,
    super::ACTOR_UNAVAILABLE,
];

/// The tool over the form routes' state.
pub fn tool(forms: Forms) -> Arc<dyn StepTool> {
    Arc::new(FormTool { forms })
}

struct FormTool {
    forms: Forms,
}

/// A form every check admits, waiting for the step's transaction.
struct Admitted {
    ready: Ready,
    /// The signer's wire id.
    signer: String,
    correlation: Uuid,
    queue: kn_audit::AuditQueue,
}

impl StepTool for FormTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let prepared: Box<dyn Prepared + 'a> = Box::new(prepare(&self.forms, &call).await?);
            Ok(prepared)
        }
        .boxed()
    }
}

/// The step's output: ids as wire ids, no value of the form.
fn output(row: &FormRow, signer: &str, created: bool) -> Value {
    json!({
        "id": wire(FORM_DOCUMENTS, row.id),
        "status": row.status.as_str(),
        "signer": signer,
        "created": created,
    })
}

impl Prepared for Admitted {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let row = match start::store_in(tx, &self.ready).await.map_err(|e| refusal(&e))? {
                Stored::Created(row) => row,
                // R10, R29: the open form is the answer, and nothing is written.
                Stored::Open(Some(row)) => {
                    return Ok(StepAnswer {
                        output: output(&row, &self.signer, false),
                        pending: Vec::new(),
                    });
                }
                Stored::Open(None) => return Err(FlowError::new(BUSY, "the open form just ended")),
            };
            let failed = || FlowError::new(errors::TASK_FAILED, "the audit event could not be written");
            let event = core_metadata::audit::builder(
                events::STARTED,
                &self.ready.actor,
                Some(&self.correlation.to_string()),
                None,
            )
            .target(Some(kn_audit::Target::new("form-document", row.id.to_string(), None)))
            .details(&start::started(&row, "flow"))
            .build()
            .map_err(|_| failed())?;
            let pending = kn_audit::enqueue(&self.queue, tx, event).await.map_err(|_| failed())?;
            Ok(StepAnswer {
                output: output(&row, &self.signer, true),
                pending: vec![pending],
            })
        }
        .boxed()
    }
}

/// R29 on save: a literal `template` of the task at `at` must name a template whose collections
/// give flows `read`; otherwise `422 FLOW_PARAMETERS_INVALID` at its pointer. A key that names no
/// template is the reference walker's `400 reference`.
pub(super) async fn literal_template(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    at: &str,
    key: &str,
) -> Result<Vec<FieldError>, WriteError> {
    let Some(templates) = context.registry.get(forms::FORM_TEMPLATES) else {
        return Ok(Vec::new());
    };
    let Some(item) = core_metadata::store::find_by(tx, templates, "key", &json!(key))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(Vec::new());
    };
    let model = core_documents::templates::Model::load(context.registry, tx).await?;
    let Some(plan) = forms::read_plan(&model, &item) else {
        return Ok(Vec::new());
    };
    Ok(check_flow_access(&model, &plan)
        .err()
        .map(|refused| {
            super::literals::problem(
                format!("definition{at}/parameters/template"),
                refused.cause.unwrap_or_default(),
            )
        })
        .into_iter()
        .collect())
}

/// The checks of a start, as the run's identity.
async fn prepare(state: &Forms, call: &ToolCall<'_>) -> Result<Admitted, FlowError> {
    let records = &state.documents.records;
    let Parameters {
        template,
        record,
        collection,
    } = parameters(call.parameters).map_err(renamed)?;
    // C2: a run acts only as a user of its own tenant, never as a guest or the platform.
    let (actor, identity) = call
        .actor
        .and_then(|actor| {
            let binding = call.context.and_then(|context| {
                context.assignment().map(|assignment| kn_service::assertion::Binding {
                    node: context.node(),
                    assignment,
                })
            });
            let identity =
                super::run_identity_for_documents(records, call.tenant.id(), actor, call.actor_via, binding)?;
            Some((actor, identity))
        })
        .ok_or_else(|| FlowError::new(super::ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
    let node = call
        .context
        .filter(|context| !context.is_system())
        .map(|context| context.node());
    super::spend(records, call.tenant, actor, node)
        .await
        .map_err(|mut busy| {
            BUSY.clone_into(&mut busy.name);
            busy
        })?;
    let queue = state
        .documents
        .emitter
        .audit()
        .cloned()
        .ok_or_else(|| FlowError::new(errors::TASK_FAILED, "forms need the audit queue"))?;
    let (limits, view) = DocumentSettings::of(records.settings(), call.tenant.id()).await;
    let deadline = call.deadline.min(Instant::now() + limits.deadline);
    let work = async {
        core_api::records::tool_ready(records, &identity)
            .await
            .map_err(|e| refusal(&e))?;
        let starter = Starter {
            state,
            identity: &identity,
            scope: call.tenant,
            limits: &limits,
            view: &view,
            deadline,
            slug: identity.slug(),
            request: call.root_run_id,
            flow_run: Some(call.run_id),
        };
        // The closure's refusal is a flow error; `prepare` only needs to stop.
        let mut refused = None;
        let ready = start::prepare(&starter, &template, collection.as_deref(), &record, |model, item| {
            let closed = match forms::read_plan(model, item) {
                Some(plan) => check_flow_access(model, &plan).err(),
                None => Some(FlowError::new(TEMPLATE_UNAVAILABLE, "the form template cannot be used")),
            };
            match closed {
                Some(error) => {
                    refused = Some(renamed(error));
                    Err(ApiError::forbidden("start", FORM_DOCUMENTS))
                }
                None => Ok(()),
            }
        })
        .await;
        ready.map_err(|error| refused.unwrap_or_else(|| refusal(&error)))
    };
    let ready = tokio::time::timeout_at(deadline, work)
        .await
        .map_err(|_| FlowError::new(errors::TIMEOUT, "the form took too long to start"))??;
    Ok(Admitted {
        signer: records.wire_id("users", ready.signer),
        ready,
        correlation: call.root_run_id,
        queue,
    })
}

/// The shared checks' `Document.*` names as this tool's.
fn renamed(mut error: FlowError) -> FlowError {
    let name = match error.name.as_str() {
        super::documents::FORBIDDEN => FORBIDDEN,
        super::documents::NOT_FOUND => NOT_FOUND,
        _ => return error,
    };
    name.clone_into(&mut error.name);
    error
}

/// A start's answer as the tool's flow error.
fn refusal(error: &ApiError) -> FlowError {
    let name = match error.code() {
        codes::TEMPLATE_UNAVAILABLE => TEMPLATE_UNAVAILABLE,
        codes::SIGNER_UNAVAILABLE => SIGNER_UNAVAILABLE,
        codes::SIGNER_CANNOT_READ => SIGNER_CANNOT_READ,
        documents::TEMPLATE_STALE => TEMPLATE_STALE,
        documents::RENDER_BUSY | codes::KEY_UNAVAILABLE => {
            return FlowError::new(BUSY, "the form cannot be started now").retry_after(Duration::from_secs(1));
        }
        documents::GENERATION_TIMEOUT => errors::TIMEOUT,
        _ => match error.status().as_u16() {
            401 => super::ACTOR_UNAVAILABLE,
            403 => FORBIDDEN,
            400 | 404 => NOT_FOUND,
            503 => BUSY,
            _ => return super::refusal(error),
        },
    };
    let mut refused = super::refusal(error);
    name.clone_into(&mut refused.name);
    refused
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names the tool raises are the catalog row's `errors`, in its order.
    #[test]
    fn names_are_the_catalogs() {
        let package: Value = serde_json::from_str(include_str!("../../../../metadata/system/records/flow-tools.json"))
            .unwrap_or_default();
        let row = package["records"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["key"] == KEY)
            .cloned()
            .unwrap_or_default();
        assert_eq!(row["errors"], json!(NAMES));
    }
}
