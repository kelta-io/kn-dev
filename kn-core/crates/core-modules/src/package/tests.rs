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

/// Kn-dev spec p8/21 C3: a seeded tenant-tier version may define platform settings; nothing else
/// under `platform/`, and no fetched or registered version.
#[test]
fn seeded_tenant_tier_may_define_platform_settings() {
    let rows = json!({ "resource": "setting-definitions", "records": [] }).to_string();
    let settings = document(&[
        ("package.json", manifest("acme-example")),
        ("platform/setting-definitions.json", rows.clone()),
    ]);
    check(&settings, "acme-example", "1.0.0", Tier::Tenant, Source::Seed, 10).unwrap();
    for source in [Source::Fetched, Source::Registered] {
        let problem = check(&settings, "acme-example", "1.0.0", Tier::Tenant, source, 10).unwrap_err();
        assert_eq!(problem.code(), "PLATFORM_CONTENT_NOT_ALLOWED");
    }
    let other = document(&[
        ("package.json", manifest("acme-example")),
        ("platform/tiers.json", rows),
    ]);
    let problem = check(&other, "acme-example", "1.0.0", Tier::Tenant, Source::Seed, 10).unwrap_err();
    assert_eq!(problem.entry(), Some("platform/tiers.json"));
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

/// Kn-dev spec p9/06 R44: a fetched or registered version may not declare `reach`; `self`,
/// `root-only` and `public` pass.
#[test]
fn out_of_tree_reach_is_refused() {
    let route = |tree: &str| {
        json!([{"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required",
            "permission": "API_ACCESS", "actsFor": "caller", "tree": tree}])
    };
    for source in [Source::Fetched, Source::Registered] {
        let problem = check(
            &routes_document(route("reach")),
            "acme-example",
            "1.0.0",
            Tier::Tenant,
            source,
            10,
        )
        .unwrap_err();
        assert_eq!(problem.code(), "ROUTES");
        assert_eq!(problem.constraint(), Some("treeReachNotEnforced"));
        assert_eq!(problem.pointer(), Some("/routes/0/tree"));
        for tree in ["self", "root-only"] {
            check(
                &routes_document(route(tree)),
                "acme-example",
                "1.0.0",
                Tier::Tenant,
                source,
                10,
            )
            .unwrap();
        }
        let public = json!([{"key": "hook", "path": "/hook", "methods": ["POST"], "auth": "public", "tree": "public"}]);
        check(
            &routes_document(public),
            "acme-example",
            "1.0.0",
            Tier::Tenant,
            source,
            10,
        )
        .unwrap();
    }
}

/// Kn-dev spec p9/06 R46: a fetched or registered version's `self` route needs `actsFor: caller`.
#[test]
fn tree_needs_acts_for() {
    let own = json!([{"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required",
        "permission": "API_ACCESS", "tree": "self"}]);
    for source in [Source::Fetched, Source::Registered] {
        let problem = check(
            &routes_document(own.clone()),
            "acme-example",
            "1.0.0",
            Tier::Tenant,
            source,
            10,
        )
        .unwrap_err();
        assert_eq!(problem.code(), "ROUTES");
        assert_eq!(problem.constraint(), Some("treeNeedsActsFor"));
        assert_eq!(problem.pointer(), Some("/routes/0/tree"));
    }
    // Without `tree` (root-only) a route needs no `actsFor`.
    let plain = json!([{"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required",
        "permission": "API_ACCESS", "tree": "root-only"}]);
    check(
        &routes_document(plain),
        "acme-example",
        "1.0.0",
        Tier::Tenant,
        Source::Fetched,
        10,
    )
    .unwrap();
}

fn core_types() -> core_metadata::config::ConfigTypes {
    use core_model::package::{CORE_FILES, CORE_VERSION};
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    let registry = core_model::SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    core_metadata::config::ConfigTypes::new(std::sync::Arc::new(registry))
}

/// Kn-dev spec p4/08 C13: the four UI types are written as the consenting admin.
#[test]
fn ui_types_have_module_write() {
    use core_model::ModuleWrite;
    let types = core_types();
    for (kind, write) in [
        ("ui-views", ModuleWrite::User),
        ("ui-routes", ModuleWrite::User),
        ("ui-slot-assignments", ModuleWrite::User),
        ("ui-messages", ModuleWrite::User),
    ] {
        assert_eq!(types.collection(kind).unwrap().spec.module_write, Some(write), "{kind}");
    }
    // Menus, themes and setup categories are the tenant's layout (spec p4/08 §4).
    for kind in ["ui-menus", "ui-themes", "ui-setup-categories"] {
        assert_eq!(types.collection(kind).unwrap().spec.module_write, None, "{kind}");
    }
}

/// Kn-dev spec p4/08 C13: each UI row carries the module's prefix, or is `MODULE_NAME_NOT_ALLOWED`
/// with `meta.type`, `meta.key` and `meta.file`.
#[test]
fn ui_names_carry_the_module_prefix() {
    let types = core_types();
    let file = |kind: &str, rows: Value| crate::package::TreeFile {
        path: format!("records/{kind}.json"),
        content: json!({"collection": kind, "records": rows}).to_string(),
    };
    let view = |name: &str| json!({"name": name, "area": "app", "displayName": "V", "kind": "page", "layout": {}});
    let files = vec![
        file("ui-views", json!([view("acc-plans.page"), view("tenant.page")])),
        file(
            "ui-routes",
            json!([
                {"name": "acc-plans.home", "path": "/m/acc-plans"},
                {"name": "acc-plans.detail", "path": "/m/acc-plans/{id}"},
                {"name": "acc-plans.away", "path": "/m/acc-plansx"},
                {"name": "acc-plans.top", "path": "/plans"},
            ]),
        ),
        file(
            "ui-slot-assignments",
            json!([{"name": "acc-plans.tab", "slot": "detail.tab"}, {"name": "acc-other.tab", "slot": "detail.tab"}]),
        ),
        file(
            "ui-messages",
            json!([
                {"key": "module.acc-plans.title", "locale": "en", "text": "Plans"},
                {"key": "acc-plans.title", "locale": "en", "text": "Plans"},
                {"key": "core.title", "locale": "en", "text": "Plans"},
            ]),
        ),
    ];
    let items = crate::plan::items(&files, "acc-plans", &types);
    let refused: Vec<(String, String, String)> = items
        .blockers
        .iter()
        .map(|finding| {
            let finding = serde_json::to_value(finding).unwrap();
            assert_eq!(finding["code"], "MODULE_NAME_NOT_ALLOWED", "{finding}");
            let meta = &finding["meta"];
            assert_eq!(
                meta["file"],
                format!("records/{}.json", meta["type"].as_str().unwrap()),
                "{finding}"
            );
            (
                meta["type"].as_str().unwrap().to_owned(),
                meta["key"].as_str().unwrap().to_owned(),
                finding["detail"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let kinds: Vec<&str> = refused.iter().map(|(kind, _, _)| kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "ui-views",
            "ui-routes",
            "ui-routes",
            "ui-slot-assignments",
            "ui-messages",
            "ui-messages"
        ],
        "{refused:?}"
    );
    let admitted: Vec<String> = items.items.keys().map(|node| node.kind.clone()).collect();
    assert_eq!(admitted.len(), 5, "{admitted:?}");
}

/// Kn-dev spec p4/16 C5: `components` has no `moduleWrite`, so a package's `records/components.json`
/// is the plan blocker `PACKAGE_TYPE_NOT_ALLOWED` with `meta.file` and `meta.type`, and the
/// distribution seed refuses the file too. A module adds a component by proposing a generic one.
#[test]
fn components_is_not_module_writable() {
    let types = core_types();
    assert_eq!(types.collection("components").unwrap().spec.module_write, None);
    assert!(!crate::plan::host_types(&types).contains("components"));
    let files = vec![TreeFile {
        path: COMPONENTS_FILE.to_owned(),
        content: json!({"collection": "components", "records": [{"key": "acc-plans.card", "displayName": "Card"}]})
            .to_string(),
    }];
    let items = crate::plan::items(&files, "acc-plans", &types);
    assert!(items.items.is_empty());
    let refused: Vec<Value> = items
        .blockers
        .iter()
        .map(|finding| serde_json::to_value(finding).unwrap())
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0]["code"], "PACKAGE_TYPE_NOT_ALLOWED");
    assert_eq!(
        refused[0]["meta"],
        json!({"type": "components", "file": "records/components.json"})
    );

    let package = serde_json::to_vec(&json!({"formatVersion": 1, "files": [
        {"path": "package.json", "content": manifest("acme-insights")},
        {"path": COMPONENTS_FILE, "content": records("components")},
    ]}))
    .unwrap();
    let seeded = serde_json::to_vec(&json!({
        "protocolVersion": 2, "id": "acme-insights", "version": "1.0.0", "name": "Insights",
        "tier": "platform", "package": {"path": crate::seed::PACKAGE_FILE, "sha256": crate::sha256_hex(&package)},
    }))
    .unwrap();
    let problems = crate::seed::check("acme-insights", seeded.into(), package.into()).unwrap_err();
    assert_eq!(
        problems,
        [
            "module acme-insights: PACKAGE_TYPE_NOT_ALLOWED: kn-package.json holds records/components.json, which no module writes"
        ]
    );
}

/// Kn-dev spec p5/12 C13: kn-notify's distribution package seeds its relay page, a setup route, its
/// view and its copy, and each row passes spec p4/08 C13's prefix checks.
#[test]
fn a_distribution_package_seeds_its_setup_view() {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../modules/kn-notify/kn-package.json"
    ))
    .unwrap();
    let files: Vec<TreeFile> = parse_document(&bytes, 100)
        .unwrap()
        .into_iter()
        .filter(|file| file.path.starts_with("records/ui-"))
        .collect();
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "records/ui-messages.json",
            "records/ui-routes.json",
            "records/ui-views.json"
        ]
    );
    let items = crate::plan::items(&files, "kn-notify", &core_types());
    assert!(items.blockers.is_empty(), "{:?}", items.blockers);
    let mut kinds: Vec<(String, String)> = items
        .items
        .keys()
        .map(|node| (node.kind.clone(), node.key.clone()))
        .collect();
    kinds.sort();
    assert!(
        kinds.contains(&("ui-routes".to_owned(), "kn-notify.email-relay".to_owned())),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&("ui-views".to_owned(), "kn-notify.email-relay".to_owned())),
        "{kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|(kind, _)| kind == "ui-messages").count(),
        3,
        "{kinds:?}"
    );
}

