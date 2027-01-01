//! The install routes (kn-dev spec p4/03 C1–C4, C14, C17–C30): `POST /api/tenant-module-plans`,
//! `POST /api/tenant-module-applies` and `PATCH /api/tenant-modules/{id}`. The generic record
//! routes serve every read of `tenant-modules` and `tenant-module-applies`; the routes here that
//! share their paths hand reads to them.
//!
//! A plan and its apply compute the same document by the same code ([`assemble`]): the plan in
//! spec p2/31's snapshot program ([`PlanSession`]), the apply under the config apply program's
//! locks with the install row `FOR UPDATE` ([`ApplySession`]), so "what you saw" is "what ran"
//! (R1, C14).

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_authz::Caller;
use core_authz::access;
use core_authz::error::{ApiError, document, enveloped, meta};
use core_authz::package_apply::{self, ApplySession, PackagePlan, PackageTree, PlanSession};
use core_config::plan::{Plan, PlanError};
use core_events::{ConfigChange, ConfigChanged};
use core_metadata::Actor;
use core_metadata::graph::NodeId;
use core_metadata::pipeline::Pipeline;
use kn_audit::details::{
    TenantModuleApplyRefused, TenantModuleDisabled, TenantModuleEnabled, TenantModuleInstalled,
    TenantModuleUninstalled, TenantModuleUpgraded,
};
use kn_db::TenantTx;
use kn_jobs::{JobPolicy, JobQueue};
use kn_jsonapi::{LinkBuilder, Policy};
use kn_outbox::PendingReceipt;
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::notices::{self, NoticeEvent};
use super::store::{self, Install};
use super::{APPLIES, Finding, PLANS, TYPE, grants};
use crate::api::{self as versions, MANAGE_MODULES, ModulesState};
use crate::contributors::{self, Lifecycle};
use crate::fetch::Kind;
use crate::manifest::Tier;
use crate::module_settings;
use crate::package::{self, TreeFile};
use crate::plan::{self, Assembly, Document, InstallRef, Operation, PlanRequest, Side, VersionRef};
use crate::principals::{self, Grants, Principals};
use crate::settings;
use crate::store::{Partition, Version, platform};
use crate::uninstall::{self, Next, Removals, Round};

/// The plans' path.
pub const PLANS_PATH: &str = "/{slug}/api/tenant-module-plans";
/// The applies' path.
pub const APPLIES_PATH: &str = "/{slug}/api/tenant-module-applies";
/// The installs' item path: the one write route of `tenant-modules`.
pub const ITEM_PATH: &str = "/{slug}/api/tenant-modules/{id}";

/// An apply's or an enable's admission besides `MANAGE_MODULES`.
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";
/// The 403 detail of an apply or an enable without a signed-in session (C4).
pub const NEEDS_SESSION: &str = "Consent to a module needs a signed-in session";

const PLAN_REFUSAL: &str = "Planning a module install needs VIEW_SETUP";
const APPLY_REFUSAL: &str = "Installing a module needs MANAGE_MODULES and CUSTOMIZE_APPLICATION";
const QUOTA_KEY: &str = "quota.module-installs";
const NONE: Policy = Policy::NONE;

/// The parts the install routes need besides the module-versions state.
#[derive(Clone)]
pub struct InstallParts {
    /// The tenant write pipeline.
    pub pipeline: Pipeline,
    /// The service principals' lifecycle (spec p4/02 C16).
    pub principals: Principals,
    /// Core's job queue: the lifecycle notices' (C22).
    pub queue: JobQueue,
}

impl InstallParts {
    /// The parts on `pipeline` and `queue`.
    pub fn new(pipeline: Pipeline, queue: JobQueue) -> Self {
        Self {
            principals: Principals::new(pipeline.clone()),
            pipeline,
            queue,
        }
    }
}

impl std::fmt::Debug for InstallParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallParts").finish_non_exhaustive()
    }
}

fn parts(state: &ModulesState) -> Result<&InstallParts, ApiError> {
    state
        .installs
        .as_deref()
        .ok_or_else(|| versions::internal(&"the install routes need their parts"))
}

/// Adds the install routes, and the reads of their paths (handed to the generic record routes,
/// since a static path takes the request before the generic one).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes
        .post_api(PLANS_PATH, &NONE, enveloped(plan_route))
        .post_api(APPLIES_PATH, &NONE, enveloped(apply_route))
        .get_api(APPLIES_PATH, &core_api::routes::LIST, list_applies)
        .patch_api(ITEM_PATH, &NONE, enveloped(patch_route))
        .get_api(ITEM_PATH, &core_api::routes::GET, get_install)
        .delete_api(ITEM_PATH, &core_api::routes::DELETE, delete_install)
}

async fn list_applies(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path(slug): Path<String>,
) -> Response {
    core_api::records::list(
        State(state.records.clone()),
        request_id,
        head,
        Path((slug, APPLIES.to_owned())),
    )
    .await
}

async fn get_install(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    core_api::records::get(
        State(state.records.clone()),
        request_id,
        head,
        Path((slug, TYPE.to_owned(), id)),
    )
    .await
}

async fn delete_install(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    core_api::records::delete(
        State(state.records.clone()),
        request_id,
        head,
        Path((slug, TYPE.to_owned(), id)),
    )
    .await
}

// ---------------------------------------------------------------------------------------------
// Errors.

/// C4: an apply or an enable without a signed-in session.
fn needs_session() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "MODULE_CONSENT_NEEDS_SESSION", NEEDS_SESSION)
}

fn conflict(code: &str, detail: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

fn already_installed(state: &ModulesState, install: Uuid) -> ApiError {
    conflict(
        "MODULE_ALREADY_INSTALLED",
        "The tenant already has this module installed",
    )
    .with_meta(meta(&[("tenantModule", json!(state.records.wire_id(TYPE, install)))]))
}

fn withdrawn() -> ApiError {
    conflict(
        "MODULE_VERSION_WITHDRAWN",
        "This version was withdrawn from the registry",
    )
}

fn findings(found: &[Finding]) -> Value {
    json!(found.iter().map(Finding::to_json).collect::<Vec<_>>())
}

fn principal_error(error: principals::PrincipalError) -> ApiError {
    match error {
        principals::PrincipalError::Write(error) => error.into(),
        other => versions::internal(&other),
    }
}

fn admitted_to_apply(principal: &core_identity_data::me::Principal) -> bool {
    principal.user_type != "PORTAL" && principal.has(MANAGE_MODULES) && principal.has(CUSTOMIZE_APPLICATION)
}

fn parse_install_id(state: &ModulesState, id: &str) -> Result<Uuid, ApiError> {
    state.records.stored_id(TYPE, id).ok_or_else(|| versions::not_found(id))
}

// ---------------------------------------------------------------------------------------------
// What is read before the plan's or the apply's transaction (C14 (2)).

/// The version an install or an upgrade moves to: its manifest and its package's tree files.
struct Target {
    version: Version,
    manifest: Value,
    files: Vec<TreeFile>,
    /// What `core_wasm::check` refuses of the version's code now (kn-dev spec p4/11 → Install
    /// checks, at the plan: the engine may have changed since the fetch).
    code: Vec<Finding>,
}

/// The facts read before the session.
struct Before {
    install: Option<Install>,
    installed: Option<Version>,
    /// The installed version's tree files, for what an upgrade widens in them (spec p4/06 C6).
    installed_files: Vec<TreeFile>,
    target: Option<Target>,
    providers: Vec<plan::Provided>,
    /// The ports the tenant's other enabled installs require (kn-dev spec p4/07 C5).
    dependants: Vec<plan::Required>,
    /// The package's reports that do not fit, checked as the caller (kn-dev spec p11/07 R19).
    misfits: Vec<Finding>,
}

/// Kn-dev spec p11/07 R19: what is wrong with the reports the target brings, for the caller of
/// `head`. An enable brings none: the rows are there whether the module runs or not.
async fn misfits(
    state: &ModulesState,
    head: &core_settings::api::RequestHead,
    target: Option<&Target>,
) -> Result<Vec<Finding>, ApiError> {
    let Some(target) = target else {
        return Ok(Vec::new());
    };
    let reports = crate::package_reports::rows(&target.files, crate::package_reports::REPORTS);
    match &state.reports {
        _ if reports.is_empty() => Ok(Vec::new()),
        Some(checks) => Ok(checks.misfits(head, &target.files).await?),
        None => Ok(reports
            .iter()
            .filter_map(|report| report.get("name")?.as_str())
            .map(|name| crate::package_reports::misfit(name, "no report can be checked here", Vec::new()))
            .collect()),
    }
}

async fn read_before(state: &ModulesState, caller: &Caller, request: &PlanRequest) -> Result<Before, ApiError> {
    let scope = caller.tenant.scope();
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-modules:installs/api"))
        .await?;
    let install = match &request.install {
        Some(id) => Some(
            store::get(&mut tx, parse_install_id(state, id)?, false)
                .await?
                .ok_or_else(|| versions::not_found(id))?,
        ),
        None => None,
    };
    let version = match &request.version {
        Some(id) => Some(
            versions::visible(state, &mut tx, versions::stored(id)?, true)
                .await?
                .ok_or_else(|| versions::not_found(id))?,
        ),
        None => None,
    };
    if let Some(version) = &version {
        if version.tier != Tier::Tenant {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "TIER_NOT_ALLOWED",
                format!(
                    "A {} version is the platform's, not a tenant install",
                    version.tier.as_str()
                ),
            ));
        }
        match (request.operation, &install) {
            (Operation::Install, _) => {
                if let Some(existing) = store::by_module(&mut tx, &version.module_id, false).await? {
                    return Err(already_installed(state, existing.id));
                }
            }
            (Operation::Upgrade, Some(install)) if install.module_id != version.module_id => {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "MODULE_ID_MISMATCH",
                    "An upgrade moves to a version of the installed module",
                ));
            }
            _ => {}
        }
        if version.partition == Partition::Platform && version.withdrawn {
            return Err(withdrawn());
        }
    }
    let installed = match &install {
        Some(install) => Some(
            versions::visible(state, &mut tx, install.version_id(), true)
                .await?
                .ok_or_else(|| versions::internal(&"an install's version is gone"))?,
        ),
        None => None,
    };
    let mut providers = Vec::new();
    let mut dependants = Vec::new();
    for other in store::enabled(&mut tx).await? {
        if install.as_ref().is_some_and(|i| i.id == other.id) {
            continue;
        }
        if let Some(version) = versions::visible(state, &mut tx, other.version_id(), true).await? {
            let manifest = version.manifest.as_ref().unwrap_or(&Value::Null);
            providers.extend(plan::provides(&version.module_id, manifest));
            dependants.extend(plan::required(other.id, &version.module_id, manifest));
        }
    }
    tx.commit().await?;
    let mut ptx = state.db().begin_platform_read(crate::store::REGISTRY_READ).await?;
    // Kn-dev spec p4/13 C8: a module the seed holds or ever held is served by its distribution
    // version alone, so no install of that id provides a port.
    let seeded = platform::seeded_ids(&mut ptx).await?;
    providers.retain(|provided| !seeded.contains(&provided.module));
    for (id, module_id, _) in platform::distribution(&mut ptx).await? {
        if let Some(version) = platform::get(&mut ptx, id, true).await? {
            providers.extend(plan::provides(
                &module_id,
                version.manifest.as_ref().unwrap_or(&Value::Null),
            ));
        }
    }
    ptx.commit().await?;
    let installed_files = match (&installed, request.operation) {
        (Some(installed), Operation::Upgrade) => files_of(state, &scope, installed).await?,
        _ => Vec::new(),
    };
    let target = match version {
        Some(version) => Some(target_of(state, &scope, version).await?),
        None => None,
    };
    Ok(Before {
        install,
        installed,
        installed_files,
        target,
        providers,
        dependants,
        misfits: Vec::new(),
    })
}

