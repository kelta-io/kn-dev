//! The flow tool `document.generate` (kn-dev spec p6/12 C29): Generate's steps 2–9 as the run's
//! identity, as a step tool (spec p3/06 §10). `prepare` runs steps 2–8 outside the step's
//! transaction, under the smaller of the task's deadline and the documents deadline (the
//! snapshot in its own read-only `TenantTx`, closed before the render); `call` runs step 9 in the
//! step's savepoint, so the document commits with the step or not at all, and a retried or
//! resumed step never makes a second one.
//!
//! The run's identity comes from [`super::run_identity_for_documents`]. Like the read tools, the
//! tool needs `flowAccess` `read` or `write` on the root collection and on every collection a path
//! of the template crosses, checked on every run (`Document.Forbidden`); a literal `template` is
//! also checked at the flow's save ([`super::literals`]). A flow step spends one unit of the
//! tenant's admission ([`super::spend`]) and the flow tenant rate
//! (`documents.generate.max-flow-per-tenant-per-hour`), never the per-user or the requests'
//! tenant rate.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use core_api::ApiError;
use core_api::records::Gate as _;
use core_documents::templates::Model;
use core_documents::templates::plan::ReadPlan;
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

use crate::documents::generate::{self, Generation, Rendered, Snapshot};
use crate::documents::store::Via;
use crate::documents::{DocumentSettings, Documents, GENERATE_DOCUMENTS, access, codes, events, store};

/// The tool's key, a `flow-tools` core entry of kn-core's package.
pub const KEY: &str = "document.generate";

/// No active template of that key for that collection whose permission the run's identity holds.
pub const TEMPLATE_UNAVAILABLE: &str = "Document.TemplateUnavailable";
/// No `GENERATE_DOCUMENTS`, or a collection without flow access.
pub const FORBIDDEN: &str = "Document.Forbidden";
/// The record does not exist or the run's identity cannot read it.
pub const NOT_FOUND: &str = "Document.NotFound";
/// A field used, or a collection on a path, the run's identity cannot read.
pub const FIELD_HIDDEN: &str = "Document.FieldHidden";
/// A set to-one linkage whose target the run's identity cannot read.
pub const RECORD_HIDDEN: &str = "Document.RecordHidden";
/// A path names a field that no longer exists, became unmergeable or became encrypted.
pub const TEMPLATE_STALE: &str = "Document.TemplateStale";
/// The snapshot is over a `documents.*` read limit.
pub const DATA_TOO_LARGE: &str = "Document.DataTooLarge";
/// The render request, the pages, the PDF or the output is over its limit.
pub const TOO_LARGE: &str = "Document.TooLarge";
/// The renderer failed.
pub const RENDER_FAILED: &str = "Document.RenderFailed";
/// The sandbox ended the render.
pub const RENDER_LIMIT: &str = "Document.RenderLimit";
/// The tenant's stored bytes plus this document are over `documents.max-tenant-bytes`.
pub const STORAGE_FULL: &str = "Document.StorageFull";
/// The tenant's hourly bound for flow steps is spent.
pub const RATE_LIMITED: &str = "Document.RateLimited";
/// No render slot within `documents.render.slot-wait-ms`, the renderer not compiled yet, or the
/// tenant's admission spent: retried by the row's default `retry`.
pub const BUSY: &str = "Document.Busy";

/// Every name the tool raises besides the engine's.
pub const NAMES: [&str; 15] = [
    TEMPLATE_UNAVAILABLE,
    FORBIDDEN,
    NOT_FOUND,
    FIELD_HIDDEN,
    RECORD_HIDDEN,
    TEMPLATE_STALE,
    DATA_TOO_LARGE,
    TOO_LARGE,
    RENDER_FAILED,
    RENDER_LIMIT,
    STORAGE_FULL,
    RATE_LIMITED,
    BUSY,
    super::ACTOR_UNAVAILABLE,
    errors::TIMEOUT,
];

