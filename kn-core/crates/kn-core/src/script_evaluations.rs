//! `POST /{slug}/api/flow-script-evaluations` (kn-dev spec p8/42 R21-R24): checks the JavaScript of
//! a flow step and, with an `input`, runs it once as `script.run` would. It is a creation resource
//! that is not stored (`201`, no `Location`, `Cache-Control: no-store`).
//!
//! The caller needs `read` on `flows` (`MANAGE_WORKFLOWS`). It reads no record: the transaction
//! that decides who may call ends before anything compiles. A script that fails is the answer, not
//! an error of the request.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRef, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_api::body::{self, Target};
use core_api::error::{ApiError, Context, VALIDATION_TITLE};
use core_api::records::{Gate, Operation, context};
use core_authz::RecordGate;
use core_modules::wasm_settings;
use core_query::Fresh;
use core_settings::api::RequestHead;
use core_wasm::{ScriptCall, ScriptFailure, ScriptRefusal, ScriptReport, Thrown};
use kn_db::TenantId;
use kn_jsonapi::{ErrorObject, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::extensions::telemetry::level_name;
use crate::script_tool::{DISABLED, DISABLED_CAUSE, named};
use crate::scripts::{FlowScripts, SCRIPT_BUSY, refusal_text};

/// The route.
pub const PATH: &str = "/{slug}/api/flow-script-evaluations";
const TYPE: &str = "flow-script-evaluations";
/// The source is no script: a flow with it is not saved.
const INVALID: &str = "Script.Invalid";

type Records = RecordsState<RecordGate>;

/// Adds the route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
    Arc<FlowScripts>: FromRef<S>,
{
    routes.post_api(PATH, &core_api::routes::NONE, create)
}

async fn create(
    State(state): State<Records>,
    State(scripts): State<Arc<FlowScripts>>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let mut response = match serve(&state, &scripts, &ctx, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn serve(
    state: &Records,
    scripts: &FlowScripts,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let gate = state.gate();
    let identity = gate.identify(head).await?;
    if gate.is_guest(&identity) || gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let flows = state
        .engine()
        .resolve(&mut tx, core_metadata::flows::FLOWS, Fresh::Registry)
        .await?
        .collection;
    gate.access(&caller, &mut tx, &flows, Operation::Read).await?;
    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    let trial = Trial::read(bytes)?;
    let view = scripts.view(scope.id()).await.map_err(|e| ApiError::busy(&e))?;
    let attributes = evaluate(scripts, &view, scope.id(), &trial).await?;
    let body = json!({"data": {
        "type": TYPE,
        "id": Uuid::now_v7().to_string(),
        "attributes": attributes,
    }});
    Ok(ctx.document(StatusCode::CREATED, &body))
}

/// What is tried.
#[derive(Debug)]
struct Trial {
    source: String,
    input: Option<Value>,
}

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.to_owned()))
}

impl Trial {
    fn read(bytes: &[u8]) -> Result<Self, ApiError> {
        let unknown = |parent: &str, name: &str| {
            let name = name.replace('~', "~0").replace('/', "~1");
            malformed(&format!("{parent}/{name}"), "This member is not part of the resource.")
        };
        let mut data = body::resource_object(bytes, Target::Create(TYPE))?;
        let attributes = data.remove("attributes");
        if let Some(name) = data.keys().find(|name| *name != "type") {
            return Err(unknown("/data", name));
        }
        let Some(Value::Object(mut attributes)) = attributes else {
            return Err(malformed("/data/attributes", "The resource needs attributes."));
        };
        let Some(Value::String(source)) = attributes.remove("source") else {
            return Err(malformed("/data/attributes/source", "source is the script's text."));
        };
        let input = attributes.remove("input");
        if let Some(name) = attributes.keys().next() {
            return Err(unknown("/data/attributes", name));
        }
        Ok(Self { source, input })
    }
}

