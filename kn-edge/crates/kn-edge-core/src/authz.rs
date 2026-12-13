//! The route check (spec p1/10 → Route check; pipeline step 12; startup task 7).
//!
//! An in-process Cedar decision for every request with a principal. The platform policy set is
//! data: core serves it on `GET /internal/edge-route-policies`, the edge compiles it with
//! kn-routes' `policies::compile` (strict validation against the route-check schema) at startup
//! and again only in the `edge-route-policies` config handler (rule 3). A failed or rebuilding set closes
//! admission; its last document is diagnostic only. Entities and the request are built against the schema; a construction
//! error, or a decision with any diagnostic error, answers `403 Access denied` and logs
//! `authz.error`, whatever the decision says (finding 7: Cedar skips an erroring policy, so an
//! erroring `forbid` would let a `permit` through).

use std::collections::{HashMap, HashSet};
use std::str::FromStr as _;
use std::sync::{Arc, RwLock};

use arc_swap::ArcSwapOption;
use cedar_policy::{
    Authorizer, Context, Decision, Effect, Entities, Entity, EntityId, EntityTypeName, EntityUid, PolicySet, Request,
    RestrictedExpression,
};
use kn_nats::config::ConfigDelivery;
use kn_routes::Route;
use kn_routes::policies::{PolicyRefused, compile, schema};
use serde::Deserialize;

use crate::audit;
use crate::clients::{CallError, CoreApi};
use crate::errors::EdgeError;
use crate::metrics::metrics;
use crate::principal::Principal;

/// The config resource of the route policies (`kn.config.edge-route-policies.changed`).
pub const EDGE_ROUTE_POLICIES: &str = "edge-route-policies";

/// The body of `GET /internal/edge-route-policies`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyDoc {
    /// Grows with every change.
    pub version: i64,
    /// The Cedar text.
    pub policies: String,
}

/// A compiled, validated set.
#[derive(Clone, Debug)]
pub struct CompiledPolicies {
    version: i64,
    set: PolicySet,
}

impl CompiledPolicies {
    /// Compiles a fetched set.
    pub fn compile(doc: &PolicyDoc) -> Result<Self, PolicyRefused> {
        Ok(Self {
            version: doc.version,
            set: compile(&doc.policies)?,
        })
    }

    /// The set's version.
    pub fn version(&self) -> i64 {
        self.version
    }
}

/// Why a load or a handler failed.
#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    /// Core gave no usable answer.
    #[error("route policy fetch failed: {0}")]
    Fetch(#[from] CallError),
    /// The set was refused; the last set stays for diagnostics only.
    #[error("route policies refused: {0}")]
    Refused(PolicyRefused),
    /// The response no longer meets the observed version/follower publication barrier.
    #[error("obsolete or below-watermark platform route policies")]
    Obsolete,
}

/// The outcome of one evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Allowed.
    Allow,
    /// Denied by default: no `permit` applied.
    DefaultDeny,
    /// A satisfied `forbid`.
    Forbid,
    /// Cedar refused to build the entities or the request, or reported an evaluation error.
    Error(String),
}

pub(crate) fn uid(type_name: &str, id: &str) -> Result<EntityUid, String> {
    let name = EntityTypeName::from_str(type_name).map_err(|e| e.to_string())?;
    Ok(EntityUid::from_type_name_and_id(name, EntityId::new(id)))
}

fn string_set<'a>(items: impl IntoIterator<Item = &'a String>) -> RestrictedExpression {
    RestrictedExpression::new_set(items.into_iter().map(|s| RestrictedExpression::new_string(s.clone())))
}

/// The attributes of the `User` entity.
pub fn user_attributes(principal: &Principal) -> HashMap<String, RestrictedExpression> {
    subject_attributes(
        &principal.system_permissions,
        &principal.user_type,
        principal.platform_admin,
    )
}

/// The attributes of a `User` entity with these facts: a principal's, or a guest's, which has no
/// principal (kn-dev spec p2/25).
pub(crate) fn subject_attributes(
    permissions: &[String],
    user_type: &str,
    platform_admin: bool,
) -> HashMap<String, RestrictedExpression> {
    HashMap::from([
        ("permissions".to_owned(), string_set(permissions)),
        (
            "userType".to_owned(),
            RestrictedExpression::new_string(user_type.to_owned()),
        ),
        (
            "platformAdmin".to_owned(),
            RestrictedExpression::new_bool(platform_admin),
        ),
    ])
}

