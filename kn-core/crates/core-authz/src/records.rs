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

use std::collections::BTreeSet;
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
use serde_json::Value;
use uuid::Uuid;

use crate::caller::Authenticator;
use crate::principal;

/// Name of the stage 1a permission hook.
pub const COLLECTION_PERMISSION: &str = "collection-permission";

/// The status of a user who may call.
const ACTIVE: &str = "ACTIVE";

/// Usable platform-admin grants outside the tenant.
const OTHER_USABLE: &str = "SELECT count(*) FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=u.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))) AND g.grantee_tenant_id<>$1";

/// The tenant's platform-admin grantees.
pub(crate) const GRANTEES: &str =
    "SELECT grantee_user_id FROM platform_admin WHERE grantee_tenant_id=$1 AND revoked_at IS NULL";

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
    /// No user, on a tenant whose bundle has an enabled Guest entry (spec p2/25).
    guest: bool,
    credential: Option<Credential>,
    amr: Option<kn_service::assertion::Amr>,
    /// The assertion's `rsrc` (kn-dev spec p8/07 C5): the resource URI the edge checked a
    /// resource token's audience against. Only with `amr` `app` and `cjti`.
    resource: Option<String>,
    /// The assertion's `capp` (kn-dev spec p6/09 C2): the connected app's client id, only with
    /// `amr` `app` on a `credential-source` route.
    app: Option<String>,
    client_ip: Option<std::net::IpAddr>,
    /// A run's identity (kn-dev spec p3/06 C2), made only by [`Identity::run`].
    run: bool,
    /// The assertion's `hnid` on a guest request (kn-dev spec p9/10 R23, R33): the node of the
    /// custom host it came through. `None` for a signed-in caller, whose binding is its own.
    host_node: Option<Uuid>,
    guest_media_admission: Option<kn_service::assertion::GuestMediaAdmission>,
    /// An identified Guest create from the verified native receipt, fenced to this collection
    /// and exact authorization version and record id. Ordinary credentials and Guest assertions
    /// never set it.
    media_create: Option<(Arc<Collection>, Uuid)>,
}

/// The assignment a principal read binds to (kn-dev spec p9/02 R26).
pub use core_identity_data::assignments::Bound;

impl Identity {
    /// A run's identity: `actor` in `tenant`, never a platform admin, no `amr`, no client, no
    /// credential, never a guest. Only [`RecordGate::run_identity`] calls it.
    fn run(tenant: Arc<Tenant>, actor: Uuid, via: Option<Uuid>) -> Self {
        Self {
            tenant,
            user: Some(User {
                id: actor,
                platform_admin: false,
                via,
                staff: None,
                binding: None,
                run: true,
            }),
            guest: false,
            credential: None,
            amr: None,
            resource: None,
            app: None,
            client_ip: None,
            run: true,
            host_node: None,
            guest_media_admission: None,
            media_create: None,
        }
    }

    fn media_create_binding(&self, collection: &str, record: Uuid) -> Option<&Collection> {
        let (binding, reserved) = self.media_create.as_ref()?;
        (self.guest && binding.name() == collection && *reserved == record).then_some(binding.as_ref())
    }

    /// The signed media debit, bound to this request by the edge assertion verifier.
    pub fn guest_media_admission(&self) -> Option<kn_service::assertion::GuestMediaAdmission> {
        self.guest_media_admission
    }

    /// The tenant's slug: the base of the answer's links.
    pub fn slug(&self) -> &str {
        &self.tenant.slug
    }

    /// The URL's tenant, routable when the identity was made.
    pub fn tenant(&self) -> &Arc<Tenant> {
        &self.tenant
    }

    /// Whether the credential is a module's principal token (`amr` `service`, kn-dev spec p4/02):
    /// the route proxy refuses it on every module route (kn-dev spec p4/06 C13 (1)).
    pub fn is_service(&self) -> bool {
        self.amr == Some(kn_service::assertion::Amr::Service)
    }

    /// The assertion's `nid` and `aid` (kn-dev spec p9/02 R26); `None` without a caller and for a
    /// run.
    pub fn assertion_binding(&self) -> Option<kn_service::assertion::Binding> {
        self.user.and_then(|user| user.binding)
    }

    /// The assertion's `amr`; `None` without a caller.
    pub fn assertion_amr(&self) -> Option<kn_service::assertion::Amr> {
        self.amr
    }

    /// The assertion's `rsrc` (kn-dev spec p8/07 C5): the resource URI a resource token was
    /// admitted for at the edge; `None` on every other credential.
    pub fn assertion_resource(&self) -> Option<&str> {
        self.resource.as_deref()
    }

    /// The assertion's `capp` (kn-dev spec p6/09 C2, p10/15 R15): the client id of the connected
    /// app whose token made the request, signed on every route for an `app` token; `None`
    /// otherwise.
    pub fn assertion_app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// The install principal a delegated request acts through (kn-dev spec p5/01 C11): the
    /// verified `act` claim, or a run's `actorVia` (C21). `None` on every other identity.
    pub fn via(&self) -> Option<Uuid> {
        self.user.and_then(|user| user.via)
    }

    /// Whether the request is a module acting for its caller (kn-dev spec p5/01): a delegated
    /// assertion, or a run a delegated request started (C21).
    pub fn is_delegated(&self) -> bool {
        self.amr == Some(kn_service::assertion::Amr::Delegated) || self.via().is_some()
    }

    /// Whether the assertion names a user: `false` for a `tid`-only assertion, a guest's
    /// included. A route that admits no guest answers `401` on `false` before reading its body
    /// (kn-dev spec p2/25 R20; p9/12's lifecycle routes).
    pub fn has_user(&self) -> bool {
        self.user.is_some()
    }
}

/// The assertion's user and the grant read for it in step 2.
#[derive(Clone, Copy, Debug)]
struct User {
    id: Uuid,
    platform_admin: bool,
    /// The verified `act` claim of a delegated assertion (kn-dev spec p5/01 C11).
    via: Option<Uuid>,
    /// The staff user and `ro` of an `amr` `impersonation` assertion (kn-dev spec p10/14 R45).
    staff: Option<core_identity_data::me::Staff>,
    /// The assertion's `nid` and `aid` (kn-dev spec p9/02 R26); `None` for a run, which reads
    /// its actor at the root.
    binding: Option<kn_service::assertion::Binding>,
    /// A run's identity (kn-dev spec p9/06 R11, R18): its assignment may sit at an ancestor of
    /// the bound node (a run narrowed to a record's node), never below it or elsewhere.
    run: bool,
}

impl User {
    fn bound(&self) -> Bound {
        self.binding
            .map_or(Bound::Root, |binding| Bound::Assignment(binding.assignment))
    }
}

/// The step 4 result.
#[derive(Clone, Debug)]
pub enum RecordCaller {
    /// A signed-in, `ACTIVE` user.
    User(Box<Principal>),
    /// An assertion without `sub`, on a tenant whose bundle has an enabled Guest entry (spec p2/25).
    Guest {
        /// The tenant the bundle's Guest entry belongs to.
        tenant: kn_db::TenantId,
    },
    /// An assertion without `sub`, anywhere else.
    Anonymous,
}

/// Core's record gate.
#[derive(Clone)]
pub struct RecordGate {
    auth: Authenticator,
    db: Db,
    apps: Option<Arc<dyn AppRealtime>>,
    authorization: Option<Arc<crate::runtime::TenantAuthorization>>,
    settings: Option<kn_settings::Settings>,
    preparation: Option<Arc<kn_db::SecurityPreparationAuthority>>,
    views: Option<Arc<crate::views::Views>>,
}