/// `422 maxBytes` at the attribute `name` (R23).
fn too_large(name: &str, limit: u64) -> ApiError {
    ApiError::of(
        ErrorObject::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "maxBytes",
            format!("{name} is larger than the limit of {limit} bytes."),
        )
        .with_title(VALIDATION_TITLE)
        .with_source(Source::Pointer(format!("/data/attributes/{name}")))
        .with_meta("limit", json!(limit)),
    )
}

fn busy() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        SCRIPT_BUSY,
        "There is no free place to run the script now. Try again.",
    )
    .with_retry_after(1)
}

fn refused(refusal: &ScriptRefusal) -> Result<Map<String, Value>, ApiError> {
    let Some(text) = refusal_text(refusal) else {
        return Err(match refusal {
            ScriptRefusal::Busy => busy(),
            _ => ApiError::internal(&"the JavaScript engine failed"),
        });
    };
    let at = match refusal {
        ScriptRefusal::Syntax(thrown) => thrown.at,
        _ => None,
    };
    Ok(failed(INVALID, &text, at))
}

fn failed(name: &str, cause: &str, at: Option<(u32, u32)>) -> Map<String, Value> {
    let mut error = json!({"name": name, "cause": cause});
    if let Some((line, column)) = at {
        error["line"] = json!(line);
        error["column"] = json!(column);
    }
    Map::from_iter([("status".to_owned(), json!("FAILED")), ("error".to_owned(), error)])
}

/// The answer's attributes: the check and, with an input, the run.
async fn evaluate(
    scripts: &FlowScripts,
    view: &View,
    tenant: TenantId,
    trial: &Trial,
) -> Result<Map<String, Value>, ApiError> {
    let limit = wasm_settings::value(view, wasm_settings::SCRIPT_MAX_SOURCE_BYTES);
    if trial.source.len() as u64 > limit {
        return Err(too_large("source", limit));
    }
    let settings = wasm_settings::script(view);
    if let Err(refusal) = scripts.check(&trial.source, tenant, &settings).await {
        return refused(&refusal);
    }
    let Some(input) = &trial.input else {
        return Ok(Map::from_iter([("status".to_owned(), json!("VALID"))]));
    };
    if !wasm_settings::scripts_enabled(view) {
        return Ok(failed(DISABLED, DISABLED_CAUSE, None));
    }
    let call = ScriptCall {
        source: &trial.source,
        input,
        tenant: tenant.as_uuid(),
        settings,
        left: None,
    };
    let report = scripts.run(call).await.map_err(|error| ApiError::internal(&error))?;
    answer(report, settings.max_value_bytes)
}

fn answer(report: ScriptReport, max_value_bytes: u64) -> Result<Map<String, Value>, ApiError> {
    let mut attributes = match report.outcome {
        Ok(output) => Map::from_iter([("status".to_owned(), json!("SUCCEEDED")), ("output".to_owned(), output)]),
        // The input is the request's own.
        Err(ScriptFailure::Limit("input")) => return Err(too_large("input", max_value_bytes)),
        Err(ScriptFailure::Refused(refusal)) => return refused(&refusal),
        Err(failure) => {
            let (name, cause) = named(&failure);
            let at = match &failure {
                ScriptFailure::Thrown(Thrown { at, .. }) => *at,
                _ => None,
            };
            failed(name, &cause, at)
        }
    };
    let lines: Vec<Value> = report
        .logs
        .iter()
        .map(|line| json!({"level": level_name(line.level), "message": line.message}))
        .collect();
    attributes.insert("logs".to_owned(), json!(lines));
    attributes.insert(
        "usage".to_owned(),
        json!({
            "fuel": report.fuel_used,
            "memoryBytes": report.memory_peak,
            "durationMs": u64::try_from(report.duration.as_millis()).unwrap_or(u64::MAX),
        }),
    );
    Ok(attributes)
}

#[cfg(test)]
mod tests;
