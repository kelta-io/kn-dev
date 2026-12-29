//! The one Cargo workspace (spec ops/monorepo D4): T3, T4 and T5. They read `cargo metadata` and
//! `cargo tree` of the workspace this test was built in, so they run under the one required check.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The binaries that become images (spec ops/monorepo D8).
const IMAGE_BINARIES: &[&str] = &[
    "kn",
    "kn-core",
    "kn-identity",
    "kn-edge",
    "kn-notify",
    "kn-observability",
    "kn-files",
    "kn-mcp",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn cargo() -> Command {
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    // Nothing compiles here, but cargo still asks rustc its version through the wrapper, and CI's
    // sccache may not start in time.
    c.current_dir(root()).env_remove("RUSTC_WRAPPER");
    c
}

fn metadata() -> Value {
    let out = cargo()
        .args(["metadata", "--format-version", "1", "--locked"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn members(meta: &Value) -> Vec<&Value> {
    let ids: Vec<&str> = meta["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| ids.contains(&p["id"].as_str().unwrap()))
        .collect()
}

/// T3: no kelta-io git source but the Pingora fork, one lock file, no nested workspace among the
/// members.
#[test]
fn one_cargo_graph() {
    let meta = metadata();
    for p in meta["packages"].as_array().unwrap() {
        let source = p["source"].as_str().unwrap_or("");
        if source.contains("kelta-io") {
            assert!(source.contains("kelta-io/pingora"), "{} comes from {source}", p["name"]);
        }
    }
    let root = root();
    let mut areas = vec![root.join("kn")];
    for p in members(&meta) {
        let dir = Path::new(p["manifest_path"].as_str().unwrap())
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(
            !dir.join("Cargo.lock").exists(),
            "{} has its own Cargo.lock",
            dir.display()
        );
        areas.push(dir);
    }
    for area in [
        "kn-sdk-rust",
        "kn-core",
        "kn-identity",
        "kn-edge",
        "kn-notify",
        "kn-observability",
        "kn-files",
        "kn-mcp",
    ] {
        let dir = root.join(area);
        for f in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"] {
            assert!(!dir.join(f).exists(), "{area}/{f}: one of each lives at the repo root");
        }
    }
    assert!(
        members(&meta).len() >= 59,
        "the platform's packages are workspace members"
    );
}

/// T4: the module SDK builds alone (its mirror, D13): no kn-sdk-rust crate depends on a crate
/// outside kn-sdk-rust/ but crates.io.
#[test]
fn sdk_is_self_contained() {
    let meta = metadata();
    let sdk = root().join("kn-sdk-rust");
    for p in members(&meta) {
        let manifest = Path::new(p["manifest_path"].as_str().unwrap());
        if !manifest.starts_with(&sdk) {
            continue;
        }
        for d in p["dependencies"].as_array().unwrap() {
            if let Some(path) = d["path"].as_str() {
                assert!(Path::new(path).starts_with(&sdk), "{} depends on {path}", p["name"]);
            } else if let Some(source) = d["source"].as_str() {
                assert!(
                    source.starts_with("registry+"),
                    "{} depends on {} from {source}",
                    p["name"],
                    d["name"]
                );
            }
        }
    }
}

/// T5: no image binary links a `testing` feature (dev-dependencies enable them in test builds; a
/// release build selects the image packages with `-p`, never the workspace): each alone, and all of
/// them in one build, as CI compiles them (spec D8).
#[test]
fn release_binaries_have_no_test_features() {
    let alone = IMAGE_BINARIES.iter().map(std::slice::from_ref);
    for bins in alone.chain([IMAGE_BINARIES]) {
        let out = cargo()
            .args([
                "tree",
                "--locked",
                "-e",
                "features,normal,build",
                "--target",
                "all",
                "--prefix",
                "none",
            ])
            .args(bins.iter().flat_map(|bin| ["-p", bin]))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let tree = String::from_utf8_lossy(&out.stdout);
        let hits: Vec<&str> = tree.lines().filter(|l| l.contains("feature \"testing\"")).collect();
        assert!(hits.is_empty(), "{bins:?} links test features: {hits:?}");
    }
}

/// Spec p1/10 → Pingora (M10): the edge's core has no Pingora dependency; only the `kn-edge`
/// binary crate links it. (kn-edge's own CI checked this with `cargo tree`; the fork itself is
/// `pingora_fork.rs`.)
#[test]
fn kn_edge_core_has_no_pingora_dependency() {
    let out = cargo()
        .args([
            "tree",
            "--locked",
            "-p",
            "kn-edge-core",
            "-e",
            "normal",
            "--prefix",
            "none",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let tree = String::from_utf8_lossy(&out.stdout);
    let pingora: Vec<&str> = tree
        .lines()
        .filter(|line| line.to_lowercase().contains("pingora"))
        .collect();
    assert!(pingora.is_empty(), "kn-edge-core depends on Pingora: {pingora:?}");
}
