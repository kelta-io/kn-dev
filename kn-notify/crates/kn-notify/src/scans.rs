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