async fn target_of(state: &ModulesState, scope: &kn_db::TenantScope, version: Version) -> Result<Target, ApiError> {
    let manifest = version.manifest.clone().unwrap_or(Value::Null);
    let files = files_of(state, scope, &version).await?;
    let code = code_findings(state, scope, &version, &manifest).await?;
    Ok(Target {
        version,
        manifest,
        files,
        code,
    })
}

/// Kn-dev spec p4/11 → Install checks, at the plan: every wasm component of a stored version is
/// checked again, with the tenant's static caps. A refusal is a blocker with the check's code, a
/// pointer to the component's manifest entry and a detail that never holds code bytes. The bytes
/// are read before the plan's transaction, like the package.
async fn code_findings(
    state: &ModulesState,
    scope: &kn_db::TenantScope,
    version: &Version,
    manifest: &Value,
) -> Result<Vec<Finding>, ApiError> {
    let mut findings = Vec::new();
    let view = state
        .settings()
        .cached_tenant(scope.id())
        .unwrap_or_else(|| state.settings().platform());
    let caps = crate::wasm_settings::static_caps(&view);
    let entries = manifest
        .get("wasmComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for (n, entry) in entries.enumerate() {
        let (Some(path), Some(world)) = (
            entry.get("path").and_then(Value::as_str),
            entry.get("world").and_then(Value::as_str),
        ) else {
            continue;
        };
        let at = format!("/wasmComponents/{n}");
        let bytes = crate::store::file(state.db(), state.blobs.as_ref(), scope, version.id, Kind::Wasm, path)
            .await
            .map_err(|e| versions::internal(&e))?;
        let Some(bytes) = bytes else {
            findings.push(Finding::at(
                core_wasm::check::Code::ComponentInvalid.as_str(),
                format!("The stored version has no code at {path}"),
                &at,
            ));
            continue;
        };
        let javascript = entry.get("type").and_then(Value::as_str) == Some("javascript");
        let refused = match (&state.code, javascript) {
            (Some(check), true) => check.bundle(scope.id(), bytes, &view).await.err(),
            _ => core_wasm::check(
                &bytes,
                &core_wasm::Declared {
                    world,
                    kind: if javascript {
                        core_wasm::Kind::Javascript
                    } else {
                        core_wasm::Kind::Component
                    },
                    caps,
                },
            )
            .err(),
        };
        if let Some(refusal) = refused {
            findings.push(Finding::at(refusal.code.as_str(), refusal.detail, &at));
        }
    }
    Ok(findings)
}

/// The tree files of a stored version's package.
async fn files_of(
    state: &ModulesState,
    scope: &kn_db::TenantScope,
    version: &Version,
) -> Result<Vec<TreeFile>, ApiError> {
    Ok(match version.files.iter().find(|f| f.kind == Kind::Package) {
        Some(entry) => {
            let bytes = crate::store::file(
                state.db(),
                state.blobs.as_ref(),
                scope,
                version.id,
                Kind::Package,
                &entry.path,
            )
            .await
            .map_err(|e| versions::internal(&e))?
            .ok_or_else(|| versions::internal(&"a stored version's package is missing"))?;
            // A stored version passed its fetch's checks; this parse only lists its tree files, so
            // a version stored before a later rule (spec p4/06 C2) still plans and uninstalls.
            package::parse_document(&bytes, usize::MAX)
                .map_err(|e| versions::internal(&format!("a stored package no longer parses: {e:?}")))?
        }
        None => Vec::new(),
    })
}

// ---------------------------------------------------------------------------------------------
// The computation (C5–C13, C24–C28), shared by the plan and the apply.

enum Session<'s, 'db> {
    Plan(&'s mut PlanSession<'db>),
    Apply(&'s mut ApplySession<'db>),
}

impl<'db> Session<'_, 'db> {
    fn tx(&mut self) -> &mut TenantTx<'db> {
        match self {
            Self::Plan(s) => s.tx(),
            Self::Apply(s) => s.tx(),
        }
    }

    fn types(&self) -> &core_metadata::config::ConfigTypes {
        match self {
            Self::Plan(s) => s.types(),
            Self::Apply(s) => s.types(),
        }
    }

    fn registry(&self) -> &core_model::SystemCollectionRegistry {
        match self {
            Self::Plan(s) => s.registry(),
            Self::Apply(s) => s.registry(),
        }
    }

    fn principal(&self) -> &core_identity_data::me::Principal {
        match self {
            Self::Plan(s) => s.principal(),
            Self::Apply(s) => s.principal(),
        }
    }

    async fn compute(&mut self, tree: &PackageTree) -> Result<PackagePlan, ApiError> {
        match self {
            Self::Plan(s) => s.compute(tree).await,
            Self::Apply(s) => s.compute(tree).await,
        }
    }
}

/// A computed plan and what its apply writes.
struct Assembled {
    document: Document,
    module_id: String,
    planned: PackagePlan,
    tree: PackageTree,
    declared: Grants,
    /// What the module may use for a caller (kn-dev spec p5/01 C2), when the consent shows it.
    delegated: Option<Grants>,
    consent: Value,
    widened: Vec<Value>,
    counts: Value,
    blockers: Vec<Finding>,
    destructive: Vec<Value>,
    empty: bool,
    removed: u64,
    kept: u64,
    /// Kn-dev spec p4/04 C20, C21: what the apply writes to the install's `setting_defaults` and
    /// `settings` (the target's defaults, and the values the target still defines).
    setting_defaults: Value,
    settings_kept: Value,
}

/// `modules.settings.max-bytes` (kn-dev spec p4/04 C33).
const SETTINGS_MAX_BYTES: &str = "modules.settings.max-bytes";

/// The target's setting definitions and the plan's `settings` section (kn-dev spec p4/04 C19,
/// C20), with the blockers: a file that does not check is `MODULE_SETTINGS_INVALID`.
fn settings_of(
    files: Option<&[TreeFile]>,
    own: &serde_json::Map<String, Value>,
    max_bytes: usize,
) -> (Vec<module_settings::Definition>, Vec<Value>, Vec<Finding>) {
    let file = files.and_then(|files| files.iter().find(|file| file.path == module_settings::FILE));
    let definitions = match file.map(|file| module_settings::parse(&file.content, max_bytes)) {
        None => Vec::new(),
        Some(Ok(definitions)) => definitions,
        Some(Err(problem)) => {
            let mut meta = serde_json::Map::new();
            meta.insert("file".to_owned(), json!(module_settings::FILE));
            meta.insert("constraint".to_owned(), json!(problem.code));
            if let Some(key) = &problem.key {
                meta.insert("key".to_owned(), json!(key));
            }
            let blocker = Finding::new(
                "MODULE_SETTINGS_INVALID",
                format!("The module's settings file is not valid: {}", problem.detail),
            )
            .with_meta(Value::Object(meta));
            return (Vec::new(), Vec::new(), vec![blocker]);
        }
    };
    let (section, blockers) = module_settings::section(&definitions, own);
    (definitions, section, blockers)
}

fn side<'a>(version: &'a Version, manifest: &'a Value) -> Side<'a> {
    Side {
        manifest,
        base_url: version.base_url.as_deref(),
        source: version.partition.as_str(),
    }
}

/// What [`contributors::wasm::plan`] reads of the tenant (kn-dev spec p4/11): the user collections
/// the manifest names, resolved from the plan's transaction; what every other running install
/// binds; the tenant's limit.
async fn wasm_tenant(
    state: &ModulesState,
    session: &mut Session<'_, '_>,
    manifest: &Value,
    install: Option<&Install>,
) -> Result<contributors::wasm::Tenant, ApiError> {
    let mut tenant = contributors::wasm::Tenant::default();
    if contributors::wasm::declared(manifest).is_empty() {
        return Ok(tenant);
    }
    let registry = session.registry().clone();
    let id = session.tx().tenant();
    for name in contributors::wasm::named_collections(manifest) {
        let found = core_storage::definition::load_by_name(session.tx(), &name, false)
            .await
            .map_err(|e| versions::internal(&e))?;
        if let Some(resolved) = found.and_then(|user| user.resolve(&registry).ok()) {
            tenant.collections.insert(name, resolved);
        }
    }
    tenant.bound = contributors::wasm::bound(session.tx(), install.map(|i| i.id)).await?;
    tenant.user_collections = contributors::wasm::user_collections(session.tx()).await?;
    let view = state
        .settings()
        .cached_tenant(id)
        .unwrap_or_else(|| state.settings().platform());
    tenant.max_per_collection = crate::wasm_settings::max_capabilities_per_collection(&view);
    Ok(tenant)
}

