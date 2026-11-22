//! kn-files' own module version (kn-dev spec p6/04 C1, C15): the manifest
//! `kn-module.json`, the package document `kn-package.json` and the UI bundle `ui/` the manifest
//! pins, read in place from kn-protocol `modules/kn-files/` through the link `module`
//! (spec ops/monorepo D6; `build.rs` embeds the bundle's files).
//!
//! Its migrate registers this version ([`crate::migrate::SEED_MODULE`]), so kn-core carries no
//! copy. The service serves the same files ([`version_files`]), so what it answers to is what it
//! registered.
use bytes::Bytes;
use kn_module::VersionFiles;
use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};

/// The module id.
pub const MODULE_ID: &str = crate::config::MODULE_ID;
/// The manifest, as kn-protocol publishes it.
pub const MANIFEST: &[u8] = include_bytes!("../module/kn-module.json");
/// The package document the manifest's `package.sha256` names.
pub const PACKAGE: &[u8] = include_bytes!("../module/kn-package.json");

include!(concat!(env!("OUT_DIR"), "/ui_files.rs"));

#[derive(Deserialize)]
struct Document {
    files: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    path: String,
    content: String,
}

static FILES: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_slice::<Document>(PACKAGE)
        .map(|document| {
            document
                .files
                .into_iter()
                .map(|file| (file.path, file.content))
                .collect()
        })
        .unwrap_or_default()
});

/// The content of the package's file at `path`, or `""` when the package has none (the package
/// tests then fail).
pub fn file(path: &str) -> &'static str {
    FILES.get(path).map_or("", String::as_str)
}