/// Core's own view of the connected apps that may open the realtime socket (kn-dev spec p10/15
/// R13), changed only in its `ConfigChanged` handler (rule 3).
pub trait AppRealtime: Send + Sync {
    /// Whether `client_id` is an active connected app of `tenant` with `realtime: true`.
    fn admits(&self, tenant: kn_db::TenantId, client_id: &str) -> bool;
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
            apps: None,
            authorization: None,
            settings: None,
            preparation: None,
            views: None,
        }
    }

    /// The registry of apps that may open the realtime socket (kn-dev spec p10/15 R13). Without
    /// one no `app` caller opens it.
    #[must_use]
    pub fn with_apps(mut self, apps: Arc<dyn AppRealtime>) -> Self {
        self.apps = Some(apps);
        self
    }

    /// P5 (spec p2/24 §4): every authenticated request decides on a bundle at least as new as
    /// the durable head. It runs before the request's transaction opens, because the rebuild
    /// uses the same pool and a wait inside a transaction would pin connections for every tenant.
    async fn converged(&self, tenant: &Tenant) -> Result<(), ApiError> {
        let Some(settings) = &self.settings else {
            return Ok(());
        };
        let wait = settings.platform().millis_or(
            core_api::records::AUTHZ_REFRESH_WAIT,
            std::time::Duration::from_millis(5000),
        );
        self.converged_within(tenant, wait).await
    }

    /// [`Self::converged`], waiting at most `wait` for the installed bundle.
    async fn converged_within(&self, tenant: &Tenant, wait: std::time::Duration) -> Result<(), ApiError> {
        let (Some(authorization), Some(_)) = (&self.authorization, &self.settings) else {
            return Ok(());
        };
        let (head, _) = crate::loader::head(&self.db, &tenant.scope())
            .await
            .map_err(|e| ApiError::busy(&e.to_string()))?;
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

    /// The evidence of `caller` on a session, for tests that have no request.
    #[cfg(any(test, feature = "testing"))]
    pub fn authorization_for(
        &self,
        caller: &RecordCaller,
        amr: Option<kn_service::assertion::Amr>,
    ) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
        let RecordCaller::User(principal) = caller else {
            return None;
        };
        verified_evidence(self.authorization.as_ref()?, principal, amr)
    }

    /// Waits up to `wait` for `tenant`'s authorization bundle to be usable, as a request's caller
    /// check does (`Authenticator::signed_in`): a caller with no request, such as a module event
    /// delivery, spares itself the common `503` while a replica converges. `true` without a wired
    /// authorization or once usable; out of time is still a `503` further on.
    pub async fn settled(&self, tenant: kn_db::TenantId, wait: std::time::Duration) -> bool {
        match &self.authorization {
            Some(authorization) => wait.is_zero() || authorization.settled(tenant, wait).await,
            None => true,
        }
    }

    /// The view coordinator, when wired.
    pub fn views(&self) -> Option<&Arc<crate::views::Views>> {
        self.views.as_ref()
    }

    /// The one run identity constructor (kn-dev spec p3/06 C2): `actor` acting in a run of
    /// `tenant`, for the record tools. Never a platform admin, a guest or `Actor::Platform`; no
    /// `amr` (every rule that asks counts it as a PAT), no client, no credential. `None` when the
    /// tenant does not answer requests. The record entry checks the actor at each step: an
    /// `ACTIVE` user whose profile holds `API_ACCESS`, else `401`.
    ///
    /// `via` is the run's `actorVia` (kn-dev spec p5/01 C21): a run a delegated request started is
    /// decided at every step as that request was, the actor and the install's delegation profile.
    pub fn run_identity(&self, tenant: kn_db::TenantId, actor: Uuid, via: Option<Uuid>) -> Option<Identity> {
        self.auth
            .routable(tenant)
            .map(|tenant| Identity::run(tenant, actor, via))
    }

    /// The scope of `tenant`, for work that names no one; `None` while it is not known or not routable.
    pub fn tenant_scope(&self, tenant: kn_db::TenantId) -> Option<TenantScope> {
        self.auth.routable(tenant).map(|tenant| tenant.scope())
    }

    /// [`Self::run_identity`] bound to the org node and assignment a verified call named (kn-dev
    /// spec p9/03 R39: core's record-access check for a native module's route call): its
    /// transactions bind `binding`'s node, and the caller read checks the assignment live.
    pub fn bound_run_identity(
        &self,
        tenant: kn_db::TenantId,
        actor: Uuid,
        via: Option<Uuid>,
        binding: kn_service::assertion::Binding,
    ) -> Option<Identity> {
        self.run_identity(tenant, actor, via).map(|mut identity| {
            if let Some(user) = identity.user.as_mut() {
                user.binding = Some(binding);
            }
            identity
        })
    }

    /// Current media policy checks are the native receipt capability's only authorization source.
    pub fn media_authorization(&self) -> Option<&crate::runtime::TenantAuthorization> {
        self.authorization.as_deref()
    }

    /// An internal Guest identity for a verified current native media policy. Receipt operations
    /// still check their signed route, ids and durable policy generation before using this identity.
    /// Only a verified durable Guest receipt supplies its reserved record for a composed create.
    pub fn media_guest_identity(
        &self,
        current: &crate::runtime::public_media::CurrentPolicy,
        reserved: Option<Uuid>,
    ) -> Option<Identity> {
        let authorization = self.authorization.as_ref()?;
        let tenant = self.auth.routable(current.tenant())?;
        if (!current.policy.guest_read_enabled && !current.policy.guest_intake_enabled)
            || !authorization.guest_enabled(tenant.id)
            || !authorization.current(tenant.id, &current.binding.media)
            || !authorization.current(tenant.id, &current.binding.catalog)
        {
            return None;
        }
        Some(Identity {
            tenant,
            user: None,
            guest: true,
            credential: None,
            amr: None,
            resource: None,
            app: None,
            client_ip: None,
            run: false,
            host_node: None,
            guest_media_admission: None,
            media_create: reserved
                .filter(|_| current.policy.guest_read_enabled && current.policy.guest_intake_enabled)
                .map(|record| (Arc::new(current.binding.media.clone()), record)),
        })
    }

    /// The caller's profile name, the one a record action's `profile` names (kn-dev spec p8/26
    /// R9).
    pub fn profile_name(&self, caller: &RecordCaller) -> Option<String> {
        match caller {
            RecordCaller::User(principal) => principal.profile_name.clone(),
            _ => None,
        }
    }

    /// Whether `caller` may launch `flow` at all by R7's one rule (kn-dev spec p8/26 R19: a bulk
    /// flow action a user could never launch fails the create, not each row).
    ///
    /// # Errors
    /// `503` while the authorization snapshot is unavailable.
    pub fn may_launch(&self, caller: &RecordCaller, flow: &crate::flow_launch::FlowRow) -> Result<bool, ApiError> {
        let (Some(authorization), RecordCaller::User(principal)) = (&self.authorization, caller) else {
            return Ok(false);
        };
        authorization
            .with_input(principal.tenant_id, |input| {
                crate::flow_launch::launchable(&crate::flow_launch::reach(input, principal), flow).is_some()
            })
            .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"))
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

/// Whether a write of `collection` opens a security preparation in [`Gate::begin_write`].
fn prepares(collection: &str) -> bool {
    matches!(
        collection,
        "users"
            | "org-assignments"
            | "profiles"
            | "profile-system-permissions"
            | "profile-object-permissions"
            | "profile-field-permissions"
    )
}

/// Whether a write of `collection` takes the export guard and the UI-input lock.
fn ui_input(collection: &str) -> bool {
    matches!(
        collection,
        "components"
            | "ui-routes"
            | "ui-record-actions"
            | "setting-values"
            | crate::views::UI_VIEWS
            | crate::slots::UI_SLOT_ASSIGNMENTS
    )
}

/// Whether a write of `collection` takes the export guard and the security metadata lock.
fn guards_metadata(collection: &str) -> bool {
    // Kn-dev spec p5/02 C3: `auth-methods` takes the fence its lockout guard relies on.
    core_events::authz::compiler_input(collection)
        || matches!(collection, "tenants" | "profile-field-permissions" | "auth-methods")
}

/// Kn-dev spec p9/06 R11, R18: a run's assignment is the one its context names, live, at the
/// bound node or one of its ancestors (a record run narrows the writer's assignment to the
/// record's node). An HTTP caller's stays exact ([`crate::caller::bound_live`]).
async fn run_bound_live(
    tx: &mut TenantTx<'_>,
    principal: &Principal,
    binding: &kn_service::assertion::Binding,
) -> Result<bool, sqlx::Error> {
    let Some(assignment) = principal
        .assignment
        .as_ref()
        .filter(|a| a.id == binding.assignment && a.live())
    else {
        return Ok(false);
    };
    if assignment.org_node_id == binding.node {
        return Ok(true);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure \
         WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(assignment.org_node_id)
    .bind(binding.node)
    .fetch_one(tx.conn())
    .await
}

fn refusal(refusal: Refusal) -> ApiError {
    match refusal {
        Refusal::Unauthorized => ApiError::unauthorized(),
        Refusal::NoCredential => ApiError::no_credential(),
        Refusal::TenantNotFound(slug) => ApiError::tenant_not_found(&slug),
        Refusal::Unavailable(cause) => ApiError::busy(&cause),
        Refusal::Forbidden => ApiError::forbidden("act for", "this install"),
        Refusal::OrgNodeNotEnforced => ApiError::org_node_not_enforced(),
    }
}

impl Gate for RecordGate {
    type Identity = Identity;
    type Caller = RecordCaller;

    fn node_admin(&self, name: &str) -> bool {
        crate::node_admin::admits(name)
    }

    fn row_writes<'a>(
        &'a self,
        caller: &'a RecordCaller,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        id: Uuid,
    ) -> BoxFuture<'a, Result<core_api::extension::RowWrites, ApiError>> {
        Box::pin(async move {
            let RecordCaller::User(principal) = caller else {
                return Ok(core_api::extension::RowWrites::default());
            };
            Ok(crate::sharing::writes(tx, collection, principal, id).await?)
        })
    }

    /// Kn-dev spec p9/03 R39: a verified user's request binds the user's node; a run, a guest
    /// on a platform host (§5 Q2) and an anonymous request bind the root. Kn-dev spec p9/10 R33:
    /// a guest on a custom host binds the host's node, which [`Gate::caller`] checks.
    fn binding(&self, identity: &Identity) -> kn_db::NodeBinding {
        if let Some(node) = identity.host_node.filter(|_| identity.guest && identity.user.is_none()) {
            return kn_db::NodeBinding::node(node);
        }
        match identity
            .user
            .and_then(|user| user.binding.map(|binding| (user.id, binding)))
        {
            // Kn-dev spec p9/06 R56: the assignment rides along for the request's audit events;
            // kn-dev spec p9/07 R14: below the root, the bound user too, whose own assignments
            // it reads at every node.
            Some((user, binding)) => {
                let bound = kn_db::NodeBinding::assigned(binding.node, binding.assignment);
                if binding.is_root(identity.tenant.id.as_uuid()) {
                    bound
                } else {
                    bound.with_user(user)
                }
            }
            None => kn_db::NodeBinding::root("core-authz:records"),
        }
    }

    fn at_root(&self, identity: &Identity) -> bool {
        // Kn-dev spec p9/10 R33: a guest bound at a custom host's node other than the root.
        if let Some(node) = identity.host_node.filter(|_| identity.user.is_none()) {
            return node == identity.tenant.id.as_uuid();
        }
        identity
            .user
            .and_then(|user| user.binding)
            .is_none_or(|binding| binding.is_root(identity.tenant.id.as_uuid()))
    }

    fn bound(&self, identity: &Identity) -> Option<(Uuid, Uuid)> {
        identity
            .user
            .and_then(|user| user.binding)
            .map(|binding| (binding.node, binding.assignment))
    }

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
            // Kn-dev spec p3/06 C3: a run writes only in its step's transaction.
            if identity.run {
                return Err(ApiError::forbidden(operation.action(), collection));
            }
            // Kn-dev spec p5/01 C11: the view writer's and the security preparation's proofs read
            // the caller's own profile, so a delegated request never takes them. Their grants
            // (`CUSTOMIZE_APPLICATION` with a view's ceilings, `MANAGE_USERS`) are refused, never
            // decided one-sided.
            // Kn-dev spec p8/06 R8: an agent writes a plan collection only through an operation
            // plan its person carries out; the refusal names what to draft.
            if identity.is_delegated() && crate::agent_tier::plan_collection(collection) {
                let planned = match operation {
                    core_api::records::Operation::Create => Some("createRecord"),
                    core_api::records::Operation::Update => Some("patchRecord"),
                    core_api::records::Operation::Delete => Some("deleteRecord"),
                    core_api::records::Operation::Read => None,
                };
                return Err(crate::agent_tier::collection_needs_approval(collection, planned));
            }
            if identity.is_delegated() && (prepares(collection) || crate::delegated::record_route_refuses(collection)) {
                return Err(ApiError::forbidden(operation.action(), collection));
            }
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
                    assignment: user.binding.map(|b| b.assignment),
                    at_root: user.binding.is_none_or(|b| b.is_root(scope.id().as_uuid())),
                };
                let crate::views::WriteSession {
                    tx,
                    ceilings,
                    version,
                    granted,
                    ..
                } = views.begin_write(&subject).await.map_err(|e| match e.status() {
                    axum::http::StatusCode::UNAUTHORIZED => ApiError::unauthorized(),
                    axum::http::StatusCode::NOT_FOUND => ApiError::tenant_not_found(&subject.slug),
                    axum::http::StatusCode::FORBIDDEN => ApiError::forbidden(operation.action(), collection),
                    _ => ApiError::busy(e.code()),
                })?;
                let evidence: Arc<dyn core_metadata::UserAuthorization> = Arc::new(VerifiedUser {
                    tenant: scope.id(),
                    user: core_metadata::AuthSubject::User(user.id),
                    platform_admin: granted,
                    via: None,
                    bound: user.bound(),
                    version,
                    amr: identity.amr,
                    pinned: None,
                    prepared: None,
                    view_ceilings: Some(ceilings),
                });
                return Ok((tx, Some(evidence)));
            }
            if !prepares(collection) {
                let mut tx = db
                    .begin_tenant(&scope, self.binding(identity))
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
                // Kn-dev spec p8/25 R12: an entry's assignee sets its status even where the entry
                // sits above their node. The write binds the entry's node; the write hook still
                // judges by the caller's own reach, so nothing but the status may change there.
                if collection == crate::record_entries::RECORD_ENTRIES
                    && operation == core_api::records::Operation::Update
                    && !identity.is_delegated()
                    && !self.at_root(identity)
                    && let (Some(user), Some(entry)) = (identity.user, resource.and_then(|id| Uuid::parse_str(id).ok()))
                    && let Some(binding) = user.binding
                    && let Some(node) =
                        crate::record_entries::assigned_above(&mut tx, entry, user.id, binding.assignment)
                            .await
                            .map_err(|e| ApiError::internal(&e))?
                {
                    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
                    tx = db
                        .begin_tenant(
                            &scope,
                            kn_db::NodeBinding::assigned(node, binding.assignment).with_user(user.id),
                        )
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                }
                if ui_input(collection) {
                    tx.export_write_guard(ExportGuardMode::RowExclusive)
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                    tx.ui_input_shared().await.map_err(|e| ApiError::internal(&e))?;
                    tx.security_metadata_exclusive(scope.id())
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                } else if guards_metadata(collection) {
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
            // Kn-dev spec p9/02 R26: the caller's profile is its bound assignment's, read live.
            let actor:Option<(String,String,Option<Uuid>,bool,i64,String)>=sqlx::query_as("SELECT u.status,u.user_type,(SELECT oa.profile_id FROM org_assignment oa WHERE oa.tenant_id=u.tenant_id AND oa.user_id=u.id AND oa.id=$3 AND oa.status='ACTIVE'),EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=u.tenant_id AND grantee_user_id=u.id AND revoked_at IS NULL),a.revision,t.status FROM platform_user u JOIN authz_revision a ON a.tenant_id=u.tenant_id JOIN tenant t ON t.id=u.tenant_id WHERE u.tenant_id=$1 AND u.id=$2")
        .bind(scope.id().as_uuid()).bind(user.id).bind(user.binding.map(|b| b.assignment)).fetch_optional(preparing.conn()).await.map_err(|e|ApiError::internal(&e))?;
            let Some((status, kind, Some(profile), platform_admin, head, tenant_status)) = actor else {
                return Err(ApiError::unauthorized());
            };
            if status != "ACTIVE" || kind != "INTERNAL" || tenant_status != "ACTIVE" {
                return Err(ApiError::unauthorized());
            }
            let platform_admin = platform_admin && user.binding.is_some_and(|b| b.is_root(scope.id().as_uuid()));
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
            let grantees: Vec<Uuid> = sqlx::query_scalar(GRANTEES)
                .bind(scope.id().as_uuid())
                .fetch_all(preparing.conn())
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let other_usable: i64 = sqlx::query_scalar(OTHER_USABLE)
                .bind(scope.id().as_uuid())
                .fetch_one(preparing.conn())
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let tx_id = preparing.id();
            let completed = CompletedUserWrite {
                preparing,
                target,
                protected,
                remaining,
                tx_id,
            };
            // Kn-dev spec p9/07 R14: the write runs at the caller's binding, so a node admin's
            // writes keep its reach (RLS) and its rules (`node_admin`'s hooks).
            let tx = completed
                .preparing
                .narrow(self.binding(identity))
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let evidence: Arc<dyn core_metadata::UserAuthorization> = Arc::new(VerifiedUser {
                tenant: scope.id(),
                user: core_metadata::AuthSubject::User(user.id),
                platform_admin,
                via: None,
                bound: user.bound(),
                version,
                amr: identity.amr,
                pinned: None,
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
                    footprint: None,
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
            // A run reads records, never a view (kn-dev spec p3/06 C2).
            let (Some(views), Some(user), false) = (&self.views, identity.user, identity.run) else {
                return ViewDecision::Reauthenticate;
            };
            // The view admission proves the caller's own profile: a module acting for the caller
            // renders no view (kn-dev spec p5/01 C11).
            if identity.is_delegated() {
                return ViewDecision::Denied;
            }
            let subject = crate::views::Subject {
                tenant: identity.tenant.id,
                scope: identity.tenant.scope(),
                slug: identity.tenant.slug.clone(),
                user: user.id,
                assignment: user.binding.map(|b| b.assignment),
                // Kn-dev spec p9/05 R17: a watch is admitted as the render is at the binding.
                at_root: user.binding.is_none_or(|b| b.is_root(identity.tenant.id.as_uuid())),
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
        Box::pin(self.identify_caller(head))
    }

    fn preflight(
        &self,
        identity: &Identity,
        collection: &str,
        route: core_api::records::GuestRoute,
    ) -> Result<(), ApiError> {
        use crate::runtime::GuestPreflight;
        if identity.user.is_some() {
            return Ok(());
        }
        let Some(authorization) = &self.authorization else {
            return Err(ApiError::no_credential());
        };
        match authorization.guest_preflight(identity.tenant.id, collection, route) {
            GuestPreflight::Admit => Ok(()),
            GuestPreflight::Refuse => Err(ApiError::no_credential()),
            GuestPreflight::Closed => Err(ApiError::busy("guest authorization snapshot closed")),
        }
    }

    fn query_refused(&self, collection: &str, params: &[(String, String)]) -> Result<(), ApiError> {
        if crate::approvals::is_scoped(collection) {
            crate::approvals::record_path(params)?;
        }
        Ok(())
    }

    fn aggregate_refused(&self, collection: &str, params: &[(String, String)]) -> Result<(), ApiError> {
        // Kn-dev spec p9/13 R7: below the root, through the literal `subtree-admin` operation.
        if collection == crate::node_admin::ORG_NODES && crate::node_admin::admits(collection) {
            crate::node_admin::aggregate_count_only(params)?;
        }
        Ok(())
    }

    fn is_guest(&self, identity: &Identity) -> bool {
        identity.guest
    }

    fn guest_head<'a>(
        &'a self,
        identity: &'a Identity,
        tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let Some(authorization) = &self.authorization else {
                return Err(ApiError::no_credential());
            };
            let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
                .bind(identity.tenant.id.as_uuid())
                .fetch_one(tx.conn())
                .await
                .map_err(|e| ApiError::busy(&e.to_string()))?;
            if authorization.guest_converged(identity.tenant.id, head) {
                Ok(())
            } else {
                Err(ApiError::busy("authorization head above the installed bundle"))
            }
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
                // Kn-dev spec p9/10 R33: the host's node must exist and not be effectively
                // suspended, read in the request's transaction; else the guest is refused as a
                // tenant without guest access is (spec p2/25 C11).
                if let Some(node) = identity.host_node.filter(|_| identity.guest)
                    && !host_node_live(tx, node).await.map_err(|e| ApiError::internal(&e))?
                {
                    return Err(ApiError::no_credential());
                }
                return Ok(if identity.guest {
                    RecordCaller::Guest {
                        tenant: identity.tenant.id,
                    }
                } else {
                    RecordCaller::Anonymous
                });
            };
            let mut read = principal::read_bound(tx, user.id, user.platform_admin, user.bound())
                .await
                .map_err(|e| ApiError::internal(&e))?;
            if let Some(binding) = user.binding {
                let live = match &read {
                    Some(principal) if user.run => run_bound_live(tx, principal, &binding)
                        .await
                        .map_err(|e| ApiError::internal(&e))?,
                    Some(principal) => crate::caller::bound_live(principal, &binding),
                    None => false,
                };
                if !live {
                    read = None;
                }
            }
            // Kn-dev spec p10/19 R1: the audit actor's kind follows the verified credential.
            if let Some(principal) = &mut read {
                principal.credential = identity.amr.map(kn_service::assertion::Amr::as_str);
                // Kn-dev spec p10/14 R48: the request is the target's; the staff user rides along.
                principal.staff = user.staff;
            }
            match (read, user.via) {
                (Some(principal), None) if principal.status == ACTIVE => Ok(RecordCaller::User(Box::new(principal))),
                // Kn-dev spec p5/01 C11: the delegated principal is built once, here.
                (Some(principal), Some(via)) if principal.status == ACTIVE => principal::delegate(tx, principal, via)
                    .await
                    .map_err(|e| ApiError::internal(&e))?
                    .map(|principal| {
                        RecordCaller::User(Box::new(Principal {
                            credential: identity.amr.map(kn_service::assertion::Amr::as_str),
                            ..principal
                        }))
                    })
                    .ok_or_else(|| ApiError::forbidden("act for", "this install")),
                _ => Err(ApiError::unauthorized()),
            }
        })
    }

    fn access<'a>(
        &'a self,
        caller: &'a RecordCaller,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        operation: Operation,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>> {
        // 7.1 and 7.2, and the narrowing hooks of a read: the read scope (spec p2/03 → Access
        // contract).
        Box::pin(async move {
            // Kn-dev spec p9/05 A1, R26: the binding's admission first, so every surface that asks
            // the access stage sees a `root` collection refused below the root.
            let at_root = tx.is_root();
            // Kn-dev spec p9/07 R33: a node admin's literal operation reaches the org tree's
            // collections below the root; every other surface is refused them.
            crate::read_scope::tree_admission(
                at_root || crate::node_admin::admits(collection.name()),
                collection,
                operation,
            )?;
            let scope = match &self.authorization {
                Some(authorization) => {
                    let at = crate::read_scope::Bound::of(tx);
                    crate::read_scope::cedar_access(authorization, caller, collection, operation, at)?
                }
                None => crate::read_scope::access(caller, collection, operation)?,
            };
            // Kn-dev spec p9/03 R20: intersected with every other row condition.
            let max = self
                .settings
                .as_ref()
                .map_or(core_org_tree::REACH_ARRAY_MAX_DEFAULT, |settings| {
                    settings.platform().u64_or(
                        core_org_tree::REACH_ARRAY_MAX_KEY,
                        core_org_tree::REACH_ARRAY_MAX_DEFAULT,
                    )
                });
            let scope = crate::read_scope::with_reach(tx, collection, scope, max).await?;
            // Kn-dev spec p10/11 R25: the defined keys the caller may not read.
            let scope = crate::defined_read::with_denials(tx, caller, collection, scope).await?;
            // Kn-dev spec p9/07 R10, R14, R16, R17: a node admin's reach over the org tree.
            let at = (!tx.is_root()).then(|| (tx.tenant().as_uuid(), tx.node()));
            crate::read_scope::node_admin(at, caller, collection, operation, scope)
        })
    }

    fn label_relationships<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        resources: &'a mut [Value],
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            if crate::approvals::is_scoped(collection.name()) {
                crate::approvals::label_submitters(tx, resources).await?;
            }
            if collection.name() == crate::node_admin::ORG_ASSIGNMENTS {
                crate::node_admin::label_profiles(tx, resources).await?;
            }
            Ok(())
        })
    }

    fn record_scope_of(&self, name: &str) -> Option<core_api::record_scope::RecordPair> {
        match name {
            crate::run_scope::FLOW_RUNS => Some(crate::run_scope::PAIR),
            core_model::RECORD_TRANSITIONS => Some(crate::transition_scope::PAIR),
            crate::record_entries::RECORD_ENTRIES => Some(crate::record_entries::PAIR),
            _ => None,
        }
    }

    fn subject_of<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, Uuid)>, ApiError>> {
        if collection.name() == crate::record_entries::RECORD_ENTRIES {
            return Box::pin(crate::record_entries::subject_of(tx, collection, id));
        }
        Box::pin(crate::transition_scope::subject_of(tx, collection, id))
    }

    fn record_scope<'a>(
        &'a self,
        caller: &'a RecordCaller,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        through: &'a core_api::record_scope::Through<'a>,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>> {
        // Kn-dev spec p3/12 C6: the access stage's record scope of flow runs; kn-dev spec p10/01
        // R28: the scope of a record's transitions.
        if collection.name() == core_model::RECORD_TRANSITIONS {
            return Box::pin(async move { crate::read_scope::transition_record_scope(caller, collection, through) });
        }
        if collection.name() == crate::record_entries::RECORD_ENTRIES {
            return Box::pin(async move { crate::read_scope::entries_record_scope(caller, collection, through) });
        }
        Box::pin(crate::read_scope::run_record_scope(caller, tx, collection, through))
    }

    fn written_scope(&self, _caller: &RecordCaller, collection: &Collection) -> Option<ReadScope> {
        // Kn-dev spec p8/25 R10 to R12: the write was judged by the entry's record, which the
        // writer reads.
        (collection.name() == crate::record_entries::RECORD_ENTRIES)
            .then(|| crate::read_scope::entries_all(collection, collection.authorization_version))
    }

    fn assigned_field(&self, name: &str) -> Option<&'static str> {
        (name == crate::record_entries::RECORD_ENTRIES).then_some("assignee")
    }

    fn assigned_records<'a>(
        &'a self,
        caller: &'a RecordCaller,
        tx: &'a mut TenantTx<'_>,
        user: Uuid,
    ) -> BoxFuture<'a, Result<Vec<(String, Uuid)>, ApiError>> {
        Box::pin(crate::record_entries::assigned(caller, tx, user))
    }

    fn assigned_scope(
        &self,
        caller: &RecordCaller,
        collection: &Collection,
        readable: &[Uuid],
    ) -> Result<ReadScope, ApiError> {
        crate::read_scope::entries_assigned_scope(caller, collection, readable)
    }

    fn own_scope(&self, caller: &RecordCaller, collection: &Collection) -> Result<Option<ReadScope>, ApiError> {
        // Kn-dev spec p8/19 R18, R19: a launcher's own runs.
        match &self.authorization {
            Some(authorization) => crate::read_scope::own_run_scope(authorization, caller, collection),
            None => Ok(None),
        }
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

    fn definition_refused(
        &self,
        caller: &RecordCaller,
        change: &core_api::field_gate::DefinitionChange<'_>,
    ) -> Result<bool, ApiError> {
        let (Some(authorization), RecordCaller::User(principal)) = (&self.authorization, caller) else {
            return Ok(false);
        };
        authorization
            .definition_refused(principal, change.collection, change.id, change.sent)
            .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"))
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
                        .is_some_and(|_| crate::delegated::holds(input, principal, permission))
                })
                .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"));
        }
        Ok(matches!(caller, RecordCaller::User(principal) if principal.has(permission)))
    }

    fn media_guest_create(&self, identity: &Identity, collection: &str, record: Uuid) -> Result<bool, ApiError> {
        let Some(binding) = identity.media_create_binding(collection, record) else {
            return Ok(false);
        };
        // The current policy binding proved Guest API_ACCESS and create access. That proof is
        // valid only while its exact metadata and authorization version remain current.
        if self
            .authorization
            .as_ref()
            .is_some_and(|authorization| authorization.current(identity.tenant.id, binding))
        {
            Ok(true)
        } else {
            Err(ApiError::busy("public media authorization snapshot unavailable"))
        }
    }

    fn setup_history(&self, caller: &RecordCaller) -> Result<bool, ApiError> {
        // Spec p2/19 annex §5, option A: a portal user never reads setup history, whatever its
        // profile holds; anyone else needs `VIEW_SETUP` now.
        match caller {
            RecordCaller::User(principal) if principal.user_type != "PORTAL" => {
                self.permission_result(caller, core_settings::authz::VIEW_SETUP)
            }
            _ => Ok(false),
        }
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

    fn admit_socket(&self, identity: &Identity) -> Result<(), ApiError> {
        match identity.amr {
            Some(kn_service::assertion::Amr::Oidc) => Ok(()),
            // Kn-dev spec p10/15 R13: an app's token opens the socket only when its app is active
            // and has `realtime`; the assertion's `capp` names it.
            Some(kn_service::assertion::Amr::App)
                if identity
                    .app
                    .as_deref()
                    .is_some_and(|client| self.apps.as_ref().is_some_and(|a| a.admits(identity.tenant.id, client))) =>
            {
                Ok(())
            }
            _ => Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "This credential may not open the realtime socket",
            )),
        }
    }

    fn refresh_identity<'a>(&'a self, identity: &'a Identity) -> BoxFuture<'a, Result<Option<Identity>, ApiError>> {
        Box::pin(async move {
            let mut refreshed = identity.clone();
            if let Some(user) = &mut refreshed.user {
                // A run never holds the platform-admin grant (kn-dev spec p3/06 D1).
                if !refreshed.run && user.via.is_none() {
                    user.platform_admin = user.binding.is_some_and(|b| b.is_root(refreshed.tenant.id.as_uuid()))
                        && principal::grant_held(&self.db, refreshed.tenant.id, user.id)
                            .await
                            .map_err(|error| ApiError::busy(&error.to_string()))?;
                }
                self.converged(&refreshed.tenant).await?;
            }
            Ok(Some(refreshed))
        })
    }

    fn ready<'a>(&'a self, identity: &'a Identity) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            // Kn-dev spec p3/06 C3: a run never waits for its tenant's bundle.
            if identity.user.is_some() {
                self.converged_within(&identity.tenant, std::time::Duration::ZERO)
                    .await?;
            }
            Ok(())
        })
    }

    fn borrows(&self, collection: &str) -> bool {
        !prepares(collection) && !ui_input(collection) && !guards_metadata(collection)
    }

    fn group_write_refused(
        &self,
        identity: &Identity,
        collection: &str,
        operation: core_api::records::Operation,
    ) -> Result<(), ApiError> {
        // Kn-dev spec p10/02 R8: the refusals `begin_write` makes before it takes a transaction,
        // for a write that runs in the request's own.
        if identity.run {
            return Err(ApiError::forbidden(operation.action(), collection));
        }
        if identity.is_delegated() && crate::agent_tier::plan_collection(collection) {
            let planned = match operation {
                core_api::records::Operation::Create => Some("createRecord"),
                core_api::records::Operation::Update => Some("patchRecord"),
                core_api::records::Operation::Delete => Some("deleteRecord"),
                core_api::records::Operation::Read => None,
            };
            return Err(crate::agent_tier::collection_needs_approval(collection, planned));
        }
        if identity.is_delegated() && (prepares(collection) || crate::delegated::record_route_refuses(collection)) {
            return Err(ApiError::forbidden(operation.action(), collection));
        }
        Ok(())
    }

    fn principal(&self, identity: &Identity) -> Option<String> {
        // Kn-dev spec p10/02 R16: an idempotency key belongs to the user and the install a
        // delegated request acts through.
        let user = identity.user?.id;
        Some(match identity.via() {
            Some(via) => format!("{user}:{via}"),
            None => user.to_string(),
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
            // A service principal creates no user, so it starts no invitation (spec p4/02 C15a,
            // C18): the create is refused.
            kn_service::assertion::Amr::Service => None,
            // A module acting for a user starts no invitation (kn-dev spec p5/01 C12).
            kn_service::assertion::Amr::Delegated => None,
            // An app acting for a user is held like a PAT (kn-dev spec p5/08 C17).
            kn_service::assertion::Amr::App => Some(core_events::invitations::Initiator::Pat { tenant_id, user_id }),
            // A staff impersonation mints no invitation (kn-dev spec p10/14 R47).
            kn_service::assertion::Amr::Impersonation => None,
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

    fn authorization(
        &self,
        identity: &Identity,
        caller: &RecordCaller,
    ) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
        let authorization = self.authorization.as_ref()?;
        match caller {
            RecordCaller::User(principal) => verified_evidence(authorization, principal, identity.amr),
            RecordCaller::Guest { tenant } => guest_evidence(authorization, *tenant),
            RecordCaller::Anonymous => None,
        }
    }

    fn authorization_converging(&self, caller: &RecordCaller) -> bool {
        let judged = match caller {
            RecordCaller::User(principal) => principal.status == ACTIVE,
            RecordCaller::Guest { .. } => true,
            RecordCaller::Anonymous => false,
        };
        judged && self.authorization.is_some()
    }

    /// Kn-dev spec p9/06 R57–R60: the request's rows judged against its binding, in a write
    /// transaction bound as the read was. A run's or a module call's own reads write nothing
    /// (R60); `audit.ancestor-reads` `off` skips it (R59). A refused enqueue is the read's answer.
    fn ancestor_read<'a>(
        &'a self,
        identity: &'a Identity,
        pipeline: &'a core_metadata::Pipeline,
        rows: core_api::records::NodeRows,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let tenant = identity.tenant.id;
            // Rows only at the binding's own node: nothing to judge, no transaction.
            let node = identity
                .user
                .and_then(|user| user.binding)
                .map_or(tenant.as_uuid(), |binding| binding.node);
            if identity.run || rows.nodes.iter().all(|row| *row == node) {
                return Ok(());
            }
            let max_nodes = match &self.settings {
                Some(settings) => {
                    let view = settings
                        .tenant(tenant)
                        .await
                        .map_err(|e| ApiError::busy(&e.to_string()))?;
                    let switch = view.get::<String>(crate::audit::ANCESTOR_READS).ok();
                    if !crate::audit::enabled(switch.as_deref()) {
                        return Ok(());
                    }
                    crate::audit::max_nodes(
                        settings
                            .platform()
                            .u64_or(crate::audit::ANCESTOR_READS_MAX_NODES, crate::audit::DEFAULT_MAX_NODES),
                    )
                }
                None => crate::audit::max_nodes(crate::audit::DEFAULT_MAX_NODES),
            };
            let mut tx = self
                .db
                .begin_tenant(&identity.tenant.scope(), self.binding(identity))
                .await
                .map_err(|e| ApiError::busy(&e.to_string()))?;
            let reader = crate::audit::Reader {
                actor: rows.actor.as_ref(),
                correlation: rows.correlation.as_deref(),
                client: rows.client.as_ref(),
            };
            let emitter = pipeline.emitter();
            // Fails closed: an event that is due and no audit log to take it is a `503`.
            let receipt = match emitter.audit() {
                Some(queue) => {
                    crate::audit::ancestor_read(&mut tx, queue, reader, &rows.collection, &rows.nodes, max_nodes)
                        .await?
                }
                None => {
                    if !crate::audit::below(&mut tx, &rows.nodes).await?.is_empty() {
                        return Err(ApiError::busy("the audit log is not wired"));
                    }
                    None
                }
            };
            match receipt {
                Some(receipt) => {
                    emitter
                        .outbox()
                        .commit(tx, vec![receipt])
                        .await
                        .map_err(|e| ApiError::busy(&e.to_string()))?;
                }
                None => tx.rollback().await.map_err(|e| ApiError::busy(&e.to_string()))?,
            }
            Ok(())
        })
    }

    /// Kn-dev spec p10/19 R12: the record-read touch of a get by a profile marked
    /// `reads-and-writes`, coalesced per `audit.touch.read-window-seconds`.
    fn record_read<'a>(
        &'a self,
        identity: &'a Identity,
        pipeline: &'a core_metadata::Pipeline,
        rows: core_api::records::NodeRows,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let (Some(touch), Some(actor)) = (rows.touch, rows.actor.as_ref()) else {
                return Ok(());
            };
            if identity.run {
                return Ok(());
            }
            let tenant = identity.tenant.id;
            let (min, max, default) = core_metadata::touch::READ_WINDOW_BOUNDS;
            let seconds = match &self.settings {
                Some(settings) => settings
                    .tenant(tenant)
                    .await
                    .map_err(|e| ApiError::busy(&e.to_string()))?
                    .u64_or(core_metadata::touch::READ_WINDOW, default),
                None => default,
            }
            .clamp(min, max);
            let emitter = pipeline.emitter();
            // Fails closed: a touch that is due and no audit log to take it is a `503`.
            let Some(queue) = emitter.audit() else {
                return Err(ApiError::busy("the audit log is not wired"));
            };
            let mut tx = self
                .db
                .begin_tenant(&identity.tenant.scope(), self.binding(identity))
                .await
                .map_err(|e| ApiError::busy(&e.to_string()))?;
            let pending = match core_metadata::touch::record_read(
                queue,
                &mut tx,
                actor,
                touch,
                &rows.collection,
                rows.correlation.as_deref(),
                rows.client.as_ref(),
                seconds,
            )
            .await
            {
                Ok(pending) => pending,
                Err(error) => {
                    let _ = tx.rollback().await;
                    return Err(ApiError::from(error));
                }
            };
            emitter
                .outbox()
                .commit(tx, pending)
                .await
                .map_err(|e| ApiError::busy(&e.to_string()))?;
            Ok(())
        })
    }

    fn actor(&self, caller: &RecordCaller) -> Option<Actor> {
        match caller {
            RecordCaller::User(principal) => Some(Actor::User {
                tenant_id: principal.tenant_id,
                user_id: principal.user_id,
                // Kn-dev spec p10/14 R48: `changedVia` is the staff user on an impersonation.
                via: principal.via().or(principal.staff.map(|staff| staff.actor)),
                credential: match principal.staff {
                    Some(staff) if staff.read_only => Some(core_metadata::Amr::ImpersonationReadOnly),
                    _ => principal.credential.and_then(core_metadata::Amr::of_name),
                },
            }),
            RecordCaller::Guest { tenant } => Some(Actor::Guest { tenant_id: *tenant }),
            RecordCaller::Anonymous => None,
        }
    }
}