/// The delete steps' rows that hold data (C27).
async fn holding(
    tx: &mut TenantTx<'_>,
    plan: &Plan,
    snapshot: &core_metadata::config::Snapshot,
) -> Result<BTreeSet<NodeId>, ApiError> {
    let mut out = BTreeSet::new();
    for probe in uninstall::probes(plan) {
        if out.contains(&probe.node) {
            continue;
        }
        let collection_id = if probe.column.is_none() {
            snapshot.items.get(&probe.node).map(|item| item.id)
        } else {
            None
        };
        if uninstall::holds_data(tx, &probe, collection_id).await? {
            out.insert(probe.node.clone());
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_lines)]
async fn assemble(
    state: &ModulesState,
    session: &mut Session<'_, '_>,
    request: &PlanRequest,
    before: &Before,
    install: Option<&Install>,
) -> Result<Assembled, ApiError> {
    let operation = request.operation;
    let target = before.target.as_ref();
    let module_id = target
        .map(|t| t.version.module_id.clone())
        .or_else(|| install.map(|i| i.module_id.clone()))
        .ok_or_else(|| versions::internal(&"a plan names a version or an install"))?;
    let key = format!("module:{module_id}");
    let mut blockers: Vec<Finding> = Vec::new();
    let mut warnings: Vec<Finding> = Vec::new();
    let items = match target {
        Some(t) => plan::items(&t.files, &module_id, session.types()),
        None => plan::Items::default(),
    };
    blockers.extend(items.blockers.iter().cloned());
    let named = target
        .map(|t| &t.version)
        .or(before.installed.as_ref())
        .ok_or_else(|| versions::internal(&"a plan names a version"))?;
    let mut tree = PackageTree {
        key: key.clone(),
        name: module_id.clone(),
        title: named.name.clone(),
        version: named.version.clone(),
        hash: named.package_sha256.clone(),
        items: items.items.clone(),
        host_types: plan::host_types(session.types()),
        keep: BTreeSet::new(),
        uninstall: operation == Operation::Uninstall,
        // Kn-dev spec p6/06 C15: a package view may invoke the version's own direct actions.
        direct_actions: target
            .map(|t| crate::direct::tool_keys(&module_id, &t.manifest))
            .unwrap_or_default(),
        // Kn-dev spec p4/16 G1: a package view may read the version's own `GET` routes.
        readable_routes: target
            .and_then(|t| package::module_routes(&t.files).ok().flatten())
            .map(|file| crate::routes::readable(&file))
            .unwrap_or_default(),
    };

    // C24, C27, C28: the removals' fixed point.
    let remove_data = operation == Operation::Uninstall && request.remove_data;
    let mut removals = Removals::default();
    let mut planned = session.compute(&tree).await?;
    let removable: BTreeSet<NodeId> = planned
        .installed
        .provenance
        .keys()
        .filter(|node| !tree.items.contains_key(*node))
        .cloned()
        .collect();
    for _ in 0..=removable.len() {
        let next = match &planned.plan {
            // Kn-dev spec p4/08 C18: a host row is never left to the tenant. Its use is the
            // blocker `MODULE_ROW_IN_USE` ([`plan::refusal`]), not a kept orphan.
            Err(PlanError::InUse { node, .. }) if tree.host_types.contains(&node.kind) => Next::Done,
            Err(PlanError::InUse { node, .. }) => {
                let graph = &planned.snapshot.graph;
                removals.advance(Round::InUse(node), &removable, &|n| graph.cascade_set(n))
            }
            Ok(plan) if !remove_data && !removable.is_empty() => {
                let held = holding(session.tx(), plan, &planned.snapshot).await?;
                let graph = &planned.snapshot.graph;
                removals.advance(Round::Planned(&held), &removable, &|n| graph.cascade_set(n))
            }
            _ => Next::Done,
        };
        if next != Next::Again {
            break;
        }
        tree.keep = removals.keep();
        planned = session.compute(&tree).await?;
    }
    if let Err(error) = &planned.plan {
        blockers.extend(plan::refusal(error, &items, &tree.host_types));
    }
    // Kn-dev spec p11/07 R19: who may write the package's reports, whether they fit, and the
    // schedules that go with the ones this removes.
    blockers.extend(before.misfits.iter().cloned());
    if let Ok(plan) = &planned.plan {
        let guarded = session
            .registry()
            .get(crate::package_reports::REPORTS)
            .and_then(|collection| collection.spec.write_permission.clone())
            .unwrap_or_default();
        let holds = |name: &str| session.principal().has(name);
        blockers.extend(crate::package_reports::unpublished(plan, &guarded, holds));
        let gone = crate::package_reports::deleted(plan, &planned.snapshot);
        if let (Some(checks), false) = (&state.reports, gone.is_empty()) {
            let count = checks.schedules(session.tx(), &gone).await?;
            warnings.extend(crate::package_reports::schedules_removed(count));
        }
    }
    if operation != Operation::Uninstall {
        blockers.extend(plan::conflicts(&items, &planned.snapshot, &key));
    }

    // Kn-dev spec p4/05 C24: the module's event types this plan removes, while a flow starts on
    // one. C19: the dead letters an uninstall deletes.
    let tenant_event_types: std::collections::BTreeMap<String, serde_json::Map<String, Value>> = planned
        .snapshot
        .of_type(contributors::subscriptions::EVENT_TYPES)
        .map(|item| (item.node.key.clone(), item.content.clone()))
        .collect();
    let dead_letters = match (operation, install) {
        (Operation::Uninstall | Operation::Upgrade, _) => {
            let dropped = contributors::event_types::removed(&module_id, &tenant_event_types, target.map(|_| &items));
            blockers.extend(
                contributors::event_types::in_use(session.tx(), &dropped)
                    .await
                    .map_err(|e| versions::internal(&e))?,
            );
            match (operation, install) {
                (Operation::Uninstall, Some(install)) => {
                    contributors::subscriptions::dead_letters(session.tx(), install.id)
                        .await
                        .map_err(|e| versions::internal(&e))?
                }
                _ => 0,
            }
        }
        _ => 0,
    };

    // Kn-dev spec p4/13 C3: the `user-entitlements` rows this plan deletes, because the module no
    // longer holds the write grant: an uninstall, or an upgrade whose consent drops it.
    let entitlement_rows = match (operation, install) {
        (Operation::Uninstall | Operation::Upgrade, Some(old))
            if crate::entitlements::drops_writer(
                &old.grants,
                if operation == Operation::Upgrade {
                    target.map(|t| &t.manifest)
                } else {
                    None
                },
            ) =>
        {
            crate::entitlements::rows(session.tx(), &module_id)
                .await
                .map_err(|e| versions::internal(&e))?
        }
        _ => 0,
    };

    // Kn-dev spec p4/07 C5: a provider an enabled install requires is not uninstalled, and an
    // upgrade keeps each port its dependants require at their version.
    if let (Operation::Uninstall | Operation::Upgrade, Some(old)) = (operation, &before.installed) {
        let old_manifest = old.manifest.clone().unwrap_or(Value::Null);
        blockers.extend(plan::in_use(
            session.registry().prefixes(),
            &module_id,
            &old_manifest,
            target.map(|t| &t.manifest),
            &before.dependants,
        ));
    }

    // C5, C9–C12, C25: grants, capabilities, egress, credentials, ports, widening.
    let declared = target.map(|t| grants::declared(&t.manifest)).unwrap_or_default();
    // Kn-dev spec p5/01 C2, C3: what the module may use for a caller, and its acting routes.
    let delegated = target
        .map(|t| grants::declared_delegated(&t.manifest))
        .unwrap_or_default();
    let mut widened = Vec::new();
    let consent = match target {
        Some(t) => {
            let catalog = plan::catalog(&planned.snapshot, &items, session.registry());
            let owned = plan::owned(planned.plan.as_ref().ok(), &planned.installed);
            blockers.extend(grants::check(&declared, &catalog));
            blockers.extend(grants::bound(&declared, &catalog, &owned, &planned.access));
            let routes_file = package::module_routes(&t.files).ok().flatten();
            let acting = routes_file
                .as_ref()
                .is_some_and(|file| file.routes.iter().any(|route| route.acts_for));
            blockers.extend(grants::check_delegated(&delegated, &catalog));
            blockers.extend(grants::bound_delegated(&delegated, &catalog, &owned, &planned.access));
            warnings.extend(grants::delegated_unused(&t.manifest, acting));
            // Kn-dev spec p5/01 C22: a principal route whose principal holds nothing, and one
            // opened below the root whose principal reaches collections the package does not
            // create (Craig, 2026-12-13).
            let principal = routes_file
                .as_ref()
                .is_some_and(|file| file.routes.iter().any(|route| route.principal));
            let principal_below_root = routes_file.as_ref().is_some_and(|file| {
                file.routes
                    .iter()
                    .any(|route| route.principal && route.tree == Some(kn_routes::tree::Scope::Own))
            });
            let own_collections: BTreeSet<String> = items
                .items
                .keys()
                .filter(|node| node.kind == crate::installs::COLLECTIONS)
                .map(|node| node.key.clone())
                .collect();
            warnings.extend(grants::principal_unused(&declared, principal));
            warnings.extend(grants::principal_platform_reach(
                &declared,
                principal_below_root,
                &own_collections,
            ));
            // Kn-dev spec p4/13 C3: one writer of `user-entitlements` per tenant, every install
            // counted, read in this transaction (the apply's, under the tenant guard).
            let installs = store::all(session.tx()).await.map_err(|e| versions::internal(&e))?;
            let others: Vec<contributors::permissions::Install> = installs
                .iter()
                .map(|i| contributors::permissions::Install::of(&i.module_id, &i.grants, i.enabled))
                .collect();
            blockers.extend(contributors::permissions::one_writer(&module_id, &declared, &others));
            blockers.extend(contributors::unsupported(&t.manifest));
            let lifecycle = if operation == Operation::Install {
                Lifecycle::Install
            } else {
                Lifecycle::Upgrade
            };
            let built = contributors::contributors();
            let mut contributed = contributors::plan(&built, &t.manifest, lifecycle);
            // Kn-dev spec p4/04 C2, C15, C16: an action and its `flow-tools` row, a job and its
            // `job-types` row, the package's own schedules.
            let permissions: BTreeSet<String> = catalog.permissions.keys().cloned().collect();
            // Kn-dev spec p4/16 C6: a retired version (its manifest has a `ui`) is never
            // installed, upgraded to or enabled.
            blockers.extend(plan::retired_ui(&t.manifest));
            for planned in [
                contributors::actions::plan(&module_id, &t.manifest, &items, &permissions),
                contributors::jobs::plan(&module_id, &t.manifest, &items),
                // Kn-dev spec p4/07 C29: a packaged template is in the module's namespace.
                contributors::templates::plan(&module_id, &items),
                // Kn-dev spec p6/01 C9: a packaged validation rule is on the package's own collection.
                contributors::Planned {
                    blockers: plan::packaged_rules(&items),
                    ..contributors::Planned::default()
                },
            ] {
                contributed.blockers.extend(planned.blockers);
                contributed.warnings.extend(planned.warnings);
                contributed.capabilities.extend(planned.capabilities);
            }
            // Kn-dev spec p4/04 C22, C23, C25: a package's own credential types, each declared
            // credential's type, and the warning for a type that binds its secret to no host.
            let tenant_types: std::collections::BTreeMap<String, serde_json::Map<String, Value>> = planned
                .snapshot
                .of_type(contributors::credentials::CREDENTIAL_TYPES)
                .map(|item| (item.node.key.clone(), item.content.clone()))
                .collect();
            let credential_plan = contributors::credentials::plan(&module_id, &t.manifest, &items, &tenant_types);
            contributed.blockers.extend(credential_plan.blockers);
            contributed.warnings.extend(credential_plan.warnings);
            // Kn-dev spec p4/05 C1–C3, C20: the subscriptions, bounded by the consent, and the
            // package's own event types.
            let subscription_plan =
                contributors::subscriptions::plan(&t.manifest, &items, &tenant_event_types, &catalog, &declared);
            contributed.blockers.extend(subscription_plan.blockers);
            contributed.capabilities.extend(subscription_plan.capabilities);
            contributed
                .blockers
                .extend(contributors::event_types::plan(&module_id, &items, &permissions).blockers);
            // Kn-dev spec p4/11 → Install checks: the code's check, then the capabilities' tenant
            // checks (`WASM_DECLARATION_INVALID`, `WASM_CAPABILITY_LIMIT`), bounded by the consent.
            contributed.blockers.extend(t.code.iter().cloned());
            let wasm_tenant = wasm_tenant(state, session, &t.manifest, install).await?;
            let wasm_plan = contributors::wasm::plan(&t.manifest, &catalog, &declared, &wasm_tenant);
            contributed.blockers.extend(wasm_plan.blockers);
            contributed.capabilities.extend(wasm_plan.capabilities);
            // Spec p4/06 C5: what the package declares (its `module-routes.json`).
            let packaged = contributors::plan_package(
                &built,
                &contributors::PackageInput {
                    module_id: &module_id,
                    files: &t.files,
                    permissions: &permissions,
                },
            );
            contributed.blockers.extend(packaged.blockers);
            contributed.warnings.extend(packaged.warnings);
            contributed.capabilities.extend(packaged.capabilities);
            blockers.extend(contributed.blockers);
            warnings.extend(contributed.warnings);
            let (requires, port_blockers, port_warnings) = plan::requires(&t.manifest, &before.providers);
            blockers.extend(port_blockers);
            let present = store::credential_names(session.tx()).await?;
            let (credentials, credential_warnings) = plan::credentials(&t.manifest, &present);
            if let (Operation::Upgrade, Some(old)) = (operation, &before.installed) {
                let old_manifest = old.manifest.clone().unwrap_or(Value::Null);
                widened = plan::widened(&side(old, &old_manifest), &side(&t.version, &t.manifest));
                // Spec p4/06 C6. A file that does not check is the contributor's blocker.
                widened.extend(plan::route_widening(
                    package::module_routes(&before.installed_files).ok().flatten().as_ref(),
                    package::module_routes(&t.files).ok().flatten().as_ref(),
                ));
                if versions::compare_versions(&t.version.version, &old.version) == std::cmp::Ordering::Less {
                    blockers.push(Finding::at(
                        "MODULE_DOWNGRADE_NOT_ALLOWED",
                        format!("{} is older than the installed {}", t.version.version, old.version),
                        "/version",
                    ));
                }
            }
            warnings.extend(credential_warnings);
            warnings.extend(port_warnings);
            let mut consent = json!({
                "grants": grants::consent(&declared, &catalog, &owned),
                "capabilities": contributed.capabilities,
                "egress": plan::egress(&t.manifest, t.version.base_url.as_deref()),
                "credentials": credentials,
                "requires": requires,
                "widened": widened,
            });
            // Kn-dev spec p5/01 C3, C4: `consent.delegated` when the version declares delegated
            // grants or has an acting route (`API_ACCESS` alone then), so the digest covers it.
            if let Some(delegated) = grants::delegated_consent(&t.manifest, acting, &catalog, &owned) {
                consent["delegated"] = delegated;
            }
            // Kn-dev spec p6/08 C16: the platform limits the version meters.
            if let Some(quotas) = crate::quotas::consent(&module_id, &t.manifest) {
                consent["quotas"] = quotas;
            }
            consent
        }
        None => Value::Null,
    };

    // Kn-dev spec p4/04 C19, C20: the module's settings. An uninstall lists the values it drops.
    let own = install
        .and_then(|i| i.settings.as_object().cloned())
        .unwrap_or_default();
    let max_bytes = usize::try_from(
        state
            .settings()
            .platform()
            .u64_or(SETTINGS_MAX_BYTES, 16_384)
            .clamp(1024, 262_144),
    )
    .unwrap_or(16_384);
    let (definitions, settings_section, settings_blockers) =
        settings_of(target.map(|t| t.files.as_slice()), &own, max_bytes);
    blockers.extend(settings_blockers);
    let setting_defaults = Value::Object(module_settings::defaults(&definitions));
    let settings_kept = Value::Object(module_settings::kept(&definitions, &own));

    // C20.
    if operation == Operation::Install {
        let used = store::count(session.tx()).await?;
        let tenant = session.tx().tenant();
        let view = state
            .settings()
            .tenant(tenant)
            .await
            .map_err(|e| versions::internal(&e))?;
        if let Some(limit) = settings::quota_installs(&view)
            && used >= limit
        {
            blockers.push(
                Finding::new(
                    "QUOTA_EXCEEDED",
                    format!("Quota '{QUOTA_KEY}' allows {limit}; {used} in use"),
                )
                .with_meta(json!({"quota": QUOTA_KEY, "limit": limit, "used": used})),
            );
        }
    }

    // The steps, their decisions and what they keep.
    let mut shown = match &planned.plan {
        Ok(plan) => plan::steps(plan, &items),
        Err(_) => Vec::new(),
    };
    if let (Session::Plan(plan_session), Ok(plan)) = (&mut *session, &planned.plan) {
        let mut counted = plan.clone();
        plan_session.annotate_counts(&mut counted).await?;
        let access_inputs = &planned.access;
        let readable = |name: &str| {
            access_inputs
                .collections
                .iter()
                .find(|c| c.name == name)
                .is_some_and(|c| {
                    access::allowed(&access_inputs.grants, &access_inputs.catalog, c, access::Action::Read)
                })
        };
        for step in shown
            .iter_mut()
            .filter(|s| s.decision == "delete" && s.node.kind == super::COLLECTIONS)
        {
            let count = counted
                .steps
                .iter()
                .find(|s| s.node == step.node)
                .and_then(|s| s.ddl.iter().find(|l| l.op == "DropTable").and_then(|l| l.count));
            step.records = Some(if readable(&step.node.key) { count } else { None });
        }
    }
    let row = |s: &plan::ShownStep| json!({"type": s.node.kind, "key": s.node.key});
    let adopted: Vec<Value> = shown.iter().filter(|s| s.decision == "adopt").map(row).collect();
    let kept: Vec<Value> = shown
        .iter()
        .filter_map(|s| {
            let reason = match s.decision {
                "orphan" => plan::kept_reason(&s.node, &planned.installed, &planned.snapshot, &removals.reasons),
                "keep-modified" => "modified",
                "keep-deleted" => "deleted",
                "keep"
                    if planned
                        .installed
                        .provenance
                        .get(&s.node)
                        .is_some_and(|p| p.ownership == core_metadata::config::Ownership::Adopted) =>
                {
                    "adopted"
                }
                _ => return None,
            };
            Some(json!({"type": s.node.kind, "key": s.node.key, "reason": reason}))
        })
        .collect();
    warnings.splice(0..0, plan::step_warnings(&shown, &items, operation));
    let access_section: Vec<Value> = match &planned.plan {
        Ok(plan) => plan
            .access
            .iter()
            .map(|e| json!({"change": e.change, "type": e.node.kind, "key": e.node.key}))
            .collect(),
        Err(_) => Vec::new(),
    };
    let empty = match (operation, install, target) {
        (Operation::Upgrade, Some(install), Some(t)) => install.version_id() == t.version.id,
        _ => false,
    };
    let removed = shown.iter().filter(|s| s.decision == "delete").count() as u64;
    let kept_count = kept.len() as u64;
    let counts = plan::counts(&shown);
    let tenant_id = session.tx().tenant().as_uuid();
    let assembly = Assembly {
        tenant_id,
        operation,
        module_id: &module_id,
        from_version: install.map(|i| i.version.as_str()),
        to_version: target.map(|t| t.version.version.as_str()),
        version: target.map(|t| VersionRef {
            id: t.version.id,
            manifest_sha256: t.version.manifest_sha256.clone(),
            package_sha256: t.version.package_sha256.clone(),
        }),
        install: install.map(|i| InstallRef {
            id: i.id,
            version: i.version.clone(),
            enabled: i.enabled,
            grants: i.grants.clone(),
            delegated_grants: i.delegated_grants.clone(),
        }),
        remove_data,
        consent: consent.clone(),
        steps: shown,
        access: access_section,
        adopted,
        kept,
        data_stays: if operation == Operation::Uninstall {
            uninstall::data_stays(&removals)
        } else {
            Value::Null
        },
        blockers: blockers.clone(),
        warnings,
        empty,
        settings: settings_section,
        dead_letters,
        entitlement_rows,
    };
    let document = assembly.finish();
    let destructive = assembly.destructive();
    Ok(Assembled {
        document,
        module_id: module_id.clone(),
        planned,
        tree,
        declared,
        delegated: consent.get("delegated").is_some().then_some(delegated),
        consent,
        widened,
        counts,
        blockers,
        destructive,
        empty,
        removed,
        kept: kept_count,
        setting_defaults,
        settings_kept,
    })
}

// ---------------------------------------------------------------------------------------------
// The plan (C2).

/// `POST /{slug}/api/tenant-module-plans`.
async fn plan_route(
    State(state): State<ModulesState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let request = plan::parse(&bytes, false)?;
    if caller.principal.user_type == "PORTAL" || !caller.principal.has(core_settings::authz::VIEW_SETUP) {
        return Err(ApiError::forbidden(PLAN_REFUSAL));
    }
    let mut before = read_before(&state, &caller, &request).await?;
    before.misfits = misfits(&state, &head, before.target.as_ref()).await?;
    let mut session = PlanSession::begin(&state.authz, &caller, PLAN_REFUSAL).await?;
    let assembled = assemble(
        &state,
        &mut Session::Plan(&mut session),
        &request,
        &before,
        before.install.as_ref(),
    )
    .await;
    let assembled = match assembled {
        Ok(assembled) => {
            session.finish().await?;
            assembled
        }
        Err(error) => {
            session.abort().await?;
            return Err(error);
        }
    };
    let digest = assembled.document.digest;
    let mut response = document(
        StatusCode::OK,
        json!({"data": {"type": PLANS, "id": digest, "attributes": assembled.document.attributes}}),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(response)
}

// ---------------------------------------------------------------------------------------------
// The apply (C3, C14, C17–C22, C29, C30).

/// `POST /{slug}/api/tenant-module-applies`.
async fn apply_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let request = plan::parse(&bytes, true)?;
    if !admitted_to_apply(&caller.principal) {
        return Err(ApiError::forbidden(APPLY_REFUSAL));
    }
    if caller.amr != Some(Amr::Oidc) {
        return Err(needs_session());
    }
    let mut module_id = None;
    match apply(
        &state,
        &request_id,
        head.clone(),
        &caller,
        &request,
        &slug,
        &mut module_id,
    )
    .await
    {
        Ok(response) => {
            crate::metrics::apply(request.operation, "applied");
            Ok(response)
        }
        Err(error) => {
            crate::metrics::apply(request.operation, "refused");
            refused(&state, &request_id, &caller, &request, module_id, &error).await;
            Err(error)
        }
    }
}

/// C3: a refused apply's audit event, in its own transaction, best effort.
async fn refused(
    state: &ModulesState,
    request_id: &RequestId,
    caller: &Caller,
    request: &PlanRequest,
    module_id: Option<String>,
    error: &ApiError,
) {
    let well_formed = request
        .plan_digest
        .as_deref()
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    let details = TenantModuleApplyRefused {
        operation: request.operation.as_str().to_owned(),
        module_id,
        plan_digest: well_formed.map(str::to_owned),
        code: error.code().to_owned(),
    };
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let result: Result<(), ApiError> = async {
        let mut tx = state
            .db()
            .begin_tenant(
                &caller.tenant.scope(),
                kn_db::NodeBinding::root("core-modules:installs/api"),
            )
            .await?;
        let receipt = versions::tenant_audit(
            state,
            &mut tx,
            (&actor, caller.client.as_ref()),
            request_id,
            "tenant-module.apply-refused",
            None,
            &details,
        )
        .await?;
        versions::commit_tenant(state, tx, vec![receipt]).await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(code = error.code(), "a refused module apply was not audited");
    }
}

enum Applied {
    Empty,
    Done {
        pending: Vec<PendingReceipt>,
        apply_id: Uuid,
        enqueued: bool,
    },
}

async fn apply(
    state: &ModulesState,
    request_id: &RequestId,
    head: core_settings::api::RequestHead,
    caller: &Caller,
    request: &PlanRequest,
    slug: &str,
    module_id: &mut Option<String>,
) -> Result<Response, ApiError> {
    let parts = parts(state)?;
    let mut before = read_before(state, caller, request).await?;
    before.misfits = misfits(state, &head, before.target.as_ref()).await?;
    *module_id = before
        .target
        .as_ref()
        .map(|t| t.version.module_id.clone())
        .or_else(|| before.install.as_ref().map(|i| i.module_id.clone()));
    let touches = before
        .target
        .as_ref()
        .is_some_and(|t| package_apply::touches_administrators(plan::kinds(&t.files)));
    let mut session = ApplySession::begin(
        &state.authz,
        caller,
        Some(request_id.as_str().to_owned()),
        touches,
        admitted_to_apply,
        APPLY_REFUSAL,
    )
    .await?;
    match apply_in(state, parts, &mut session, request_id, request, before).await {
        Ok(Applied::Empty) => {
            session.rollback().await?;
            Ok(document(
                StatusCode::OK,
                json!({"data": null, "meta": {"outcome": "no-changes"}}),
            ))
        }
        Ok(Applied::Done {
            pending,
            apply_id,
            enqueued,
        }) => {
            session.commit(pending).await?;
            if enqueued {
                parts.queue.wake();
            }
            let mut response = read_back(state, request_id, head, slug, APPLIES, apply_id).await;
            if response.status() == StatusCode::OK {
                *response.status_mut() = StatusCode::CREATED;
                let location = LinkBuilder::new(slug).resource(APPLIES, &state.records.wire_id(APPLIES, apply_id));
                if let Ok(location) = HeaderValue::from_str(&location) {
                    response.headers_mut().insert(header::LOCATION, location);
                }
            }
            Ok(response)
        }
        Err(error) => {
            if let Err(rollback) = session.rollback().await {
                tracing::warn!(
                    code = rollback.code(),
                    "a refused module apply did not roll back cleanly"
                );
            }
            Err(error)
        }
    }
}

/// The row `id` of `collection` as the generic record route answers it, field access included.
async fn read_back(
    state: &ModulesState,
    request_id: &RequestId,
    head: core_settings::api::RequestHead,
    slug: &str,
    collection: &str,
    id: Uuid,
) -> Response {
    core_api::records::get(
        State(state.records.clone()),
        request_id.clone(),
        head,
        Path((
            slug.to_owned(),
            collection.to_owned(),
            state.records.wire_id(collection, id),
        )),
    )
    .await
}

fn changed(install: Uuid, change: ConfigChange, fields: &[&str]) -> ConfigChanged {
    ConfigChanged {
        collection: TYPE.to_owned(),
        record_id: install,
        change,
        version: None,
        changed_fields: fields.iter().map(|f| (*f).to_owned()).collect(),
        parents: std::collections::BTreeMap::new(),
    }
}

async fn config_event(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    request_id: &RequestId,
    user: Uuid,
    event: ConfigChanged,
) -> Result<PendingReceipt, ApiError> {
    core_events::emit_config_changed(&state.emitter, tx, &versions::context(request_id, Some(user)), event)
        .await
        .map_err(|e| versions::internal(&e))
}

/// Spec p4/06 C8: advances the tenant's `authz_revision`, last in a transaction that changed the
/// served set of module routes, so the edge refreshes a tenant document behind its head (spec
/// p2/14) and reaches a new route as soon as this commits.
async fn served_set_changed(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    request_id: &RequestId,
    user: Uuid,
) -> Result<Option<PendingReceipt>, ApiError> {
    core_events::authz::advance(&state.emitter, tx, &versions::context(request_id, Some(user)))
        .await
        .map_err(|e| versions::internal(&e))
}

fn audit_target(install: Uuid, module_id: &str, version: &str) -> Option<kn_audit::Target> {
    Some(kn_audit::Target::new(
        "tenant-module",
        install.to_string(),
        Some(format!("{module_id}@{version}")),
    ))
}

fn grant_names(stored: &Value) -> BTreeSet<String> {
    let grants = grants::of_stored(stored);
    let mut names = grants.names();
    names.insert(principals::API_ACCESS.to_owned());
    names
}

#[allow(clippy::too_many_lines)]
async fn apply_in(
    state: &ModulesState,
    parts: &InstallParts,
    session: &mut ApplySession<'_>,
    request_id: &RequestId,
    request: &PlanRequest,
    mut before: Before,
) -> Result<Applied, ApiError> {
    // (3) The install row under the apply's locks.
    let locked = match (request.operation, &before.install, &before.target) {
        (Operation::Install, _, Some(target)) => {
            if let Some(existing) = store::by_module(session.tx(), &target.version.module_id, true).await? {
                return Err(already_installed(state, existing.id));
            }
            None
        }
        (_, Some(install), _) => {
            let row = store::get(session.tx(), install.id, true)
                .await?
                .ok_or_else(|| versions::not_found(&state.records.wire_id(TYPE, install.id)))?;
            if row.version_id() != install.version_id() {
                before.installed = versions::visible(state, session.tx(), row.version_id(), true).await?;
            }
            Some(row)
        }
        _ => return Err(versions::internal(&"an apply names a version or an install")),
    };
    // C14 (4): the recompute's own refusals first.
    if let Some(target) = &before.target
        && target.version.partition == Partition::Platform
    {
        let mut ptx = state.db().begin_platform_read(crate::store::REGISTRY_READ).await?;
        let now = platform::get(&mut ptx, target.version.id, false).await?;
        ptx.commit().await?;
        if now.is_none_or(|v| v.withdrawn) {
            return Err(withdrawn());
        }
    }
    let assembled = assemble(state, &mut Session::Apply(session), request, &before, locked.as_ref()).await?;
    if request.plan_digest.as_deref() != Some(assembled.document.digest.as_str()) {
        return Err(
            conflict("PLAN_STALE", "The tenant or the version changed since the plan")
                .with_meta(meta(&[("currentPlanDigest", json!(assembled.document.digest))])),
        );
    }
    // (5)
    if let Some(quota) = assembled.blockers.iter().find(|b| b.code == "QUOTA_EXCEEDED") {
        let mut error = conflict("QUOTA_EXCEEDED", quota.detail.clone());
        if let Some(Value::Object(meta)) = &quota.meta {
            error = error.with_meta(meta.clone());
        }
        return Err(error);
    }
    if !assembled.blockers.is_empty() {
        return Err(conflict("PLAN_BLOCKED", "The plan has blockers")
            .with_meta(meta(&[("blockers", findings(&assembled.blockers))])));
    }
    if !assembled.destructive.is_empty() && !request.allow_destructive {
        return Err(conflict(
            "DESTRUCTIVE_NOT_ALLOWED",
            "The plan loses tenant state: send allowDestructive",
        )
        .with_meta(meta(&[("steps", json!(assembled.destructive))])));
    }
    if assembled.empty {
        return Ok(Applied::Empty);
    }

    // (6) The writes.
    let apply_id = Uuid::now_v7();
    let actor_id = session.caller().principal.user_id;
    let tenant_id = session.tx().tenant().as_uuid();
    let tenant_slug = session.caller().tenant.slug.clone();
    let mut pending = session.write(&assembled.planned, &assembled.tree, apply_id).await?;
    let correlation = Some(request_id.as_str());
    let policy = notices::policy(&state.settings().platform());
    let stored = grants::stored(&assembled.declared);
    let stored_delegated = assembled.delegated.as_ref().map(grants::stored);
    let module_id = assembled.module_id.as_str();
    let mut enqueued = false;
    let (install_id, version_row, audit) = match request.operation {
        Operation::Install => {
            let target = before
                .target
                .as_ref()
                .ok_or_else(|| versions::internal(&"an install names a version"))?;
            let install_id = Uuid::now_v7();
            let who = principals::Install {
                id: install_id,
                module_id,
                correlation_id: correlation,
            };
            let made = parts
                .principals
                .create(session.tx(), &who, &target.version.name, &assembled.declared)
                .await
                .map_err(principal_error)?;
            pending.extend(made.pending);
            let base_url = target.version.base_url.as_deref();
            let sequence = i32::from(base_url.is_some());
            let row = store::NewInstall {
                id: install_id,
                module_id,
                version: installed_of(&target.version),
                principal_id: made.value.user_id,
                grants: &stored,
                notice_sequence: sequence,
                actor: actor_id,
                apply_id,
            };
            store::insert(session.tx(), &row).await.map_err(|error| {
                if crate::store::is_unique(&error) {
                    already_installed(state, install_id)
                } else {
                    error.into()
                }
            })?;
            store::set_definitions(
                session.tx(),
                install_id,
                &assembled.setting_defaults,
                &assembled.settings_kept,
            )
            .await?;
            // Kn-dev spec p6/06 C15: the direct actions a view's `module` invoke may name.
            store::set_direct_actions(session.tx(), install_id, &assembled.tree.direct_actions).await?;
            // Kn-dev spec p5/01 C6: the delegation profile, held by no user.
            if let Some(delegated) = &assembled.delegated {
                let profile = parts
                    .principals
                    .set_delegated_grants(session.tx(), &who, None, delegated)
                    .await
                    .map_err(principal_error)?;
                pending.extend(profile.pending);
                store::set_delegation(session.tx(), install_id, stored_delegated.as_ref(), Some(profile.value)).await?;
            }
            pending.extend(
                contributors::apply(
                    &contributors::contributors(),
                    session.tx(),
                    contributors::Target {
                        install_id,
                        module_id,
                        version: &target.version.version,
                        manifest: &target.manifest,
                        runs: true,
                    },
                    Lifecycle::Install,
                )
                .await
                .map_err(|e| versions::internal(&e))?,
            );
            pending.extend(
                contributors::apply_package(
                    &contributors::contributors(),
                    session.tx(),
                    contributors::Target {
                        install_id,
                        module_id,
                        version: &target.version.version,
                        manifest: &target.manifest,
                        runs: true,
                    },
                    &target.files,
                )
                .await
                .map_err(|e| versions::internal(&e))?,
            );
            if let Some(base_url) = base_url {
                let notice = notices::Draft {
                    event: NoticeEvent::Installed,
                    sequence,
                    install_id,
                    tenant_id,
                    tenant_slug: &tenant_slug,
                    module_id,
                    version: &target.version.version,
                    from_version: None,
                    enabled: true,
                    remove_data: None,
                    base_url,
                    principal_id: made.value.user_id,
                };
                enqueued |= notices::insert(session.tx(), &parts.queue, &notice, policy).await?;
            }
            let details = TenantModuleInstalled {
                module_id: module_id.to_owned(),
                version: target.version.version.clone(),
                source: target.version.partition.as_str().to_owned(),
                origin: target.version.origin.as_str().to_owned(),
                apply_id,
                grants: grant_names(&stored).into_iter().collect(),
                egress: plan::egress(&target.manifest, target.version.base_url.as_deref()),
                credentials: credential_keys(&target.manifest),
            };
            (
                install_id,
                (&target.version, ConfigChange::Created),
                Audit::Installed(details),
            )
        }
        Operation::Upgrade => {
            let target = before
                .target
                .as_ref()
                .ok_or_else(|| versions::internal(&"an upgrade names a version"))?;
            let install = locked
                .as_ref()
                .ok_or_else(|| versions::internal(&"an upgrade names an install"))?;
            let who = principals::Install {
                id: install.id,
                module_id,
                correlation_id: correlation,
            };
            let principal = parts
                .principals
                .of(session.tx(), install.principal_id)
                .await
                .map_err(principal_error)?;
            pending.extend(
                parts
                    .principals
                    .set_grants(session.tx(), &who, &principal, &assembled.declared)
                    .await
                    .map_err(principal_error)?,
            );
            let base_url = target.version.base_url.as_deref();
            let sequence = install.notice_sequence + i32::from(base_url.is_some());
            store::upgrade(
                session.tx(),
                install.id,
                &installed_of(&target.version),
                &stored,
                sequence,
                apply_id,
                actor_id,
            )
            .await?;
            // Kn-dev spec p6/06 C15: the new version's direct actions.
            store::set_direct_actions(session.tx(), install.id, &assembled.tree.direct_actions).await?;
            // Kn-dev spec p5/01 C5, C6: the new version's delegated grants; a version that declares
            // none and has no acting route leaves the profile with `API_ACCESS` alone, so a token
            // minted before the upgrade keeps no more than that until its `exp`.
            let delegation = match (&assembled.delegated, install.delegation_profile_id) {
                (Some(delegated), profile) => Some((delegated.clone(), profile)),
                (None, Some(profile)) => Some((Grants::default(), Some(profile))),
                (None, None) => None,
            };
            if let Some((delegated, profile)) = delegation {
                let written = parts
                    .principals
                    .set_delegated_grants(session.tx(), &who, profile, &delegated)
                    .await
                    .map_err(principal_error)?;
                pending.extend(written.pending);
                store::set_delegation(session.tx(), install.id, stored_delegated.as_ref(), Some(written.value)).await?;
            }
            // Kn-dev spec p4/04 C20, C30: the new version's defaults, the values it still defines,
            // and a breaker that starts closed.
            store::set_definitions(
                session.tx(),
                install.id,
                &assembled.setting_defaults,
                &assembled.settings_kept,
            )
            .await?;
            crate::health::clear(session.tx(), install.id).await?;
            let runs = install.enabled && install.last_error.is_none();
            pending.extend(
                contributors::apply(
                    &contributors::contributors(),
                    session.tx(),
                    contributors::Target {
                        install_id: install.id,
                        module_id,
                        version: &target.version.version,
                        manifest: &target.manifest,
                        runs,
                    },
                    Lifecycle::Upgrade,
                )
                .await
                .map_err(|e| versions::internal(&e))?,
            );
            pending.extend(
                contributors::apply_package(
                    &contributors::contributors(),
                    session.tx(),
                    contributors::Target {
                        install_id: install.id,
                        module_id,
                        version: &target.version.version,
                        manifest: &target.manifest,
                        runs,
                    },
                    &target.files,
                )
                .await
                .map_err(|e| versions::internal(&e))?,
            );
            if let Some(base_url) = base_url {
                let notice = notices::Draft {
                    event: NoticeEvent::Upgraded,
                    sequence,
                    install_id: install.id,
                    tenant_id,
                    tenant_slug: &tenant_slug,
                    module_id,
                    version: &target.version.version,
                    from_version: Some(&install.version),
                    enabled: install.enabled,
                    remove_data: None,
                    base_url,
                    principal_id: install.principal_id,
                };
                enqueued |= notices::insert(session.tx(), &parts.queue, &notice, policy).await?;
            }
            let before_names = grant_names(&install.grants);
            let after_names = grant_names(&stored);
            let details = TenantModuleUpgraded {
                module_id: module_id.to_owned(),
                from_version: install.version.clone(),
                to_version: target.version.version.clone(),
                apply_id,
                widened: assembled
                    .widened
                    .iter()
                    .map(|w| {
                        format!(
                            "{}:{}",
                            w["kind"].as_str().unwrap_or(""),
                            w["pointer"].as_str().unwrap_or("")
                        )
                    })
                    .collect(),
                added: after_names.difference(&before_names).cloned().collect(),
                removed: before_names.difference(&after_names).cloned().collect(),
            };
            (
                install.id,
                (&target.version, ConfigChange::Updated),
                Audit::Upgraded(details),
            )
        }
        Operation::Uninstall => {
            let install = locked
                .as_ref()
                .ok_or_else(|| versions::internal(&"an uninstall names an install"))?;
            let version = before
                .installed
                .as_ref()
                .ok_or_else(|| versions::internal(&"an uninstall's version is gone"))?;
            let who = principals::Install {
                id: install.id,
                module_id,
                correlation_id: correlation,
            };
            let principal = parts
                .principals
                .of(session.tx(), install.principal_id)
                .await
                .map_err(principal_error)?;
            pending.extend(
                parts
                    .principals
                    .set_grants(session.tx(), &who, &principal, &Grants::default())
                    .await
                    .map_err(principal_error)?,
            );
            pending.extend(
                parts
                    .principals
                    .retire(session.tx(), &who, &principal)
                    .await
                    .map_err(principal_error)?,
            );
            // Kn-dev spec p5/01 C6: the delegation profile keeps no grant; the retired principal
            // already ends every delegated token.
            if let Some(profile) = install.delegation_profile_id {
                pending.extend(
                    parts
                        .principals
                        .set_delegated_grants(session.tx(), &who, Some(profile), &Grants::default())
                        .await
                        .map_err(principal_error)?
                        .pending,
                );
            }
            // The contributors' rows go first, with the bindings (spec p4/06 C5).
            pending.extend(
                contributors::apply(
                    &contributors::contributors(),
                    session.tx(),
                    contributors::Target {
                        install_id: install.id,
                        module_id,
                        version: &install.version,
                        manifest: &Value::Null,
                        runs: false,
                    },
                    Lifecycle::Uninstall,
                )
                .await
                .map_err(|e| versions::internal(&e))?,
            );
            // Kn-dev spec p4/04 C15a: an uninstalled module owes nothing more.
            core_flow_runs::module_tasks::cancel_install(session.tx(), install.id).await?;
            store::delete(session.tx(), install.id).await?;
            notices::supersede(session.tx(), install.id).await?;
            if let (Some(base_url), Some(_)) = (version.base_url.as_deref(), &install.acknowledged_version) {
                let notice = notices::Draft {
                    event: NoticeEvent::Uninstalled,
                    sequence: install.notice_sequence + 1,
                    install_id: install.id,
                    tenant_id,
                    tenant_slug: &tenant_slug,
                    module_id,
                    version: &install.version,
                    from_version: None,
                    enabled: install.enabled,
                    remove_data: Some(request.remove_data),
                    base_url,
                    principal_id: install.principal_id,
                };
                enqueued |= notices::insert(session.tx(), &parts.queue, &notice, policy).await?;
            }
            let details = TenantModuleUninstalled {
                module_id: module_id.to_owned(),
                version: install.version.clone(),
                apply_id,
                remove_data: request.remove_data,
                removed: assembled.removed,
                kept: assembled.kept,
            };
            (
                install.id,
                (version, ConfigChange::Deleted),
                Audit::Uninstalled(details),
            )
        }
    };
    let (version, change) = version_row;
    let empty = json!([]);
    let consent = &assembled.consent;
    let apply = store::ApplyRow {
        id: apply_id,
        operation: request.operation.as_str(),
        module_id,
        tenant_module_id: install_id,
        module_version_id: version.id,
        from_version: locked.as_ref().map(|i| i.version.as_str()),
        to_version: before.target.as_ref().map(|t| t.version.version.as_str()),
        manifest_sha256: &version.manifest_sha256,
        package_sha256: &version.package_sha256,
        plan_digest: &assembled.document.digest,
        widened: &json!(assembled.widened),
        remove_data: request.operation == Operation::Uninstall && request.remove_data,
        allow_destructive: request.allow_destructive,
        grants: if request.operation == Operation::Uninstall {
            &empty_grants()
        } else {
            &stored
        },
        delegated_grants: if request.operation == Operation::Uninstall {
            None
        } else {
            stored_delegated.as_ref()
        },
        egress: consent.get("egress").unwrap_or(&empty),
        credentials: consent.get("credentials").unwrap_or(&empty),
        capabilities: &capabilities(consent),
        requires: &if request.operation == Operation::Uninstall {
            json!([])
        } else {
            requires(consent)
        },
        counts: &assembled.counts,
        actor: actor_id,
        request_id: correlation,
    };
    store::insert_apply(session.tx(), &apply).await?;
    let actor = Actor::User {
        tenant_id: session.caller().tenant.id,
        user_id: actor_id,
        via: None,
        credential: Default::default(),
    };
    let client = session.caller().client.clone();
    let target = audit_target(install_id, module_id, &version.version);
    let receipt = match &audit {
        Audit::Installed(d) => {
            versions::tenant_audit(
                state,
                session.tx(),
                (&actor, client.as_ref()),
                request_id,
                "tenant-module.installed",
                target,
                d,
            )
            .await?
        }
        Audit::Upgraded(d) => {
            versions::tenant_audit(
                state,
                session.tx(),
                (&actor, client.as_ref()),
                request_id,
                "tenant-module.upgraded",
                target,
                d,
            )
            .await?
        }
        Audit::Uninstalled(d) => {
            versions::tenant_audit(
                state,
                session.tx(),
                (&actor, client.as_ref()),
                request_id,
                "tenant-module.uninstalled",
                target,
                d,
            )
            .await?
        }
    };
    pending.push(receipt);
    pending.push(
        config_event(
            state,
            session.tx(),
            request_id,
            actor_id,
            changed(install_id, change, &[]),
        )
        .await?,
    );
    // Spec p4/06 C8: an install, an upgrade and an uninstall change the served module routes.
    pending.extend(served_set_changed(state, session.tx(), request_id, actor_id).await?);
    // (7)
    session.finish().await?;
    Ok(Applied::Done {
        pending,
        apply_id,
        enqueued,
    })
}

enum Audit {
    Installed(TenantModuleInstalled),
    Upgraded(TenantModuleUpgraded),
    Uninstalled(TenantModuleUninstalled),
}

fn empty_grants() -> Value {
    json!({"system": [], "objects": [], "fields": []})
}

/// The consent's capabilities as the apply record stores them (`tenant-module-apply.v1`):
/// `{kind, key}` each, where a provided port's key is its port name (kn-dev spec p4/07 C2: its
/// consent capability carries `port`, not `key`).
fn capabilities(consent: &Value) -> Value {
    json!(
        consent
            .get("capabilities")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|c| {
                let kind = c.get("kind");
                let key = match kind.and_then(Value::as_str) {
                    Some("port") => c.get("port").or_else(|| c.get("key")),
                    _ => c.get("key"),
                };
                json!({"kind": kind, "key": key})
            })
            .collect::<Vec<_>>()
    )
}

