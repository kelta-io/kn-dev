//! A delegated token never performs a plan-tier operation, and a person's request consumes the
//! operation plan it names (kn-dev spec p8/06 R8, R12, R15).
//!
//! [`gate`] is a route layer over every public route ([`crate::routes::routes`]). Before the
//! handler, on the matched route of [`crate::routes::AGENT_TIERS`]:
//!
//! - a delegated request (`amr` `delegated`) to a `plan`-tier route is
//!   `403 OPERATION_NEEDS_APPROVAL` with `meta.operation`; nothing runs;
//! - a request with `Kn-Operation-Plan: <id>` on a `plan`-tier route: its request digest
//!   (`kn_service::operation_plan`: the operation, the contract's method and path template, the
//!   path and query parameters, the parsed body) is reserved with core
//!   (`POST /internal/operation-plans/{id}/reservations`, internal token, the core-call timeout).
//!   Core's `409` is answered `409 PLAN_MISMATCH` with core's `meta.reason`, and nothing runs. After
//!   the handler, so after its own commit or rollback, the status and at most 20 error codes go to
//!   `…/outcomes`. The header on any other route is `409 PLAN_MISMATCH` (`operation`): a plan holds
//!   only a plan-tier operation.
//!
//! A request without the header is an ordinary request, decided by its handler as before (R15).

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{FromRequestParts as _, MatchedPath, Path, Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use kn_jsonapi::{ErrorObject, Source};
use kn_service::RequestId;
use kn_service::operation_plan::{HEADER, request_digest};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::core_client::plans::{MAX_ERROR_CODES, Reservation, Reserved};
use crate::routes::{AgentTier, agent_operation};
use crate::web::{AppState, api_error, resolve};

/// The largest request body a plan can hold (`operations.plans.max-body-bytes`' maximum); a larger
/// body matches no plan.
pub const MAX_PLAN_BODY_BYTES: usize = 262_144;
/// The header's name as the error document shows it.
const HEADER_NAME: &str = "Kn-Operation-Plan";

/// `403 OPERATION_NEEDS_APPROVAL` for `operation` (kn-protocol `errors.yaml`).
pub fn needs_approval(operation: &str) -> ErrorObject {
    ErrorObject::new(
        StatusCode::FORBIDDEN,
        "OPERATION_NEEDS_APPROVAL",
        "This operation needs a person's approval: draft it as an operation plan",
    )
    .with_meta("operation", Value::String(operation.to_owned()))
}

/// `409 PLAN_MISMATCH` with `reason`.
fn mismatch(reason: &str) -> ErrorObject {
    ErrorObject::new(
        StatusCode::CONFLICT,
        "PLAN_MISMATCH",
        "The request does not match its operation plan",
    )
    .with_meta("reason", Value::String(reason.to_owned()))
    .with_source(Source::Header(HEADER_NAME.to_owned()))
}

fn unavailable() -> ErrorObject {
    ErrorObject::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "The service is temporarily unavailable",
    )
}

fn refuse(request_id: &RequestId, path: &str, error: ErrorObject) -> Response {
    let mut response = api_error(request_id, path, error);
    crate::pages::security_headers(response.headers_mut());
    response
}

