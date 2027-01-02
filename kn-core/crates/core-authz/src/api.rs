//! The signed-in routes of spec p1/06, under the edge's `/{slug}` prefix:
//!
//! - `GET /api/me` (the caller as a `principals` resource, `include=permissions`) and
//!   `GET /api/me/permissions` (its `principal-permissions` resource; spec p2/40 → `/api/me`;
//!   R22–R28's content; kn-protocol `openapi/core/me.yaml`), built from the principal read for
//!   this request (C18);
//! - the platform tenant API (C2; `openapi/core/platform-admin.yaml`): `/api/admin/tenants/**`
//!   and `/api/admin/platform-admins/**`, for a platform admin only (`403`, checked before the
//!   body is read, from the grant row re-read for this request);
//! - spec p1/07's collection definitions ([`crate::collections`]; `openapi/core/collections.yaml`):
//!   `POST /api/collection-definitions` and `GET /api/collection-definitions/{name}` (spec p2/40);
//! - the shell's manifest (spec p2/09a): `GET /api/ui/manifest`, the route rows and setup
//!   categories the caller may open (core-api's [`core_api::ui_manifest`]), `Cache-Control:
//!   private, no-cache`;
//! - the tenant view (spec p1/06 R8, spec p1/08 Q9): `GET /api/tenants` and
//!   `GET /api/tenants/{id}`, the URL's tenant with `name` and `slug` only; a write to either
//!   path is `403 READ_ONLY_COLLECTION` for every signed-in caller (spec p1/06 C2, X5).
//!
//! Every route is negotiated by kn-jsonapi first (spec p2/40 rule 2: `406`, `415`, `400`).
//!
//! Every route verifies the caller first ([`Authenticator::signed_in`]: `401`, `404`
//! `TENANT_NOT_FOUND`), except the tenant view, which takes any assertion for the URL's tenant,
//! with or without `sub` ([`Authenticator::tenant`]): the client reads it before sign-in.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use core_api::body::{Target, resource_object};
use core_api::ui_manifest;
use core_events::ConfigDispatcher;
use core_metadata::menus::UI_MENUS;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Pipeline, Request};
use core_model::components::COMPONENTS;
use core_model::kernel::COLLECTIONS;
use core_model::ui_routes::{UI_ROUTES, UI_SETUP_CATEGORIES};
use core_settings::TenantScopes;
use core_settings::api::RequestHead;
use core_tenancy::lifecycle::INVALID_STATUS_TRANSITION;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TENANTS, TenantRegistry, check_transition, reads};
use kn_db::{Db, ExportGuardMode, ExportWriteTarget, TenantId};
use kn_jsonapi::{Document, Identifier, LinkBuilder, Policy, QueryParams, Relationship, Resource, page_meta};
use kn_outbox::OutboxReceipt;
use kn_service::{Routes, TenantStatus};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::caller::{Authenticator, Caller};
use crate::error::{ApiError, created, document, enveloped};
use crate::grant::{self, Grants};
use crate::{collections, config_api, config_audit, config_export, config_plan};

/// The detail of the platform tenant API's `403`.
pub const PLATFORM_ADMIN_REQUIRED: &str = "Platform admin required";

/// The system permission every `/api` caller holds; the edge checks it first (core's
/// `core.api` route), and the manifest checks it again.
pub const API_ACCESS: &str = "API_ACCESS";

/// The label of `GET /api/admin/tenants`'s platform transaction.
pub const TENANTS_LIST_TX: &str = "tenants-list";

/// The page size settings (spec p1/04; read like slice p1/08's list, R9, R10).
pub const PAGE_SIZE_DEFAULT: &str = "query.page-size.default";
/// See [`PAGE_SIZE_DEFAULT`].
pub const PAGE_SIZE_MAX: &str = "query.page-size.max-http";

/// One page of tenants, in slug order, with the count of every match. `$1` and `$2` are the
/// optional status and slug filters.
/// Every install's stored module routes with its `status` (kn-dev spec p4/12 C34): the UI
/// manifest lists the `required` ones of `active` installs the caller may call.
const MANIFEST_MODULE_ROUTES: &str = "SELECT r.module_id, m.status, r.route_key, r.definition, r.answer \
     FROM tenant_module_route r \
     JOIN tenant_module m ON m.tenant_id = r.tenant_id AND m.id = r.tenant_module_id \
     WHERE r.tenant_id = $1 ORDER BY r.module_id COLLATE \"C\", r.route_key COLLATE \"C\"";
const TENANT_PAGE: &str = "SELECT id, slug, name, edition, status, parent_tenant_id, \
     (extract(epoch FROM created_at) * 1000000)::bigint, (extract(epoch FROM updated_at) * 1000000)::bigint \
     FROM tenant WHERE ($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR slug = $2) \
     AND ($5::uuid IS NULL OR parent_tenant_id = $5) ORDER BY slug LIMIT $3 OFFSET $4";

const TENANT_COUNT: &str = "SELECT count(*) FROM tenant WHERE ($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR slug = $2) \
     AND ($3::uuid IS NULL OR parent_tenant_id = $3)";

const TENANT_ONE: &str = "SELECT id, slug, name, edition, status, parent_tenant_id, \
     (extract(epoch FROM created_at) * 1000000)::bigint, (extract(epoch FROM updated_at) * 1000000)::bigint \
     FROM tenant WHERE id = $1";

type TenantRow = (Uuid, String, String, String, String, Option<Uuid>, i64, i64);

/// The state of these routes.
#[derive(Clone)]
pub struct AuthzState {
    pub(crate) preparation: Option<Arc<kn_db::SecurityPreparationAuthority>>,
    pub(crate) export: Option<(
        Arc<kn_db::ExportSnapshotAuthority>,
        kn_config::Live<std::time::Duration>,
    )>,
    pub(crate) auth: Authenticator,
    pub(crate) authorization: Option<Arc<crate::runtime::TenantAuthorization>>,
    pub(crate) grants: Grants,
    pub(crate) provisioner: Provisioner,
    pub(crate) pipeline: Pipeline,
    pub(crate) db: Db,
    pub(crate) tenants: TenantRegistry,
    pub(crate) settings: Settings,
    dispatcher: ConfigDispatcher,
    pub(crate) config_types: crate::config_api::TypesCell,
    pub(crate) views: Option<Arc<crate::views::Views>>,
    pub(crate) records: Option<core_api::RecordsState<crate::RecordGate>>,
    /// The distribution's module ids, whose prefixes are reserved view names (spec p2/41 R29): a
    /// config plan checks a view's name as the apply's `view-name` hook does (kn-dev spec p8/17 R11).
    pub(crate) view_modules: Arc<[String]>,
    /// The check of a flow's scripts, which a config plan runs as the save does (kn-dev spec
    /// p8/42 R20).
    pub(crate) flow_scripts: Option<Arc<dyn core_metadata::plan_checks::RowCheck>>,
}

impl std::fmt::Debug for AuthzState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthzState").finish_non_exhaustive()
    }
}

/// What [`AuthzState`] is built from.
#[derive(Clone)]
pub struct AuthzParts {
    /// Verifies callers.
    pub auth: Authenticator,
    /// The platform-admin grant.
    pub grants: Grants,
    /// Creates tenants.
    pub provisioner: Provisioner,
    /// The write pipeline, with core's hooks.
    pub pipeline: Pipeline,
    /// The pool.
    pub db: Db,
    /// The tenant registry (scopes and slugs).
    pub tenants: TenantRegistry,
    /// The settings (page sizes).
    pub settings: Settings,
    /// This process's config handlers, for the local echo of a write (spec p1/05 R22).
    pub dispatcher: ConfigDispatcher,
}

impl std::fmt::Debug for AuthzParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthzParts").finish_non_exhaustive()
    }
}

impl AuthzState {
    /// Whether the profile `profile` holds the system permission `permission` in `tenant`'s
    /// compiled bundle (kn-dev spec p4/04 C7: a module action's `permission` is checked against
    /// the run's identity before the module is called). `None` while the bundle converges, and
    /// where tenant authorization is not wired: the caller refuses, never admits.
    pub fn profile_holds(&self, tenant: kn_db::TenantId, profile: Uuid, permission: &str) -> Option<bool> {
        self.authorization.as_ref()?.with_input(tenant, |input| {
            input
                .profiles
                .get(&profile)
                .is_some_and(|held| held.permissions.contains(permission))
        })
    }

    /// Kn-dev spec p5/16 C6: whether `principal` may call a direct module action that needs
    /// `permission`, in `tenant`'s compiled bundle ([`crate::delegated::may_call_direct`]). `None`
    /// while the bundle converges, and where tenant authorization is not wired: the caller refuses,
    /// never admits.
    pub fn may_call_direct(
        &self,
        tenant: kn_db::TenantId,
        principal: &core_identity_data::me::Principal,
        permission: &str,
    ) -> Option<bool> {
        self.authorization.as_ref()?.with_input(tenant, |input| {
            crate::delegated::may_call_direct(input, principal, permission)
        })
    }

    /// Bootstrap-only same-pool preparation for closed platform tenant writes.
    /// Call [`Self::with_authorization`] first: the view coordinator needs both.
    pub fn with_security_preparation(mut self, authority: Arc<kn_db::SecurityPreparationAuthority>) -> Self {
        self.views = self
            .authorization
            .clone()
            .map(|authorization| Arc::new(crate::views::Views::new(authorization, &authority)));
        self.preparation = Some(authority);
        self
    }

    /// The export's read-only snapshot authority and its whole-request deadline (spec p2/20).
    pub fn with_export_snapshot(
        mut self,
        authority: Arc<kn_db::ExportSnapshotAuthority>,
        deadline: kn_config::Live<std::time::Duration>,
    ) -> Self {
        self.export = Some((authority, deadline));
        self
    }

    /// The record routes' state: a bundle's seed records are inserted through it, as the caller
    /// (kn-dev spec p2/36 R15).
    pub fn with_records(mut self, records: core_api::RecordsState<crate::RecordGate>) -> Self {
        self.records = Some(records);
        self
    }

    /// The distribution's module ids, as `views::hooks` is given them (kn-dev spec p8/17 R11).
    pub fn with_view_modules(mut self, modules: &[String]) -> Self {
        self.view_modules = Arc::from(modules.to_vec());
        self
    }

    /// The check of a flow's scripts a config plan runs (kn-dev spec p8/42 R20). Without it a plan
    /// leaves them to the apply's save.
    pub fn with_flow_scripts(mut self, check: Arc<dyn core_metadata::plan_checks::RowCheck>) -> Self {
        self.flow_scripts = Some(check);
        self
    }

    /// Wires the complete production authorization bundle for reports and metadata writes.
    pub fn with_authorization(mut self, authorization: Arc<crate::runtime::TenantAuthorization>) -> Self {
        self.authorization = Some(authorization);
        self
    }

    /// A request-local pipeline clone bound to the already verified caller. Never retained
    /// in application state or shared with another request.
    pub(crate) fn for_caller(&self, caller: &Caller) -> Result<Self, ApiError> {
        let mut state = self.clone();
        if let Some(authorization) = &self.authorization {
            let evidence =
                crate::records::verified_evidence(authorization, &caller.principal, caller.amr).ok_or_else(|| {
                    // An active caller with no snapshot yet is a replica still converging; any
                    // other status stays a denial.
                    if caller.principal.status == "ACTIVE" {
                        ApiError::busy(&"authorization snapshot unavailable")
                    } else {
                        ApiError::forbidden("Authorization unavailable")
                    }
                })?;
            state.pipeline = self.pipeline.with_user_authorization(Some(evidence));
        }
        Ok(state)
    }

