//! Slice p2/20's codec rules through the public build and verify (spec test map:
//! `portable_paths_and_sidecars`, `overlay_roundtrip`).
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::{BTreeMap, BTreeSet};

use core_config_tree::{
    Closure, ItemInput, ItemRef, Limits, MANIFEST_PATH, Manifest, ResolvedSource, Selection, SidecarInput, Tree,
    TreeError, TreeFile, TypeSchema, build, effective_schema_hash, verify,
};
use core_model::canonical::{sha256_hex, to_canonical_pretty};
use serde_json::{Value, json};

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LIMITS: Limits = Limits {
    files: 1000,
    content_bytes: 1_000_000,
};

fn selection(environment: &str) -> Selection {
    Selection {
        closure: Closure::Exact,
        environment: environment.to_owned(),
        exclude_types: Vec::new(),
        roots: None,
    }
}

fn item(content: Value, env: &[&str], sidecars: &[(&str, &str)]) -> ItemInput {
    ItemInput {
        kind: "widgets".into(),
        key: "one".into(),
        content: content.as_object().unwrap().clone(),
        env: env.iter().map(|s| (*s).to_owned()).collect(),
        sidecars: sidecars
            .iter()
            .map(|(pointer, extension)| SidecarInput {
                pointer: (*pointer).to_owned(),
                extension: (*extension).to_owned(),
            })
            .collect(),
        type_schema_hash: HASH.into(),
        resolved_sources: Vec::new(),
    }
}

fn types() -> BTreeMap<String, TypeSchema> {
    BTreeMap::from([(
        "widgets".to_owned(),
        TypeSchema {
            schema_id: "https://schemas.kelta.io/widgets.v1.schema.json".into(),
            schema_hash: HASH.into(),
        },
    )])
}

fn tree_of(items: Vec<ItemInput>, environment: &str) -> Tree {
    build(selection(environment), types(), items, BTreeSet::new(), LIMITS).unwrap()
}

fn file<'t>(tree: &'t Tree, path: &str) -> &'t str {
    &tree.files.iter().find(|f| f.path == path).unwrap().content
}

fn json_of(tree: &Tree, path: &str) -> Value {
    serde_json::from_str(file(tree, path)).unwrap()
}

/// Rewrites one file and repairs everything that binds it, so only the rule under test fails.
fn tamper(tree: &Tree, change: impl FnOnce(&mut Vec<TreeFile>, &mut Manifest)) -> (Vec<TreeFile>, String) {
    let mut files = tree.files.clone();
    let mut manifest: Manifest = serde_json::from_str(file(tree, MANIFEST_PATH)).unwrap();
    change(&mut files, &mut manifest);
    for record in &mut manifest.files {
        if let Some(found) = files.iter().find(|f| f.path == record.path) {
            record.bytes = found.content.len() as u64;
            record.sha256 = sha256_hex(found.content.as_bytes());
        }
    }
    let text = to_canonical_pretty(&serde_json::to_value(&manifest).unwrap());
    files.iter_mut().find(|f| f.path == MANIFEST_PATH).unwrap().content = text;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let digest = core_config_tree::digest::file_set(files.iter().map(|f| (f.path.as_str(), f.content.as_bytes())));
    (files, digest.unwrap())
}

fn refused(tree: &Tree, change: impl FnOnce(&mut Vec<TreeFile>, &mut Manifest)) -> TreeError {
    let (files, digest) = tamper(tree, change);
    verify(&files, &digest).unwrap_err()
}

#[test]
fn old_sealed_exports_still_verify() {
    let mut input = item(json!({"value": "same"}), &[], &[]);
    input.key = "Example".into();
    let tree = tree_of(vec![input], "stage");
    let current = core_config_tree::path::item("widgets", "Example").unwrap();
    let legacy = "widgets/k~%45xample.json";
    let (files, digest) = tamper(&tree, |files, manifest| {
        files.iter_mut().find(|f| f.path == current).unwrap().path = legacy.into();
        manifest.files.iter_mut().find(|f| f.path == current).unwrap().path = legacy.into();
        manifest.items[0].file = legacy.into();
    });
    let verified = verify(&files, &digest).unwrap();
    assert_eq!(verified.items, verify(&tree.files, &tree.digest).unwrap().items);
}

