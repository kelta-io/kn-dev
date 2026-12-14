//! Scans of the sources (kn-dev spec p9/01 R7): only `create_root` inserts a node outside the
//! pipeline.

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

/// No Rust source but `root.rs` (and one schema test) names `org_node` in an `INSERT`: the
/// pipeline's generic store writes every other node, and refuses a root (R7, R10).
#[test]
fn only_create_root_inserts_a_root() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 100, "the scan found the crates");
    // Built, so this file does not name it.
    let needle = ["INSERT INTO ", "org_node", " ("].concat();
    // `root.rs` is `create_root`; kn-core's `schema::tests::org_node_checks_hold` inserts as the
    // database superuser to show the table's own checks refuse a second root (R6, C2); kn-core's
    // quota fixture builds a tenant row by row as the superuser and gives it its root the same
    // way (spec p9/02 R3: a user's profile is its root assignment's, which names the root);
    // kn-core's admission fixture builds a small tree as the superuser to test node rate shares
    // (kn-dev spec p9/11 R17).
    let allowed: Vec<PathBuf> = [
        ["core-org-tree", "src", "root.rs"],
        ["kn-core", "src", "schema.rs"],
        ["kn-core", "src", "quota/it.rs"],
        ["kn-core", "src", "admission/it.rs"],
    ]
    .iter()
    .filter_map(|parts| {
        parts
            .iter()
            .fold(crates.clone(), |path, part| path.join(part))
            .canonicalize()
            .ok()
    })
    .collect();
    let found: Vec<String> = files
        .iter()
        .filter(|path| {
            std::fs::read_to_string(path)
                .is_ok_and(|text| text.split_whitespace().collect::<Vec<_>>().join(" ").contains(&needle))
        })
        .filter(|path| path.canonicalize().map_or(true, |path| !allowed.contains(&path)))
        .map(|path| path.display().to_string())
        .collect();
    assert!(found.is_empty(), "only create_root inserts an org node: {found:?}");
}
