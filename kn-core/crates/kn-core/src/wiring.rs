//! The core's metadata wiring, explicit and in one place (agent guide rule 6, spec p1/03 C21):
//! the system-collection registry built from the kernel and the embedded core package, the
//! declared platform resources, and every hook bound to a collection by name.
//!
//! A later slice adds its platform resources to [`platform_resources`] and its hooks to
//! [`bind`]; nothing is discovered. Startup refuses a binding whose name is neither a
//! collection nor a declared platform resource.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use core_authz::Grants;
use core_metadata::guards::SystemDefinitionGuard;
use core_metadata::guards::references::ReferenceGuard;
use core_metadata::hooks::{Hooks, HooksBuilder, is_bindable};
use core_model::package::Package;
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{PlatformResource, SystemCollectionRegistry};
use kn_config::Live;
use kn_settings::Settings;

/// The platform resources the core declares (spec p1/03 → Terms): slice p1/04's
/// `setting-definitions`, `tiers` and `setting-platform-values`, and slice p1/06's
/// `platform-admins`.
pub fn platform_resources() -> Vec<PlatformResource> {
    let mut resources = core_settings::resources::platform_resources();
    resources.extend(core_tenancy::resources::platform_resources());
    resources
}

/// The reserved collection names (spec p1/08 → Routing contract, finding 22): the first path
/// segments under a tenant's `/{slug}/api/` of the core routes that are not collection routes,
/// kn-protocol's contract prefixes, and the `/api/` prefixes the edge's route registry gives to
/// another target ([`crate::edge::module_api_prefixes`], empty in Phase 1), as
/// `core_api::routes::reserved_names` joins them. No collection may take one (package check 2,
/// spec p1/07 C14). A route under a kernel collection's own segment (`/api/collections/_define`)
/// is that collection's route: the name already reserves it.
pub fn reserved_segments() -> Vec<String> {
    let mut kernel: BTreeSet<String> = core_model::kernel::collections().into_iter().map(|c| c.name).collect();
    // `/api/ui-views/{name}/render` is that package collection's own route, as above.
    kernel.insert(core_authz::views::UI_VIEWS.to_owned());
    // `/api/credential-tests` (`POST`, spec p3/05 C15) is that package collection's own route:
    // its list and rows stay the generic record routes.
    kernel.insert(crate::vault::credential_test::CREDENTIAL_TESTS.to_owned());
    // `/api/config-git-pushes` (`POST`, spec p3/15 C4): the same.
    kernel.insert(crate::config_git::CONFIG_GIT_PUSHES.to_owned());
    // `/api/flow-runs` and its `/{id}/steps` and `/{id}/signals` (spec p3/03 C1, C18; p3/08 C13)
    // are that package collection's.
    kernel.insert(core_flow_runs::FLOW_RUNS.to_owned());
    // `/api/tenant-modules/{id}` (`PATCH`) and `/api/tenant-module-applies` (`POST`, kn-dev spec
    // p4/03 C1, C23) are those package collections' own routes: their reads stay the generic
    // record routes.
    kernel.insert(core_modules::installs::TYPE.to_owned());
    kernel.insert(core_modules::installs::APPLIES.to_owned());
    // `/api/module-tasks/{id}` (`GET`, `PATCH`, kn-dev spec p4/04 C12): the same.
    kernel.insert(core_modules::tasks_api::TASKS.to_owned());
    // `/api/tenant-module-dead-letters/{id}` (`DELETE`, kn-dev spec p4/05 C18): the same.
    kernel.insert(core_modules::dead_api::DEAD_LETTERS.to_owned());
    // `/api/bulk-jobs` (`POST`) and `/api/bulk-jobs/{id}/results` (kn-dev spec p6/09 C5, C12):
    // that package collection's own routes; its reads and cancel stay the generic record routes.
    kernel.insert(crate::bulk_jobs::BULK_JOBS.to_owned());
    // `/api/org-node-domain-checks` (`POST`, kn-dev spec p9/10 R11): the same.
    kernel.insert(crate::domains::CHECKS.to_owned());
    // `/api/org-node-offboardings/{id}/export…` (kn-dev spec p9/12 R35, R37): the export's own
    // routes; the offboardings' reads stay the generic record routes.
    kernel.insert(crate::org_lifecycle::OFFBOARDINGS.to_owned());
    // `/api/org-node-email-domain-checks` (`POST`, kn-dev spec p9/09 R9): the same.
    kernel.insert(crate::email_domains::CHECKS.to_owned());
    // `/api/record-transitions` (`POST`, kn-dev spec p10/01 R14): the same; its reads are the generic
    // record routes.
    kernel.insert(core_model::RECORD_TRANSITIONS.to_owned());
    // `/api/data-snapshots` and its sub-routes (kn-dev spec p10/07 R8, R15-R19): the snapshots' own
    // routes; the collection exists so a `LOOKUP` can name it (R26).
    kernel.insert(crate::data_snapshots::DATA_SNAPSHOTS.to_owned());
    // `/api/calculation-runs` and its sub-routes (kn-dev spec p10/06 R6, R15-R21): the runs' own routes.
    kernel.insert(crate::calculations::CALCULATION_RUNS.to_owned());
    // `POST /api/report-runs` and `/api/report-runs/{id}/result` (kn-dev spec p11/02 R26-R28): the runs'
    // own routes; their reads stay the generic record routes.
    kernel.insert(crate::reports::rules::RUNS.to_owned());
    // `/api/field-definition-sets/{id}/_publish` (`POST`, kn-dev spec p10/11 R6): that collection's own
    // route; its reads and writes stay the generic record routes.
    kernel.insert(core_metadata::defined_sets::SETS.to_owned());
    let table = crate::routes::route_table();
    core_api::routes::reserved_names(
        table.iter().map(|route| route.path),
        &kernel,
        crate::edge::module_api_prefixes(),
    )
    .into_iter()
    .collect()
}

