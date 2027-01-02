//! The core router.
//!
//! Every route the core service serves is added in [`routes`], through `kn_service::Routes`, so
//! the snapshot below lists the full table a core listener serves (agent guide, rule 7). Accept
//! a deliberate change with `cargo insta review`.
//!
//! The edge forwards a tenant's requests under its `/{slug}` prefix; each of those handlers
//! verifies the request's `Kn-Assertion` against that slug first (spec p1/06 C22). The
//! `/internal/**` routes are never forwarded: they check `KN_INTERNAL_TOKEN`.

use axum::extract::FromRef;
use core_api::RecordsState;
use core_authz::{AuthzState, InternalState, RecordGate};
use core_search::api::SearchState;
use core_settings::api::ApiState;
use core_settings::internal::{LayersState, QuotaUsageState};

use crate::admission::routes::AdmissionState;
use crate::audit::AuditState;
use crate::edge::internal::EdgeState;
use crate::realtime::CoreRealtime;
use crate::vault::VaultState;
use crate::webhooks::WebhookState;
use core_modules::api::ModulesState;
use kn_service::{RouteEntry, Routes};

/// The state core's handlers share: one part per route module.
#[derive(Clone)]
pub struct CoreState {
    layers: LayersState,
    settings: ApiState,
    quota_usage: QuotaUsageState,
    authz: AuthzState,
    internal: InternalState,
    edge: EdgeState,
    audit: AuditState,
    records: RecordsState<RecordGate>,
    realtime: CoreRealtime,
    admission: AdmissionState,
    search: SearchState<RecordGate>,
    vault: VaultState,
    webhooks: WebhookState,
    config_git: crate::config_git::ConfigGit,
    modules: ModulesState,
    module_signing: crate::module_signing::ModuleSigningState,
    module_routes: crate::module_routes::ModuleRoutes,
    internal_calls: crate::internal::InternalCalls,
    connected_apps: crate::connected_apps::AppsState,
    federation: crate::federation::Federation,
    bulk_jobs: crate::bulk_jobs::BulkJobs,
    documents: crate::documents::Documents,
    forms: crate::form_documents::Forms,
    snapshots: crate::data_snapshots::Snapshots,
    calculations: crate::calculations::Calculations,
    operation_plans: crate::operation_plans::OperationPlans,
    domains: crate::domains::api::DomainsState,
    certificates: crate::certificates::Certificates,
    connectors: crate::connectors::receiver::ConnectorsState,
    data_keys: crate::protection::api::DataKeysState,
    flow_scripts: std::sync::Arc<crate::scripts::FlowScripts>,
}

impl std::fmt::Debug for CoreState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreState").finish_non_exhaustive()
    }
}

impl CoreState {
    /// The state of every core route: one value per route group, wired once in `service()`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        layers: LayersState,
        settings: ApiState,
        quota_usage: QuotaUsageState,
        authz: AuthzState,
        internal: InternalState,
        edge: EdgeState,
        audit: AuditState,
        records: RecordsState<RecordGate>,
        realtime: CoreRealtime,
        admission: AdmissionState,
        search: SearchState<RecordGate>,
        vault: VaultState,
        webhooks: WebhookState,
        config_git: crate::config_git::ConfigGit,
        modules: ModulesState,
        module_signing: crate::module_signing::ModuleSigningState,
        module_routes: crate::module_routes::ModuleRoutes,
        internal_calls: crate::internal::InternalCalls,
        connected_apps: crate::connected_apps::AppsState,
        federation: crate::federation::Federation,
        bulk_jobs: crate::bulk_jobs::BulkJobs,
        documents: crate::documents::Documents,
        forms: crate::form_documents::Forms,
        snapshots: crate::data_snapshots::Snapshots,
        calculations: crate::calculations::Calculations,
        operation_plans: crate::operation_plans::OperationPlans,
        domains: crate::domains::api::DomainsState,
        certificates: crate::certificates::Certificates,
        connectors: crate::connectors::receiver::ConnectorsState,
        data_keys: crate::protection::api::DataKeysState,
        flow_scripts: std::sync::Arc<crate::scripts::FlowScripts>,
    ) -> Self {
        Self {
            layers,
            settings,
            quota_usage,
            authz,
            internal,
            edge,
            audit,
            records,
            realtime,
            admission,
            search,
            vault,
            webhooks,
            config_git,
            modules,
            module_signing,
            module_routes,
            internal_calls,
            connected_apps,
            federation,
            bulk_jobs,
            documents,
            forms,
            snapshots,
            calculations,
            operation_plans,
            domains,
            certificates,
            connectors,
            data_keys,
            flow_scripts,
        }
    }
}