/// The version this build registers and serves.
pub fn version() -> String {
    serde_json::from_slice::<serde_json::Value>(MANIFEST)
        .ok()
        .and_then(|manifest| manifest["version"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The version's source files for `kn-module` (spec p4/10 C6): the manifest without its
/// `package` member as `kn-module.src.json`, each package file under `package/` and each
/// [`UI_FILES`] file. Packing them yields [`PACKAGE`] and the manifest's pins byte for byte (the
/// tests check it).
pub fn version_files() -> VersionFiles {
    let mut manifest: serde_json::Value =
        serde_json::from_slice(MANIFEST).unwrap_or(serde_json::Value::Null);
    if let Some(members) = manifest.as_object_mut() {
        members.remove("package");
    }
    let source = serde_json::to_vec(&manifest).unwrap_or_default();
    let mut files: Vec<(String, Vec<u8>)> =
        vec![(kn_module::pack::SOURCE_MANIFEST.to_owned(), source)];
    files.extend(
        FILES
            .iter()
            .map(|(path, content)| (format!("package/{path}"), content.as_bytes().to_vec())),
    );
    files.extend(
        UI_FILES
            .iter()
            .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec())),
    );
    VersionFiles::from_files(files)
}

/// The checked seed module of this build: spec p4/01 C22's checks of the manifest and the
/// package, with the UI bundle a native platform version carries (kn-dev spec p5/17 C22).
///
/// # Errors
/// Every problem the checks found.
pub fn seed_module() -> Result<core_modules::seed::SeedModule, Vec<String>> {
    let ui: Vec<(String, Bytes)> = UI_FILES
        .iter()
        .map(|(path, bytes)| ((*path).to_owned(), Bytes::from_static(bytes)))
        .collect();
    core_modules::seed::check_with_files(
        MODULE_ID,
        Bytes::from_static(MANIFEST),
        Bytes::from_static(PACKAGE),
        &ui,
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sha2::Digest as _;

    #[test]
    fn the_manifest_is_a_native_platform_version_with_its_package() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        assert_eq!(manifest["id"], MODULE_ID);
        assert_eq!(manifest["tier"], "platform");
        assert!(manifest.get("baseUrl").is_none());
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
        let sha: String = sha2::Sha256::digest(PACKAGE)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(manifest["package"]["sha256"].as_str().unwrap(), sha);
        for path in [
            "package.json",
            "module-routes.json",
            "platform/setting-definitions.json",
            "records/permissions.json",
            "records/credential-types.json",
            "records/profile-system-permissions.json",
            "records/job-types.json",
            "records/scheduled-jobs.json",
            "records/components.json",
            "records/ui-messages.json",
        ] {
            assert!(!file(path).is_empty(), "{path}");
        }
    }

    /// Core's platform credential catalog is all or nothing: one record the vault refuses
    /// empties it, and every other module's types (kn-notify's `smtp-login`) go with it.
    #[test]
    fn the_credential_type_passes_the_vault_catalog() {
        let seed = seed_module().unwrap();
        let types = kn_core::vault::types_of(&[seed]).unwrap();
        assert!(types.get("kn-files-s3-access-key").is_some());
    }

    #[test]
    fn the_version_files_pack_to_the_registered_package() {
        let packed = kn_module::pack::pack(&version_files(), None).unwrap();
        assert_eq!(packed.package_bytes(), PACKAGE);
        let routes = packed.module_routes().unwrap().unwrap();
        let keys: Vec<&str> = routes.routes.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            ["attachments", "attachment", "completions", "download-links"]
        );
        // C22: the bundle is the one the registered manifest pins, and what the module serves.
        let registered: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        assert_eq!(packed.manifest()["ui"], registered["ui"]);
        let served: Vec<&str> = packed.ui_files().map(|(path, _)| path).collect();
        let embedded: Vec<&str> = UI_FILES.iter().map(|(path, _)| *path).collect();
        assert_eq!(served.len(), embedded.len());
        assert!(embedded.len() >= 2, "{embedded:?}");
    }

    /// Every route the package declares has a listener path below the module's base: core
    /// forwards a declared route, and a path the listener lacks answers `404` (kn-dev Phase 5
    /// gate diagnostic 1, P9). A `*` segment is the listener's one path parameter.
    #[test]
    fn every_package_route_has_a_listener_path() {
        let packed = kn_module::pack::pack(&version_files(), None).unwrap();
        let routes = packed.module_routes().unwrap().unwrap();
        let mounted = |declared: &str| {
            crate::wiring::ROUTE_PATHS.iter().any(|path| {
                let Some(rest) = path.strip_prefix(&format!("{}/routes", crate::wiring::BASE_PATH))
                else {
                    return false;
                };
                let (a, b): (Vec<&str>, Vec<&str>) =
                    (rest.split('/').collect(), declared.split('/').collect());
                a.len() == b.len()
                    && a.iter().zip(&b).all(|(listener, package)| {
                        listener == package
                            || (*package == "*"
                                && listener.starts_with('{')
                                && listener.ends_with('}'))
                    })
            })
        };
        for route in &routes.routes {
            assert!(
                mounted(&route.path),
                "{} {}: no listener path",
                route.key,
                route.path
            );
        }
        assert_eq!(routes.routes.len(), crate::wiring::ROUTE_PATHS.len());
    }

    /// C15: the seed takes the UI bundle with the version, and its component.
    #[test]
    fn the_seed_carries_the_ui_bundle() {
        let module = seed_module().unwrap_or_else(|problems| panic!("{problems:?}"));
        let paths: Vec<&str> = module.files.iter().map(|file| file.path.as_str()).collect();
        for (path, _) in UI_FILES {
            assert!(paths.contains(path), "{path} in {paths:?}");
        }
        let components = file("records/components.json");
        assert!(components.contains("kn-files.attachments"));
    }

    /// C14: every route needs a signed-in caller with `KN_FILES__USE`, checked by core before the
    /// call is made (core's declared-permission check, kn-core
    /// `modules_it::native_installs::without_kn_mcp_use_is_403`).
    #[test]
    fn every_route_needs_kn_files_use() {
        let routes: serde_json::Value = serde_json::from_str(file("module-routes.json")).unwrap();
        let routes = routes["routes"].as_array().unwrap();
        assert_eq!(routes.len(), 4);
        for route in routes {
            assert_eq!(route["auth"], "required", "{route}");
            assert_eq!(route["permission"], "KN_FILES__USE", "{route}");
        }
    }
}
