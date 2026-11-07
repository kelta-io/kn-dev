//! Who may use the record routes (spec p1/08 → Request contract steps 2, 4 and 7; C34, Q9).
//!
//! - [`RecordGate`] is core's [`core_api::Gate`]: the assertion and the URL's tenant (step 2,
//!   [`Authenticator::tenant`]) with the user's platform-admin grant, read in its own
//!   `PlatformTx` before the request's transaction opens, so a request holds one pooled
//!   connection at a time; the caller read in the request's transaction (step 4: a `sub`
//!   whose user is missing or not `ACTIVE` is `401`; no `sub` is anonymous), and the access stage
//!   (step 7): an anonymous caller is `401` (no record collection admits one in Phase 1), then
//!   the permission rule.
//! - [`CollectionPermission`] is the same permission rule as a stage 1a access hook bound to
//!   every collection, so every write path (`_define`, nested writes, later atomic operations
//!   and imports) checks it, not only the record routes.
//!
//! **The permission rule** is data: a collection's `readPermission` (list, get) or
//! `writePermission` (create, update, delete), when set, needs one of its listed system
//! permissions, else `403 FORBIDDEN` `Insufficient permissions for <action> on <collection>`
//! (today's gateway text). Absent means no permission beyond the edge's `API_ACCESS`. Trusted
//! actors (`Actor::Platform`, `Actor::PlatformAdmin`) skip it.

use std::sync::Arc;

use core_api::{ApiError, Gate, Operation};
use core_identity_data::me::Principal;
use core_metadata::hooks::{Access, AccessHook, HookContext, StoredRead};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, WriteError};
use core_model::Collection;
use core_query::ReadScope;
use core_settings::api::{Refusal, RequestHead};
use core_tenancy::Tenant;
use futures::future::BoxFuture;
use kn_db::{Db, ExportGuardMode, ExportWriteTarget, TenantScope, TenantTx};
use kn_service::assertion::Credential;
use uuid::Uuid;

use crate::caller::Authenticator;
use crate::principal;

/// Name of the stage 1a permission hook.
pub const COLLECTION_PERMISSION: &str = "collection-permission";

/// The status of a user who may call.
const ACTIVE: &str = "ACTIVE";

/// Whether the caller's `ACTIVE` row has a profile granting one of `$3`, in the write's tenant.
const HOLDS_ANY: &str = "SELECT EXISTS (SELECT 1 FROM platform_user u \
     JOIN profile_system_permission p ON p.tenant_id = u.tenant_id AND p.profile_id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2 AND u.status = 'ACTIVE' AND p.permission_name = ANY($3))";

/// The detail of a refused operation (today's gateway text).
pub fn forbidden_detail(action: &str, collection: &str) -> String {
    format!("Insufficient permissions for {action} on {collection}")
}

/// The permissions `operation` on `collection` needs: one of them, or none when `None`.
pub fn needed(collection: &Collection, operation: Operation) -> Option<&[String]> {
    match operation {
        Operation::Read => collection.spec.read_permission.as_deref(),
        Operation::Create | Operation::Update | Operation::Delete => collection.spec.write_permission.as_deref(),
    }
}

/// Whether a principal holding `has` may do what `needed` asks.
pub fn admits(needed: Option<&[String]>, has: impl Fn(&str) -> bool) -> bool {
    needed.is_none_or(|names| names.iter().any(|name| has(name)))
}

/// The step 2 result: the URL's routable tenant and the assertion's user, if any, with whether
/// that user holds the platform-admin grant.
#[derive(Clone, Debug)]
pub struct Identity {
    tenant: Arc<Tenant>,
    user: Option<User>,
    credential: Option<Credential>,
    amr: Option<kn_service::assertion::Amr>,
    client_ip: Option<std::net::IpAddr>,
}

/// The assertion's user and the grant read for it in step 2.
#[derive(Clone, Copy, Debug)]
struct User {
    id: Uuid,
    platform_admin: bool,
}

/// The step 4 result.
#[derive(Clone, Debug)]
pub enum RecordCaller {
    /// A signed-in, `ACTIVE` user.
    User(Box<Principal>),
    /// An assertion without `sub`.
    Anonymous,
}

