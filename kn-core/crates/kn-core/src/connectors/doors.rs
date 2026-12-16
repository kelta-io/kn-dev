//! The other doors of the one call function (kn-dev spec p10/16 R23, R30, R38), a security path.
//!
//! - (b) `POST /{slug}/api/connector-calls`: a tenant module's install principal, holding
//!   `CALL_CONNECTORS` and listed in the connector's `allowedCallers.modules`. The checks run in
//!   the order of spec p4/07 C8: the principal, the install active, the body, then the
//!   permission, then the call's own limits.
//! - (c) `POST /internal/connector-calls`: a system module (kn-notify) on core's internal
//!   listener, authorized by the signed system call (spec p4/07 C9). The module id and the
//!   tenant come from the assertion, never the body; the connector's `system` list **and** the
//!   platform setting `connectors.system-callers` both name it (R29).
//! - `POST /{slug}/api/connector-inbound`: a module-backed connector's module reports a result
//!   (R23); the same function as the signed receiver.
//! - `POST /{slug}/api/connector-tests`: the self-test (R38).
//!
//! Every door answers a call's outcome the same way: `201` of type `connector-calls` with
//! `requestId`, `status`, `output`, `error` and `replayed`, `Cache-Control: no-store`.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::AuthzState;
use core_authz::error::{ApiError, enveloped};
use core_authz::package_apply;
use core_connectors::call::{CallError, Correlation, Outcome};
use core_connectors::config::CallerKind;
use core_connectors::errors::ErrorName;
use core_modules::installs::store as installs;
use core_modules::status::Status as InstallStatus;
use kn_db::NodeBinding;
use kn_service::Routes;
use kn_service::assertion::Amr;
use kn_service::is_internal_caller;
use serde_json::{Value, json};

use super::receiver::ConnectorsState;
use super::runtime::Request;
use crate::internal::{InternalCalls, SystemCallFailure};

/// The call route (b).
pub const CALLS_PATH: &str = "/{slug}/api/connector-calls";
/// The inbound report route (R23).
pub const INBOUND_PATH: &str = "/{slug}/api/connector-inbound";
/// The self-test route (R38).
pub const TESTS_PATH: &str = "/{slug}/api/connector-tests";
/// The internal route (c).
pub const INTERNAL_PATH: &str = "/internal/connector-calls";
/// kn-notify's own internal route (spec p10/13 R6, an amendment of p10/16 R30 (c)).
pub const INTERNAL_NOTIFY_PATH: &str = "/internal/notify/connector-calls";
/// The system module that route calls as.
pub const NOTIFY_MODULE: &str = "kn-notify";
/// The permission a calling module's principal holds (R42).
pub const CALL_PERMISSION: &str = "CALL_CONNECTORS";
/// The permission that runs the self-test (R42).
pub const MANAGE_PERMISSION: &str = "MANAGE_CONNECTORS";
/// The resource type of an answer.
pub const CALLS_TYPE: &str = "connector-calls";

/// Adds the tenant-facing doors.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ConnectorsState: FromRef<S>,
    AuthzState: FromRef<S>,
{
    routes
        .post_api(CALLS_PATH, &core_api::routes::NONE, enveloped(module_call))
        .post_api(INBOUND_PATH, &core_api::routes::NONE, enveloped(module_inbound))
        .post_api(TESTS_PATH, &core_api::routes::NONE, enveloped(self_test))
}

/// Adds the internal door.
pub fn add_internal<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ConnectorsState: FromRef<S>,
    InternalCalls: FromRef<S>,
{
    routes
        .post(INTERNAL_PATH, system_call)
        .post(INTERNAL_NOTIFY_PATH, notify_call)
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

/// A refused call (before a row) as the JSON:API error of its name (R16).
fn refusal(error: CallError) -> ApiError {
    match error {
        CallError::Refused(failure) => match failure.name {
            ErrorName::Forbidden => ApiError::forbidden("The caller may not call this connector"),
            ErrorName::IdempotencyConflict => ApiError::new(
                StatusCode::CONFLICT,
                "IDEMPOTENCY_KEY_REUSED",
                "The idempotency key was used with another input",
            ),
            ErrorName::RateLimited => ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMIT_EXCEEDED",
                "The connector's call limit is spent",
            ),
            _ => ApiError::at(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                failure.cause().to_owned(),
                "/data/attributes/input",
            ),
        },
        CallError::Store(_) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "The connector's records are unavailable",
        ),
    }
}