/// The consent's required ports as the apply stores them (kn-dev spec p4/07 C8): `{port, version,
/// optional}` each, so a port call is admitted by what the admin consented to.
fn requires(consent: &Value) -> Value {
    json!(
        consent
            .get("requires")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|r| json!({"port": r.get("port"), "version": r.get("version"), "optional": r.get("optional")}))
            .collect::<Vec<_>>()
    )
}

fn credential_keys(manifest: &Value) -> Vec<String> {
    manifest
        .get("credentials")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("key").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

fn installed_of(version: &Version) -> store::Installed<'_> {
    let tenant = version.partition == Partition::Tenant;
    store::Installed {
        tenant_version_id: tenant.then_some(version.id),
        registry_version_id: (!tenant).then_some(version.id),
        name: &version.name,
        version: &version.version,
        source: version.partition.as_str(),
        origin: version.origin.as_str(),
        url: version.url.as_deref(),
        base_url: version.base_url.as_deref(),
    }
}

// ---------------------------------------------------------------------------------------------
// Enable and disable (C23).

/// What a `PATCH` changes: `enabled` (C23), `settings` (kn-dev spec p4/04 C20), or both.
#[derive(Debug, PartialEq)]
struct Patch {
    enabled: Option<bool>,
    settings: Option<Map<String, Value>>,
}

