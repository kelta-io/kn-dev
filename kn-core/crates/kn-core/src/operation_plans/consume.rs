//! The plan gate: one route layer over every core route (R8, R12; spec D10).
//!
//! For a plan-tier route (`core_authz::agent_tier::PLAN_ROUTES`, or a records write of a plan
//! collection), before the handler:
//!
//! - **No `Kn-Operation-Plan` header.** A delegated caller is `403 OPERATION_NEEDS_APPROVAL` with
//!   `meta.operation` (R8). The config routes are exempt (they keep p5/15's rules), and a records
//!   write is refused by the records gate itself, with `meta.collection`. Any other caller passes.
//! - **With the header.** The caller's `amr` is `oidc` (else `409 PLAN_MISMATCH` reason
//!   `session`). The body is buffered and the request digest computed as R9 computes it. In its own
//!   `TenantTx`, under the plan's row lock, the plan is `pending` and unexpired (`state`), the
//!   caller is its `requestedBy` (`actor`), the caller's credential is bound to the plan's
//!   assignment (`binding`, kn-dev spec p9/06 R33), the route's operation is its `operation`
//!   (`operation`) and the digest is its `requestDigest` (`digest`); then it becomes `reserved`,
//!   audited `operation-plan.reserved`. The handler runs, and the answer's status records the
//!   outcome: below `400` `applied`, else `failed` with at most 20 error codes.
//!
//! An unverifiable request passes through: its handler answers it as it always does. A crash
//! between the handler and the outcome leaves the plan `reserved`, and the sweep turns it `unknown`
//! after `operations.plans.reservation-seconds` (D10).

use axum::body::{Body, Bytes};
use axum::extract::{MatchedPath, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use core_authz::agent_tier::{self, PlanRoute};
use core_settings::api::RequestHead;
use kn_db::TenantScope;
use kn_service::RequestId;
use kn_service::assertion::Amr;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::audit::{Event, Who, record};
use super::catalog::CATALOG;
use super::store::{self, Plan};
use super::{OperationPlans, PLAN_MISMATCH};

/// The records routes' templates after `/{slug}`.
const RECORDS: &str = "/api/{collection}";
const RECORD: &str = "/api/{collection}/{id}";
/// The largest error answer read for its codes.
const ERROR_BODY_MAX: usize = 1 << 20;
/// The most error codes an outcome keeps, and the longest one.
const CODES_MAX: usize = 20;
const CODE_MAX: usize = 64;

/// Why a request does not carry out the plan it names (R12, `meta.reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mismatch {
    State,
    Session,
    Actor,
    Operation,
    Digest,
    Binding,
}

impl Mismatch {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Mismatch::State => "state",
            Mismatch::Session => "session",
            Mismatch::Actor => "actor",
            Mismatch::Operation => "operation",
            Mismatch::Digest => "digest",
            Mismatch::Binding => "binding",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Mismatch::State => "The plan is not pending: it was carried out, withdrawn or expired",
            Mismatch::Session => "A plan is carried out only on a signed-in session",
            Mismatch::Actor => "A plan is carried out only by the person it was drafted for",
            Mismatch::Operation => "This request is another operation than the plan's",
            Mismatch::Digest => "This request differs from the plan",
            Mismatch::Binding => "A plan is carried out only at the assignment that drafted it",
        }
    }

    /// The `409 PLAN_MISMATCH` refusal.
    pub(crate) fn error(self) -> core_api::ApiError {
        core_api::ApiError::new(StatusCode::CONFLICT, PLAN_MISMATCH, self.detail()).with_meta(
            [("reason".to_owned(), Value::String(self.reason().to_owned()))]
                .into_iter()
                .collect(),
        )
    }
}

/// A reservation that failed: a mismatch, or the platform.
#[derive(Debug)]
pub(crate) enum Refused {
    Mismatch(Mismatch),
    Error(core_authz::error::ApiError),
}

impl From<sqlx::Error> for Refused {
    fn from(error: sqlx::Error) -> Self {
        Refused::Error(error.into())
    }
}

impl From<kn_db::DbError> for Refused {
    fn from(error: kn_db::DbError) -> Self {
        Refused::Error(error.into())
    }
}

impl From<core_authz::error::ApiError> for Refused {
    fn from(error: core_authz::error::ApiError) -> Self {
        Refused::Error(error)
    }
}

/// The plan-tier operation the matched route `template` (after `/{slug}`) serves for `method`
/// on `path` (after `/{slug}`), and whether the layer's R8 refusal applies to it (not a config
/// route, not a records write, which the records gate refuses).
pub(crate) fn operation_of(method: &Method, template: &str, path: &str) -> Option<(&'static str, bool)> {
    let method = method.as_str();
    if template == RECORDS || template == RECORD {
        if let Some(route) = agent_tier::literal_route(method, path) {
            return Some((route.operation, !route.config));
        }
        let collection = path.trim_start_matches('/').split('/').nth(1)?;
        if !agent_tier::plan_collection(collection) {
            return None;
        }
        return agent_tier::record_operation(method, template == RECORD).map(|route| (route.operation, false));
    }
    agent_tier::plan_route(method, template).map(|route: &PlanRoute| (route.operation, !route.config))
}

