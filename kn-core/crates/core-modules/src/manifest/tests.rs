use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

const DIGEST: &str = "5b0f1e0a3c7d2b9e8f4a6c1d0e9b8a7f6e5d4c3b2a1908f7e6d5c4b3a2918070";
const COMPONENT_DIGEST: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

fn base(tier: &str) -> Value {
    json!({
        "protocolVersion": 2,
        "id": "acme-example",
        "version": "1.0.0",
        "name": "Example",
        "tier": tier,
        "package": { "path": "kn-package.json", "sha256": DIGEST }
    })
}

fn bytes(document: &Value) -> Vec<u8> {
    serde_json::to_vec(document).unwrap()
}

fn problems(document: &Value, source: Source) -> Vec<Problem> {
    match check(&bytes(document), source) {
        Ok(_) => Vec::new(),
        Err(problems) => problems,
    }
}

fn invalid_at(problems: &[Problem], pointer: &str, constraint: &str) -> bool {
    problems
        .iter()
        .any(|p| matches!(p, Problem::Invalid { pointer: at, constraint: c, .. } if at == pointer && *c == constraint))
}

fn source_of(name: &str) -> Source {
    match name {
        "seed" => Source::Seed,
        "registered" => Source::Registered,
        "fetched" => Source::Fetched,
        other => panic!("source {other}"),
    }
}

fn examples(kind: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/module/examples")
        .join(kind)
}

fn expectations(kind: &str) -> serde_json::Map<String, Value> {
    let raw = std::fs::read(examples(kind).join("expectations.json")).unwrap();
    serde_json::from_slice::<Value>(&raw)
        .unwrap()
        .as_object()
        .unwrap()
        .clone()
}

/// Annex D: every kn-protocol fixture answers its expected code, constraint and pointer, and every
/// valid example passes for its source. The fixtures are vendored by `scripts/vendor-protocol-schemas.sh`.
#[test]
fn annex_d_fixtures() {
    let invalid = expectations("invalid");
    assert_eq!(
        invalid.len(),
        20,
        "Annex D lists 16 fixtures; spec p4/02 C15a adds the three permissions ones, spec p4/11 `wasm-writes-on-star`"
    );
    for (name, want) in &invalid {
        let raw = std::fs::read(examples("invalid").join(format!("{name}.json"))).unwrap();
        let source = source_of(want["source"].as_str().unwrap());
        let problems = check(&raw, source).expect_err(name);
        let code = want["code"].as_str().unwrap();
        let pointer = want["pointer"].as_str().unwrap();
        let constraint = want.get("constraint").and_then(Value::as_str);
        assert!(
            problems.iter().any(|p| p.code() == code
                && p.pointer() == pointer
                && match (p, constraint) {
                    (Problem::Invalid { constraint: c, .. }, Some(want)) => *c == want,
                    (Problem::Invalid { .. }, None) => false,
                    (_, _) => true,
                }),
            "{name}: want {code} {constraint:?} at {pointer:?}, got {problems:?}"
        );
    }
    let valid = expectations("valid");
    assert!(!valid.is_empty());
    for (name, want) in &valid {
        let raw = std::fs::read(examples("valid").join(format!("{name}.json"))).unwrap();
        let source = source_of(want["source"].as_str().unwrap());
        check(&raw, source).unwrap_or_else(|p| panic!("{name}: {p:?}"));
    }
}