/// Core's record gate.
#[derive(Clone)]
pub struct RecordGate {
    auth: Authenticator,
    db: Db,
    authorization: Option<Arc<crate::runtime::TenantAuthorization>>,
    settings: Option<kn_settings::Settings>,
    preparation: Option<Arc<kn_db::SecurityPreparationAuthority>>,
    views: Option<Arc<crate::views::Views>>,
}

impl std::fmt::Debug for RecordGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordGate").finish_non_exhaustive()
    }
}

impl RecordGate {
    /// Verifies with `auth` and reads grants from `db`.
    pub fn new(auth: Authenticator, db: Db) -> Self {
        Self {
            auth,
            db,
            authorization: None,
            settings: None,
            preparation: None,
            views: None,
        }
    }

    /// P5 (spec p2/24 §4): every authenticated request decides on a bundle at least as new as
    /// the durable head. It runs before the request's transaction opens, because the rebuild
    /// uses the same pool and a wait inside a transaction would pin connections for every tenant.
    async fn converged(&self, tenant: &Tenant) -> Result<(), ApiError> {
        let (Some(authorization), Some(settings)) = (&self.authorization, &self.settings) else {
            return Ok(());
        };
        let (head, _) = crate::loader::head(&self.db, &tenant.scope())
            .await
            .map_err(|e| ApiError::busy(&e.to_string()))?;
        let wait = settings.platform().millis_or(
            core_api::records::AUTHZ_REFRESH_WAIT,
            std::time::Duration::from_millis(5000),
        );
        let head = i64::try_from(head.value()).map_err(|e| ApiError::busy(&e.to_string()))?;
        if authorization.at_least(tenant.id, head, wait).await {
            Ok(())
        } else {
            Err(ApiError::busy("authorization is converging"))
        }
    }

    /// Bootstrap-only preparation authority; ordinary hooks never receive this owner. Call
    /// [`Self::with_authorization`] first: the view coordinator needs both.
    pub fn with_security_preparation(mut self, authority: Arc<kn_db::SecurityPreparationAuthority>) -> Self {
        self.views = self
            .authorization
            .clone()
            .map(|authorization| Arc::new(crate::views::Views::new(authorization, &authority)));
        self.preparation = Some(authority);
        self
    }

    /// The view coordinator, when wired.
    pub fn views(&self) -> Option<&Arc<crate::views::Views>> {
        self.views.as_ref()
    }

    /// The production Cedar gate; absence of a usable bundle denies rather than filling it.
    pub fn with_authorization(
        mut self,
        authorization: Arc<crate::runtime::TenantAuthorization>,
        settings: kn_settings::Settings,
    ) -> Self {
        self.authorization = Some(authorization);
        self.settings = Some(settings);
        self
    }
}

fn refusal(refusal: Refusal) -> ApiError {
    match refusal {
        Refusal::Unauthorized => ApiError::unauthorized(),
        Refusal::TenantNotFound(slug) => ApiError::tenant_not_found(&slug),
        Refusal::Unavailable(cause) => ApiError::busy(&cause),
    }
}

impl Gate for RecordGate {
    type Identity = Identity;
    type Caller = RecordCaller;