/// The two sides of a delegated token's route check (kn-dev spec p5/01 C11, C14): the caller as
/// themself, and the acting install's delegation profile as a grant set only. Both must permit.
///
/// - The caller's side is `caller` with `platform_admin` false, whatever the caller holds: a
///   delegated request is never a platform admin.
/// - The delegation side is `actor`'s [`Principal::delegation_profile_id`], read from core's
///   principal answer, never from the token and never from the actor's own `profileId`. It
///   takes the caller's `userType`, so a rule about the caller's kind holds on both sides, and
///   `platform_admin` false. `API_ACCESS` holds on it always
///   ([`crate::tenant_policies::TenantPolicies::check_delegated`]).
///
/// An actor with no delegation profile (its install declares no acting route) refuses: `403
/// Access denied`, never an allow.
pub fn delegated_sides(caller: &Principal, actor: &Principal) -> Result<(Principal, Principal), EdgeError> {
    let Some(delegation_profile) = actor.delegation_profile_id else {
        audit::authz_error("delegated", "acting principal has no delegation profile");
        return Err(EdgeError::AccessDenied);
    };
    let caller_side = Principal {
        platform_admin: false,
        ..caller.clone()
    };
    let delegation_side = Principal {
        user_id: actor.user_id,
        tenant_id: caller.tenant_id,
        user_type: caller.user_type.clone(),
        status: actor.status.clone(),
        status_changed_at: actor.status_changed_at,
        profile_id: Some(delegation_profile),
        system_permissions: Vec::new(),
        platform_admin: false,
        retired_at: None,
        tenant_module_id: actor.tenant_module_id,
        delegation_profile_id: None,
        assignment: None,
    };
    Ok((caller_side, delegation_side))
}

/// The attributes of the `Route` entity.
pub fn route_attributes(route: &Route) -> HashMap<String, RestrictedExpression> {
    let mut attributes = HashMap::from([
        ("id".to_owned(), RestrictedExpression::new_string(route.id.clone())),
        ("tags".to_owned(), string_set(&route.tags)),
    ]);
    if let Some(permission) = &route.permission {
        attributes.insert(
            "permission".to_owned(),
            RestrictedExpression::new_string(permission.clone()),
        );
    }
    attributes
}

/// Evaluates `set` for a principal of type `principal_type` with `user` attributes on a
/// resource of type `resource_type` with `route` attributes, in the context `{amr}` (how the
/// credential was verified, `oidc` or `pat`; kn-sdk-rust v0.13 schema), everything checked
/// against the schema.
pub fn evaluate(
    set: &PolicySet,
    principal: (&str, &str, HashMap<String, RestrictedExpression>),
    resource: (&str, &str, HashMap<String, RestrictedExpression>),
    amr: &str,
) -> Verdict {
    let build = || -> Result<(Request, Entities), String> {
        let principal_uid = uid(principal.0, principal.1)?;
        let resource_uid = uid(resource.0, resource.1)?;
        let user = Entity::new(principal_uid.clone(), principal.2, HashSet::new()).map_err(|e| e.to_string())?;
        let route = Entity::new(resource_uid.clone(), resource.2, HashSet::new()).map_err(|e| e.to_string())?;
        let entities = Entities::from_entities([user, route], Some(schema())).map_err(|e| e.to_string())?;
        let request = Request::new(
            principal_uid,
            uid("Action", "route")?,
            resource_uid,
            Context::from_pairs([("amr".to_owned(), RestrictedExpression::new_string(amr.to_owned()))])
                .map_err(|e| e.to_string())?,
            Some(schema()),
        )
        .map_err(|e| e.to_string())?;
        Ok((request, entities))
    };
    let (request, entities) = match build() {
        Ok(built) => built,
        Err(problem) => return Verdict::Error(problem),
    };
    evaluate_request(set, &request, &entities)
}