/// The answer's attributes (R30): ids, names and the allowlisted output; never a vendor body.
pub fn attributes(outcome: &Outcome) -> Value {
    json!({
        "requestId": outcome.request_id,
        "status": outcome.status.as_str(),
        "output": outcome.output,
        "externalReference": outcome.external_reference,
        "replayed": outcome.replayed,
        "double": outcome.double,
        "error": outcome.failure.as_ref().map(|f| json!({
            "name": f.name.as_str(), "cause": f.cause(), "retryable": f.name.retryable(),
            "retryAfterSeconds": f.retry_after_seconds,
        })),
    })
}

fn created(outcome: &Outcome) -> Response {
    let document = json!({
        "data": {"type": CALLS_TYPE, "id": outcome.request_id, "attributes": attributes(outcome)},
        "jsonapi": {"version": kn_jsonapi::VERSION},
    });
    let mut response = Response::new(axum::body::Body::from(document.to_string()));
    *response.status_mut() = StatusCode::CREATED;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kn_jsonapi::MEDIA_TYPE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The body of a call (R30): `{data: {type, attributes}}` of a `connector-calls`.
fn parse_call(bytes: &[u8], caller_kind: CallerKind, caller: &str) -> Result<Request, ApiError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not JSON", ""))?;
    let attrs = value
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("The body needs data.attributes", "/data/attributes"))?;
    if value.pointer("/data/type").and_then(Value::as_str) != Some(CALLS_TYPE) {
        return Err(invalid("The type is connector-calls", "/data/type"));
    }
    let text = |name: &str| attrs.get(name).and_then(Value::as_str).map(str::to_owned);
    let missing = |name: &str| invalid("A required member is missing", &format!("/data/attributes/{name}"));
    let correlation = match attrs.get("correlation") {
        None | Some(Value::Null) => None,
        Some(c) => Some(Correlation {
            kind: c
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("correlation.kind", "/data/attributes/correlation/kind"))?
                .to_owned(),
            id: c
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("correlation.id", "/data/attributes/correlation/id"))?
                .to_owned(),
        }),
    };
    Ok(Request {
        connector: text("connector").ok_or_else(|| missing("connector"))?,
        operation: text("operation").ok_or_else(|| missing("operation"))?,
        caller_kind,
        caller: caller.to_owned(),
        input: attrs.get("input").cloned().unwrap_or_else(|| json!({})),
        idempotency_key: text("idempotencyKey").ok_or_else(|| missing("idempotencyKey"))?,
        correlation,
        asynchronous: text("mode").as_deref() == Some("async"),
        timeout_ms: attrs.get("timeoutMs").and_then(Value::as_u64),
    })
}