/// The registry of the kernel, the embedded core package and the distribution set's module
/// packages (`core_modules::seed::distribution`: the compiled index, plus what serve loaded from
/// the platform registry at startup, kn-dev spec p4/07 C28, D7), checked (package checks 1 to 7
/// and 9, and spec p2/08's P10 to P15). Every problem is listed. Patterns check under the build-time backtrack limit; `serve`
/// uses [`registry_with`] and the live setting. Built once per process and distribution set, then
/// cloned.
pub fn registry() -> Result<SystemCollectionRegistry, Vec<String>> {
    static COMPILED: OnceLock<Result<SystemCollectionRegistry, Vec<String>>> = OnceLock::new();
    static LOADED: OnceLock<Result<SystemCollectionRegistry, Vec<String>>> = OnceLock::new();
    let slot = if core_modules::seed::loaded() {
        &LOADED
    } else {
        &COMPILED
    };
    slot.get_or_init(|| registry_with(DEFAULT_REGEX_BACKTRACK_LIMIT))
        .clone()
}

/// [`registry`] with patterns checked under `backtrack_limit`, read at every check
/// (`metadata.validation.regex-backtrack-limit`, spec p1/04).
pub fn registry_with(backtrack_limit: impl Into<Live<usize>>) -> Result<SystemCollectionRegistry, Vec<String>> {
    registry_of(core_modules::seed::metadata_packages()?, backtrack_limit)
}

/// The registry of the kernel, the embedded core package and `modules` (the module packages, in
/// apply order): what a seeder checks a module's platform content against (kn-dev spec p4/07
/// C27). The embedded core package is parsed once per process, and the checks run once per limit
/// and package graph they read: their answer depends on nothing else.
pub fn registry_of(
    modules: Vec<Package>,
    backtrack_limit: impl Into<Live<usize>>,
) -> Result<SystemCollectionRegistry, Vec<String>> {
    static CORE: OnceLock<Result<Package, Vec<String>>> = OnceLock::new();
    let package = CORE.get_or_init(core_model::package::core).clone()?;
    let backtrack_limit = backtrack_limit.into();
    let limit = backtrack_limit.get();
    let registry = SystemCollectionRegistry::build_with_modules(
        package,
        modules,
        platform_resources(),
        &reserved_segments(),
        backtrack_limit,
    )?;
    static CHECKED: Mutex<BTreeMap<(usize, String), Vec<String>>> = Mutex::new(BTreeMap::new());
    let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    let problems = checked
        .entry((limit, registry.package().hash.clone()))
        .or_insert_with(|| problems(&registry))
        .clone();
    drop(checked);
    if problems.is_empty() {
        Ok(registry)
    } else {
        Err(problems)
    }
}

/// The checks of [`registry_with`] beyond the build's own.
fn problems(registry: &SystemCollectionRegistry) -> Vec<String> {
    let mut problems = core_metadata::checks::package_problems(registry);
    problems.extend(core_metadata::checks::config_type_problems(registry));
    problems.extend(core_metadata::message_templates::locale_problems(registry));
    let template_limit = registry
        .get(core_metadata::message_templates::COLLECTION)
        .and_then(|collection| collection.field("key"))
        .map_or(DEFAULT_REGEX_BACKTRACK_LIMIT, |field| field.backtrack_limit());
    let packaged_keys = core_metadata::message_templates::packaged_keys(registry);
    if let Some(file) = registry
        .package()
        .records_of(core_metadata::message_templates::COLLECTION)
    {
        for record in &file.records {
            for error in core_metadata::message_templates::errors(
                record,
                &packaged_keys,
                &core_metadata::message_templates::packaged_secrets(
                    registry,
                    record
                        .get("key")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default(),
                ),
                template_limit,
            ) {
                problems.push(format!("message-templates package: {}", error.message));
            }
        }
    }
    problems
}

/// Every hook binding of the core, in registration order: slice p1/08's permission hook of
/// every collection (`readPermission` / `writePermission`, C34), slice p1/03's guards, then
/// spec p2/08's reference delete guard of every config type (G2, G3: before any guard that asks
/// for confirmation), slice p1/04's settings defaults and validators (C32), which read
/// `settings`, then slice p1/06's `users` grant-holder stage (it reads `grants`) and `users`
/// rules, then slice p2/04's profile and grant hooks, then slice p1/07's collection and field
/// rules (they read `metadata.ddl.lock-timeout-ms` and the route segments), and last spec
/// p2/08's reference validator of every config type (G1, K1, G4, G5), which reads setting
/// definitions as the platform rows `setting-values.key` names.
pub fn bind(
    builder: HooksBuilder,
    registry: &SystemCollectionRegistry,
    settings: &Settings,
    grants: &Grants,
) -> HooksBuilder {
    bind_authorization(builder, registry, settings, grants, None, None, None, None, None)
}

