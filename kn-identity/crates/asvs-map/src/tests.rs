//! The check. Each test reads `docs/asvs.json` and the workspace's sources afresh.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// Spec p1/09a Q15's chapters, each with its number of level 1 and level 2 requirements in the
/// pinned ASVS 5.0.0 release file. A second copy of the vendored list: dropping an id from both
/// `standard.ids` and `requirements` still fails here.
const CHAPTERS: [(&str, usize); 12] = [
    ("V1", 27),
    ("V2", 11),
    ("V3", 19),
    ("V6", 35),
    ("V7", 18),
    ("V8", 7),
    ("V9", 7),
    ("V10", 29),
    ("V11", 14),
    ("V13", 13),
    ("V14", 9),
    ("V16", 16),
];

/// The repositories whose tests an entry may name as `external` (`<repo>: <test>`). This check
/// cannot see them; their own CI runs them.
const EXTERNAL_REPOS: [&str; 3] = ["kn-core", "kn-dev", "kn-sdk-rust"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AsvsMap {
    #[serde(rename = "$comment")]
    _comment: String,
    standard: Standard,
    requirements: Vec<Entry>,
}

/// The vendored part: copied from the pinned release file, never edited by hand.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Standard {
    name: String,
    version: String,
    level: u8,
    release: String,
    file: String,
    commit: String,
    sha256: String,
    license: String,
    chapters: BTreeMap<String, String>,
    sections: BTreeMap<String, String>,
    ids: Vec<String>,
}

/// One requirement and what holds it.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    id: String,
    #[serde(default)]
    tests: Vec<String>,
    #[serde(default)]
    external: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    planned: Option<String>,
    not_applicable: Option<String>,
    note: Option<String>,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn asvs_map() -> AsvsMap {
    let path = root().join("kn-identity/docs/asvs.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("docs/asvs.json: {e}"))
}

/// `V10.4.6` → (`V10`, `V10.4`), or `None` when the id is not of that form.
fn chapter_and_section(id: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = id.strip_prefix('V')?.split('.').collect();
    let numeric = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && !p.starts_with('0');
    if parts.len() != 3 || !parts.iter().all(numeric) {
        return None;
    }
    Some((format!("V{}", parts[0]), format!("V{}.{}", parts[0], parts[1])))
}

#[test]
fn the_vendored_standard_is_asvs_5_level_2_of_the_spec_chapters() {
    let standard = asvs_map().standard;
    assert_eq!(standard.name, "OWASP Application Security Verification Standard");
    assert_eq!(standard.version, "5.0.0");
    assert_eq!(standard.level, 2);
    assert!(
        standard
            .release
            .starts_with("https://github.com/OWASP/ASVS/releases/tag/")
    );
    assert!(
        standard
            .file
            .starts_with("https://github.com/OWASP/ASVS/releases/download/")
    );
    assert_eq!(standard.commit.len(), 40, "the release tag's full commit");
    assert_eq!(standard.sha256.len(), 64, "the release file's SHA-256");
    assert!(!standard.license.is_empty());

    let wanted: BTreeSet<&str> = CHAPTERS.iter().map(|(c, _)| *c).collect();
    let listed: BTreeSet<&str> = standard.chapters.keys().map(String::as_str).collect();
    assert_eq!(listed, wanted, "standard.chapters must be spec p1/09a Q15's chapters");

    let mut seen = BTreeSet::new();
    let mut per_chapter: BTreeMap<String, usize> = BTreeMap::new();
    for id in &standard.ids {
        let (chapter, section) =
            chapter_and_section(id).unwrap_or_else(|| panic!("{id}: not an ASVS 5 requirement id"));
        assert!(seen.insert(id.as_str()), "{id}: listed twice in standard.ids");
        assert!(
            standard.chapters.contains_key(&chapter),
            "{id}: chapter {chapter} is not in scope"
        );
        assert!(
            standard.sections.contains_key(&section),
            "{id}: section {section} has no title"
        );
        *per_chapter.entry(chapter).or_default() += 1;
    }
    for (chapter, count) in CHAPTERS {
        assert_eq!(
            per_chapter.get(chapter).copied().unwrap_or_default(),
            count,
            "{chapter}: the release lists {count} level 1 and 2 requirements"
        );
    }
    for section in standard.sections.keys() {
        assert!(
            standard.ids.iter().any(|id| id.starts_with(&format!("{section}."))),
            "{section}: a section title without a requirement"
        );
    }
}

#[test]
fn every_requirement_id_is_mapped_once_in_release_order() {
    let map = asvs_map();
    let mapped: Vec<&str> = map.requirements.iter().map(|e| e.id.as_str()).collect();
    let vendored: Vec<&str> = map.standard.ids.iter().map(String::as_str).collect();
    let mapped_set: BTreeSet<&str> = mapped.iter().copied().collect();
    let vendored_set: BTreeSet<&str> = vendored.iter().copied().collect();
    let missing: Vec<&&str> = vendored_set.difference(&mapped_set).collect();
    let unknown: Vec<&&str> = mapped_set.difference(&vendored_set).collect();
    assert!(missing.is_empty(), "requirements not mapped: {missing:?}");
    assert!(unknown.is_empty(), "mapped ids the standard does not list: {unknown:?}");
    assert_eq!(mapped.len(), mapped_set.len(), "a requirement is mapped twice");
    assert_eq!(mapped, vendored, "requirements must follow standard.ids' order");
}

#[test]
fn every_entry_holds_its_requirement_or_says_why_not() {
    for entry in asvs_map().requirements {
        let id = &entry.id;
        let blank = |s: &Option<String>| s.as_deref().is_some_and(|t| t.trim().is_empty());
        assert!(
            !blank(&entry.planned) && !blank(&entry.not_applicable) && !blank(&entry.note),
            "{id}: an empty text"
        );
        let holds = !entry.tests.is_empty() || !entry.external.is_empty() || !entry.files.is_empty();
        if entry.not_applicable.is_some() {
            assert!(
                !holds && entry.planned.is_none(),
                "{id}: notApplicable stands alone (no tests, external, files or planned)"
            );
        } else {
            assert!(
                holds || entry.planned.is_some(),
                "{id}: needs tests, external tests, files, planned or notApplicable"
            );
        }
        for name in &entry.external {
            let (repo, test) = name
                .split_once(": ")
                .unwrap_or_else(|| panic!("{id}: external {name:?} is not `<repo>: <test>`"));
            assert!(EXTERNAL_REPOS.contains(&repo), "{id}: {repo} is not a known repository");
            assert!(!test.trim().is_empty(), "{id}: external {name:?} names no test");
        }
    }
}

#[test]
fn every_named_file_exists() {
    let root = root();
    for entry in asvs_map().requirements {
        for file in &entry.files {
            let path = Path::new(file);
            assert!(
                path.components().all(|c| matches!(c, Component::Normal(_))),
                "{}: {file} must be a plain path from the repository root",
                entry.id
            );
            assert!(root.join(path).is_file(), "{}: {file} does not exist", entry.id);
        }
    }
}

#[test]
fn every_named_test_exists_and_runs() {
    let tests = workspace_tests();
    assert!(
        tests.contains_key("asvs-map::tests::every_named_test_exists_and_runs"),
        "the test finder must find this test"
    );
    for entry in asvs_map().requirements {
        for name in &entry.tests {
            match tests.get(name.as_str()) {
                None => panic!("{}: no test {name} in this workspace", entry.id),
                Some(Kind::Ignored) => panic!("{}: {name} is #[ignore]d, so CI does not run it", entry.id),
                Some(Kind::Runs) => {}
            }
        }
    }
}

/// Whether CI's default run includes a test.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Runs,
    Ignored,
}

