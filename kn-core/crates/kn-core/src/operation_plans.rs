//! Operation plans (kn-dev spec p8/06 R8–R14, **security path**): a plan-tier operation an agent
//! drafts and its person carries out.
//!
//! - [`api`]: `POST`/`GET /{slug}/api/operation-plans`, `GET`/`PATCH …/{id}` (R9, R10).
//! - [`consume`]: the one route layer over every core route (R8, R12, D10): a delegated request to
//!   a plan-tier route is `403 OPERATION_NEEDS_APPROVAL` before its handler; a person's request
//!   with `Kn-Operation-Plan` reserves the plan, runs the handler and records the outcome.
//! - [`internal`]: `POST /internal/operation-plans/{id}/reservations` and `…/outcomes`, for
//!   kn-identity and kn-notify (R12).
//! - [`sweep`]: the job type `core.operation-plans.sweep` (R14): expired and abandoned plans, per
//!   tenant.
//! - [`catalog`]: kn-protocol's `generated/agent-tools.json`, parsed once.
//! - [`gate`]: who may draft (R9's one union of the two grant sets).
//! - [`store`]: the only Rust that names `operation_plan`.
//! - [`audit`]: the `operation-plan.*` events.

pub(crate) mod api;
pub(crate) mod audit;
pub(crate) mod catalog;
pub(crate) mod consume;
pub(crate) mod gate;
pub(crate) mod internal;
pub(crate) mod store;
pub mod sweep;

#[cfg(test)]
mod tests;

use axum::extract::FromRef;
use core_authz::Authenticator;
use kn_config::Secret;
use kn_db::{Db, TenantId};
use kn_service::Routes;
use kn_settings::{Settings, View};
use serde_json::{Value, json};

use store::Plan;

/// The plans' resource type.
pub const OPERATION_PLANS: &str = "operation-plans";
/// The list and create path.
pub const PLANS_PATH: &str = "/{slug}/api/operation-plans";
/// One plan's path.
pub const PLAN_PATH: &str = "/{slug}/api/operation-plans/{id}";
/// The reservation route (R12).
pub const RESERVATIONS_PATH: &str = "/internal/operation-plans/{id}/reservations";
/// The outcome route (R12).
pub const OUTCOMES_PATH: &str = "/internal/operation-plans/{id}/outcomes";
/// The sweep's job type (R14).
pub const SWEEP_TYPE: &str = "core.operation-plans.sweep";

/// `422`: the operation is not one an agent may plan (R9).
pub const OPERATION_NOT_PLANNABLE: &str = "OPERATION_NOT_PLANNABLE";
/// `422`: a parameter or body attribute names another tenant (R9).
pub const CROSS_TENANT_PLAN: &str = "CROSS_TENANT_PLAN";
/// `429`: the caller has `operations.plans.max-pending` plans pending (R9).
pub const TOO_MANY_PENDING_PLANS: &str = "TOO_MANY_PENDING_PLANS";
/// `409`: the request does not carry out the plan it names (R12), `meta.reason` says why.
pub const PLAN_MISMATCH: &str = "PLAN_MISMATCH";

/// The `operations.plans.*` settings (R9, R12), read per request and clamped to their ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlanSettings {
    pub(crate) ttl_seconds: i64,
    pub(crate) max_pending: i64,
    pub(crate) max_body_bytes: usize,
    pub(crate) reservation_seconds: i64,
}

impl PlanSettings {
    /// The values of `view`, each clamped to its definition's range.
    pub(crate) fn of_view(view: &View) -> Self {
        let get = |key: &str, default: u64, min: u64, max: u64| view.u64_or(key, default).clamp(min, max);
        Self {
            ttl_seconds: i64::try_from(get("operations.plans.ttl-seconds", 3600, 300, 86_400)).unwrap_or(3600),
            max_pending: i64::try_from(get("operations.plans.max-pending", 50, 1, 1000)).unwrap_or(50),
            max_body_bytes: usize::try_from(get("operations.plans.max-body-bytes", 65_536, 1024, 262_144))
                .unwrap_or(65_536),
            reservation_seconds: i64::try_from(get("operations.plans.reservation-seconds", 120, 30, 600))
                .unwrap_or(120),
        }
    }

