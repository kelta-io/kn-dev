//! Spec p1/10 → Pingora (the fork, M1): every Pingora crate `kn` links comes from the fork
//! `kelta-io/pingora`, through `[patch.crates-io]` in this workspace root (`[patch]` in kn-edge's
//! own workspace does not apply here). The lockfile is what CI builds (`--locked`), so this test
//! reads it: it is kn's fork check, under the one required check `ci / Quality Gate`.

#![allow(clippy::unwrap_used, missing_docs)]

use std::path::Path;

const FORK: &str = "git+https://github.com/kelta-io/pingora?tag=";

/// `(name, source)` of every `[[package]]` in `Cargo.lock`; the source is empty for a path crate.
fn locked_packages() -> Vec<(String, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock");
    let text = std::fs::read_to_string(&path).unwrap();
    let field = |block: &str, key: &str| {
        block
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key} = \"")))
            .map(|rest| rest.trim_end_matches('"').to_owned())
            .unwrap_or_default()
    };
    text.split("[[package]]")
        .skip(1)
        .map(|block| (field(block, "name"), field(block, "source")))
        .collect()
}

#[test]
fn every_pingora_crate_comes_from_the_fork() {
    let pingora: Vec<(String, String)> = locked_packages()
        .into_iter()
        .filter(|(name, _)| name.starts_with("pingora"))
        .collect();
    assert!(
        pingora.iter().any(|(name, _)| name == "pingora-core"),
        "kn links no pingora-core: is kn-edge still a dependency?"
    );
    let elsewhere: Vec<&(String, String)> = pingora.iter().filter(|(_, source)| !source.starts_with(FORK)).collect();
    assert!(
        elsewhere.is_empty(),
        "Pingora crates not from {FORK}…: {elsewhere:?}; add them to [patch.crates-io]"
    );
}
/// The Identity cap is gone: the candidate must exercise Pingora's Tokio 1.54+ support.
#[test]
fn tokio_is_current() {
    let lock = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock")).unwrap();
    let versions: Vec<&str> = lock
        .split("[[package]]")
        .filter(|block| block.lines().any(|line| line == "name = \"tokio\""))
        .filter_map(|block| block.lines().find_map(|line| line.strip_prefix("version = \"")))
        .map(|version| version.trim_end_matches('"'))
        .collect();
    assert_eq!(versions.len(), 1, "one unified Tokio version: {versions:?}");
    let components: Vec<u64> = versions[0].split('.').map(|part| part.parse().unwrap()).collect();
    assert!(
        components[0] > 1 || (components[0] == 1 && components[1] >= 54),
        "Tokio is capped: {versions:?}"
    );
}