/// The text after the `/{slug}` segment of `path`.
fn after_slug(path: &str) -> &str {
    let rest = path.trim_start_matches('/');
    rest.find('/').map_or("", |at| &rest[at..])
}

/// The request's parameters for the operation whose path template is `template`: each `{name}`
/// segment of the template from the concrete `path` (both after `/{slug}`), percent-decoded, and
/// every query parameter.
pub(crate) fn parameters_of(template: &str, path: &str, query: Option<&str>) -> Option<Map<String, Value>> {
    let pattern: Vec<&str> = template.trim_start_matches('/').split('/').collect();
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if pattern.len() != segments.len() {
        return None;
    }
    let mut parameters = Map::new();
    for (p, s) in pattern.iter().zip(&segments) {
        if let Some(name) = p.strip_prefix('{').and_then(|n| n.strip_suffix('}')) {
            let value = percent_encoding::percent_decode_str(s).decode_utf8().ok()?;
            parameters.insert(name.to_owned(), Value::String(value.into_owned()));
        } else if p != s {
            return None;
        }
    }
    if let Some(query) = query {
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            parameters.insert(name.into_owned(), Value::String(value.into_owned()));
        }
    }
    Some(parameters)
}

/// The request digest of a received request, as R9 computes it at drafting.
pub(crate) fn received_digest(
    tenant_id: Uuid,
    operation: &str,
    path: &str,
    query: Option<&str>,
    body: &[u8],
) -> Option<String> {
    let declared = CATALOG.operation(operation)?;
    let parameters = parameters_of(&declared.path, path, query)?;
    let body = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice(body).ok()?
    };
    Some(kn_service::operation_plan::request_digest(
        &tenant_id.to_string(),
        operation,
        &declared.method,
        &declared.path,
        &parameters,
        &body,
    ))
}

/// What a reservation checks, besides the plan's state (R12).
#[derive(Clone, Debug)]
pub(crate) struct Claim<'a> {
    pub(crate) actor: Uuid,
    /// The assignment the caller's credential is bound to (kn-dev spec p9/06 R33); `None` when the
    /// claim names none (kn-identity's and kn-notify's reservations).
    pub(crate) assignment: Option<Uuid>,
    pub(crate) session: bool,
    pub(crate) operation: &'a str,
    pub(crate) request_digest: &'a str,
}

/// Reserves plan `id` for the request `claim` describes, in its own `TenantTx` of `scope` under the
/// plan's row lock, audited `operation-plan.reserved`.
pub(crate) async fn reserve(
    state: &OperationPlans,
    scope: &TenantScope,
    id: Uuid,
    claim: &Claim<'_>,
    client: Option<kn_audit::Client>,
) -> Result<Plan, Refused> {
    if !claim.session {
        return Err(Refused::Mismatch(Mismatch::Session));
    }
    let audit = state.audit()?;
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:operation_plans/consume"))
        .await?;
    let Some(plan) = store::get(&mut tx, id, true).await? else {
        return Err(Refused::Mismatch(Mismatch::State));
    };
    let mismatch = if plan.state != "pending" {
        Some(Mismatch::State)
    } else if plan.requested_by != claim.actor {
        Some(Mismatch::Actor)
    } else if claim
        .assignment
        .zip(plan.org_assignment)
        .is_some_and(|(caller, drafted)| caller != drafted)
    {
        Some(Mismatch::Binding)
    } else if plan.operation != claim.operation {
        Some(Mismatch::Operation)
    } else if plan.request_digest != claim.request_digest {
        Some(Mismatch::Digest)
    } else {
        None
    };
    if let Some(mismatch) = mismatch {
        tx.rollback().await?;
        return Err(Refused::Mismatch(mismatch));
    }
    let Some(plan) = store::reserve(&mut tx, id).await? else {
        return Err(Refused::Mismatch(Mismatch::State));
    };
    let pending = record(
        audit,
        &mut tx,
        Event::Reserved,
        &plan,
        Who::User {
            user: claim.actor,
            via: None,
        },
        client,
        None,
    )
    .await?;
    state
        .emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| core_authz::error::ApiError::internal(&e))?;
    Ok(plan)
}

/// An outcome's error codes: at most 20, each at most 64 characters.
pub(crate) fn clamp_codes<I: IntoIterator<Item = String>>(codes: I) -> Vec<String> {
    codes
        .into_iter()
        .filter(|code| !code.is_empty())
        .map(|code| code.chars().take(CODE_MAX).collect())
        .take(CODES_MAX)
        .collect()
}

