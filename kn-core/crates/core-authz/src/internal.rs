//! The internal tenancy API (spec p1/06 → Internal tenancy API; kn-protocol
//! `openapi/internal/tenancy.yaml`): what kn-edge and kn-identity read from core. The edge never
//! routes it. Every route checks `KN_INTERNAL_TOKEN` (constant time) before it reads anything
//! (`401`). Tenant data comes from the `tenant` table in a `PlatformTx` labelled
//! `internal-tenants`, never the registry (finding 3); user data from the named tenant's
//! `TenantTx`. A tenant that is not routable has no principal and no sign-in (C20, C24).

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use core_identity_data::signin;
use core_tenancy::{Tenant, reads};
use kn_config::Secret;
use kn_db::{Db, TenantId};
use kn_service::{Routes, is_internal_caller};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::error::{ApiError, json};
use crate::principal;

/// The internal routes' state.
#[derive(Clone)]
pub struct InternalState {
    db: Db,
    token: Secret<String>,
}

impl std::fmt::Debug for InternalState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InternalState").finish_non_exhaustive()
    }
}

impl InternalState {
    /// Reads `db` for callers that present `token`.
    pub fn new(db: Db, token: Secret<String>) -> Self {
        Self { db, token }
    }
}

/// The internal tenancy routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    InternalState: FromRef<S>,
{
    routes
        .get("/internal/tenants", list_tenants)
        .get("/internal/tenants/{id}", get_tenant)
        .get("/internal/principals/{tenantId}/{userId}", get_principal)
        .post("/internal/users/lookup", lookup)
        .post("/internal/users/{userId}/logins", record_login)
}

fn check(state: &InternalState, headers: &HeaderMap) -> Result<(), ApiError> {
    if is_internal_caller(headers, &state.token) {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}

fn uuid(raw: &str, name: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::invalid(format!("{name} is not a UUID")))
}

fn tenant_id(raw: Uuid) -> Result<TenantId, ApiError> {
    TenantId::from_uuid(raw).map_err(|_| ApiError::invalid("tenantId is not a tenant id"))
}

fn body<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| ApiError::invalid(format!("The body is not valid: {e}")))
}

/// The tenant `id` when it is routable, read from the table (C20, C24).
async fn routable(state: &InternalState, id: TenantId) -> Result<Option<Tenant>, ApiError> {
    Ok(reads::tenant(&state.db, id).await?.filter(Tenant::is_routable))
}

async fn list_tenants(State(state): State<InternalState>, headers: HeaderMap) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let tenants: Vec<_> = reads::tenants(&state.db).await?.iter().map(reads::tenant_doc).collect();
    Ok(json(StatusCode::OK, json!({ "tenants": tenants })))
}

async fn get_tenant(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let id = tenant_id(uuid(&id, "id")?)?;
    match reads::tenant(&state.db, id).await? {
        Some(tenant) => Ok(json(StatusCode::OK, reads::tenant_doc(&tenant))),
        None => Err(ApiError::not_found(format!("Tenant '{}' not found", id.as_uuid()))),
    }
}

async fn get_principal(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path((tenant, user)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let tenant = tenant_id(uuid(&tenant, "tenantId")?)?;
    let user = uuid(&user, "userId")?;
    let not_found = || ApiError::not_found("Principal not found");
    let Some(found) = routable(&state, tenant).await? else {
        return Err(not_found());
    };
    let platform_admin = principal::grant_held(&state.db, tenant, user).await?;
    let mut tx = state.db.begin_tenant(&found.scope()).await?;
    let read = principal::read(&mut tx, user, platform_admin).await?;
    tx.commit().await?;
    match read {
        Some(principal) => Ok(json(StatusCode::OK, principal::internal_doc(&principal))),
        None => Err(not_found()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LookupBody {
    tenant_id: Uuid,
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoginBody {
    tenant_id: Uuid,
}

async fn lookup(State(state): State<InternalState>, headers: HeaderMap, bytes: Bytes) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let request: LookupBody = body(&bytes)?;
    let not_found = || ApiError::not_found("User not found");
    let Some(found) = routable(&state, tenant_id(request.tenant_id)?).await? else {
        return Err(not_found());
    };
    let mut tx = state.db.begin_tenant(&found.scope()).await?;
    let matched = signin::lookup(&mut tx, &request.login).await?;
    tx.commit().await?;
    match matched {
        Some(user) => Ok(json(StatusCode::OK, user.doc())),
        None => Err(not_found()),
    }
}

async fn record_login(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(user): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let user = uuid(&user, "userId")?;
    let request: LoginBody = body(&bytes)?;
    let not_found = || ApiError::not_found("User not found");
    let Some(found) = routable(&state, tenant_id(request.tenant_id)?).await? else {
        return Err(not_found());
    };
    let mut tx = state.db.begin_tenant(&found.scope()).await?;
    let recorded = signin::record_login(&mut tx, user).await?;
    tx.commit().await?;
    if recorded {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(not_found())
    }
}
