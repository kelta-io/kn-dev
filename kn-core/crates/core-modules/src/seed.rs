//! The distribution's module seed (spec p4/01 C21, C22): `metadata/modules/`, vendored from
//! kn-protocol's `modules/` by `scripts/vendor-modules.sh` and embedded as data by the build.
//! Each module is its v2 manifest (`kn-module.json`, the `seed` source of C7) and its package
//! document (`kn-package.json`, the manifest's `package` pin). [`modules`] parses them once per
//! process: the one parsed seed that `migrate`'s `seed-module-registry`, the edge routes, the
//! system collection registry and serve's `module registry seed` task read.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use bytes::Bytes;
use core_model::{Package, SystemCollectionRegistry};
use serde_json::Value;

use crate::fetch::{File, Kind};
use crate::manifest::{self, Manifest, Source};
use crate::{package, sha256_hex};

include!(concat!(env!("OUT_DIR"), "/seed.rs"));

/// The seeded manifest's file name.
pub const MANIFEST_FILE: &str = "kn-module.json";
/// The seeded package document's file name: the manifest's `package.path`.
pub const PACKAGE_FILE: &str = "kn-package.json";
/// The edge's routes file of a package.
pub const ROUTES: &str = "routes.json";
/// The edge's route policies file of a package.
pub const ROUTE_POLICIES: &str = "route-policies.cedar";

/// One seeded module, checked.
#[derive(Clone, Debug)]
pub struct SeedModule {
    /// The module id (`index.json`'s entry and the manifest's `id`).
    pub id: &'static str,
    /// The checked manifest.
    pub manifest: Manifest,
    /// The checked package document.
    pub package: package::Checked,
    /// Its two files, as a fetch would answer them: the manifest, then the package.
    pub files: Vec<File>,
}

impl SeedModule {
    /// Its metadata package (every tree file but the edge's).
    pub fn metadata(&self) -> &Package {
        &self.package.package
    }

    /// Its `routes.json`, if it declares routes.
    pub fn routes(&self) -> Option<&str> {
        self.package.edge_file(ROUTES)
    }

    /// Its `route-policies.cedar`, if it ships route policies.
    pub fn route_policies(&self) -> Option<&str> {
        self.package.edge_file(ROUTE_POLICIES)
    }

    /// The version.
    pub fn version(&self) -> &str {
        &self.manifest.version
    }
}

/// The module ids of `index.json`, in apply order.
pub fn index() -> Vec<&'static str> {
    FILES.iter().map(|(id, _, _)| *id).collect()
}

/// `index.json`'s bytes.
pub fn index_bytes() -> &'static [u8] {
    INDEX
}

/// The embedded files: (id, `kn-module.json`, `kn-package.json`).
pub fn files() -> &'static [(&'static str, &'static [u8], &'static [u8])] {
    FILES
}