/// The `errors[].code` values of a JSON:API error document.
pub(crate) fn codes_of(body: &[u8]) -> Vec<String> {
    let Ok(document) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    clamp_codes(
        document
            .get("errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|error| error.get("code").and_then(Value::as_str).map(str::to_owned)),
    )
}

/// Records the outcome of reserved plan `id`: `applied` below `400`, else `failed`, audited. `None`
/// when the plan was not `reserved` (nothing changes).
pub(crate) async fn record_outcome(
    state: &OperationPlans,
    scope: &TenantScope,
    id: Uuid,
    status: u16,
    codes: &[String],
) -> Result<Option<Plan>, core_authz::error::ApiError> {
    let audit = state.audit()?;
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:operation_plans/consume"))
        .await?;
    let outcome = if status < 400 { "applied" } else { "failed" };
    let codes = json!(clamp_codes(codes.iter().cloned()));
    let Some(plan) = store::decide(&mut tx, id, outcome, i32::from(status), &codes).await? else {
        tx.rollback().await?;
        return Ok(None);
    };
    let event = if status < 400 { Event::Applied } else { Event::Failed };
    let pending = record(
        audit,
        &mut tx,
        event,
        &plan,
        Who::User {
            user: plan.requested_by,
            via: None,
        },
        None,
        None,
    )
    .await?;
    state
        .emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| core_authz::error::ApiError::internal(&e))?;
    Ok(Some(plan))
}

/// The layer (module docs).
pub(crate) async fn layer(State(state): State<OperationPlans>, request: Request, next: Next) -> Response {
    let Some(template) = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| after_slug(matched.as_str()).to_owned())
    else {
        return next.run(request).await;
    };
    let path = after_slug(request.uri().path()).to_owned();
    let Some((operation, refusable)) = operation_of(request.method(), &template, &path) else {
        return next.run(request).await;
    };
    let head = RequestHead {
        method: request.method().clone(),
        uri: request.uri().clone(),
        headers: request.headers().clone(),
    };
    let Ok((tenant, assertion)) = state.auth.tenant(&head) else {
        // Unverifiable: the handler answers it as it always does.
        return next.run(request).await;
    };
    let request_id = request
        .extensions()
        .get::<RequestId>()
        .cloned()
        .unwrap_or_else(RequestId::generate);
    let context = core_api::records::context(request_id, &head, &state.settings);
    let header = request.headers().get(kn_service::operation_plan::HEADER).cloned();
    let Some(header) = header else {
        if refusable && assertion.amr == Some(Amr::Delegated) {
            return context.error(agent_tier::operation_needs_approval(operation));
        }
        return next.run(request).await;
    };
    let Some(id) = header.to_str().ok().and_then(|v| Uuid::parse_str(v.trim()).ok()) else {
        return context.error(Mismatch::State.error());
    };
    let Some(actor) = assertion.subject else {
        return context.error(Mismatch::Session.error());
    };
    let session = assertion.amr == Some(Amr::Oidc);
    if !session {
        return context.error(Mismatch::Session.error());
    }
    let (parts, body) = request.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return context.error(core_api::ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "The request body is too large",
            ));
        }
    };
    let digest = received_digest(tenant.id.as_uuid(), operation, &path, parts.uri.query(), &bytes).unwrap_or_default();
    let claim = Claim {
        actor,
        assignment: assertion.binding.map(|binding| binding.assignment),
        session,
        operation,
        request_digest: &digest,
    };
    let client = core_authz::caller::audit_client(assertion.client_ip, &head);
    let scope = tenant.scope();
    match reserve(&state, &scope, id, &claim, client).await {
        Ok(_) => {}
        Err(Refused::Mismatch(mismatch)) => return context.error(mismatch.error()),
        Err(Refused::Error(error)) => return error.into_response(),
    }
    let response = next.run(Request::from_parts(parts, Body::from(bytes))).await;
    let status = response.status().as_u16();
    let (response, codes) = if status >= 400 {
        let (parts, body) = response.into_parts();
        match axum::body::to_bytes(body, ERROR_BODY_MAX).await {
            Ok(bytes) => {
                let codes = codes_of(&bytes);
                (Response::from_parts(parts, Body::from(bytes)), codes)
            }
            Err(_) => (Response::from_parts(parts, Body::empty()), Vec::new()),
        }
    } else {
        (response, Vec::new())
    };
    if let Err(error) = record_outcome(&state, &scope, id, status, &codes).await {
        // The sweep turns the plan `unknown` after the reservation window (D10).
        tracing::warn!(plan = %id, status = error.status().as_u16(), "an operation plan's outcome was not recorded");
    }
    response
}
