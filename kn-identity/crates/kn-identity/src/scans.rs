//! Source scans over kn-identity's own code (tests only).

/// The non-test code of every `.rs` file under `src/`, by path relative to it.
fn sources() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "it") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && !["tests.rs", "it.rs", "testing.rs", "scans.rs"]
                    .iter()
                    .any(|n| path.ends_with(n))
            {
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap_or_default().to_owned();
                files.push((path.strip_prefix(&root).unwrap().display().to_string(), code));
            }
        }
    }
    files.sort();
    files
}

/// kn-dev spec p8/06 R5(b): a delegated request reaches a decision only through the via-keyed
/// principal read. The scan holds four facts:
/// - only `authority.rs` calls core's `principal_via`, and it reads a delegated request with it
///   (its unit test `a_delegated_read_is_two_sided` proves the call);
/// - the files that serve a delegated read (`routes::DELEGATED_READS`) never read the raw
///   principal (`.principal(`), only `authority::read`;
/// - every code path that admits `amr` `delegated` (`is_delegated` outside `authority.rs`) is in
///   one of those files or the plan gate, which only refuses;
/// - no file matches `Amr::Delegated` but `authority.rs` and the admission builder.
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
    assert_eq!(calling(".principal_via("), ["authority.rs"]);
    let serving = ["connected_apps/routes.rs", "delivery/work.rs"];
    for file in serving {
        let code = &files.iter().find(|(p, _)| p == file).unwrap().1;
        assert!(!code.contains(".principal("), "{file} reads the raw principal");
        assert!(
            code.contains("crate::authority::read("),
            "{file} decides without the via-keyed read"
        );
    }
    let admitting: Vec<String> = calling("is_delegated(")
        .into_iter()
        .filter(|p| p != "authority.rs")
        .collect();
    assert_eq!(
        admitting,
        ["connected_apps/routes.rs", "delivery/work.rs", "operation_plans.rs"],
        "a new path admits a delegated request"
    );
    assert_eq!(
        calling("Amr::Delegated"),
        ["authority.rs", "core_client/security.rs"],
        "a new path matches a delegated request outside authority"
    );
}

/// The non-test code of every `.rs` file of kn-identity's crates (`kn-identity`,
/// `kn-identity-admin`, …), by path relative to `crates/`.
fn service_sources() -> Vec<(String, String)> {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    let mut stack: Vec<std::path::PathBuf> = std::fs::read_dir(&crates)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("src"))
        .filter(|src| src.is_dir())
        .collect();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "it") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && !["tests.rs", "it.rs", "testing.rs", "scans.rs"]
                    .iter()
                    .any(|n| path.ends_with(n))
            {
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap_or_default().to_owned();
                let relative = path.strip_prefix(&crates).unwrap().display().to_string();
                files.push((relative.replace('\\', "/"), code));
            }
        }
    }
    files.sort();
    assert!(files.len() > 50, "the scan found kn-identity's crates");
    files
}

/// Why a kn-identity transaction binds the tenant's root (kn-dev spec p9/03 R38). Every table it
/// reads or writes is kn-identity's own (a `TreeScoped` exception, R12): no reach narrows it, and
/// no request here is a node-bound record read.
const FLOW: &str = "a sign-in, token, session, link or recovery flow: no verified caller exists yet, \
    and its rows are kn-identity's own (R12, R38)";
const ROUTE: &str = "a self-service or admin route on kn-identity's own tables (R12): the caller is the \
    token's subject, and no reach narrows the rows (R38)";
const INTERNAL: &str = "the internal token endpoint or core's internal reads: the caller is a service, \
    never a node (R38)";
const BACKGROUND: &str = "no verified caller: a sweep, retention, cleanup, delivery or config-change worker (R38)";
const OPERATOR: &str = "an operator command (`kn bootstrap`, the MFA break-glass runners) (R38)";

/// Every `NodeBinding::root` label in kn-identity's non-test sources, with why (R38). Test code's
/// label is `test`.
const ROOT_BINDINGS: &[(&str, &str)] = &[
    ("kn-identity-admin:bootstrap", OPERATOR),
    ("kn-identity:audit/coalesce", FLOW),
    ("kn-identity:audit/outcome", FLOW),
    ("kn-identity:claim", FLOW),
    ("kn-identity:connected_apps/registry", INTERNAL),
    ("kn-identity:connected_apps/routes", ROUTE),
    ("kn-identity:connected_apps/token", FLOW),
    ("kn-identity:consent", FLOW),
    ("kn-identity:consent/api", ROUTE),
    ("kn-identity:delegation", INTERNAL),
    ("kn-identity:delivery/automatic", BACKGROUND),
    ("kn-identity:delivery/dispatch", BACKGROUND),
    ("kn-identity:delivery/manual", ROUTE),
    ("kn-identity:delivery/redeem", FLOW),
    ("kn-identity:delivery/work", ROUTE),
    ("kn-identity:delivery/worker", BACKGROUND),
    ("kn-identity:device_sessions", ROUTE),
    ("kn-identity:federation/api", ROUTE),
    ("kn-identity:federation/backchannel", FLOW),
    ("kn-identity:federation/flow", FLOW),
    ("kn-identity:federation/link", FLOW),
    ("kn-identity:federation/provision", FLOW),
    ("kn-identity:headless", FLOW),
    ("kn-identity:headless/signup", FLOW),
    ("kn-identity:headless/token", FLOW),
    ("kn-identity:impersonation", ROUTE),
    ("kn-identity:impersonation-notice", BACKGROUND),
    ("kn-identity:impersonation/sweep", BACKGROUND),
    ("kn-identity:magic_link", FLOW),
    ("kn-identity:magic_link/cleanup", BACKGROUND),
    ("kn-identity:method_removal", BACKGROUND),
    ("kn-identity:mfa/api", ROUTE),
    ("kn-identity:mfa/flow", FLOW),
    ("kn-identity:mfa/ops", OPERATOR),
    ("kn-identity:oidc/authorize", FLOW),
    ("kn-identity:oidc/device", FLOW),
    ("kn-identity:oidc/logout", FLOW),
    ("kn-identity:oidc/refresh", FLOW),
    ("kn-identity:oidc/revocation", FLOW),
    ("kn-identity:oidc/signin", FLOW),
    ("kn-identity:oidc/token", FLOW),
    ("kn-identity:oidc/userinfo", FLOW),
    ("kn-identity:password/change", ROUTE),
    ("kn-identity:password/forced", FLOW),
    ("kn-identity:password/history", FLOW),
    ("kn-identity:recovery", FLOW),
    ("kn-identity:retention", BACKGROUND),
    ("kn-identity:service_token", INTERNAL),
    ("kn-identity:sweeps", BACKGROUND),
    ("kn-identity:unlock", ROUTE),
];

/// Kn-dev spec p9/03 R38: every root binding's label in kn-identity is listed with its reason,
/// none is stale, and no source binds a node (kn-identity has no node-bound read).
#[test]
fn root_bindings() {
    let needle = ["NodeBinding::", "root(\""].concat();
    let mut found = std::collections::BTreeSet::new();
    let files = service_sources();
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
    let unlisted: Vec<&String> = found.iter().filter(|l| !listed.contains_key(l.as_str())).collect();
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
        .filter(|(_, code)| code.matches(opaque.as_str()).count() != code.matches(needle.as_str()).count())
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
        "kn-identity binds a node (R38 lists none): {binding_nodes:?}"
    );
}
