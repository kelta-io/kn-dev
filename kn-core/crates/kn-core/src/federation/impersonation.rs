//! `POST /internal/tenants/{tenantId}/impersonation-checks` (kn-dev spec p10/14 R40): the one
//! decision of a staff impersonation. **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//! Contract: kn-protocol `openapi/internal/impersonation-checks.yaml`.
//!
//! kn-identity calls it from `POST I/impersonations` with the actor, the actor's binding (`nid`
//! and `aid` of the request's credential), the target and the mode. In one `TenantTx` of the URL's
//! tenant, in order: (1) the setting `identity.impersonation.enabled`; (2) the actor is `ACTIVE`
//! and `INTERNAL` and holds the permission at the bound assignment; (3) the mode is in
//! `identity.impersonation.allowed-modes`; (4) the target is `ACTIVE`, `INTERNAL` or `PORTAL`, not
//! the actor, no platform-admin grant holder and no holder of an impersonation permission, with a
//! live assignment within the actor's reach (outside it the target is `404`); (5) the target's
//! profile is within the actor's ceiling (spec p9/07 R6). Core never reads a body member to decide
//! more than its own rows say. Nothing is written.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::ApiError;
use core_metadata::ceiling;
use kn_db::{TenantId, TenantTx};
use kn_service::is_internal_caller;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

/// The route.
pub const PATH: &str = "/internal/tenants/{tenantId}/impersonation-checks";

/// The permission that opens a `read-only` impersonation.
pub const IMPERSONATE_USERS: &str = "IMPERSONATE_USERS";
/// The permission that also opens a `read-write` one.
pub const IMPERSONATE_USERS_WRITE: &str = "IMPERSONATE_USERS_WRITE";

/// `409`: the tenant has not turned impersonation on.
pub const IMPERSONATION_DISABLED: &str = "IMPERSONATION_DISABLED";
/// `403`: the actor may not open this mode.
pub const IMPERSONATION_NOT_PERMITTED: &str = "IMPERSONATION_NOT_PERMITTED";
/// `400`: the tenant forbids the mode.
pub const IMPERSONATION_MODE_NOT_ALLOWED: &str = "IMPERSONATION_MODE_NOT_ALLOWED";
/// `403`: the target cannot be impersonated.
pub const IMPERSONATION_TARGET_INVALID: &str = "IMPERSONATION_TARGET_INVALID";
/// `403`: the target holds more than the actor could grant (spec p9/07 R6).
pub const PROFILE_NOT_ASSIGNABLE: &str = "PROFILE_NOT_ASSIGNABLE";

const ENABLED: &str = "identity.impersonation.enabled";
const ALLOWED_MODES: &str = "identity.impersonation.allowed-modes";
const MAX_BODY: usize = 4096;
const ROOT_LABEL: &str = "kn-core:federation/impersonation";

/// The mode of an impersonation.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Reads only.
    ReadOnly,
    /// Reads and writes.
    ReadWrite,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::ReadOnly => "read-only",
            Mode::ReadWrite => "read-write",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Actor {
    user_id: Uuid,
    node: Uuid,
    assignment: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    user_id: Uuid,
    assignment: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    actor: Actor,
    target: Target,
    mode: Mode,
}

fn refused(status: StatusCode, code: &str, detail: &str) -> ApiError {
    ApiError::new(status, code, detail)
}

fn target_invalid() -> ApiError {
    refused(
        StatusCode::FORBIDDEN,
        IMPERSONATION_TARGET_INVALID,
        "This user cannot be impersonated",
    )
}

fn not_permitted() -> ApiError {
    refused(
        StatusCode::FORBIDDEN,
        IMPERSONATION_NOT_PERMITTED,
        "You may not open this kind of support session",
    )
}

/// `POST /internal/tenants/{tenantId}/impersonation-checks`.
pub(crate) async fn route(
    State(state): State<super::Federation>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let Some(state) = state.provisioning() else {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Impersonation checks are not wired",
        )
        .into_response();
    };
    if !is_internal_caller(&headers, state.token()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if bytes.len() > MAX_BODY {
        return ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            "The body is too large",
        )
        .into_response();
    }
    let body: Body = match serde_json::from_slice(&bytes) {
        Ok(body) => body,
        Err(_) => {
            return ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", "The body breaks the schema")
                .into_response();
        }
    };
    match check(state, &tenant, &body).await {
        Ok(answer) => super::provision::plain(answer),
        Err(error) => error.into_response(),
    }
}

async fn check(
    state: &super::provision::Provisioning,
    tenant: &str,
    body: &Body,
) -> Result<serde_json::Value, ApiError> {
    let scope = super::provision::active(state.tenants(), tenant)?;
    let tenant_id = TenantId::parse(tenant).map_err(|_| ApiError::not_found("The tenant is not active"))?;
    // (1) The tenant's choice, resolved at the tenant's scope.
    let view = state
        .settings()
        .tenant(tenant_id)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    if !view.get_or::<bool>(ENABLED, false) {
        return Err(refused(
            StatusCode::CONFLICT,
            IMPERSONATION_DISABLED,
            "Support sessions are not turned on for this tenant",
        ));
    }
    let modes: Vec<String> = view.get_or(ALLOWED_MODES, vec!["read-only".to_owned()]);
    // Read before the transaction opens: a second pooled connection held beside it could starve
    // the pool under load.
    let grant_held = core_authz::principal::grant_held(state.db(), tenant_id, body.target.user_id)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let mut tx = state
        .db()
        .begin_tenant(&scope, kn_db::NodeBinding::root(ROOT_LABEL))
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let answer = decide(&mut tx, body, &modes, grant_held).await;
    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    answer
}