fn parse_patch(bytes: &[u8], id: &str) -> Result<Patch, ApiError> {
    let invalid =
        |detail: &str, pointer: &str| ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer);
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(invalid("The type must be tenant-modules", "/data/type"));
    }
    if data.get("id").and_then(Value::as_str) != Some(id) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "ID_MISMATCH",
            "The id must be the URL's",
            "/data/id",
        ));
    }
    let empty = Map::new();
    let attributes = data.get("attributes").and_then(Value::as_object).unwrap_or(&empty);
    if let Some(name) = attributes
        .keys()
        .find(|name| !["enabled", "settings"].contains(&name.as_str()))
    {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "immutable",
            format!("{name} is read-only: only enabled and settings change"),
            &format!("/data/attributes/{name}"),
        ));
    }
    if data.get("relationships").is_some() {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "immutable",
            "An install's relationships are read-only",
            "/data/relationships",
        ));
    }
    let enabled = match attributes.get("enabled") {
        None => None,
        Some(Value::Bool(enabled)) => Some(*enabled),
        Some(_) => return Err(invalid("enabled is a boolean", "/data/attributes/enabled")),
    };
    let settings = match attributes.get("settings") {
        None => None,
        Some(Value::Object(settings)) => Some(settings.clone()),
        Some(_) => return Err(invalid("settings is an object", "/data/attributes/settings")),
    };
    if enabled.is_none() && settings.is_none() {
        return Err(invalid("A change names enabled, settings or both", "/data/attributes"));
    }
    Ok(Patch { enabled, settings })
}