#[allow(clippy::too_many_arguments)] // the process's parts, each used by one binding
fn bind_authorization(
    builder: HooksBuilder,
    registry: &SystemCollectionRegistry,
    settings: &Settings,
    grants: &Grants,
    authorization: Option<&Arc<core_authz::runtime::TenantAuthorization>>,
    platform: Option<Arc<dyn core_authz::views::PlatformModuleRoutes>>,
    domains: Option<&crate::domains::Domains>,
    sources: Option<Arc<dyn core_documents::forms::hook::Sources>>,
    scripts: Option<Arc<crate::scripts::FlowScripts>>,
) -> HooksBuilder {
    let references = ReferenceGuard::new(Arc::new(core_settings::definitions::DefinitionRows::new(
        settings.clone(),
    )));
    let builder = builder.access_every(
        core_authz::records::COLLECTION_PERMISSION,
        match authorization {
            Some(authorization) => Arc::new(core_authz::records::CedarPermission(
                authorization.clone(),
                settings.clone(),
            )),
            None => Arc::new(core_authz::CollectionPermission),
        },
    );
    // Kn-dev spec p10/06 R4: a kind's collections and fields, its unique key and its references.
    let builder = crate::calculations::kinds::bind(builder);
    // Kn-dev spec p10/06 R5: an output collection's rows change only through a calculation run.
    let builder = builder.access_every(
        crate::calculations::derived::NAME,
        Arc::new(crate::calculations::derived::OutputGuard),
    );
    // Spec p2/31 R49: these read the gate's evidence, as the Cedar hook does.
    let builder = match authorization {
        Some(_) => core_authz::hooks::bind(builder, registry, settings),
        None => builder,
    };
    // Kn-dev spec p9/07: a node admin's refusals (R3, R4, R6, R11, R12, R15, R19) answer before
    // every other check of users, nodes and assignments.
    let builder = core_authz::node_admin::bind(builder);
    // Spec p2/05: a packaged field type's read-only refusal answers before a reference guard's
    // `409 IN_USE`.
    let builder = core_metadata::field_types::FieldTypeRules::bind_delete_guard(SystemDefinitionGuard::bind(builder));
    let builder = references.bind_delete_guards(builder, registry);
    let builder = core_settings::hooks::bind(builder, settings);
    let builder = core_authz::runtime::public_media::bind(builder, authorization);
    // Kn-dev spec p4/07 C28: the distribution set's ids, the modules core serves content for.
    let modules = crate::distribution_module_ids();
    // Kn-dev spec p3/12 C13: a flow.launch's author limit answers before the view's checks.
    let builder = core_authz::author::flow_launch_hooks(builder);
    // Kn-dev spec p4/16: a view's `module-route` source may name a platform module's route.
    let platform = platform.or_else(|| authorization.and_then(|a| a.platform_module_routes().cloned()));
    let builder = core_authz::views::hooks(builder, &modules, platform);
    let builder = core_authz::slots::hooks(builder);
    let builder = core_authz::routes::hooks(builder);
    let builder = core_authz::author::hooks(builder);
    let builder = core_authz::users::bind(builder, grants);
    // Kn-dev spec p4/13 C3: the provider stamp of `user-entitlements`, the one-writer rule's row side.
    let builder = core_modules::entitlements::bind(builder);
    let builder = core_identity_data::users::bind(builder);
    let builder = core_authz::profiles::bind(builder);
    let builder = core_metadata::message_templates::Rules::bind(builder);
    // Kn-dev spec p6/12 C6, C9: the template and asset save checks, and the field delete guard.
    let builder = core_documents::templates::Rules::bind(builder, settings);
    // Kn-dev spec p6/17 R2: the form template's save check, its source read in the sandbox.
    let sources = sources.unwrap_or_else(|| Arc::new(crate::form_documents::render::Unrendered));
    let builder = core_documents::forms::hook::Rules::bind(builder, settings, sources.clone());
    // Kn-dev spec p6/18 R16, R17: the save of a form's layout draws it and keeps the drawing.
    let builder = crate::form_documents::layouts::bind(builder, settings, sources);
    // Kn-dev spec p6/12 C28: a record's and a collection's documents go with them.
    let builder = crate::documents::cascade::bind(builder, settings);
    let builder = core_metadata::definitions::bind(
        builder,
        core_metadata::definitions::Config {
            lock_timeout: crate::settings::ddl_lock_timeout(settings),
            settings: settings.clone(),
            reserved_segments: reserved_segments().into_iter().collect(),
        },
    );
    let builder = core_metadata::formulas::bind(builder, settings);
    let builder = core_metadata::rules::bind(builder, settings);
    let builder = core_metadata::seal::bind(builder, settings);
    let builder = core_metadata::erasure::hooks::bind(builder, settings);
    let builder = core_metadata::currencies::bind(builder);
    let builder = core_metadata::money::bind(builder);
    let builder = core_metadata::lifecycles::bind(builder, settings);
    // Kn-dev spec p10/05 R33: a decision table is saved with its tests passing.
    let builder = core_metadata::decisions::bind(builder, settings);
    // Kn-dev spec p10/07 R2, R5-R7: the snapshot specs' save rules and audit.
    let builder = core_metadata::snapshots::hooks::bind(builder, settings);
    // Kn-dev spec p10/05 R12: a table, field or decision a formula names cannot be deleted.
    let builder = core_metadata::lookup_refs::bind(builder);
    // Kn-dev spec p8/13: the `fields` condition checks and write stage 8a′.
    let builder = core_metadata::conditions::bind(builder, settings);
    // Kn-dev spec p8/16: the `fields` derivation checks and write stage 6c.
    let builder = core_metadata::derive::bind(builder, settings);
    let builder = core_metadata::related::bind(builder);
    // Kn-dev spec p8/14 R16–R18, R21, R22: a field's `display`.
    let builder = core_metadata::value_display::bind(builder, settings);
    // Kn-dev spec p4/13 C5: the write checks of `member-quotas`.
    let builder = core_metadata::quota::member::bind(builder, settings);
    // Kn-dev spec p9/11 R1, R10, R34: node quotas' checks and the quotas' counters.
    let builder =
        core_metadata::quota::node::rules::bind(builder, settings, crate::settings::ddl_lock_timeout(settings));
    let builder = core_metadata::rollups::bind(builder, crate::settings::ddl_lock_timeout(settings));
    let builder = core_metadata::auto_number::bind(builder);
    let builder = core_metadata::menus::Rules::bind(builder, settings);
    // Kn-dev spec p8/27 R28: the inbox takes no create and changes only readAt and archivedAt.
    let builder = core_metadata::inbox::Rules::bind(builder);
    // Kn-dev spec p3/12 C10: a count's collection and fields under the author's read scope.
    let builder = match authorization {
        Some(authorization) => core_authz::menu_counts::MenuCounts::bind(builder, authorization),
        None => builder,
    };
    // Kn-dev spec p10/05 R11: a lookup's table and result field are ones its author can read.
    let builder = match authorization {
        Some(authorization) => core_authz::lookup_reads::LookupReads::bind(builder, authorization),
        None => builder,
    };
    let builder = core_metadata::theme::Rules::bind(builder);
    // Kn-dev spec p2/42 C1: the shape and level order of `ui-hierarchies`.
    let builder = core_metadata::hierarchies::Rules::bind(builder);
    // Kn-dev spec p8/23 R12-R14: a record action's config, its tokens and its `visibleWhen`.
    let builder = core_metadata::record_actions::Rules::bind(builder, settings);
    // Kn-dev spec p8/33 R1, R6: a view template's shape and name.
    let builder = core_metadata::view_templates::Rules::bind(builder);
    // Kn-dev spec p8/25 R2-R9, R12, R15: the field rules of record entries.
    let builder = core_metadata::record_entry_rules::Rules::bind(builder, settings);
    // Kn-dev spec p10/11: the definition sets' and items' seal, publish and item rules.
    let builder = core_metadata::defined_sets::Rules::bind(builder).effect(
        core_metadata::defined_sets::SETS,
        "defined-revalidate-on-publish",
        std::sync::Arc::new(crate::defined_fields::revalidate::OnPublish),
    );
    // Kn-dev spec p9/01: the org tree's lock, root, checks, closure and audit, and its types.
    let builder = core_org_tree::bind(
        builder,
        &core_org_tree::OrgTree::new(settings.clone(), crate::settings::org_tree_lock_timeout(settings)),
    );
    // Kn-dev spec p9/10: the domains' input, host, add and event hooks, and R7's node guard.
    let builder = match domains {
        Some(domains) => crate::domains::hooks::bind(builder, domains),
        None => crate::domains::hooks::bind(builder, &crate::domains::Domains::detached(settings.clone())),
    };
    // Kn-dev spec p9/09: the email domains' input, shape, add, method and event hooks, R7's node
    // guard, R23's method guard and R33's decommission.
    let builder = match domains {
        Some(domains) => crate::email_domains::hooks::bind(builder, domains),
        None => crate::email_domains::hooks::bind(builder, &crate::domains::Domains::detached(settings.clone())),
    };
    // Kn-dev spec p5/02: the shape, served values, provider and duplicate rules of `auth-methods`.
    let builder = core_metadata::auth_methods::Rules::bind(builder);
    // Kn-dev spec p5/06: the rules of `oidc-providers`, then the discovery a create or an issuer
    // change enqueues in the write's transaction.
    let builder = core_metadata::oidc_providers::Rules::bind(builder);
    let builder = crate::federation::bind(builder, core_jobs::engine::queue());
    // Kn-dev spec p6/09: a bulk job's create stamp, cancel and start (C1, C5, C6, C10).
    let builder = crate::bulk_jobs::bind(builder, settings, core_jobs::engine::queue());
    // Kn-dev spec p5/08: the shape and combinations of `connected-apps`, its `clientId`, then the
    // grants (C13), the app principal's lifecycle (C14) and the prune of a deleted row's grants.
    let builder = core_identity_data::connected_apps::bind(builder);
    let builder = core_modules::connected_apps::bind(builder);
    let builder = core_authz::list_views::Rules::bind(builder, settings);
    // Kn-dev spec p8/09 R2–R5: a metric's format default and write check.
    let builder = core_authz::metrics::Rules::bind(builder, settings);
    // Kn-dev spec p11/02: a report's name, a folder's place, a share's owner and grantee.
    let builder = crate::reports::rules::Rules::bind(builder, settings);
    let builder = core_metadata::flows::Rules::bind(builder, settings);
    // Kn-dev spec p6/10: approved hosts, then APIs and the flow tools derived from their
    // operations, and the audit of a host's approval and removal (C17).
    let builder = core_metadata::egress_hosts::Rules::bind(builder, settings);
    // Kn-dev spec p10/17: the declaration's rules and apply, and the guards of the fields, collections
    // and nodes it names.
    let builder = core_analytics::rules::bind(builder, settings, crate::settings::ddl_lock_timeout(settings));
    // Kn-dev spec p10/19 R10, R11: a record write under a touch profile or place is a touch event.
    let builder = core_metadata::touch::Touch::bind(builder, settings);
    let builder = core_metadata::apis::Rules::bind(builder, settings);
    let builder = core_metadata::llm::Rules::bind(builder, settings);
    // Kn-dev spec p10/16 R1, R2: the connector rules.
    let builder = core_metadata::connectors::Rules::bind(builder, settings, Arc::new(crate::vault::store::Credentials));
    // Spec p3/06 C12: the record tools' literal names, after the definition rules.
    let builder = crate::record_tools::literals::Literals::bind(builder, settings);
    // Kn-dev spec p8/42 R20: a flow's scripts compile, after the definition rules.
    let builder = scripts
        .unwrap_or_else(|| crate::scripts::FlowScripts::alone(settings.clone()))
        .bind(builder);
    let builder = core_metadata::ui_messages::Rules::bind(builder);
    let builder = core_jobs::hooks::bind(builder, settings, core_jobs::engine::queue());
    // Kn-dev spec p10/20: calendar rules, the rescan after a calendar edit, the jobs' calendar.
    let builder = core_calendars::hooks::bind(builder, settings, core_jobs::engine::queue());
    // Spec p3/03: launch, retry and cancel of flow runs; a flow's delete guard; `flow.run` jobs.
    let builder = core_flow_runs::hooks::bind(builder, settings, core_jobs::engine::queue());
    // Kn-dev spec p10/16 R26: a cancelled run cancels the connector requests its tasks await.
    let builder = builder.effect(
        core_flow_runs::FLOW_RUNS,
        crate::connectors::run_cancel::NAME,
        std::sync::Arc::new(crate::connectors::run_cancel::CancelAwaited),
    );
    // Spec p3/06 C17 (c): a row that runs as another user needs the writer to hold their rights;
    // spec p3/03 C13: so does a retry of another user's run.
    let builder = match authorization {
        Some(authorization) => {
            // Kn-dev spec p6/17 R23: a form's writes run as its `runAs`.
            let collections = [
                core_metadata::flows::FLOWS,
                core_jobs::catalog::SCHEDULED_JOBS,
                core_documents::forms::FORM_TEMPLATES,
            ];
            let builder = core_authz::run_as::RunAsCovered::bind(builder, authorization, &collections);
            let builder = core_authz::run_as::RetryCovered::bind(builder, authorization);
            // Kn-dev spec p5/01 C12: a delegated request saves flows and schedules inactive.
            let builder = core_authz::delegated::DelegatedDraft::bind(builder, core_authz::delegated::DRAFT_TYPES);
            // Spec p3/09 C3, D3: an event flow's writer holds its entry's readPermission.
            let builder = core_authz::trigger_permission::TriggerPermission::bind(builder, authorization);
            // Kn-dev spec p5/02 C14: identity copy and sign-in method labels need MANAGE_USERS.
            core_authz::identity_copy::IdentityCopy::bind(builder, authorization)
        }
        None => builder,
    };
    // Spec p3/05: the vault's hooks on `credentials`, after the permission and consent hooks.
    let builder = crate::vault::bind(builder, settings);
    // Spec p3/14 C3, C4: a webhook flow's secret, and the secret's own writes.
    let builder = crate::vault::webhook::bind(builder, authorization);
    // Kn-dev spec p3/11: submit, decide, recall and cancel, the process checks and the pins'
    // guards. The process check goes before the reference validator.
    let builder = match authorization {
        Some(authorization) => {
            let authority = core_authz::approvals::Authority::new(authorization.clone());
            let calculations = std::sync::Arc::new(crate::calculations::approvals::Stages(settings.clone()));
            core_approvals::bind(
                builder,
                &core_approvals::Approvals::with_calculations(authority, settings.clone(), calculations),
            )
        }
        None => builder,
    };
    // Kn-dev spec p8/14 R4: every icon member names an icon of the set.
    let builder = core_metadata::icons::IconCheck::new().bind_validators(builder, registry);
    references.bind_validators(builder, registry)
}

