//! Scans of kn-core's sources for kn-dev spec p9/02 (C1, C2) and p9/08 (R11).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// A test source: none of its SQL serves a request.
fn is_test(path: &str) -> bool {
    path.ends_with("_it.rs")
        || path.contains("_it/")
        || path.ends_with("/it.rs")
        || path.contains("/it/")
        || path.ends_with("/tests.rs")
        || path.contains("/tests/")
        || path.contains("scans")
        || path.contains("/testing")
}

/// What a reader of `platform_user.profile_id` means (C2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reads {
    /// "The caller": reads the bound assignment.
    Bound,
    /// "Who holds this profile": reads `org_assignment` at any node.
    Holders,
    /// Tenant-wide authority, or a path only a root binding reaches (the edge admits a non-root
    /// binding only on R28's list): the projection, which is the root assignment's.
    Root,
}

/// Every non-test source that names `platform_user` and `profile_id`, by path under `crates/`,
/// with what its readers mean and why.
const CLASSIFIED: &[(&str, Reads, &str)] = &[
    (
        "core-authz/src/principal.rs",
        Reads::Bound,
        "the principal read: the profile is the assignment's",
    ),
    (
        "core-authz/src/records.rs",
        Reads::Bound,
        "the record write's actor reads its bound assignment; the admin counts are tenant-wide (root)",
    ),
    (
        "core-authz/src/config_plan.rs",
        Reads::Bound,
        "the apply's actor reads its bound assignment",
    ),
    (
        "core-authz/src/views.rs",
        Reads::Bound,
        "the view proof and caller facts read the bound assignment; safe mode is root-only",
    ),
    (
        "core-authz/src/author.rs",
        Reads::Root,
        "a view author's grants: ui writes admit only root bindings",
    ),
    (
        "core-authz/src/grant.rs",
        Reads::Root,
        "LAST_PLATFORM_ADMIN counts root profiles (R8)",
    ),
    (
        "core-authz/src/api.rs",
        Reads::Root,
        "platform-admin admission needs the root binding",
    ),
    (
        "core-authz/src/loader.rs",
        Reads::Root,
        "a module's service principal holds only its root assignment",
    ),
    (
        "core-metadata/src/loader.rs",
        Reads::Root,
        "LAST_PLATFORM_ADMIN at a package install (R8)",
    ),
    (
        "core-modules/src/actions.rs",
        Reads::Root,
        "a run's actor acts at the root",
    ),
    (
        "core-identity-data/src/security.rs",
        Reads::Root,
        "kn-identity's tenant-wide security stamp",
    ),
    (
        "core-identity-data/src/signin.rs",
        Reads::Root,
        "the sign-in lookup's root profile; live assignments come beside it (R33)",
    ),
    (
        "core-identity-data/src/assignments.rs",
        Reads::Holders,
        "the assignments themselves",
    ),
    (
        "core-org-tree/src/assignments.rs",
        Reads::Holders,
        "R3's write path and the assignment rules",
    ),
    (
        "kn-core/src/federation/provision.rs",
        Reads::Root,
        "JIT provisioning writes users.profileId, the root assignment (R3)",
    ),
    (
        "kn-core/src/schema.rs",
        Reads::Root,
        "its tests of C2's one writer (`profile_id_has_one_writer`); no production read",
    ),
    (
        "kn-core/src/migrate/org_tree.rs",
        Reads::Holders,
        "create-root-assignments reads the projection once to create the assignments",
    ),
];

/// C2: every reader of `platform_user.profile_id` is classified; a new one fails until it is.
#[test]
fn profile_id_readers_are_classified() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let crates = crates.canonicalize().unwrap_or(crates);
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    let found: Vec<String> = files
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(&crates).ok()?.to_string_lossy().replace('\\', "/");
            if is_test(&format!("/{relative}")) {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            (text.contains("platform_user") && text.contains("profile_id")).then_some(relative)
        })
        .collect();
    let classified: BTreeMap<&str, (Reads, &str)> = CLASSIFIED
        .iter()
        .map(|(path, reads, why)| (*path, (*reads, *why)))
        .collect();
    let unclassified: Vec<&String> = found
        .iter()
        .filter(|path| !classified.contains_key(path.as_str()))
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify these readers of platform_user.profile_id (kn-dev spec p9/02 C2): {unclassified:?}"
    );
    let stale: Vec<&&str> = classified
        .keys()
        .filter(|path| !found.iter().any(|f| f == **path))
        .collect();
    assert!(stale.is_empty(), "these classified files no longer read it: {stale:?}");
}

/// C1: an access token's `profile_id` claim is never read for authorization: no kn-core source
/// reads a claim of that name (the assertion carries none).
#[test]
fn no_reader_of_the_profile_id_claim() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    let needles = [
        ["claims", ".profile_id"].concat(),
        ["get(\"", "profile_id", "\")"].concat(),
        ["[\"", "profile_id", "\"]"].concat(),
    ];
    // A row's column (`row.try_get("profile_id")`, a SQL read) is not a claim.
    let column = ["try_", "get(\"", "profile_id", "\")"].concat();
    let found: Vec<String> = files
        .iter()
        .filter(|path| {
            std::fs::read_to_string(path).is_ok_and(|text| {
                let text = text.replace(column.as_str(), "");
                needles.iter().any(|needle| text.contains(needle.as_str()))
            })
        })
        .map(|path| path.display().to_string())
        .collect();
    assert!(found.is_empty(), "a reader of the profile_id claim: {found:?}");
}

/// Kn-dev spec p9/08 R11: every SQL reader of `ui_message` names the set it reads, and the
/// readers are the ones the spec lists; the metric labels read through the engine and keep the
/// base catalog.
#[test]
fn ui_message_readers_name_the_set() {
    const READERS: &[&str] = &[
        "core-authz/src/internal/sign_in.rs",
        "core-authz/src/ui_messages.rs",
        "kn-core/src/config_git.rs",
    ];
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let crates = crates.canonicalize().unwrap_or(crates);
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    let mut found: Vec<String> = files
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(&crates).ok()?.to_string_lossy().replace('\\', "/");
            if is_test(&format!("/{relative}")) {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            text.contains("FROM ui_message").then(|| {
                assert!(
                    text.contains("message_set"),
                    "{relative} reads ui_message without naming the set"
                );
                relative
            })
        })
        .collect();
    found.sort();
    assert_eq!(
        found, READERS,
        "a new reader of ui_message names its set and joins R11's list"
    );
    let metrics = std::fs::read_to_string(crates.join("kn-core/src/metric_definitions.rs")).unwrap();
    assert!(
        metrics.contains("messageSet"),
        "the metric labels keep the base catalog"
    );
}