/// A JSON pointer segment (RFC 6901).
fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// C20: the first problem of `values` under the install's definitions, as the request's `400`.
fn settings_refusal(definitions: &[module_settings::Definition], values: &Map<String, Value>) -> Option<ApiError> {
    module_settings::check_values(definitions, values)
        .into_iter()
        .next()
        .map(|problem| {
            let key = problem.key.unwrap_or_default();
            ApiError::at(
                StatusCode::BAD_REQUEST,
                problem.code,
                problem.detail,
                &format!("/data/attributes/settings/{}", pointer_segment(&key)),
            )
        })
}

/// The setting definitions of the version `install` runs, read from its stored package.
async fn definitions_of(
    state: &ModulesState,
    caller: &Caller,
    install: &Install,
) -> Result<Vec<module_settings::Definition>, ApiError> {
    let scope = caller.tenant.scope();
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-modules:installs/api"))
        .await?;
    let version = versions::visible(state, &mut tx, install.version_id(), true)
        .await?
        .ok_or_else(|| versions::internal(&"an install's version is gone"))?;
    tx.commit().await?;
    let target = target_of(state, &scope, version).await?;
    let (definitions, _, blockers) = settings_of(Some(&target.files), &Map::new(), usize::MAX);
    match blockers.into_iter().next() {
        Some(blocker) => Err(versions::internal(&format!(
            "an installed version's settings no longer check: {}",
            blocker.detail
        ))),
        None => Ok(definitions),
    }
}

