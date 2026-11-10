//! Compiled system-module metadata and routes. Core owns their platform settings and generic
//! tenant config tables, even when a module has its own runtime schema/migrate (kn-notify).
//! Files are vendored from kn-protocol; the registry checks the combined tenant graph, the Core
//! loader preserves each package's tenant provenance, and [`LOAD_STEP`] applies platform content.
//! Phase 4's module manifests replace this explicitly compiled list.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_metadata::loader::{Loader, Report};
use core_model::package::{CORE_VERSION, EDGE_FILES};
use core_model::{Package, SystemCollectionRegistry};
use core_outbox::Emitter;
use kn_db::migrate::{Failures, Step};
use kn_outbox::Outbox;

/// Name of the `migrate` step that applies the system modules' platform content.
pub const LOAD_STEP: &str = "load-system-module-packages";

/// One system module's vendored package.
#[derive(Clone, Copy, Debug)]
pub struct SystemModule {
    /// The module id: its package key and its routes' owner.
    pub id: &'static str,
    /// Its metadata package files (path below the package root, contents), in apply order; empty
    /// when it ships no metadata package.
    pub package: &'static [(&'static str, &'static str)],
    /// Its `routes.json`, if it declares routes.
    pub routes: Option<&'static str>,
    /// Its `route-policies.cedar`, if it ships route policies.
    pub route_policies: Option<&'static str>,
}

/// Every vendored system module, in apply order. A test checks that the files are exactly the
/// contents of `metadata/system-modules/`.
pub const MODULES: [SystemModule; 4] = [
    SystemModule {
        id: "kn-edge",
        package: &[
            (
                "package.json",
                include_str!("../../../metadata/system-modules/kn-edge/package.json"),
            ),
            (
                "platform/setting-definitions.json",
                include_str!("../../../metadata/system-modules/kn-edge/platform/setting-definitions.json"),
            ),
        ],
        routes: Some(include_str!("../../../metadata/system-modules/kn-edge/routes.json")),
        route_policies: Some(include_str!(
            "../../../metadata/system-modules/kn-edge/route-policies.cedar"
        )),
    },
    SystemModule {
        id: "kn-identity",
        package: &[
            (
                "package.json",
                include_str!("../../../metadata/system-modules/kn-identity/package.json"),
            ),
            (
                "platform/setting-definitions.json",
                include_str!("../../../metadata/system-modules/kn-identity/platform/setting-definitions.json"),
            ),
        ],
        routes: Some(include_str!("../../../metadata/system-modules/kn-identity/routes.json")),
        route_policies: None,
    },
    SystemModule {
        id: "kn-notify",
        package: &[
            (
                "package.json",
                include_str!("../../../metadata/system-modules/kn-notify/package.json"),
            ),
            (
                "platform/setting-definitions.json",
                include_str!("../../../metadata/system-modules/kn-notify/platform/setting-definitions.json"),
            ),
            (
                "collections/message-templates.json",
                include_str!("../../../metadata/system-modules/kn-notify/collections/message-templates.json"),
            ),
            (
                "records/activity-sources.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/activity-sources.json"),
            ),
            (
                "records/credential-types.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/credential-types.json"),
            ),
            (
                "records/flow-tools.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/flow-tools.json"),
            ),
            (
                "records/job-types.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/job-types.json"),
            ),
            (
                "records/message-templates.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/message-templates.json"),
            ),
            (
                "records/permissions.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/permissions.json"),
            ),
            (
                "records/profile-system-permissions.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/profile-system-permissions.json"),
            ),
            (
                "records/scheduled-jobs.json",
                include_str!("../../../metadata/system-modules/kn-notify/records/scheduled-jobs.json"),
            ),
        ],
        routes: Some(include_str!("../../../metadata/system-modules/kn-notify/routes.json")),
        route_policies: None,
    },
    SystemModule {
        id: "kn-shell",
        package: &[(
            "package.json",
            include_str!("../../../metadata/system-modules/kn-shell/package.json"),
        )],
        routes: Some(include_str!("../../../metadata/system-modules/kn-shell/routes.json")),
        route_policies: None,
    },
];

impl SystemModule {
    /// Its metadata package, parsed (package check 1); `None` when it ships none. Its version is
    /// kn-core's: the vendored copy ships with this release.
    pub fn package(&self) -> Option<Result<Package, Vec<String>>> {
        (!self.package.is_empty()).then(|| {
            Package::parse(self.package, &[], CORE_VERSION).map_err(|problems| {
                problems
                    .into_iter()
                    .map(|p| format!("system module {}: {p}", self.id))
                    .collect()
            })
        })
    }