/// Kn-dev spec p9/10 R33: whether a custom host's node exists and is not effectively suspended
/// (01 R14), in the request's own transaction.
async fn host_node_live(tx: &mut TenantTx<'_>, node: Uuid) -> Result<bool, sqlx::Error> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2)")
        .bind(tx.tenant().as_uuid())
        .bind(node)
        .fetch_one(tx.conn())
        .await?;
    Ok(exists && !core_org_tree::effectively_suspended(tx, node).await?)
}

/// A guest's evidence, from the same private constructor: the tenant and the bundle's version.
fn guest_evidence(
    authorization: &crate::runtime::TenantAuthorization,
    tenant: kn_db::TenantId,
) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
    use core_query::CollectionSnapshotSource as _;
    let snapshot = authorization.snapshot(tenant)?;
    Some(Arc::new(VerifiedUser {
        tenant,
        user: core_metadata::AuthSubject::Guest,
        platform_admin: false,
        via: None,
        bound: Bound::Unbound,
        version: snapshot.version,
        amr: None,
        pinned: None,
        prepared: None,
        view_ceilings: None,
    }))
}

/// Only trusted gate code calls this after verifying the signed-in caller. No HTTP body or
/// token permission boolean is an input to this nonserialized evidence constructor.
pub(crate) fn verified_evidence(
    authorization: &crate::runtime::TenantAuthorization,
    principal: &Principal,
    amr: Option<kn_service::assertion::Amr>,
) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
    use core_query::CollectionSnapshotSource as _;
    if principal.status != ACTIVE {
        return None;
    }
    let snapshot = authorization.snapshot(principal.tenant_id)?;
    Some(Arc::new(VerifiedUser {
        tenant: principal.tenant_id,
        user: core_metadata::AuthSubject::User(principal.user_id),
        platform_admin: principal.platform_admin,
        via: principal.via(),
        bound: principal
            .assignment
            .as_ref()
            .map_or(Bound::Unbound, |a| Bound::Assignment(a.id)),
        version: snapshot.version,
        amr,
        pinned: Some(Pinned::of(principal)),
        prepared: None,
        view_ceilings: None,
    }))
}