/// C20: replaces the install's settings under the tenant guard and the install's row lock, so it
/// serializes with an upgrade, which may change the definitions. The values are checked again
/// against the version the locked row runs.
async fn set_settings(
    state: &ModulesState,
    request_id: &RequestId,
    caller: &Caller,
    id: Uuid,
    raw: &str,
    values: &Map<String, Value>,
) -> Result<(), ApiError> {
    for _ in 0..3 {
        let scope = caller.tenant.scope();
        let mut tx = state
            .db()
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-modules:installs/api"))
            .await?;
        let seen = store::get(&mut tx, id, false)
            .await?
            .ok_or_else(|| versions::not_found(raw))?;
        tx.commit().await?;
        let definitions = definitions_of(state, caller, &seen).await?;
        if let Some(refusal) = settings_refusal(&definitions, values) {
            return Err(refusal);
        }
        let mut tx = state
            .db()
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-modules:installs/api"))
            .await?;
        guard(state, &mut tx).await?;
        let install = store::get(&mut tx, id, true)
            .await?
            .ok_or_else(|| versions::not_found(raw))?;
        if install.version_id() != seen.version_id() {
            // An upgrade landed between the read and the lock: its definitions decide.
            continue;
        }
        let before = install.settings.as_object().cloned().unwrap_or_default();
        let mut keys: Vec<String> = values
            .iter()
            .filter(|(key, value)| before.get(*key) != Some(*value))
            .map(|(key, _)| key.clone())
            .chain(before.keys().filter(|key| !values.contains_key(*key)).cloned())
            .collect();
        keys.sort();
        if keys.is_empty() {
            tx.commit().await?;
            return Ok(());
        }
        let actor = Actor::User {
            tenant_id: caller.tenant.id,
            user_id: caller.principal.user_id,
            via: None,
            credential: Default::default(),
        };
        store::set_settings(&mut tx, id, &Value::Object(values.clone()), caller.principal.user_id).await?;
        let details = kn_audit::details::TenantModuleSettingsChanged {
            module_id: install.module_id.clone(),
            version: install.version.clone(),
            keys,
        };
        let mut pending = vec![
            versions::tenant_audit(
                state,
                &mut tx,
                (&actor, caller.client.as_ref()),
                request_id,
                "tenant-module.settings-changed",
                audit_target(install.id, &install.module_id, &install.version),
                &details,
            )
            .await?,
        ];
        pending.push(
            config_event(
                state,
                &mut tx,
                request_id,
                caller.principal.user_id,
                changed(install.id, ConfigChange::Updated, &["settings"]),
            )
            .await?,
        );
        versions::commit_tenant(state, tx, pending).await?;
        return Ok(());
    }
    Err(ApiError::busy(&"the install kept changing under a settings write"))
}

/// `PATCH /{slug}/api/tenant-modules/{id}`: `enabled` (C23), `settings` (kn-dev spec p4/04 C20), or
/// both. Both are checked before either is written.
async fn patch_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let patch = parse_patch(&bytes, &id)?;
    if caller.principal.user_type == "PORTAL" || !caller.principal.has(MANAGE_MODULES) {
        return Err(ApiError::forbidden(APPLY_REFUSAL));
    }
    // A setting is not consent: `settings` alone admits a personal access token, as a disable does.
    if patch.enabled == Some(true) && caller.amr != Some(Amr::Oidc) {
        return Err(needs_session());
    }
    let uuid = parse_install_id(&state, &id)?;
    let parts = parts(&state)?;
    if let (Some(values), Some(_)) = (&patch.settings, patch.enabled) {
        // With `enabled` in the request, the values are refused before the install changes.
        let scope = caller.tenant.scope();
        let mut tx = state
            .db()
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-modules:installs/api"))
            .await?;
        let install = store::get(&mut tx, uuid, false)
            .await?
            .ok_or_else(|| versions::not_found(&id))?;
        tx.commit().await?;
        let definitions = definitions_of(&state, &caller, &install).await?;
        if let Some(refusal) = settings_refusal(&definitions, values) {
            return Err(refusal);
        }
    }
    match patch.enabled {
        Some(true) => enable(&state, parts, &request_id, &caller, uuid, &id).await?,
        Some(false) => disable(&state, parts, &request_id, &caller, uuid, &id).await?,
        None => {}
    }
    if let Some(values) = &patch.settings {
        set_settings(&state, &request_id, &caller, uuid, &id, values).await?;
    }
    Ok(read_back(&state, &request_id, head, &slug, TYPE, uuid).await)
}

