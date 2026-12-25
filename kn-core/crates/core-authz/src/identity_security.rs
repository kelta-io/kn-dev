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
    /// The assignment the caller's credential is bound to (kn-dev spec p9/07 R24): its profile and
    /// node decide, never `platform_user.profile_id` (R2).
    org_assignment_id: Uuid,
    credential_kind: Credential,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Credential {
    #[serde(rename = "OIDC")]
    Oidc,
    /// A personal access token, bound to an assignment like a session (kn-dev spec p9/02 R24).
    #[serde(rename = "PAT")]
    Pat,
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
    /// List or unlink another user's federated identities (kn-dev spec p9/07 R24).
    FederatedIdentity,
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
        /// The work's user (kn-dev spec p9/07 R24): a non-root binding is judged by it.
        #[serde(rename = "userId", default, skip_serializing_if = "Option::is_none")]
        user_id: Option<Uuid>,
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
        &[
            r.request_id,
            r.actor.tenant_id,
            r.actor.user_id,
            r.actor.org_assignment_id,
            r.target.tenant_id,
        ],
    )?;
    let resource_id = match &r.target.resource {
        Resource::User { user_id } if r.action != Action::ViewDeliveryWork => Some(*user_id),
        Resource::DeliveryWork { work_id, user_id } if r.action == Action::ViewDeliveryWork => {
            if let Some(user) = user_id {
                valid(1, &[*user])?;
            }
            Some(*work_id)
        }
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
    // Kn-dev spec p9/07 R2, R24: the bound assignment, live and the actor's own, decides.
    let (node, profile) = bound(&mut tx, caller_tenant, r.actor.user_id, r.actor.org_assignment_id)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let root = node == caller_tenant.as_uuid();
    let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id=$1")
        .bind(caller_tenant.as_uuid())
        .fetch_one(tx.conn())
        .await
        .map_err(|_| ApiError::busy(&"authorization head unavailable"))?;
    // Close a known stale replica before retrying this read-only admission. A matching lifecycle
    // publication can still complete, and the new read will take its own database evidence.
    if !authorization.require_committed_generation(caller_tenant, head) {
        return Err(ApiError::busy(&"authorization revision is not current"));
    }
    let (stamp, manage_users, api_access) = authorization
        .identity_admission(caller_tenant, profile)
        .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
    if i64::try_from(stamp.generation.value()).ok() != Some(head) {
        return Err(ApiError::busy(&"authorization revision is not current"));
    }
    // A platform-admin grant counts only at the root binding (kn-dev spec p9/02 R26).
    let platform_admin = root && grant(&mut tx, caller_tenant, r.actor.user_id).await?;
    let target_user = match r.target.resource {
        Resource::User { user_id } => Some(user_id),
        Resource::DeliveryWork { user_id, .. } => user_id,
        Resource::DeliveryWorkCollection {} => None,
    };
    let same_tenant = caller_tenant == target_tenant;
    // R18, asked only of a non-root binding that may administer here. The admission's transaction
    // is read only (`begin_platform_read`), so ownership is read in one statement without R18's
    // `FOR UPDATE`: the command that acts on the admission re-reads its target under its own lock.
    let owned = match target_user {
        Some(target) if !root && api_access && manage_users && same_tenant && target != r.actor.user_id => {
            ownership(&mut tx, caller_tenant, node, target)
                .await?
                .is_some_and(crate::node_admin::Ownership::owned)
        }
        _ => false,
    };
    let facts = Facts {
        action: r.action,
        own: same_tenant && target_user == Some(r.actor.user_id),
        root,
        same_tenant,
        api_access,
        manage_users,
        platform_admin,
        owned,
    };
    match decide(&facts) {
        Decision::Admit => {}
        Decision::Forbidden(detail) => return Err(ApiError::forbidden(detail)),
        Decision::NotFound => return Err(ApiError::not_found("Identity target not found")),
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
      "caller":{"tenantActive":true,"userActiveInternal":true,"profileId":profile,
        "manageUsers":manage_users,"platformAdmin":platform_admin,"coordination":caller.coordination,
        "authorization":{"revision":head.to_string(),"inputHash":input_hash}}});
    tx.commit().await?;
    Ok(no_store(answer(StatusCode::OK, response)))
}

