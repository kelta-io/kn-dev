//! The distribution's module seed (spec p4/01 C21, C22): the ids of `metadata/modules/index.json`, read in
//! place from kn-protocol's `modules/` (the link `kn-core/modules`) and embedded as data by the build.
//! Each module is its v2 manifest (`kn-module.json`, the `seed` source of C7) and its package
//! document (`kn-package.json`, the manifest's `package` pin). [`modules`] parses them once per
//! process: the one parsed seed that `migrate`'s `seed-module-registry` writes and serve's
//! `module registry seed` task checks.
//!
//! **The distribution set** (kn-dev spec p4/07 C28, D7): what a process reads distribution content
//! from (the system collection registry's module packages, the edge's route files, the vault's
//! credential types, the reserved view prefixes). Serve reads the registry's non-withdrawn
//! distribution versions once at startup ([`read_distribution`], the labelled platform read
//! [`DISTRIBUTION_READ`]) and [`load`]s them: the compiled index, then every module another
//! seeder registered (kn-notify's own migrate). It is read at startup only (D7): a new
//! distribution version of a module outside the index reaches core when its replicas restart.
//! A process that never loads (migrate, the operator commands, tests) reads the compiled index.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use bytes::Bytes;
use core_model::{Package, SystemCollectionRegistry};
use kn_db::PlatformTx;
use serde_json::Value;

use crate::fetch::{File, Kind};
use crate::manifest::{self, Manifest, Source};
use crate::store::{Origin, PgBlobs, platform};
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
/// The label of serve's one platform read of the registry's distribution versions (kn-dev spec
/// p4/07 C28).
pub const DISTRIBUTION_READ: &str = "distribution-modules-read";

