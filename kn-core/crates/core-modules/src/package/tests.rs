use serde_json::{Value, json};

use super::*;
use crate::manifest::Source;

fn manifest(id: &str) -> String {
    json!({ "formatVersion": 1, "id": id, "settingNamespaces": [] }).to_string()
}

fn document(files: &[(&str, String)]) -> Vec<u8> {
    let files: Vec<Value> = files
        .iter()
        .map(|(path, content)| json!({ "path": path, "content": content }))
        .collect();
    serde_json::to_vec(&json!({ "formatVersion": 1, "files": files })).unwrap()
}

fn records(collection: &str) -> String {
    json!({ "collection": collection, "records": [] }).to_string()
}

/// C8: the document parses with the loader's check 1; the edge files stay out of the metadata
/// package and the version is the manifest's.
#[test]
fn parses_with_check_1() {
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("records/permissions.json", records("permissions")),
        ("routes.json", "[]".to_owned()),
    ]);
    let checked = check(&bytes, "acme-example", "1.2.3", Tier::Platform, Source::Seed, 10).unwrap();
    assert_eq!(checked.package.key(), "acme-example");
    assert_eq!(checked.package.version, "1.2.3");
    assert_eq!(checked.package.records.len(), 1);
    assert_eq!(checked.edge_file("routes.json"), Some("[]"));
    assert_eq!(checked.edge_file("route-policies.cedar"), None);
    assert_eq!(checked.files.len(), 3);

    // Check 1's problems name the tree file.
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("records/x.json", "{".to_owned()),
    ]);
    let problem = check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
    assert_eq!(problem.code(), "STRUCTURE");
    assert_eq!(problem.entry(), Some("records/x.json"));
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("notes.txt", "x".to_owned()),
    ]);
    let problem = check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
    assert_eq!(problem.entry(), Some("notes.txt"));
    let bytes = document(&[("records/permissions.json", records("permissions"))]);
    let problem = check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
    assert_eq!((problem.code(), problem.entry()), ("STRUCTURE", None));

    // The document itself.
    for (raw, why) in [
        (b"not json".to_vec(), "not JSON"),
        (br#"{"formatVersion":2,"files":[]}"#.to_vec(), "format version"),
        (br#"{"formatVersion":1,"files":[],"x":1}"#.to_vec(), "unknown member"),
        (
            br#"{"formatVersion":1,"files":[{"path":"package.json","content":{}}]}"#.to_vec(),
            "content not a string",
        ),
        (
            document(&[("../package.json", manifest("acme-example"))]),
            "escaping path",
        ),
        (
            document(&[("/package.json", manifest("acme-example"))]),
            "absolute path",
        ),
        (document(&[("records//x.json", records("x"))]), "empty segment"),
        (
            document(&[
                ("package.json", manifest("acme-example")),
                ("package.json", manifest("acme-example")),
            ]),
            "duplicate path",
        ),
    ] {
        let problem = check(&raw, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
        assert_eq!(problem.code(), "DOCUMENT", "{why}");
    }
}

/// C8: `package.json`'s id is the manifest's.
#[test]
fn id_must_match() {
    let bytes = document(&[("package.json", manifest("acme-other"))]);
    let problem = check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
    assert_eq!(problem, Problem::IdMismatch);
    assert!(!problem.detail().contains("acme-other"));
}

/// C8: a tenant-tier package holds no platform content; a platform one may.
#[test]
fn tenant_tier_has_no_platform_content() {
    let platform_file = json!({ "resource": "setting-definitions", "rows": [] }).to_string();
    for path in ["platform/setting-definitions.json", "route-policies.cedar"] {
        let content = if path.ends_with(".cedar") {
            String::new()
        } else {
            platform_file.clone()
        };
        let bytes = document(&[("package.json", manifest("acme-example")), (path, content)]);
        let problem = check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
        assert_eq!(problem.code(), "PLATFORM_CONTENT_NOT_ALLOWED", "{path}");
        assert_eq!(problem.entry(), Some(path));
    }
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("route-policies.cedar", String::new()),
    ]);
    let checked = check(&bytes, "acme-example", "1.0.0", Tier::Platform, Source::Seed, 10).unwrap();
    assert_eq!(checked.edge_file("route-policies.cedar"), Some(""));
}

/// C8, C19: `modules.package.max-files` caps the files (the fetch caps the document's bytes:
/// `fetch::tests::stops_at_the_cap_without_content_length`).
#[test]
fn caps_files() {
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("records/a.json", records("a")),
        ("records/b.json", records("b")),
    ]);
    assert_eq!(
        check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 2).unwrap_err(),
        Problem::TooManyFiles { limit: 2 }
    );
    assert!(check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 3).is_ok());
    // A path longer than MAX_PATH is refused.
    let long = format!("records/{}.json", "a".repeat(MAX_PATH));
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        (long.as_str(), records("a")),
    ]);
    assert_eq!(
        check(&bytes, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10)
            .unwrap_err()
            .code(),
        "DOCUMENT"
    );
}

fn routes_document(routes: Value) -> Vec<u8> {
    document(&[
        ("package.json", manifest("acme-example")),
        (
            "module-routes.json",
            json!({ "formatVersion": 1, "routes": routes }).to_string(),
        ),
    ])
}

/// Spec p4/06 C2: a fetched or registered version's `module-routes.json` is checked and kept
/// aside from the metadata package; a file that fails is `ROUTES` at its pointer.
#[test]
fn module_routes_are_checked_and_kept_aside() {
    let good = routes_document(json!([
        {"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
    ]));
    for source in [Source::Fetched, Source::Registered] {
        let checked = check(&good, "acme-example", "1.0.0", Tier::Tenant, source, 10).unwrap();
        assert_eq!(checked.routes.as_ref().unwrap().routes[0].key, "plans");
        assert!(checked.package.records.is_empty());
        assert_eq!(checked.files.len(), 2);
    }
    let bad = routes_document(
        json!([{"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "public",
        "permission": "API_ACCESS"}]),
    );
    let problem = check(&bad, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap_err();
    assert_eq!(problem.code(), "ROUTES");
    assert_eq!(problem.entry(), Some("module-routes.json"));
    assert!(problem.pointer().unwrap().starts_with("/routes/0"), "{problem:?}");
    // A package without the file has no routes.
    let none = document(&[("package.json", manifest("acme-example"))]);
    let checked = check(&none, "acme-example", "1.0.0", Tier::Tenant, Source::Fetched, 10).unwrap();
    assert!(checked.routes.is_none());
}