    /// The tenant's effective values; the platform's when the tenant's view cannot be read.
    pub(crate) async fn of(settings: &Settings, tenant: TenantId) -> Self {
        match settings.tenant(tenant).await {
            Ok(view) => Self::of_view(&view),
            Err(_) => Self::of_view(&settings.platform()),
        }
    }
}

/// The routes' and the layer's state.
#[derive(Clone)]
pub struct OperationPlans {
    pub(crate) auth: Authenticator,
    pub(crate) db: Db,
    pub(crate) settings: Settings,
    pub(crate) emitter: core_outbox::Emitter,
    pub(crate) tenants: core_tenancy::TenantRegistry,
    pub(crate) internal_token: Secret<String>,
}

impl std::fmt::Debug for OperationPlans {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperationPlans").finish_non_exhaustive()
    }
}

impl OperationPlans {
    /// The state; `emitter` must carry the audit queue (R14).
    pub fn new(
        auth: Authenticator,
        db: Db,
        settings: Settings,
        emitter: core_outbox::Emitter,
        tenants: core_tenancy::TenantRegistry,
        internal_token: Secret<String>,
    ) -> Self {
        Self {
            auth,
            db,
            settings,
            emitter,
            tenants,
            internal_token,
        }
    }

    /// The audit queue, which every plan write needs.
    pub(crate) fn audit(&self) -> Result<&kn_audit::AuditQueue, core_authz::error::ApiError> {
        self.emitter
            .audit()
            .ok_or_else(|| core_authz::error::ApiError::internal(&"operation plans need the audit queue"))
    }
}

/// The list's policy: pages and `filter[state]`.
const LIST: kn_jsonapi::Policy = kn_jsonapi::Policy::new().page().filter();

/// Adds the plan routes and the internal reservation and outcome routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    OperationPlans: FromRef<S>,
{
    use core_authz::error::enveloped;
    routes
        .post_api(PLANS_PATH, &kn_jsonapi::Policy::NONE, enveloped(api::create))
        .get_api(PLANS_PATH, &LIST, enveloped(api::list))
        .get_api(PLAN_PATH, &kn_jsonapi::Policy::NONE, enveloped(api::get))
        .patch_api(PLAN_PATH, &kn_jsonapi::Policy::NONE, enveloped(api::withdraw))
        .post(RESERVATIONS_PATH, internal::reserve_route)
        .post(OUTCOMES_PATH, internal::outcome_route)
}

/// `kelta approve <id>`.
pub(crate) fn approve_command(id: uuid::Uuid) -> String {
    format!("kelta approve {id}")
}

/// A plan as an `operation-plans` resource object (`operation-plan.v1`).
pub(crate) fn resource(plan: &Plan, links: &kn_jsonapi::LinkBuilder) -> Value {
    let id = plan.id.to_string();
    let basis = plan
        .basis
        .as_ref()
        .map_or(Value::Null, |(kind, digest)| json!({ "kind": kind, "digest": digest }));
    let outcome = plan.outcome.as_ref().map_or(
        Value::Null,
        |(status, codes)| json!({ "status": status, "errorCodes": codes }),
    );
    let body = if plan.body.is_null() {
        Value::Null
    } else {
        plan.body.clone()
    };
    json!({
        "type": OPERATION_PLANS,
        "id": id,
        "attributes": {
            "operation": plan.operation,
            "parameters": plan.parameters,
            "body": body,
            "basis": basis,
            "note": plan.note,
            "state": plan.state,
            "requestDigest": plan.request_digest,
            "method": plan.method,
            "pathTemplate": plan.path_template,
            "expiresAt": plan.expires_at,
            "createdAt": plan.created_at,
            "decidedAt": plan.decided_at,
            "outcome": outcome,
            "approveCommand": approve_command(plan.id),
        },
        "relationships": {
            "requestedBy": { "data": { "type": "users", "id": plan.requested_by.to_string() } },
            "via": { "data": plan.via.map_or(Value::Null, |via| json!({ "type": "users", "id": via.to_string() })) },
        },
        "links": { "self": links.resource(OPERATION_PLANS, &id) },
    })
}