/// The live assignment `assignment` of `user` in `tenant`: its node and profile. `None` for an
/// assignment that is not the user's, not `ACTIVE`, or under a suspended node.
const BOUND: &str = "SELECT a.org_node_id, a.profile_id FROM org_assignment a \
     WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.id = $3 AND a.status = 'ACTIVE' \
     AND NOT EXISTS (SELECT 1 FROM org_node_closure c JOIN org_node s ON s.tenant_id = c.tenant_id \
       AND s.id = c.ancestor_id WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id \
       AND s.status = 'SUSPENDED')";

async fn bound(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    user: Uuid,
    assignment: Uuid,
) -> Result<Option<(Uuid, Uuid)>, ApiError> {
    Ok(sqlx::query_as(BOUND)
        .bind(tenant.as_uuid())
        .bind(user)
        .bind(assignment)
        .fetch_optional(tx.conn())
        .await?)
}

/// R18's facts of `user` for a binding at `node`, in one statement (no out-of-reach row is
/// needed: `platform_user.assignment_count` is kept by a trigger on every writer).
const OWNERSHIP: &str = "SELECT u.assignment_count, \
     (SELECT count(*) FROM org_assignment a JOIN org_node_closure c ON c.tenant_id = a.tenant_id \
       AND c.descendant_id = a.org_node_id AND c.ancestor_id = $3 AND c.depth > 0 \
       WHERE a.tenant_id = $1 AND a.user_id = $2), \
     u.user_type, \
     EXISTS (SELECT 1 FROM platform_admin WHERE grantee_tenant_id = $1 AND grantee_user_id = $2 \
       AND revoked_at IS NULL) \
     FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2";

async fn ownership(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    node: Uuid,
    user: Uuid,
) -> Result<Option<crate::node_admin::Ownership>, ApiError> {
    let row: Option<(i32, i64, String, bool)> = sqlx::query_as(OWNERSHIP)
        .bind(tenant.as_uuid())
        .bind(user)
        .bind(node)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(
        |(assignments, below, user_type, platform_admin)| crate::node_admin::Ownership {
            assignments: i64::from(assignments),
            below,
            service: user_type == "SERVICE",
            platform_admin,
        },
    ))
}