    /// The state of [`add`]'s routes.
    pub fn new(parts: AuthzParts) -> Self {
        let AuthzParts {
            auth,
            grants,
            provisioner,
            pipeline,
            db,
            tenants,
            settings,
            dispatcher,
        } = parts;
        Self {
            preparation: None,
            export: None,
            auth,
            authorization: None,
            grants,
            provisioner,
            pipeline,
            db,
            tenants,
            settings,
            dispatcher,
            config_types: crate::config_api::TypesCell::default(),
            views: None,
            records: None,
            view_modules: Arc::from(Vec::new()),
            flow_scripts: None,
        }
    }

    /// Echoes `receipts`' `ConfigChanged` on this pod, after their commit (rule 3: in addition to
    /// the broadcast).
    pub async fn echo(&self, receipts: &[OutboxReceipt]) {
        for receipt in receipts {
            if let Err(error) = self.dispatcher.echo(receipt).await {
                // The NATS delivery of the same event applies it shortly.
                tracing::warn!(%error, "local echo of a tenant write failed");
            }
        }
    }

    /// A signed-in platform admin, or `403` before anything else is read.
    pub async fn platform_admin(&self, head: &RequestHead) -> Result<Caller, ApiError> {
        let mut caller = self.auth.signed_in(head).await?;
        if !caller.principal.platform_admin {
            return Err(ApiError::forbidden(PLATFORM_ADMIN_REQUIRED));
        }
        // The registry/raw grant read is not effective global authority after a tenant or
        // profile edit. Admit current facts under one actor guard before target disclosure.
        let tenant = caller.principal.tenant_id;
        let mut tx = self.db.begin_platform_read("platform-caller-admission").await?;
        tx.security_metadata_shared(tenant).await?;
        let current:Option<(Option<Uuid>,bool,i64)>=sqlx::query_as("SELECT u.profile_id,EXISTS(SELECT 1 FROM platform_admin g WHERE g.grantee_tenant_id=u.tenant_id AND g.grantee_user_id=u.id AND g.revoked_at IS NULL),a.revision FROM platform_user u JOIN tenant t ON t.id=u.tenant_id JOIN authz_revision a ON a.tenant_id=u.tenant_id WHERE u.tenant_id=$1 AND u.id=$2 AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND t.status='ACTIVE'").bind(tenant.as_uuid()).bind(caller.principal.user_id).fetch_optional(tx.conn()).await?;
        let Some((Some(profile), held, head)) = current else {
            return Err(ApiError::forbidden(PLATFORM_ADMIN_REQUIRED));
        };
        if !held {
            return Err(ApiError::forbidden(PLATFORM_ADMIN_REQUIRED));
        }
        let authorization = self
            .authorization
            .as_ref()
            .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
        let (stamp, _, api_access) = authorization
            .identity_admission(tenant, profile)
            .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
        if i64::try_from(stamp.generation.value()).ok() != Some(head) {
            return Err(ApiError::busy(&"authorization revision not current"));
        }
        if !api_access {
            return Err(ApiError::forbidden(PLATFORM_ADMIN_REQUIRED));
        }
        caller.principal.profile_id = Some(profile);
        caller.principal.platform_admin = held;
        tx.commit().await?;
        Ok(caller)
    }
}

/// `GET /api/me`: `permissions` may be included.
const ME: Policy = Policy::new().include();
/// `GET /api/admin/tenants`: `filter[status][eq]`, `filter[slug][eq]`, `fields[tenants]` and the
/// page.
const TENANT_LIST: Policy = Policy::new().filter().fields().page();
/// `GET /api/tenants`: the page (one tenant, one page).
const TENANT_VIEW_LIST: Policy = Policy::new().page();
/// `GET /api/collection-definitions/{name}`: `collection` and `fields` may be included, and each
/// type's sparse fieldset (spec p2/40 rule 2; kn-dev spec p5/21 C9).
const DEFINITION: Policy = Policy::new().include().fields();
/// `GET /api/collection-definitions` (spec p2/10 K5): every family.
const DEFINITIONS: Policy = Policy::new().include().fields().sort().page().filter();
/// `GET /api/openapi.json` (kn-dev spec p10/15): the repeatable `collection` narrowing.
const OPENAPI: Policy = Policy::new().params(&["collection"]);
/// Every other route: no parameter.
const NONE: Policy = Policy::NONE;

/// The routes of this module.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AuthzState: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/me", &ME, enveloped(me))
        .patch_api("/{slug}/api/me", &Policy::NONE, enveloped(patch_me))
        .get_api("/{slug}/api/me/permissions", &NONE, enveloped(me_permissions))
        .get_api("/{slug}/api/me/org-assignments", &ME, enveloped(me_org_assignments))
        .get_api("/{slug}/api/ui/manifest", &NONE, enveloped(manifest))
        .get_api(
            "/{slug}/api/ui/messages",
            &crate::ui_messages::NONE,
            enveloped(crate::ui_messages::catalog),
        )
        .get_api(
            "/{slug}/api/ui/safe/manifest",
            &crate::safe_mode::NONE,
            enveloped(crate::safe_mode::manifest),
        )
        .get_api(
            "/{slug}/api/ui/safe/views/{name}",
            &crate::safe_mode::NONE,
            enveloped(crate::safe_mode::view),
        )
        .get_api(
            "/{slug}/api/ui/safe/messages",
            &crate::safe_mode::NONE,
            enveloped(crate::safe_mode::catalog),
        )
        .post_api(
            "/{slug}/api/ui/safe/entries",
            &crate::safe_mode::NONE,
            enveloped(crate::safe_mode::enter),
        )
        .get_api(
            "/{slug}/api/ui-views/{name}/render",
            &crate::views::NONE,
            enveloped(crate::views::render),
        )
        // Kn-dev spec p9/07 R8, R20: the caller's assignable profiles and node invitations.
        .get_api(
            "/{slug}/api/assignable-profiles",
            &crate::org_invitations::LIST,
            enveloped(crate::org_invitations::list),
        )
        .post_api(
            "/{slug}/api/org-node-invitations",
            &crate::org_invitations::NONE,
            enveloped(crate::org_invitations::create),
        )
        .get_api(
            "/{slug}/api/launchable-flows",
            &crate::flow_launch::LIST,
            enveloped(crate::flow_launch::list),
        )
        .get_api(
            "/{slug}/api/launchable-flows/{id}",
            &crate::flow_launch::ONE,
            enveloped(crate::flow_launch::one),
        )
        .get_api(
            "/{slug}/api/agent-views",
            &crate::agent_views::LIST,
            enveloped(crate::agent_views::list),
        )
        .get_api(
            "/{slug}/api/agent-views/{name}",
            &crate::agent_views::NONE,
            enveloped(crate::agent_views::one),
        )
        .get_api(
            "/{slug}/api/agent-record-pages/{collection}",
            &crate::agent_views::NONE,
            enveloped(crate::agent_views::record_page),
        )
        .post_api(
            "/{slug}/api/ui-view-validations",
            &crate::views::NONE,
            enveloped(crate::views::validate),
        )
        .get_api("/{slug}/api/admin/tenants", &TENANT_LIST, enveloped(list_tenants))
        .post_api("/{slug}/api/admin/tenants", &NONE, enveloped(create_tenant))
        .get_api("/{slug}/api/admin/tenants/{id}", &NONE, enveloped(get_tenant))
        .patch_api("/{slug}/api/admin/tenants/{id}", &NONE, enveloped(update_tenant))
        .get_api(
            "/{slug}/api/admin/audit-events",
            &crate::audit_log::LIST,
            enveloped(crate::audit_log::list),
        )
        .get_api(
            "/{slug}/api/admin/audit-events/{id}",
            &NONE,
            enveloped(crate::audit_log::get),
        )
        .get_api(
            "/{slug}/api/admin/sandboxes",
            &core_api::routes::LIST,
            enveloped(crate::sandboxes::list),
        )
        .post_api(
            "/{slug}/api/admin/sandboxes",
            &NONE,
            enveloped(crate::sandboxes::create),
        )
        .get_api(
            "/{slug}/api/admin/sandboxes/{id}",
            &core_api::routes::GET,
            enveloped(crate::sandboxes::get),
        )
        .patch_api(
            "/{slug}/api/admin/sandboxes/{id}",
            &NONE,
            enveloped(crate::sandboxes::update),
        )
        .delete_api(
            "/{slug}/api/admin/sandboxes/{id}",
            &NONE,
            enveloped(crate::sandboxes::delete),
        )
        .post_api(
            "/{slug}/api/admin/sandboxes/{id}/refresh-plans",
            &NONE,
            enveloped(crate::sandboxes::refresh_plan),
        )
        .post_api(
            "/{slug}/api/admin/sandboxes/{id}/refreshes",
            &NONE,
            enveloped(crate::sandboxes::refresh),
        )
        .post_api(
            "/{slug}/api/admin/sandboxes/{id}/archives",
            &NONE,
            enveloped(crate::sandboxes::archive),
        )
        .get_api("/{slug}/api/admin/platform-admins", &NONE, enveloped(list_grants))
        .post_api("/{slug}/api/admin/platform-admins", &NONE, enveloped(create_grant))
        .get_api("/{slug}/api/admin/platform-admins/{id}", &NONE, enveloped(get_grant))
        .delete_api("/{slug}/api/admin/platform-admins/{id}", &NONE, enveloped(revoke_grant))
        .get_api(
            "/{slug}/api/collection-definitions",
            &DEFINITIONS,
            enveloped(collections::definitions),
        )
        .post_api(
            "/{slug}/api/collection-definitions",
            &NONE,
            enveloped(collections::define),
        )
        .get_api("/{slug}/api/openapi.json", &OPENAPI, enveloped(collections::openapi))
        .get_api(
            "/{slug}/api/collection-definitions/{name}",
            &DEFINITION,
            enveloped(collections::definition),
        )
        .get_api(
            "/{slug}/api/admin/config/types",
            &config_api::NONE,
            enveloped(config_api::list_types),
        )
        .get_api(
            "/{slug}/api/admin/config/types/{type}",
            &config_api::NONE,
            enveloped(config_api::get_type),
        )
        .get_api(
            "/{slug}/api/admin/config/types/{type}/items",
            &config_api::ITEMS,
            enveloped(config_api::list_items),
        )
        .get_api(
            "/{slug}/api/admin/config/types/{type}/items/{key}/dependants",
            &config_api::IMPACT,
            enveloped(config_api::dependants),
        )
        .get_api(
            "/{slug}/api/admin/config/types/{type}/items/{key}/dependencies",
            &config_api::IMPACT,
            enveloped(config_api::dependencies),
        )
        .get_api(
            "/{slug}/api/admin/config/types/{type}/items/{key}/packaged",
            &config_api::NONE,
            enveloped(config_api::packaged),
        )
        .post_api(
            "/{slug}/api/admin/config/item-resets",
            &crate::config_reset::NONE,
            enveloped(crate::config_reset::reset_tenant),
        )
        .post_api(
            "/{slug}/api/admin/tenants/{id}/config/item-resets",
            &crate::config_reset::NONE,
            enveloped(crate::config_reset::reset_other),
        )
        .get_api(
            "/{slug}/api/admin/config/graph",
            &config_api::GRAPH,
            enveloped(config_api::graph),
        )
        .get_api(
            "/{slug}/api/admin/config/audit",
            &config_audit::POLICY,
            enveloped(config_audit::list),
        )
        .get_api(
            "/{slug}/api/admin/config/audit/{id}",
            &config_audit::ONE,
            enveloped(config_audit::one),
        )
        .post_api(
            "/{slug}/api/admin/config/exports",
            &config_export::POLICY,
            enveloped(config_export::export),
        )
        .post_api(
            "/{slug}/api/admin/config/plans",
            &config_plan::POLICY,
            enveloped(config_plan::plan),
        )
        .post_api(
            "/{slug}/api/admin/config/applies",
            &config_plan::POLICY,
            enveloped(config_plan::apply),
        )
        .get_api(
            "/{slug}/api/admin/config/applies",
            &config_plan::LOG_POLICY,
            enveloped(config_plan::list_applies),
        )
        .get_api(
            "/{slug}/api/admin/config/applies/{id}",
            &config_plan::POLICY,
            enveloped(config_plan::one_apply),
        )
        .get_api(
            "/{slug}/api/admin/config/state",
            &config_plan::POLICY,
            enveloped(config_plan::state),
        )
        .post_api(
            "/{slug}/api/admin/config/approvals",
            &config_plan::POLICY,
            enveloped(config_plan::approve),
        )
        .get_api("/{slug}/api/tenants", &TENANT_VIEW_LIST, enveloped(tenant_list))
        .post_api("/{slug}/api/tenants", &NONE, enveloped(tenant_write))
        .get_api("/{slug}/api/tenants/{id}", &NONE, enveloped(tenant_one))
        .patch_api("/{slug}/api/tenants/{id}", &NONE, enveloped(tenant_write))
        .delete_api("/{slug}/api/tenants/{id}", &NONE, enveloped(tenant_write))
}