/// C7: what each source may declare, over tier × runtime.
#[test]
fn rules_by_source() {
    for (source, tier, runtime, allowed) in [
        (Source::Seed, "system", "native", true),
        (Source::Seed, "platform", "native", true),
        (Source::Seed, "tenant", "http", true),
        (Source::Registered, "system", "http", false),
        (Source::Registered, "platform", "http", true),
        (Source::Registered, "tenant", "http", true),
        (Source::Registered, "platform", "native", false),
        (Source::Fetched, "system", "http", false),
        (Source::Fetched, "platform", "http", false),
        (Source::Fetched, "tenant", "http", true),
        (Source::Fetched, "tenant", "native", false),
    ] {
        let mut document = base(tier);
        document["baseUrl"] = json!("https://modules.example.com/api");
        document["actions"] = json!([{ "key": "go", "runtime": runtime }]);
        let found = problems(&document, source);
        assert_eq!(found.is_empty(), allowed, "{source:?} {tier} {runtime}: {found:?}");
        if !allowed {
            let tier_refused = !Tier::parse(tier).unwrap().allowed(source);
            assert_eq!(
                found.iter().any(|p| matches!(p, Problem::TierNotAllowed(_))),
                tier_refused
            );
            if runtime == "native" {
                assert!(
                    found.contains(&Problem::RuntimeNotAllowed {
                        pointer: "/actions/0/runtime".into()
                    }),
                    "{found:?}"
                );
            }
        }
    }
    // A native provides operation is the seed's alone too.
    let mut document = base("platform");
    document["provides"] =
        json!([{ "port": "acme.port", "version": 1, "operations": [{ "op": "do", "runtime": "native" }] }]);
    assert!(problems(&document, Source::Seed).is_empty());
    assert_eq!(
        problems(&document, Source::Registered),
        vec![Problem::RuntimeNotAllowed {
            pointer: "/provides/0/operations/0/runtime".into()
        }]
    );
    // The typed manifest keeps the tier and the members its rules read.
    let manifest = check(&bytes(&base("platform")), Source::Registered).unwrap();
    assert_eq!(manifest.tier, Tier::Platform);
    assert_eq!(manifest.package.path, "kn-package.json");
    assert_eq!(manifest.ui, None);
}

/// C7: a `kn-` id is the platform's: refused only on a tenant fetch.
#[test]
fn kn_prefix_is_platform_only() {
    let mut document = base("tenant");
    document["id"] = json!("kn-example");
    assert_eq!(problems(&document, Source::Fetched), vec![Problem::IdReserved]);
    assert_eq!(Problem::IdReserved.pointer(), "/id");
    assert!(problems(&document, Source::Registered).is_empty());
    assert!(problems(&document, Source::Seed).is_empty());
    document["id"] = json!("knx-example");
    assert!(problems(&document, Source::Fetched).is_empty());
}

/// C3, C7: a `wasm.component` names a `wasmComponents` entry; a wasm capability needs `wasm`.
#[test]
fn wasm_entry_names_a_component() {
    let mut document = base("tenant");
    document["wasmComponents"] = json!([{
        "key": "checks",
        "path": "wasm/checks.wasm",
        "sha256": COMPONENT_DIGEST,
        "world": "kn:extension/write@1.0.0",
        "limits": { "fuel": 1000000, "memoryMiB": 16 }
    }]);
    document["hooks"] = json!([{
        "key": "check",
        "collections": ["accounts"],
        "events": ["beforeCreate"],
        "runtime": "wasm",
        "wasm": { "component": "checks" }
    }]);
    let manifest = check(&bytes(&document), Source::Fetched).unwrap();
    assert_eq!(manifest.wasm_components.len(), 1);
    assert_eq!(manifest.wasm_components[0].key, "checks");
    assert_eq!(manifest.wasm_components[0].pin.path, "wasm/checks.wasm");

    document["hooks"][0]["wasm"]["component"] = json!("other");
    let found = problems(&document, Source::Fetched);
    assert!(
        invalid_at(&found, "/hooks/0/wasm/component", WASM_COMPONENT_UNKNOWN),
        "{found:?}"
    );

    document["hooks"][0].as_object_mut().unwrap().remove("wasm");
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/hooks/0", "required"), "{found:?}");

    // Two components with one key.
    let mut document = base("tenant");
    let component = json!({
        "key": "checks",
        "path": "wasm/checks.wasm",
        "sha256": COMPONENT_DIGEST,
        "world": "kn:extension/write@1.0.0",
        "limits": { "fuel": 1000000, "memoryMiB": 16 }
    });
    document["wasmComponents"] = json!([component.clone(), component]);
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/wasmComponents/1/key", "unique"), "{found:?}");
}