/// The core's hooks over `registry`: refused when a binding names neither a collection nor a
/// declared platform resource (C21).
pub fn hooks(registry: &SystemCollectionRegistry, settings: &Settings, grants: &Grants) -> Result<Hooks, Vec<String>> {
    bind(Hooks::builder(), registry, settings, grants).build(&|name| is_bindable(registry, name))
}

/// [`hooks`], with the routes platform modules serve for the view checks (kn-dev spec p4/16): what
/// a write outside the API (`kn migrate`'s view rewrite) uses, so a view's `module-route` source
/// on a platform module resolves as it does on a tenant admin's write.
pub fn hooks_with_platform_module_routes(
    registry: &SystemCollectionRegistry,
    settings: &Settings,
    grants: &Grants,
    platform: Arc<dyn core_authz::views::PlatformModuleRoutes>,
) -> Result<Hooks, Vec<String>> {
    bind_authorization(
        Hooks::builder(),
        registry,
        settings,
        grants,
        None,
        Some(platform),
        None,
        None,
        None,
    )
    .build(&|name| is_bindable(registry, name))
}

/// Production hooks require the lifecycle-owned Cedar bundle for every ordinary user write.
/// `domains` is the serving process's domains state (kn-dev spec p9/10), whose hooks reach
/// `custom_host`; without it a held host's move or release is refused. `sources` is the sandboxed
/// renderer (kn-dev spec p6/17 R2); without it a form template's save answers that it is busy.
/// `scripts` is where the process compiles flow scripts (kn-dev spec p8/42); without it a sandbox
/// of their own starts with the first one.
#[allow(clippy::too_many_arguments)] // the process's parts, each used by one binding
pub fn hooks_with_authorization(
    registry: &SystemCollectionRegistry,
    settings: &Settings,
    grants: &Grants,
    authorization: &Arc<core_authz::runtime::TenantAuthorization>,
    extensions: Option<Arc<dyn core_metadata::extensions::Extensions>>,
    domains: Option<&crate::domains::Domains>,
    sources: Option<Arc<dyn core_documents::forms::hook::Sources>>,
    scripts: Option<Arc<crate::scripts::FlowScripts>>,
) -> Result<Hooks, Vec<String>> {
    let builder = bind_authorization(
        Hooks::builder(),
        registry,
        settings,
        grants,
        Some(authorization),
        None,
        domains,
        sources,
        scripts,
    );
    // Kn-dev spec p4/11: the module-binding runtime, bound to every user collection that has
    // bindings (stages 6b and 8, and before a delete).
    let builder = match extensions {
        Some(runtime) => builder.extensions(runtime),
        None => builder,
    };
    builder.build(&|name| is_bindable(registry, name))
}