/// The tenant view of `tenant` (spec p1/06 R8): `name` and `slug`, never its settings, limits,
/// edition or status.
fn tenant_view(tenant: &core_tenancy::Tenant, links: &LinkBuilder, pipeline: &Pipeline) -> Value {
    // Kn-dev spec p10/09 R33: the tenant's wire id.
    let id = pipeline.wire_id(TENANTS, tenant.id.as_uuid());
    json!({
        "type": TENANTS,
        "id": id,
        "attributes": { "name": tenant.name, "slug": tenant.slug },
        "links": { "self": links.resource(TENANTS, &id) },
    })
}

/// `GET /{slug}/api/tenants`: a list of the URL's tenant alone (today's gateway narrowed it the
/// same way); one page whatever `page[…]` asks.
async fn tenant_list(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let (tenant, _) = state.auth.tenant(&head)?;
    let links = LinkBuilder::new(&slug);
    let path = links.path(&[TENANTS]);
    Ok(document(
        StatusCode::OK,
        json!({
            "data": [tenant_view(&tenant, &links, &state.pipeline)],
            "meta": { "page": page_meta(1, 1, 1, 1, None) },
            "links": LinkBuilder::page_links::<&str, &str>(&path, &[], 1, 1, 1),
        }),
    ))
}

/// `GET /{slug}/api/tenants/{id}`: the URL's tenant by its id; any other id is `404`.
async fn tenant_one(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let (tenant, _) = state.auth.tenant(&head)?;
    if state.pipeline.stored_id(TENANTS, &id) != Some(tenant.id.as_uuid()) {
        return Err(ApiError::not_found(format!(
            "Record '{id}' not found in collection '{TENANTS}'"
        )));
    }
    let links = LinkBuilder::new(&slug);
    Ok(document(
        StatusCode::OK,
        json!({ "data": tenant_view(&tenant, &links, &state.pipeline) }),
    ))
}

/// A write to `/{slug}/api/tenants` or `/{slug}/api/tenants/{id}` (spec p1/06 C2, X5): the
/// `tenants` collection is read-only through the generic API, so every signed-in caller, a
/// platform admin included, gets `403 READ_ONLY_COLLECTION` (spec p1/08 R25), before the body is
/// read. Tenants change through the platform tenant API (`/api/admin/tenants`).
async fn tenant_write(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    state.auth.signed_in(&head).await?;
    Err(ApiError::read_only(TENANTS))
}

/// The actor of a platform tenant API write (spec p1/03 Actor): stamps `NULL` in the target
/// tenant (C26).
fn actor(caller: &Caller) -> Actor {
    Actor::PlatformAdmin {
        user_id: caller.principal.user_id,
        home_tenant_id: caller.tenant.id,
    }
}

/// The caller's `principal-permissions` resource (spec p2/40 → `/api/me`): `id` the user id,
/// the three maps of R23–R25 as attributes. The access model's inputs are read per request in
/// the caller's `TenantTx` (spec p2/04 → `/api/me/permissions`).
async fn permissions_resource(state: &AuthzState, caller: &Caller, links: &LinkBuilder) -> Result<Value, ApiError> {
    // The bundle answers from memory; only framework wiring without one reads the model's inputs.
    let permissions = if let Some(authorization) = &state.authorization {
        authorization
            .permissions(&caller.principal)
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?
    } else {
        let registry = state.pipeline.registry();
        let mut tx = state
            .db
            .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:api"))
            .await
            .map_err(|e| ApiError::busy(&e.to_string()))?;
        let inputs = crate::access::load(&mut tx, registry, &caller.principal)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        tx.commit().await.map_err(|e| ApiError::busy(&e.to_string()))?;
        crate::access::permissions(&caller.principal, &inputs, registry)
    };
    let Value::Object(maps) = permissions else {
        return Err(ApiError::internal(&"the permissions document is not an object"));
    };
    Resource::new(
        "principal-permissions",
        state
            .pipeline
            .registry()
            .prefixes()
            .wire("users", &caller.principal.user_id.to_string()),
    )
    .attributes(maps)
    .self_link(links.path(&["me", "permissions"]))
    .build()
    .map_err(|e| ApiError::internal(&e))
}

/// The caller's own profile row and the values the runtime resolves from it (kn-dev spec p2/43
/// Q1, p8/14 R29, p8/27 R20): the user's own `timezone` and `locale` (`None` when unset), and the
/// zone and locale in force: the own value, else the tenant's `users.timezone.default` and
/// `users.locale.default` (the locale as BCP 47); `None` when neither is set, and the client falls
/// back to the device. The settings are read before the transaction (a cached snapshot), the row
/// in the caller's `TenantTx`.
struct Own {
    first_name: Option<String>,
    last_name: Option<String>,
    own_zone: Option<String>,
    own_locale: Option<String>,
    zone: Option<String>,
    locale: Option<String>,
}

async fn own_profile(state: &AuthzState, caller: &Caller) -> Result<Own, ApiError> {
    let settings = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let fallback: Option<String> = settings
        .get::<String>(core_settings::hooks::TIMEZONE_DEFAULT_KEY)
        .ok()
        .filter(|zone| !zone.trim().is_empty());
    let locale_default: Option<String> = settings.get::<String>(core_settings::hooks::LOCALE_DEFAULT_KEY).ok();
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:api"))
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
    let row = read_own(&mut tx, caller).await?;
    tx.commit().await.map_err(|e| ApiError::busy(&e.to_string()))?;
    let (first_name, last_name, own_zone, own_locale) = row;
    let locale = core_api::ui_manifest::principal_locale(own_locale.as_deref(), locale_default.as_deref());
    let zone = own_zone.clone().filter(|zone| !zone.trim().is_empty()).or(fallback);
    Ok(Own {
        first_name,
        last_name,
        own_zone,
        own_locale,
        zone,
        locale,
    })
}

type OwnColumns = (Option<String>, Option<String>, Option<String>, Option<String>);

async fn read_own(tx: &mut kn_db::TenantTx<'_>, caller: &Caller) -> Result<OwnColumns, ApiError> {
    let own: Option<OwnColumns> = sqlx::query_as(
        "SELECT first_name, last_name, timezone, locale FROM platform_user WHERE tenant_id = $1 AND id = $2",
    )
    .bind(caller.tenant.id.as_uuid())
    .bind(caller.principal.user_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    Ok(own.unwrap_or_default())
}

/// The profile fields a member may change with `PATCH /api/me` (kn-dev spec p8/27 R20): the one
/// fixed list. `users.self-edit.fields` narrows it, never widens it (R22).
const SELF_FIELDS: [&str; 4] = ["firstName", "lastName", "locale", "timezone"];
/// The setting that narrows [`SELF_FIELDS`] (R22).
const SELF_EDIT_KEY: &str = "users.self-edit.fields";
/// The locales a member may choose (R23).
const LOCALES_KEY: &str = "ui.locales";

/// The fields of [`SELF_FIELDS`] this tenant lets a member change, in the list's order.
async fn editable_fields(state: &AuthzState, caller: &Caller) -> Result<Vec<&'static str>, ApiError> {
    let settings = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let allowed: Vec<String> = settings
        .get::<Vec<String>>(SELF_EDIT_KEY)
        .unwrap_or_else(|_| SELF_FIELDS.iter().map(|f| (*f).to_owned()).collect());
    Ok(SELF_FIELDS
        .into_iter()
        .filter(|field| allowed.iter().any(|a| a == field))
        .collect())
}

/// Whether the credential may edit the profile (R24): a signed-in session, never a token and
/// never an impersonation.
fn may_edit_profile(caller: &Caller) -> bool {
    caller.amr == Some(kn_service::assertion::Amr::Oidc) && caller.principal.staff.is_none()
}

fn invalid_field(field: &str, detail: &str) -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        "VALIDATION_FAILED",
        detail,
        &format!("/data/attributes/{field}"),
    )
}

/// R21, R22: every member is a known field the tenant lets the member edit.
fn check_keys(attributes: &Map<String, Value>, editable: &[&str]) -> Result<(), ApiError> {
    for key in attributes.keys() {
        if !SELF_FIELDS.contains(&key.as_str()) {
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                format!("'{key}' cannot be changed here"),
                &format!("/data/attributes/{key}"),
            ));
        }
        if !editable.contains(&key.as_str()) {
            return Err(ApiError::forbidden(&format!("'{key}' is not editable in this tenant"))
                .with_meta(std::iter::once(("field".to_owned(), Value::String(key.clone()))).collect()));
        }
    }
    Ok(())
}

type Fields = (Option<String>, Option<String>, Option<String>, Option<String>);

/// R20, R23: the checked, cleaned values over `current` (`first`, `last`, `zone`, `locale`), and
/// the members written.
fn apply_values(
    attributes: &Map<String, Value>,
    current: (&Option<String>, &Option<String>, &Option<String>, &Option<String>),
    locales: &[String],
) -> Result<(Fields, Vec<String>), ApiError> {
    let (first, last, zone, locale) = current;
    let mut next: Fields = (first.clone(), last.clone(), zone.clone(), locale.clone());
    let mut written: Vec<String> = Vec::new();
    for (key, value) in attributes {
        let text = match value {
            Value::Null => None,
            Value::String(text) => Some(text.as_str()),
            _ => return Err(invalid_field(key, "must be a string or null")),
        };
        match key.as_str() {
            "firstName" | "lastName" => {
                let cleaned = text.map(core_identity_data::users::service_display_name);
                if cleaned.as_deref().is_some_and(|c| c.chars().count() > 100) {
                    return Err(invalid_field(key, "must be at most 100 characters"));
                }
                let cleaned = cleaned.filter(|c| !c.is_empty());
                if key == "firstName" {
                    next.0 = cleaned;
                } else {
                    next.1 = cleaned;
                }
            }
            "timezone" => {
                let zone_name = text.map(str::trim).filter(|t| !t.is_empty());
                if let Some(name) = zone_name
                    && (name.len() > 50 || jiff::tz::TimeZone::get(name).is_err())
                {
                    return Err(invalid_field(key, "must be an IANA time zone name"));
                }
                next.2 = zone_name.map(str::to_owned);
            }
            _ => {
                let choice = text.map(str::trim).filter(|t| !t.is_empty());
                if let Some(code) = choice
                    && Some(code) != locale.as_deref()
                    && !locales.iter().any(|l| l == code)
                {
                    return Err(invalid_field(key, "is not one of the tenant's locales"));
                }
                next.3 = choice.map(str::to_owned);
            }
        }
        written.push(key.clone());
    }
    Ok((next, written))
}

