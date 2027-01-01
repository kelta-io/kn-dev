//! Which core routes are plan-tier operations (kn-dev spec p8/06 R1, R8, R12): a delegated token
//! never performs one (`403 OPERATION_NEEDS_APPROVAL`), and a person's request that carries
//! `Kn-Operation-Plan` consumes a plan only on one of them.
//!
//! Core keeps the plan tier only. Read and write tiers decide nothing in a service: a read is
//! granted by code (`delegated::read_intent`), never by a tag. [`PLAN_ROUTES`] is a code constant
//! checked against kn-protocol's `generated/agent-tools.json` (`kn_core::routes::tests::
//! agent_tier_matches_the_contract`), so a retag in the contract fails the build until this list
//! follows it. Adding a route here is a security review, like `delegated::REFUSED_TYPES`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

/// `403`: a delegated request to a plan-tier operation (R8).
pub const OPERATION_NEEDS_APPROVAL: &str = "OPERATION_NEEDS_APPROVAL";

/// The detail of [`OPERATION_NEEDS_APPROVAL`]: what the agent does instead.
pub const NEEDS_APPROVAL_DETAIL: &str = "A person approves this change: create an operation plan with \
     POST /api/operation-plans, and the person carries it out with kelta approve";

/// The refusal of a delegated plan-tier operation, `meta.operation` naming it.
pub fn operation_needs_approval(operation: &str) -> core_api::ApiError {
    core_api::ApiError::new(
        axum::http::StatusCode::FORBIDDEN,
        OPERATION_NEEDS_APPROVAL,
        NEEDS_APPROVAL_DETAIL,
    )
    .with_meta(
        [("operation".to_owned(), serde_json::Value::String(operation.to_owned()))]
            .into_iter()
            .collect(),
    )
}

/// The refusal of a delegated write of a plan collection, `meta.collection` naming it, and
/// `meta.operation` the records operation when the write is one an agent may plan.
pub fn collection_needs_approval(collection: &str, operation: Option<&str>) -> core_api::ApiError {
    let mut meta = serde_json::Map::new();
    meta.insert(
        "collection".to_owned(),
        serde_json::Value::String(collection.to_owned()),
    );
    if let Some(operation) = operation {
        meta.insert("operation".to_owned(), serde_json::Value::String(operation.to_owned()));
    }
    core_api::ApiError::new(
        axum::http::StatusCode::FORBIDDEN,
        OPERATION_NEEDS_APPROVAL,
        NEEDS_APPROVAL_DETAIL,
    )
    .with_meta(meta)
}

/// One plan-tier operation of core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlanRoute {
    /// The HTTP method, upper case.
    pub method: &'static str,
    /// The path template after `/{slug}`, exactly as `agent-tools.json` writes it.
    pub path: &'static str,
    /// The contract's `operationId`.
    pub operation: &'static str,
    /// A config route (`x-kn-agent.expose: config`, p8/04 R5): R8's one exception. It keeps
    /// p5/15's rules for a delegated request, so this layer never refuses it; a person's request
    /// still consumes a plan on it.
    pub config: bool,
}

const fn plan(method: &'static str, path: &'static str, operation: &'static str) -> PlanRoute {
    PlanRoute {
        method,
        path,
        operation,
        config: false,
    }
}

const fn config(method: &'static str, path: &'static str, operation: &'static str) -> PlanRoute {
    PlanRoute {
        method,
        path,
        operation,
        config: true,
    }
}

