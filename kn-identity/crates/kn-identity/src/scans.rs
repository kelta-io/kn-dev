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