/// `PATCH /{slug}/api/me` (kn-dev spec p8/27 R20–R26): the caller changes their own `firstName`,
/// `lastName`, `locale` and `timezone`. Answers the `principals` document `GET /api/me` serves.
async fn patch_me(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    // R24: before the body is read.
    if !may_edit_profile(&caller) {
        return Err(ApiError::forbidden(
            "A profile is edited in a signed-in session, not with a token or an impersonation",
        ));
    }
    let prefixes = state.pipeline.registry().prefixes();
    let wire_id = prefixes.wire("users", &caller.principal.user_id.to_string());
    let attributes = resource_object(&body, Target::Update("principals", &wire_id))?;
    let attributes = match attributes.get("attributes") {
        None => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "attributes must be an object",
                "/data/attributes",
            ));
        }
    };
    let editable = editable_fields(&state, &caller).await?;
    check_keys(&attributes, &editable)?;
    let settings = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let locales: Vec<String> = settings.get::<Vec<String>>(LOCALES_KEY).unwrap_or_default();
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:api"))
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
    // A name is an identity-security column: the exclusive metadata guard comes before any row.
    tx.security_metadata_exclusive(caller.tenant.id)
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
    let (first, last, zone, locale) = read_own(&mut tx, &caller).await?;
    let (next, written) = apply_values(&attributes, (&first, &last, &zone, &locale), &locales)?;
    let changed = next != (first, last, zone, locale);
    if changed {
        let users = state
            .pipeline
            .registry()
            .get("users")
            .ok_or_else(|| ApiError::internal(&"no users collection"))?;
        let id = caller.principal.user_id;
        let before = store::find(&mut Tx::Tenant(&mut tx), users, id, false)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(|| ApiError::not_found("user not found"))?;
        sqlx::query(
            "UPDATE platform_user SET first_name = $3, last_name = $4, timezone = $5, locale = $6, \
             updated_at = now(), updated_by = $2 WHERE tenant_id = $1 AND id = $2",
        )
        .bind(caller.tenant.id.as_uuid())
        .bind(id)
        .bind(&next.0)
        .bind(&next.1)
        .bind(&next.2)
        .bind(&next.3)
        .execute(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
        let after = store::find(&mut Tx::Tenant(&mut tx), users, id, false)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(|| ApiError::internal(&"the user vanished"))?;
        let context = kn_nats::EventContext {
            correlation_id: None,
            user_id: Some(id),
            org_node: None,
        };
        let receipt = state
            .pipeline
            .emitter()
            .emit_record_changed(
                &mut tx,
                &context,
                core_outbox::RecordWrite {
                    collection: "users",
                    record_id: id,
                    change: core_outbox::RecordChange::Updated {
                        before: &before,
                        after: &after,
                        written: &written,
                    },
                    withheld: &[],
                    written_protected: &[],
                    contains_masked_fields: false,
                    owner_scoped: false,
                    flow_run: None,
                    approval_request: None,
                    bulk_job: None,
                    via: None,
                    org_node: None,
                    previous_org_node: None,
                },
            )
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let receipts = state
            .pipeline
            .emitter()
            .outbox()
            .commit(tx, vec![receipt])
            .await
            .map_err(|e| ApiError::internal(&e))?;
        state.echo(&receipts).await;
    } else {
        tx.commit().await.map_err(|e| ApiError::busy(&e.to_string()))?;
    }
    me_document(&state, &caller, &slug, &[]).await
}

/// `GET /{slug}/api/me` (spec p2/40 → `/api/me`): the caller as a `principals` resource; with
/// `include=permissions`, its permissions in `included` (the shell's boot reads both at once).
async fn me(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let include = params.include().unwrap_or_default();
    if let Some(path) = include.iter().find(|p| **p != "permissions") {
        return Err(ApiError::from(
            kn_jsonapi::ErrorObject::new(
                StatusCode::BAD_REQUEST,
                kn_jsonapi::INVALID_QUERY,
                format!("Relationship '{path}' cannot be included"),
            )
            .with_source(kn_jsonapi::Source::Parameter("include".into())),
        ));
    }
    let caller = state.auth.signed_in(&head).await?;
    me_document(&state, &caller, &slug, &include).await
}

/// The `principals` document of `caller` (`GET` and `PATCH /api/me`).
async fn me_document(state: &AuthzState, caller: &Caller, slug: &str, include: &[&str]) -> Result<Response, ApiError> {
    let links = LinkBuilder::new(slug);
    let principal = &caller.principal;
    let registry = state.pipeline.registry();
    let prefixes = registry.prefixes();
    let user_id = prefixes.wire("users", &principal.user_id.to_string());
    let profile = principal
        .profile_id
        .map(|id| Identifier::new("profiles", prefixes.wire("profiles", &id.to_string())));
    let own = own_profile(state, caller).await?;
    let (zone, locale) = (own.zone.clone(), own.locale.clone());
    let editable = if may_edit_profile(caller) {
        editable_fields(state, caller).await?
    } else {
        Vec::new()
    };
    let data = Resource::new("principals", user_id.clone())
        .attribute("email", principal.email.clone())
        .attribute(
            "displayName",
            core_identity_data::me::display_name(
                own.first_name.as_deref(),
                own.last_name.as_deref(),
                principal.email.as_deref().unwrap_or_default(),
            ),
        )
        .attribute("userType", principal.user_type.clone())
        .attribute("status", principal.status.clone())
        .attribute("platformAdmin", principal.platform_admin)
        // Kn-dev spec p5/03 C9: the account page's "Verified" or "Not verified".
        .attribute("emailVerifiedAt", principal.email_verified_at.map(|at| at.to_string()))
        // Kn-dev spec p2/43 Q1: the zone views compute in (time buckets, date ranges).
        .attribute("timeZone", zone)
        // Kn-dev spec p8/14 R29: the locale the runtime formats in.
        .attribute("locale", locale)
        // Kn-dev spec p8/27 R20: the profile's own values (`ownLocale` is unset while the
        // tenant's default applies, so the dialog can show "default").
        .attribute("firstName", own.first_name.clone())
        .attribute("lastName", own.last_name.clone())
        .attribute("timezone", own.own_zone.clone())
        .attribute("ownLocale", own.own_locale.clone())
        .relationship(
            "user",
            Relationship::to_one(Some(Identifier::new("users", user_id.clone()))),
        )
        .relationship("profile", Relationship::to_one(profile))
        // Kn-dev spec p9/02 R27: the bound assignment and its node.
        .relationship(
            "orgAssignment",
            Relationship::to_one(Some(Identifier::new(
                "org-assignments",
                prefixes.wire("org-assignments", &caller.binding.assignment.to_string()),
            ))),
        )
        .relationship(
            "orgNode",
            Relationship::to_one(Some(Identifier::new(
                "org-nodes",
                prefixes.wire("org-nodes", &caller.binding.node.to_string()),
            ))),
        )
        .relationship(
            "tenant",
            Relationship::to_one(Some(Identifier::new(
                TENANTS,
                prefixes.wire(TENANTS, &caller.tenant.id.as_uuid().to_string()),
            ))),
        )
        .relationship(
            "permissions",
            Relationship::to_one(Some(Identifier::new("principal-permissions", user_id)))
                .with_related(links.path(&["me", "permissions"])),
        )
        .self_link(links.path(&["me"]))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    let mut document_ = Document::resource(data);
    if !include.is_empty() {
        document_ = document_.include([permissions_resource(state, caller, &links).await?]);
    }
    let mut body = document_.to_value();
    // Kn-dev spec p8/27 R20: which profile fields this credential may change here.
    body["meta"] = json!({ "editable": editable });
    // Kn-dev spec p10/14 R50: on an impersonation token, who acts and how. `expiresAt` is the
    // token's own, which only the opener's answer carries (deviation D1: no assertion names it).
    if let Some(staff) = caller.principal.staff {
        let mut tx = state
            .db
            .begin_tenant(&caller.tenant.scope(), caller.node_binding())
            .await?;
        let by = crate::principal::read_bound(
            &mut tx,
            staff.actor,
            false,
            core_identity_data::assignments::Bound::Unbound,
        )
        .await
        .map_err(|e| ApiError::internal(&e))?;
        tx.commit().await.map_err(|e| ApiError::busy(&e.to_string()))?;
        body["meta"]["impersonation"] = serde_json::json!({
            "by": {"id": staff.actor, "displayName": by.map(|p| p.display_name)},
            "mode": if staff.read_only { "read-only" } else { "read-write" },
        });
    }
    Ok(document(StatusCode::OK, body))
}

/// `GET /{slug}/api/me/org-assignments` (kn-dev spec p9/02 R27): the caller's live assignments
/// as `org-assignments` resources; `include` takes `orgNode` (node `name` and `nodeType` only)
/// and `profile` (`name` only). `API_ACCESS` only, no paging.
async fn me_org_assignments(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let include = params.include().unwrap_or_default();
    if let Some(path) = include.iter().find(|p| **p != "orgNode" && **p != "profile") {
        return Err(ApiError::from(
            kn_jsonapi::ErrorObject::new(
                StatusCode::BAD_REQUEST,
                kn_jsonapi::INVALID_QUERY,
                format!("Relationship '{path}' cannot be included"),
            )
            .with_source(kn_jsonapi::Source::Parameter("include".into())),
        ));
    }
    let caller = state.auth.signed_in(&head).await?;
    if !caller.principal.has(API_ACCESS) {
        return Err(ApiError::forbidden("API access required"));
    }
    // Kn-dev spec p9/07 R14: the caller's own binding, whose own rows it reads at every node.
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), caller.node_binding())
        .await?;
    let live = core_identity_data::assignments::live_of(&mut tx, caller.principal.user_id)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.commit().await.map_err(|e| ApiError::busy(&e.to_string()))?;
    let links = LinkBuilder::new(&slug);
    let user = caller.principal.user_id.to_string();
    let mut data = Vec::with_capacity(live.len());
    let mut included = Vec::new();
    let mut seen = BTreeSet::new();
    for assignment in &live {
        let node = assignment.org_node_id.to_string();
        let profile = assignment.profile_id.to_string();
        data.push(
            Resource::new("org-assignments", assignment.id.to_string())
                .attribute("status", "ACTIVE")
                .attribute("lastUsedAt", assignment.last_used_at.map(|at| at.to_string()))
                .attribute("createdAt", assignment.created_at.to_string())
                .relationship(
                    "user",
                    Relationship::to_one(Some(Identifier::new("users", user.clone()))),
                )
                .relationship(
                    "orgNode",
                    Relationship::to_one(Some(Identifier::new("org-nodes", node.clone()))),
                )
                .relationship(
                    "profile",
                    Relationship::to_one(Some(Identifier::new("profiles", profile.clone()))),
                )
                .self_link(links.path(&["org-assignments", &assignment.id.to_string()]))
                .build()
                .map_err(|e| ApiError::internal(&e))?,
        );
        if include.contains(&"orgNode") && seen.insert(("org-nodes", node.clone())) {
            included.push(
                // `nodeType` as `org-nodes` serves it: the type's name, an attribute.
                Resource::new("org-nodes", node.clone())
                    .attribute("name", assignment.org_node_name.clone())
                    .attribute("nodeType", assignment.org_node_type.clone())
                    .build()
                    .map_err(|e| ApiError::internal(&e))?,
            );
        }
        if include.contains(&"profile") && seen.insert(("profiles", profile.clone())) {
            included.push(
                Resource::new("profiles", profile.clone())
                    .attribute("name", assignment.profile_name.clone())
                    .build()
                    .map_err(|e| ApiError::internal(&e))?,
            );
        }
    }
    let mut document_ = Document::collection(data);
    if !include.is_empty() {
        document_ = document_.include(included);
    }
    Ok(document(StatusCode::OK, document_.to_value()))
}