/// Kn-dev spec p5/13 C24: `nativeWrite` is core's own package's; a module package that declares it
/// on a collection is refused, whatever its tier.
#[test]
fn native_write_is_core_only() {
    let collection = json!({
        "name": "acme-items",
        "displayName": "Items",
        "table": "acme_item",
        "nativeWrite": {"module": "acme-example", "fields": ["name"]},
        "fields": [{"name": "name", "type": "STRING"}],
    })
    .to_string();
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("collections/acme-items.json", collection),
    ]);
    for (tier, source) in [(Tier::Tenant, Source::Fetched), (Tier::System, Source::Seed)] {
        let problem = check(&bytes, "acme-example", "1.0.0", tier, source, 10).unwrap_err();
        assert_eq!(problem.code(), "STRUCTURE");
        assert_eq!(problem.entry(), Some("collections/acme-items.json"));
        assert!(problem.detail().contains("nativeWrite"), "{}", problem.detail());
    }
}

/// Kn-dev spec p9/05 R26: `treeScope` in a package is core's own; a module package that
/// declares it on a collection is refused, whatever its tier.
#[test]
fn tree_scope_is_core_only() {
    let collection = json!({
        "name": "acme-items",
        "displayName": "Items",
        "table": "acme_item",
        "treeScope": "root-write",
        "fields": [{"name": "name", "type": "STRING"}],
    })
    .to_string();
    let bytes = document(&[
        ("package.json", manifest("acme-example")),
        ("collections/acme-items.json", collection),
    ]);
    for (tier, source) in [(Tier::Tenant, Source::Fetched), (Tier::System, Source::Seed)] {
        let problem = check(&bytes, "acme-example", "1.0.0", tier, source, 10).unwrap_err();
        assert_eq!(problem.code(), "STRUCTURE");
        assert_eq!(problem.entry(), Some("collections/acme-items.json"));
        assert!(problem.detail().contains("treeScope"), "{}", problem.detail());
    }
}