    /// Its files as `metadata/system-modules/` lists them: the package files, then the edge
    /// files it has.
    pub fn files(&self) -> Vec<String> {
        let mut files: Vec<String> = self.package.iter().map(|(p, _)| (*p).to_owned()).collect();
        let edge = [self.routes, self.route_policies];
        for (name, text) in EDGE_FILES.iter().zip(edge) {
            if text.is_some() {
                files.push((*name).to_owned());
            }
        }
        files
    }
}

/// The modules' metadata packages, each checked against `registry`'s declared platform resources
/// (checks 9 and 7, `core_metadata::checks::platform_package_problems`), and no setting namespace
/// owned twice (by core or by two modules). Every problem is listed.
pub fn packages(registry: &SystemCollectionRegistry) -> Result<Vec<Package>, Vec<String>> {
    packages_of(registry, &MODULES)
}

fn packages_of(registry: &SystemCollectionRegistry, modules: &[SystemModule]) -> Result<Vec<Package>, Vec<String>> {
    let mut problems = Vec::new();
    let mut packages = Vec::new();
    let mut owners: BTreeMap<String, String> = registry
        .package()
        .manifest
        .setting_namespaces
        .iter()
        .map(|n| (n.clone(), registry.package().key().to_owned()))
        .collect();
    for module in modules {
        let package = match module.package() {
            None => continue,
            Some(Ok(package)) => package,
            Some(Err(mut parse)) => {
                problems.append(&mut parse);
                continue;
            }
        };
        if package.key() != module.id {
            problems.push(format!(
                "system module {}: package.json names the package {}",
                module.id,
                package.key()
            ));
        }
        for problem in core_metadata::checks::platform_package_problems(registry, &package) {
            problems.push(format!("system module {}: {problem}", module.id));
        }
        for namespace in &package.manifest.setting_namespaces {
            if let Some(owner) = owners.insert(namespace.clone(), module.id.to_owned()) {
                problems.push(format!(
                    "system module {}: setting namespace {namespace} is already {owner}'s",
                    module.id
                ));
            }
        }
        packages.push(package);
    }
    if problems.is_empty() {
        Ok(packages)
    } else {
        Err(problems)
    }
}

/// The `migrate` step [`LOAD_STEP`] (spec p1/04 Q5): checks every module's package, then applies
/// each one's platform content (one `PlatformTx` per resource and package; create, update when
/// changed, mark `ORPHANED`, never adopt) with one platform `ConfigChanged` per changed row. Its
/// report goes to `out` as the loader's JSON lines (`"step": "load-system-module-packages"`).
/// After the core package's step: core's definitions and tiers are in place first.
pub fn load_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(LOAD_STEP, move |db| {
        let out = out.clone();
        Box::pin(async move {
            let registry = crate::wiring::registry().map_err(failures)?;
            let packages = packages(&registry).map_err(failures)?;
            let outbox = Outbox::connect(db)
                .await
                .map_err(|e| failures(vec![format!("outbox: {e}")]))?;
            let loader = Loader::new(Arc::new(registry), Emitter::new(outbox, || None));
            let mut report = Report::default();
            for package in &packages {
                loader
                    .apply_package_platform_content(db, package, &mut report.items)
                    .await
                    .map_err(|e| failures(vec![format!("system module {}: {e}", package.key())]))?;
            }
            for line in report.lines_of(LOAD_STEP) {
                out(&line);
            }
            let failed = report.failures();
            if failed.iter().next().is_some() {
                return Err(failed);
            }
            Ok(())
        })
    })
}

