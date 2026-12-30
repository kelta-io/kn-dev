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
/// valid example passes for its source. The fixtures are kn-protocol's, read in place.
#[test]
fn annex_d_fixtures() {
    let invalid = expectations("invalid");
    assert_eq!(
        invalid.len(),
        47,
        "Annex D lists 16 fixtures; spec p4/02 C15a adds the three permissions ones, spec p4/11 `wasm-writes-on-star`, \
         spec p4/07 the ten port ones and `job-http-timeout-too-long`, spec p4/08 `catalog-owner-id`, spec p4/13 \
         C19 the three collection-name ones (a leading hyphen, a space, upper case), spec p5/01 C2 \
         `delegated-api-access`, spec p5/14 C5 `user-collections-not-delegated`, spec p5/16 C1, C6 the four \
         `actions-direct-*` ones, kn-dev spec p6/08 C16 the three quota ones, kn-dev spec p4/16 C1 `ui-code`"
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
    assert_eq!(
        valid.len(),
        14,
        "the seven earlier examples (kn-dev spec p4/16 C1 moved `with-ui` to the invalid ones), spec p4/13 C19's two hyphenated collection names, spec p5/01 C2's \
         `with-delegated`, spec p5/14 C5's `with-delegated-user-collections`, spec p5/16's \
         `actions-direct` and kn-dev spec p6/08 C16's `quotas`"
    );
    for (name, want) in &valid {
        let raw = std::fs::read(examples("valid").join(format!("{name}.json"))).unwrap();
        let source = source_of(want["source"].as_str().unwrap());
        check(&raw, source).unwrap_or_else(|p| panic!("{name}: {p:?}"));
    }
}

/// Kn-dev spec p5/01 C2: `permissions.delegated` has the shape and the code checks of
/// `permissions`, at its own pointers, and nothing else (no nested `delegated`).
#[test]
fn delegated_shape() {
    let with = |delegated: Value| {
        let mut document = base("tenant");
        document["permissions"] = json!({ "delegated": delegated });
        problems(&document, Source::Fetched)
    };
    assert!(with(json!({})).is_empty());
    assert!(
        with(json!({
            "system": ["CUSTOMIZE_APPLICATION"],
            "objects": [{ "collection": "gadgets", "actions": ["read", "edit"] }],
            "fields": [{ "collection": "gadgets", "field": "cost", "visibility": "HIDDEN" }]
        }))
        .is_empty()
    );
    for (delegated, pointer, constraint) in [
        (
            json!({ "system": ["VIEW_SETUP", "API_ACCESS"] }),
            "/permissions/delegated/system/1",
            API_ACCESS_IMPLIED,
        ),
        (
            json!({ "objects": [
                { "collection": "gadgets", "actions": ["read"] },
                { "collection": "gadgets", "actions": ["edit"] }
            ] }),
            "/permissions/delegated/objects/1/collection",
            "unique",
        ),
        (
            json!({ "fields": [
                { "collection": "gadgets", "field": "cost", "visibility": "HIDDEN" },
                { "collection": "gadgets", "field": "cost", "visibility": "READ_ONLY" }
            ] }),
            "/permissions/delegated/fields/1/field",
            "unique",
        ),
        (json!({ "system": ["*"] }), "/permissions/delegated/system/0", "pattern"),
        (
            json!({ "delegated": {} }),
            "/permissions/delegated/delegated",
            "additionalProperties",
        ),
    ] {
        let found = with(delegated.clone());
        assert!(invalid_at(&found, pointer, constraint), "{delegated}: {found:?}");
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
        json!([{ "port": "acme-example.port", "version": 1, "operations": [{ "op": "do", "runtime": "native" }] }]);
    assert!(problems(&document, Source::Seed).is_empty());
    assert_eq!(
        problems(&document, Source::Registered),
        vec![Problem::RuntimeNotAllowed {
            pointer: "/provides/0/operations/0/runtime".into()
        }]
    );
    // Kn-dev spec p6/04 C6: `recordAccess` is a distribution module's alone.
    let mut document = base("platform");
    document["recordAccess"] = json!(true);
    assert!(problems(&document, Source::Seed).is_empty());
    for source in [Source::Registered, Source::Fetched] {
        assert!(
            problems(&document, source).contains(&Problem::RuntimeNotAllowed {
                pointer: "/recordAccess".into()
            }),
            "{source:?}"
        );
    }
    // The typed manifest keeps the tier and the members its rules read.
    let manifest = check(&bytes(&base("platform")), Source::Registered).unwrap();
    assert_eq!(manifest.tier, Tier::Platform);
    assert_eq!(manifest.package.path, "kn-package.json");
}

/// P6/15 B4: even another distribution module cannot claim the native public-media capability.
#[test]
fn public_media_capability_is_native_files_only() {
    let mut files = base("platform");
    files["id"] = json!("kn-files");
    files["publicMedia"] = json!(true);
    assert!(problems(&files, Source::Seed).is_empty());
    let refusal = Problem::RuntimeNotAllowed {
        pointer: "/publicMedia".into(),
    };
    for source in [Source::Registered, Source::Fetched] {
        assert!(problems(&files, source).contains(&refusal));
    }
    for (key, value) in [
        ("id", json!("kn-notify")),
        ("tier", json!("tenant")),
        ("baseUrl", json!("https://other.example")),
    ] {
        let mut foreign = files.clone();
        foreign[key] = value;
        assert!(problems(&foreign, Source::Seed).contains(&refusal), "{key}");
    }
    files["publicMedia"] = json!(false);
    assert!(!problems(&files, Source::Registered).contains(&refusal));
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

/// Kn-dev spec p4/08 C24: the catalog's owner segments and the tenant prefixes are reserved for
/// every source, the seed included.
#[test]
fn catalog_owner_ids_are_reserved_for_every_source() {
    for id in ["kn", "core", "shell", "tenant", "label"] {
        let mut document = base("tenant");
        document["id"] = json!(id);
        for source in [Source::Fetched, Source::Registered, Source::Seed] {
            assert_eq!(
                problems(&document, source),
                vec![Problem::IdReserved],
                "{id} {source:?}"
            );
        }
    }
    let mut document = base("tenant");
    document["id"] = json!("kn-shell");
    assert!(problems(&document, Source::Registered).is_empty());
    document["id"] = json!("labels");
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
    ports["provides"] = json!([{ "port": "acme-example.port", "version": 1, "operations": [{ "op": "do" }] }]);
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
}

/// Kn-dev spec p4/16 C1: a manifest with a `ui` member is refused for every source with one
/// error, `uiCodeRetired` at `/ui`, before the schema's `additionalProperties` (and before any
/// other schema problem); the detail says what to ship instead.
#[test]
fn ui_member_is_ui_code_retired() {
    for ui in [
        json!({ "manifest": { "path": "ui/ui-manifest.json", "sha256": DIGEST } }),
        json!({ "manifest": { "path": "../ui/ui-manifest.json", "sha256": DIGEST } }),
        json!(null),
        json!({}),
    ] {
        for source in [Source::Seed, Source::Registered, Source::Fetched] {
            let mut document = base("platform");
            document["ui"] = ui.clone();
            document["id"] = json!("Bad");
            let found = problems(&document, source);
            assert_eq!(found.len(), 1, "{source:?} {ui}: {found:?}");
            assert_eq!(found[0].code(), "INVALID_MANIFEST");
            assert_eq!(found[0].pointer(), "/ui");
            assert!(invalid_at(&found, "/ui", UI_CODE_RETIRED), "{found:?}");
            assert_eq!(UI_CODE_RETIRED, "uiCodeRetired");
            assert_eq!(
                found[0].detail(),
                "A module's UI is catalog views: ship ui-views, ui-routes, ui-slot-assignments and \
                 ui-messages in its package, with no UI code."
            );
        }
    }
    assert!(problems(&base("tenant"), Source::Fetched).is_empty());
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

/// Kn-dev spec p4/07 C1: a provided port is in the module's namespace (no exception, the seed's
/// too), a port is listed once in `provides` and once in `requires`, a module does not require a
/// port it provides, the port and op patterns, and C19's job deadlines by runtime.
#[test]
fn port_namespace_unique_and_self() {
    let provider = |port: &str| {
        let mut document = base("tenant");
        document["baseUrl"] = json!("https://modules.example.com/api");
        document["provides"] = json!([{ "port": port, "version": 1, "operations": [{ "op": "send" }] }]);
        document
    };
    assert!(problems(&provider("acme-example.mail"), Source::Fetched).is_empty());
    assert!(problems(&provider("acme-example.mail.v2"), Source::Fetched).is_empty());
    // Another module's namespace, a distribution module's included, from every source.
    for port in ["acme.mail", "kn-notify.send", "acme-example-x.mail"] {
        for source in [Source::Fetched, Source::Registered, Source::Seed] {
            let found = problems(&provider(port), source);
            assert!(
                invalid_at(&found, "/provides/0/port", PORT_NAMESPACE),
                "{port} {source:?}: {found:?}"
            );
        }
    }
    // One segment is not a port name.
    let found = problems(&provider("acme-example"), Source::Fetched);
    assert!(invalid_at(&found, "/provides/0/port", "pattern"), "{found:?}");

    // The seed: kn-notify's port is `kn-notify.send`, and no seeded module provides outside its id.
    let mut seeded = base("platform");
    seeded["id"] = json!("kn-notify");
    seeded["provides"] =
        json!([{ "port": "kn-notify.send", "version": 1, "operations": [{ "op": "send", "runtime": "native" }] }]);
    assert!(problems(&seeded, Source::Seed).is_empty());
    seeded["provides"][0]["port"] = json!("notify.send");
    let found = problems(&seeded, Source::Seed);
    assert!(invalid_at(&found, "/provides/0/port", PORT_NAMESPACE), "{found:?}");
    for module in crate::seed::modules().unwrap() {
        for entry in module.manifest.document["provides"].as_array().into_iter().flatten() {
            assert_eq!(port_namespace(entry["port"].as_str().unwrap()), module.id);
        }
    }

    // `unique`: once in provides, once in requires.
    let mut document = provider("acme-example.mail");
    document["provides"] = json!([
        { "port": "acme-example.mail", "version": 1, "operations": [{ "op": "send" }] },
        { "port": "acme-example.mail", "version": 2, "operations": [{ "op": "send" }] }
    ]);
    document["requires"] = json!([
        { "port": "billing.invoices", "version": 1 },
        { "port": "billing.invoices", "version": 2, "optional": true }
    ]);
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/provides/1/port", "unique"), "{found:?}");
    assert!(invalid_at(&found, "/requires/1/port", "unique"), "{found:?}");

    // `portSelf`.
    let mut document = provider("acme-example.mail");
    document["requires"] = json!([
        { "port": "billing.invoices", "version": 1 },
        { "port": "acme-example.mail", "version": 1, "optional": true }
    ]);
    let found = problems(&document, Source::Fetched);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(invalid_at(&found, "/requires/1/port", PORT_SELF), "{found:?}");
    document["requires"][1]["port"] = json!("billing");
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/requires/1/port", "pattern"), "{found:?}");

    // An http operation needs baseUrl.
    let mut document = provider("acme-example.mail");
    document.as_object_mut().unwrap().remove("baseUrl");
    let found = problems(&document, Source::Fetched);
    assert!(
        invalid_at(&found, "/provides/0/operations/0", BASE_URL_REQUIRED),
        "{found:?}"
    );

    // The op pattern and at most 50 operations.
    let long = "a".repeat(64);
    for op in ["Send", "send.now", long.as_str()] {
        let mut document = provider("acme-example.mail");
        document["provides"][0]["operations"][0]["op"] = json!(op);
        let found = problems(&document, Source::Fetched);
        assert!(
            invalid_at(&found, "/provides/0/operations/0/op", "pattern"),
            "{op}: {found:?}"
        );
    }
    assert!(is_port_op(&"a".repeat(63)));
    let mut document = provider("acme-example.mail");
    document["provides"][0]["operations"] = Value::Array(
        (0..=MAX_PORT_OPERATIONS)
            .map(|i| json!({ "op": format!("op{i}") }))
            .collect(),
    );
    let found = problems(&document, Source::Fetched);
    assert!(invalid_at(&found, "/provides/0/operations", "maxItems"), "{found:?}");

    // C19: a job's deadline by runtime.
    let mut document = base("platform");
    document["baseUrl"] = json!("https://modules.example.com/api");
    document["jobs"] = json!([{ "key": "sweep", "timeoutMs": 120_000 }]);
    assert!(problems(&document, Source::Seed).is_empty());
    let mut found = Vec::new();
    job_timeout_problems(&json!({"jobs": [{ "key": "sweep", "timeoutMs": 120_001 }]}), &mut found);
    assert!(invalid_at(&found, "/jobs/0/timeoutMs", "maxValue"), "{found:?}");
    let mut found = Vec::new();
    job_timeout_problems(
        &json!({"jobs": [
            { "key": "sweep", "runtime": "native", "timeoutMs": 600_000 },
            { "key": "long", "runtime": "native", "timeoutMs": 3_600_001 }
        ]}),
        &mut found,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(invalid_at(&found, "/jobs/1/timeoutMs", "maxValue"), "{found:?}");
}

/// Kn-dev spec p4/13 (the collection name's pattern allows `-`): a manifest names a hyphenated core
/// collection (`user-entitlements`) in its object grants, field grants, subscriptions and a hook's
/// reads; an upper-case or underscore-led name is still refused.
#[test]
fn a_hyphenated_collection_name_is_a_valid_grant_target() {
    let mut document = base("tenant");
    document["baseUrl"] = json!("https://example.com/m");
    document["permissions"] = json!({
        "objects": [{"collection": "user-entitlements", "actions": ["read", "create", "edit", "delete"]}],
        "fields": [{"collection": "user-entitlements", "field": "values", "visibility": "READ_ONLY"}],
    });
    document["subscriptions"] = json!([
        {"key": "plans", "runtime": "http", "eventTypes": ["record.updated"], "collections": ["user-entitlements"]},
    ]);
    let found = problems(&document, Source::Registered);
    assert!(
        !found.iter().any(
            |p| matches!(p, Problem::Invalid { pointer, .. } if pointer.contains("user-entitlements")
            || pointer.starts_with("/permissions") || pointer.starts_with("/subscriptions"))
        ),
        "{found:?}"
    );
    document["permissions"]["objects"][0]["collection"] = json!("User-Entitlements");
    assert!(invalid_at(
        &problems(&document, Source::Registered),
        "/permissions/objects/0/collection",
        "pattern"
    ));
}

/// A manifest with one action `a` of `entry`'s members, its `baseUrl` set.
fn with_action(entry: Value) -> Value {
    let mut document = base("tenant");
    document["baseUrl"] = json!("https://example.test");
    let mut action = json!({ "key": "a" });
    for (name, value) in entry.as_object().unwrap() {
        action[name] = value.clone();
    }
    document["actions"] = json!([action]);
    document
}

/// Kn-dev spec p5/16 C1: a direct action declares `permission`.
#[test]
fn direct_needs_permission() {
    let found = problems(&with_action(json!({"direct": true})), Source::Fetched);
    assert!(
        invalid_at(&found, "/actions/0/direct", DIRECT_NEEDS_PERMISSION),
        "{found:?}"
    );
    let fine = problems(
        &with_action(json!({"direct": true, "permission": "ACME_EXAMPLE__USE"})),
        Source::Fetched,
    );
    assert!(fine.is_empty(), "{fine:?}");
    // An action that is not direct needs none.
    assert!(problems(&with_action(json!({"direct": false})), Source::Fetched).is_empty());
}

/// Kn-dev spec p5/16 C1: a direct action's permission is the module's own: in its namespace on
/// the manifest alone, and declared by its package at fetch and seed.
#[test]
fn direct_needs_own_permission() {
    for permission in ["MODIFY_ALL_DATA", "API_ACCESS", "ACME_OTHER__USE", "ACME_EXAMPLE__"] {
        let found = problems(
            &with_action(json!({"direct": true, "permission": permission})),
            Source::Fetched,
        );
        assert!(
            invalid_at(&found, "/actions/0/direct", DIRECT_NEEDS_OWN_PERMISSION),
            "{permission}: {found:?}"
        );
    }
    let document = with_action(json!({"direct": true, "permission": "ACME_EXAMPLE__USE"}));
    let declared = BTreeSet::from(["ACME_EXAMPLE__USE".to_owned()]);
    assert!(direct_package_problems(&document, &declared).is_empty());
    let found = direct_package_problems(&document, &BTreeSet::from(["ACME_EXAMPLE__OTHER".to_owned()]));
    assert!(
        invalid_at(&found, "/actions/0/direct", DIRECT_NEEDS_OWN_PERMISSION),
        "{found:?}"
    );
    // A flow-only action's permission is not checked against the package.
    let flow_only = with_action(json!({"permission": "MODIFY_ALL_DATA"}));
    assert!(direct_package_problems(&flow_only, &BTreeSet::new()).is_empty());
}

/// Kn-dev spec p5/16 C1: a direct action is not async.
#[test]
fn direct_not_async() {
    let found = problems(
        &with_action(json!({"direct": true, "permission": "ACME_EXAMPLE__USE", "async": {"maxDurationSeconds": 60}})),
        Source::Fetched,
    );
    assert!(invalid_at(&found, "/actions/0/direct", DIRECT_NOT_ASYNC), "{found:?}");
    let flow_only = problems(
        &with_action(json!({"async": {"maxDurationSeconds": 60}})),
        Source::Fetched,
    );
    assert!(flow_only.is_empty(), "{flow_only:?}");
}
