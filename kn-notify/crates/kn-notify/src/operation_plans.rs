//! A delegated token never performs a plan-tier operation, and a person's request consumes the
//! operation plan it names (kn-dev spec p8/06 R8, R12, R15).
//!
//! [`gate`] is a route layer over every public route ([`crate::api::public`]). Before the handler,
//! on the matched route of [`crate::api::AGENT_TIERS`]:
//!
//! - a delegated request (`amr` `delegated`) to a `plan`-tier route (`sendEmailMessage`,
//!   `sendPushMessage`) is `403 OPERATION_NEEDS_APPROVAL` with `meta.operation`; nothing runs;
//! - a request with `Kn-Operation-Plan: <id>` on a `plan`-tier route: its request digest
//!   (`kn_service::operation_plan`: the operation, the contract's method and path template, the
//!   path and query parameters, the parsed body) is reserved with core
//!   (`POST /internal/operation-plans/{id}/reservations`, the internal token, the core-call
//!   timeout). Core's `409` is answered `409 PLAN_MISMATCH` with core's `meta.reason`, and nothing
//!   runs. After the handler (after its own commit or rollback) the status and at most 20 error
//!   codes go to `…/outcomes`. The header on any other route is `409 PLAN_MISMATCH`
//!   (`operation`): a plan holds only a plan-tier operation.
//!
//! A request without the header is an ordinary request, decided by its handler as before (R15).
//! An unverified assertion, or a tenant that is not the URL's `ACTIVE` one, is the handler's to
//! refuse, as it always was: nothing is reserved for it.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{FromRequestParts as _, MatchedPath, Path, Request, State};
use axum::http::{StatusCode, request::Parts};
use axum::middleware::Next;
use axum::response::Response;
use core_api::ApiError;
use kn_jsonapi::Source;
use kn_service::assertion::Amr;
use kn_service::operation_plan::{HEADER, request_digest};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::{AgentTier, Api, agent_operation, context, error};
use crate::core_client::{MAX_OUTCOME_CODES, Reserved};

/// The largest request body a plan can hold (`operations.plans.max-body-bytes`' maximum); a
/// larger body matches no plan.
pub const MAX_PLAN_BODY_BYTES: usize = 262_144;
/// The header's name as the error document shows it.
const HEADER_NAME: &str = "Kn-Operation-Plan";

/// `403 OPERATION_NEEDS_APPROVAL` for `operation` (kn-protocol `errors.yaml`).
pub fn needs_approval(operation: &str) -> ApiError {
    let mut meta = Map::new();
    meta.insert("operation".to_owned(), Value::String(operation.to_owned()));
    ApiError::new(
        StatusCode::FORBIDDEN,
        "OPERATION_NEEDS_APPROVAL",
        "This operation needs a person's approval: draft it as an operation plan",
    )
    .with_meta(meta)
}

/// `409 PLAN_MISMATCH` with `reason`.
fn mismatch(reason: &str) -> ApiError {
    let mut meta = Map::new();
    meta.insert("reason".to_owned(), Value::String(reason.to_owned()));
    ApiError::new(
        StatusCode::CONFLICT,
        "PLAN_MISMATCH",
        "The request does not match its operation plan",
    )
    .with_meta(meta)
    .with_source(Source::Header(HEADER_NAME.to_owned()))
}