/// The profile an `ACTIVE`, live assignment of `user` at `assignment` names, with its node.
async fn live_assignment(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    assignment: Uuid,
) -> Result<Option<(Uuid, Uuid)>, ApiError> {
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT a.org_node_id, a.profile_id FROM org_assignment a \
         WHERE a.tenant_id = $1 AND a.id = $2 AND a.user_id = $3 AND a.status = 'ACTIVE' \
           AND NOT EXISTS (SELECT 1 FROM org_node_closure c \
                           JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
                           WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id AND s.status = 'SUSPENDED')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(assignment)
    .bind(user)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    Ok(row)
}

async fn profile_holds(tx: &mut TenantTx<'_>, profile: Uuid, permission: &str) -> Result<bool, ApiError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM profile_system_permission \
         WHERE tenant_id = $1 AND profile_id = $2 AND permission_name = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(profile)
    .bind(permission)
    .fetch_one(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))
}

async fn decide(
    tx: &mut TenantTx<'_>,
    body: &Body,
    modes: &[String],
    grant_held: bool,
) -> Result<serde_json::Value, ApiError> {
    let tenant = tx.tenant();
    // (2) The actor: ACTIVE, INTERNAL, the permission at the bound assignment.
    let actor_row: Option<(String, String)> =
        sqlx::query_as("SELECT status, user_type FROM platform_user WHERE tenant_id = $1 AND id = $2")
            .bind(tenant.as_uuid())
            .bind(body.actor.user_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| ApiError::internal(&e))?;
    if !matches!(actor_row, Some((ref status, ref kind)) if status == "ACTIVE" && kind == "INTERNAL") {
        return Err(not_permitted());
    }
    let Some((actor_node, actor_profile)) = live_assignment(tx, body.actor.user_id, body.actor.assignment).await?
    else {
        return Err(not_permitted());
    };
    if actor_node != body.actor.node {
        return Err(not_permitted());
    }
    let needed = match body.mode {
        Mode::ReadOnly => IMPERSONATE_USERS,
        Mode::ReadWrite => IMPERSONATE_USERS_WRITE,
    };
    if !profile_holds(tx, actor_profile, needed).await? {
        return Err(not_permitted());
    }
    // (3) The tenant's modes.
    if !modes.iter().any(|mode| mode == body.mode.as_str()) {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            IMPERSONATION_MODE_NOT_ALLOWED,
            "This tenant does not allow that kind of support session",
        ));
    }
    // (4) The target.
    let not_found = || ApiError::not_found("No such user");
    let target_row: Option<TargetRow> = sqlx::query_as(
        "SELECT status, user_type, email, first_name, last_name FROM platform_user \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant.as_uuid())
    .bind(body.target.user_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    let Some((status, user_type, ..)) = target_row else {
        return Err(not_found());
    };
    // The assignment to bind: the requested one, else the most recently used live one.
    let chosen: Option<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT a.id, a.org_node_id, a.profile_id FROM org_assignment a \
         WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ACTIVE' \
           AND ($3::uuid IS NULL OR a.id = $3) \
           AND NOT EXISTS (SELECT 1 FROM org_node_closure c \
                           JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
                           WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id AND s.status = 'SUSPENDED') \
         ORDER BY a.last_used_at DESC NULLS LAST, a.id LIMIT 1",
    )
    .bind(tenant.as_uuid())
    .bind(body.target.user_id)
    .bind(body.target.assignment)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    let Some((assignment, node, profile)) = chosen else {
        // A live assignment is required; a named one that is not the target's is no target.
        return Err(if status == "ACTIVE" {
            not_found()
        } else {
            target_invalid()
        });
    };
    // Within the actor's reach: the target's node is the actor's node or below it. Outside reach
    // is a `404`, as any record outside reach is.
    let within: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tenant.as_uuid())
    .bind(actor_node)
    .bind(node)
    .fetch_one(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    if !within {
        return Err(not_found());
    }
    if status != "ACTIVE"
        || !matches!(user_type.as_str(), "INTERNAL" | "PORTAL")
        || body.target.user_id == body.actor.user_id
    {
        return Err(target_invalid());
    }
    if grant_held {
        return Err(target_invalid());
    }
    // No chains: nobody who could impersonate is impersonated, whichever assignment is bound.
    let holders: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM org_assignment a \
           JOIN profile_system_permission s ON s.tenant_id = a.tenant_id AND s.profile_id = a.profile_id \
           WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ACTIVE' \
             AND s.permission_name IN ('IMPERSONATE_USERS', 'IMPERSONATE_USERS_WRITE'))",
    )
    .bind(tenant.as_uuid())
    .bind(body.target.user_id)
    .fetch_one(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    if holders {
        return Err(target_invalid());
    }
    // (5) The actor's ceiling (spec p9/07 R6): the actor's profile grants, the target's is granted.
    let granter = ceiling::profile_facts(tx, actor_profile)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let target = ceiling::profile_facts(tx, profile)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let (Some(granter), Some(target)) = (granter, target) else {
        return Err(not_found());
    };
    if let Some(refusal) = ceiling::judge(&granter, &target) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            PROFILE_NOT_ASSIGNABLE,
            "The user holds more than you could grant",
        )
        .with_meta(refusal.meta()));
    }
    Ok(json!({
        "allow": true,
        "target": {
            "userId": body.target.user_id,
            "userType": user_type,
            "orgNode": node,
            "assignment": assignment,
            "profileId": profile,
            "profileName": target.name,
        },
        "mode": body.mode.as_str(),
    }))
}

/// The target's `status, user_type, email, first_name, last_name`.
type TargetRow = (String, String, Option<String>, Option<String>, Option<String>);