    fn begin_write<'a>(
        &'a self,
        db: &'a Db,
        identity: &'a Identity,
        scope: TenantScope,
        collection: &'a str,
        resource: Option<&'a str>,
        operation: core_api::records::Operation,
    ) -> BoxFuture<'a, Result<core_api::records::WriteTransaction<'a>, ApiError>> {
        Box::pin(async move {
            if matches!(
                collection,
                crate::views::UI_VIEWS | crate::slots::UI_SLOT_ASSIGNMENTS | "setting-values"
            ) && let (Some(views), Some(user)) = (&self.views, identity.user)
            {
                let subject = crate::views::Subject {
                    tenant: scope.id(),
                    scope: scope.clone(),
                    slug: identity.tenant.slug.clone(),
                    user: user.id,
                };
                let (tx, ceilings, version, granted) =
                    views.begin_write(&subject).await.map_err(|e| match e.status() {
                        axum::http::StatusCode::UNAUTHORIZED => ApiError::unauthorized(),
                        axum::http::StatusCode::NOT_FOUND => ApiError::tenant_not_found(&subject.slug),
                        axum::http::StatusCode::FORBIDDEN => ApiError::forbidden(operation.action(), collection),
                        _ => ApiError::busy(e.code()),
                    })?;
                let evidence: Arc<dyn core_metadata::UserAuthorization> = Arc::new(VerifiedUser {
                    tenant: scope.id(),
                    user: user.id,
                    platform_admin: granted,
                    version,
                    prepared: None,
                    view_ceilings: Some(ceilings),
                });
                return Ok((tx, Some(evidence)));
            }
            if !matches!(
                collection,
                "users"
                    | "profiles"
                    | "profile-system-permissions"
                    | "profile-object-permissions"
                    | "profile-field-permissions"
            ) {
                let mut tx = db.begin_tenant(&scope).await.map_err(|e| ApiError::internal(&e))?;
                if matches!(
                    collection,
                    "components"
                        | "ui-routes"
                        | "setting-values"
                        | crate::views::UI_VIEWS
                        | crate::slots::UI_SLOT_ASSIGNMENTS
                ) {
                    tx.export_write_guard(ExportGuardMode::RowExclusive)
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                    tx.ui_input_shared().await.map_err(|e| ApiError::internal(&e))?;
                    tx.security_metadata_exclusive(scope.id())
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                } else if core_events::authz::compiler_input(collection)
                    || matches!(collection, "tenants" | "profile-field-permissions")
                {
                    tx.export_write_guard(ExportGuardMode::RowExclusive)
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                    tx.security_metadata_exclusive(scope.id())
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                }
                return Ok((tx, None));
            }
            let authority = self
                .preparation
                .as_ref()
                .ok_or_else(|| ApiError::busy("security preparation unavailable"))?;
            let user = identity.user.ok_or_else(ApiError::unauthorized)?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut preparing = authority
                .begin_with_export_guards(
                    &scope,
                    None,
                    &[ExportWriteTarget::existing(
                        scope.clone(),
                        ExportGuardMode::RowExclusive,
                    )],
                    deadline,
                )
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let actor:Option<(String,String,Option<Uuid>,bool,i64,String)>=sqlx::query_as("SELECT u.status,u.user_type,u.profile_id,EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=u.tenant_id AND grantee_user_id=u.id AND revoked_at IS NULL),a.revision,t.status FROM platform_user u JOIN authz_revision a ON a.tenant_id=u.tenant_id JOIN tenant t ON t.id=u.tenant_id WHERE u.tenant_id=$1 AND u.id=$2")
        .bind(scope.id().as_uuid()).bind(user.id).fetch_optional(preparing.conn()).await.map_err(|e|ApiError::internal(&e))?;
            let Some((status, kind, Some(profile), platform_admin, head, tenant_status)) = actor else {
                return Err(ApiError::unauthorized());
            };
            if status != "ACTIVE" || kind != "INTERNAL" || tenant_status != "ACTIVE" {
                return Err(ApiError::unauthorized());
            }
            if platform_admin != user.platform_admin {
                return Err(ApiError::busy("caller grant changed before admission"));
            }
            let authorization = self
                .authorization
                .as_ref()
                .ok_or_else(|| ApiError::busy("authorization unavailable"))?;
            let (version, allowed) = authorization
                .identity_security_write(scope.id(), profile, collection)
                .ok_or_else(|| ApiError::busy("authorization unavailable"))?;
            if i64::try_from(version.generation).ok() != Some(head) {
                return Err(ApiError::busy("authorization revision changed"));
            }
            if !allowed {
                return Err(ApiError::forbidden(operation.action(), collection));
            }
            let target = resource.and_then(|s| Uuid::parse_str(s).ok());
            let guarded_existing = target.is_some() || collection != "users";
            let (protected, remaining) = if guarded_existing {
                let _: Option<i32> = sqlx::query_scalar("SELECT 1 FROM pg_advisory_xact_lock($1)")
                    .bind(0x6b6e_5f61_646d_696e_i64)
                    .fetch_optional(preparing.conn())
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
                let protected:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=$1 AND grantee_user_id=$2 AND revoked_at IS NULL)").bind(scope.id().as_uuid()).bind(target).fetch_one(preparing.conn()).await.map_err(|e|ApiError::internal(&e))?;
                let remaining:i64=sqlx::query_scalar("SELECT count(*) FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile p JOIN profile_system_permission s ON s.tenant_id=p.tenant_id AND s.profile_id=p.id WHERE p.tenant_id=u.tenant_id AND p.id=u.profile_id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))) AND (g.grantee_tenant_id<>$1 OR g.grantee_user_id<>$2)").bind(scope.id().as_uuid()).bind(target).fetch_one(preparing.conn()).await.map_err(|e|ApiError::internal(&e))?;
                (protected, remaining)
            } else {
                (false, 0)
            };
            let grantees: Vec<Uuid> = sqlx::query_scalar(
                "SELECT grantee_user_id FROM platform_admin WHERE grantee_tenant_id=$1 AND revoked_at IS NULL",
            )
            .bind(scope.id().as_uuid())
            .fetch_all(preparing.conn())
            .await
            .map_err(|e| ApiError::internal(&e))?;
            let other_usable:i64=sqlx::query_scalar("SELECT count(*) FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=u.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))) AND g.grantee_tenant_id<>$1").bind(scope.id().as_uuid()).fetch_one(preparing.conn()).await.map_err(|e|ApiError::internal(&e))?;
            let tx_id = preparing.id();
            let completed = CompletedUserWrite {
                preparing,
                target,
                protected,
                remaining,
                tx_id,
            };
            let tx = completed.preparing.narrow().await.map_err(|e| ApiError::internal(&e))?;
            let evidence: Arc<dyn core_metadata::UserAuthorization> = Arc::new(VerifiedUser {
                tenant: scope.id(),
                user: user.id,
                platform_admin,
                version,
                prepared: Some(UserWritePlan {
                    tenant: scope.id(),
                    target: completed.target,
                    protected: completed.protected,
                    remaining: completed.remaining,
                    tx_id: completed.tx_id,
                    grantees,
                    other_usable,
                    profile_write: collection != "users",
                    enforce_minimum: guarded_existing,
                }),
                view_ceilings: None,
            });
            Ok((tx, Some(evidence)))
        })
    }

    fn admit_view<'a>(
        &'a self,
        identity: &'a Identity,
        view: &'a str,
    ) -> BoxFuture<'a, core_api::records::ViewDecision> {
        use core_api::records::ViewDecision;
        Box::pin(async move {
            let (Some(views), Some(user)) = (&self.views, identity.user) else {
                return ViewDecision::Reauthenticate;
            };
            let subject = crate::views::Subject {
                tenant: identity.tenant.id,
                scope: identity.tenant.scope(),
                slug: identity.tenant.slug.clone(),
                user: user.id,
            };
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            match views.admit(&subject, view, deadline).await {
                Ok(admitted) => ViewDecision::Admitted {
                    view: admitted.view,
                    setup: admitted.setup,
                },
                Err(e) if e.code() == "VIEW_NOT_FOUND" => ViewDecision::Denied,
                Err(e) if e.status().is_client_error() => ViewDecision::Reauthenticate,
                Err(_) => ViewDecision::Unavailable,
            }
        })
    }

    fn identify<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Identity, ApiError>> {
        Box::pin(async move {
            let (tenant, assertion) = self.auth.tenant(head).map_err(refusal)?;
            // The grant is read here, before step 4 opens the request's transaction: reading it
            // while that transaction holds a pooled connection would take a second one, and
            // as many concurrent requests as the pool has connections would each wait for a
            // second until the acquire timeout.
            let user = match assertion.subject {
                Some(id) => Some(User {
                    id,
                    platform_admin: principal::grant_held(&self.db, tenant.id, id)
                        .await
                        .map_err(|e| ApiError::busy(&e.to_string()))?,
                }),
                None => None,
            };
            if user.is_some() {
                self.converged(&tenant).await?;
            }
            Ok(Identity {
                tenant,
                user,
                credential: assertion.credential,
                amr: assertion.amr,
                client_ip: assertion.client_ip,
            })
        })
    }

    fn scope(&self, identity: &Identity) -> TenantScope {
        identity.tenant.scope()
    }

    fn caller<'a>(
        &'a self,
        identity: &'a Identity,
        tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<RecordCaller, ApiError>> {
        Box::pin(async move {
            let Some(user) = identity.user else {
                return Ok(RecordCaller::Anonymous);
            };
            let read = principal::read(tx, user.id, user.platform_admin)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            match read {
                Some(principal) if principal.status == ACTIVE => Ok(RecordCaller::User(Box::new(principal))),
                _ => Err(ApiError::unauthorized()),
            }
        })
    }

    fn access<'a>(
        &'a self,
        caller: &'a RecordCaller,
        _tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        operation: Operation,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>> {
        // 7.1 and 7.2, and the narrowing hooks of a read: the read scope (spec p2/03 → Access
        // contract).
        Box::pin(async move {
            match &self.authorization {
                Some(authorization) => crate::read_scope::cedar_access(authorization, caller, collection, operation),
                None => crate::read_scope::access(caller, collection, operation),
            }
        })
    }

    fn admissions(
        &self,
        caller: &RecordCaller,
        collection: &Collection,
        operation: Operation,
    ) -> Result<core_metadata::Admissions, ApiError> {
        match &self.authorization {
            Some(authorization) => crate::read_scope::cedar_admissions(authorization, caller, collection, operation),
            // No bundle is framework wiring: `read_scope::access` admits every field there too.
            None => Ok(core_metadata::Admissions::from_access_stage(None, None).with(
                collection.name(),
                crate::field_access::FieldAccess::default().admission(true),
            )),
        }
    }

    fn lock_caller<'a>(
        &'a self,
        identity: &'a Identity,
        tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let Some(user) = identity.user else {
                return Ok(());
            };
            // The caller's read that follows sees the profile this lock holds still.
            let tenant = tx.tenant().as_uuid();
            let _: Option<Option<Uuid>> =
                sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2 FOR SHARE")
                    .bind(tenant)
                    .bind(user.id)
                    .fetch_optional(tx.conn())
                    .await
                    .map_err(|e| ApiError::busy(&e.to_string()))?;
            Ok(())
        })
    }

    fn fence<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        stamp: Option<core_model::AuthorizationVersion>,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let Some(stamp) = stamp else {
                return Ok(());
            };
            crate::runtime::write_fence(tx, stamp)
                .await
                .map_err(|e| ApiError::busy(&e))
        })
    }

    fn definition_refused(&self, caller: &RecordCaller, change: &core_api::field_gate::DefinitionChange<'_>) -> bool {
        let (Some(authorization), RecordCaller::User(principal)) = (&self.authorization, caller) else {
            return false;
        };
        authorization.definition_refused(principal, change.collection, change.id, change.sent)
    }

    fn holds(&self, caller: &RecordCaller, permission: &str) -> bool {
        self.permission_result(caller, permission).unwrap_or(false)
    }

    fn permission_result(&self, caller: &RecordCaller, permission: &str) -> Result<bool, ApiError> {
        if let Some(authorization) = &self.authorization {
            let RecordCaller::User(principal) = caller else {
                return Ok(false);
            };
            return authorization
                .with_input(principal.tenant_id, |input| {
                    principal
                        .profile_id
                        .and_then(|id| input.profiles.get(&id))
                        .is_some_and(|profile| {
                            if permission == core_identity_data::me::MANAGE_TENANTS {
                                principal.platform_admin
                            } else {
                                profile.permissions.contains(permission)
                            }
                        })
                })
                .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"));
        }
        Ok(matches!(caller, RecordCaller::User(principal) if principal.has(permission)))
    }

    fn subject(&self, identity: &Identity) -> Option<Uuid> {
        identity.user.map(|user| user.id)
    }

    fn client_ip(&self, identity: &Identity) -> Option<std::net::IpAddr> {
        identity.client_ip
    }

    fn credential(&self, identity: &Identity) -> Option<Credential> {
        identity.credential.clone()
    }

    fn refresh_identity<'a>(&'a self, identity: &'a Identity) -> BoxFuture<'a, Result<Option<Identity>, ApiError>> {
        Box::pin(async move {
            let mut refreshed = identity.clone();
            if let Some(user) = &mut refreshed.user {
                user.platform_admin = principal::grant_held(&self.db, refreshed.tenant.id, user.id)
                    .await
                    .map_err(|error| ApiError::busy(&error.to_string()))?;
                self.converged(&refreshed.tenant).await?;
            }
            Ok(Some(refreshed))
        })
    }

    fn current(&self, identity: &Identity, collection: &Collection) -> bool {
        self.authorization.as_ref().is_none_or(|authorization| {
            identity.user.is_some() && authorization.current(identity.tenant.id, collection)
        })
    }

    fn invitation_initiator(&self, identity: &Identity) -> Option<core_events::invitations::Initiator> {
        let tenant_id = identity.tenant.id.as_uuid();
        let user_id = identity.user?.id;
        match identity.amr? {
            kn_service::assertion::Amr::Oidc => Some(core_events::invitations::Initiator::Oidc { tenant_id, user_id }),
            kn_service::assertion::Amr::Pat => Some(core_events::invitations::Initiator::Pat { tenant_id, user_id }),
        }
    }

    fn invitation_source_unprotected(
        &self,
        tx: &TenantTx<'_>,
        evidence: Option<&dyn core_metadata::UserAuthorization>,
        created: &core_metadata::pipeline::CreationIdentity,
        user: Uuid,
    ) -> bool {
        let Some(plan) = evidence.and_then(user_write_plan) else {
            return false;
        };
        !plan.profile_write
            && plan.target.is_none()
            && plan.tx_id == tx.id()
            && plan.tenant == tx.tenant()
            && tx.has_security_metadata_guard()
            && created.identifies(tx.tenant(), tx.id(), "users", user)
            && !plan.grantees.contains(&user)
    }

    fn authorization(&self, caller: &RecordCaller) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
        let RecordCaller::User(principal) = caller else {
            return None;
        };
        verified_evidence(self.authorization.as_ref()?, principal)
    }

    fn authorization_converging(&self, caller: &RecordCaller) -> bool {
        matches!(caller, RecordCaller::User(principal) if principal.status == ACTIVE) && self.authorization.is_some()
    }

    fn actor(&self, caller: &RecordCaller) -> Option<Actor> {
        match caller {
            RecordCaller::User(principal) => Some(Actor::User {
                tenant_id: principal.tenant_id,
                user_id: principal.user_id,
            }),
            RecordCaller::Anonymous => None,
        }
    }
}