/// C3, C7: an `http` capability needs `baseUrl`, which is an https URL, stored normalized.
#[test]
fn http_needs_base_url() {
    // The default runtime of an action is http: the problem is at the entry.
    let mut document = base("tenant");
    document["actions"] = json!([{ "key": "go" }]);
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/actions/0", BASE_URL_REQUIRED), "{found:?}");
    // An explicit runtime: at the runtime member.
    document["actions"] = json!([{ "key": "go", "runtime": "http" }]);
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/actions/0/runtime", BASE_URL_REQUIRED), "{found:?}");
    // A provides operation defaults to http too.
    let mut ports = base("tenant");
    ports["provides"] = json!([{ "port": "acme.port", "version": 1, "operations": [{ "op": "do" }] }]);
    let found = problems(&ports, Source::Fetched);
    assert!(
        invalid_at(&found, "/provides/0/operations/0", BASE_URL_REQUIRED),
        "{found:?}"
    );

    document["baseUrl"] = json!("https://Modules.Example.com/api/");
    let manifest = check(&bytes(&document), Source::Fetched).unwrap();
    assert_eq!(manifest.base_url.as_deref(), Some("https://modules.example.com/api"));

    for bad in [
        "http://modules.example.com/api",
        "https://user@modules.example.com/api",
        "https://modules.example.com/api?x=1",
        "https://modules.example.com/api#x",
    ] {
        document["baseUrl"] = json!(bad);
        let found = problems(&document, Source::Fetched);
        assert!(found.iter().any(|p| p.pointer() == "/baseUrl"), "{bad}: {found:?}");
    }
    assert_eq!(
        normalize_base_url("https://modules.example.com"),
        Some("https://modules.example.com".into())
    );
    assert_eq!(normalize_base_url("ftp://modules.example.com"), None);
}

/// C5: every pinned path is relative and stays under the manifest's directory.
#[test]
fn paths_stay_under_the_manifest() {
    for (path, ok) in [
        ("kn-package.json", true),
        ("dist/kn-package.json", true),
        (".well-known/kn-package.json", true),
        ("..hidden/kn-package.json", true),
        ("../kn-package.json", false),
        ("dist/../../kn-package.json", false),
        ("dist/./kn-package.json", false),
        ("/kn-package.json", false),
        ("dist//kn-package.json", false),
        ("dist\\kn-package.json", false),
        ("https://other.example.com/kn-package.json", false),
        ("dist/kn-package.json?x=1", false),
        ("", false),
    ] {
        let mut document = base("tenant");
        document["package"]["path"] = json!(path);
        let found = problems(&document, Source::Fetched);
        assert_eq!(found.is_empty(), ok, "{path:?}: {found:?}");
        if !ok {
            assert!(
                invalid_at(&found, "/package/path", "pattern") || invalid_at(&found, "/package/path", "minLength"),
                "{path:?}: {found:?}"
            );
        }
    }
    let mut document = base("tenant");
    document["ui"] = json!({ "manifest": { "path": "../ui/ui-manifest.json", "sha256": DIGEST } });
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/ui/manifest/path", "pattern"), "{found:?}");
}

/// C1, C2: the protocol version comes first; a manifest that is no JSON object is refused at the root.
#[test]
fn protocol_and_shape_come_first() {
    let mut document = base("tenant");
    document["protocolVersion"] = json!(1);
    document["id"] = json!("Bad");
    assert_eq!(problems(&document, Source::Fetched), vec![Problem::UnsupportedProtocol]);
    assert_eq!(check(b"[]", Source::Fetched).unwrap_err()[0].pointer(), "");
    assert_eq!(
        check(b"not json", Source::Fetched).unwrap_err()[0].code(),
        "INVALID_MANIFEST"
    );
    // Every schema problem of the stage is listed, each at its pointer.
    let mut document = base("tenant");
    document["id"] = json!("Bad");
    document["version"] = json!("1.0");
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/id", "pattern"), "{found:?}");
    assert!(invalid_at(&found, "/version", "pattern"), "{found:?}");
    // A detail never quotes the manifest.
    for problem in &found {
        assert!(!problem.detail().contains("Bad"), "{problem:?}");
    }
}