/// Shared diagnostic-sensitive evaluation for platform and tenant sets with identical bindings.
pub(crate) fn evaluate_request(set: &PolicySet, request: &Request, entities: &Entities) -> Verdict {
    let response = Authorizer::new().is_authorized(request, set, entities);
    let errors: Vec<String> = response.diagnostics().errors().map(ToString::to_string).collect();
    if !errors.is_empty() {
        return Verdict::Error(errors.join("; "));
    }
    match response.decision() {
        Decision::Allow => Verdict::Allow,
        Decision::Deny => {
            let forbid = response
                .diagnostics()
                .reason()
                .any(|id| set.policy(id).is_some_and(|p| p.effect() == Effect::Forbid));
            if forbid { Verdict::Forbid } else { Verdict::DefaultDeny }
        }
    }
}

#[derive(Debug, Default)]
struct PolicyState {
    epoch: u64,
    minimum: i64,
    usable: bool,
}

/// The route-policy registry and the route check.
#[derive(Clone)]
pub struct Policies {
    core: Arc<dyn CoreApi>,
    current: Arc<ArcSwapOption<CompiledPolicies>>,
    apply: Arc<tokio::sync::Mutex<()>>,
    state: Arc<RwLock<PolicyState>>,
}

impl std::fmt::Debug for Policies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Policies")
            .field("version", &self.current.load().as_ref().map(|p| p.version()))
            .finish_non_exhaustive()
    }
}

impl Policies {
    /// An empty registry over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            current: Arc::new(ArcSwapOption::empty()),
            apply: Arc::new(tokio::sync::Mutex::new(())),
            state: Arc::new(RwLock::new(PolicyState::default())),
        }
    }

    /// Whether the first load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.state.read().is_ok_and(|state| state.usable) && self.current.load().is_some()
    }

    /// The current set.
    pub fn current(&self) -> Option<Arc<CompiledPolicies>> {
        self.current.load_full()
    }

    async fn fetch(&self) -> Result<CompiledPolicies, PolicyError> {
        let doc = self.core.edge_route_policies().await?;
        CompiledPolicies::compile(&doc).map_err(|refused| {
            tracing::error!(
                version = doc.version,
                diagnostics = %refused,
                "route policies refused; retained last document is unusable"
            );
            metrics().route_policy_rejected();
            PolicyError::Refused(refused)
        })
    }

    /// Direct observed invalidation closes platform admission before any async reload.
    pub fn invalidate(&self) {
        if let Ok(mut state) = self.state.write() {
            state.epoch = state.epoch.saturating_add(1);
            state.usable = false;
        }
    }

    async fn reload(&self, minimum: Option<i64>) -> Result<(), PolicyError> {
        let ticket = {
            let mut state = self.state.write().map_err(|_| PolicyError::Obsolete)?;
            state.epoch = state.epoch.saturating_add(1);
            state.usable = false;
            if let Some(minimum) = minimum {
                if minimum < 0 {
                    return Err(PolicyError::Obsolete);
                }
                state.minimum = state.minimum.max(minimum);
            }
            if state.epoch == u64::MAX {
                return Err(PolicyError::Obsolete);
            }
            state.epoch
        };
        // Capture the publication ticket before waiting: a newer invalidation cancels this
        // work even while another config delivery holds the serial reload mutex.
        let _apply = self.apply.lock().await;
        let compiled = self.fetch().await?;
        let mut state = self.state.write().map_err(|_| PolicyError::Obsolete)?;
        if state.epoch != ticket
            || compiled.version() < state.minimum
            || self
                .current
                .load()
                .as_ref()
                .is_some_and(|old| compiled.version() < old.version())
        {
            return Err(PolicyError::Obsolete);
        }
        state.minimum = state.minimum.max(compiled.version());
        self.current.store(Some(Arc::new(compiled)));
        state.usable = true;
        Ok(())
    }

    /// Startup load; after an invalidation even a retained diagnostic document must be fetched
    /// and validated again before it becomes usable.
    pub async fn load(&self) -> Result<(), PolicyError> {
        if self.is_loaded() {
            return Ok(());
        }
        self.reload(None).await
    }

    /// Configuration lifecycle only. Invalid or older replies retain a diagnostic reference,
    /// never usable last-good admission.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), PolicyError> {
        if !delivery.is_reloaded() && delivery.collection() != Some(EDGE_ROUTE_POLICIES) {
            return Ok(());
        }
        self.reload(delivery.changed().and_then(|change| change.version)).await
    }

    pub(crate) fn with_set<R>(&self, decide: impl FnOnce(&PolicySet) -> R) -> Option<R> {
        let state = self.state.read().ok()?;
        if !state.usable {
            return None;
        }
        let current = self.current.load_full()?;
        Some(decide(&current.set))
    }

    /// The route check of `principal` on `route` (step 12) for an access token (`amr` `oidc`).
    pub fn check(&self, route: &Route, principal: &Principal) -> Result<(), EdgeError> {
        self.check_as(route, principal, crate::assertion::AMR_OIDC)
    }

    /// The route check of `principal` on `route` (step 12), in the context `{amr}`: `oidc` for an
    /// access token, `pat` for a personal access token (kn-dev spec p2/01 → Route policy).
    pub fn check_as(&self, route: &Route, principal: &Principal, amr: &str) -> Result<(), EdgeError> {
        let user_id = principal.user_id.to_string();
        let Some(verdict) = self.with_set(|set| {
            evaluate(
                set,
                ("User", &user_id, user_attributes(principal)),
                ("Route", &route.id, route_attributes(route)),
                amr,
            )
        }) else {
            audit::authz_error(&route.id, "no usable route policies");
            return Err(EdgeError::PolicyUnavailable);
        };
        verdict_result(route, verdict, || self.fingerprint())
    }

    /// The fingerprint of the current set: a denial under a changed set opens a new audit window
    /// (spec p2/11 → Keys).
    pub(crate) fn fingerprint(&self) -> String {
        let version = self.current.load().as_ref().map_or(0, |set| set.version());
        format!("platform:{version}")
    }
}