/// Every published overlay vector: the exact base and entries, then hydrate equality.
#[test]
fn overlay_roundtrip() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../schemas/config/20-export-codec-vectors.json")).unwrap();
    for case in vectors["overlays"].as_array().unwrap() {
        let env: Vec<&str> = case["annotations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        let tree = tree_of(vec![item(case["logical"].clone(), &env, &[])], "stage");
        assert_eq!(json_of(&tree, "widgets/k~one.json"), case["base"], "{}", case["name"]);
        let wanted = case["entries"].as_array().unwrap();
        if wanted.is_empty() {
            assert!(tree.files.iter().all(|f| !f.path.starts_with("environments/")));
        } else {
            let overlay = json_of(&tree, "environments/e~stage.json");
            let entries = overlay["entries"].as_array().unwrap();
            assert_eq!(entries.len(), wanted.len(), "{}", case["name"]);
            for (entry, want) in entries.iter().zip(wanted) {
                assert_eq!(entry["pointer"], want["pointer"]);
                assert_eq!(entry["value"], want["value"]);
            }
        }
        let verified = verify(&tree.files, &tree.digest).unwrap();
        assert_eq!(verified.items[0].content, case["logical"], "{}", case["name"]);
    }
}

/// A label changes the overlay's path, the manifest and the digest, and no base item byte.
#[test]
fn a_label_change_preserves_base_items_and_logical_values() {
    let one = tree_of(vec![item(json!({"value": ["a", "b"]}), &["/value/1"], &[])], "stage");
    let two = tree_of(vec![item(json!({"value": ["a", "b"]}), &["/value/1"], &[])], "prod");
    assert_eq!(file(&one, "widgets/k~one.json"), file(&two, "widgets/k~one.json"));
    assert_ne!(one.digest, two.digest);
    assert_ne!(file(&one, MANIFEST_PATH), file(&two, MANIFEST_PATH));
    assert_eq!(
        verify(&one.files, &one.digest).unwrap().items,
        verify(&two.files, &two.digest).unwrap().items
    );
}

/// Exact bytes survive, CRLF and the empty string included; the placeholder is closed.
#[test]
fn portable_paths_and_sidecars() {
    let logical = json!({"html": "<p>one</p>\r\ntwo\n", "text": "", "subject": "kept"});
    let tree = tree_of(
        vec![item(logical.clone(), &[], &[("/html", "html"), ("/text", "txt")])],
        "default",
    );
    let base = json_of(&tree, "widgets/k~one.json");
    let html = base["html"]["$knFile"].as_str().unwrap();
    let text = base["text"]["$knFile"].as_str().unwrap();
    assert!(html.starts_with("sidecars/s~") && html.ends_with(".html"));
    assert_eq!(file(&tree, html), "<p>one</p>\r\ntwo\n");
    assert_eq!(file(&tree, text), "");
    assert_eq!(base["subject"], "kept");
    assert_eq!(verify(&tree.files, &tree.digest).unwrap().items[0].content, logical);
}

/// A string both environment-specific and long: the overlay holds the placeholder, the sidecar
/// keeps the item's own pointer, and hydrate restores environment first.
#[test]
fn a_sidecar_inside_an_environment_subtree() {
    let logical = json!({"block": {"html": "a\r\nb", "other": {"$knEnv": "/literal"}}});
    let tree = tree_of(
        vec![item(logical.clone(), &["/block"], &[("/block/html", "html")])],
        "stage",
    );
    let overlay = json_of(&tree, "environments/e~stage.json");
    let value = &overlay["entries"][0]["value"];
    let path = value["html"]["$knFile"].as_str().unwrap();
    assert_eq!(
        path,
        core_config_tree::path::sidecar("widgets", "one", "/block/html", "html").unwrap()
    );
    assert_eq!(
        value["other"],
        json!({"$knEnv": "/literal"}),
        "authored marker stays data"
    );
    assert_eq!(verify(&tree.files, &tree.digest).unwrap().items[0].content, logical);
}