/// What an operator command writes through (`ui reset`, the tenant migration of kn-dev spec p7).
pub struct Operator {
    /// Core's pipeline and hooks, over settings read from the database.
    pub pipeline: core_metadata::Pipeline,
    /// The tenant provisioner on the same pipeline.
    pub provisioner: core_tenancy::Provisioner,
    /// The outbox the command's transactions commit into.
    pub emitter: core_outbox::Emitter,
}

/// Builds [`Operator`] on `db`.
///
/// # Errors
/// A database or wiring failure.
pub async fn operator(db: &kn_db::Db) -> Result<Operator, kn_service::BoxError> {
    let registry = Arc::new(registry().map_err(|problems| problems.join("; "))?);
    let tenants = core_tenancy::TenantRegistry::new(db.clone());
    let settings = crate::settings::over(db, &tenants);
    settings.load().await?;
    let outbox = kn_outbox::Outbox::connect(db).await?;
    let audit = crate::audit::outbox();
    audit.load(db).await?;
    let emitter = core_outbox::Emitter::new(outbox, || None).with_audit(crate::audit::queue(audit));
    let grants = core_authz::grant::Grants::new(db.clone(), tenants, emitter.clone());
    let hooks = hooks(&registry, &settings, &grants).map_err(|problems| problems.join("; "))?;
    let pipeline = core_metadata::Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
    let provisioner = core_tenancy::Provisioner::new(
        pipeline.clone(),
        core_metadata::loader::Loader::new(registry, emitter.clone()),
        settings,
        Arc::new(crate::tenancy::CoreSegments::new(None)),
    );
    Ok(Operator {
        pipeline,
        provisioner,
        emitter,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use core_metadata::error::{FieldError, WriteError};
    use core_metadata::hooks::{HookContext, StoredRead, Trigger, ValidatorHook};
    use core_metadata::store::{Record, Tx};
    use core_model::{Collection, FieldSpec};
    use futures::future::BoxFuture;

    use super::*;

    struct Nothing;

    /// Settings with the embedded definitions and nothing loaded.
    fn settings() -> Settings {
        let source = kn_settings::testing::StaticLayers::new(kn_settings::Layers::default());
        Settings::new(Arc::new(source), core_settings::definitions::fallback_registry())
    }

    impl ValidatorHook for Nothing {
        fn validate<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _before: Option<&'a Record>,
            _after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
            // A test hook: it reads nothing.
            Vec::new()
        }
    }

    /// Kn-dev spec p9/02 R7: `org-assignments` sets a profile as `users` does, so it takes the
    /// users write permission and read permission, and the agent tier `{read: true, write:
    /// plan}`, as `users`.
    #[test]
    fn agent_tiers_match_the_write_permission() {
        let registry = registry().unwrap();
        let users = &registry.get("users").unwrap().spec;
        let assignments = &registry.get(core_org_tree::assignments::ASSIGNMENTS).unwrap().spec;
        let sorted = |list: &Option<Vec<String>>| {
            let mut list = list.clone().unwrap_or_default();
            list.sort();
            list
        };
        assert_eq!(sorted(&assignments.write_permission), sorted(&users.write_permission));
        assert_eq!(sorted(&assignments.read_permission), sorted(&users.read_permission));
        let tier = |spec: &core_model::CollectionSpec| spec.agent.as_ref().map(|a| (a.read, a.write));
        assert_eq!(tier(assignments), tier(users));
        assert_eq!(tier(assignments), Some((true, core_model::spec::AgentWrite::Plan)));
    }

    /// Kn-dev spec p10/01 R31 (CLAUDE.md rule 3): a lifecycle belongs to its collection's
    /// definition, which a pod reloads only in the `ConfigChanged` handler of the definition
    /// registry; the lifecycle module holds no registry of its own and never writes one.
    #[test]
    fn lifecycle_registry_mutates_only_in_config_changed() {
        let handler = include_str!("../../core-storage/src/registry.rs");
        assert!(
            handler.contains("Some(LIFECYCLES)"),
            "a lifecycle change reloads the definition"
        );
        let module = include_str!("../../core-metadata/src/lifecycles.rs");
        let code = module.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            "registry.insert",
            "registry.set",
            "registry.replace",
            "UserCollections",
            "OnceLock",
            "static mut",
        ] {
            assert!(
                !code.contains(forbidden),
                "lifecycles.rs must not hold or mutate a registry: {forbidden}"
            );
        }
    }

    #[test]
    fn reserved_names_come_from_the_contract_list() {
        let reserved = reserved_segments();
        let contract = kn_routes::ApiPrefixes::contract();
        assert!(!contract.0.is_empty());
        for segment in contract.0.keys() {
            assert!(reserved.contains(segment), "{segment} must be reserved");
        }
        assert_eq!(
            core_api::routes::contract_prefixes(),
            contract.0.keys().cloned().collect()
        );
    }

    /// Spec p1/07 R6, C14: a collection may not take the first segment of a core `/api/` route
    /// that is not a collection route; the reserved names are read from the router.
    #[test]
    fn reserved_names_come_from_the_router() {
        let reserved = reserved_segments();
        let registry = registry().unwrap();
        let mut tenant_routes = 0;
        for route in crate::routes::route_table() {
            if let Some(rest) = route.path.strip_prefix("/{slug}/api/") {
                tenant_routes += 1;
                let segment = rest.split('/').next().unwrap_or_default();
                assert!(
                    segment.starts_with('{')
                        || reserved.iter().any(|r| r == segment)
                        || registry.get(segment).is_some(),
                    "{} is neither reserved nor a collection's route",
                    route.path
                );
            }
        }
        assert!(tenant_routes > 0, "the table has tenant routes");
        assert!(reserved.iter().any(|s| s == "admin"), "{reserved:?}");
        assert!(
            !reserved.iter().any(|s| s == "collections"),
            "a collection's own routes reserve nothing more"
        );
        assert!(
            reserved.iter().all(|s| !s.is_empty() && !s.starts_with('{')),
            "{reserved:?}"
        );
        // Spec p1/08 finding 22: the registry's prefixes of other targets join the union.
        for prefix in crate::edge::module_api_prefixes() {
            assert!(reserved.contains(&prefix), "{prefix} is not reserved");
        }
    }

    /// The embedded core package passes every check the build can run (C10).
    #[test]
    fn core_registry_builds() {
        let registry = registry().unwrap();
        assert!(registry.get("profiles").is_some());
    }

    /// Every record a package seeds (core's and every system module's) validates against the
    /// schema its collection serves (spec p2/08 → Schema generation, p2/10 K1–K3): a seed that
    /// breaks its own contract, such as a `runState` using a `format` the definition-schema
    /// subset refuses (spec p1/04 Q11), fails here and not first in a client.
    #[test]
    fn every_seeded_record_validates_against_its_served_schema() {
        use core_metadata::schema::{self, json};
        let registry = registry().unwrap();
        let mut checked = 0;
        let mut problems = Vec::new();
        for package in registry.content_packages() {
            for file in &package.records {
                let collection = registry
                    .get(&file.collection)
                    .unwrap_or_else(|| panic!("{}: no collection {}", package.key(), file.collection));
                let served = if schema::is_config_type(collection) {
                    schema::config_type_schema(collection, core_metadata::provenance::CORE_PACKAGE)
                } else {
                    schema::collection_schema(collection, None)
                };
                let base = served["$id"].as_str().unwrap_or_default();
                let resources = json::Resources::new([&served]);
                for (i, record) in file.records.iter().enumerate() {
                    let record = serde_json::Value::Object(record.clone());
                    for failure in json::validate(&resources, base, &served, &record) {
                        problems.push(format!(
                            "{} {}[{i}] at {} ({})",
                            package.key(),
                            file.collection,
                            failure.path,
                            failure.keyword
                        ));
                    }
                    checked += 1;
                }
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
        assert!(checked > 100, "{checked}");
    }

    /// Kn-dev spec p6/12 C34: no service principal generates or deletes a document; a delegated
    /// caller may generate for its user but never delete; neither is a setup grade; members of
    /// every seeded staff profile but Minimum Access generate, and only System Administrator
    /// deletes.
    #[test]
    fn documents_permissions_are_not_service_grantable() {
        let core = core_model::package::core().unwrap();
        let permissions = &core.records_of("permissions").unwrap().records;
        for (name, delegation) in [
            ("GENERATE_DOCUMENTS", true),
            ("DELETE_DOCUMENTS", false),
            // Kn-dev spec p6/17 R8.
            ("START_FORM_DOCUMENTS", true),
        ] {
            let row = permissions
                .iter()
                .find(|row| row["name"] == serde_json::json!(name))
                .unwrap_or_else(|| panic!("{name} is not seeded"));
            assert_eq!(row["serviceGrantable"], serde_json::json!(false), "{name}");
            assert_eq!(row["delegationGrantable"], serde_json::json!(delegation), "{name}");
            assert_eq!(row["setupGrade"], serde_json::json!(false), "{name}");
        }
        let grants = &core.records_of("profile-system-permissions").unwrap().records;
        let holders = |name: &str| -> Vec<String> {
            let mut holders: Vec<String> = grants
                .iter()
                .filter(|row| row["permissionName"] == serde_json::json!(name))
                .map(|row| row["profileId"].as_str().unwrap().to_owned())
                .collect();
            holders.sort();
            holders
        };
        assert_eq!(
            holders("GENERATE_DOCUMENTS"),
            [
                "Contract Manager",
                "Marketing User",
                "Read Only",
                "Solution Manager",
                "Standard User",
                "System Administrator"
            ]
        );
        assert_eq!(holders("START_FORM_DOCUMENTS"), holders("GENERATE_DOCUMENTS"));
        assert_eq!(holders("DELETE_DOCUMENTS"), ["System Administrator"]);
    }

    /// Kn-dev spec p4/07 C27, C28: kn-notify registers its own version, so core's compiled seed
    /// holds no kn-notify module and no row owned by it, and core's own package holds
    /// `message-templates` (`moduleWrite: user`), whose packaged templates are kn-notify's.
    #[test]
    fn the_seed_names_no_kn_notify() {
        assert!(!core_modules::seed::index().contains(&"kn-notify"));
        let index: serde_json::Value = serde_json::from_slice(core_modules::seed::index_bytes()).unwrap();
        assert!(
            !index["modules"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("kn-notify"))
        );
        for (id, _, package) in core_modules::seed::files() {
            assert_ne!(*id, "kn-notify");
            let package = std::str::from_utf8(package).unwrap();
            assert!(
                !package.contains("module:kn-notify"),
                "{id} ships a row owned by kn-notify"
            );
        }
        let core = core_model::package::core().unwrap();
        for (path, text) in core_model::package::CORE_FILES {
            assert!(
                !text.contains("module:kn-notify"),
                "{path} has a row owned by kn-notify"
            );
        }
        let registry = registry().unwrap();
        let templates = registry.get(core_metadata::message_templates::COLLECTION).unwrap();
        assert_eq!(templates.spec.module_write, Some(core_model::ModuleWrite::User));
        assert!(
            core.collections
                .iter()
                .any(|c| c.name == core_metadata::message_templates::COLLECTION)
        );
        assert!(core.records_of(core_metadata::message_templates::COLLECTION).is_none());
    }

    /// C21: every binding, as startup registers it.
    #[tokio::test]
    async fn bindings() {
        let hooks = hooks(&registry().unwrap(), &settings(), &crate::testing::lazy_grants()).unwrap();
        insta::assert_snapshot!(hooks.bindings().join("\n"));
    }

    /// Spec p2/24 §1: every collection's declarations name real fields, and the spec's examples
    /// come out as it states them. The snapshot makes a change to any declaration a reviewed one.
    #[tokio::test]
    async fn every_bound_hook_declares_its_reads() {
        let registry = registry().unwrap();
        let hooks = hooks(&registry, &settings(), &crate::testing::lazy_grants()).unwrap();
        let mut lines = Vec::new();
        for collection in registry.collections() {
            for read in hooks.reads(collection) {
                let stored = registry
                    .get(&read.collection)
                    .unwrap_or_else(|| panic!("{}: no collection {}", collection.name(), read.collection));
                assert!(
                    stored.field(&read.field).is_some(),
                    "{}: no field {}.{}",
                    collection.name(),
                    read.collection,
                    read.field
                );
                let trigger = match &read.trigger {
                    Trigger::Field(field) => {
                        assert!(
                            collection.field(field).is_some(),
                            "{}: no field {field} to trigger on",
                            collection.name()
                        );
                        format!("write {field}")
                    }
                    other => format!("{other:?}"),
                };
                lines.push(format!(
                    "{} on {trigger}: {}.{}",
                    collection.name(),
                    read.collection,
                    read.field
                ));
            }
        }
        let users = hooks.reads(registry.get("users").unwrap());
        let reads = |trigger: Trigger, field: &str| users.contains(&StoredRead::new(trigger, "users", field));
        assert!(reads(Trigger::Field("username".into()), "email"), "USERNAME_TAKEN");
        for field in ["status", "userType"] {
            assert!(reads(Trigger::AnyUpdate, field), "{field} closes updates");
            assert!(!reads(Trigger::AnyCreate, field), "{field} leaves creates open");
        }
        insta::assert_snapshot!(lines.join("\n"));
    }

    /// C21: a name that is neither a collection nor a platform resource refuses startup.
    #[tokio::test]
    async fn startup_refuses_unknown_binding() {
        let registry = registry().unwrap();
        let problems = match bind(Hooks::builder(), &registry, &settings(), &crate::testing::lazy_grants())
            .validator("groups", "typo", Arc::new(Nothing))
            .build(&|name| is_bindable(&registry, name))
        {
            Ok(_) => panic!("an unknown binding was accepted"),
            Err(problems) => problems,
        };
        assert_eq!(
            problems,
            ["hook bound to groups, which is neither a collection nor a platform resource"]
        );
    }

    /// C21: a declared platform resource is a valid binding name.
    #[tokio::test]
    async fn binding_accepts_declared_platform_resource() {
        let resource = PlatformResource {
            name: "test-tiers".into(),
            table: "test_tier".into(),
            natural_key: vec!["code".into()],
            fields: vec![FieldSpec::new("code", "STRING")],
            check: None,
            owner_field: None,
            lookups: Vec::new(),
        };
        let package = core_model::package::core().unwrap();
        let mut resources = platform_resources();
        resources.push(resource);
        let modules = core_modules::seed::metadata_packages().unwrap();
        let registry = SystemCollectionRegistry::build_with_modules(
            package,
            modules,
            resources,
            &[],
            DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        bind(Hooks::builder(), &registry, &settings(), &crate::testing::lazy_grants())
            .validator("test-tiers", "tiers", Arc::new(Nothing))
            .build(&|name| is_bindable(&registry, name))
            .unwrap();
    }

    /// Kn-dev spec p4/07 C28 (D7): distribution content comes from the registry. A module outside
    /// core's index that another seeder registered is read back (`distribution-modules-read`) with
    /// its two files and checked, joins the distribution set after the index, and every reader
    /// built from the set has its content: the system collection registry's content packages (the
    /// tenant graph), the credential types, and the edge routes; its
    /// platform content (a setting definition, its route) is in the platform tables. A process
    /// that loaded the index alone at start then waits for a restart (D7).
    #[sqlx::test(migrations = false)]
    async fn distribution_content_comes_from_the_registry(
        pool: sqlx::postgres::PgPoolOptions,
        connect: sqlx::postgres::PgConnectOptions,
    ) {
        let tdb = crate::testing::migrated(pool, connect).await;
        let db = tdb.db();
        let extra = crate::module_seed::tests::extra("1.0.0");
        let mut items = Vec::new();
        crate::module_seed::seed(&db, &["kn-extra"], std::slice::from_ref(&extra), &mut items)
            .await
            .unwrap();

        let mut tx = db
            .begin_platform_read(core_modules::seed::DISTRIBUTION_READ)
            .await
            .unwrap();
        let read = core_modules::seed::read_distribution(&mut tx).await.unwrap();
        let definition: Option<String> =
            sqlx::query_scalar("SELECT key FROM setting_definition WHERE key = 'extra.greeting'")
                .fetch_optional(tx.conn())
                .await
                .unwrap();
        let route: Option<String> = sqlx::query_scalar("SELECT owner FROM edge_route WHERE route_id = 'extra.api'")
            .fetch_optional(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(definition.as_deref(), Some("extra.greeting"));
        assert_eq!(route.as_deref(), Some("kn-extra"));
        let compiled = core_modules::seed::modules().unwrap();
        let mut expected = core_modules::seed::keys(compiled);
        expected.push("kn-extra@1.0.0".to_owned());
        let mut keys = core_modules::seed::keys(&read);
        keys.sort();
        let mut sorted = expected.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        let read_extra = read.iter().find(|m| m.id == "kn-extra").unwrap();
        assert_eq!(read_extra.files, extra.files);

        let set = core_modules::seed::distribution_of(compiled, &read);
        assert_eq!(core_modules::seed::keys(&set), expected);
        let registry = registry_of(
            set.iter().map(|m| m.metadata().clone()).collect(),
            DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        assert!(registry.content_packages().iter().any(|p| p.key() == "kn-extra"));
        assert!(
            !super::registry()
                .unwrap()
                .content_packages()
                .iter()
                .any(|p| p.key() == "kn-extra")
        );
        let types = crate::vault::types_of(&set).unwrap();
        assert!(types.get("extra-login").is_some());
        assert!(crate::vault::embedded_types().get("extra-login").is_none());
        // Kn-dev spec p4/07 C27: `smtp-login` is kn-notify's, which this registry holds no version of.
        assert!(types.get("smtp-login").is_none());
        let file = crate::edge::module_routes_file(read_extra).unwrap().unwrap();
        assert_eq!(file.owner, "kn-extra");

        let error = crate::module_seed::check_seed(&db, "kn migrate")
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("kn-extra@1.0.0") && error.contains("restart"), "{error}");
    }
    /// Kn-dev spec p10/07 R30: a capture reads its spec from the database in its own transaction
    /// and keeps no registry of specs, so no spec cache can be refreshed on one pod only.
    #[test]
    fn snapshot_spec_registry_mutates_only_in_config_changed() {
        for (name, text) in [
            ("data_snapshots.rs", include_str!("data_snapshots.rs")),
            ("data_snapshots/capture.rs", include_str!("data_snapshots/capture.rs")),
            ("data_snapshots/read.rs", include_str!("data_snapshots/read.rs")),
            ("data_snapshots/store.rs", include_str!("data_snapshots/store.rs")),
            (
                "data_snapshots/retention.rs",
                include_str!("data_snapshots/retention.rs"),
            ),
            (
                "core-metadata snapshots/hooks.rs",
                include_str!("../../core-metadata/src/snapshots/hooks.rs"),
            ),
        ] {
            for banned in ["OnceLock", "RwLock", "Mutex", "ArcSwap", "lazy_static", "thread_local"] {
                assert!(!text.contains(banned), "{name} holds shared state ({banned})");
            }
        }
    }
}