/// What R24's decision reads, every fact taken in the admission's one transaction.
#[derive(Clone, Copy, Debug)]
struct Facts {
    action: Action,
    /// The target is the actor itself, in its own tenant.
    own: bool,
    /// The credential is bound at the tenant's root.
    root: bool,
    same_tenant: bool,
    api_access: bool,
    /// `MANAGE_USERS` on the bound profile.
    manage_users: bool,
    /// A platform-admin grant, counted at the root binding only.
    platform_admin: bool,
    /// R18: a non-root binding owns the target user.
    owned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Admit,
    Forbidden(&'static str),
    NotFound,
}

/// Kn-dev spec p9/07 R24, in order: the own branch, a root binding as before, a non-root binding
/// without `MANAGE_USERS` `403`, then a non-root binding only on a user it owns and never
/// `CLAIM_FIRST_PASSWORD`; any other target is `404`, as a missing one.
fn decide(f: &Facts) -> Decision {
    // Kn-dev spec p5/03 C11: another tenant's user is never a verification target.
    if f.action == Action::EmailVerification && !f.same_tenant {
        return Decision::Forbidden("Another tenant's user cannot be asked for");
    }
    if !f.api_access {
        return Decision::Forbidden("MANAGE_USERS or platform administration required");
    }
    // (1) the own branch: the caller's own verification mail and its own sessions.
    if f.own && matches!(f.action, Action::EmailVerification | Action::DeviceSessions) {
        return Decision::Admit;
    }
    // (2) a root binding, as before.
    if f.root {
        return if f.platform_admin || (f.same_tenant && f.manage_users) {
            Decision::Admit
        } else {
            Decision::Forbidden("MANAGE_USERS or platform administration required")
        };
    }
    // (3) below the root, the bound profile's MANAGE_USERS.
    if !f.manage_users {
        return Decision::Forbidden("MANAGE_USERS required");
    }
    // (4) only an owned user, and never a claim link (R26).
    if f.same_tenant && f.owned && f.action != Action::ClaimFirstPassword {
        Decision::Admit
    } else {
        Decision::NotFound
    }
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

    fn request() -> serde_json::Value {
        let t = Uuid::now_v7();
        let u = Uuid::now_v7();
        json!({"schemaVersion":1,"requestId":Uuid::now_v7(),
          "actor":{"tenantId":t,"userId":u,"orgAssignmentId":Uuid::now_v7(),"credentialKind":"OIDC"},
          "action":"ADMIN_RESET","target":{"tenantId":t,"resource":{"kind":"USER","userId":u}}})
    }

    #[test]
    fn closed_request_does_not_default_missing_protection_or_provenance() {
        let mut v = request();
        assert!(serde_json::from_value::<AdmissionRequest>(v.clone()).is_ok());
        v["actor"]["credentialKind"] = json!("SERVICE");
        assert!(serde_json::from_value::<AdmissionRequest>(v.clone()).is_err());
        v["actor"].as_object_mut().unwrap().remove("credentialKind");
        assert!(serde_json::from_value::<AdmissionRequest>(v).is_err());
        let mut v = request();
        v["actor"].as_object_mut().unwrap().remove("orgAssignmentId");
        assert!(
            serde_json::from_value::<AdmissionRequest>(v).is_err(),
            "R24: the binding is required"
        );
    }

    /// Kn-dev spec p9/07 R24: a PAT is judged by its binding like a session; the new action and
    /// the work's user parse; the user is echoed exactly as sent.
    #[test]
    fn pat_is_judged_by_its_binding() {
        let mut v = request();
        v["actor"]["credentialKind"] = json!("PAT");
        v["action"] = json!("FEDERATED_IDENTITY");
        let parsed = serde_json::from_value::<AdmissionRequest>(v).unwrap();
        assert!(matches!(parsed.actor.credential_kind, Credential::Pat));
        assert_eq!(parsed.action, Action::FederatedIdentity);
        let mut v = request();
        let user = Uuid::now_v7();
        v["action"] = json!("VIEW_DELIVERY_WORK");
        v["target"]["resource"] = json!({"kind":"DELIVERY_WORK","workId":Uuid::now_v7(),"userId":user});
        let parsed = serde_json::from_value::<AdmissionRequest>(v.clone()).unwrap();
        assert!(matches!(parsed.target.resource, Resource::DeliveryWork { user_id: Some(u), .. } if u == user));
        assert_eq!(serde_json::to_value(&parsed.target).unwrap(), v["target"]);
        v["target"]["resource"].as_object_mut().unwrap().remove("userId");
        let parsed = serde_json::from_value::<AdmissionRequest>(v.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&parsed.target).unwrap(),
            v["target"],
            "no userId is echoed"
        );
    }

    fn facts(action: Action) -> Facts {
        Facts {
            action,
            own: false,
            root: false,
            same_tenant: true,
            api_access: true,
            manage_users: true,
            platform_admin: false,
            owned: true,
        }
    }

    /// (1): the caller's own verification and sessions pass at every binding, without
    /// `MANAGE_USERS`; its other own actions are judged as any target.
    #[test]
    fn own_branch_first() {
        for action in [Action::EmailVerification, Action::DeviceSessions] {
            let f = Facts {
                own: true,
                manage_users: false,
                owned: false,
                ..facts(action)
            };
            assert_eq!(decide(&f), Decision::Admit, "{action:?} below");
            assert_eq!(decide(&Facts { root: true, ..f }), Decision::Admit, "{action:?} root");
        }
        let f = Facts {
            own: true,
            owned: false,
            ..facts(Action::AdminReset)
        };
        assert_eq!(decide(&f), Decision::NotFound, "a node admin never resets itself");
    }

