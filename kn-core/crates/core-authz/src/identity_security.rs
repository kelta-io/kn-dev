//! Strict P2/17 internal admission and subject observations. One guarded connection per
//! request; raw principal DTO defaults cannot enter this boundary.
use crate::{
    error::{ApiError, json as answer},
    internal::{InternalState, check},
};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use core_identity_data::security::{self, TargetProjection};
use kn_db::{PlatformTx, TenantId};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Actor {
    tenant_id: Uuid,
    user_id: Uuid,
    credential_kind: Credential,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Credential {
    #[serde(rename = "OIDC")]
    Oidc,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Action {
    InviteFirstPassword,
    AdminReset,
    ClaimFirstPassword,
    ViewDeliveryWork,
    /// Clear a lockout (kn-dev spec p5/04 C10): spec p2/17 R1's admission, on a user.
    AccountUnlock,
    /// Mail a verification link (kn-dev spec p5/03 C11): the caller for itself, or p2/17 R1's
    /// admission for another user of the caller's tenant; another tenant never.
    EmailVerification,
    /// Reset a user's second factor (kn-dev spec p5/05 C11): the same admission, on a user.
    MfaReset,
    /// List or end another user's device sessions, or sign them out everywhere (kn-dev spec
    /// p8/03 R21–R23): the same admission, on a user.
    DeviceSessions,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
enum Resource {
    User {
        #[serde(rename = "userId")]
        user_id: Uuid,
    },
    DeliveryWork {
        #[serde(rename = "workId")]
        work_id: Uuid,
    },
    DeliveryWorkCollection {},
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    tenant_id: Uuid,
    resource: Resource,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdmissionRequest {
    schema_version: u8,
    request_id: Uuid,
    actor: Actor,
    action: Action,
    target: Target,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubjectRequest {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
}
pub(crate) fn tenant(id: Uuid) -> Result<TenantId, ApiError> {
    TenantId::from_uuid(id).map_err(|_| ApiError::invalid("Invalid tenant identity"))
}
pub(crate) fn parse<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, ApiError> {
    if bytes.len() > 4096 {
        return Err(ApiError::invalid("Identity observation request is too large"));
    }
    serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("Invalid identity observation request"))
}
pub(crate) fn valid(version: u8, ids: &[Uuid]) -> Result<(), ApiError> {
    if version != 1 || ids.iter().any(Uuid::is_nil) {
        return Err(ApiError::invalid("Invalid identity observation version or identity"));
    }
    Ok(())
}
pub(crate) async fn live(tx: &mut PlatformTx<'_>, tenant: TenantId) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM tenant WHERE id=$1 AND status='ACTIVE')")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await?,
    )
}
async fn grant(tx: &mut PlatformTx<'_>, tenant: TenantId, user: Uuid) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=$1 AND grantee_user_id=$2 AND revoked_at IS NULL)")
      .bind(tenant.as_uuid()).bind(user).fetch_one(tx.conn()).await?)
}
pub(crate) async fn times(tx: &mut PlatformTx<'_>) -> Result<(String, String), ApiError> {
    // Explicit database clock, not transaction-start now() and not a service wall clock.
    let micros: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp())*1000000)::bigint")
        .fetch_one(tx.conn())
        .await?;
    let start = jiff::Timestamp::from_microsecond(micros).map_err(|_| ApiError::busy(&"database clock unavailable"))?;
    let end = start
        .checked_add(jiff::SignedDuration::from_secs(30))
        .map_err(|_| ApiError::busy(&"database clock unavailable"))?;
    Ok((start.to_string(), end.to_string()))
}
pub(crate) fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    response
}
/// Every observation response, including auth/parser/currentness failures, is uncacheable.
pub(crate) fn uncached<H, T, S>(handler: H) -> impl axum::handler::Handler<T, S>
where
    H: axum::handler::Handler<T, S>,
    T: 'static,
    S: Clone + Send + Sync + 'static,
{
    handler.layer(axum::middleware::map_response(|response: Response| async move {
        no_store(response)
    }))
}

fn eligible(p: &TargetProjection) -> bool {
    p.tenant_active && p.status == "ACTIVE" && p.user_type == "INTERNAL"
}