/// Every test function of the workspace's library crates, as `<package>::<module path>::<fn>`
/// (nextest's binary id and test name), found by parsing each crate's module tree from
/// `src/lib.rs`. A test is a function with an attribute whose last path segment is `test`
/// (`#[test]`, `#[tokio::test]`, `#[sqlx::test]`).
fn workspace_tests() -> BTreeMap<String, Kind> {
    let mut found = BTreeMap::new();
    let crates = root().join("kn-identity/crates");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&crates)
        .unwrap_or_else(|e| panic!("{}: {e}", crates.display()))
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|d| d.join("Cargo.toml").is_file())
        .collect();
    dirs.sort();
    for dir in dirs {
        let lib = dir.join("src/lib.rs");
        if !lib.is_file() {
            continue;
        }
        let package = package_name(&dir.join("Cargo.toml"));
        let file = parse(&lib);
        collect(&file.items, &dir.join("src"), &package, &mut found);
    }
    found
}

/// `[package] name` of a manifest.
fn package_name(manifest: &Path) -> String {
    let text = fs::read_to_string(manifest).unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
    let mut in_package = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package
            && let Some(value) = line.strip_prefix("name").map(str::trim_start)
            && let Some(value) = value.strip_prefix('=')
        {
            return value.trim().trim_matches('"').to_owned();
        }
    }
    panic!("{}: no [package] name", manifest.display());
}

fn parse(path: &Path) -> syn::File {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    syn::parse_file(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Walks one module's items. `dir` is where the module's file children live (`<dir>/<name>.rs`
/// or `<dir>/<name>/mod.rs`); `prefix` is the module's path.
fn collect(items: &[syn::Item], dir: &Path, prefix: &str, found: &mut BTreeMap<String, Kind>) {
    for item in items {
        match item {
            syn::Item::Fn(function) => {
                let last_is =
                    |attr: &syn::Attribute, name: &str| attr.path().segments.last().is_some_and(|s| s.ident == name);
                if function.attrs.iter().any(|a| last_is(a, "test")) {
                    let kind = if function.attrs.iter().any(|a| a.path().is_ident("ignore")) {
                        Kind::Ignored
                    } else {
                        Kind::Runs
                    };
                    found.insert(format!("{prefix}::{}", function.sig.ident), kind);
                }
            }
            syn::Item::Mod(module) => {
                let name = module.ident.to_string();
                assert!(
                    !module.attrs.iter().any(|a| a.path().is_ident("path")),
                    "{prefix}::{name}: #[path] modules are not supported by the test finder"
                );
                let child_dir = dir.join(&name);
                let child_prefix = format!("{prefix}::{name}");
                match &module.content {
                    Some((_, inner)) => collect(inner, &child_dir, &child_prefix, found),
                    None => {
                        let file = [dir.join(format!("{name}.rs")), child_dir.join("mod.rs")]
                            .into_iter()
                            .find(|p| p.is_file())
                            .unwrap_or_else(|| panic!("{child_prefix}: no file for the module"));
                        collect(&parse(&file).items, &child_dir, &child_prefix, found);
                    }
                }
            }
            _ => {}
        }
    }
}

#[test]
fn chapter_and_section_reads_asvs_5_ids_only() {
    assert_eq!(
        chapter_and_section("V10.4.6"),
        Some(("V10".to_owned(), "V10.4".to_owned()))
    );
    for bad in ["V10.4", "10.4.6", "V10.4.6.1", "V1.01.1", "V1..1", "V1.a.1", "v1.1.1"] {
        assert_eq!(chapter_and_section(bad), None, "{bad}");
    }
}