/// Spec p4/02 C15a: `permissions` is closed and bounded by the schema, and the code checks refuse
/// `API_ACCESS` in `system`, a second `objects` entry for a collection and a second `fields` entry
/// for a field; a manifest without `permissions` asks for none.
#[test]
fn permissions_shape() {
    let with = |permissions: Value| {
        let mut document = base("tenant");
        document["permissions"] = permissions;
        problems(&document, Source::Fetched)
    };
    assert!(problems(&base("tenant"), Source::Fetched).is_empty());
    assert!(with(json!({})).is_empty());
    let granted = json!({
        "system": ["VIEW_SETUP", "MANAGE_DATA"],
        "objects": [
            { "collection": "gadgets", "actions": ["read", "create", "edit", "delete"] },
            { "collection": "widgets", "actions": ["read"] }
        ],
        "fields": [
            { "collection": "gadgets", "field": "cost", "visibility": "READ_ONLY" },
            { "collection": "widgets", "field": "cost", "visibility": "HIDDEN" }
        ]
    });
    assert!(with(granted).is_empty());
    let many = |n: usize, entry: &dyn Fn(usize) -> Value| Value::Array((0..n).map(entry).collect());
    for (permissions, pointer, constraint) in [
        (
            json!({ "system": ["API_ACCESS"] }),
            "/permissions/system/0",
            API_ACCESS_IMPLIED,
        ),
        (
            json!({ "system": ["VIEW_SETUP", "VIEW_SETUP"] }),
            "/permissions/system",
            "uniqueItems",
        ),
        (json!({ "system": ["view_setup"] }), "/permissions/system/0", "pattern"),
        (json!({ "system": ["*"] }), "/permissions/system/0", "pattern"),
        (
            json!({ "system": many(51, &|i| json!(format!("P_{i}"))) }),
            "/permissions/system",
            "maxItems",
        ),
        (json!({ "roles": [] }), "/permissions/roles", "additionalProperties"),
        (
            json!({ "objects": [{ "collection": "gadgets", "actions": [] }] }),
            "/permissions/objects/0/actions",
            "minItems",
        ),
        (
            json!({ "objects": [{ "collection": "gadgets", "actions": ["read", "read"] }] }),
            "/permissions/objects/0/actions",
            "uniqueItems",
        ),
        (
            json!({ "objects": [{ "collection": "gadgets", "actions": ["all"] }] }),
            "/permissions/objects/0/actions/0",
            "enum",
        ),
        (
            json!({ "objects": [{ "collection": "*", "actions": ["read"] }] }),
            "/permissions/objects/0/collection",
            "pattern",
        ),
        (
            json!({ "objects": [
                { "collection": "gadgets", "actions": ["read"] },
                { "collection": "gadgets", "actions": ["edit"] }
            ] }),
            "/permissions/objects/1/collection",
            "unique",
        ),
        (
            json!({ "objects": many(201, &|i| json!({ "collection": format!("c{i}"), "actions": ["read"] })) }),
            "/permissions/objects",
            "maxItems",
        ),
        (
            json!({ "fields": [{ "collection": "gadgets", "field": "cost", "visibility": "VISIBLE" }] }),
            "/permissions/fields/0/visibility",
            "enum",
        ),
        (
            json!({ "fields": [{ "collection": "gadgets", "field": "cost" }] }),
            "/permissions/fields/0",
            "required",
        ),
        (
            json!({ "fields": [
                { "collection": "gadgets", "field": "cost", "visibility": "READ_ONLY" },
                { "collection": "gadgets", "field": "cost", "visibility": "HIDDEN" }
            ] }),
            "/permissions/fields/1/field",
            "unique",
        ),
        (
            json!({ "fields": many(501, &|i| json!({ "collection": "gadgets", "field": format!("f{i}"), "visibility": "HIDDEN" })) }),
            "/permissions/fields",
            "maxItems",
        ),
    ] {
        let found = with(permissions.clone());
        assert!(
            invalid_at(&found, pointer, constraint),
            "{permissions}: want {constraint} at {pointer}, got {found:?}"
        );
    }
}