/// [`UserWritePlan::for_apply`] then [`apply_evidence`], for tests that drive a real preparation.
#[cfg(any(test, feature = "testing"))]
pub async fn testing_apply_evidence(
    preparing: &mut kn_db::SecurityPreparingTx<'_>,
    principal: &Principal,
    version: core_model::AuthorizationVersion,
    amr: Option<kn_service::assertion::Amr>,
    touched: Vec<String>,
    touches_administrators: bool,
) -> Result<Arc<dyn core_metadata::UserAuthorization>, WriteError> {
    let plan = UserWritePlan::for_apply(preparing, principal.tenant_id, touched, touches_administrators).await?;
    Ok(apply_evidence(principal, version, amr, plan, None))
}

/// The evidence of an apply (spec p2/31 R30): the principal the coordinator read under its locks,
/// the version it admitted at, the mixed plan of [`UserWritePlan::for_apply`] and the view
/// ceilings observed under the same locks ([`crate::views::apply_ceilings`]). Only the
/// coordinator calls this. Every hook of the apply decides on this principal, never on a read in
/// the transaction, so a consented `selfLockout` does not refuse the steps after it (R37).
pub(crate) fn apply_evidence(
    principal: &Principal,
    version: core_model::AuthorizationVersion,
    amr: Option<kn_service::assertion::Amr>,
    plan: UserWritePlan,
    view_ceilings: Option<core_metadata::ViewCeilings>,
) -> Arc<dyn core_metadata::UserAuthorization> {
    Arc::new(VerifiedUser {
        tenant: principal.tenant_id,
        user: core_metadata::AuthSubject::User(principal.user_id),
        platform_admin: principal.platform_admin,
        via: principal.via(),
        bound: principal
            .assignment
            .as_ref()
            .map_or(Bound::Unbound, |a| Bound::Assignment(a.id)),
        version,
        amr,
        pinned: Some(Pinned::of(principal)),
        prepared: Some(plan),
        view_ceilings,
    })
}