/// The layer (module docs).
pub async fn gate(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let Some(template) = request.extensions().get::<MatchedPath>().map(|m| m.as_str().to_owned()) else {
        return next.run(request).await;
    };
    let operation = agent_operation(request.method().as_str(), &template);
    let plan_tier = operation.is_some_and(|(_, tier)| tier == AgentTier::Plan);
    let header = request.headers().get(HEADER).cloned();
    if header.is_none() && !plan_tier {
        return next.run(request).await;
    }
    let path = request.uri().path().to_owned();
    let slug = path.split('/').nth(1).unwrap_or_default().to_owned();
    // An unverified or foreign assertion is the handler's to refuse, as it always was.
    let Ok(ctx) = resolve(&state, request.headers(), request.method(), request.uri(), &slug) else {
        return next.run(request).await;
    };
    let request_id = request
        .extensions()
        .get::<RequestId>()
        .cloned()
        .unwrap_or_else(RequestId::generate);
    if let Some((id, AgentTier::Plan)) = operation
        && crate::authority::is_delegated(&ctx.assertion)
    {
        return refuse(&request_id, &path, needs_approval(id));
    }
    let Some(header) = header else {
        return next.run(request).await;
    };
    let Some(plan) = header
        .to_str()
        .ok()
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
    else {
        return refuse(&request_id, &path, mismatch("state"));
    };
    let Some((operation, AgentTier::Plan)) = operation else {
        return refuse(&request_id, &path, mismatch("operation"));
    };
    let (Some(actor), Some(amr)) = (ctx.assertion.subject, ctx.assertion.amr) else {
        return next.run(request).await;
    };
    let (mut parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_PLAN_BODY_BYTES).await else {
        return refuse(&request_id, &path, mismatch("digest"));
    };
    let Some(parameters) = parameters(&mut parts, &state).await else {
        return refuse(&request_id, &path, mismatch("digest"));
    };
    let document = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(document) => document,
            Err(_) => return refuse(&request_id, &path, mismatch("digest")),
        }
    };
    let tenant = ctx.id();
    let reservation = Reservation {
        tenant_id: tenant,
        actor,
        amr: amr.as_str().to_owned(),
        operation: operation.to_owned(),
        request_digest: request_digest(
            &tenant.to_string(),
            operation,
            parts.method.as_str(),
            &template,
            &parameters,
            &document,
        ),
    };
    match state.core.reserve_plan(plan, &reservation).await {
        Ok(Reserved::Reserved) => {}
        Ok(Reserved::Mismatch { reason }) => return refuse(&request_id, &path, mismatch(&reason)),
        Err(_) => return refuse(&request_id, &path, unavailable()),
    }
    let response = next.run(Request::from_parts(parts, Body::from(bytes))).await;
    let (response, codes) = error_codes(response).await;
    let status = response.status().as_u16();
    if let Err(error) = state.core.plan_outcome(plan, tenant, status, &codes).await {
        // The plan becomes `unknown` after `operations.plans.reservation-seconds` (R12).
        tracing::warn!(%plan, %error, "the operation plan's outcome was not recorded");
    }
    response
}

/// The request's path and query parameters by name, or `None` for a query that names one twice.
async fn parameters(parts: &mut axum::http::request::Parts, state: &AppState) -> Option<Map<String, Value>> {
    let mut parameters = Map::new();
    let Path(path): Path<HashMap<String, String>> = Path::from_request_parts(parts, state).await.ok()?;
    for (name, value) in path {
        parameters.insert(name, Value::String(value));
    }
    for (name, value) in form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes()) {
        if parameters
            .insert(name.into_owned(), Value::String(value.into_owned()))
            .is_some()
        {
            return None;
        }
    }
    Some(parameters)
}

/// The answer, rebuilt, and its JSON:API error codes (at most [`MAX_ERROR_CODES`]).
pub(crate) async fn error_codes(response: Response) -> (Response, Vec<String>) {
    let (parts, body) = response.into_parts();
    // A plan-tier answer is a small document, read whole: the effect already happened, so the
    // answer is never cut.
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        let mut failed = StatusCode::INTERNAL_SERVER_ERROR.into_response();
        failed
            .headers_mut()
            .insert(axum::http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return (failed, Vec::new());
    };
    let codes = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|document| {
            document.get("errors").and_then(Value::as_array).map(|errors| {
                errors
                    .iter()
                    .filter_map(|error| error.get("code").and_then(Value::as_str).map(str::to_owned))
                    .take(MAX_ERROR_CODES)
                    .collect()
            })
        })
        .unwrap_or_default();
    (Response::from_parts(parts, Body::from(bytes)), codes)
}