/// Only trusted gate code calls this after verifying the signed-in caller. No HTTP body or
/// token permission boolean is an input to this nonserialized evidence constructor.
pub(crate) fn verified_evidence(
    authorization: &crate::runtime::TenantAuthorization,
    principal: &Principal,
) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
    use core_query::CollectionSnapshotSource as _;
    if principal.status != ACTIVE {
        return None;
    }
    let snapshot = authorization.snapshot(principal.tenant_id)?;
    Some(Arc::new(VerifiedUser {
        tenant: principal.tenant_id,
        user: principal.user_id,
        platform_admin: principal.platform_admin,
        version: snapshot.version,
        prepared: None,
        view_ceilings: None,
    }))
}

#[derive(Debug)]
struct VerifiedUser {
    tenant: kn_db::TenantId,
    user: Uuid,
    platform_admin: bool,
    version: core_model::AuthorizationVersion,
    prepared: Option<UserWritePlan>,
    view_ceilings: Option<core_metadata::ViewCeilings>,
}

/// Closed single-user security write. This private completed owner is the only Core path
/// consuming the bootstrap preparation; its fields are never supplied by public JSON/hooks.
struct CompletedUserWrite<'a> {
    preparing: kn_db::SecurityPreparingTx<'a>,
    target: Option<Uuid>,
    protected: bool,
    remaining: i64,
    tx_id: kn_db::TxId,
}
#[derive(Clone, Debug)]
pub(crate) struct UserWritePlan {
    pub(crate) tenant: kn_db::TenantId,
    pub(crate) target: Option<Uuid>,
    pub(crate) protected: bool,
    pub(crate) remaining: i64,
    pub(crate) tx_id: kn_db::TxId,
    grantees: Vec<Uuid>,
    other_usable: i64,
    profile_write: bool,
    enforce_minimum: bool,
}
pub(crate) fn user_write_plan(evidence: &dyn core_metadata::UserAuthorization) -> Option<&UserWritePlan> {
    trusted_evidence(evidence)?.prepared.as_ref()
}