/// Same input, shuffled: same bytes; an empty selection still has its manifest.
#[test]
fn determinism_and_the_empty_tree() {
    let mut a = item(json!({"n": 1}), &[], &[]);
    a.key = "a".into();
    let mut b = item(json!({"n": 2}), &[], &[]);
    b.key = "b".into();
    let one = tree_of(vec![a.clone(), b.clone()], "default");
    let two = tree_of(vec![b, a], "default");
    assert_eq!(one, two);
    let empty = build(
        Selection {
            roots: Some(Vec::new()),
            ..selection("default")
        },
        BTreeMap::new(),
        Vec::new(),
        BTreeSet::new(),
        LIMITS,
    )
    .unwrap();
    assert_eq!(empty.files.len(), 1);
    assert_eq!(
        empty.digest, "04feff21f8acdb8bc0b114392bb5d928c676eba5935543112c13720d5d7c345d",
        "the published example"
    );
    assert!(verify(&empty.files, &empty.digest).unwrap().items.is_empty());
}

/// Requirements and sources are sorted; the plan hash is not the static hash.
#[test]
fn plan_binds_the_resolved_closure() {
    let mut one = item(json!({"value": 1}), &["/value"], &[]);
    let source = |key: &str| ResolvedSource {
        kind: "setting-definitions".into(),
        key: key.to_owned(),
        pointer: "/schema".into(),
        schema_hash: HASH.into(),
        content_hash: HASH.into(),
    };
    one.resolved_sources = vec![source("b"), source("a"), source("a")];
    let external = BTreeSet::from([ItemRef {
        kind: "field-types".into(),
        key: "STRING".into(),
    }]);
    let tree = build(selection("stage"), types(), vec![one], external, LIMITS).unwrap();
    let manifest: Manifest = serde_json::from_str(file(&tree, MANIFEST_PATH)).unwrap();
    let plan = &manifest.annotations[0];
    assert_eq!(plan.resolved_sources, vec![source("a"), source("b")]);
    assert_eq!(plan.schema_hash, effective_schema_hash(HASH, &plan.resolved_sources));
    assert_ne!(plan.schema_hash, HASH);
    assert_eq!(manifest.external_requirements.len(), 1);
    verify(&tree.files, &tree.digest).unwrap();
    assert!(matches!(
        refused(&tree, |_, m| m.annotations[0].resolved_sources[0].content_hash =
            "b".repeat(64)),
        TreeError::Invalid(_)
    ));
}

#[test]
fn limits_refuse_the_whole_tree() {
    let content = json!({"text": "x".repeat(100)});
    let one = vec![item(content, &[], &[("/text", "txt")])];
    let files = Limits {
        files: 2,
        content_bytes: 1000,
    };
    assert_eq!(
        build(selection("default"), types(), one.clone(), BTreeSet::new(), files),
        Err(TreeError::Limit("export.max-files"))
    );
    let bytes = Limits {
        files: 100,
        content_bytes: 50,
    };
    assert_eq!(
        build(selection("default"), types(), one, BTreeSet::new(), bytes),
        Err(TreeError::Limit("export.max-content-bytes"))
    );
}