/// A reset's evidence (spec p2/41 → Reset): the caller [`crate::views::Views::begin_write`]
/// proved, with the ceilings it observed under the same fences, as a `ui-views` write's.
pub(crate) fn reset_evidence(
    tenant: kn_db::TenantId,
    user: Uuid,
    platform_admin: bool,
    version: core_model::AuthorizationVersion,
    amr: Option<kn_service::assertion::Amr>,
    ceilings: core_metadata::ViewCeilings,
) -> Arc<dyn core_metadata::UserAuthorization> {
    Arc::new(VerifiedUser {
        tenant,
        user: core_metadata::AuthSubject::User(user),
        platform_admin,
        via: None,
        bound: Bound::Root,
        version,
        amr,
        pinned: None,
        prepared: None,
        view_ceilings: Some(ceilings),
    })
}

#[derive(Debug)]
pub(crate) struct VerifiedUser {
    tenant: kn_db::TenantId,
    user: core_metadata::AuthSubject,
    platform_admin: bool,
    /// The install principal a delegated request acts through (kn-dev spec p5/01 C11): every
    /// re-read of the caller in the write applies the delegation again.
    via: Option<Uuid>,
    /// The assignment every re-read of the caller binds to (kn-dev spec p9/02 R26).
    bound: Bound,
    version: core_model::AuthorizationVersion,
    amr: Option<kn_service::assertion::Amr>,
    pinned: Option<Pinned>,
    prepared: Option<UserWritePlan>,
    view_ceilings: Option<core_metadata::ViewCeilings>,
}

