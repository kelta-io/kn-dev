//! Source scans over kn-files' own code (tests only).
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

/// The non-test code of every `.rs` file under `src/`, by path relative to it.
fn sources() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !["tests.rs", "it.rs", "conformance_tests.rs", "scans.rs"]
                    .iter()
                    .any(|n| path.ends_with(n))
            {
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text
                    .split("#[cfg(test)]")
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                files.push((
                    path.strip_prefix(&root).unwrap().display().to_string(),
                    code,
                ));
            }
        }
    }
    files.sort();
    assert!(files.len() > 10, "the scan found kn-files' sources");
    files
}

/// Every `NodeBinding::root` label in kn-files' non-test sources, with why (kn-dev spec p9/03
/// R38). Test code's label is `test`.
const ROOT_BINDINGS: &[(&str, &str)] = &[(
    "kn-files:ops",
    "every route, the port and the sweep open their transaction here, on kn-files' own tables \
     (a `TreeScoped` exception, R12); an attachment inherits its record's node, with no column \
     of its own, and core decides its parent at the caller's binding (kn-dev spec p9/06 R50, R51)",
)];

/// Kn-dev spec p9/03 R38: every root binding's label in kn-files is listed with its reason, none
/// is stale, and no source binds a node (kn-dev spec p9/06 R51: kn-files' own transactions stay
/// root-labelled; reach is core's decision on the parent record).
#[test]
fn root_bindings() {
    let needle = ["NodeBinding::", "root(\""].concat();
    let mut found = BTreeSet::new();
    let files = sources();
    for (_, code) in &files {
        for (at, _) in code.match_indices(needle.as_str()) {
            let rest = &code[at + needle.len()..];
            if let Some(end) = rest.find('"') {
                found.insert(rest[..end].to_owned());
            }
        }
    }
    found.remove("test");
    let listed: BTreeMap<&str, &str> = ROOT_BINDINGS.iter().copied().collect();
    assert_eq!(listed.len(), ROOT_BINDINGS.len(), "a label is listed twice");
    let unlisted: Vec<&String> = found
        .iter()
        .filter(|l| !listed.contains_key(l.as_str()))
        .collect();
    assert!(
        unlisted.is_empty(),
        "list these root bindings with a reason (kn-dev spec p9/03 R38): {unlisted:?}"
    );
    let stale: Vec<&&str> = listed.keys().filter(|l| !found.contains(**l)).collect();
    assert!(
        stale.is_empty(),
        "these listed root bindings no longer exist: {stale:?}"
    );
    // A root binding is only ever a literal label, so the scan sees every one.
    let opaque = ["NodeBinding::", "root("].concat();
    let unlabelled: Vec<&String> = files
        .iter()
        .filter(|(_, code)| {
            code.matches(opaque.as_str()).count() != code.matches(needle.as_str()).count()
        })
        .map(|(path, _)| path)
        .collect();
    assert!(
        unlabelled.is_empty(),
        "a root binding without a literal label: {unlabelled:?}"
    );
    let node = ["NodeBinding::", "node("].concat();
    let binding_nodes: Vec<&String> = files
        .iter()
        .filter(|(_, code)| code.contains(node.as_str()))
        .map(|(path, _)| path)
        .collect();
    assert!(
        binding_nodes.is_empty(),
        "kn-files binds a node (R38 lists none): {binding_nodes:?}"
    );
}