pub(crate) async fn admit(
    State(state): State<InternalState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let r: AdmissionRequest = parse(&bytes)?;
    valid(
        r.schema_version,
        &[r.request_id, r.actor.tenant_id, r.actor.user_id, r.target.tenant_id],
    )?;
    let resource_id = match &r.target.resource {
        Resource::User { user_id } if r.action != Action::ViewDeliveryWork => Some(*user_id),
        Resource::DeliveryWork { work_id } if r.action == Action::ViewDeliveryWork => Some(*work_id),
        Resource::DeliveryWorkCollection {} if r.action == Action::ViewDeliveryWork => None,
        _ => return Err(ApiError::invalid("Action and resource do not match")),
    };
    if let Some(id) = resource_id {
        valid(1, &[id])?;
    }
    let caller_tenant = tenant(r.actor.tenant_id)?;
    let target_tenant = tenant(r.target.tenant_id)?;
    let authorization = state
        .authorization
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
    // A replica still installing the caller tenant's newest bundle answers 503 for a moment after
    // a config change (spec p2/14 → the convergence window). The attempt only reads, so it runs
    // again, its evidence read afresh, within `api.authz-refresh-wait-ms`.
    let once = || admit_once(&state, &r, authorization, caller_tenant, target_tenant);
    match &state.settings {
        Some(settings) => crate::collections::converging(settings, once).await,
        None => once().await,
    }
}

/// One read-only attempt of [`admit`].
async fn admit_once(
    state: &InternalState,
    r: &AdmissionRequest,
    authorization: &crate::runtime::TenantAuthorization,
    caller_tenant: TenantId,
    target_tenant: TenantId,
) -> Result<Response, ApiError> {
    let mut tx = state.db.begin_platform_read("identity-security-admission").await?;
    let mut footprint = vec![caller_tenant, target_tenant];
    footprint.sort_by_key(|t| t.as_uuid());
    footprint.dedup();
    for t in footprint {
        tx.security_metadata_shared(t).await?;
    }
    if !live(&mut tx, caller_tenant).await? {
        return Err(ApiError::unauthorized());
    }
    let caller = security::target_in_platform(&mut tx, caller_tenant, r.actor.user_id)
        .await
        .map_err(|_| ApiError::busy(&"identity caller generation unavailable"))?
        .ok_or_else(ApiError::unauthorized)?;
    if !eligible(&caller) {
        return Err(ApiError::unauthorized());
    }
    let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id=$1")
        .bind(caller_tenant.as_uuid())
        .fetch_one(tx.conn())
        .await
        .map_err(|_| ApiError::busy(&"authorization head unavailable"))?;
    let (stamp, manage_users, api_access) = authorization
        .identity_admission(
            caller_tenant,
            caller
                .profile_id
                .ok_or_else(|| ApiError::busy(&"caller profile unavailable"))?,
        )
        .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
    if i64::try_from(stamp.generation.value()).ok() != Some(head) {
        return Err(ApiError::busy(&"authorization revision is not current"));
    }
    let platform_admin = grant(&mut tx, caller_tenant, r.actor.user_id).await?;
    // kn-dev spec p5/03 C11: a user may ask for its own verification mail; another tenant's
    // user is never a verification target, a platform admin's caller included.
    let own = r.action == Action::EmailVerification
        && caller_tenant == target_tenant
        && matches!(r.target.resource, Resource::User { user_id } if user_id == r.actor.user_id);
    if r.action == Action::EmailVerification && caller_tenant != target_tenant {
        return Err(ApiError::forbidden("Another tenant's user cannot be asked for"));
    }
    if !api_access || (!own && !platform_admin && (caller_tenant != target_tenant || !manage_users)) {
        return Err(ApiError::forbidden("MANAGE_USERS or platform administration required"));
    }
    let (admitted_at, expires_at) = times(&mut tx).await?;
    let input_hash = stamp
        .input_hash
        .0
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let response = json!({"schemaVersion":1,"requestId":r.request_id,"actor":r.actor,"action":r.action,"target":r.target,
      "admissionId":Uuid::now_v7(),"admittedAt":admitted_at,"expiresAt":expires_at,
      "caller":{"tenantActive":true,"userActiveInternal":true,"profileId":caller.profile_id,
        "manageUsers":manage_users,"platformAdmin":platform_admin,"coordination":caller.coordination,
        "authorization":{"revision":head.to_string(),"inputHash":input_hash}}});
    tx.commit().await?;
    Ok(no_store(answer(StatusCode::OK, response)))
}

