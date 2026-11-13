use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::sha256_hex;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../metadata/modules")
}

/// C21: `index.json` lists exactly the module directories of `metadata/modules/`, once each, and
/// each directory holds only the manifest and the package document (what `scripts/vendor-modules.sh`
/// copies from kn-protocol).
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
    let listed: BTreeSet<&str> = listed.into_iter().collect();
    let mut dirs = BTreeSet::new();
    for entry in std::fs::read_dir(root()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            let name = entry.file_name().into_string().unwrap();
            let files: BTreeSet<String> = std::fs::read_dir(entry.path())
                .unwrap()
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .collect();
            assert_eq!(
                files,
                BTreeSet::from([MANIFEST_FILE.to_owned(), PACKAGE_FILE.to_owned()]),
                "metadata/modules/{name}"
            );
            dirs.insert(name);
        } else {
            assert_eq!(entry.file_name(), "index.json");
        }
    }
    assert_eq!(dirs.iter().map(String::as_str).collect::<BTreeSet<_>>(), listed);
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