impl FromRef<CoreState> for crate::protection::api::DataKeysState {
    fn from_ref(state: &CoreState) -> Self {
        state.data_keys.clone()
    }
}

impl FromRef<CoreState> for std::sync::Arc<crate::scripts::FlowScripts> {
    fn from_ref(state: &CoreState) -> Self {
        state.flow_scripts.clone()
    }
}

impl FromRef<CoreState> for crate::certificates::Certificates {
    fn from_ref(state: &CoreState) -> Self {
        state.certificates.clone()
    }
}

impl FromRef<CoreState> for crate::domains::api::DomainsState {
    fn from_ref(state: &CoreState) -> Self {
        state.domains.clone()
    }
}

impl FromRef<CoreState> for crate::operation_plans::OperationPlans {
    fn from_ref(state: &CoreState) -> Self {
        state.operation_plans.clone()
    }
}

impl FromRef<CoreState> for crate::calculations::Calculations {
    fn from_ref(state: &CoreState) -> Self {
        state.calculations.clone()
    }
}

impl FromRef<CoreState> for crate::data_snapshots::Snapshots {
    fn from_ref(state: &CoreState) -> Self {
        state.snapshots.clone()
    }
}

impl FromRef<CoreState> for crate::form_documents::Forms {
    fn from_ref(state: &CoreState) -> Self {
        state.forms.clone()
    }
}

impl FromRef<CoreState> for crate::documents::Documents {
    fn from_ref(state: &CoreState) -> Self {
        state.documents.clone()
    }
}

impl FromRef<CoreState> for crate::bulk_jobs::BulkJobs {
    fn from_ref(state: &CoreState) -> Self {
        state.bulk_jobs.clone()
    }
}

impl FromRef<CoreState> for crate::federation::Federation {
    fn from_ref(state: &CoreState) -> Self {
        state.federation.clone()
    }
}

impl FromRef<CoreState> for crate::oauth_resources::OauthResources {
    fn from_ref(state: &CoreState) -> Self {
        let (db, tenants, token) = state.connected_apps.parts();
        Self::new(db, tenants, state.module_routes.settings().clone(), token)
    }
}

impl FromRef<CoreState> for crate::connected_apps::AppsState {
    fn from_ref(state: &CoreState) -> Self {
        state.connected_apps.clone()
    }
}

impl FromRef<CoreState> for crate::internal::InternalCalls {
    fn from_ref(state: &CoreState) -> Self {
        state.internal_calls.clone()
    }
}

impl FromRef<CoreState> for crate::module_routes::ModuleRoutes {
    fn from_ref(state: &CoreState) -> Self {
        state.module_routes.clone()
    }
}

impl FromRef<CoreState> for ModulesState {
    fn from_ref(state: &CoreState) -> Self {
        state.modules.clone()
    }
}

impl FromRef<CoreState> for crate::module_signing::ModuleSigningState {
    fn from_ref(state: &CoreState) -> Self {
        state.module_signing.clone()
    }
}

impl FromRef<CoreState> for crate::connectors::receiver::ConnectorsState {
    fn from_ref(state: &CoreState) -> Self {
        state.connectors.clone()
    }
}

impl FromRef<CoreState> for WebhookState {
    fn from_ref(state: &CoreState) -> Self {
        state.webhooks.clone()
    }
}

impl FromRef<CoreState> for crate::config_git::ConfigGit {
    fn from_ref(state: &CoreState) -> Self {
        state.config_git.clone()
    }
}

impl FromRef<CoreState> for VaultState {
    fn from_ref(state: &CoreState) -> Self {
        state.vault.clone()
    }
}

impl FromRef<CoreState> for SearchState<RecordGate> {
    fn from_ref(state: &CoreState) -> Self {
        state.search.clone()
    }
}