/// Checks one seeded module (C22): C7's rules for the `seed` source, the package pin, then the
/// package document (C8). Every problem names the module.
pub fn check(
    id: &'static str,
    manifest_bytes: &'static [u8],
    package_bytes: &'static [u8],
) -> Result<SeedModule, Vec<String>> {
    let at = |problem: String| format!("module {id}: {problem}");
    let manifest = manifest::check(manifest_bytes, Source::Seed).map_err(|problems| {
        problems
            .iter()
            .map(|p| at(format!("{} at {}: {}", p.code(), p.pointer(), p.detail())))
            .collect::<Vec<_>>()
    })?;
    let mut problems = Vec::new();
    if manifest.id != id {
        problems.push(at(format!("its manifest names the module {}", manifest.id)));
    }
    if manifest.package.path != PACKAGE_FILE {
        problems.push(at(format!("its package is not {PACKAGE_FILE}")));
    }
    if manifest.ui.is_some() || !manifest.wasm_components.is_empty() {
        problems.push(at(format!(
            "a seeded module carries only {MANIFEST_FILE} and {PACKAGE_FILE}"
        )));
    }
    let package_sha = sha256_hex(package_bytes);
    if package_sha != manifest.package.sha256 {
        problems.push(at(format!(
            "{PACKAGE_FILE} is {package_sha}, its manifest pins {}",
            manifest.package.sha256
        )));
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let checked = package::check(
        package_bytes,
        id,
        &manifest.version,
        manifest.tier,
        Source::Seed,
        usize::MAX,
    )
    .map_err(|problem| vec![at(format!("{PACKAGE_FILE}: {}", problem.detail()))])?;
    let files = vec![
        File {
            kind: Kind::Manifest,
            path: MANIFEST_FILE.to_owned(),
            sha256: sha256_hex(manifest_bytes),
            bytes: Bytes::from_static(manifest_bytes),
        },
        File {
            kind: Kind::Package,
            path: PACKAGE_FILE.to_owned(),
            sha256: package_sha,
            bytes: Bytes::from_static(package_bytes),
        },
    ];
    Ok(SeedModule {
        id,
        manifest,
        package: checked,
        files,
    })
}

/// Every seeded module, checked, in index order: parsed once per process. Every problem is listed.
pub fn modules() -> Result<&'static [SeedModule], Vec<String>> {
    static SEED: OnceLock<Result<Vec<SeedModule>, Vec<String>>> = OnceLock::new();
    SEED.get_or_init(|| {
        let mut problems = index_problems();
        let mut modules = Vec::new();
        for (id, manifest, package) in FILES {
            match check(id, manifest, package) {
                Ok(module) => modules.push(module),
                Err(mut more) => problems.append(&mut more),
            }
        }
        if problems.is_empty() {
            Ok(modules)
        } else {
            Err(problems)
        }
    })
    .as_ref()
    .map(Vec::as_slice)
    .map_err(Clone::clone)
}

fn index_problems() -> Vec<String> {
    let document: Option<Value> = serde_json::from_slice(INDEX).ok();
    let format = document
        .as_ref()
        .and_then(|i| i.get("formatVersion"))
        .and_then(Value::as_u64);
    let mut problems = Vec::new();
    if format != Some(1) {
        problems.push("metadata/modules/index.json: formatVersion is not 1".to_owned());
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in index() {
        if !seen.insert(id) {
            problems.push(format!("metadata/modules/index.json lists {id} twice"));
        }
    }
    problems
}

/// The seeded modules' metadata packages, each checked against `registry`'s declared platform
/// resources (checks 9 and 7, `core_metadata::checks::platform_package_problems`), and no setting
/// namespace owned twice (by core or by two modules). Every problem is listed.
pub fn packages(registry: &SystemCollectionRegistry) -> Result<Vec<Package>, Vec<String>> {
    packages_of(registry, modules()?)
}

/// [`packages`] of `modules`.
pub fn packages_of(registry: &SystemCollectionRegistry, modules: &[SeedModule]) -> Result<Vec<Package>, Vec<String>> {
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
        let package = module.metadata();
        for problem in core_metadata::checks::platform_package_problems(registry, package) {
            problems.push(format!("module {}: {problem}", module.id));
        }
        for namespace in &package.manifest.setting_namespaces {
            if let Some(owner) = owners.insert(namespace.clone(), module.id.to_owned()) {
                problems.push(format!(
                    "module {}: setting namespace {namespace} is already {owner}'s",
                    module.id
                ));
            }
        }
        packages.push(package.clone());
    }
    if problems.is_empty() {
        Ok(packages)
    } else {
        Err(problems)
    }
}

/// The seeded modules' metadata packages without the registry checks (the registry is built from
/// them).
pub fn metadata_packages() -> Result<Vec<Package>, Vec<String>> {
    Ok(modules()?.iter().map(|m| m.metadata().clone()).collect())
}

#[cfg(test)]
mod tests;