/// `GET /{slug}/api/me/permissions`: the caller's `principal-permissions` resource.
async fn me_permissions(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let data = permissions_resource(&state, &caller, &LinkBuilder::new(&slug)).await?;
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/ui/manifest` (spec p2/09a): the caller's route table, read in one
/// `TenantTx`. `401` without a session, `403` without `API_ACCESS`; its policy is `NONE`, so any
/// query parameter is `400` before authentication (both relationships are always included).
async fn manifest(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let start = Instant::now();
    let caller = state.auth.signed_in(&head).await?;
    let authenticated = Instant::now();
    if !caller.principal.has(API_ACCESS) {
        return Err(ApiError::forbidden("API access required"));
    }
    // Kn-dev spec p4/16: the routes distribution platform modules serve every tenant.
    let platform_routes = match state.authorization.as_ref().and_then(|a| a.platform_module_routes()) {
        Some(platform) => platform
            .served(None)
            .await
            .map_err(|e| ApiError::busy(&format!("The platform module routes cannot be read: {e}")))?,
        None => Vec::new(),
    };
    let registry = state.pipeline.registry();
    let collections = |name: &str| registry.get(name);
    let (
        Some(routes),
        Some(categories),
        Some(menus),
        Some(definitions),
        Some(components),
        Some(slots),
        Some(themes),
        Some(views),
        Some(record_actions),
    ) = (
        collections(UI_ROUTES),
        collections(UI_SETUP_CATEGORIES),
        collections(UI_MENUS),
        collections(COLLECTIONS),
        collections(COMPONENTS),
        collections(ui_manifest::UI_SLOT_ASSIGNMENTS),
        collections(ui_manifest::UI_THEMES),
        collections(crate::views::UI_VIEWS),
        collections(ui_manifest::UI_RECORD_ACTIONS),
    )
    else {
        return Err(ApiError::internal(&"a collection of the manifest is missing"));
    };
    // Spec p2/23: the theme the caller's profile or tenant names; its row is read below, in the
    // manifest's transaction, so nothing caches it.
    let tenant_view = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    // Spec p2/37 R18: the pages show the mode; the hook, not the UI, is the control.
    let managed_by_git: String = tenant_view.get_or(crate::hooks::MANAGED_BY_GIT, "off".to_owned());
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:api"))
        .await?;
    let read = async {
        let row_reads_start = Instant::now();
        // Kn-dev spec p9/08 R10–R12: the theme, the home and the copy at the caller's profile and
        // its bound node's path, read in this transaction.
        let path = crate::caller::node_path(&mut tx, &caller)
            .await
            .map_err(core_metadata::WriteError::Database)?;
        let view = tenant_view.with_profile(caller.principal.profile_id).with_nodes(path);
        let theme_name: Option<String> = view.get_or(ui_manifest::THEME_SETTING, None);
        let home_route: Option<String> = view.get_or(ui_manifest::HOME_SETTING, None);
        let message_set: Option<String> = view.get_or(core_metadata::ui_messages::MESSAGE_SET_KEY, None);
        let route_rows = store::list(&mut Tx::Tenant(&mut tx), routes).await?;
        let category_rows = store::list(&mut Tx::Tenant(&mut tx), categories).await?;
        let menu_rows = store::list_shared(&mut Tx::Tenant(&mut tx), menus).await?;
        let own_rows = store::list_owned(&mut Tx::Tenant(&mut tx), menus, caller.principal.user_id).await?;
        // Only the fields the menus and the setup rule read: a definition's label and state, a
        // component's key, surface and prop descriptors (its schemas and renderers are large).
        let collection_rows =
            store::list_fields(&mut Tx::Tenant(&mut tx), definitions, ui_manifest::COLLECTION_FIELDS).await?;
        let component_rows =
            store::list_fields(&mut Tx::Tenant(&mut tx), components, ui_manifest::COMPONENT_FIELDS).await?;
        let slot_rows = store::list(&mut Tx::Tenant(&mut tx), slots).await?;
        // Kn-dev spec p8/23 R17.
        let action_rows = store::list(&mut Tx::Tenant(&mut tx), record_actions).await?;
        let theme_row = match &theme_name {
            Some(name) => store::find_by(&mut Tx::Tenant(&mut tx), themes, "name", &Value::String(name.clone()))
                .await?
                .into_iter()
                .next(),
            None => None,
        };
        let setup_views = crate::views::setup_views(&mut tx).await?;
        // Kn-dev spec p8/02 W3: the watch views, for the watch's home.
        let watch_rows = store::find_by(
            &mut Tx::Tenant(&mut tx),
            views,
            "formFactor",
            &Value::String(core_views::portability::FORM_FACTOR_WATCH.to_owned()),
        )
        .await?;
        let row_reads = row_reads_start.elapsed();
        // Spec p2/41: the caller's catalog, for `messagesVersion` and the label overlay.
        let messages = crate::ui_messages::read(&mut tx, &caller, registry, message_set.as_deref())
            .await
            .map_err(core_metadata::WriteError::Database)?;
        let inputs = crate::access::load(&mut tx, registry, &caller.principal)
            .await
            .map_err(core_metadata::WriteError::Database)?;
        // Kn-dev spec p4/12 C34: the installs' stored routes, in this `TenantTx`.
        let module_routes: Vec<(String, String, String, Value, Option<Value>)> = sqlx::query_as(MANIFEST_MODULE_ROUTES)
            .bind(caller.tenant.id.as_uuid())
            .fetch_all(tx.conn())
            .await
            .map_err(core_metadata::WriteError::Database)?;
        Ok::<_, core_metadata::WriteError>((
            route_rows,
            category_rows,
            menu_rows,
            own_rows,
            collection_rows,
            component_rows,
            slot_rows,
            action_rows,
            theme_row,
            setup_views,
            watch_rows,
            messages,
            inputs,
            module_routes,
            row_reads,
            home_route,
        ))
    }
    .await;
    let (
        route_rows,
        category_rows,
        menu_rows,
        own_rows,
        collection_rows,
        component_rows,
        slot_rows,
        action_rows,
        theme_row,
        setup_views,
        watch_rows,
        messages,
        inputs,
        module_routes,
        row_reads,
        home_route,
    ) = match read {
        Ok(rows) => rows,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let loaded = Instant::now();
    // Spec p2/41 R12: a row a SQL edit broke is dropped, never served and never opened.
    let schemas = manifest_schemas(registry);
    let route_rows = ui_manifest::conforming(UI_ROUTES, route_rows, &schemas.routes);
    let category_rows = ui_manifest::conforming(UI_SETUP_CATEGORIES, category_rows, &schemas.categories);
    let menu_rows = ui_manifest::conforming(UI_MENUS, menu_rows, &schemas.menus);
    let own_rows = ui_manifest::conforming(UI_MENUS, own_rows, &schemas.menus);
    let validated = Instant::now();
    // Kn-dev spec p9/07 R35: below the root, the node-admin area's setup routes only. The view
    // admission below the root reads the same function (kn-dev spec p9/13 R2).
    let route_rows = ui_manifest::listed_routes(
        route_rows,
        &caller.principal.user_type,
        &ui_manifest::setup_keys(&component_rows),
        &setup_views.iter().map(String::as_str).collect(),
        |name| registry.is_setup_grade(name),
        caller.binding.is_root(caller.principal.tenant_id.as_uuid()),
    );
    let held = |name: &str| caller.principal.has(name);
    let profile = caller.principal.profile_name.as_deref();
    // Batch the candidate route and slot targets. A Setup route counts only after view admission.
    let possible_setup = ui_manifest::opens_setup(&route_rows, held);
    let slot_rows = ui_manifest::applicable(slot_rows, profile, possible_setup);
    // Kn-dev spec p8/02 W3: a watch view is listed only when the render would admit it.
    let watch_targets: Vec<Record> = ui_manifest::watch_view_candidates(watch_rows)
        .into_iter()
        .map(|mut row| {
            let name = row.get("name").cloned().unwrap_or(Value::Null);
            row.insert("target".to_owned(), json!({"kind": "view", "ref": name}));
            row
        })
        .collect();
    let [route_rows, slot_rows, watch_targets] = crate::views::filter_manifest_targets(
        state.views.as_deref(),
        &caller,
        &slug,
        [route_rows, slot_rows, watch_targets],
    )
    .await?;
    let slot_rows = if possible_setup && !ui_manifest::opens_setup(&route_rows, held) {
        ui_manifest::applicable(slot_rows, profile, false)
    } else {
        slot_rows
    };
    let slot_rows = ui_manifest::resolve(slot_rows);
    let admitted = Instant::now();
    let readable: BTreeSet<&str> = inputs
        .collections
        .iter()
        .filter(|c| crate::access::crud(&inputs.grants, &inputs.catalog, c).read)
        .map(|c| c.name.as_str())
        .collect();
    let (mut route_rows, mut category_rows, mut menu_rows) = (route_rows, category_rows, menu_rows);
    ui_manifest::overlay_labels(&mut route_rows, &mut category_rows, &mut menu_rows, &messages.messages);
    let action_rows = ui_manifest::record_actions_for(
        action_rows,
        profile,
        |name| readable.contains(name),
        held("RUN_BULK_ACTIONS"),
    );
    let action_rows = ui_manifest::composed(action_rows, &collection_rows);
    let menu_input = ui_manifest::MenuRows {
        shared: &menu_rows,
        favorites: own_rows.first(),
        collections: &collection_rows,
        components: &component_rows,
        readable: &|name| readable.contains(name),
    };
    let mut body = ui_manifest::document(
        &slug,
        caller.principal.user_id,
        &route_rows,
        &category_rows,
        &menu_input,
        &slot_rows,
        &action_rows,
        theme_row.as_ref(),
        held,
    )
    .map_err(|e| ApiError::internal(&e))?;
    ui_manifest::wire_ids(&mut body, registry.prefixes());
    // Spec p2/41: the hash of the caller's message catalog, and R23: whether the shell may offer the
    // "Open safe mode" link. Both are stamped with the document.
    let mut extra = Map::new();
    extra.insert(
        "messagesVersion".into(),
        Value::String(core_metadata::ui_messages::version(&messages)),
    );
    extra.insert(
        "safeModeAvailable".into(),
        Value::Bool(crate::safe_mode::eligible(&caller)),
    );
    // Kn-dev spec p4/12 C34: the module routes the caller may call, for `kn.module-route-button`.
    let mut module_routes: Vec<ui_manifest::ModuleRouteRow> = module_routes
        .into_iter()
        .map(
            |(module, status, key, definition, answer)| ui_manifest::ModuleRouteRow {
                module,
                status,
                key,
                definition,
                answer,
            },
        )
        .collect();
    // Kn-dev spec p4/16: the routes a distribution platform module serves every tenant (it has no
    // install row), from the source the view checks read, so the client and the server agree.
    {
        let installed: std::collections::BTreeSet<String> =
            module_routes.iter().map(|row| row.module.clone()).collect();
        module_routes.extend(
            platform_routes
                .into_iter()
                .filter(|(module, _, _)| !installed.contains(module))
                .map(|(module, key, definition)| ui_manifest::ModuleRouteRow {
                    module,
                    status: "active".to_owned(),
                    key,
                    definition,
                    answer: None,
                }),
        );
    }
    extra.insert(
        "moduleRoutes".into(),
        Value::Array(ui_manifest::module_routes(&module_routes, |name| {
            caller.principal.has(name)
        })),
    );
    // Kn-dev spec p8/02 W3: the watch views the caller may open, for the watch's home.
    extra.insert(
        "watchViews".into(),
        Value::Array(ui_manifest::watch_views(&watch_targets)),
    );
    // Spec p2/37 R13: the tenant's `config.managed-by-git` mode, for the shell's banner.
    extra.insert("managedByGit".into(), Value::String(managed_by_git));
    // Kn-dev spec p5/10 C15: the route the caller lands on after sign-in, by its type.
    extra.insert(
        "home".into(),
        ui_manifest::home(&route_rows, home_route.as_deref(), &caller.principal.user_type, held),
    );
    let body = ui_manifest::with_attributes(body, extra);
    let response = crate::error::metadata_document(&head, body);
    // Info, not debug: the phases are the evidence for where a slow manifest spends its time, and
    // staging runs at info. One line per manifest read, with the sizes that scale the work.
    tracing::info!(
        target: "kn_ui_manifest",
        routes = route_rows.len(),
        menus = menu_rows.len(),
        components = component_rows.len(),
        slots = slot_rows.len(),
        messages = messages.messages.len(),
        total_us = start.elapsed().as_micros() as u64,
        auth_us = authenticated.duration_since(start).as_micros() as u64,
        load_us = loaded.duration_since(authenticated).as_micros() as u64,
        row_reads_us = row_reads.as_micros() as u64,
        validate_us = validated.duration_since(loaded).as_micros() as u64,
        admit_us = admitted.duration_since(validated).as_micros() as u64,
        render_us = admitted.elapsed().as_micros() as u64,
        "assembled UI manifest"
    );
    Ok(response)
}

/// The generated config type schemas the manifest checks stored rows against (spec p2/41 R12).
pub(crate) struct ManifestSchemas {
    pub(crate) routes: ui_manifest::RowSchema,
    categories: ui_manifest::RowSchema,
    menus: ui_manifest::RowSchema,
}

/// Built once: they derive from the embedded collection definitions, which never change while
/// the process runs, and hold no tenant row.
pub(crate) fn manifest_schemas(registry: &core_model::SystemCollectionRegistry) -> &'static ManifestSchemas {
    static SCHEMAS: std::sync::OnceLock<ManifestSchemas> = std::sync::OnceLock::new();
    SCHEMAS.get_or_init(|| {
        let schema = |name: &str| {
            ui_manifest::RowSchema::new(registry.get(name).map_or(Value::Bool(false), |collection| {
                core_metadata::schema::config_type_schema(collection, core_metadata::config::CORE_PACKAGE)
            }))
        };
        ManifestSchemas {
            routes: schema(UI_ROUTES),
            categories: schema(UI_SETUP_CATEGORIES),
            menus: schema(UI_MENUS),
        }
    })
}

fn ts(micros: i64) -> String {
    jiff::Timestamp::from_microsecond(micros)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_string()
}

fn tenant_resource(row: TenantRow, links: &LinkBuilder, pipeline: &Pipeline) -> Value {
    let (id, slug, name, edition, status, parent, created, updated) = row;
    // Kn-dev spec p10/09 R33: the tenant's id and its parent's are wire ids.
    let (parent, id) = (
        parent.map(|p| pipeline.wire_id(TENANTS, p)),
        pipeline.wire_id(TENANTS, id),
    );
    json!({
        "type": TENANTS,
        "id": id,
        "links": { "self": links.path(&["admin", "tenants", &id]) },
        "attributes": {
            "slug": slug,
            "name": name,
            "edition": edition,
            "status": status,
            "parentTenantId": parent,
            "createdAt": ts(created),
            "updatedAt": ts(updated),
        },
    })
}

async fn read_tenant(db: &Db, id: Uuid, links: &LinkBuilder, pipeline: &Pipeline) -> Result<Option<Value>, ApiError> {
    let mut tx = db.begin_platform(TENANTS_LIST_TX).await?;
    let row: Option<TenantRow> = sqlx::query_as(TENANT_ONE).bind(id).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    Ok(row.map(|row| tenant_resource(row, links, pipeline)))
}

fn tenant_not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Tenant '{id}' not found"))
}

/// A page request as slice p1/08 reads it (R9, R10): an unparsable value is the default.
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    /// The page number, from 1.
    pub number: u64,
    /// The page size.
    pub size: u64,
    /// The size asked for when it was over the maximum.
    pub requested: Option<u64>,
}

/// The page `query` asks for, sized by `default` and `max`.
pub fn page(query: &QueryParams, default: u64, max: u64) -> Page {
    let number = query
        .page_number()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1)
        .max(1);
    let asked = query.page_size().and_then(|v| v.parse::<i64>().ok());
    let (size, requested) = match asked {
        Some(n) if n > i64::try_from(max).unwrap_or(i64::MAX) => (max, u64::try_from(n).ok()),
        Some(n) => (u64::try_from(n.max(1)).unwrap_or(1), None),
        None => (default.clamp(1, max.max(1)), None),
    };
    Page {
        number,
        size,
        requested,
    }
}

/// The filters `GET /api/admin/tenants` serves: `filter[status][eq]` and `filter[slug][eq]`
/// (`[eq]` may be left out); any other is `400` (spec p2/40 R4).
/// The tenant list's filters: `status`, `slug` and, kn-dev spec p6/03 C17, `parentTenantId`.
type TenantFilters = (Option<String>, Option<String>, Option<Uuid>);

fn tenant_filters(query: &QueryParams, pipeline: &Pipeline) -> Result<TenantFilters, ApiError> {
    let (mut status, mut slug, mut parent) = (None, None, None);
    let refused = |name: &str, detail: &str| {
        ApiError::from(
            kn_jsonapi::ErrorObject::new(StatusCode::BAD_REQUEST, kn_jsonapi::INVALID_QUERY, detail)
                .with_source(kn_jsonapi::Source::Parameter(format!("filter{name}"))),
        )
    };
    for (name, value) in query.filters() {
        match name {
            "[status][eq]" | "[status]" => status = Some(value.to_owned()),
            "[slug][eq]" | "[slug]" => slug = Some(value.to_owned()),
            "[parentTenantId][eq]" | "[parentTenantId]" => {
                parent = Some(
                    pipeline
                        .stored_id(TENANTS, value)
                        .ok_or_else(|| refused(name, "parentTenantId is not a tenant id"))?,
                );
            }
            _ => {
                return Err(refused(
                    name,
                    "Only filter[status][eq], filter[slug][eq] and filter[parentTenantId][eq] are supported",
                ));
            }
        }
    }
    Ok((status, slug, parent))
}

/// The attributes of a `tenants` resource ([`tenant_resource`]).
const TENANT_ATTRIBUTES: [&str; 7] = [
    "slug",
    "name",
    "edition",
    "status",
    "parentTenantId",
    "createdAt",
    "updatedAt",
];

/// `fields[tenants]` of `GET /api/admin/tenants` (spec p2/40 rule 2): the attributes named, or
/// `None` for every one. Another type or an unknown attribute is `400`.
fn tenant_fields(query: &QueryParams) -> Result<Option<BTreeSet<String>>, ApiError> {
    let mut named = None;
    for (kind, names) in query.fields() {
        let parameter = format!("fields[{kind}]");
        let invalid = |detail: String| {
            ApiError::from(
                kn_jsonapi::ErrorObject::new(StatusCode::BAD_REQUEST, kn_jsonapi::INVALID_QUERY, detail)
                    .with_source(kn_jsonapi::Source::Parameter(parameter.clone())),
            )
        };
        if kind != TENANTS {
            return Err(invalid(format!("Unknown resource type '{kind}'")));
        }
        if let Some(name) = names.iter().find(|n| !TENANT_ATTRIBUTES.contains(n)) {
            return Err(invalid(format!("Field '{name}' is not a field of {TENANTS}")));
        }
        named = Some(names.into_iter().map(str::to_owned).collect());
    }
    Ok(named)
}

/// `resource` with only the attributes `names`: `type`, `id` and `links` stay; an emptied
/// `attributes` member is left out.
fn sparse_tenant(mut resource: Value, names: &BTreeSet<String>) -> Value {
    if let Value::Object(map) = &mut resource {
        let empty = match map.get_mut("attributes") {
            Some(Value::Object(attributes)) => {
                attributes.retain(|k, _| names.contains(k));
                attributes.is_empty()
            }
            _ => false,
        };
        if empty {
            map.remove("attributes");
        }
    }
    resource
}

async fn list_tenants(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let (status, slug_filter, parent) = tenant_filters(&query, &state.pipeline)?;
    let wanted = tenant_fields(&query)?;
    state.platform_admin(&head).await?;
    let platform = state.settings.platform();
    let page = page(
        &query,
        platform.u64_or(PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(PAGE_SIZE_MAX, 200),
    );
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let mut tx = state.db.begin_platform(TENANTS_LIST_TX).await?;
    let total: i64 = sqlx::query_scalar(TENANT_COUNT)
        .bind(status.as_deref())
        .bind(slug_filter.as_deref())
        .bind(parent)
        .fetch_one(tx.conn())
        .await?;
    let total = u64::try_from(total).unwrap_or(0);
    let rows: Vec<TenantRow> = if offset >= total {
        Vec::new()
    } else {
        sqlx::query_as(TENANT_PAGE)
            .bind(status.as_deref())
            .bind(slug_filter.as_deref())
            .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
            .bind(i64::try_from(offset).unwrap_or(i64::MAX))
            .bind(parent)
            .fetch_all(tx.conn())
            .await?
    };
    tx.commit().await?;
    let pages = total.div_ceil(page.size);
    let builder = LinkBuilder::new(&slug);
    let path = builder.path(&["admin", "tenants"]);
    let links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    let data: Vec<Value> = rows
        .into_iter()
        .map(|row| tenant_resource(row, &builder, &state.pipeline))
        .map(|resource| match &wanted {
            Some(names) => sparse_tenant(resource, names),
            None => resource,
        })
        .collect();
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": links,
        }),
    ))
}

async fn get_tenant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let uuid = state
        .pipeline
        .stored_id(TENANTS, &id)
        .ok_or_else(|| tenant_not_found(&id))?;
    match read_tenant(&state.db, uuid, &LinkBuilder::new(&slug), &state.pipeline).await? {
        Some(resource) => Ok(document(StatusCode::OK, json!({ "data": resource }))),
        None => Err(tenant_not_found(&id)),
    }
}

/// The `data.attributes` of a JSON:API body for `target` (spec p2/40 rule 6: `409` on a type or
/// id that is not the URL's, `403` on a client id).
fn attributes(bytes: &Bytes, target: Target<'_>) -> Result<Map<String, Value>, ApiError> {
    let data = resource_object(bytes, target)?;
    match data.get("attributes") {
        Some(Value::Object(attributes)) => Ok(attributes.clone()),
        None => Ok(Map::new()),
        Some(_) => Err(ApiError::invalid("data.attributes must be an object")),
    }
}

fn required_text(attributes: &Map<String, Value>, name: &str) -> Result<String, ApiError> {
    match attributes.get(name) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        _ => Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "VALIDATION_FAILED",
            format!("{name} is required"),
            &format!("/data/attributes/{name}"),
        )),
    }
}

fn optional_text(attributes: &Map<String, Value>, name: &str) -> Option<String> {
    attributes
        .get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

// Source-only invariant, not a reusable protected-target authorization. All source effects
// finish first; no later security mutation may occur before receipt/outbox commit.
pub(crate) async fn require_unprotected_creation_source(
    tx: &mut kn_db::PlatformTx<'_>,
    tenant: TenantId,
    user: Uuid,
) -> Result<(), ApiError> {
    if !tx.has_security_metadata_guard(tenant) {
        return Err(ApiError::busy(&"creation source guard unavailable"));
    }
    let protected:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=$1 AND grantee_user_id=$2 AND revoked_at IS NULL)").bind(tenant.as_uuid()).bind(user).fetch_one(tx.conn()).await.map_err(|e|ApiError::busy(&e))?;
    if protected {
        return Err(ApiError::busy(
            &"protected creation source requires reviewed authority proof",
        ));
    }
    Ok(())
}

async fn create_tenant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let attributes = attributes(&bytes, Target::Create(TENANTS))?;
    // The allow-list (finding 16): anything else is ignored.
    let new = NewTenant {
        slug: required_text(&attributes, "slug")?,
        name: required_text(&attributes, "name")?,
        admin_email: required_text(&attributes, "adminEmail")?,
        edition: optional_text(&attributes, "edition"),
        admin_first_name: optional_text(&attributes, "adminFirstName"),
        admin_last_name: optional_text(&attributes, "adminLastName"),
    };
    let actor = actor(&caller);
    let mut tx = state.db.begin_platform(PROVISION_TX).await?;
    let mut done = match state
        .provisioner
        .provision_from(&mut tx, &actor, None, caller.client.as_ref(), new)
        .await
    {
        Ok(done) => done,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    let id = done
        .tenant
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| ApiError::internal(&"a provisioned tenant without an id"))?;
    let target_tenant = TenantId::from_uuid(id).map_err(|_| ApiError::internal(&"provisioned tenant id invalid"))?;
    let projection = core_identity_data::security::target_in_platform(&mut tx, target_tenant, done.admin_user_id)
        .await?
        .ok_or_else(|| ApiError::internal(&"first administrator generation unavailable"))?;
    let work = core_events::invitations::WorkReference {
        id: Uuid::now_v7(),
        subject_generation: projection.subject_generation,
    };
    let tenant_id = caller.principal.tenant_id.as_uuid();
    let user_id = caller.principal.user_id;
    let initiator = match caller.amr {
        Some(kn_service::assertion::Amr::Oidc) => core_events::invitations::Initiator::Oidc { tenant_id, user_id },
        // An app's user token is held like a PAT (kn-dev spec p5/08 C17).
        Some(kn_service::assertion::Amr::Pat | kn_service::assertion::Amr::App) => {
            core_events::invitations::Initiator::Pat { tenant_id, user_id }
        }
        // A service principal never provisions a tenant (spec p4/02 C18: it holds no
        // platform-admin grant and reaches no session-only route).
        Some(kn_service::assertion::Amr::Service) => {
            return Err(ApiError::forbidden("A service principal cannot provision a tenant"));
        }
        // A delegated request is never a platform admin (kn-dev spec p5/01 C11).
        Some(kn_service::assertion::Amr::Delegated) => {
            return Err(ApiError::forbidden("A delegated token cannot provision a tenant"));
        }
        // An impersonation never provisions a tenant (kn-dev spec p10/14 R47).
        Some(kn_service::assertion::Amr::Impersonation) => {
            return Err(ApiError::forbidden("An impersonation cannot provision a tenant"));
        }
        None => return Err(ApiError::busy(&"verified provision provenance unavailable")),
    };
    let context = kn_nats::EventContext {
        correlation_id: None,
        user_id: None,
        org_node: None,
    };
    require_unprotected_creation_source(&mut tx, target_tenant, done.admin_user_id).await?;
    done.pending.push(
        core_events::invitations::emit_platform(
            state.pipeline.emitter(),
            &mut tx,
            target_tenant,
            &context,
            done.admin_user_id,
            &work,
            &initiator,
        )
        .await
        .map_err(|e| ApiError::internal(&e))?,
    );
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, done.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    let resource = read_tenant(&state.db, id, &LinkBuilder::new(&slug), &state.pipeline)
        .await?
        .ok_or_else(|| ApiError::internal(&"a provisioned tenant is missing"))?;
    Ok(created(
        json!({ "data": resource, "meta": { "adminUserId": state.pipeline.wire_id("users", done.admin_user_id), "adminIdentityWork":work } }),
    ))
}

fn invalid_transition(detail: String) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, INVALID_STATUS_TRANSITION, detail)
}

async fn update_tenant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let uuid = state
        .pipeline
        .stored_id(TENANTS, &id)
        .ok_or_else(|| tenant_not_found(&id))?;
    let tenant = TenantId::from_uuid(uuid).map_err(|_| tenant_not_found(&id))?;
    let attributes = attributes(&bytes, Target::Update(TENANTS, &id))?;
    let current = reads::tenant(&state.db, tenant)
        .await?
        .ok_or_else(|| tenant_not_found(&id))?;
    if current.status == TenantStatus::Decommissioned {
        return Err(invalid_transition("A decommissioned tenant cannot be changed".into()));
    }
    // The allow-list (finding 16): `slug` goes through so a different value is `400` `immutable`.
    let mut body = Record::new();
    for name in ["name", "edition", "status", "slug"] {
        if let Some(value) = attributes.get(name) {
            body.insert(name.to_owned(), value.clone());
        }
    }
    let target = match body.get("status").and_then(Value::as_str) {
        Some(raw) => {
            let to: TenantStatus = raw.parse().map_err(|_| {
                ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_FAILED",
                    format!("Unknown status {raw}"),
                    "/data/attributes/status",
                )
            })?;
            (to != current.status).then_some(to)
        }
        None => None,
    };
    if let Some(to) = target {
        check_transition(current.status, to).map_err(|e| invalid_transition(e.to_string()))?;
    }
    let scope = state
        .tenants
        .scope(tenant)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(|| tenant_not_found(&id))?;
    let collection = state
        .pipeline
        .registry()
        .get(TENANTS)
        .ok_or_else(|| ApiError::internal(&"the tenants collection is missing"))?;
    let actor = actor(&caller);
    // Closed target tenant write: caller admission, target guard, then global last-admin
    // reads on ONE preparing connection. The ordinary pipeline receives only narrowed RLS.
    let authority = state
        .preparation
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"security preparation unavailable"))?;
    let caller_scope = state
        .tenants
        .scope(caller.principal.tenant_id)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(|| ApiError::internal(&"the caller's tenant is missing"))?;
    let mut prepared = authority
        .begin_with_export_guards(
            &scope,
            None,
            &[
                ExportWriteTarget::existing(scope.clone(), ExportGuardMode::RowExclusive),
                ExportWriteTarget::existing(caller_scope, ExportGuardMode::RowExclusive),
            ],
            tokio::time::Instant::now() + std::time::Duration::from_secs(30),
        )
        .await?;
    let caller_still_platform:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin g JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN tenant t ON t.id=g.grantee_tenant_id WHERE g.grantee_tenant_id=$1 AND g.grantee_user_id=$2 AND g.revoked_at IS NULL AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND t.status='ACTIVE')").bind(caller.principal.tenant_id.as_uuid()).bind(caller.principal.user_id).fetch_one(prepared.conn()).await?;
    if !caller_still_platform {
        return Err(ApiError::forbidden(PLATFORM_ADMIN_REQUIRED));
    }
    let _: Option<i32> = sqlx::query_scalar("SELECT 1 FROM pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .fetch_optional(prepared.conn())
        .await?;
    // Locked as the write below locks it, so an import batch (kn-dev spec p7/03 R2) and a status
    // change wait for each other.
    let current_status: String = sqlx::query_scalar("SELECT status FROM tenant WHERE id=$1 FOR NO KEY UPDATE")
        .bind(uuid)
        .fetch_one(prepared.conn())
        .await?;
    if let Some(to) = target {
        let from: TenantStatus = current_status
            .parse()
            .map_err(|_| ApiError::busy(&"tenant status unavailable"))?;
        check_transition(from, to).map_err(|e| invalid_transition(e.to_string()))?;
        if to == TenantStatus::Active && core_tenancy::import_open(prepared.platform(), tenant).await? {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                core_tenancy::IMPORT_IN_PROGRESS,
                "A data import into this tenant has not been verified",
            ));
        }
    }
    if target.is_some_and(|to| current_status == "ACTIVE" && to != TenantStatus::Active) {
        let remains:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id WHERE g.grantee_tenant_id<>$1 AND g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile p JOIN profile_system_permission s ON s.tenant_id=p.tenant_id AND s.profile_id=p.id WHERE p.tenant_id=u.tenant_id AND p.id=u.profile_id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))))").bind(uuid).fetch_one(prepared.conn()).await?;
        if !remains {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                grant::LAST_PLATFORM_ADMIN,
                grant::LAST_PLATFORM_ADMIN_DETAIL,
            ));
        }
    }
    // Spec p2/11: `tenant.status-changed` is a platform event and the write below runs narrowed,
    // so it goes in before the narrowing. A refused enqueue or a refused write rolls both back.
    let mut audit_pending = Vec::new();
    if let Some(to) = target {
        let queue = state
            .pipeline
            .emitter()
            .audit()
            .ok_or_else(|| ApiError::internal(&"this write needs the audit queue"))?;
        let details = kn_audit::details::TenantStatusChanged {
            from: current_status.clone(),
            to: to.as_str().to_owned(),
        };
        let event =
            core_metadata::audit::platform_builder("tenant.status-changed", &actor, None, caller.client.as_ref())
                .target(Some(kn_audit::Target::new(
                    "tenant",
                    uuid.to_string(),
                    Some(current.slug.clone()),
                )))
                .details(&details)
                .build_platform()
                .map_err(|e| ApiError::internal(&e))?;
        audit_pending.push(
            kn_audit::enqueue_platform(queue, prepared.platform(), event)
                .await
                .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?,
        );
    }
    if target.is_some() {
        // Kn-dev spec p6/03 C5: a parent's status change re-decides its sandboxes' routability
        // everywhere, through one derived `ConfigChanged` per sandbox; nothing of theirs is written.
        audit_pending.extend(sandboxes_changed(&state, prepared.platform(), uuid, caller.principal.user_id).await?);
    }
    let mut tx = prepared.narrow(kn_db::NodeBinding::root("core-authz:api")).await?;
    let request = Request::platform_admin(&actor, None, caller.client.as_ref());
    let mut written = match state
        .pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, collection, uuid, body)
        .await
    {
        Ok(written) => written,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    written.pending.append(&mut audit_pending);
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, written.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    if let Some(to) = target {
        grant::security(&actor, &format!("tenant.status.{}", to.as_str()), uuid, None);
    }
    let resource = read_tenant(&state.db, uuid, &LinkBuilder::new(&slug), &state.pipeline)
        .await?
        .ok_or_else(|| tenant_not_found(&id))?;
    Ok(document(StatusCode::OK, json!({ "data": resource })))
}

/// Kn-dev spec p6/03 C5: one `ConfigChanged` `updated` on `kn.config.tenants.changed.<sandbox id>`
/// for each sandbox of `parent`, in the parent's status write.
pub(crate) async fn sandboxes_changed(
    state: &AuthzState,
    tx: &mut kn_db::PlatformTx<'_>,
    parent: Uuid,
    user: Uuid,
) -> Result<Vec<kn_outbox::PendingReceipt>, ApiError> {
    let sandboxes: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM tenant WHERE parent_tenant_id = $1 ORDER BY id")
        .bind(parent)
        .fetch_all(tx.conn())
        .await?;
    let context = kn_nats::EventContext {
        correlation_id: None,
        user_id: Some(user),
        org_node: None,
    };
    let mut pending = Vec::with_capacity(sandboxes.len());
    for sandbox in sandboxes {
        let tenant = TenantId::from_uuid(sandbox).map_err(|e| ApiError::internal(&e))?;
        let changed = core_events::ConfigChanged {
            collection: TENANTS.to_owned(),
            record_id: sandbox,
            change: core_events::ConfigChange::Updated,
            version: None,
            changed_fields: Vec::new(),
            parents: std::collections::BTreeMap::new(),
        };
        pending.push(
            core_events::emit_platform_config_changed(
                state.pipeline.emitter(),
                tx,
                kn_outbox::EventScope::Tenant(tenant),
                &context,
                changed,
            )
            .await
            .map_err(|e| ApiError::internal(&e))?,
        );
    }
    Ok(pending)
}

/// A grant resource with its `links.self`.
fn grant_resource(mut resource: Value, links: &LinkBuilder, pipeline: &Pipeline) -> Value {
    // Kn-dev spec p10/09 R33: the grant's id and the tenant and user it names are wire ids.
    pipeline.wire_resource(
        &mut resource,
        &[("granteeTenantId", TENANTS), ("granteeUserId", "users")],
    );
    let id = resource
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Value::Object(map) = &mut resource {
        map.insert(
            "links".into(),
            json!({ "self": links.path(&["admin", "platform-admins", &id]) }),
        );
    }
    resource
}

async fn list_grants(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let links = LinkBuilder::new(&slug);
    let data: Vec<Value> = state
        .grants
        .list()
        .await?
        .into_iter()
        .map(|g| grant_resource(g, &links, &state.pipeline))
        .collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/admin/platform-admins/{id}`: one grant (its `links.self`, spec p2/40 rule 4).
async fn get_grant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let not_found = || ApiError::not_found(format!("Platform admin grant '{id}' not found"));
    let stored_id = state
        .pipeline
        .registry()
        .prefixes()
        .stored(core_tenancy::PLATFORM_ADMINS, &id)
        .map_err(|problem| not_found().with_id_problem(&problem))?
        .to_string();
    let found = state
        .grants
        .list()
        .await?
        .into_iter()
        .find(|g| g.get("id").and_then(Value::as_str) == Some(stored_id.as_str()))
        .ok_or_else(not_found)?;
    Ok(document(
        StatusCode::OK,
        json!({ "data": grant_resource(found, &LinkBuilder::new(&slug), &state.pipeline) }),
    ))
}