impl FromRef<CoreState> for AdmissionState {
    fn from_ref(state: &CoreState) -> Self {
        state.admission.clone()
    }
}

impl FromRef<CoreState> for AuditState {
    fn from_ref(state: &CoreState) -> Self {
        state.audit.clone()
    }
}

impl FromRef<CoreState> for LayersState {
    fn from_ref(state: &CoreState) -> Self {
        state.layers.clone()
    }
}

impl FromRef<CoreState> for ApiState {
    fn from_ref(state: &CoreState) -> Self {
        state.settings.clone()
    }
}

impl FromRef<CoreState> for QuotaUsageState {
    fn from_ref(state: &CoreState) -> Self {
        state.quota_usage.clone()
    }
}

impl FromRef<CoreState> for AuthzState {
    fn from_ref(state: &CoreState) -> Self {
        state.authz.clone()
    }
}

impl FromRef<CoreState> for InternalState {
    fn from_ref(state: &CoreState) -> Self {
        state.internal.clone()
    }
}

impl FromRef<CoreState> for EdgeState {
    fn from_ref(state: &CoreState) -> Self {
        state.edge.clone()
    }
}

impl FromRef<CoreState> for RecordsState<RecordGate> {
    fn from_ref(state: &CoreState) -> Self {
        state.records.clone()
    }
}

impl FromRef<CoreState> for CoreRealtime {
    fn from_ref(state: &CoreState) -> Self {
        state.realtime.clone()
    }
}

fn table(
    routes: Routes<CoreState>,
    report_runs: std::sync::Arc<crate::reports::concurrency::Runs>,
) -> Routes<CoreState> {
    let routes = core_settings::internal::add(routes);
    let routes = core_settings::internal::add_quota_usage(routes);
    let routes = crate::admission::routes::add(routes);
    let routes = core_authz::internal::add(routes);
    let routes = crate::edge::internal::add(routes);
    let routes = crate::audit::add(routes);
    let routes = core_authz::api::add(routes);
    let routes = core_authz::pats::add(routes);
    let routes = core_authz::personal::add(routes);
    let routes = core_settings::api::add(routes);
    let routes = CoreRealtime::add(routes);
    let routes = core_search::api::add::<CoreState, RecordGate>(routes);
    let routes = crate::vault::add(routes);
    let routes = crate::analytics::grants::add(routes);
    let routes = crate::config_git::add(routes);
    let routes = crate::federation::add(routes);
    // Kn-dev spec p6/09 C1, C12: the bulk job create and its results.
    let routes = crate::bulk_jobs::add(routes);
    // Kn-dev spec p6/12 → Routes: generate, the record's documents, one, its file and pages.
    let routes = crate::documents::add(routes);
    // Kn-dev spec p6/17 → Routes: start, read, answer, review and sign a form; the setup routes.
    let routes = crate::form_documents::add(routes);
    // Kn-dev spec p10/07 → Routes: capture, the list, one snapshot, its items, `_verify`, `_diff`.
    let routes = crate::data_snapshots::add(routes);
    // Kn-dev spec p10/11 R6, R35: a set's publish action and the resolution route.
    let routes = crate::defined_fields::add::<CoreState, RecordGate>(routes);
    let routes = crate::defined_fields::add_jobs(routes);
    let routes = crate::calculations::add(routes);
    // Kn-dev spec p8/06 R9, R10, R12: the plans and kn-identity's and kn-notify's reservations.
    let routes = crate::operation_plans::add(routes);
    let routes = crate::flow_runs::add(routes);
    // Kn-dev spec p8/42 R21: a trial of a flow's script.
    let routes = crate::script_evaluations::add(routes);
    // Kn-dev spec p8/45 R36: an unsaved message template as it would be sent.
    let routes = crate::message_template_previews::add(routes);
    // Kn-dev spec p8/09 R7, R9: the metric catalog and results.
    let routes = crate::metric_definitions::add::<CoreState, RecordGate>(routes);
    // Kn-dev spec p11/01 R19, R24: a report's check and its run.
    let routes = crate::reports::add::<CoreState, RecordGate>(routes, report_runs.clone());
    // Kn-dev spec p11/02 → Routes: runs and their results, drills, transfers, grantees, registrations.
    let routes = crate::reports::add_saved(routes, report_runs);
    // Kn-dev spec p9/12 R35, R37: an offboarding's export files and its erasure.
    let routes = crate::org_lifecycle::add(routes);
    // Kn-dev spec p10/19 R27, R34, R36: the audit chain's verifications, exports and public keys.
    let routes = crate::audit_chain::add(routes);
    // Kn-dev spec p9/11 R23–R25: a node's usage.
    let routes = crate::node_usage::api::add::<CoreState, RecordGate>(routes);
    let routes = crate::webhooks::add(routes);
    // Kn-dev spec p10/16 R20: the connectors' signed inbound receiver.
    let routes = crate::connectors::receiver::add(routes);
    let routes = crate::connectors::doors::add(routes);
    let routes = crate::connectors::doors::add_internal(routes);
    let routes = core_modules::api::add(routes);
    let routes = core_modules::installs::api::add(routes);
    let routes = core_modules::health_api::add(routes);
    let routes = core_modules::dead_api::add(routes);
    let routes = core_modules::publish::add(routes);
    let routes = core_modules::ports::add(routes);
    // Kn-dev spec p6/08 C16: a module consumes its own quota.
    let routes = core_modules::quotas::add(routes);
    // Kn-dev spec p5/16 C3, C4: direct module action calls.
    let routes = core_modules::direct::add(routes);
    let routes = crate::internal::add(routes);
    // Kn-dev spec p5/08 C4: kn-identity's read of connected apps.
    let routes = crate::connected_apps::add(routes);
    // Kn-dev spec p8/07 C11: kn-identity's read of a tenant's OAuth resource routes.
    let routes = crate::oauth_resources::add(routes);
    // Kn-dev spec p9/10 R11, R18: a domain's check and the custom-host registry.
    let routes = crate::domains::api::add(routes);
    // Kn-dev spec p9/09 R9: an email domain's check.
    let routes = crate::email_domains::api::add(routes);
    // Kn-dev spec p9/10 R17, R18: kn-edge's challenge and certificate reads.
    let routes = crate::certificates::routes::add(routes);
    let routes = core_modules::tasks_api::add(routes);
    let routes = crate::module_signing::add(routes);
    let routes = crate::protection::api::add(routes);
    let routes = crate::module_routes::add(routes);
    core_api::routes::add::<CoreState, RecordGate>(routes)
}

