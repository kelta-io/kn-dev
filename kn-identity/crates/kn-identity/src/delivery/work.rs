//! Read-only secret-free canonical work progress. A collection admission is consumed only by
//! the malformed-ID404 path; valid reads require exact work UUID authority and final protection.
use super::{fence, store};
use crate::core_client::security::{self, Action, AdmissionRequest, CallerAdmission, Resource};
use crate::web::{self, Identity, TenantCtx};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse as _, Response},
};
use kn_jsonapi::{ErrorObject, Resource as ApiResource, Source};
use kn_service::RequestId;
use tokio::time::Instant;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Unauthorized,
    Forbidden,
    NotFound,
    Unavailable,
}
impl Failure {
    fn object(self) -> ErrorObject {
        let (status, code, detail) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Authentication required"),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "Current caller cannot read this work",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "NOT_FOUND", "Work not found"),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_UNAVAILABLE",
                "The service is unavailable",
            ),
        };
        ErrorObject::new(status, code, detail)
    }
}
impl From<security::Error> for Failure {
    fn from(value: security::Error) -> Self {
        match value {
            security::Error::Unauthorized => Self::Unauthorized,
            security::Error::Forbidden => Self::Forbidden,
            security::Error::NotFound => Self::NotFound,
            security::Error::Unavailable => Self::Unavailable,
        }
    }
}
fn identifier(raw: &str) -> Option<Uuid> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == raw)
}
#[allow(clippy::result_large_err)]
fn tenant(query: Option<&str>, default: Uuid) -> Result<Uuid, ErrorObject> {
    let mut tenant = None;
    for (key, value) in form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let invalid = || {
            ErrorObject::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", "Invalid target tenant query")
                .with_source(Source::Parameter(key.to_string()))
        };
        if key != "tenantId" || tenant.is_some() {
            return Err(invalid());
        }
        tenant = Some(
            Uuid::parse_str(&value)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(invalid)?,
        );
    }
    Ok(tenant.unwrap_or(default))
}
async fn fresh_admission(
    tx: &mut kn_db::TenantTx<'_>,
    admission: &CallerAdmission,
    tenant: Uuid,
    resource: Resource,
) -> Result<(), Failure> {
    let anchor = Instant::now();
    let now = crate::store::sql::fresh_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if !admission.current(Action::ViewDeliveryWork, tenant, resource, now) {
        return Err(Failure::Unavailable);
    }
    admission
        .bind_deadline(tx, now, anchor)
        .map_err(|_| Failure::Unavailable)
}
fn resource(work: &store::Work, delivery: Option<store::DeliveryProjection>) -> Result<ApiResource, Failure> {
    use store::Decision;
    let mut result = ApiResource::new("user-delivery-work", work.id.to_string())
        .attribute("tenantId", work.tenant.to_string())
        .attribute("userId", work.user.to_string())
        .attribute("expectedGeneration", work.expected.as_str())
        .attribute("revision", work.revision)
        .attribute("decision", work.decision.as_str());
    if work.decision != Decision::Pending {
        result = result.attribute(
            "decidedGeneration",
            work.decided.as_ref().map(security::Generation::as_str),
        );
    }
    if let Some(reason) = work.reason {
        result = result.attribute("reason", reason.as_str());
    }
    match (work.intent, delivery) {
        (Some(id), Some(delivery)) => {
            result = result
                .attribute("intentId", id.to_string())
                .attribute("deliveryState", delivery.state.as_str());
            if let Some(message) = delivery.message {
                result = result.attribute("messageId", message.to_string());
            }
        }
        (None, None) => {}
        _ => return Err(Failure::Unavailable),
    }
    if let Some(policy) = &work.policy {
        let origin = match security::Origin::parse(&work.origin) {
            Some(origin @ (security::Origin::RuntimeUser | security::Origin::RuntimeFirstAdmin)) => origin,
            _ => return Err(Failure::Unavailable),
        };
        let value = policy
            .get("value")
            .and_then(serde_json::Value::as_bool)
            .ok_or(Failure::Unavailable)?;
        if (work.decision == Decision::SuppressedAutoDisabled && value)
            || (work.decision == Decision::IntentCommitted && !value)
        {
            return Err(Failure::Unavailable);
        }
        if let Some(evidence) = security::render_automatic_evidence(policy, origin).map_err(|_| Failure::Unavailable)? {
            result = result.attribute("autoInviteSetting", evidence);
        }
    } else if work.decision == Decision::SuppressedAutoDisabled
        // Kn-dev spec p9/07 R22: a node invitation's intent is committed without P.
        || (work.decision == Decision::IntentCommitted
            && security::Origin::parse(&work.origin) != Some(security::Origin::NodeInvitation))
    {
        return Err(Failure::Unavailable);
    }
    Ok(result)
}
/// The permission a delivery-work read needs on a delegated request's two sides (kn-protocol
/// `identity/admin.yaml` `getUserDeliveryWork`'s gate).
const MANAGE_USERS: &str = "MANAGE_USERS";