/// Kn-dev spec p6/01 C9: `validation-rules` is written as the consenting admin, so a package's
/// rule is a package row like a view.
#[test]
fn validation_rules_have_module_write() {
    use core_model::ModuleWrite;
    let types = core_types();
    assert_eq!(
        types.collection("validation-rules").unwrap().spec.module_write,
        Some(ModuleWrite::User)
    );
    let files = vec![crate::package::TreeFile {
        path: "records/validation-rules.json".to_owned(),
        content: json!({"collection": "validation-rules", "records": [{
            "collectionId": "acc_plans_items",
            "name": "dates-in-order",
            "errorConditionFormula": "dateEnd < dateStart",
            "errorMessage": "The end is before the start",
        }]})
        .to_string(),
    }];
    let items = crate::plan::items(&files, "acc-plans", &types);
    assert!(items.blockers.is_empty(), "{:?}", items.blockers);
    let keys: Vec<(String, String)> = items
        .items
        .keys()
        .map(|node| (node.kind.clone(), node.key.clone()))
        .collect();
    assert_eq!(
        keys,
        [(
            "validation-rules".to_owned(),
            "acc_plans_items:dates-in-order".to_owned()
        )]
    );
}

/// Kn-dev spec p11/07 R19: a package's reports and folders are written as the consenting admin,
/// each under the module's own prefix.
#[test]
fn reports_are_package_rows_under_the_module() {
    use core_model::ModuleWrite;
    let types = core_types();
    let named = |names: &[&str]| -> Value { names.iter().map(|name| json!({"name": name})).collect() };
    for kind in ["reports", "report-folders"] {
        assert_eq!(
            types.collection(kind).unwrap().spec.module_write,
            Some(ModuleWrite::User),
            "{kind}"
        );
        let file = crate::package::TreeFile {
            path: format!("records/{kind}.json"),
            content:
                json!({"collection": kind, "records": named(&["acc-plans.sales", "sales", "acc-other.sales", "acc-plans."])})
                    .to_string(),
        };
        let items = crate::plan::items(&[file], "acc-plans", &types);
        let kept: Vec<&str> = items.items.keys().map(|node| node.key.as_str()).collect();
        assert_eq!(kept, ["acc-plans.sales"], "{kind}");
        let codes: Vec<&str> = items.blockers.iter().map(|finding| finding.code).collect();
        assert_eq!(codes, ["MODULE_NAME_NOT_ALLOWED"; 3], "{kind}");
    }
}