/// The core service's routes: the internal settings layers (spec p1/04), tenancy reads (spec
/// p1/06) and edge feeds (spec p1/10), `/api/me/**`, the platform tenant API and the settings API
/// (spec p1/04, p1/06), and record CRUD behind core-authz's gate (spec p1/08), the realtime socket (spec p2/02) and search (spec p2/32), with core's `405`
/// envelope (spec p1/08 R3).
///
/// The route layers, innermost first: the plan gate (kn-dev spec p8/06 D10), the per-tenant
/// concurrency limit, then the tree gate (kn-dev spec p9/04 R14), last so it is the outermost: a
/// request it refuses takes no concurrency slot, reserves no plan and runs no extractor.
///
/// `report_runs` counts the report runs of this process, the flow tool's too (kn-dev spec p11/07 R15).
pub fn routes(
    state: CoreState,
    settings: kn_settings::Settings,
    auth: core_authz::caller::Authenticator,
    report_runs: std::sync::Arc<crate::reports::concurrency::Runs>,
) -> Routes {
    // Kn-dev spec p8/06 R8, R12 (D10): the plan gate, over every route the table registers.
    let plans = state.operation_plans.clone();
    let tree_gate = core_authz::tree_gate::TreeGate::new(&auth, settings.clone());
    let concurrency = crate::concurrency::Concurrency::new(auth, settings.clone());
    let not_allowed_settings = settings.clone();
    table(Routes::new(), report_runs)
        .route_layer(axum::middleware::from_fn_with_state(
            plans,
            crate::operation_plans::consume::layer,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            concurrency,
            crate::concurrency::limit,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            tree_gate,
            core_authz::tree_gate::layer,
        ))
        .method_not_allowed_fallback(
            move |id: kn_service::RequestId, head: core_settings::api::RequestHead| {
                core_api::routes::method_not_allowed(not_allowed_settings.clone(), id, head)
            },
        )
        .with_state(state)
}