/// C23: an enable or a disable takes the tenant guard before the install row, in C14's order, so
/// it serializes with every apply (which holds the guard `ACCESS EXCLUSIVE` and then locks the
/// row) and the two never wait on each other's second lock. The guard is `ROW EXCLUSIVE`, under
/// `config.apply.lock-timeout-ms` (`503 SCHEMA_BUSY` past it, [`package_apply::tenant_guard`]).
async fn guard(state: &ModulesState, tx: &mut TenantTx<'_>) -> Result<(), ApiError> {
    package_apply::tenant_guard(&state.authz, tx).await
}

async fn disable(
    state: &ModulesState,
    parts: &InstallParts,
    request_id: &RequestId,
    caller: &Caller,
    id: Uuid,
    raw: &str,
) -> Result<(), ApiError> {
    let mut tx = state
        .db()
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-modules:installs/api"),
        )
        .await?;
    guard(state, &mut tx).await?;
    let install = store::get(&mut tx, id, true)
        .await?
        .ok_or_else(|| versions::not_found(raw))?;
    if !install.enabled {
        tx.commit().await?;
        return Ok(());
    }
    let mut pending = Vec::new();
    let mut sequence = install.notice_sequence;
    let mut enqueued = false;
    let correlation = Some(request_id.as_str());
    let who = principals::Install {
        id: install.id,
        module_id: &install.module_id,
        correlation_id: correlation,
    };
    let principal = parts
        .principals
        .of(&mut tx, install.principal_id)
        .await
        .map_err(principal_error)?;
    pending.extend(
        parts
            .principals
            .suspend(&mut tx, &who, &principal)
            .await
            .map_err(principal_error)?,
    );
    // Kn-dev spec p4/04 C30: a disabled install has no breaker; an enable starts closed.
    crate::health::clear(&mut tx, install.id).await?;
    // Kn-dev spec p4/04 C15a: its pending tasks are cancelled; the module learns it from its next
    // heartbeat or completion.
    core_flow_runs::module_tasks::cancel_install(&mut tx, install.id).await?;
    pending.extend(
        contributors::apply(
            &contributors::contributors(),
            &mut tx,
            contributors::Target {
                install_id: install.id,
                module_id: &install.module_id,
                version: &install.version,
                manifest: &Value::Null,
                runs: false,
            },
            Lifecycle::Disable,
        )
        .await
        .map_err(|e| versions::internal(&e))?,
    );
    if let (Some(base_url), Some(_)) = (install.base_url.as_deref(), &install.acknowledged_version) {
        sequence += 1;
        let notice = notices::Draft {
            event: NoticeEvent::Disabled,
            sequence,
            install_id: install.id,
            tenant_id: install_tenant(&tx),
            tenant_slug: &caller.tenant.slug,
            module_id: &install.module_id,
            version: &install.version,
            from_version: None,
            enabled: false,
            remove_data: None,
            base_url,
            principal_id: install.principal_id,
        };
        enqueued = notices::insert(
            &mut tx,
            &parts.queue,
            &notice,
            notices::policy(&state.settings().platform()),
        )
        .await?;
    }
    store::set_enabled(&mut tx, install.id, false, sequence, caller.principal.user_id).await?;
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let details = TenantModuleDisabled {
        module_id: install.module_id.clone(),
        version: install.version.clone(),
    };
    pending.push(
        versions::tenant_audit(
            state,
            &mut tx,
            (&actor, caller.client.as_ref()),
            request_id,
            "tenant-module.disabled",
            audit_target(install.id, &install.module_id, &install.version),
            &details,
        )
        .await?,
    );
    pending.push(
        config_event(
            state,
            &mut tx,
            request_id,
            caller.principal.user_id,
            changed(install.id, ConfigChange::Updated, &["enabled"]),
        )
        .await?,
    );
    // Spec p4/06 C8: enable and disable change the served module routes.
    pending.extend(served_set_changed(state, &mut tx, request_id, caller.principal.user_id).await?);
    versions::commit_tenant(state, tx, pending).await?;
    if enqueued {
        parts.queue.wake();
    }
    Ok(())
}

fn install_tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant().as_uuid()
}

/// C23: enable reruns the tenant checks, the grantable rule and the caller's bound on the
/// installed version (its plan, as an upgrade to itself would show it), then writes in a
/// transaction that takes only the tenant guard and the row.
async fn enable(
    state: &ModulesState,
    parts: &InstallParts,
    request_id: &RequestId,
    caller: &Caller,
    id: Uuid,
    raw: &str,
) -> Result<(), ApiError> {
    let mut tx = state
        .db()
        .begin_tenant_read(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-modules:installs/api"),
        )
        .await?;
    let current = store::get(&mut tx, id, false)
        .await?
        .ok_or_else(|| versions::not_found(raw))?;
    tx.commit().await?;
    if current.enabled && current.last_error.is_none() {
        return Ok(());
    }
    let request = PlanRequest {
        operation: Operation::Upgrade,
        version: Some(versions::wire(current.version_id())),
        install: Some(state.records.wire_id(TYPE, current.id)),
        remove_data: false,
        plan_digest: None,
        allow_destructive: false,
    };
    let before = read_before(state, caller, &request).await?;
    let mut session = PlanSession::begin(&state.authz, caller, APPLY_REFUSAL).await?;
    let checked = assemble(
        state,
        &mut Session::Plan(&mut session),
        &request,
        &before,
        Some(&current),
    )
    .await;
    session.finish().await?;
    let checked = checked?;
    if !checked.blockers.is_empty() {
        return Err(conflict("MODULE_ENABLE_BLOCKED", "The install's checks fail")
            .with_meta(meta(&[("blockers", findings(&checked.blockers))])));
    }
    let mut tx = state
        .db()
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-modules:installs/api"),
        )
        .await?;
    guard(state, &mut tx).await?;
    let install = store::get(&mut tx, id, true)
        .await?
        .ok_or_else(|| versions::not_found(raw))?;
    if install.version != current.version || install.enabled != current.enabled {
        return Err(conflict("PLAN_STALE", "The install changed while it was checked"));
    }
    let mut pending = Vec::new();
    let correlation = Some(request_id.as_str());
    let who = principals::Install {
        id: install.id,
        module_id: &install.module_id,
        correlation_id: correlation,
    };
    let principal = parts
        .principals
        .of(&mut tx, install.principal_id)
        .await
        .map_err(principal_error)?;
    pending.extend(
        parts
            .principals
            .resume(&mut tx, &who, &principal)
            .await
            .map_err(principal_error)?,
    );
    let manifest = before
        .installed
        .as_ref()
        .and_then(|v| v.manifest.clone())
        .unwrap_or(Value::Null);
    pending.extend(
        contributors::apply(
            &contributors::contributors(),
            &mut tx,
            contributors::Target {
                install_id: install.id,
                module_id: &install.module_id,
                version: &install.version,
                manifest: &manifest,
                runs: true,
            },
            Lifecycle::Enable,
        )
        .await
        .map_err(|e| versions::internal(&e))?,
    );
    let mut sequence = install.notice_sequence;
    let mut enqueued = false;
    if let Some(base_url) = install.base_url.as_deref() {
        sequence += 1;
        let event = match install.acknowledged_version.as_deref() {
            None => NoticeEvent::Installed,
            Some(acknowledged) if acknowledged != install.version => NoticeEvent::Upgraded,
            Some(_) => NoticeEvent::Enabled,
        };
        let notice = notices::Draft {
            event,
            sequence,
            install_id: install.id,
            tenant_id: install_tenant(&tx),
            tenant_slug: &caller.tenant.slug,
            module_id: &install.module_id,
            version: &install.version,
            from_version: (event == NoticeEvent::Upgraded)
                .then_some(install.acknowledged_version.as_deref())
                .flatten(),
            enabled: true,
            remove_data: None,
            base_url,
            principal_id: install.principal_id,
        };
        enqueued = notices::insert(
            &mut tx,
            &parts.queue,
            &notice,
            notices::policy(&state.settings().platform()),
        )
        .await?;
    }
    store::set_enabled(&mut tx, install.id, true, sequence, caller.principal.user_id).await?;
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let details = TenantModuleEnabled {
        module_id: install.module_id.clone(),
        version: install.version.clone(),
    };
    pending.push(
        versions::tenant_audit(
            state,
            &mut tx,
            (&actor, caller.client.as_ref()),
            request_id,
            "tenant-module.enabled",
            audit_target(install.id, &install.module_id, &install.version),
            &details,
        )
        .await?,
    );
    pending.push(
        config_event(
            state,
            &mut tx,
            request_id,
            caller.principal.user_id,
            changed(install.id, ConfigChange::Updated, &["enabled"]),
        )
        .await?,
    );
    // Spec p4/06 C8: enable and disable change the served module routes.
    pending.extend(served_set_changed(state, &mut tx, request_id, caller.principal.user_id).await?);
    versions::commit_tenant(state, tx, pending).await?;
    if enqueued {
        parts.queue.wake();
    }
    Ok(())
}

/// Spec p3/01's policy of a notice job, from `modules.notices.*`.
pub fn notice_policy(platform: &kn_settings::View) -> JobPolicy {
    notices::policy(platform)
}

#[allow(dead_code)]
fn _arc(_: Arc<()>) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tenant-module-apply.v1`: every capability has a `key`; a provided port's is its port
    /// name (kn-dev spec p4/07 C2), the consent's other kinds keep theirs.
    #[test]
    fn a_port_capability_keys_by_its_port() {
        let consent = json!({"capabilities": [
            {"kind": "port", "port": "acc-crm.lookup", "version": 1, "operations": ["find"], "runtime": "http"},
            {"kind": "action", "key": "send", "runtime": "http"},
        ]});
        assert_eq!(
            capabilities(&consent),
            json!([
                {"kind": "port", "key": "acc-crm.lookup"},
                {"kind": "action", "key": "send"},
            ])
        );
    }
}