fn trusted_evidence(evidence: &dyn core_metadata::UserAuthorization) -> Option<&VerifiedUser> {
    (evidence as &dyn std::any::Any).downcast_ref::<VerifiedUser>()
}

impl core_metadata::UserAuthorization for VerifiedUser {
    fn tenant(&self) -> kn_db::TenantId {
        self.tenant
    }
    fn user(&self) -> Uuid {
        self.user
    }
    fn platform_admin(&self) -> bool {
        self.platform_admin
    }
    fn authorization_version(&self) -> core_model::AuthorizationVersion {
        self.version
    }
    fn view_ceilings(&self) -> Option<&core_metadata::ViewCeilings> {
        self.view_ceilings.as_ref()
    }
    fn permits_security_write(&self, collection: &str, id: Option<Uuid>) -> bool {
        self.prepared.as_ref().is_none_or(|plan| {
            if plan.profile_write {
                matches!(
                    collection,
                    "profiles"
                        | "profile-system-permissions"
                        | "profile-object-permissions"
                        | "profile-field-permissions"
                )
            } else {
                collection == "users" && plan.target == id
            }
        })
    }
    fn check_security_commit<'a, 'db>(
        &'a self,
        tx: &'a mut kn_db::TenantTx<'db>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Some(plan) = &self.prepared else {
                return Ok(());
            };
            if tx.id() != plan.tx_id || tx.tenant() != plan.tenant || !tx.has_security_metadata_guard() {
                return Err(WriteError::Internal("security commit uses another transaction".into()));
            }
            if !plan.enforce_minimum {
                return Ok(());
            }
            let local:i64=sqlx::query_scalar("SELECT count(*) FROM platform_user u JOIN tenant t ON t.id=u.tenant_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE u.tenant_id=$1 AND u.id=ANY($2) AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND t.status='ACTIVE' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=u.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS')))").bind(plan.tenant.as_uuid()).bind(&plan.grantees).fetch_one(tx.conn()).await?;
            if local + plan.other_usable == 0 {
                return Err(WriteError::Conflict {
                    code: crate::grant::LAST_PLATFORM_ADMIN,
                    detail: crate::grant::LAST_PLATFORM_ADMIN_DETAIL.into(),
                    meta: serde_json::Map::new(),
                });
            }
            Ok(())
        })
    }
}

