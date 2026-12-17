//! The private routes (kn-protocol `openapi/internal/rate-admission.yaml`).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use core_settings::layers::TenantScopes;
use kn_config::Secret;
use kn_db::Db;
use kn_rate::wire::{
    ADMIT_PATH, Admission, CLOSE_PATH, CONTEXTS_PATH, CloseThrough, ContextCreate, ContextRenew, MAX_BODY_BYTES,
    RENEW_PATH,
};
use kn_service::Routes;
use serde::de::DeserializeOwned;

use super::ledger::AppBudgets;
use super::{Refusal, ledger};

/// The routes' state.
#[derive(Clone)]
pub struct AdmissionState {
    db: Db,
    tenants: Arc<dyn TenantScopes>,
    token: Secret<String>,
    /// The connected apps' own budgets (kn-dev spec p10/15 R17).
    apps: Arc<dyn AppBudgets>,
    /// [`ledger::credential_generation`] of `token`.
    generation: Arc<str>,
}

impl std::fmt::Debug for AdmissionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdmissionState").finish_non_exhaustive()
    }
}

impl AdmissionState {
    /// Answers callers that present `token`, on `db`, finding tenants through `tenants`.
    pub fn new(db: Db, tenants: Arc<dyn TenantScopes>, token: Secret<String>) -> Self {
        let generation = ledger::credential_generation(token.expose()).into();
        Self {
            db,
            tenants,
            token,
            apps: Arc::new(ledger::NoApps),
            generation,
        }
    }

    /// Reads connected apps' own budgets from `apps` (kn-dev spec p10/15 R17).
    #[must_use]
    pub fn with_apps(mut self, apps: Arc<dyn AppBudgets>) -> Self {
        self.apps = apps;
        self
    }
}

/// Adds the admission routes to `routes`.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AdmissionState: axum::extract::FromRef<S>,
{
    routes
        .post(CONTEXTS_PATH, create)
        .post(RENEW_PATH, renew)
        .post(CLOSE_PATH, close)
        .post(ADMIT_PATH, admit)
}

fn refused(refusal: &Refusal) -> Response {
    let (status, reason) = match refusal {
        Refusal::Invalid(problem) => (StatusCode::BAD_REQUEST, (*problem).to_owned()),
        Refusal::Unavailable(reason) => (StatusCode::SERVICE_UNAVAILABLE, reason.to_string()),
    };
    (status, axum::Json(serde_json::json!({ "reason": reason }))).into_response()
}

/// The body, read only after the transport check and within the bound.
fn body<T: DeserializeOwned>(state: &AdmissionState, headers: &HeaderMap, bytes: &Bytes) -> Result<T, Box<Response>> {
    if !kn_service::is_internal_caller(headers, &state.token) {
        return Err(Box::new(StatusCode::UNAUTHORIZED.into_response()));
    }
    if bytes.len() > MAX_BODY_BYTES {
        return Err(Box::new(refused(&Refusal::Invalid("the body is too large"))));
    }
    serde_json::from_slice(bytes).map_err(|_| Box::new(refused(&Refusal::Invalid("the body breaks its schema"))))
}

async fn create(State(state): State<AdmissionState>, headers: HeaderMap, bytes: Bytes) -> Response {
    let request: ContextCreate = match body(&state, &headers, &bytes) {
        Ok(request) => request,
        Err(response) => return *response,
    };
    match ledger::create_context(&state.db, request.incarnation_id, &state.generation).await {
        Ok(context) => (StatusCode::CREATED, axum::Json(context)).into_response(),
        Err(refusal) => refused(&refusal),
    }
}

async fn renew(State(state): State<AdmissionState>, headers: HeaderMap, bytes: Bytes) -> Response {
    let request: ContextRenew = match body(&state, &headers, &bytes) {
        Ok(request) => request,
        Err(response) => return *response,
    };
    match ledger::renew_context(&state.db, request.context_id).await {
        Ok(context) => axum::Json(context).into_response(),
        Err(refusal) => refused(&refusal),
    }
}

async fn close(State(state): State<AdmissionState>, headers: HeaderMap, bytes: Bytes) -> Response {
    let request: CloseThrough = match body(&state, &headers, &bytes) {
        Ok(request) => request,
        Err(response) => return *response,
    };
    match ledger::close_through(&state.db, state.tenants.as_ref(), &request).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refused(&refusal),
    }
}

async fn admit(State(state): State<AdmissionState>, headers: HeaderMap, bytes: Bytes) -> Response {
    let request: Admission = match body(&state, &headers, &bytes) {
        Ok(request) => request,
        Err(response) => return *response,
    };
    match ledger::admit_with(&state.db, state.tenants.as_ref(), state.apps.as_ref(), &request).await {
        Ok(decision) => axum::Json(decision).into_response(),
        Err(refusal) => refused(&refusal),
    }
}