/// A delegated read's two-sided check (kn-dev spec p8/06 R5(b), R5(c)), before core's admission:
/// the URL's tenant only, and `MANAGE_USERS` on the via-keyed principal with a read's intent (the
/// install's read-only grant included). Core's admission then decides the caller's own side as for
/// a session; a delegated request is never a platform admin.
async fn delegated_check(state: &Identity, ctx: &TenantCtx, tenant: Uuid) -> Result<(), Failure> {
    let user = ctx.assertion.subject.ok_or(Failure::Unauthorized)?;
    if tenant != ctx.id() {
        return Err(Failure::Forbidden);
    }
    let authority = match crate::authority::read(state.core.as_ref(), &ctx.assertion, ctx.id(), user).await {
        Ok(authority) => authority,
        Err(crate::core_client::CoreError::NotFound) => return Err(Failure::Forbidden),
        Err(crate::core_client::CoreError::Unavailable(_)) => return Err(Failure::Unavailable),
    };
    if authority.principal.tenant_id != ctx.id()
        || authority.principal.user_id != user
        || !authority.holds(MANAGE_USERS, crate::authority::Intent::Read)
    {
        return Err(Failure::Forbidden);
    }
    Ok(())
}

/// The user of the visible work `id`, for core's judgement of a binding below the root.
async fn work_user(
    state: &Identity,
    tenant: Uuid,
    id: Uuid,
    retention: std::time::Duration,
    deadline: Instant,
) -> Result<Option<Uuid>, Failure> {
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|_| Failure::Unavailable)?;
    let scope = crate::store::scope(tenant_id);
    let mut tx = tokio::time::timeout_at(
        deadline,
        state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/work")),
    )
    .await
    .map_err(|_| Failure::Unavailable)?
    .map_err(|_| Failure::Unavailable)?;
    let work = store::visible_work(&mut tx, id, retention)
        .await
        .map_err(|_| Failure::Unavailable)?;
    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
    Ok(work.map(|w| w.user))
}