/// Every core operation tagged `x-kn-agent.tier: plan` (the contract's operations whose server is
/// `/{tenantSlug}` and whose file is under `openapi/core/`), sorted by path then method.
pub const PLAN_ROUTES: &[PlanRoute] = &[
    config("POST", "/api/admin/config/applies", "applyConfigTree"),
    config("POST", "/api/admin/config/item-resets", "createConfigItemReset"),
    plan("POST", "/api/admin/sandboxes", "createSandbox"),
    plan("DELETE", "/api/admin/sandboxes/{id}", "deleteSandbox"),
    plan("PATCH", "/api/admin/sandboxes/{id}", "updateSandbox"),
    plan("POST", "/api/admin/sandboxes/{id}/archives", "archiveSandbox"),
    plan("POST", "/api/admin/sandboxes/{id}/refreshes", "refreshSandbox"),
    plan("POST", "/api/admin/search-reindexes", "startSearchReindex"),
    plan("POST", "/api/admin/setting-values", "createSettingValue"),
    plan("DELETE", "/api/admin/setting-values/{id}", "deleteSettingValue"),
    plan("PATCH", "/api/admin/setting-values/{id}", "updateSettingValue"),
    config("POST", "/api/collection-definitions", "createCollectionDefinition"),
    config("POST", "/api/config-git-pushes", "createConfigGitPush"),
    plan("POST", "/api/credential-tests", "createCredentialTest"),
    // Served by the records route `/api/{collection}/{id}` (`credentials`).
    plan("DELETE", "/api/credentials/{id}", "deleteCredential"),
    plan("POST", "/api/module-versions", "fetchModuleVersion"),
    plan("DELETE", "/api/module-versions/{id}", "deleteModuleVersion"),
    plan("POST", "/api/oidc-provider-discoveries", "createOidcProviderDiscovery"),
    // Kn-dev spec p9/10: a custom domain's add, move, removal and check.
    plan("POST", "/api/org-node-domains", "createOrgNodeDomain"),
    plan("PATCH", "/api/org-node-domains/{id}", "updateOrgNodeDomain"),
    plan("DELETE", "/api/org-node-domains/{id}", "deleteOrgNodeDomain"),
    plan("POST", "/api/org-node-domain-checks", "createOrgNodeDomainCheck"),
    // Kn-dev spec p9/09: an email domain's add, move, removal and check.
    plan("POST", "/api/org-node-email-domains", "createOrgNodeEmailDomain"),
    plan("PATCH", "/api/org-node-email-domains/{id}", "updateOrgNodeEmailDomain"),
    plan("DELETE", "/api/org-node-email-domains/{id}", "deleteOrgNodeEmailDomain"),
    plan(
        "POST",
        "/api/org-node-email-domain-checks",
        "createOrgNodeEmailDomainCheck",
    ),
    // Kn-dev spec p9/12 R20: a provision makes a node, its values, its seeds and an invitation.
    plan("POST", "/api/org-node-provisions", "provisionOrgNode"),
    // Kn-dev spec p11/06 R31: what sends a report by itself.
    plan("POST", "/api/report-schedules", "createReportSchedule"),
    plan("DELETE", "/api/report-schedules/{id}", "deleteReportSchedule"),
    plan("PATCH", "/api/report-schedules/{id}", "changeReportSchedule"),
    // Kn-dev spec p11/02 R44: whom a report is shared with, and who owns it.
    plan("POST", "/api/report-shares", "shareReport"),
    plan("POST", "/api/report-transfers", "transferReport"),
    plan("POST", "/api/tenant-module-applies", "applyTenantModulePlan"),
    plan(
        "POST",
        "/api/tenant-module-dead-letter-replays",
        "createTenantModuleDeadLetterReplay",
    ),
    plan(
        "DELETE",
        "/api/tenant-module-dead-letters/{id}",
        "deleteTenantModuleDeadLetter",
    ),
    plan("PATCH", "/api/tenant-modules/{id}", "updateTenantModule"),
];

/// The records operations of a system collection whose `agent.write` is `plan` (R8, R9): the
/// contract's `operationId`, method and path template.
pub const RECORD_OPERATIONS: &[PlanRoute] = &[
    plan("POST", "/api/{collection}", "createRecord"),
    plan("PATCH", "/api/{collection}/{id}", "patchRecord"),
    plan("DELETE", "/api/{collection}/{id}", "deleteRecord"),
];

/// The records operation `method` performs on `/api/{collection}[/{id}]`, if it is a write.
pub fn record_operation(method: &str, with_id: bool) -> Option<&'static PlanRoute> {
    RECORD_OPERATIONS
        .iter()
        .find(|route| route.method == method && route.path.ends_with("{id}") == with_id)
}