/// Every route [`routes`] registers.
pub fn route_table() -> Vec<RouteEntry> {
    table(Routes::new(), std::sync::Arc::default()).table().to_vec()
}

#[cfg(test)]
mod tests {
    use kn_service::{Process, Routes, check_api_routes_have_a_policy, check_no_wildcard_under_api};

    fn listener_table() -> Vec<kn_service::RouteEntry> {
        let mut table = Process::new(crate::BUILD).route_table();
        table.extend(super::route_table());
        table
    }

    #[test]
    fn route_table() {
        let lines: Vec<String> = listener_table().iter().map(ToString::to_string).collect();
        insta::assert_snapshot!(lines.join("\n"));
    }

    /// Spec p2/40 rule 2: every `/api` route is negotiated by kn-jsonapi (`406`, `415`, query
    /// admission) before its handler runs. The one exception is the module JWKS (kn-dev spec
    /// p4/02 C6), whose shape RFC 7517 mandates.
    #[test]
    fn api_routes_have_a_policy() {
        if let Err(offending) = check_api_routes_have_a_policy(&super::table(Routes::new(), Default::default()), &[]) {
            let offending: Vec<_> = offending
                .into_iter()
                .filter(|e| e.path != crate::module_signing::JWKS_PATH)
                .collect();
            assert!(
                offending.is_empty(),
                "API routes without a JSON:API policy: {offending:?}"
            );
        }
    }