    /// (2): a root binding as before: `MANAGE_USERS` in its tenant, a platform admin anywhere.
    #[test]
    fn judges_the_bound_assignment() {
        let root = Facts {
            root: true,
            owned: false,
            ..facts(Action::AdminReset)
        };
        assert_eq!(decide(&root), Decision::Admit);
        assert!(matches!(
            decide(&Facts {
                manage_users: false,
                ..root
            }),
            Decision::Forbidden(_)
        ));
        assert!(matches!(
            decide(&Facts {
                same_tenant: false,
                ..root
            }),
            Decision::Forbidden(_)
        ));
        assert_eq!(
            decide(&Facts {
                same_tenant: false,
                manage_users: false,
                platform_admin: true,
                ..root
            }),
            Decision::Admit
        );
        assert!(matches!(
            decide(&Facts {
                api_access: false,
                ..root
            }),
            Decision::Forbidden(_)
        ));
    }

    /// (3): below the root without `MANAGE_USERS` on the bound profile: `403`.
    #[test]
    fn non_root_without_manage_users_is_403() {
        let f = Facts {
            manage_users: false,
            ..facts(Action::AdminReset)
        };
        assert!(matches!(decide(&f), Decision::Forbidden(_)));
    }

    /// (4): below the root, an owned user only; any other target is `404`.
    #[test]
    fn non_root_needs_an_owned_target() {
        for action in [
            Action::InviteFirstPassword,
            Action::AdminReset,
            Action::AccountUnlock,
            Action::EmailVerification,
            Action::MfaReset,
            Action::DeviceSessions,
            Action::FederatedIdentity,
            Action::ViewDeliveryWork,
        ] {
            assert_eq!(decide(&facts(action)), Decision::Admit, "{action:?}");
            assert_eq!(
                decide(&Facts {
                    owned: false,
                    ..facts(action)
                }),
                Decision::NotFound,
                "{action:?}"
            );
        }
    }

    /// R26: a claim link is never a node admin's, an owned user's included.
    #[test]
    fn claim_is_root_only() {
        assert_eq!(decide(&facts(Action::ClaimFirstPassword)), Decision::NotFound);
        let root = Facts {
            root: true,
            ..facts(Action::ClaimFirstPassword)
        };
        assert_eq!(decide(&root), Decision::Admit);
    }

    /// An unknown target, or another tenant's, is `404` below the root, not `403`.
    #[test]
    fn unknown_target_is_404() {
        let f = Facts {
            owned: false,
            ..facts(Action::MfaReset)
        };
        assert_eq!(decide(&f), Decision::NotFound);
        let f = Facts {
            same_tenant: false,
            platform_admin: true,
            ..facts(Action::MfaReset)
        };
        assert_eq!(decide(&f), Decision::NotFound, "a grant does not count below the root");
    }

    /// A non-root binding never answers as a platform admin: the grant is counted at the root only.
    #[test]
    fn non_root_is_never_platform_admin() {
        // `admit_once` computes `platform_admin = root && grant`; the decision never widens below.
        let f = Facts {
            platform_admin: true,
            manage_users: false,
            ..facts(Action::AdminReset)
        };
        assert!(matches!(decide(&f), Decision::Forbidden(_)));
    }

    /// `VIEW_DELIVERY_WORK` is judged by the work's user: without one a node admin is `404`.
    #[test]
    fn delivery_work_is_judged_by_its_user() {
        // `owned` is false when the request names no user (`target_user` is `None`).
        let f = Facts {
            owned: false,
            ..facts(Action::ViewDeliveryWork)
        };
        assert_eq!(decide(&f), Decision::NotFound);
        assert_eq!(decide(&facts(Action::ViewDeliveryWork)), Decision::Admit);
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