/// The authority a caller was admitted with.
#[derive(Debug)]
struct Pinned {
    principal: Principal,
    permissions: std::collections::BTreeSet<String>,
}

impl Pinned {
    fn of(principal: &Principal) -> Self {
        Self {
            principal: principal.clone(),
            permissions: principal.granted().map(str::to_owned).collect(),
        }
    }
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
    pub(crate) grantees: Vec<Uuid>,
    other_usable: i64,
    profile_write: bool,
    enforce_minimum: bool,
    /// A mixed plan's whole footprint, by type; `None` on the single-user and grant plans.
    footprint: Option<BTreeSet<String>>,
}

impl UserWritePlan {
    /// An apply's mixed plan (spec p2/31 R22, §7): `touched` is every type the plan writes,
    /// cascade members included. Call it on the coordinator's preparation, before narrowing. With
    /// `touches_administrators` it takes the administrator lock and reads the administrator facts
    /// under it: without that lock they could move before the commit, and
    /// `check_security_commit` then only checks the transaction. A plan that writes `users` must
    /// set it, since each write decides on who holds the grant.
    pub(crate) async fn for_apply(
        preparing: &mut kn_db::SecurityPreparingTx<'_>,
        tenant: kn_db::TenantId,
        touched: impl IntoIterator<Item = String>,
        touches_administrators: bool,
    ) -> Result<Self, WriteError> {
        let mut footprint: BTreeSet<String> = touched.into_iter().collect();
        // What the steps' hooks write besides. Without the lock no such step is in the plan: its
        // `touchesAdministrators` would be true.
        if touches_administrators {
            let companions: Vec<String> = footprint
                .iter()
                .flat_map(|kind| core_metadata::store::companion_writes(kind))
                .map(|kind| (*kind).to_owned())
                .collect();
            footprint.extend(companions);
        }
        if footprint.contains("users") && !touches_administrators {
            return Err(WriteError::Internal(
                "an apply that writes users needs the administrator lock".into(),
            ));
        }
        let (grantees, other_usable) = if touches_administrators {
            crate::grant::lock(preparing.conn()).await?;
            let grantees = sqlx::query_scalar(GRANTEES)
                .bind(tenant.as_uuid())
                .fetch_all(preparing.conn())
                .await?;
            let other_usable = sqlx::query_scalar(OTHER_USABLE)
                .bind(tenant.as_uuid())
                .fetch_one(preparing.conn())
                .await?;
            (grantees, other_usable)
        } else {
            (Vec::new(), 0)
        };
        Ok(Self {
            tenant,
            target: None,
            protected: false,
            // Each write of a mixed plan cannot judge the last administrator: the commit check
            // reads the whole result instead.
            remaining: i64::MAX,
            tx_id: preparing.id(),
            grantees,
            other_usable,
            profile_write: true,
            enforce_minimum: touches_administrators,
            footprint: Some(footprint),
        })
    }

    /// Whether this plan may write `collection`, row `id`.
    fn permits(&self, collection: &str, id: Option<Uuid>) -> bool {
        if let Some(footprint) = &self.footprint {
            return footprint.contains(collection);
        }
        if self.profile_write {
            // Kn-dev spec p9/02 R8: an `org-assignments` write is prepared as a profile write is
            // (the admin lock, the commit's minimum); its own hook decides C23.
            matches!(
                collection,
                "profiles"
                    | "profile-system-permissions"
                    | "profile-object-permissions"
                    | "profile-field-permissions"
                    | "org-assignments"
            )
        } else {
            collection == "users" && self.target == id
        }
    }

    /// Whether `user` holds the grant, if this plan may write that user.
    pub(crate) fn protects(&self, user: Uuid) -> Option<bool> {
        match &self.footprint {
            Some(footprint) => footprint.contains("users").then(|| self.grantees.contains(&user)),
            None => (self.target == Some(user)).then_some(self.protected),
        }
    }
}

pub(crate) fn user_write_plan(evidence: &dyn core_metadata::UserAuthorization) -> Option<&UserWritePlan> {
    trusted_evidence(evidence)?.prepared.as_ref()
}

pub(crate) fn trusted_evidence(evidence: &dyn core_metadata::UserAuthorization) -> Option<&VerifiedUser> {
    (evidence as &dyn std::any::Any).downcast_ref::<VerifiedUser>()
}

impl VerifiedUser {
    /// Whether this evidence is `user`'s of `tenant`.
    pub(crate) fn is_user(&self, tenant: kn_db::TenantId, user: Uuid) -> bool {
        self.tenant == tenant && self.user == core_metadata::AuthSubject::User(user)
    }

    /// How the caller signed in; a missing `amr` is a PAT.
    pub(crate) fn amr_of(&self) -> core_metadata::Amr {
        core_metadata::UserAuthorization::amr(self)
    }

    /// The permissions pinned at admission, if any.
    pub(crate) fn pinned_held(&self) -> Option<BTreeSet<String>> {
        self.pinned.as_ref().map(|pinned| pinned.permissions.clone())
    }

    /// The verified platform-admin fact.
    pub(crate) fn is_platform_admin(&self) -> bool {
        self.platform_admin
    }

    /// The install principal a delegated request acts through (kn-dev spec p5/01 C11).
    pub(crate) fn via(&self) -> Option<Uuid> {
        self.via
    }

    /// The caller of this evidence as `tx` has it now: [`principal::read_caller`], so a delegated
    /// request's re-read is two-sided again (kn-dev spec p5/01 C11). `None` for a missing caller
    /// or a delegation that no longer holds.
    pub(crate) async fn read_principal(
        &self,
        tx: &mut TenantTx<'_>,
        user: Uuid,
    ) -> Result<Option<Principal>, sqlx::Error> {
        principal::read_caller(tx, user, self.platform_admin, self.via, self.bound).await
    }
}

impl core_metadata::UserAuthorization for VerifiedUser {
    fn tenant(&self) -> kn_db::TenantId {
        self.tenant
    }
    fn user(&self) -> core_metadata::AuthSubject {
        self.user
    }
    fn platform_admin(&self) -> bool {
        self.platform_admin
    }
    fn authorization_version(&self) -> core_model::AuthorizationVersion {
        self.version
    }
    fn amr(&self) -> core_metadata::Amr {
        match self.amr {
            Some(kn_service::assertion::Amr::Oidc) => core_metadata::Amr::Oidc,
            Some(kn_service::assertion::Amr::Service) => core_metadata::Amr::Service,
            Some(kn_service::assertion::Amr::Delegated) => core_metadata::Amr::Delegated,
            Some(kn_service::assertion::Amr::App) => core_metadata::Amr::App,
            Some(kn_service::assertion::Amr::Impersonation) => core_metadata::Amr::Impersonation,
            Some(kn_service::assertion::Amr::Pat) | None => core_metadata::Amr::Pat,
        }
    }
    fn pinned_permissions(&self) -> Option<&BTreeSet<String>> {
        self.pinned.as_ref().map(|pinned| &pinned.permissions)
    }
    fn view_ceilings(&self) -> Option<&core_metadata::ViewCeilings> {
        self.view_ceilings.as_ref()
    }
    fn permits_security_write(&self, collection: &str, id: Option<Uuid>) -> bool {
        self.prepared.as_ref().is_none_or(|plan| plan.permits(collection, id))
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
            let operation = operation(access);
            let collection = context.collection;
            let refused = || WriteError::Forbidden(forbidden_detail(operation.action(), collection.name()));
            if matches!(context.actor, Actor::Guest { .. }) {
                // A guest holds nothing on a system collection (spec p2/25 C10).
                return if collection.origin == core_model::Origin::User {
                    Ok(())
                } else {
                    Err(refused())
                };
            }
            let Actor::User { tenant_id, user_id, .. } = context.actor else {
                return Ok(());
            };
            let Some(names) = needed(collection, operation) else {
                return Ok(());
            };
            if tx.tenant() != Some(*tenant_id) {
                return Err(refused());
            }
            if context.pipeline.apply().is_some() {
                let pinned = context.user_authorization.and_then(|e| e.pinned_permissions());
                return match pinned {
                    Some(held) if admits(Some(names), |name| held.contains(name)) => Ok(()),
                    _ => Err(refused()),
                };
            }
            // Kn-dev spec p5/01 C11: a delegated write needs the permission on both sides. The
            // pinned set is the intersection admission built; the stored read below is the
            // caller's side as the transaction has it.
            let delegated = context.user_authorization.and_then(trusted_evidence).map_or(
                context
                    .user_authorization
                    .is_some_and(|e| e.amr() == core_metadata::Amr::Delegated),
                |evidence| evidence.via.is_some(),
            );
            if delegated {
                let pinned = context.user_authorization.and_then(|e| e.pinned_permissions());
                if !pinned.is_some_and(|held| admits(Some(names), |name| held.contains(name))) {
                    return Err(refused());
                }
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

/// core-query's cascade authority (spec p2/25 → Cascades): the bundle's decisions on each collection
/// of a plan, for the caller the request's evidence names. No trusted evidence denies everything.
#[derive(Debug)]
pub struct BundleCascadeAuthority(pub Arc<crate::runtime::TenantAuthorization>);

impl core_query::cascade::CascadeAuthority for BundleCascadeAuthority {
    fn decide<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        evidence: Option<&'a dyn core_metadata::UserAuthorization>,
        asks: &'a [(&'a Collection, core_query::cascade::CascadeAction)],
    ) -> BoxFuture<'a, Result<Vec<core_query::cascade::CascadeScope>, core_query::EngineError>> {
        use core_query::cascade::{CascadeAction, CascadeScope};
        Box::pin(async move {
            let Some(evidence) = evidence.and_then(trusted_evidence) else {
                return Ok(vec![CascadeScope::Deny; asks.len()]);
            };
            let core_metadata::AuthSubject::User(user) = evidence.user else {
                return Ok(vec![CascadeScope::Deny; asks.len()]);
            };
            let principal = evidence
                .read_principal(tx, user)
                .await
                .map_err(core_query::EngineError::internal)?;
            let Some(principal) = principal else {
                return Ok(vec![CascadeScope::Deny; asks.len()]);
            };
            let subject = crate::compiler::Subject::User(&principal);
            let mut answers = Vec::with_capacity(asks.len());
            for (collection, action) in asks {
                let unavailable = || core_query::EngineError::Busy("authorization snapshot unavailable".into());
                let module_written = self
                    .0
                    .module_written(evidence.tenant, evidence.version, collection)
                    .ok_or_else(unavailable)?;
                if cascade_unclamped(collection) || module_written {
                    answers.push(CascadeScope::All);
                    continue;
                }
                let action = match action {
                    CascadeAction::Delete => crate::access::Action::Delete,
                    CascadeAction::Edit => crate::access::Action::Edit,
                };
                let decided = self
                    .0
                    .row_decision(evidence.tenant, subject, evidence.version, collection, action)
                    .ok_or_else(unavailable)?;
                answers.push(match decided {
                    crate::compiler::Decision::All(_) => CascadeScope::All,
                    crate::compiler::Decision::Deny => CascadeScope::Deny,
                    crate::compiler::Decision::Conditions(condition) => {
                        match crate::read_scope::owner_condition(collection, &condition) {
                            Some(condition) => CascadeScope::Rows(vec![condition]),
                            None => CascadeScope::Deny,
                        }
                    }
                });
            }
            Ok(answers)
        })
    }
}