pub(crate) async fn subject(
    State(state): State<InternalState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let r: SubjectRequest = parse(&bytes)?;
    valid(r.schema_version, &[r.request_id, r.tenant_id, r.user_id])?;
    let tenant = tenant(r.tenant_id)?;
    let mut tx = state.db.begin_platform_read("identity-security-subject").await?;
    tx.security_metadata_shared(tenant).await?;
    let p = security::target_in_platform(&mut tx, tenant, r.user_id)
        .await
        .map_err(|_| ApiError::busy(&"identity subject generation unavailable"))?
        .ok_or_else(|| ApiError::not_found("Identity subject not found"))?;
    // Facts are not issuance authority. B checks current tenant/user eligibility after
    // acquiring its own metadata/user locks; cleanup also needs facts for inactive targets.
    let platform_admin = grant(&mut tx, tenant, r.user_id).await?;
    let (observed_at, expires_at) = times(&mut tx).await?;
    let response = json!({"schemaVersion":1,"requestId":r.request_id,"tenantId":r.tenant_id,"userId":r.user_id,
      "coordination":p.coordination,"subjectGeneration":p.subject_generation,"platformAdmin":platform_admin,
      "observedAt":observed_at,"expiresAt":expires_at});
    tx.commit().await?;
    Ok(no_store(answer(StatusCode::OK, response)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_request_does_not_default_missing_protection_or_provenance() {
        let t = Uuid::now_v7();
        let u = Uuid::now_v7();
        let mut v = json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"actor":{"tenantId":t,"userId":u,"credentialKind":"OIDC"},"action":"ADMIN_RESET","target":{"tenantId":t,"resource":{"kind":"USER","userId":u}}});
        assert!(serde_json::from_value::<AdmissionRequest>(v.clone()).is_ok());
        v["actor"]["credentialKind"] = json!("PAT");
        assert!(serde_json::from_value::<AdmissionRequest>(v.clone()).is_err());
        v["actor"].as_object_mut().unwrap().remove("credentialKind");
        assert!(serde_json::from_value::<AdmissionRequest>(v).is_err());
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreationReceiptRequest {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    operation_id: Uuid,
}
/// Authoritative immutable causal proof; a NATS body/header cannot establish a producer.
pub(crate) async fn creation_receipt(
    State(state): State<InternalState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let r: CreationReceiptRequest = parse(&bytes)?;
    valid(
        r.schema_version,
        &[r.request_id, r.tenant_id, r.user_id, r.operation_id],
    )?;
    let mut tx = state.db.begin_platform_read("identity-creation-receipt").await?;
    let row:Option<(String,String,String)>=sqlx::query_as("SELECT subject_generation,origin,initiator::text FROM identity_creation_receipt WHERE tenant_id=$1 AND user_id=$2 AND id=$3")
  .bind(r.tenant_id).bind(r.user_id).bind(r.operation_id).fetch_optional(tx.conn()).await?;
    let Some((subject_generation, origin, initiator)) = row else {
        return Err(ApiError::not_found("Creation receipt not found"));
    };
    let initiator: core_events::invitations::Initiator =
        serde_json::from_str(&initiator).map_err(|_| ApiError::busy(&"creation provenance unavailable"))?;
    let initiator_valid = match &initiator {
        core_events::invitations::Initiator::Oidc { tenant_id, user_id }
        | core_events::invitations::Initiator::Pat { tenant_id, user_id } => !tenant_id.is_nil() && !user_id.is_nil(),
    };
    if !initiator_valid
        || !security::generation_matches(&subject_generation, r.tenant_id, r.user_id)
        || !matches!(origin.as_str(), "RUNTIME_USER" | "RUNTIME_FIRST_ADMIN")
    {
        return Err(ApiError::busy(&"creation provenance unavailable"));
    }
    let (observed_at, expires_at) = times(&mut tx).await?;
    tx.commit().await?;
    Ok(no_store(answer(
        StatusCode::OK,
        json!({"schemaVersion":1,"requestId":r.request_id,"tenantId":r.tenant_id,"userId":r.user_id,"operationId":r.operation_id,"subjectGeneration":subject_generation,"origin":origin,"initiator":initiator,"observedAt":observed_at,"expiresAt":expires_at}),
    )))
}