/// One seeded module, checked.
#[derive(Clone, Debug)]
pub struct SeedModule {
    /// The module id (`index.json`'s entry, or the seeder's, and the manifest's `id`).
    pub id: String,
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

/// The error code of a seeded version that may not hold its routes or its UI (kn-dev spec p5/17
/// C20): the seed's error, so the seeder's migrate step fails.
pub const ROUTE_NOT_ALLOWED: &str = "MODULE_ROUTE_NOT_ALLOWED";

/// Checks one seeded module (C22): C7's rules for the `seed` source, the package pin, then the
/// package document (C8). Every problem names the module. A seeder outside kn-core (kn-notify's
/// migrate, kn-dev spec p4/07 C27) checks its two embedded files here before it registers them.
pub fn check(id: &str, manifest_bytes: Bytes, package_bytes: Bytes) -> Result<SeedModule, Vec<String>> {
    check_with_files(id, manifest_bytes, package_bytes, &[])
}

/// Whether a seeded version may hold `module-routes.json` and a UI bundle (kn-dev spec p5/17 C20,
/// C22): its tier is `platform` and every capability it declares runs `native` (a version with
/// only routes counts). Its code is the platform's, deployed by the operator.
pub fn serves_every_tenant(manifest: &Manifest) -> bool {
    serves_every_tenant_document(&manifest.document)
}

/// [`serves_every_tenant`] of a stored manifest document (the registry's `manifest` column).
pub fn serves_every_tenant_document(document: &Value) -> bool {
    document.get("tier").and_then(Value::as_str) == Some(manifest::Tier::Platform.as_str())
        && manifest::all_native(document)
}

/// [`serves_every_tenant`] of a registry row: a non-withdrawn distribution version too.
pub fn version_serves_every_tenant(version: &crate::store::Version) -> bool {
    version.origin == Origin::Distribution
        && !version.withdrawn
        && version.manifest.as_ref().is_some_and(serves_every_tenant_document)
}

/// Whether a seeded version is a **tenant-tier native** version (kn-dev spec p5/14 C1): its tier
/// is `tenant` and every capability it declares runs `native` (a version with only routes
/// counts). A tenant installs it like a registry version; its code is the platform's.
pub fn installs_natively(manifest: &Manifest) -> bool {
    installs_natively_document(&manifest.document)
}

/// [`installs_natively`] of a stored manifest document.
pub fn installs_natively_document(document: &Value) -> bool {
    document.get("tier").and_then(Value::as_str) == Some(manifest::Tier::Tenant.as_str())
        && document.get("baseUrl").is_none()
        && manifest::all_native(document)
}

/// [`installs_natively`] of a registry row: a distribution version (withdrawn or not: kn-dev
/// spec p5/14 C1, a withdrawn version keeps serving the installs on it).
pub fn version_installs_natively(version: &crate::store::Version) -> bool {
    version.origin == Origin::Distribution && version.manifest.as_ref().is_some_and(installs_natively_document)
}

/// The problems of `module`'s routes (kn-dev spec p5/17 C20 as spec p5/14 C2 amends it): only a
/// version whose capabilities are all native holds them. A `platform`-tier one
/// ([`serves_every_tenant`]) holds only `required` `http` routes that act for no one and declare
/// no answer: a `public` route would be anonymous ingress into every tenant, and a stream, an
/// acting route or a redirect answer needs an install. A `tenant`-tier one
/// ([`installs_natively`]) holds any route an install may (spec p4/06, already checked by
/// `kn_routes::module::check`): its rows are written per install at apply, never as platform rows.
fn route_problems(manifest: &Manifest, routes: Option<&kn_routes::module::ModuleRoutesFile>) -> Vec<String> {
    let Some(routes) = routes else {
        return Vec::new();
    };
    if installs_natively(manifest) {
        // Design call (kn-dev spec p5/14 §3): a native module's route call is `http` or `sse`;
        // a socket of an installed native version is not built until a module needs one.
        return routes
            .routes
            .iter()
            .filter(|route| route.kind == kn_routes::Kind::Ws)
            .map(|route| {
                format!(
                    "{ROUTE_NOT_ALLOWED}: module-routes.json route {} of a tenant version whose capabilities are all native is http or sse",
                    route.key
                )
            })
            .collect();
    }
    if !serves_every_tenant(manifest) {
        return vec![format!(
            "{ROUTE_NOT_ALLOWED}: only a platform or tenant version whose capabilities are all native holds module-routes.json"
        )];
    }
    routes
        .routes
        .iter()
        .filter(|route| {
            route.auth() != kn_routes::Auth::Required
                || route.kind != kn_routes::Kind::Http
                || route.acts_for
                || route.answer.is_some()
        })
        .map(|route| {
            format!(
                "{ROUTE_NOT_ALLOWED}: module-routes.json route {} must be auth required and kind http, acting for no one and declaring no answer",
                route.key
            )
        })
        .collect()
}

/// [`check`] with the version's other files (`extra`: path below the manifest's directory and
/// bytes): the UI bundle its manifest pins (`ui.manifest` and the assets it lists, each by
/// digest), which only a version that [`serves_every_tenant`] may carry (kn-dev spec p5/17 C22).
/// No other file is taken.
pub fn check_with_files(
    id: &str,
    manifest_bytes: Bytes,
    package_bytes: Bytes,
    extra: &[(String, Bytes)],
) -> Result<SeedModule, Vec<String>> {
    let at = |problem: String| format!("module {id}: {problem}");
    let manifest = manifest::check(&manifest_bytes, Source::Seed).map_err(|problems| {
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
    if !manifest.wasm_components.is_empty() || (manifest.ui.is_some() && !serves_every_tenant(&manifest)) {
        problems.push(at(format!(
            "a seeded module carries only {MANIFEST_FILE} and {PACKAGE_FILE}, and a UI bundle only on a platform version whose capabilities are all native"
        )));
    }
    let package_sha = sha256_hex(&package_bytes);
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
        &package_bytes,
        id,
        &manifest.version,
        manifest.tier,
        Source::Seed,
        usize::MAX,
    )
    .map_err(|problem| vec![at(format!("{PACKAGE_FILE}: {}", problem.detail()))])?;
    let mut problems: Vec<String> = route_problems(&manifest, checked.routes.as_ref())
        .into_iter()
        .map(at)
        .collect();
    // Kn-dev spec p5/16 C1: a direct action's permission is one its own package declares.
    problems.extend(
        manifest::direct_package_problems(&manifest.document, &checked.permission_names())
            .iter()
            .map(|p| at(format!("{} at {}: {}", p.code(), p.pointer(), p.detail()))),
    );
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut files = vec![
        File {
            kind: Kind::Manifest,
            path: MANIFEST_FILE.to_owned(),
            sha256: sha256_hex(&manifest_bytes),
            bytes: manifest_bytes,
        },
        File {
            kind: Kind::Package,
            path: PACKAGE_FILE.to_owned(),
            sha256: package_sha,
            bytes: package_bytes,
        },
    ];
    files.extend(ui_files(&manifest, extra).map_err(|problems| problems.into_iter().map(at).collect::<Vec<_>>())?);
    Ok(SeedModule {
        id: id.to_owned(),
        manifest,
        package: checked,
        files,
    })
}

/// The UI bundle of `manifest` from `extra`, each file by its pinned digest, as a fetch would
/// answer them (the UI manifest, then its assets by path); every file of `extra` must be one.
fn ui_files(manifest: &Manifest, extra: &[(String, Bytes)]) -> Result<Vec<File>, Vec<String>> {
    let find = |path: &str| extra.iter().find(|(p, _)| p == path).map(|(_, bytes)| bytes.clone());
    let Some(pin) = &manifest.ui else {
        return match extra.first() {
            Some((path, _)) => Err(vec![format!("{path} is not a file of its manifest")]),
            None => Ok(Vec::new()),
        };
    };
    let pinned = |path: &str, sha256: &str| -> Result<Bytes, String> {
        let bytes = find(path).ok_or_else(|| format!("{path} is missing"))?;
        let found = sha256_hex(&bytes);
        if found == sha256 {
            Ok(bytes)
        } else {
            Err(format!("{path} is {found}, its manifest pins {sha256}"))
        }
    };
    let ui_bytes = pinned(&pin.path, &pin.sha256).map_err(|p| vec![p])?;
    let assets = crate::ui::check(&ui_bytes, &manifest.id, &manifest.version, usize::MAX)
        .map_err(|problem| vec![format!("{}: {}", pin.path, problem.detail())])?;
    let mut files = vec![File {
        kind: Kind::UiManifest,
        path: pin.path.clone(),
        sha256: pin.sha256.clone(),
        bytes: ui_bytes,
    }];
    let directory = pin.path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut problems = Vec::new();
    for asset in assets {
        let path = if directory.is_empty() {
            asset.path.clone()
        } else {
            format!("{directory}/{}", asset.path)
        };
        match pinned(&path, &asset.sha256) {
            Ok(bytes) => files.push(File {
                kind: Kind::UiAsset,
                path,
                sha256: asset.sha256,
                bytes,
            }),
            Err(problem) => problems.push(problem),
        }
    }
    for (path, _) in extra {
        if !files.iter().any(|f| &f.path == path) {
            problems.push(format!("{path} is not a file of its manifest"));
        }
    }
    if problems.is_empty() { Ok(files) } else { Err(problems) }
}

/// Every seeded module, checked, in index order: parsed once per process. Every problem is listed.
pub fn modules() -> Result<&'static [SeedModule], Vec<String>> {
    static SEED: OnceLock<Result<Vec<SeedModule>, Vec<String>>> = OnceLock::new();
    SEED.get_or_init(|| {
        let mut problems = index_problems();
        let mut modules = Vec::new();
        for (id, manifest, package) in FILES {
            match check(id, Bytes::from_static(manifest), Bytes::from_static(package)) {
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

/// The distribution set's metadata packages ([`distribution`]), each checked against `registry`'s
/// declared platform resources (checks 9 and 7, `core_metadata::checks::platform_package_problems`),
/// and no setting namespace owned twice (by core or by two modules). Every problem is listed.
pub fn packages(registry: &SystemCollectionRegistry) -> Result<Vec<Package>, Vec<String>> {
    packages_of(registry, distribution()?)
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
            if let Some(owner) = owners.insert(namespace.clone(), module.id.clone()) {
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

/// The distribution set's metadata packages without the registry checks (the registry is built
/// from them).
pub fn metadata_packages() -> Result<Vec<Package>, Vec<String>> {
    Ok(distribution()?.iter().map(|m| m.metadata().clone()).collect())
}

/// The distribution set serve [`load`]ed at startup, or the compiled index when nothing was
/// loaded (migrate, the operator commands, tests). Every reader of distribution content reads it.
pub fn distribution() -> Result<&'static [SeedModule], Vec<String>> {
    match LOADED.get() {
        Some(loaded) => Ok(loaded.as_slice()),
        None => modules(),
    }
}

/// Whether serve [`load`]ed the distribution set.
pub fn loaded() -> bool {
    LOADED.get().is_some()
}

static LOADED: OnceLock<Vec<SeedModule>> = OnceLock::new();

/// Makes [`distribution`] the compiled index plus `read`'s modules outside it ([`distribution_of`]),
/// once per process, before anything reads distribution content. A second load keeps the first
/// set, and says whether it differs. Kn-dev spec p4/07 D7: never reloaded.
pub fn load(read: &[SeedModule]) -> Result<&'static [SeedModule], Vec<String>> {
    let set = distribution_of(modules()?, read);
    let kept = LOADED.get_or_init(|| set.clone());
    if keys(kept) != keys(&set) {
        return Err(vec![format!(
            "the distribution modules were loaded already as {:?}, not {:?}",
            keys(kept),
            keys(&set)
        )]);
    }
    Ok(kept.as_slice())
}

/// The `<id>@<version>` of each module.
pub fn keys(modules: &[SeedModule]) -> Vec<String> {
    modules.iter().map(|m| format!("{}@{}", m.id, m.version())).collect()
}

/// The distribution set of `compiled` (the index, in index order, as compiled: a pod with an older
/// seed serves its own during a rollout, spec p4/01 C23) and the modules of `read` whose ids the
/// index does not list, by id.
pub fn distribution_of(compiled: &[SeedModule], read: &[SeedModule]) -> Vec<SeedModule> {
    let index: BTreeSet<&str> = compiled.iter().map(|m| m.id.as_str()).collect();
    let mut set: Vec<SeedModule> = compiled.to_vec();
    let mut others: Vec<SeedModule> = read
        .iter()
        .filter(|m| !index.contains(m.id.as_str()))
        .cloned()
        .collect();
    others.sort_by(|a, b| a.id.cmp(&b.id));
    set.extend(others);
    set
}

/// The registry's non-withdrawn distribution versions, each read with its two files and checked as
/// a seed (C22's checks), one per module id: the highest version when a seeder has not yet
/// withdrawn an older one. Run it in a [`DISTRIBUTION_READ`] transaction.
pub async fn read_distribution(tx: &mut PlatformTx<'_>) -> Result<Vec<SeedModule>, String> {
    read_distribution_without(tx, None).await
}

/// [`read_distribution`] without the versions of `skip`: a seeder reads the set it registers its
/// module into without the module's older versions, which it replaces and this core may no longer
/// accept (kn-dev spec p4/07 C27).
pub async fn read_distribution_without(tx: &mut PlatformTx<'_>, skip: Option<&str>) -> Result<Vec<SeedModule>, String> {
    let rows = platform::distribution(tx).await.map_err(|e| e.to_string())?;
    let mut newest: BTreeMap<String, String> = BTreeMap::new();
    for (_, module_id, version) in rows {
        if skip == Some(module_id.as_str()) {
            continue;
        }
        let keep = newest
            .get(&module_id)
            .is_none_or(|kept| crate::api::compare_versions(&version, kept) == Ordering::Greater);
        if keep {
            newest.insert(module_id, version);
        }
    }
    let mut modules = Vec::new();
    for (module_id, version) in newest {
        let at = |problem: String| format!("module {module_id} {version}: {problem}");
        let stored = platform::find(tx, &module_id, &version, false)
            .await
            .map_err(|e| at(e.to_string()))?
            .ok_or_else(|| at("is gone".to_owned()))?;
        if stored.origin != Origin::Distribution {
            return Err(at("is not a distribution version".to_owned()));
        }
        let mut bytes = Vec::new();
        for path in [MANIFEST_FILE, PACKAGE_FILE] {
            let entry = stored
                .files
                .iter()
                .find(|f| f.path == path)
                .ok_or_else(|| at(format!("has no {path}")))?;
            let blob = platform::blob(tx, &PgBlobs, &entry.sha256)
                .await
                .map_err(|e| at(e.to_string()))?
                .ok_or_else(|| at(format!("{path}'s bytes are missing")))?;
            bytes.push(blob);
        }
        // Kn-dev spec p5/17 C22: a platform version's UI bundle is stored with it.
        let mut extra = Vec::new();
        for entry in stored
            .files
            .iter()
            .filter(|f| matches!(f.kind, Kind::UiManifest | Kind::UiAsset))
        {
            let blob = platform::blob(tx, &PgBlobs, &entry.sha256)
                .await
                .map_err(|e| at(e.to_string()))?
                .ok_or_else(|| at(format!("{}'s bytes are missing", entry.path)))?;
            extra.push((entry.path.clone(), blob));
        }
        let package = bytes.pop().unwrap_or_default();
        let manifest = bytes.pop().unwrap_or_default();
        let module = check_with_files(&module_id, manifest, package, &extra).map_err(|problems| problems.join("; "))?;
        if module.version() != version || !stored.same_files(&module.files) {
            return Err(at("its stored files are not its manifest's".to_owned()));
        }
        modules.push(module);
    }
    Ok(modules)
}

#[cfg(test)]
mod tests;