/// Door (b): `POST /{slug}/api/connector-calls`.
async fn module_call(
    State(state): State<ConnectorsState>,
    State(authz): State<AuthzState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&authz, &head).await?;
    // (1) An install's service principal, on its principal token.
    if caller.amr != Some(Amr::Service) || caller.principal.user_type != core_identity_data::users::SERVICE {
        return Err(ApiError::forbidden(
            "Only a module install's principal calls a connector",
        ));
    }
    let scope = caller.tenant.scope();
    let mut tx = state
        .runtime()
        .db()
        .begin_tenant(&scope, NodeBinding::root("kn-core:connectors/doors"))
        .await?;
    let install = installs::by_principal(&mut tx, caller.principal.user_id)
        .await?
        .ok_or_else(|| ApiError::forbidden("Only a module install's principal calls a connector"))?;
    tx.commit().await?;
    // (2) The install is active.
    if install.status != InstallStatus::Active.as_str() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "MODULE_NOT_ACTIVE",
            "The module install is not active",
        ));
    }
    // (3) The body.
    let request = parse_call(&bytes, CallerKind::Module, &install.module_id)?;
    // (4) The permission: through the install's consent, never the manifest alone.
    if !authz
        .may_call_direct(caller.tenant.id, &caller.principal, CALL_PERMISSION)
        .unwrap_or(false)
    {
        return Err(ApiError::forbidden("The install does not hold CALL_CONNECTORS"));
    }
    // (5) The call: its own checks (R29: the connector's list), its limits (R31).
    let outcome = state.runtime().call(&scope, request).await.map_err(refusal)?;
    Ok(created(&outcome))
}