/// The layer (module docs).
pub async fn gate(State(api): State<Arc<Api>>, request: Request, next: Next) -> Response {
    let Some(template) = request
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned())
    else {
        return next.run(request).await;
    };
    let operation = agent_operation(request.method().as_str(), &template);
    let plan_tier = operation.is_some_and(|(_, tier, _)| tier == AgentTier::Plan);
    let header = request.headers().get(HEADER).cloned();
    if header.is_none() && !plan_tier {
        return next.run(request).await;
    }
    let Ok(assertion) = api
        .verifier
        .verify(request.headers(), request.method(), request.uri())
    else {
        return next.run(request).await;
    };
    let (mut parts, body) = request.into_parts();
    let slug = parts
        .uri
        .path()
        .split('/')
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let context = context(&parts, &slug);
    if let Some((id, AgentTier::Plan, _)) = operation
        && assertion.amr == Some(Amr::Delegated)
    {
        return error(&context, needs_approval(id));
    }
    let Some(header) = header else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    let Some(plan) = header
        .to_str()
        .ok()
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
    else {
        return error(&context, mismatch("state"));
    };
    let Some((operation, AgentTier::Plan, path_template)) = operation else {
        return error(&context, mismatch("operation"));
    };
    let (Some(actor), Some(amr)) = (assertion.subject, assertion.amr) else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    let tenant = match api.active_tenant(assertion.tenant, &slug).await {
        Ok(Some(tenant)) => tenant,
        Ok(None) => return next.run(Request::from_parts(parts, body)).await,
        Err(()) => return error(&context, crate::api::unavailable()),
    };
    let Ok(bytes) = axum::body::to_bytes(body, MAX_PLAN_BODY_BYTES).await else {
        return error(&context, mismatch("digest"));
    };
    let Some(parameters) = parameters(&mut parts, &api).await else {
        return error(&context, mismatch("digest"));
    };
    let document = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(document) => document,
            Err(_) => return error(&context, mismatch("digest")),
        }
    };
    let reservation = json!({
        "tenantId": tenant,
        "actor": actor,
        "amr": amr.as_str(),
        "operation": operation,
        "requestDigest": request_digest(
            &tenant.to_string(),
            operation,
            parts.method.as_str(),
            path_template,
            &parameters,
            &document,
        ),
    });
    let timeout = api.settings.platform().core_timeout();
    match api.core().reserve_plan(plan, &reservation, timeout).await {
        Ok(Reserved::Reserved) => {}
        Ok(Reserved::Mismatch(reason)) => return error(&context, mismatch(&reason)),
        Err(_) => return error(&context, crate::api::unavailable()),
    }
    let response = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    let (response, codes) = error_codes(response).await;
    let status = response.status().as_u16();
    if let Err(error) = api
        .core()
        .plan_outcome(plan, tenant, status, &codes, timeout)
        .await
    {
        // The plan becomes `unknown` after `operations.plans.reservation-seconds` (R12).
        tracing::warn!(%plan, %error, "the operation plan's outcome was not recorded");
    }
    response
}

/// The request's path and query parameters by name, or `None` for a query that names one twice.
async fn parameters(parts: &mut Parts, api: &Arc<Api>) -> Option<Map<String, Value>> {
    let mut parameters = Map::new();
    let Path(path): Path<HashMap<String, String>> =
        Path::from_request_parts(parts, api).await.ok()?;
    for (name, value) in path {
        parameters.insert(name, Value::String(value));
    }
    for (name, value) in
        url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
    {
        if parameters
            .insert(name.into_owned(), Value::String(value.into_owned()))
            .is_some()
        {
            return None;
        }
    }
    Some(parameters)
}

/// The answer, rebuilt, and its JSON:API error codes (at most [`MAX_OUTCOME_CODES`]).
async fn error_codes(response: Response) -> (Response, Vec<String>) {
    let (parts, body) = response.into_parts();
    // A plan-tier answer is a small document, read whole: the effect already happened, so the
    // answer is never cut.
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        let mut failed = Response::new(Body::empty());
        *failed.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        return (failed, Vec::new());
    };
    let codes = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|document| {
            document
                .get("errors")
                .and_then(Value::as_array)
                .map(|errors| {
                    errors
                        .iter()
                        .filter_map(|e| e.get("code").and_then(Value::as_str).map(str::to_owned))
                        .take(MAX_OUTCOME_CODES)
                        .collect()
                })
        })
        .unwrap_or_default();
    (Response::from_parts(parts, Body::from(bytes)), codes)
}
