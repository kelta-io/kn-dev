//! Source scans over kn-notify's own code (tests only).
#![allow(clippy::unwrap_used, clippy::expect_used)]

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
                && !["tests.rs", "it.rs", "test_smtp.rs", "scans.rs"]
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
    files
}

/// kn-dev spec p8/06 R5(b), R5(e): a delegated request is decided only through the via-keyed
/// principal read. Only `api.rs`'s `caller_with` reads it, and every public handler reaches its
/// caller through `caller_with`: the one other raw `principal` read is a push's recipient. Only
/// `api.rs` and the plan gate (which only refuses) match `amr` `delegated`.
#[test]
fn delegated_reads_use_via() {
    let files = sources();
    let calling = |needle: &str| -> Vec<String> {
        files
            .iter()
            .filter(|(_, code)| code.contains(needle))
            .map(|(path, _)| path.clone())
            .collect()
    };
    assert_eq!(calling(".principal_via("), ["api.rs"]);
    // `push/api.rs` reads a push's recipient, never its caller.
    assert_eq!(
        calling(".principal("),
        ["api.rs", "push/api.rs"],
        "a new path reads the raw principal"
    );
    let push = &files.iter().find(|(p, _)| p == "push/api.rs").unwrap().1;
    for read in push.split(".principal(").skip(1) {
        assert!(
            read.trim_start()
                .split(')')
                .next()
                .unwrap()
                .contains("input.recipient"),
            "push/api.rs reads a principal other than the recipient"
        );
    }
    let api = &files.iter().find(|(p, _)| p == "api.rs").unwrap().1;
    let caller = api
        .split("pub(crate) async fn caller_with(")
        .nth(1)
        .expect("caller_with");
    let caller = caller.split("\n    }\n").next().unwrap();
    assert!(caller.contains(".principal_via(") && caller.contains(".principal("));
    assert_eq!(
        api.matches(".principal(").count(),
        1,
        "only caller_with reads a principal"
    );
    assert_eq!(
        calling("Amr::Delegated"),
        ["api.rs", "operation_plans.rs"],
        "a new path matches a delegated request"
    );
}

/// Why a kn-notify transaction binds the tenant's root (kn-dev spec p9/03 R38). Every table it
/// reads or writes is kn-notify's own (a `TreeScoped` exception, R12): no reach narrows it.
const ROUTE: &str = "a public route or a signed module call on kn-notify's own tables (R12): the \
    caller is the token's subject or core, never a node-bound record read (R38)";
const BACKGROUND: &str = "no verified caller: a delivery worker or the retention job (R38)";

/// Every `NodeBinding::root` label in kn-notify's non-test sources, with why (R38). Test code's
/// label is `test`.
const ROOT_BINDINGS: &[(&str, &str)] = &[
    ("kn-notify:api", ROUTE),
    ("kn-notify:ports", ROUTE),
    ("kn-notify:push/api", ROUTE),
    ("kn-notify:notifications", ROUTE),
    ("kn-notify:deliveries", ROUTE),
    ("kn-notify:channel-usage", ROUTE),
    ("kn-notify:inbox", ROUTE),
    ("kn-notify:destinations", ROUTE),
    ("kn-notify:receipts", ROUTE),
    ("kn-notify:channels/worker", BACKGROUND),
    ("kn-notify:push/worker", BACKGROUND),
    ("kn-notify:retention", BACKGROUND),
    ("kn-notify:worker", BACKGROUND),
];

/// Kn-dev spec p9/03 R38: every root binding's label in kn-notify is listed with its reason,
/// none is stale, and no source binds a node (kn-notify has no node-bound read).
#[test]
fn root_bindings() {
    let needle = ["NodeBinding::", "root(\""].concat();
    let mut found = std::collections::BTreeSet::new();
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
    let listed: std::collections::BTreeMap<&str, &str> = ROOT_BINDINGS.iter().copied().collect();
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
        "kn-notify binds a node (R38 lists none): {binding_nodes:?}"
    );
}