    /// Kn-dev spec p8/06 R1, D10: `core_authz::agent_tier::PLAN_ROUTES` is exactly the contract's
    /// core plan-tier set (`agent-tools.json`, file under `openapi/core/`, `config` for
    /// `expose: config`), and each entry is a route of this table as `METHOD /{slug}<path>`, or a
    /// records route the layer resolves to it by its literal path.
    #[test]
    fn agent_tier_matches_the_contract() {
        use std::collections::BTreeSet;
        let tools: serde_json::Value = serde_json::from_str(crate::operation_plans::catalog::AGENT_TOOLS)
            .unwrap_or_else(|e| panic!("agent-tools.json: {e}"));
        let contract: BTreeSet<(String, String, String, bool)> = tools["operations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|op| op["tag"]["tier"] == "plan")
            .filter(|op| op["file"].as_str().is_some_and(|f| f.starts_with("openapi/core/")))
            .map(|op| {
                (
                    op["method"].as_str().unwrap_or_default().to_ascii_uppercase(),
                    op["path"].as_str().unwrap_or_default().to_owned(),
                    op["operationId"].as_str().unwrap_or_default().to_owned(),
                    op["tag"]["expose"] == "config",
                )
            })
            .collect();
        let table: BTreeSet<(String, String, String, bool)> = core_authz::agent_tier::PLAN_ROUTES
            .iter()
            .map(|r| (r.method.to_owned(), r.path.to_owned(), r.operation.to_owned(), r.config))
            .collect();
        assert!(!contract.is_empty());
        assert_eq!(
            table, contract,
            "PLAN_ROUTES differs from agent-tools.json's core plan tier"
        );
        let routes: BTreeSet<String> = super::route_table().iter().map(ToString::to_string).collect();
        for route in core_authz::agent_tier::PLAN_ROUTES {
            if routes.contains(&format!("{} /{{slug}}{}", route.method, route.path)) {
                continue;
            }
            let sample = route.path.replace("{id}", "0193a0b4-0000-7000-8000-000000000000");
            let one = sample.matches('/').count() == 3 && route.path.ends_with("/{id}");
            // Kn-dev spec p9/10: a plan-tier create of a collection the generic routes serve.
            let create = route.method == "POST" && sample.matches('/').count() == 2;
            let generic = if create {
                "/{slug}/api/{collection}"
            } else {
                "/{slug}/api/{collection}/{id}"
            };
            assert!(
                (one || create)
                    && routes.contains(&format!("{} {generic}", route.method))
                    && core_authz::agent_tier::literal_route(route.method, &sample) == Some(route),
                "{} {} is no route of core's table",
                route.method,
                route.path
            );
        }
    }

    /// Whether core's router template `template` (after `/{slug}`) serves the concrete `segments`:
    /// a literal equals, `{name}` takes one segment, `{*rest}` the non-empty rest.
    fn serves(template: &str, segments: &[&str]) -> bool {
        let parts: Vec<&str> = template.trim_start_matches('/').split('/').collect();
        let mut i = 0;
        for part in &parts {
            if part.starts_with("{*") {
                return i < segments.len();
            }
            let Some(segment) = segments.get(i) else {
                return false;
            };
            if !(part.starts_with('{') || part == segment) {
                return false;
            }
            i += 1;
        }
        i == segments.len()
    }

    /// Kn-dev spec p9/04 R16: core's routes and the tree table's `core` entries agree both ways.
    /// (a) each `/{slug}/…` route has an entry of exactly its method and shape; (b) the two
    /// catch-alls are named: the module catch-all asks `module:<id>` (R14) and the webhook
    /// catch-all takes `POST /hooks/{flow}`; (c) each `core` entry, its parameters filled, is
    /// served by a route of this table (a literal operation may be served by a generic template).
    #[test]
    fn routes_and_table_agree() {
        use kn_routes::Method;
        let table = core_authz::tree_gate::table().unwrap_or_else(|e| panic!("tree table: {e}"));
        let routes: Vec<(String, String)> = super::route_table()
            .iter()
            .filter_map(|r| {
                r.path
                    .strip_prefix("/{slug}")
                    .filter(|rest| rest.starts_with('/'))
                    .map(|rest| (r.method.to_owned(), rest.to_owned()))
            })
            .collect();
        assert!(routes.len() > 150, "core's tenant routes: {}", routes.len());
        let mut missing = Vec::new();
        for (method, template) in &routes {
            let parsed = Method::parse(method).unwrap_or_else(|| panic!("{method}"));
            match template.as_str() {
                // (b) the module catch-all: a module's own entries answer (R14, R16 (b)).
                "/modules/{*rest}" => continue,
                // (b) the webhook catch-all takes `POST /hooks/{flow}`.
                "/hooks/{*flow}" => {
                    let entry = table.entry_of_shape("core", Method::Post, "/hooks/{flow}");
                    assert!(
                        entry.is_some_and(|e| e.tree.scope == kn_routes::tree::Scope::Public),
                        "POST /hooks/{{flow}} is a public core entry"
                    );
                    assert_eq!(method, "POST", "the webhook catch-all is POST only");
                    continue;
                }
                // (b) the connector receiver's catch-all takes `POST /connector-events/{connector}`.
                "/connector-events/{*connector}" => {
                    let entry = table.entry_of_shape("core", Method::Post, "/connector-events/{connector}");
                    assert!(
                        entry.is_some_and(|e| e.tree.scope == kn_routes::tree::Scope::Public),
                        "POST /connector-events/{{connector}} is a public core entry"
                    );
                    assert_eq!(method, "POST", "the connector receiver is POST only");
                    continue;
                }
                _ => {}
            }
            if template.contains("{*") || table.entry_of_shape("core", parsed, template).is_none() {
                missing.push(format!("{method} {template}"));
            }
        }
        assert!(
            missing.is_empty(),
            "routes of core without a `core` entry of their shape (R16 (a)): {missing:#?}"
        );
        let mut unserved = Vec::new();
        for entry in table
            .entries()
            .filter(|e| e.owner == "core" && e.tenant && e.base == kn_routes::Base::Root)
        {
            let path: Vec<&str> = entry
                .pattern
                .trim_start_matches('/')
                .split('/')
                .map(|s| if s.starts_with('{') { "x01" } else { s })
                .collect();
            let method = match entry.method {
                Method::Head => "GET".to_owned(),
                other => other.to_string(),
            };
            if !routes.iter().any(|(m, t)| *m == method && serves(t, &path)) {
                unserved.push(format!("{} {}", entry.method, entry.pattern));
            }
        }
        assert!(
            unserved.is_empty(),
            "`core` entries no route of core serves (R16 (c)): {unserved:#?}"
        );
    }

    #[test]
    fn no_wildcard_under_api() {
        let allowed: &[&str] = &[];
        if let Err(offending) = check_no_wildcard_under_api(&listener_table(), allowed) {
            panic!("catch-all routes under /api shadow specific routes: {offending:?}");
        }
    }
}
