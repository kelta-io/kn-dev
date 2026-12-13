//! `POST /internal/operation-plans/{id}/reservations` and `…/outcomes` (R12, kn-protocol
//! `openapi/internal/operation-plans.yaml`): kn-identity's and kn-notify's side of a plan. Both check
//! `KN_INTERNAL_TOKEN` first (`401`, no body), then the body (`400 INVALID_PAYLOAD`), then work in
//! the body's tenant's `TenantTx` under the plan's row lock: the same [`reserve`] and
//! [`record_outcome`] core's own layer uses.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use core_authz::error::ApiError;
use kn_db::TenantId;
use kn_service::is_internal_caller;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::OperationPlans;
use super::api::is_hex64;
use super::consume::{Claim, Refused, record_outcome, reserve};

/// The largest body either route reads.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// `operation-plan.v1#/$defs/reservation`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reservation {
    tenant_id: Uuid,
    actor: Uuid,
    #[serde(default)]
    amr: Option<String>,
    operation: String,
    request_digest: String,
}

/// `operation-plan.v1#/$defs/outcome`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Outcome {
    tenant_id: Uuid,
    status: u16,
    error_codes: Vec<String>,
}

fn invalid(detail: &str) -> Response {
    ApiError::invalid(detail).into_response()
}

/// The routable tenant `id`, or the answer that refuses it.
fn scope_of(state: &OperationPlans, id: Uuid) -> Result<kn_db::TenantScope, Box<Response>> {
    TenantId::from_uuid(id)
        .ok()
        .and_then(|id| state.tenants.get(id))
        .filter(|tenant| tenant.is_routable())
        .map(|tenant| {
            kn_telemetry::tenant::record(&tracing::Span::current(), tenant.id.as_uuid());
            tenant.scope()
        })
        .ok_or_else(|| Box::new(ApiError::not_found("The tenant is not active").into_response()))
}

/// `POST /internal/operation-plans/{id}/reservations`: `204`, or `409 PLAN_MISMATCH` with
/// `meta.reason`.
pub(crate) async fn reserve_route(
    State(state): State<OperationPlans>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_internal_caller(&headers, &state.internal_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(id) = Uuid::parse_str(&id) else {
        return invalid("The plan id is not a UUID");
    };
    if body.len() > MAX_BODY_BYTES {
        return invalid("The body is too large");
    }
    let Ok(request) = serde_json::from_slice::<Reservation>(&body) else {
        return invalid("The body is {tenantId, actor, amr, operation, requestDigest}");
    };
    if !is_hex64(&request.request_digest) || request.operation.is_empty() {
        return invalid("requestDigest is 64 lower-case hex characters and operation is named");
    }
    let scope = match scope_of(&state, request.tenant_id) {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    let claim = Claim {
        actor: request.actor,
        // `operation-plan.v1`'s reservation names no binding: kn-dev spec p9/06 R33's check runs
        // on core's own consumes only.
        assignment: None,
        session: request.amr.as_deref() == Some("oidc"),
        operation: &request.operation,
        request_digest: &request.request_digest,
    };
    match reserve(&state, &scope, id, &claim, None).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(Refused::Mismatch(mismatch)) => ApiError::from(mismatch.error()).into_response(),
        Err(Refused::Error(error)) => error.into_response(),
    }
}

/// `POST /internal/operation-plans/{id}/outcomes`: `204`, or `409 CONFLICT` for a plan that is not
/// `reserved`.
pub(crate) async fn outcome_route(
    State(state): State<OperationPlans>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_internal_caller(&headers, &state.internal_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(id) = Uuid::parse_str(&id) else {
        return invalid("The plan id is not a UUID");
    };
    if body.len() > MAX_BODY_BYTES {
        return invalid("The body is too large");
    }
    let Ok(request) = serde_json::from_slice::<Outcome>(&body) else {
        return invalid("The body is {tenantId, status, errorCodes}");
    };
    if !(100..=599).contains(&request.status)
        || request.error_codes.len() > 20
        || request.error_codes.iter().any(|code| code.chars().count() > 64)
    {
        return invalid("status is 100 to 599 and errorCodes at most 20 codes of at most 64 characters");
    }
    let scope = match scope_of(&state, request.tenant_id) {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    match record_outcome(&state, &scope, id, request.status, &request.error_codes).await {
        Ok(Some(_)) => StatusCode::NO_CONTENT.into_response(),
        Ok(None) => ApiError::new(StatusCode::CONFLICT, "CONFLICT", "The plan is not reserved")
            .with_meta(core_authz::error::meta(&[("planId", json!(id.to_string()))]))
            .into_response(),
        Err(error) => error.into_response(),
    }
}
