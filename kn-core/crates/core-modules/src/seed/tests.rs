use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::sha256_hex;

/// kn-protocol's `modules/`, read in place through the link `kn-core/modules` (kn-dev spec
/// ops/monorepo D6).
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules")
}

/// C21: core's `metadata/modules/index.json` lists module ids once each, every one of them a module
/// of kn-protocol's `modules/index.json` with its manifest and package document there, and
/// `metadata/modules/` holds nothing else. kn-protocol's index lists every distribution module; a
/// module that registers its own version (kn-notify, kn-dev spec p4/07 C27) is not in core's.
#[test]
fn index_is_the_directory() {
    let index: Value = serde_json::from_slice(index_bytes()).unwrap();
    assert_eq!(index["formatVersion"], 1);
    let listed: Vec<&str> = index["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(listed, super::index());
    let unique: BTreeSet<&str> = listed.iter().copied().collect();
    assert_eq!(
        unique.len(),
        listed.len(),
        "metadata/modules/index.json lists an id twice"
    );
    let protocol: Value = serde_json::from_slice(&std::fs::read(root().join("index.json")).unwrap()).unwrap();
    let published: BTreeSet<&str> = protocol["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for id in &listed {
        assert!(
            published.contains(id),
            "{id} is not in kn-protocol's modules/index.json"
        );
        for file in [MANIFEST_FILE, PACKAGE_FILE] {
            assert!(root().join(id).join(file).is_file(), "kn-protocol/modules/{id}/{file}");
        }
    }
    let own: Vec<String> = std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../metadata/modules"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(own, ["index.json"], "metadata/modules/ holds only core's index");
}

/// C21, C22: every seeded module passes the seed's checks, its manifest pins its package document's
/// bytes, and the embedded bytes are the files on disk.
#[test]
fn digests_match() {
    let modules = modules().unwrap_or_else(|problems| panic!("{problems:#?}"));
    assert_eq!(modules.len(), files().len());
    for module in modules {
        let dir = root().join(&module.id);
        let manifest = std::fs::read(dir.join(MANIFEST_FILE)).unwrap();
        let package = std::fs::read(dir.join(PACKAGE_FILE)).unwrap();
        assert_eq!(module.files[0].bytes.as_ref(), manifest.as_slice(), "{}", module.id);
        assert_eq!(module.files[1].bytes.as_ref(), package.as_slice(), "{}", module.id);
        assert_eq!(module.files[0].sha256, sha256_hex(&manifest));
        assert_eq!(module.manifest.package.sha256, sha256_hex(&package), "{}", module.id);
        assert_eq!(module.files[1].sha256, module.manifest.package.sha256);
        assert_eq!(module.metadata().key(), module.id);
        assert_eq!(module.metadata().version, module.version());
        assert!(module.id.starts_with(manifest::PLATFORM_PREFIX), "{}", module.id);
    }
}

/// C22: a changed package without its manifest's new digest is refused, naming the module.
#[test]
fn a_package_its_manifest_does_not_pin_is_refused() {
    let (id, manifest, package) = files()[0];
    let mut changed = package.to_vec();
    changed.push(b'\n');
    let changed: &'static [u8] = Box::leak(changed.into_boxed_slice());
    let problems = check(id, Bytes::from_static(manifest), Bytes::from_static(changed)).unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("module {id}: {PACKAGE_FILE} is "))),
        "{problems:?}"
    );
    // The manifest of another module is refused too.
    if let Some((other, _, _)) = files().get(1) {
        let problems = check(other, Bytes::from_static(manifest), Bytes::from_static(package)).unwrap_err();
        assert!(
            problems.iter().any(|p| p.contains("its manifest names the module")),
            "{problems:?}"
        );
    }
}

/// C21: the edge files of the seed are the packages' `routes.json` and `route-policies.cedar`.
#[test]
fn edge_files_come_from_the_packages() {
    let modules = modules().unwrap();
    assert!(modules.iter().any(|m| m.routes().is_some()));
    for module in modules {
        for file in &module.package.files {
            let edge = core_model::package::EDGE_FILES.contains(&file.path.as_str());
            if edge {
                assert_eq!(module.package.edge_file(&file.path), Some(file.content.as_str()));
            }
        }
    }
}

/// Spec p4/06 C2: `module-routes.json` is an installed module's file. No seeded version holds
/// one, and a distribution package that did would fail the seed check.
#[test]
fn a_distribution_version_holds_no_module_routes() {
    for module in modules().unwrap() {
        assert!(module.package.routes.is_none(), "{}", module.id);
        assert!(
            module
                .package
                .files
                .iter()
                .all(|file| !core_model::package::MODULE_FILES.contains(&file.path.as_str())),
            "{}",
            module.id
        );
    }
    let package = json!({ "formatVersion": 1, "id": "kn-example", "settingNamespaces": [] }).to_string();
    let routes = json!({ "formatVersion": 1, "routes": [] }).to_string();
    let document = serde_json::to_vec(&json!({ "formatVersion": 1, "files": [
        { "path": "package.json", "content": package },
        { "path": "module-routes.json", "content": routes },
    ]}))
    .unwrap();
    let problem = crate::package::check(
        &document,
        "kn-example",
        "1.0.0",
        crate::manifest::Tier::System,
        crate::manifest::Source::Seed,
        usize::MAX,
    )
    .unwrap_err();
    assert_eq!(problem.code(), "ROUTES");
    assert_eq!(problem.entry(), Some("module-routes.json"));
}