fn failures(problems: Vec<String>) -> Failures {
    let mut failures = Failures::new();
    for problem in problems {
        failures.push(problem);
    }
    failures
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;

    /// The vendored files are exactly the contents of `metadata/system-modules/`.
    #[test]
    fn modules_are_the_directory() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../metadata/system-modules");
        let mut on_disk = BTreeSet::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    on_disk.insert(path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let embedded: BTreeSet<String> = MODULES
            .iter()
            .flat_map(|m| m.files().into_iter().map(move |f| format!("{}/{f}", m.id)))
            .collect();
        assert_eq!(
            embedded, on_disk,
            "MODULES lists every file of metadata/system-modules/"
        );
        for module in MODULES {
            let edge = EDGE_FILES.iter().zip([module.routes, module.route_policies]);
            let files = module
                .package
                .iter()
                .copied()
                .chain(edge.filter_map(|(path, text)| Some((*path, text?))));
            for (path, text) in files {
                let on_disk = std::fs::read_to_string(root.join(module.id).join(path)).unwrap();
                assert_eq!(on_disk, text, "{}/{path}", module.id);
            }
        }
    }

    /// Spec p1/04 Q5: each module's package passes checks 9 and 7 against core's platform
    /// resources, owns its namespace (core does not), and its definitions are owned by
    /// `module:<id>` (kn-edge: `edge`; kn-identity: `identity`, spec p1/09a §9 item 2). kn-shell
    /// ships routes and no settings (spec p1/11: its knobs are core's `ui.*`).
    #[test]
    fn packages_pass_their_checks() {
        let registry = crate::wiring::registry().unwrap();
        let packages = packages(&registry).unwrap();
        let ids: Vec<&str> = packages.iter().map(Package::key).collect();
        assert_eq!(ids, ["kn-edge", "kn-identity", "kn-notify", "kn-shell"]);
        let mut altered = packages[2].clone();
        altered.hash.push('a');
        assert!(
            core_metadata::checks::platform_package_problems(&registry, &altered)
                .iter()
                .any(|problem| problem.contains("checked compiled registry package"))
        );
        assert!(packages[3].manifest.setting_namespaces.is_empty());
        assert!(core_settings::definitions::of_package(&packages[3]).is_empty());
        for (package, namespace) in packages.iter().zip(["edge", "identity", "notify"]) {
            assert_eq!(package.manifest.setting_namespaces, [namespace]);
            let definitions = core_settings::definitions::of_package(package);
            assert!(!definitions.is_empty());
            let owner = format!("module:{}", package.key());
            let prefix = format!("{namespace}.");
            assert!(
                definitions
                    .iter()
                    .all(|d| d.owner == owner && d.key.starts_with(&prefix))
            );
        }
    }

    /// A module that claims a namespace core or another module owns is refused, and so is a
    /// package whose id is not the module's.
    #[test]
    fn a_namespace_has_one_owner() {
        let registry = crate::wiring::registry().unwrap();
        assert!(
            !registry
                .package()
                .manifest
                .setting_namespaces
                .contains(&"edge".to_owned()),
            "core does not own edge"
        );
        const TAKES_EVENTS: SystemModule = SystemModule {
            id: "kn-test",
            package: &[(
                "package.json",
                r#"{"formatVersion": 1, "id": "kn-test", "settingNamespaces": ["events", "test"]}"#,
            )],
            routes: None,
            route_policies: None,
        };
        const TAKES_TEST: SystemModule = SystemModule {
            id: "kn-other",
            package: &[(
                "package.json",
                r#"{"formatVersion": 1, "id": "kn-another", "settingNamespaces": ["test"]}"#,
            )],
            routes: None,
            route_policies: None,
        };
        let problems = packages_of(&registry, &[TAKES_EVENTS, TAKES_TEST]).unwrap_err();
        assert_eq!(
            problems,
            [
                "system module kn-test: setting namespace events is already core's",
                "system module kn-other: package.json names the package kn-another",
                "system module kn-other: setting namespace test is already kn-test's",
            ]
        );
    }

    /// Every module default passes its own value check at the platform scope: the seeded
    /// `edge.response-headers` its `response-header-profiles`, the seeded `identity.clients` its
    /// `oidc-clients`, and the identity lifetimes their `at-most-inherited`.
    #[test]
    fn module_defaults_pass_their_checks() {
        let registry = crate::wiring::registry().unwrap();
        let packages = packages(&registry).unwrap();
        let definitions: Vec<kn_settings::Definition> = packages
            .iter()
            .flat_map(core_settings::definitions::of_package)
            .collect();
        let view = kn_settings::View::new(Arc::new(kn_settings::Registry::fallback(definitions.clone())), None);
        let limits = core_settings::value::Limits {
            max_bytes: 65_536,
            backtrack_limit: 1_000_000,
        };
        for key in [
            "edge.response-headers",
            "identity.clients",
            "identity.session.max-age-seconds",
            "identity.refresh.max-age-seconds",
        ] {
            let definition = definitions.iter().find(|d| d.key == key).unwrap();
            assert!(
                definition.schema.get("x-kn-check").is_some(),
                "{key} carries a value check"
            );
        }
        for definition in &definitions {
            let violations = core_settings::value::check(
                definition,
                &definition.default,
                kn_settings::Scope::Platform,
                &view,
                limits,
            );
            assert!(violations.is_empty(), "{}: {violations:?}", definition.key);
        }
    }
}