/// The system collections whose `agent.write` is `plan` (p8/04 R7), each with its
/// `writePermission` (any of): core's package and the kernel, read once. A package that does not
/// parse refuses startup elsewhere; here it yields no name, and the test below fails.
static PLAN_COLLECTIONS: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
    let mut specs = core_model::kernel::collections();
    if let Ok(package) = core_model::package::core() {
        specs.extend(package.collections);
    }
    specs
        .into_iter()
        .filter(|spec| {
            spec.agent
                .as_ref()
                .is_some_and(|agent| agent.write == core_model::AgentWrite::Plan)
        })
        .map(|spec| (spec.name, spec.write_permission.unwrap_or_default()))
        .collect()
});

/// Whether `collection` is a system collection an agent writes only through a plan (R8).
pub fn plan_collection(collection: &str) -> bool {
    PLAN_COLLECTIONS.contains_key(collection)
}

/// The plan collections, sorted.
pub fn plan_collections() -> impl Iterator<Item = &'static str> {
    PLAN_COLLECTIONS.keys().map(String::as_str)
}

/// The `writePermission` of plan collection `collection` (any of; empty: none beyond the edge's),
/// `None` when it is not one.
pub fn plan_collection_write_permission(collection: &str) -> Option<&'static [String]> {
    PLAN_COLLECTIONS.get(collection).map(Vec::as_slice)
}

/// The plan-tier route `method path` names, `path` being the matched route's template after
/// `/{slug}`, or for a records route the request's own path after the slug (so a literal entry
/// such as `/api/credentials/{id}` matches `DELETE /api/credentials/<id>`).
pub fn plan_route(method: &str, template: &str) -> Option<&'static PlanRoute> {
    PLAN_ROUTES
        .iter()
        .find(|route| route.method == method && route.path == template)
}

/// The literal plan-tier entry a records request's concrete `path` matches (segment-wise, a
/// `{name}` segment of the entry matching any one segment).
pub fn literal_route(method: &str, path: &str) -> Option<&'static PlanRoute> {
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    PLAN_ROUTES.iter().find(|route| {
        if route.method != method {
            return false;
        }
        let pattern: Vec<&str> = route.path.trim_start_matches('/').split('/').collect();
        pattern.len() == segments.len()
            && pattern
                .iter()
                .zip(&segments)
                .all(|(p, s)| (p.starts_with('{') && p.ends_with('}') && !s.is_empty()) || p == s)
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;

    /// The plan collections are the generated surface's `agent.write: plan` ones.
    #[test]
    fn plan_collections_match_the_generated_surface() {
        let surface: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../kn-protocol/generated/system-collection-agents.json"
        ))
        .unwrap();
        let expected: BTreeSet<String> = surface["collections"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["agent"]["write"] == "plan")
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(plan_collections().map(str::to_owned).collect::<BTreeSet<_>>(), expected);
    }

    #[test]
    fn records_writes_name_their_operation() {
        assert_eq!(record_operation("POST", false).unwrap().operation, "createRecord");
        assert_eq!(record_operation("PATCH", true).unwrap().operation, "patchRecord");
        assert_eq!(record_operation("DELETE", true).unwrap().operation, "deleteRecord");
        assert!(record_operation("GET", false).is_none());
        assert!(record_operation("POST", true).is_none());
    }

    #[test]
    fn literal_routes_match_segment_wise() {
        assert_eq!(
            literal_route("DELETE", "/api/credentials/0193").unwrap().operation,
            "deleteCredential"
        );
        assert!(literal_route("DELETE", "/api/credentials").is_none());
        assert!(literal_route("GET", "/api/credentials/0193").is_none());
        assert!(literal_route("DELETE", "/api/users/0193").is_none());
        assert_eq!(
            plan_route("PATCH", "/api/admin/sandboxes/{id}").unwrap().operation,
            "updateSandbox"
        );
    }
}