/// The answer to `verdict`. `policy` names the set that decided, for a denial without a
/// permission; a verdict that is no decision stays [`EdgeError::AccessDenied`].
pub(crate) fn verdict_result(
    route: &Route,
    verdict: Verdict,
    policy: impl FnOnce() -> String,
) -> Result<(), EdgeError> {
    match verdict {
        Verdict::Allow => Ok(()),
        Verdict::Forbid => {
            audit::authz_denied(&route.id, route.permission.as_deref(), true);
            Err(EdgeError::PolicyDenied(policy()))
        }
        Verdict::DefaultDeny => {
            audit::authz_denied(&route.id, route.permission.as_deref(), false);
            Err(match &route.permission {
                Some(permission) => EdgeError::InsufficientPermissions(permission.clone()),
                None => EdgeError::PolicyDenied(policy()),
            })
        }
        Verdict::Error(diagnostics) => {
            audit::authz_error(&route.id, &diagnostics);
            Err(EdgeError::AccessDenied)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use jiff::Timestamp;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};
    use uuid::Uuid;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, FakeCore, SEEDED_POLICIES};

    fn principal(permissions: &[&str], user_type: &str) -> Principal {
        Principal {
            user_id: Uuid::now_v7(),
            tenant_id: Uuid::now_v7(),
            user_type: user_type.to_owned(),
            status: "ACTIVE".to_owned(),
            status_changed_at: Timestamp::UNIX_EPOCH,
            profile_id: Some(Uuid::now_v7()),
            system_permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
            platform_admin: false,
            retired_at: None,
            tenant_module_id: None,
            delegation_profile_id: None,
            assignment: None,
        }
    }

    async fn loaded(text: &str) -> Policies {
        let core = Arc::new(FakeCore::default());
        core.set_policies(1, text);
        let policies = Policies::new(core);
        policies.load().await.unwrap();
        policies
    }

    fn admin_route() -> Route {
        let mut route = testing::route("core.api.admin", "/api/admin/**");
        route.tags = vec!["admin".to_owned()];
        route
    }

    #[tokio::test]
    async fn permission_granted_allows() {
        let policies = loaded(SEEDED_POLICIES).await;
        let route = testing::route("core.api", "/api/**");
        assert_eq!(policies.check(&route, &principal(&["API_ACCESS"], "INTERNAL")), Ok(()));
    }

    #[tokio::test]
    async fn permission_missing_is_403_naming_it() {
        let policies = loaded(SEEDED_POLICIES).await;
        let route = testing::route("core.api", "/api/**");
        let denied = policies
            .check(&route, &principal(&["VIEW_SETUP"], "INTERNAL"))
            .unwrap_err();
        assert_eq!(denied, EdgeError::InsufficientPermissions("API_ACCESS".into()));
        assert_eq!(denied.detail(), "Insufficient permissions: API_ACCESS required");
    }

    #[tokio::test]
    async fn route_without_permission_allows() {
        let policies = loaded(SEEDED_POLICIES).await;
        let mut route = testing::route("identity.claim-links", "/claim-links");
        route.permission = None;
        assert_eq!(policies.check(&route, &principal(&[], "INTERNAL")), Ok(()));
    }

    #[tokio::test]
    async fn anonymous_on_optional_route_has_no_check() {
        let builder = testing::EdgeBuilder::new();
        // A policy set that would deny everyone: an anonymous call never reaches it.
        builder
            .core
            .set_policies(1, "forbid (principal, action == Action::\"route\", resource);");
        let edge = builder.build_loaded().await;
        let Decision::Forward(plan) = edge
            .decide(&testing::head("GET", "/acme/api/tenants", &[]), Phase::Ready)
            .await
        else {
            panic!("anonymous tenant view not forwarded");
        };
        assert_eq!(plan.route_id, "core.api.tenants");
        assert_eq!(builder.core.principal_calls(), 0);
        // With a credential the same route is checked (and here denied).
        let head = testing::authorized(&builder, "GET", "/acme/api/tenants", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Reply(ref r) if r.status == 403));
    }

    #[tokio::test]
    async fn portal_user_on_admin_route_is_403() {
        let policies = loaded(SEEDED_POLICIES).await;
        let denied = policies
            .check(&admin_route(), &principal(&["API_ACCESS"], "PORTAL"))
            .unwrap_err();
        assert_eq!(denied, EdgeError::PolicyDenied("platform:1".into()));
        // An internal user with the permission passes.
        assert_eq!(
            policies.check(&admin_route(), &principal(&["API_ACCESS"], "INTERNAL")),
            Ok(())
        );
    }

    #[tokio::test]
    async fn portal_user_elsewhere_allowed() {
        let policies = loaded(SEEDED_POLICIES).await;
        let route = testing::route("core.api", "/api/**");
        assert_eq!(policies.check(&route, &principal(&["API_ACCESS"], "PORTAL")), Ok(()));
    }

    #[test]
    fn policies_validate_strictly_against_the_schema() {
        assert!(compile(SEEDED_POLICIES).is_ok());
        for bad in [
            // An attribute the schema does not declare.
            "permit (principal, action == Action::\"route\", resource) when { principal.role == \"admin\" };",
            // An optional attribute read without `has`.
            "permit (principal, action == Action::\"route\", resource) when { principal.permissions.contains(resource.permission) };",
            // A type error.
            "permit (principal, action == Action::\"route\", resource) when { principal.platformAdmin == \"yes\" };",
            // An action the schema does not declare.
            "permit (principal, action == Action::\"read\", resource);",
            "",
        ] {
            assert!(compile(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn evaluation_error_denies() {
        // The forbid overflows on evaluation; Cedar skips it, so the permit alone would allow.
        let text = format!(
            "{SEEDED_POLICIES}\nforbid (principal, action == Action::\"route\", resource) when {{ 9223372036854775807 + 1 > 0 }};"
        );
        let policies = loaded(&text).await;
        let route = testing::route("core.api", "/api/**");
        let logs = testing::capture_logs(|| {
            assert_eq!(
                policies.check(&route, &principal(&["API_ACCESS"], "INTERNAL")),
                Err(EdgeError::AccessDenied)
            );
        });
        assert!(logs.contains("authz.error"), "{logs}");
    }

    #[tokio::test]
    async fn entity_missing_attribute_denies() {
        let policies = loaded(SEEDED_POLICIES).await;
        let set = &policies.current().unwrap().set;
        let mut user = user_attributes(&principal(&["API_ACCESS"], "INTERNAL"));
        user.remove("platformAdmin");
        let route = testing::route("core.api", "/api/**");
        let verdict = evaluate(
            set,
            ("User", "u1", user),
            ("Route", "core.api", route_attributes(&route)),
            "oidc",
        );
        assert!(matches!(verdict, Verdict::Error(_)), "{verdict:?}");
    }

    /// kn-dev spec p3/05 C11: a `session-only` route (the platform credentials) answers only a
    /// signed-in session. A personal access token, a guest and a missing `amr` are refused.
    #[tokio::test]
    async fn pat_and_missing_amr_are_refused_on_session_only() {
        let policies = loaded(SEEDED_POLICIES).await;
        let mut route = admin_route();
        route.tags.push("session-only".to_owned());
        let mut admin = principal(&["API_ACCESS"], "INTERNAL");
        admin.platform_admin = true;
        assert_eq!(policies.check_as(&route, &admin, crate::assertion::AMR_OIDC), Ok(()));
        for amr in [crate::assertion::AMR_PAT, crate::guest::AMR, ""] {
            let denied = policies.check_as(&route, &admin, amr).unwrap_err();
            assert!(matches!(denied, EdgeError::PolicyDenied(_)), "amr {amr:?}: {denied:?}");
        }
        // Without `amr` the request does not validate: no decision, so no access.
        let request = Request::new(
            uid("User", "u1").unwrap(),
            uid("Action", "route").unwrap(),
            uid("Route", &route.id).unwrap(),
            Context::empty(),
            Some(schema()),
        );
        assert!(request.is_err(), "a context without amr is refused by the schema");
        // The tag alone changes nothing for an access token, and a PAT keeps untagged routes.
        let plain = testing::route("core.api", "/api/**");
        let member = principal(&["API_ACCESS"], "INTERNAL");
        assert_eq!(policies.check_as(&plain, &member, crate::assertion::AMR_PAT), Ok(()));
    }

    /// kn-dev spec p4/02 C23: `session-only` admits `oidc` alone, so a service principal's token
    /// is refused as a PAT is.
    #[tokio::test]
    async fn session_only_admits_oidc_only() {
        let policies = loaded(SEEDED_POLICIES).await;
        let mut route = admin_route();
        route.tags.push("session-only".to_owned());
        let mut admin = principal(&["API_ACCESS"], "INTERNAL");
        admin.platform_admin = true;
        assert_eq!(policies.check_as(&route, &admin, crate::assertion::AMR_OIDC), Ok(()));
        let service = principal(&["API_ACCESS"], "SERVICE");
        for (who, amr) in [
            (&admin, crate::assertion::AMR_SERVICE),
            (&service, crate::assertion::AMR_SERVICE),
            (&admin, "unknown"),
        ] {
            let denied = policies.check_as(&route, who, amr).unwrap_err();
            assert!(matches!(denied, EdgeError::PolicyDenied(_)), "amr {amr:?}: {denied:?}");
        }
    }

    /// kn-dev spec p4/02 C18: a credential-issuance route (a PAT mint, a claim link) admits
    /// `oidc` alone: `pat`, `service` and any unknown `amr` are refused at the edge.
    #[tokio::test]
    async fn credential_issuance_admits_oidc_only() {
        let policies = loaded(SEEDED_POLICIES).await;
        let mut route = testing::route("core.api.me.tokens.mint", "/api/me/tokens");
        route.tags.push("credential-issuance".to_owned());
        let member = principal(&["API_ACCESS"], "INTERNAL");
        assert_eq!(policies.check_as(&route, &member, crate::assertion::AMR_OIDC), Ok(()));
        for amr in [crate::assertion::AMR_PAT, crate::assertion::AMR_SERVICE, "unknown"] {
            let denied = policies.check_as(&route, &member, amr).unwrap_err();
            assert!(matches!(denied, EdgeError::PolicyDenied(_)), "amr {amr:?}: {denied:?}");
        }
        // An untagged route admits a service principal like any user with the permission.
        let plain = testing::route("core.api", "/api/**");
        let service = principal(&["API_ACCESS"], "SERVICE");
        assert_eq!(
            policies.check_as(&plain, &service, crate::assertion::AMR_SERVICE),
            Ok(())
        );
    }

    #[tokio::test]
    async fn request_construction_error_denies() {
        let policies = loaded(SEEDED_POLICIES).await;
        let set = &policies.current().unwrap().set;
        let route = testing::route("core.api", "/api/**");
        // A principal of the wrong entity type: the schema refuses the request.
        let verdict = evaluate(
            set,
            ("Route", "core.api", route_attributes(&route)),
            ("Route", "core.api.admin", route_attributes(&admin_route())),
            "oidc",
        );
        assert!(matches!(verdict, Verdict::Error(_)), "{verdict:?}");
    }

    #[tokio::test]
    async fn policy_set_from_feed_replaces_on_config_changed() {
        let core = Arc::new(FakeCore::default());
        core.set_policies(1, SEEDED_POLICIES);
        let policies = Policies::new(core.clone());
        policies.load().await.unwrap();
        let route = testing::route("core.api", "/api/**");
        let user = principal(&["API_ACCESS"], "INTERNAL");
        assert_eq!(policies.check(&route, &user), Ok(()));
        core.set_policies(2, "forbid (principal, action == Action::\"route\", resource);");
        // Not before the handler runs (rule 3).
        assert_eq!(policies.check(&route, &user), Ok(()));
        policies
            .apply(&config_delivery(
                EDGE_ROUTE_POLICIES,
                None,
                Uuid::now_v7(),
                ConfigChange::Updated,
            ))
            .await
            .unwrap();
        assert_eq!(
            policies.check(&route, &user),
            Err(EdgeError::PolicyDenied("platform:2".into()))
        );
        assert_eq!(policies.current().unwrap().version(), 2);
        // `reloaded` refetches too; an older version is ignored.
        core.set_policies(1, SEEDED_POLICIES);
        assert!(matches!(
            policies.apply(&reloaded_delivery()).await,
            Err(PolicyError::Obsolete)
        ));
        assert_eq!(policies.current().unwrap().version(), 2);
        assert!(policies.check(&route, &user).is_err());
    }

    #[tokio::test]
    async fn invalid_policy_set_retains_only_diagnostic_reference() {
        let core = Arc::new(FakeCore::default());
        core.set_policies(1, SEEDED_POLICIES);
        let policies = Policies::new(core.clone());
        policies.load().await.unwrap();
        core.set_policies(
            2,
            "permit (principal, action == Action::\"route\", resource) when { principal.role == \"x\" };",
        );
        let result = policies.apply(&reloaded_delivery()).await;
        assert!(matches!(result, Err(PolicyError::Refused(_))));
        assert_eq!(policies.current().unwrap().version(), 1);
        let route = testing::route("core.api", "/api/**");
        assert_eq!(
            policies.check(&route, &principal(&["API_ACCESS"], "INTERNAL")),
            Err(EdgeError::PolicyUnavailable),
            "a closed set cannot decide: 503, never the retained set"
        );
    }

    // The two-sided route check of a delegated token (kn-dev spec p5/01 C11, C14).

    /// The route table with `core.api.reports` (`VIEW_REPORTS`) and `core.api.platform`
    /// (`MANAGE_TENANTS`).
    fn delegated_feed() -> serde_json::Value {
        let mut feed = testing::route_feed(2);
        let routes = feed["routes"].as_array_mut().unwrap();
        routes.push(
            serde_json::json!({"id": "core.api.reports", "owner": "kn-core", "base": "root",
            "tenant": true, "path": "/api/reports/**", "target": {"service": "kn-core"}, "auth": "required",
            "permission": "VIEW_REPORTS"}),
        );
        routes.push(
            serde_json::json!({"id": "core.api.platform", "owner": "kn-core", "base": "root",
            "tenant": true, "path": "/api/platform/**", "target": {"service": "kn-core"}, "auth": "required",
            "permission": "MANAGE_TENANTS"}),
        );
        feed
    }

    /// The status of a delegated `GET target` for a caller holding `caller` and an install whose
    /// principal's own profile holds `own` and whose delegation profile holds `delegated`.
    async fn delegated_status(caller: &[&str], own: &[&str], delegated: &[&str], target: &str) -> u16 {
        let builder = testing::EdgeBuilder::new();
        builder.core.set_routes(delegated_feed());
        builder.core.set_principal_permissions(builder.user, caller);
        let (actor, _) = builder.core.add_service_principal(builder.tenant, own, delegated);
        let edge = builder.build_loaded().await;
        let token = builder.delegated_token_with(actor, |_| {});
        let head = testing::head("GET", target, &[("authorization", &format!("Bearer {token}"))]);
        match edge.decide(&head, Phase::Ready).await {
            Decision::Forward(_) => 200,
            Decision::Reply(reply) => reply.status.as_u16(),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn route_check_decides_both_sides() {
        let both = ["API_ACCESS", "VIEW_REPORTS"];
        let reports = "/acme/api/reports/x";
        assert_eq!(
            delegated_status(&both, &["API_ACCESS"], &["VIEW_REPORTS"], reports).await,
            200
        );
        // The caller may, the delegation side may not.
        assert_eq!(delegated_status(&both, &["API_ACCESS"], &[], reports).await, 403);
        // The delegation side may, the caller may not.
        assert_eq!(
            delegated_status(&["API_ACCESS"], &["API_ACCESS"], &["VIEW_REPORTS"], reports).await,
            403
        );
        // `API_ACCESS` holds on the delegation side always, never on the caller's.
        assert_eq!(
            delegated_status(&["API_ACCESS"], &["API_ACCESS"], &[], "/acme/api/users").await,
            200
        );
        assert_eq!(
            delegated_status(&[], &["API_ACCESS"], &["API_ACCESS"], "/acme/api/users").await,
            403
        );
    }

    #[tokio::test]
    async fn route_check_uses_the_delegation_profile_not_the_principals() {
        let both = ["API_ACCESS", "VIEW_REPORTS"];
        let reports = "/acme/api/reports/x";
        // The principal's own profile grants the permission; its delegation profile does not.
        assert_eq!(
            delegated_status(&both, &["API_ACCESS", "VIEW_REPORTS"], &[], reports).await,
            403
        );
        // A token cannot name another profile: `profile_id` claims are never read.
        let builder = testing::EdgeBuilder::new();
        builder.core.set_routes(delegated_feed());
        builder.core.set_principal_permissions(builder.user, &both);
        let (actor, _) = builder
            .core
            .add_service_principal(builder.tenant, &["API_ACCESS", "VIEW_REPORTS"], &[]);
        let (_, granting) = builder
            .core
            .add_service_principal(builder.tenant, &["API_ACCESS"], &["VIEW_REPORTS"]);
        let edge = builder.build_loaded().await;
        let token = builder.delegated_token_with(actor, |c| {
            c["profile_id"] = serde_json::json!(granting.to_string());
            c["delegation_profile_id"] = serde_json::json!(granting.to_string());
        });
        let head = testing::head("GET", reports, &[("authorization", &format!("Bearer {token}"))]);
        let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 403);
        // Core's answer moves the principal to the granting profile: allowed after its
        // invalidation.
        builder.core.set_delegation_profile(actor, Some(granting));
        edge.principals().drop_user(actor);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        // A principal with no delegation profile (no acting route) refuses, never allows.
        builder.core.set_delegation_profile(actor, None);
        edge.principals().drop_user(actor);
        let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 403);
        // The sides themselves: the delegation side is the delegation profile, the caller's type.
        let caller = principal(&both, "PORTAL");
        let mut acting = principal(&["API_ACCESS", "VIEW_REPORTS"], "SERVICE");
        acting.delegation_profile_id = Some(granting);
        let (caller_side, delegation_side) = delegated_sides(&caller, &acting).unwrap();
        assert_eq!(caller_side.profile_id, caller.profile_id);
        assert_eq!(delegation_side.profile_id, Some(granting));
        assert_ne!(delegation_side.profile_id, acting.profile_id);
        assert_eq!(delegation_side.user_type, "PORTAL");
        assert!(delegation_side.system_permissions.is_empty());
        acting.delegation_profile_id = None;
        assert_eq!(delegated_sides(&caller, &acting), Err(EdgeError::AccessDenied));
    }

    #[tokio::test]
    async fn never_platform_admin() {
        let builder = testing::EdgeBuilder::new();
        builder.core.set_routes(delegated_feed());
        builder.core.set_principal_platform_admin(builder.user, true);
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        // The platform admin's own sign-in reaches the platform route.
        let signed_in = testing::authorized(&builder, "GET", "/acme/api/platform/tenants", &[]);
        assert!(matches!(
            edge.decide(&signed_in, Phase::Ready).await,
            Decision::Forward(_)
        ));
        // The same caller's delegated token does not.
        let token = builder.delegated_token_with(actor, |_| {});
        let head = testing::head(
            "GET",
            "/acme/api/platform/tenants",
            &[("authorization", &format!("Bearer {token}"))],
        );
        let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 403);
        // Neither side is a platform admin, whatever the caller or the actor holds.
        let mut caller = principal(&["API_ACCESS"], "INTERNAL");
        caller.platform_admin = true;
        let mut acting = principal(&["API_ACCESS"], "SERVICE");
        acting.platform_admin = true;
        acting.delegation_profile_id = Some(Uuid::now_v7());
        let (caller_side, delegation_side) = delegated_sides(&caller, &acting).unwrap();
        assert!(!caller_side.platform_admin && !delegation_side.platform_admin);
    }
}