/// Whether a cascade's member in `collection` skips the bundle's decision (kn-dev spec p4/13 C2):
/// a core-package collection `writableBy: modules` clamps its callers' writes, and a cascade is not
/// a caller's write. The deleting caller's own grant on the row that caused it (a user) was judged
/// at the root; the member (that user's entitlements) goes with it. A user collection
/// `writableBy: module` (spec p4/12 C32) is the same case, read from the bundle's `writers`
/// ([`crate::runtime::TenantAuthorization::module_written`]): a mailbox's threads go with it
/// (spec p6/05 R1).
pub(crate) fn cascade_unclamped(collection: &Collection) -> bool {
    collection.spec.writable_by == Some(core_model::WritableBy::Modules)
}

/// The user principal of a hook's write and the bundle stamp its gate evidence names, read like
/// [`CedarPermission`] reads it: the pinned principal under an apply, else the user as `tx` has it
/// (kn-dev spec p3/11: the approvals hooks). `None` for a platform writer; a guest, a platform
/// administrator and missing or mismatched evidence are `403`.
pub(crate) async fn writer_of(
    context: &HookContext<'_>,
    tx: &mut TenantTx<'_>,
) -> Result<Option<(Principal, core_model::AuthorizationVersion)>, WriteError> {
    let forbidden = || WriteError::Forbidden(forbidden_detail("write", context.collection.name()));
    let (tenant_id, user) = match context.actor {
        Actor::Platform(_) => return Ok(None),
        Actor::User { tenant_id, user_id, .. } => (*tenant_id, *user_id),
        Actor::Guest { .. } | Actor::PlatformAdmin { .. } => return Err(forbidden()),
    };
    let evidence = context
        .user_authorization
        .and_then(trusted_evidence)
        .ok_or_else(forbidden)?;
    if evidence.tenant != tenant_id
        || evidence.user != core_metadata::AuthSubject::User(user)
        || tx.tenant() != tenant_id
    {
        return Err(forbidden());
    }
    if context.pipeline.apply().is_some() {
        let pinned = evidence.pinned.as_ref().ok_or_else(forbidden)?;
        return Ok(Some((pinned.principal.clone(), evidence.version)));
    }
    let principal = evidence
        .read_principal(tx, user)
        .await
        .map_err(WriteError::Database)?
        .ok_or_else(forbidden)?;
    Ok(Some((principal, evidence.version)))
}

/// [`in_owner_scope`], for the approvals authority.
pub(crate) fn owner_scoped(
    collection: &Collection,
    stored: Option<&Record>,
    condition: &crate::compiler::OwnerCondition,
) -> bool {
    in_owner_scope(collection, stored, condition)
}

/// Whether a narrowed write reaches `stored`: the guard of a write that reached `Pipeline` without
/// the engine's early check, as a cascade's does (spec p2/25 → Writes). One rule, `in_scope`.
fn in_owner_scope(
    collection: &Collection,
    stored: Option<&Record>,
    condition: &crate::compiler::OwnerCondition,
) -> bool {
    let Some(condition) = crate::read_scope::owner_condition(collection, condition) else {
        return false;
    };
    stored.is_some_and(|stored| core_query::scope::in_scope(stored, std::slice::from_ref(&condition)))
}

/// Whether this update is a cascade's clear of references still pointing into its deleted set
/// (spec p2/25 → Cascades).
fn cascade_clear(context: &HookContext<'_>, stored: Option<&Record>, body: Option<&Record>) -> bool {
    let (Some(stored), Some(body), Some(entry)) = (
        stored,
        body,
        context.admissions.and_then(|a| a.entry(context.collection.name())),
    ) else {
        return false;
    };
    entry.is_cascade_clear(stored, body)
}

/// The collection and the caller's authorization were resolved at different generations: a
/// replica still converging after a change. Retry, never a denial. An apply's evidence is pinned
/// at admission, under the locks, and its own writes move the revision: its stamp is the
/// authority, so a write after the apply's own bump is not converging (spec p2/31 → Hazards).
fn reads_as_converging(
    apply: bool,
    resolved: Option<core_model::AuthorizationVersion>,
    stamp: core_model::AuthorizationVersion,
) -> bool {
    !apply && resolved.is_some_and(|resolved| resolved != stamp)
}

/// Production write hook, bound explicitly after service authorization wiring. Every user
/// write (including nested writes) requires gate-created request evidence and current user
/// identity in the write transaction. Trusted existing actors retain their separate contract.
///
/// Kn-dev spec p8/19 R5–R12: a user the bundle refuses the create of `flow-runs` may still
/// launch a flow that names their profile; [`crate::flow_launch::decide`] judges that launch here,
/// in the write's transaction, with the settings for R12's cap.
pub struct CedarPermission(pub Arc<crate::runtime::TenantAuthorization>, pub kn_settings::Settings);

impl std::fmt::Debug for CedarPermission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CedarPermission").finish_non_exhaustive()
    }
}

impl CedarPermission {
    /// C24 and C22's backstop (spec p2/25 → Create): for each reference the write sets or changes,
    /// the target must be one the caller may hang a row on. A `MASTER_DETAIL` parent or a `required`
    /// `LOOKUP` on an owner-scoped collection must be in the writer's edit scope, which a guest
    /// never is; a guest also uses no reference into a collection it cannot read. Each refusal has
    /// the body of a missing target and returns alone, before any query of a target it refuses.
    async fn check_targets(
        &self,
        tx: &mut Tx<'_, '_>,
        context: &HookContext<'_>,
        subject: crate::compiler::Subject<'_>,
        stamp: core_model::AuthorizationVersion,
        stored: Option<&Record>,
        body: &Record,
    ) -> Result<(), WriteError> {
        let guest = matches!(subject, crate::compiler::Subject::Guest);
        let Some(tenant) = tx.tenant() else {
            return Ok(());
        };
        let converging = || WriteError::Unavailable {
            code: "DATABASE_BUSY",
            detail: "Authorization is converging; retry shortly".into(),
            retry_after_secs: 1,
        };
        for field in &context.collection.fields {
            let (Some(target), Some(Value::String(value))) = (field.target(), body.get(field.name())) else {
                continue;
            };
            if stored.is_some_and(|stored| stored.get(field.name()) == body.get(field.name())) {
                continue;
            }
            let bound = field.required || field.on_delete() == core_model::spec::OnDelete::Cascade;
            if !bound && !guest {
                continue;
            }
            let refused = || {
                WriteError::Validation(vec![core_metadata::validate::missing_reference_error(
                    context.collection,
                    field.name(),
                    target,
                    value,
                )])
            };
            let decided = self
                .0
                .target_decision(tenant, subject, stamp, target)
                .ok_or_else(converging)?;
            let Some(decided) = decided else {
                // Not a collection of this bundle: nothing a scope could cover.
                if guest {
                    return Err(refused());
                }
                continue;
            };
            if guest && !decided.read {
                return Err(refused());
            }
            if !bound {
                continue;
            }
            match decided.edit {
                crate::compiler::Decision::All(_) => {}
                crate::compiler::Decision::Deny if decided.collection.spec.owner.is_none() => {}
                // Kn-dev spec p6/02 C7b: the target's owner scope does not narrow its custodian, so
                // its row is one the custodian hangs a row on as on an unscoped collection's.
                crate::compiler::Decision::Deny if decided.custodian => {}
                crate::compiler::Decision::Deny => return Err(refused()),
                crate::compiler::Decision::Conditions(condition) => {
                    let Ok(id) = Uuid::parse_str(value) else {
                        continue;
                    };
                    let row = core_metadata::store::find(tx, &decided.collection, id, false).await?;
                    if row.is_some() && !in_owner_scope(&decided.collection, row.as_ref(), &condition) {
                        return Err(refused());
                    }
                }
            }
        }
        Ok(())
    }
}