async fn read(state: &Identity, ctx: &TenantCtx, tenant: Uuid, id: Option<Uuid>) -> Result<ApiResource, Failure> {
    let controls = state.settings.platform().delivery();
    let deadline = Instant::now() + controls.decision_deadline;
    let delegated = crate::authority::is_delegated(&ctx.assertion);
    // Kn-dev spec p9/07 R24: a binding below the root is judged by the work's user, read first
    // (no lock; the work is checked again below). An unknown work names none, and core answers
    // as for an unknown user.
    let work_user = match id {
        Some(work_id) if !delegated && !AdmissionRequest::root_binding(ctx) => {
            work_user(state, tenant, work_id, controls.work_retention, deadline).await?
        }
        _ => None,
    };
    let resource_id = match id {
        Some(work_id) => Resource::DeliveryWork {
            work_id,
            user_id: work_user,
        },
        None => Resource::DeliveryWorkCollection {},
    };
    let request = if delegated {
        delegated_check(state, ctx, tenant).await?;
        AdmissionRequest::for_delegated_read(ctx, Action::ViewDeliveryWork, tenant, resource_id)?
    } else {
        AdmissionRequest::for_context(ctx, Action::ViewDeliveryWork, tenant, resource_id)?
    };
    let admission = state.core.security_admit(request, deadline).await?;
    // A delegated request is never a platform admin (kn-dev spec p5/01 C11).
    let platform_admin = !delegated && admission.platform_admin();
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|_| Failure::Unavailable)?;
    let scope = crate::store::scope(tenant_id);
    let mut tx = tokio::time::timeout_at(
        deadline,
        state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/work")),
    )
    .await
    .map_err(|_| Failure::Unavailable)?
    .map_err(|_| Failure::Unavailable)?;
    tx.bound_security_deadline(deadline).map_err(|_| Failure::Unavailable)?;
    fresh_admission(&mut tx, &admission, tenant, resource_id).await?;
    let Some(id) = id else {
        // Collection A is used for no target/work lookup, no UUID coercion and no data result.
        tx.rollback().await.map_err(|_| Failure::Unavailable)?;
        return Err(Failure::NotFound);
    };
    let initial = store::visible_work(&mut tx, id, controls.work_retention)
        .await
        .map_err(|_| Failure::Unavailable)?
        .ok_or(Failure::NotFound)?;
    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
    // The work core judged is the work served (R24).
    if work_user.is_some_and(|user| user != initial.user) {
        return Err(Failure::NotFound);
    }
    if initial.protected && !platform_admin {
        return Err(Failure::Forbidden);
    }
    loop {
        if Instant::now() >= deadline {
            return Err(Failure::Unavailable);
        }
        let observed = match state.core.security_subject(tenant, initial.user, deadline).await {
            Ok(fact) => Some(fact),
            Err(security::Error::NotFound) => None,
            Err(error) => return Err(error.into()),
        };
        let mut tx = tokio::time::timeout_at(
            deadline,
            state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/work")),
        )
        .await
        .map_err(|_| Failure::Unavailable)?
        .map_err(|_| Failure::Unavailable)?;
        let lock = fence::lock(&mut tx, initial.user, deadline)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let protected = if let Some(observed) = observed {
            match fence::target(&mut tx, &lock, &observed, deadline).await {
                Ok(Some(current)) => {
                    admission
                        .bind_deadline(&mut tx, current.now, current.clock_started)
                        .map_err(|_| Failure::Unavailable)?;
                    current.protected
                }
                Ok(None) => false,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                    continue;
                }
                Err(fence::Error::Unavailable) => return Err(Failure::Unavailable),
            }
        } else {
            if core_identity_data::security::target(&mut tx, initial.user)
                .await
                .map_err(|_| Failure::Unavailable)?
                .is_some()
            {
                tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                continue;
            }
            false
        };
        fresh_admission(&mut tx, &admission, tenant, resource_id).await?;
        let current = store::visible_work(&mut tx, id, controls.work_retention)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::NotFound)?;
        if current.user != initial.user {
            return Err(Failure::Unavailable);
        }
        if (current.protected || protected) && !platform_admin {
            return Err(Failure::Forbidden);
        }
        let delivery = store::delivery_projection(&mut tx, &current)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let result = resource(&current, delivery)?;
        // No work/intent/receipt is created, repaired, dispatched or acknowledged by GET.
        tx.rollback().await.map_err(|_| Failure::Unavailable)?;
        return Ok(result);
    }
}
/// The work's read URL under the issuer path (spec p2/40 rule 4): another tenant's work keeps
/// its `tenantId`. `operation` is the canonical lowercase id [`read`] found.
fn self_link(ctx: &TenantCtx, target: Uuid, operation: &str) -> String {
    let path = ctx.path(&format!("/user-delivery-work/{operation}"));
    if target == ctx.id() {
        path
    } else {
        format!("{path}?tenantId={target}")
    }
}
/// Authenticated progress GET with optional explicit target tenant: an OIDC session, or a
/// delegated read of the URL's tenant decided two-sided (kn-dev spec p8/06 R5(c)). It never mints
/// work or loads sealed bytes, and malformed IDs disclose no existence before coarse A.
pub async fn get(
    State(state): State<web::AppState>,
    Path((slug, operation)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    let ctx = match web::resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(error) => return error.into_response(),
    };
    let result = async {
        if ctx.assertion.subject.is_none() {
            return Err(Failure::Unauthorized.object());
        }
        // A signed-in session, or a delegated read decided two-sided (kn-dev spec p8/06 R5(c)).
        if ctx.assertion.amr != Some(kn_service::assertion::Amr::Oidc)
            && !crate::authority::is_delegated(&ctx.assertion)
        {
            return Err(Failure::Forbidden.object());
        }
        let target = tenant(uri.query(), ctx.id())?;
        let resource = read(&state, &ctx, target, identifier(&operation))
            .await
            .map_err(Failure::object)?;
        Ok(resource.self_link(self_link(&ctx, target, &operation)))
    }
    .await;
    let mut response = match result {
        Err(error) => web::api_error(&request_id, uri.path(), error),
        Ok(resource) => {
            let mut response = web::api_created(&request_id, uri.path(), resource);
            if response.status() == StatusCode::CREATED {
                *response.status_mut() = StatusCode::OK;
            }
            response
        }
    };
    crate::pages::security_headers(response.headers_mut());
    web::cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn malformed_operation_ids_are_not_coerced_and_query_scope_is_closed() {
        let id = Uuid::from_u128(10);
        assert_eq!(identifier(&id.to_string()), Some(id));
        for raw in [
            "bad",
            "00000000-0000-0000-0000-000000000000",
            "00000000-0000-0000-0000-00000000000A",
        ] {
            assert_eq!(identifier(raw), None);
        }
        assert_eq!(tenant(None, id).unwrap(), id);
        for query in [
            "tenantId=bad",
            "tenantId=00000000-0000-0000-0000-000000000000",
            "other=x",
            "tenantId=x&tenantId=y",
        ] {
            assert!(tenant(Some(query), id).is_err());
        }
    }
}