/// The tool over the documents routes' state.
pub fn tool(documents: Documents) -> Arc<dyn StepTool> {
    Arc::new(DocumentTool { documents })
}

struct DocumentTool {
    documents: Documents,
}

/// A rendered document waiting for the step's transaction.
struct Ready {
    rendered: Rendered,
    limits: DocumentSettings,
    actor: core_metadata::Actor,
    correlation: Uuid,
    queue: kn_audit::AuditQueue,
}

impl StepTool for DocumentTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let ready = prepare(&self.documents, &call).await?;
            let prepared: Box<dyn Prepared + 'a> = Box::new(ready);
            Ok(prepared)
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
                rendered,
                limits,
                actor,
                correlation,
                queue,
            } = *self;
            // Step 9 in the step's savepoint; no key, so no repeat can win.
            if !generate::store_in(tx, &rendered, &limits)
                .await
                .map_err(|e| refusal(&e))?
            {
                return Err(FlowError::new(errors::TASK_FAILED, "the document was not stored"));
            }
            let row = &rendered.row;
            let pending = audit(&queue, tx, &actor, correlation, row).await?;
            Ok(StepAnswer {
                output: json!({
                    "id": crate::documents::wire(row.id),
                    "name": row.name,
                    "pageCount": row.page_count,
                    "byteSize": row.byte_size,
                    "template": row.template,
                    "templateVersion": row.template_version,
                }),
                pending: vec![pending],
            })
        }
        .boxed()
    }
}

/// `document.generated` (C36) in the step's savepoint: the run's identity, the run tree's root
/// as the correlation id, no client.
async fn audit(
    queue: &kn_audit::AuditQueue,
    tx: &mut TenantTx<'_>,
    actor: &core_metadata::Actor,
    correlation: Uuid,
    row: &store::Row,
) -> Result<kn_outbox::PendingReceipt, FlowError> {
    let failed = |_| FlowError::new(errors::TASK_FAILED, "the audit event could not be written");
    let event = core_metadata::audit::builder(events::GENERATED, actor, Some(&correlation.to_string()), None)
        .target(Some(kn_audit::Target::new("document", row.id.to_string(), None)))
        .details(&generate::generated_details(row))
        .build()
        .map_err(|_| failed(()))?;
    kn_audit::enqueue(queue, tx, event).await.map_err(|_| failed(()))
}

/// The call's parameters: `{template, record, collection?}`.
pub(super) struct Parameters {
    pub(super) template: String,
    pub(super) record: String,
    pub(super) collection: Option<String>,
}

pub(super) fn parameters(value: &Value) -> Result<Parameters, FlowError> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let invalid = |member: &str| FlowError::new(errors::PARAMETERS_INVALID, format!("the parameters need {member}"));
    let template = text("template").ok_or_else(|| invalid("template"))?;
    let record = text("record").ok_or_else(|| invalid("record"))?;
    let record = generate::record_text(&record)
        .map_err(|_| FlowError::new(NOT_FOUND, "the record does not exist or cannot be read"))?;
    Ok(Parameters {
        template,
        record,
        collection: text("collection"),
    })
}

/// Every collection the template reads: the root and each one a path crosses.
fn collections_of(plan: &ReadPlan) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = plan.fieldsets.keys().cloned().collect();
    names.insert(plan.root.clone());
    for (_, reads) in &plan.uses {
        names.extend(reads.iter().map(|(collection, _)| collection.clone()));
    }
    names
}

/// C29: each collection the template reads needs flow access `read` or `write`.
pub(super) fn check_flow_access(model: &Model, plan: &ReadPlan) -> Result<(), FlowError> {
    for name in collections_of(plan) {
        if !model.get(&name).is_some_and(|c| c.spec.flow_access.reads()) {
            return Err(FlowError::new(FORBIDDEN, format!("Flows may not read {name} records")));
        }
    }
    Ok(())
}