/// Every way a received set can differ from what its manifest promises.
#[test]
fn verify_refuses_a_changed_file_set() {
    let logical = json!({"html": "a", "value": ["x", "y"]});
    let tree = tree_of(vec![item(logical, &["/value/1"], &[("/html", "html")])], "stage");
    verify(&tree.files, &tree.digest).unwrap();
    // The digest.
    assert!(verify(&tree.files, &"0".repeat(64)).is_err());
    let manifest: Manifest = serde_json::from_str(file(&tree, MANIFEST_PATH)).unwrap();
    let sidecar = manifest.annotations[0].sidecar_path.clone().unwrap();
    // An extra file, listed or not.
    refused(&tree, |files, _| {
        files.push(TreeFile {
            path: "extra/k~a.json".into(),
            content: "{}\n".into(),
        });
    });
    refused(&tree, |files, m| {
        files.push(TreeFile {
            path: "extra/k~a.json".into(),
            content: "{}\n".into(),
        });
        m.files.push(core_config_tree::tree::FileRecord {
            path: "extra/k~a.json".into(),
            bytes: 0,
            sha256: String::new(),
        });
        m.files.sort_by(|a, b| a.path.cmp(&b.path));
    });
    // A missing sidecar, an orphan sidecar, a changed one (a repaired record is still a valid set).
    refused(&tree, |files, m| {
        files.retain(|f| f.path != sidecar);
        m.files.retain(|f| f.path != sidecar);
    });
    refused(&tree, |_, m| m.annotations.retain(|a| a.sidecar_path.is_none()));
    // A duplicate or dropped overlay entry, a shifted array.
    let overlay = "environments/e~stage.json";
    let mut doubled = json_of(&tree, overlay);
    let entry = doubled["entries"][0].clone();
    doubled["entries"].as_array_mut().unwrap().push(entry);
    let doubled = to_canonical_pretty(&doubled);
    refused(&tree, |files, _| {
        files.iter_mut().find(|f| f.path == overlay).unwrap().content = doubled
    });
    refused(&tree, |files, _| {
        files.iter_mut().find(|f| f.path == overlay).unwrap().content = "{\n  \"entries\": []\n}\n".into();
    });
    let shifted = to_canonical_pretty(&json!({"html": {"$knFile": sidecar}, "value": [{"$knEnv": "/value/1"}]}));
    refused(&tree, |files, _| {
        files
            .iter_mut()
            .find(|f| f.path == "widgets/k~one.json")
            .unwrap()
            .content = shifted
    });
    // A noncanonical item, a plan on an unknown item, a retargeted sidecar.
    refused(&tree, |files, _| {
        let found = files.iter_mut().find(|f| f.path == "widgets/k~one.json").unwrap();
        found.content = found.content.replace("\n", "\r\n");
    });
    refused(&tree, |_, m| m.annotations[0].key = "other".into());
    refused(&tree, |_, m| {
        m.annotations[0].sidecar_path = Some("sidecars/s~00.html".into())
    });
    // Duplicate, unsorted, colliding paths.
    let mut files = tree.files.clone();
    files.push(files[0].clone());
    assert!(verify(&files, &tree.digest).is_err());
    let mut files = tree.files.clone();
    files.reverse();
    assert!(verify(&files, &tree.digest).is_err());
    let set = vec![
        TreeFile {
            path: "A/k~a.json".into(),
            content: String::new(),
        },
        TreeFile {
            path: "a/k~a.json".into(),
            content: String::new(),
        },
    ];
    assert_eq!(
        verify(&set, ""),
        Err(TreeError::Invalid("two paths collide after case folding"))
    );
    let set = vec![
        TreeFile {
            path: "a".into(),
            content: String::new(),
        },
        TreeFile {
            path: "a/b".into(),
            content: String::new(),
        },
    ];
    assert_eq!(
        verify(&set, ""),
        Err(TreeError::Invalid("a file path is also a directory"))
    );
}

/// An unknown manifest member, like a tenant id, is refused.
#[test]
fn the_manifest_is_closed() {
    let tree = tree_of(Vec::new(), "default");
    let mut value = json_of(&tree, MANIFEST_PATH);
    value["tenantId"] = json!(HASH);
    let content = to_canonical_pretty(&value);
    let files = vec![TreeFile {
        path: MANIFEST_PATH.into(),
        content: content.clone(),
    }];
    let digest = core_config_tree::digest::file_set([(MANIFEST_PATH, content.as_bytes())].into_iter()).unwrap();
    assert_eq!(
        verify(&files, &digest),
        Err(TreeError::Invalid("the manifest is not closed"))
    );
}
