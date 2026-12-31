//! kn-mcp's own module version (kn-dev spec p5/14 C6): the manifest `kn-module.json` and the
//! package document `kn-package.json`, read in place from kn-protocol `modules/kn-mcp/` through
//! the link `module` (spec ops/monorepo D6). kn-mcp has no UI bundle.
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
/// `package` member as `kn-module.src.json` and each package file under `package/`. Packing them
/// yields [`PACKAGE`] and the manifest's pin byte for byte (the tests check it).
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
    VersionFiles::from_files(files)
}

/// The checked seed module of this build: spec p4/01 C22's checks of the manifest and the
/// package. A `tenant`-tier version whose capabilities all run `native` may hold
/// `module-routes.json` (kn-dev spec p5/14 C1, C2).
///
/// # Errors
/// Every problem the checks found.
pub fn seed_module() -> Result<core_modules::seed::SeedModule, Vec<String>> {
    core_modules::seed::check(
        MODULE_ID,
        Bytes::from_static(MANIFEST),
        Bytes::from_static(PACKAGE),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sha2::Digest as _;

    /// C6: a `tenant`-tier distribution version with no `baseUrl`, pinned to its package.
    /// Kn-dev spec p8/17 R25: the description names the component reads, so the admin sees them.
    #[test]
    fn description_names_the_component_reads() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        let description = manifest["description"].as_str().unwrap();
        assert!(
            description.contains("describe_view_components"),
            "{description}"
        );
        assert!(description.contains("kn://components"), "{description}");
    }

    #[test]
    fn the_manifest_is_a_native_tenant_version_with_its_package() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        assert_eq!(manifest["id"], MODULE_ID);
        assert_eq!(manifest["tier"], "tenant");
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
            "module-settings.json",
            "records/permissions.json",
            "records/profile-system-permissions.json",
        ] {
            assert!(!file(path).is_empty(), "{path}");
        }
        let manifest =
            core_modules::manifest::check(MANIFEST, core_modules::manifest::Source::Seed)
                .unwrap_or_else(|problems| panic!("{} problems", problems.len()));
        assert!(core_modules::seed::installs_natively(&manifest));
    }

    /// Kn-dev spec p8/10 R22: the consent names the saved views and record pages admins offer,
    /// and asks for no new grant: the three reads need only `API_ACCESS` and the meet.
    #[test]
    fn consent_names_saved_views() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        let description = manifest["description"].as_str().unwrap();
        assert!(
            description.contains("and the saved views and record pages your admins offer"),
            "{description}"
        );
        assert!(
            crate::operations::claimed("getAgentView")
                && crate::operations::claimed("getAgentRecordPage"),
            "served by show_view and show_record, never by a generated tool"
        );
    }

    /// kn-dev spec p8/08 R21: the consent an admin reads names the view app, and the view app
    /// adds no grant: the delegated system grants are p8/06's generated ones (R2).
    #[test]
    fn consent_names_the_view_app() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        let description = manifest["description"].as_str().unwrap();
        assert!(
            description.contains("shows Kelta views that read your data as you"),
            "{description}"
        );
        assert_eq!(
            manifest["permissions"]["delegated"]["system"],
            serde_json::json!([
                "VIEW_SETUP",
                "CUSTOMIZE_APPLICATION",
                "MANAGE_WORKFLOWS",
                "GENERATE_DOCUMENTS",
                "CREATE_REPORTS",
                "SHARE_REPORTS",
                "VIEW_ANALYTICS",
                "RUN_CALCULATIONS",
                "VIEW_CONNECTOR_LOG",
                "VIEW_CREDENTIALS",
                "VIEW_ALL_DATA",
                "VIEW_NODE_USAGE",
                "VIEW_NOTIFICATION_LOG",
                "VIEW_EMAIL_LOG",
                "SEND_EMAIL",
                "KN_FILES__USE",
                "KN_OBSERVABILITY__READ"
            ])
        );
    }

    /// C6: the seed's checks pass, so `seed-mcp-module` registers it.
    #[test]
    fn the_seed_checks_pass() {
        let module = seed_module().unwrap_or_else(|problems| panic!("{problems:?}"));
        assert_eq!(module.id, MODULE_ID);
    }
}
