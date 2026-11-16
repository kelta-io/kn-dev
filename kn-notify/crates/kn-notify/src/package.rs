//! kn-notify's own module version (kn-dev spec p4/07 C19, C27): the manifest `kn-module.json` and
//! the package document `kn-package.json`, read in place from kn-protocol `modules/kn-notify/`
//! through the link `module` (kn-dev spec ops/monorepo D6).
//!
//! Its migrate registers this version (`seed-notify-module`), so kn-core carries no copy of it.
//! The service reads its own content (setting definitions, the flow tool, the credential type,
//! the route declarations) from the same document, so what it serves is what it registered.
use bytes::Bytes;
use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};

/// The module id.
pub const MODULE_ID: &str = "kn-notify";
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

/// The content of the package's file at `path` (`records/flow-tools.json`), or `""` when the
/// package has none: a reader then finds nothing, and the package tests fail.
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

/// The checked seed module of this build: spec p4/01 C22's checks of the two files.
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

    #[test]
    /// The manifest's `version` is module data, the registry version a tenant installs, changed only
    /// in kn-protocol; it is not the crate's build version (kn-dev spec ops/monorepo D6).
    fn the_manifest_is_a_semver_version_with_its_action_job_and_port() {
        let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        assert_eq!(manifest["id"], MODULE_ID);
        let version = version();
        let parts: Vec<&str> = version.split('.').collect();
        assert!(
            parts.len() == 3
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
            "{version}"
        );
        assert_eq!(manifest["tier"], "platform");
        assert_eq!(manifest["actions"][0]["key"], "email");
        assert_eq!(manifest["actions"][0]["runtime"], "native");
        assert_eq!(manifest["jobs"][0]["key"], "email-log.retention");
        assert_eq!(manifest["provides"][0]["port"], "kn-notify.send");
        assert_eq!(manifest["provides"][0]["operations"][0]["op"], "send");
        assert_eq!(
            manifest["package"]["sha256"].as_str().unwrap(),
            kn_jose_hex(PACKAGE)
        );
        assert!(seed_module().is_ok(), "{:?}", seed_module().err());
        for path in [
            "package.json",
            "platform/setting-definitions.json",
            "records/flow-tools.json",
            "records/credential-types.json",
            "records/job-types.json",
            "records/scheduled-jobs.json",
            "routes.json",
        ] {
            assert!(!file(path).is_empty(), "{path}");
        }
        assert!(file("collections/message-templates.json").is_empty());
    }

    fn kn_jose_hex(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}