/// The permission rule as a stage 1a hook of every collection (C34): an `Actor::User` write
/// needs one of the collection's `writePermission`, read from the user's row in the write's
/// tenant. Trusted actors pass.
#[derive(Debug)]
pub struct CollectionPermission;

fn operation(access: Access) -> Operation {
    match access {
        Access::Create => Operation::Create,
        Access::Update => Operation::Update,
        Access::Delete => Operation::Delete,
    }
}

impl AccessHook for CollectionPermission {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Actor::User { tenant_id, user_id } = context.actor else {
                return Ok(());
            };
            let operation = operation(access);
            let collection = context.collection;
            let Some(names) = needed(collection, operation) else {
                return Ok(());
            };
            let refused = || WriteError::Forbidden(forbidden_detail(operation.action(), collection.name()));
            if tx.tenant() != Some(*tenant_id) {
                return Err(refused());
            }
            let query = sqlx::query_scalar::<_, bool>(HOLDS_ANY)
                .bind(tenant_id.as_uuid())
                .bind(user_id)
                .bind(names);
            let holds = match tx {
                Tx::Tenant(t) => query.fetch_one(t.conn()).await,
                Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_one(t.conn()).await,
            }
            .map_err(WriteError::Database)?;
            if holds { Ok(()) } else { Err(refused()) }
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Decides on the caller's own grants, never on a stored value of the row.
        Vec::new()
    }
}