impl AccessHook for CedarPermission {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let (tenant_id, user) = match context.actor {
                Actor::User { tenant_id, user_id, .. } => (tenant_id, Some(*user_id)),
                Actor::Guest { tenant_id } => (tenant_id, None),
                _ => return Ok(()),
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
            let named = match user {
                Some(user) => core_metadata::AuthSubject::User(user),
                None => core_metadata::AuthSubject::Guest,
            };
            if evidence.tenant != *tenant_id || evidence.user != named || tx.tenant() != Some(*tenant_id) {
                return Err(deny("evidence-mismatch"));
            }
            let stamp = evidence.version;
            let apply = context.pipeline.apply().is_some();
            if reads_as_converging(apply, context.collection.authorization_version, stamp) {
                return Err(converging());
            }
            let Tx::Tenant(tenant_tx) = &mut *tx else {
                return Err(deny("not-tenant-tx"));
            };
            let read;
            let principal = if apply {
                Some(
                    &evidence
                        .pinned
                        .as_ref()
                        .ok_or_else(|| deny("no-pinned-principal"))?
                        .principal,
                )
            } else {
                read = match user {
                    Some(user) => Some(
                        evidence
                            .read_principal(tenant_tx, user)
                            .await
                            .map_err(WriteError::Database)?
                            .ok_or_else(|| deny("principal-missing"))?,
                    ),
                    None => None,
                };
                read.as_ref()
            };
            let action = match access {
                Access::Create => crate::access::Action::Create,
                Access::Update => crate::access::Action::Edit,
                Access::Delete => crate::access::Action::Delete,
            };
            // Kn-dev spec p8/25 R10 to R13: an entry has no grants of its own; its record decides.
            if context.collection.name() == crate::record_entries::RECORD_ENTRIES && !apply {
                let (Some(principal), false) = (principal, context.in_cascade) else {
                    return Err(deny("policy"));
                };
                if !principal.has("API_ACCESS") {
                    return Err(deny("policy"));
                }
                let assignment = match evidence.bound {
                    Bound::Root => None,
                    Bound::Assignment(id) => Some(id),
                    Bound::Unbound => return Err(deny("unbound")),
                };
                return crate::record_entries::judge(
                    &self.0, &context, tx, principal, assignment, stamp, access, stored, body,
                )
                .await;
            }
            // Kn-dev spec p11/02 R10, R12: whose row it is decides, not a grant.
            if let Some(principal) = principal
                && let Some(judged) = crate::sharing::judge(&context, tx, principal, access, stored, body).await
            {
                judged?;
                let subject = crate::compiler::Subject::User(principal);
                return match body {
                    Some(body) => self.check_targets(tx, &context, subject, stamp, stored, body).await,
                    None => Ok(()),
                };
            }
            let subject = principal.map_or(crate::compiler::Subject::Guest, crate::compiler::Subject::User);
            // Kn-dev spec p4/13 C2, p6/05 R1: a cascade is no caller's write. On a collection only
            // module principals write (`writableBy: module` or `modules`), a delete or a reference
            // clear a cascade implies goes with the record the caller was judged on; the cascade
            // authority judged the plan whole first (`BundleCascadeAuthority`).
            let cascade = match access {
                Access::Delete => context.in_cascade,
                Access::Update => cascade_clear(&context, stored, body),
                Access::Create => false,
            };
            if cascade {
                match self.0.module_written(*tenant_id, stamp, context.collection) {
                    Some(true) => return Ok(()),
                    Some(false) => {}
                    None => return Err(converging()),
                }
            }
            match self
                .0
                .row_decision(*tenant_id, subject, stamp, context.collection, action)
            {
                Some(crate::compiler::Decision::All(_)) => {}
                Some(crate::compiler::Decision::Conditions(condition)) => {
                    let exempt = cascade_clear(&context, stored, body);
                    if !exempt && !in_owner_scope(context.collection, stored, &condition) {
                        return Err(WriteError::NotFound);
                    }
                }
                Some(crate::compiler::Decision::Deny) => {
                    // Kn-dev spec p8/19 R5–R12: a member's launch, never under an apply.
                    let (Access::Create, Some(principal), Some(body), false) = (access, principal, body, apply) else {
                        return Err(deny("policy"));
                    };
                    if context.collection.name() != crate::flow_launch::FLOW_RUNS {
                        return Err(deny("policy"));
                    }
                    let reach = self
                        .0
                        .with_input(*tenant_id, |input| crate::flow_launch::reach(input, principal))
                        .ok_or_else(converging)?;
                    let cap = self
                        .1
                        .tenant(*tenant_id)
                        .await
                        .unwrap_or_else(|_| self.1.platform())
                        .u64_or(
                            crate::flow_launch::MAX_ACTIVE_KEY,
                            crate::flow_launch::DEFAULT_MAX_ACTIVE,
                        );
                    let Tx::Tenant(tenant_tx) = &mut *tx else {
                        return Err(deny("not-tenant-tx"));
                    };
                    let input = context.pipeline.input_only(crate::flow_launch::FLOW_RUNS);
                    crate::flow_launch::decide(
                        tenant_tx,
                        principal,
                        &reach,
                        body,
                        input,
                        &context.collection.prefixes,
                        cap,
                    )
                    .await?;
                    // The run's own hooks go on; a launch names no reference a member hangs on.
                    return Ok(());
                }
                None => return Err(converging()),
            }
            let Some(body) = body else {
                return Ok(());
            };
            self.check_targets(tx, &context, subject, stamp, stored, body).await
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Decides on the caller's own principal, never on a stored value of the row.
        Vec::new()
    }
}

impl RecordGate {
    /// Step 2: the identity. A binding below the root passes only where core's tree gate admitted
    /// the request (kn-dev spec p9/04 R14, R15: `Authenticator::tenant` refuses it otherwise,
    /// `403 ORG_NODE_NOT_ENFORCED` before anything is read).
    async fn identify_caller(&self, head: &RequestHead) -> Result<Identity, ApiError> {
        let (tenant, assertion) = self.auth.tenant(head).map_err(refusal)?;
        // The grant is read here, before step 4 opens the request's transaction: reading it
        // while that transaction holds a pooled connection would take a second one, and
        // as many concurrent requests as the pool has connections would each wait for a
        // second until the acquire timeout.
        let via = crate::caller::delegated_via(&assertion).map_err(refusal)?;
        let staff = crate::caller::impersonation_staff(&assertion).map_err(refusal)?;
        let user = match assertion.subject {
            Some(id) => {
                // Kn-dev spec p9/02 R26: `sub` comes with `nid` and `aid`, and the grant
                // holds only at the root.
                let binding = assertion.binding.ok_or_else(ApiError::unauthorized)?;
                Some(User {
                    id,
                    // A delegated request is never a platform admin (kn-dev spec p5/01 C11).
                    platform_admin: via.is_none()
                        && staff.is_none()
                        && binding.is_root(tenant.id.as_uuid())
                        && principal::grant_held(&self.db, tenant.id, id)
                            .await
                            .map_err(|e| ApiError::busy(&e.to_string()))?,
                    via,
                    staff,
                    binding: Some(binding),
                    run: false,
                })
            }
            None => None,
        };
        // A subject-less request opens nothing before its preflight (spec p2/25 → Revocation).
        if user.is_some() {
            self.converged(&tenant).await?;
        }
        let guest = user.is_none()
            && self
                .authorization
                .as_ref()
                .is_some_and(|authorization| authorization.guest_enabled(tenant.id));
        Ok(Identity {
            tenant,
            user,
            guest,
            credential: assertion.credential,
            amr: assertion.amr,
            resource: assertion.resource,
            app: assertion.app,
            client_ip: assertion.client_ip,
            run: false,
            // R33: only a guest is bound through the host; R23: never a signed-in caller.
            host_node: assertion.host_node.filter(|_| guest),
            guest_media_admission: assertion.guest_media_admission,
            media_create: None,
        })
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

    fn version(generation: u64) -> core_model::AuthorizationVersion {
        core_model::AuthorizationVersion {
            follower_epoch: 1,
            generation,
            input_hash: [0; 32],
        }
    }

    /// Spec p2/31 → Hazards: a write after an apply's own revision bump resolves at a newer
    /// version than the pinned stamp, and that is not a replica converging.
    #[test]
    fn an_apply_does_not_read_its_own_bump_as_converging() {
        let (stamp, bumped) = (version(7), version(8));
        assert!(reads_as_converging(false, Some(bumped), stamp));
        assert!(!reads_as_converging(true, Some(bumped), stamp));
        assert!(!reads_as_converging(false, Some(stamp), stamp));
        assert!(!reads_as_converging(false, None, stamp));
    }

    #[test]
    fn media_create_binding_requires_the_guest_and_exact_reserved_record() {
        let tenant_id = kn_db::TenantId::generate();
        let tenant = Arc::new(Tenant {
            id: tenant_id,
            slug: "media-test".into(),
            name: "Media test".into(),
            edition: "PROFESSIONAL".into(),
            status: kn_service::TenantStatus::Active,
            data_schema: kn_db::SchemaName::parse(&format!("t_{}", tenant_id.as_uuid().simple())).unwrap(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            parent: None,
        });
        let files: Vec<_> = core_model::package::CORE_FILES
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
        let spec: core_model::spec::CollectionSpec = serde_json::from_value(serde_json::json!({
            "name": "media-items", "displayName": "Media items", "table": "media_items",
            "kind": "data", "idPrefix": "pmm", "fields": []
        }))
        .unwrap();
        let mut media = registry.resolve_user(&spec).unwrap();
        media.authorization_version = Some(version(7));
        let record = Uuid::now_v7();
        let mut identity = Identity::run(tenant, Uuid::now_v7(), None);
        assert!(identity.media_create_binding("media-items", record).is_none());
        identity.user = None;
        identity.run = false;
        identity.guest = true;
        assert!(identity.media_create_binding("media-items", record).is_none());
        identity.media_create = Some((Arc::new(media), record));
        assert_eq!(
            identity
                .media_create_binding("media-items", record)
                .unwrap()
                .authorization_version,
            Some(version(7))
        );
        assert!(identity.media_create_binding("media-items", Uuid::now_v7()).is_none());
        assert!(identity.media_create_binding("catalog-items", record).is_none());
        identity.guest = false;
        assert!(identity.media_create_binding("media-items", record).is_none());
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
