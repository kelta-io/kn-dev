//! Kn-dev spec p9/09: verified email domains, under the names the spec's test map gives. The
//! bodies live in `crate::authz_it::email_domains`, beside the harness they drive.

/// R10: nothing in the email domains' code opens a `PlatformTx`: an email domain is unique per
/// tenant only, and every write is in the tenant's own transaction.
#[test]
fn no_platform_table_is_written() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("email_domains.rs")];
    for entry in std::fs::read_dir(root.join("email_domains")).unwrap() {
        files.push(entry.unwrap().path());
    }
    assert!(files.len() >= 6, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for word in ["PlatformTx", "begin_platform", "custom_host", "Tx::Platform"] {
            let code: String = text
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!code.contains(word), "{} names {word}", file.display());
        }
    }
}