/// Production write hook, bound explicitly after service authorization wiring. Every user
/// write (including nested writes) requires gate-created request evidence and current user
/// identity in the write transaction. Trusted existing actors retain their separate contract.
#[derive(Debug)]
pub struct CedarPermission(pub Arc<crate::runtime::TenantAuthorization>);

impl AccessHook for CedarPermission {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Actor::User { tenant_id, user_id } = context.actor else {
                return Ok(());
            };
            let operation = operation(access);
            let deny = |reason: &'static str| {
                tracing::warn!(reason, collection = context.collection.name(), "write denied");
                WriteError::Forbidden(forbidden_detail(operation.action(), context.collection.name()))
            };
            let converging = || WriteError::Unavailable {
                code: "DATABASE_BUSY",
                detail: "Authorization is converging; retry shortly".into(),
                retry_after_secs: 1,
            };
            // The public propagation trait is not itself a trusted constructor. Only the
            // gate's private concrete evidence may carry the verified admin fact.
            let evidence = context
                .user_authorization
                .and_then(trusted_evidence)
                .ok_or_else(|| deny("no-evidence"))?;
            if evidence.tenant != *tenant_id || evidence.user != *user_id || tx.tenant() != Some(*tenant_id) {
                return Err(deny("evidence-mismatch"));
            }
            let stamp = evidence.version;
            // The collection and the caller's authorization were resolved at different
            // generations: a replica still converging after a change. Retry, never a denial.
            if context
                .collection
                .authorization_version
                .is_some_and(|resolved| resolved != stamp)
            {
                return Err(converging());
            }
            let Tx::Tenant(tx) = tx else {
                return Err(deny("not-tenant-tx"));
            };
            let principal = principal::read(tx, *user_id, evidence.platform_admin)
                .await
                .map_err(WriteError::Database)?
                .ok_or_else(|| deny("principal-missing"))?;
            let action = match access {
                Access::Create => crate::access::Action::Create,
                Access::Update => crate::access::Action::Edit,
                Access::Delete => crate::access::Action::Delete,
            };
            match self.0.decision(&principal, stamp, context.collection, action) {
                Some(true) => Ok(()),
                Some(false) => Err(deny("policy")),
                None => Err(converging()),
            }
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Decides on the caller's own principal, never on a stored value of the row.
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Q9: absent means no permission; any listed permission admits; none refuses.
    #[test]
    fn any_listed_permission_admits() {
        assert!(admits(None, |_| false));
        let needed = names(&["CUSTOMIZE_APPLICATION", "MODIFY_ALL_DATA"]);
        assert!(admits(Some(&needed), |n| n == "MODIFY_ALL_DATA"));
        assert!(admits(Some(&needed), |n| n == "CUSTOMIZE_APPLICATION"));
        assert!(!admits(Some(&needed), |n| n == "API_ACCESS"));
    }

    /// C34: the detail is today's gateway text.
    #[test]
    fn detail_is_todays_gateway_text() {
        assert_eq!(
            forbidden_detail("create", "collections"),
            "Insufficient permissions for create on collections"
        );
        assert_eq!(
            ApiError::forbidden(Operation::Update.action(), "fields").errors()[0]["detail"],
            "Insufficient permissions for edit on fields"
        );
    }

    /// Q9: the permission hook reads the definition: `readPermission` for reads,
    /// `writePermission` for every write.
    #[test]
    fn permission_hook_reads_the_definition() {
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        let collections = registry.get(core_model::kernel::COLLECTIONS).unwrap();
        assert_eq!(needed(collections, Operation::Read), None);
        for write in [Operation::Create, Operation::Update, Operation::Delete] {
            assert_eq!(
                needed(collections, write),
                Some(names(&["CUSTOMIZE_APPLICATION", "MODIFY_ALL_DATA"]).as_slice())
            );
        }
        let users = registry.get(core_model::kernel::USERS).unwrap();
        assert_eq!(
            needed(users, Operation::Read),
            Some(names(&["VIEW_ALL_DATA", "MODIFY_ALL_DATA", "MANAGE_USERS"]).as_slice())
        );
    }
}