/// Door (c): `POST /internal/connector-calls`.
async fn system_call(
    State(state): State<ConnectorsState>,
    State(calls): State<InternalCalls>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    // (1) The token opens the route and names no one.
    if !is_internal_caller(&headers, calls.token()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // (2) The system call: who calls, for which tenant (never the body).
    let verified = match calls.system_call(&headers, &bytes).await {
        Ok(verified) => verified,
        Err(SystemCallFailure::Refused) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(SystemCallFailure::Unavailable) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let tenant = kn_db::TenantId::parse(&verified.tenant_id)
        .ok()
        .and_then(|id| state.runtime().tenants().get(id))
        .filter(|tenant| tenant.is_routable());
    let Some(tenant) = tenant else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // (3) The body: the members of a call as a plain object.
    let request = match plain_call(&bytes, &verified.sub) {
        Ok(request) => request,
        Err(error) => return error.into_response(),
    };
    // (4) The call: R29 needs the connector's `system` list and the platform setting.
    match state.runtime().call(&tenant.scope(), request).await {
        Ok(outcome) => {
            let mut response = (StatusCode::OK, attributes(&outcome).to_string()).into_response();
            let headers = response.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => refusal(error).into_response(),
    }
}

/// Door (c'): `POST /internal/notify/connector-calls` (spec p10/13 R6). kn-notify cannot sign a
/// `Kn-System-Call`, so the internal token alone opens the route (as the vault reads), the tenant is
/// the body's `tenantId` and the caller is fixed as `kn-notify`. R29 still applies in the call: the
/// connector's `allowedCallers.system` and the platform `connectors.system-callers` both name it.
async fn notify_call(
    State(state): State<ConnectorsState>,
    State(calls): State<InternalCalls>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    if !is_internal_caller(&headers, calls.token()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => return invalid("The body is not JSON", "").into_response(),
    };
    let tenant = value
        .get("tenantId")
        .and_then(Value::as_str)
        .and_then(|id| kn_db::TenantId::parse(id).ok())
        .and_then(|id| state.runtime().tenants().get(id))
        .filter(|tenant| tenant.is_routable());
    let Some(tenant) = tenant else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut body = value;
    if let Some(object) = body.as_object_mut() {
        object.remove("tenantId");
    }
    let request = match parse_call(
        json!({"data": {"type": CALLS_TYPE, "attributes": body}})
            .to_string()
            .as_bytes(),
        CallerKind::System,
        NOTIFY_MODULE,
    ) {
        Ok(request) => request,
        Err(error) => return error.into_response(),
    };
    match state.runtime().call(&tenant.scope(), request).await {
        Ok(outcome) => {
            let mut response = (StatusCode::OK, attributes(&outcome).to_string()).into_response();
            let headers = response.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => refusal(error).into_response(),
    }
}

fn plain_call(bytes: &[u8], module: &str) -> Result<Request, ApiError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not JSON", ""))?;
    let wrapped = json!({"data": {"type": CALLS_TYPE, "attributes": value}});
    if value.get("module").is_some() || value.get("tenantId").is_some() {
        return Err(invalid("The caller and the tenant come from the system call", ""));
    }
    parse_call(wrapped.to_string().as_bytes(), CallerKind::System, module)
}

/// `POST /{slug}/api/connector-inbound` (R23): a module-backed connector's module reports.
async fn module_inbound(
    State(state): State<ConnectorsState>,
    State(authz): State<AuthzState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&authz, &head).await?;
    if caller.amr != Some(Amr::Service) || caller.principal.user_type != core_identity_data::users::SERVICE {
        return Err(ApiError::forbidden(
            "Only a module install's principal reports a result",
        ));
    }
    let scope = caller.tenant.scope();
    let mut tx = state
        .runtime()
        .db()
        .begin_tenant(&scope, NodeBinding::root("kn-core:connectors/doors"))
        .await?;
    let install = installs::by_principal(&mut tx, caller.principal.user_id)
        .await?
        .ok_or_else(|| ApiError::forbidden("Only a module install's principal reports a result"))?;
    tx.commit().await?;
    if !authz
        .may_call_direct(caller.tenant.id, &caller.principal, CALL_PERMISSION)
        .unwrap_or(false)
    {
        return Err(ApiError::forbidden("The install does not hold CALL_CONNECTORS"));
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid("The body is not JSON", ""))?;
    let attrs = value
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("The body needs data.attributes", "/data/attributes"))?;
    let text = |name: &str| attrs.get(name).and_then(Value::as_str);
    let (Some(connector), Some(reference), Some(status), Some(event_id)) =
        (text("connector"), text("reference"), text("status"), text("eventId"))
    else {
        return Err(invalid(
            "connector, reference, status and eventId are required",
            "/data/attributes",
        ));
    };
    let loaded = state
        .runtime()
        .load(&scope, connector)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .filter(|l| l.connector.enabled && l.connector.module.as_deref() == Some(install.module_id.as_str()))
        .ok_or_else(|| ApiError::forbidden("The connector is not this module's"))?;
    let Some(inbound) = loaded.connector.inbound.as_ref() else {
        return Err(ApiError::forbidden("The connector takes no inbound"));
    };
    // The report becomes the vendor-shaped body the connector's pointers read.
    let mut body = attrs.get("output").cloned().unwrap_or_else(|| json!({}));
    for (pointer, value) in [
        (Some(inbound.reference_path.as_str()), reference),
        (inbound.status_path.as_deref(), status),
        (inbound.event_id_path.as_deref(), event_id),
    ] {
        if let Some(pointer) = pointer {
            super::jobs::set_pointer(&mut body, pointer, Value::String(value.to_owned()));
        }
    }
    let raw = body.to_string();
    state
        .runtime()
        .receive(&scope, &loaded, "module", &body, raw.as_bytes())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /{slug}/api/connector-tests` (R38): the credential, one safe operation and the signed
/// inbound path, each `PASSED` or a code.
async fn self_test(
    State(state): State<ConnectorsState>,
    State(authz): State<AuthzState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&authz, &head).await?;
    if !authz
        .may_call_direct(caller.tenant.id, &caller.principal, MANAGE_PERMISSION)
        .unwrap_or(false)
    {
        return Err(ApiError::forbidden("MANAGE_CONNECTORS is required"));
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid("The body is not JSON", ""))?;
    let name = value
        .pointer("/data/attributes/connector")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("connector is required", "/data/attributes/connector"))?;
    let scope = caller.tenant.scope();
    let report = state
        .self_test(&scope, name, caller.principal.user_id)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(|| ApiError::not_found("The connector does not exist"))?;
    let document = json!({
        "data": {"type": "connector-tests", "id": uuid::Uuid::now_v7(), "attributes": report},
        "jsonapi": {"version": kn_jsonapi::VERSION},
    });
    let mut response = Response::new(axum::body::Body::from(document.to_string()));
    *response.status_mut() = StatusCode::CREATED;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kn_jsonapi::MEDIA_TYPE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}