/// C29 on save: a literal `template` of the task at `at` must name a template whose collection and
/// every collection its paths cross give flows `read`; otherwise `422 FLOW_PARAMETERS_INVALID` at
/// its pointer. A key that names no template is the reference walker's `400 reference`.
pub(super) async fn literal_template(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    at: &str,
    key: &str,
) -> Result<Vec<FieldError>, WriteError> {
    let Some(templates) = context.registry.get(core_documents::templates::TEMPLATES) else {
        return Ok(Vec::new());
    };
    let Some(item) = core_metadata::store::find_by(tx, templates, "key", &json!(key))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(Vec::new());
    };
    let model = Model::load(context.registry, tx).await?;
    let Some(plan) = core_documents::templates::plan::read_plan(&model, &item) else {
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

/// Steps 2–8 as the run's identity.
async fn prepare(state: &Documents, call: &ToolCall<'_>) -> Result<Ready, FlowError> {
    let records = &state.records;
    let parameters = parameters(call.parameters)?;
    // C2: a run acts only as a user of its own tenant, never as a guest or the platform.
    let (actor_id, identity) = call
        .actor
        .and_then(|actor| {
            // Kn-dev spec p9/06 R18, R32: at the run's node, as its assignment there.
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
    super::spend(records, call.tenant, actor_id, node)
        .await
        .map_err(|mut busy| {
            BUSY.clone_into(&mut busy.name);
            busy
        })?;
    let (limits, view) = DocumentSettings::of(records.settings(), call.tenant.id()).await;
    let deadline = call.deadline.min(Instant::now() + limits.deadline);
    tokio::time::timeout_at(
        deadline,
        steps(state, call, &identity, parameters, limits, &view, deadline),
    )
    .await
    .map_err(|_| FlowError::new(errors::TIMEOUT, "the document took too long to generate"))?
}

/// Steps 2–8 under the deadline.
async fn steps(
    state: &Documents,
    call: &ToolCall<'_>,
    identity: &core_authz::records::Identity,
    parameters: Parameters,
    limits: DocumentSettings,
    view: &kn_settings::View,
    deadline: Instant,
) -> Result<Ready, FlowError> {
    let records = &state.records;
    let gate = records.gate();
    let queue = state
        .emitter
        .audit()
        .cloned()
        .ok_or_else(|| FlowError::new(errors::TASK_FAILED, "documents need the audit queue"))?;
    core_api::records::tool_ready(records, identity)
        .await
        .map_err(|e| refusal(&e))?;
    let mut tx = records
        .db()
        .begin_tenant_read(call.tenant, gate.binding(identity))
        .await
        .map_err(|_| FlowError::new(BUSY, "the database is busy"))?;
    // Step 2.
    let caller = gate.caller(identity, &mut tx).await.map_err(|e| refusal(&e))?;
    let (user, via) = access::user_of(&caller).map_err(|e| refusal(&e))?;
    let actor = gate
        .actor(&caller)
        .ok_or_else(|| FlowError::new(super::ACTOR_UNAVAILABLE, "the run has no user to act as"))?;
    if !gate
        .permission_result(&caller, GENERATE_DOCUMENTS)
        .map_err(|e| refusal(&e))?
    {
        return Err(FlowError::new(FORBIDDEN, "the run's user may not generate documents"));
    }
    // Step 3.
    let (template, model) = generate::template(
        state,
        &caller,
        &mut tx,
        view,
        &parameters.template,
        parameters.collection.as_deref(),
        true,
    )
    .await
    .map_err(|e| refusal(&e))?;
    let plan = core_documents::templates::plan::read_plan(&model, &template.item)
        .ok_or_else(|| refusal(&generate::unavailable()))?;
    let collection = plan.root.clone();
    check_flow_access(&model, &plan)?;
    // Step 4.
    let reader = access::Reader {
        gate,
        caller: &caller,
        engine: access::engine_of(records, identity, &caller),
    };
    let record = generate::resolve_record(state, &mut tx, &collection, &parameters.record)
        .await
        .map_err(|error| {
            if error.status() == axum::http::StatusCode::BAD_REQUEST {
                FlowError::new(NOT_FOUND, "the record does not exist or cannot be read")
            } else {
                refusal(&error)
            }
        })?;
    generate::check_reads(&reader, &mut tx, &plan, record)
        .await
        .map_err(|e| refusal(&e))?;
    // Step 5 has no key; step 6.
    let registry = state.records.engine().pipeline().registry();
    let light = generate::light(registry, &mut Tx::Tenant(&mut tx), &template.item, view)
        .await
        .map_err(|e| refusal(&ApiError::from(e)))?;
    let generator_place = store::user_locale(&mut tx, user)
        .await
        .map_err(|_| FlowError::new(BUSY, "the database is busy"))?;
    drop(tx);
    // Steps 7 and 8.
    let built = generate::build(
        state,
        Snapshot {
            slug: identity.slug(),
            identity,
            request: call.root_run_id,
            limits: &limits,
            view,
            deadline,
            item: &template.item,
            model: &model,
            plan: &plan,
            collection: &collection,
            record,
            generator_place,
            light: &light,
        },
        core_wasm::render::OutputKind::Pdf(core_wasm::render::PdfOptions {
            viewer_pages: u32::try_from(limits.viewer_max_pages).unwrap_or(20),
            dpi: u32::try_from(limits.viewer_dpi).unwrap_or(96),
        }),
    )
    .await
    .map_err(|e| refusal(&e))?;
    let rendered = generate::render(
        state,
        Generation {
            scope: call.tenant.clone(),
            binding: gate.binding(identity),
            user,
            actor_via: via,
            via: Via::Flow,
            flow_run: Some(call.run_id),
            limits: &limits,
            deadline,
            template: &template,
            template_key: &parameters.template,
            plan: &plan,
            model: &model,
            collection: &collection,
            record,
            key: None,
            snapshot: None,
        },
        built,
    )
    .await
    .map_err(|e| refusal(&e))?;
    Ok(Ready {
        rendered,
        limits,
        actor,
        correlation: call.root_run_id,
        queue,
    })
}

/// A Generate answer as the tool's flow error: the documents codes by their tool names, an
/// identity that cannot act as `Record.ActorUnavailable`, and everything else a record tool's.
fn refusal(error: &ApiError) -> FlowError {
    let name = match error.code() {
        codes::TEMPLATE_UNAVAILABLE => TEMPLATE_UNAVAILABLE,
        codes::FIELD_HIDDEN => FIELD_HIDDEN,
        codes::RECORD_HIDDEN => RECORD_HIDDEN,
        codes::TEMPLATE_STALE => TEMPLATE_STALE,
        codes::DATA_TOO_LARGE => DATA_TOO_LARGE,
        codes::TOO_LARGE => TOO_LARGE,
        codes::RENDER_FAILED => RENDER_FAILED,
        codes::RENDER_LIMIT => RENDER_LIMIT,
        codes::STORAGE_FULL => STORAGE_FULL,
        codes::RENDER_BUSY => {
            return FlowError::new(BUSY, "no render slot was free").retry_after(Duration::from_secs(1));
        }
        codes::RATE_LIMITED => {
            let mut limited = FlowError::new(
                RATE_LIMITED,
                "too many documents were generated by flows in the last hour",
            );
            if let Some(after) = error.retry_after_seconds() {
                limited = limited.retry_after(Duration::from_secs(u64::from(after)));
            }
            return limited;
        }
        codes::GENERATION_TIMEOUT => errors::TIMEOUT,
        _ => match error.status().as_u16() {
            401 => super::ACTOR_UNAVAILABLE,
            403 => FORBIDDEN,
            404 => NOT_FOUND,
            _ => return super::refusal(error),
        },
    };
    let mut refused = super::refusal(error);
    name.clone_into(&mut refused.name);
    refused
}

#[cfg(test)]
mod tests;