fn uuid_attribute(
    attributes: &Map<String, Value>,
    name: &str,
    pipeline: &Pipeline,
    collection: &str,
) -> Result<Uuid, ApiError> {
    attributes
        .get(name)
        .and_then(Value::as_str)
        .and_then(|s| pipeline.stored_id(collection, s))
        .ok_or_else(|| {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                format!("{name} must be a wire id of '{collection}'"),
                &format!("/data/attributes/{name}"),
            )
        })
}

async fn create_grant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let attributes = attributes(&bytes, Target::Create(core_tenancy::PLATFORM_ADMINS))?;
    let tenant = uuid_attribute(&attributes, "granteeTenantId", &state.pipeline, TENANTS)?;
    let user = uuid_attribute(&attributes, "granteeUserId", &state.pipeline, "users")?;
    let resource = state
        .grants
        .grant(&actor(&caller), caller.client.as_ref(), tenant, user)
        .await?;
    Ok(created(
        json!({ "data": grant_resource(resource, &LinkBuilder::new(&slug), &state.pipeline) }),
    ))
}

async fn revoke_grant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let not_found = || ApiError::not_found(format!("Platform admin grant '{id}' not found"));
    let uuid = state
        .pipeline
        .registry()
        .prefixes()
        .stored(core_tenancy::PLATFORM_ADMINS, &id)
        .map_err(|problem| not_found().with_id_problem(&problem))?;
    state
        .grants
        .revoke(&actor(&caller), caller.client.as_ref(), uuid)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(pairs: &[(&str, &str)]) -> QueryParams {
        let text: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
        kn_jsonapi::admit(Some(&text.join("&")), &TENANT_LIST).unwrap()
    }

    /// Spec p2/40 rule 2: the tenant list takes `fields[tenants]`; another type or an unknown
    /// attribute is `400`, and a sparse resource keeps `type`, `id` and `links`.
    #[test]
    fn tenant_fieldset() {
        assert_eq!(tenant_fields(&query(&[])).unwrap(), None);
        let named = tenant_fields(&query(&[("fields[tenants]", "slug,status")]))
            .unwrap()
            .unwrap();
        assert_eq!(named, BTreeSet::from(["slug".to_owned(), "status".to_owned()]));
        for bad in [("fields[tenants]", "secret"), ("fields[users]", "slug")] {
            assert!(tenant_fields(&query(&[bad])).is_err(), "{bad:?}");
        }
        let resource = json!({"type": TENANTS, "id": "t", "links": {"self": "/x"},
            "attributes": {"slug": "a", "name": "A", "status": "ACTIVE"}});
        assert_eq!(
            sparse_tenant(resource.clone(), &BTreeSet::from(["slug".to_owned()])),
            json!({"type": TENANTS, "id": "t", "links": {"self": "/x"}, "attributes": {"slug": "a"}})
        );
        assert_eq!(
            sparse_tenant(resource, &BTreeSet::from(["edition".to_owned()])),
            json!({"type": TENANTS, "id": "t", "links": {"self": "/x"}})
        );
    }

    /// Spec p1/08 R9, R10 as the tenant list reads them.
    #[test]
    fn page_parameters() {
        let p = page(&query(&[]), 20, 200);
        assert_eq!((p.number, p.size, p.requested), (1, 20, None));
        let p = page(&query(&[("page[number]", "0"), ("page[size]", "0")]), 20, 200);
        assert_eq!(
            (p.number, p.size, p.requested),
            (1, 1, None),
            "clamping up says nothing"
        );
        let p = page(&query(&[("page[number]", "x"), ("page[size]", "500")]), 20, 200);
        assert_eq!((p.number, p.size, p.requested), (1, 200, Some(500)));
        let p = page(&query(&[]), 300, 200);
        assert_eq!((p.size, p.requested), (200, None), "a clamped default says nothing");
    }
    #[sqlx::test(migrations = false)]
    async fn source_protection_check_rejects_unbound_and_protected_first_admins(
        pool: sqlx::postgres::PgPoolOptions,
        connect: sqlx::postgres::PgConnectOptions,
    ) {
        let tdb = kn_db::testing::TestDatabase::provision(pool, connect).await;
        let migrations = kn_db::migrate::Migrations::new("core", sqlx::migrate!("../kn-core/migrations"));
        kn_db::migrate::run(&tdb.database(), &[migrations], &[], &kn_db::DbOptions::default())
            .await
            .unwrap();
        let db = tdb.db();
        let tenant = TenantId::generate();
        let user = Uuid::now_v7();
        let mut tx = db
            .begin_platform("test: same-transaction source protection")
            .await
            .unwrap();
        tx.security_metadata_exclusive(tenant).await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(0x6b6e_5f61_646d_696e_i64)
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query("INSERT INTO tenant(id,slug,data_schema,name,edition,status,updated_at) VALUES($1,$2,$3,'Source','PROFESSIONAL','ACTIVE',now())").bind(tenant.as_uuid()).bind(format!("t-{}",tenant.as_uuid().simple())).bind(format!("t_{}",tenant.as_uuid().simple())).execute(tx.conn()).await.unwrap();
        sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'source@example.test','INTERNAL','ACTIVE',now())").bind(user).bind(tenant.as_uuid()).execute(tx.conn()).await.unwrap();
        require_unprotected_creation_source(&mut tx, tenant, user)
            .await
            .unwrap();
        assert_eq!(
            require_unprotected_creation_source(&mut tx, TenantId::generate(), user)
                .await
                .unwrap_err()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        sqlx::query("INSERT INTO platform_admin(id,grantee_tenant_id,grantee_user_id) VALUES($1,$2,$3)")
            .bind(Uuid::now_v7())
            .bind(tenant.as_uuid())
            .bind(user)
            .execute(tx.conn())
            .await
            .unwrap();
        assert_eq!(
            require_unprotected_creation_source(&mut tx, tenant, user)
                .await
                .unwrap_err()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM identity_creation_receipt WHERE tenant_id=$1")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await
            .unwrap();
        assert_eq!(receipts, 0);
        tx.rollback().await.unwrap();
    }

    fn attrs(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn none() -> (Option<String>, Option<String>, Option<String>, Option<String>) {
        (None, None, None, None)
    }

    fn pointer(error: &ApiError) -> String {
        error.errors()[0]["source"]["pointer"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn apply(value: Value, current: &Fields, locales: &[&str]) -> Result<(Fields, Vec<String>), ApiError> {
        let locales: Vec<String> = locales.iter().map(|l| (*l).to_owned()).collect();
        apply_values(
            &attrs(value),
            (&current.0, &current.1, &current.2, &current.3),
            &locales,
        )
    }

    /// Kn-dev spec p8/27 R21: an unknown member is `400` at its pointer; R22: a known one the
    /// tenant narrowed away is `403`.
    #[test]
    fn patch_me_keys_are_checked() {
        let all = ["firstName", "lastName", "locale", "timezone"];
        let error = check_keys(&attrs(json!({"email": "x@example.com"})), &all).unwrap_err();
        assert_eq!(
            (error.status(), pointer(&error).as_str()),
            (StatusCode::BAD_REQUEST, "/data/attributes/email")
        );
        let error = check_keys(&attrs(json!({"firstName": "A"})), &["locale", "timezone"]).unwrap_err();
        assert_eq!(error.status(), StatusCode::FORBIDDEN);
        assert!(check_keys(&attrs(json!({"locale": "fr"})), &["locale", "timezone"]).is_ok());
        assert!(check_keys(&attrs(json!({"firstName": "A"})), &[]).is_err());
        assert!(check_keys(&attrs(json!({})), &[]).is_ok());
    }

    /// R20, R23: names are cleaned and capped, a blank clears, a zone and a locale are checked.
    #[test]
    fn patch_me_values_are_checked_and_cleaned() {
        let (next, written) = apply(
            json!({"firstName": "  Ada\u{7} ", "lastName": "", "timezone": "Europe/Paris", "locale": "fr_FR"}),
            &none(),
            &["fr_FR", "en_US"],
        )
        .unwrap();
        assert_eq!(
            next,
            (
                Some("Ada".into()),
                None,
                Some("Europe/Paris".into()),
                Some("fr_FR".into())
            )
        );
        assert_eq!(written.len(), 4);
        let error = apply(json!({"timezone": "Mars/Olympus"}), &none(), &[]).unwrap_err();
        assert_eq!(
            (error.status(), pointer(&error).as_str()),
            (StatusCode::BAD_REQUEST, "/data/attributes/timezone")
        );
        let error = apply(json!({"locale": "xx_YY"}), &none(), &["en_US"]).unwrap_err();
        assert_eq!(pointer(&error), "/data/attributes/locale");
        // A locale the profile already holds stays valid after the tenant drops it from the list.
        let held = (None, None, None, Some("de_DE".to_owned()));
        assert!(apply(json!({"locale": "de_DE"}), &held, &["en_US"]).is_ok());
        // A long name is cut by the shared cleaner, never stored past its cap.
        let (next, _) = apply(json!({"firstName": "a".repeat(101)}), &none(), &[]).unwrap();
        assert!(next.0.unwrap().chars().count() <= 100);
        let error = apply(json!({"firstName": 5}), &none(), &[]).unwrap_err();
        assert_eq!(pointer(&error), "/data/attributes/firstName");
        // Null clears.
        let held = (Some("A".to_owned()), None, Some("UTC".to_owned()), None);
        let (next, _) = apply(json!({"timezone": null, "firstName": null}), &held, &[]).unwrap();
        assert_eq!(next, none());
    }

    /// R23: the same values change nothing, so the handler writes and emits nothing.
    #[test]
    fn patch_me_no_op_is_equal() {
        let held = (Some("Ada".to_owned()), Some("L".to_owned()), None, None);
        let (next, _) = apply(json!({"firstName": "Ada", "lastName": " L "}), &held, &[]).unwrap();
        assert_eq!(next, held);
    }
}
