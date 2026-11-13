use serde_json::{Value, json};
use uuid::Uuid;

use super::*;

const VECTORS: &str = include_str!("../../../../schemas/modules/module-plan-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

#[test]
fn digest_vectors() {
    let file = vectors();
    assert_eq!(file["domain"].as_str().unwrap().as_bytes(), DOMAIN);
    for item in file["items"].as_array().unwrap() {
        let form = item["item"].as_object().unwrap();
        assert_eq!(item_hash(form), item["itemHash"], "{}", item["name"]);
    }
    for grant in file["grants"].as_array().unwrap() {
        assert_eq!(
            grants::grants_digest(&grant["grants"]),
            grant["digest"],
            "{}",
            grant["name"]
        );
    }
    let mut by_name = std::collections::BTreeMap::new();
    for plan in file["plans"].as_array().unwrap() {
        let computed = digest(&plan["input"]);
        assert_eq!(computed, plan["digest"], "{}", plan["name"]);
        by_name.insert(plan["name"].as_str().unwrap().to_owned(), computed);
    }
    for pair in file["differ"].as_array().unwrap() {
        let (a, b) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        assert_ne!(by_name[a], by_name[b], "{a} and {b}");
    }
}

fn shown(step: &Value) -> ShownStep {
    let action = match step["action"].as_str().unwrap() {
        "create" => "create",
        "update" => "update",
        "replace" => "replace",
        "adopt" => "adopt",
        "keep" => "keep",
        "keep-modified" => "keep-modified",
        "keep-deleted" => "keep-deleted",
        "delete" => "delete",
        "orphan" => "orphan",
        other => panic!("{other}"),
    };
    let decision = match step["decision"].as_str().unwrap() {
        "create" => "create",
        "update" => "update",
        "adopt" => "adopt",
        "keep" => "keep",
        "keep-modified" => "keep-modified",
        "keep-deleted" => "keep-deleted",
        "delete" => "delete",
        "orphan" => "orphan",
        other => panic!("{other}"),
    };
    ShownStep {
        action,
        node: NodeId::new(step["type"].as_str().unwrap(), step["key"].as_str().unwrap()),
        decision,
        item_hash: step["itemHash"].as_str().unwrap().to_owned(),
        destructive: false,
        cascade: Vec::new(),
        records: None,
    }
}

fn assembly_of(input: &Value) -> Assembly<'static> {
    let destructive: Vec<(String, String)> = input["destructive"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["type"].as_str().unwrap().to_owned(),
                d["key"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let steps = input["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let mut step = shown(s);
            step.destructive = destructive.contains(&(step.node.kind.clone(), step.node.key.clone()));
            step
        })
        .collect();
    let operation = Operation::parse(input["operation"].as_str().unwrap()).unwrap();
    let version = input["version"].as_object().map(|v| VersionRef {
        id: v["id"].as_str().unwrap().parse().unwrap(),
        manifest_sha256: v["manifestSha256"].as_str().unwrap().to_owned(),
        package_sha256: v["packageSha256"].as_str().unwrap().to_owned(),
    });
    let grants_file = vectors();
    let install = input["install"].as_object().map(|i| {
        let stored = grants_file["grants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["digest"] == i["grantsDigest"])
            .unwrap()["grants"]
            .clone();
        InstallRef {
            id: i["id"].as_str().unwrap().parse().unwrap(),
            version: i["version"].as_str().unwrap().to_owned(),
            enabled: i["enabled"].as_bool().unwrap(),
            grants: stored,
        }
    });
    let blockers = input["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let code: &'static str = Box::leak(b["code"].as_str().unwrap().to_owned().into_boxed_str());
            let mut finding = Finding::new(code, b["detail"].as_str().unwrap());
            finding.pointer = b["pointer"].as_str().map(str::to_owned);
            finding.meta = b.get("meta").cloned();
            finding
        })
        .collect();
    Assembly {
        tenant_id: input["tenantId"].as_str().unwrap().parse().unwrap(),
        operation,
        module_id: "acc-example",
        from_version: None,
        to_version: None,
        version,
        install,
        remove_data: input["removeData"].as_bool().unwrap(),
        consent: input["consent"].clone(),
        steps,
        access: input["access"].as_array().unwrap().clone(),
        adopted: Vec::new(),
        kept: Vec::new(),
        data_stays: Value::Null,
        blockers,
        warnings: Vec::new(),
        empty: false,
        settings: Vec::new(),
        dead_letters: 0,
    }
}

#[test]
fn the_assembly_builds_each_vectors_input() {
    for plan in vectors()["plans"].as_array().unwrap() {
        let assembly = assembly_of(&plan["input"]);
        assert_eq!(assembly.digest_input(), plan["input"], "{}", plan["name"]);
        assert_eq!(assembly.finish().digest, plan["digest"], "{}", plan["name"]);
    }
}

/// Kn-dev spec p4/05 C19: an uninstall lists the install's dead letters as destructive, with their
/// count; the digest holds the entry, not the count, which moves while the plan waits.
#[test]
fn an_uninstall_lists_the_dead_letters_it_deletes() {
    let file = vectors();
    let Some(plan) = file["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["input"]["operation"] == "uninstall")
    else {
        panic!("a vector uninstalls");
    };
    let mut assembly = assembly_of(&plan["input"]);
    assert!(!assembly.destructive().iter().any(|d| d["type"] == DEAD_LETTERS));
    assembly.dead_letters = 3;
    let install = assembly.install.as_ref().unwrap().id;
    let listed = assembly.destructive();
    assert!(
        listed.contains(&json!({"type": DEAD_LETTERS, "key": install, "count": 3})),
        "{listed:?}"
    );
    let digest = assembly.finish().digest;
    assembly.dead_letters = 7;
    assert_eq!(assembly.finish().digest, digest);
}

#[test]
fn counts_and_warnings_are_not_in_the_digest() {
    let file = vectors();
    let plan = &file["plans"][0];
    let mut assembly = assembly_of(&plan["input"]);
    assembly.warnings.push(Finding::at(
        "CREDENTIAL_MISSING",
        "No credential named relay yet",
        "/credentials/0",
    ));
    assembly.blockers.push(
        Finding::at(
            installs::CONSENT_EXCEEDS_CALLER,
            "You do not hold ACC_EXAMPLE__SYNC",
            "/permissions/system/0",
        )
        .with_meta(json!({"grant": "ACC_EXAMPLE__SYNC"})),
    );
    for step in &mut assembly.steps {
        step.records = Some(Some(42));
    }
    let document = assembly.finish();
    assert_eq!(document.digest, plan["digest"]);
    assert_eq!(document.attributes["warnings"][0]["code"], "CREDENTIAL_MISSING");
    assert_eq!(
        document.attributes["blockers"][0]["code"],
        installs::CONSENT_EXCEEDS_CALLER
    );
    assert_eq!(document.attributes["package"]["steps"][0]["records"], 42);
}

fn side<'a>(manifest: &'a Value, base_url: Option<&'a str>, source: &'a str) -> Side<'a> {
    Side {
        manifest,
        base_url,
        ui_sha256: None,
        source,
    }
}

#[test]
fn widening_table() {
    let before = json!({
        "permissions": {
            "system": ["ACC_EXAMPLE__SYNC"],
            "objects": [{"collection": "invoices", "actions": ["read"]}],
            "fields": [{"collection": "invoices", "field": "total", "visibility": "HIDDEN"}],
        },
        "egress": {"hosts": ["api.example.com:443"]},
        "credentials": [{"key": "relay", "type": "smtp-login"}],
        "requires": [],
    });
    let after = json!({
        "permissions": {
            "system": ["ACC_EXAMPLE__SYNC", "VIEW_SETUP"],
            "objects": [{"collection": "invoices", "actions": ["read", "create"]}],
            "fields": [{"collection": "invoices", "field": "total", "visibility": "READ_ONLY"}],
        },
        "egress": {"hosts": ["api.example.com:443", "files.example.com:443"]},
        "credentials": [{"key": "relay", "type": "smtp-login"}, {"key": "api", "type": "bearer"}],
        "requires": [{"port": "mail.send", "version": 1}],
        "jobs": [{"key": "sync", "schedule": "0 * * * *"}],
    });
    let mut old = side(&before, Some("https://modules.example.com/acc"), "tenant");
    let mut new = side(&after, Some("https://modules.example.com/acc/v2"), "tenant");
    old.ui_sha256 = None;
    new.ui_sha256 = None;
    let found = widened(&old, &new);
    let kinds: Vec<(&str, &str)> = found
        .iter()
        .map(|w| (w["kind"].as_str().unwrap(), w["pointer"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("system", "/permissions/system/1"),
            ("object", "/permissions/objects/0/actions"),
            ("field", "/permissions/fields/0"),
            ("capability", "/jobs/0"),
            ("egress", "/egress/hosts/1"),
            ("credential", "/credentials/1"),
            ("requires", "/requires/0"),
        ]
    );
    assert!(widened(&old, &old).is_empty(), "the same version widens nothing");
    let narrowed = widened(&new, &old);
    assert!(
        narrowed.iter().all(|w| w["kind"] != "system" && w["kind"] != "egress"),
        "a narrower version is no widening: {narrowed:?}"
    );
}

#[test]
fn ui_widens_when_its_bundle_changes() {
    let manifest = json!({"ui": {"manifest": {"url": "https://modules.example.com/ui.json"}}});
    let mut old = side(&manifest, None, "tenant");
    old.ui_sha256 = Some("aa");
    let mut new = side(&manifest, None, "tenant");
    new.ui_sha256 = Some("bb");
    let found = widened(&old, &new);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["kind"], "ui");
    assert_eq!(found[0]["pointer"], "/ui");
}

#[test]
fn source_change_widens() {
    let manifest = json!({});
    let found = widened(&side(&manifest, None, "tenant"), &side(&manifest, None, "platform"));
    assert_eq!(
        found,
        [json!({"kind": "source", "pointer": "", "before": "tenant", "after": "platform"})]
    );
}

#[test]
fn base_url_origin_change_widens() {
    let manifest = json!({});
    let same_origin = widened(
        &side(&manifest, Some("https://modules.example.com/a"), "tenant"),
        &side(&manifest, Some("https://modules.example.com/b"), "tenant"),
    );
    assert!(
        same_origin.is_empty(),
        "a path change keeps the origin: {same_origin:?}"
    );
    for (before, after) in [
        (Some("https://modules.example.com"), Some("https://other.example.com")),
        (
            Some("https://modules.example.com"),
            Some("https://modules.example.com:8443"),
        ),
        (Some("https://modules.example.com"), Some("http://modules.example.com")),
        (None, Some("https://modules.example.com")),
        (Some("https://modules.example.com"), None),
    ] {
        let found = widened(&side(&manifest, before, "tenant"), &side(&manifest, after, "tenant"));
        assert_eq!(found.len(), 1, "{before:?} to {after:?}");
        assert_eq!(found[0]["kind"], "baseUrl");
    }
}

#[test]
fn required_port_needs_an_enabled_or_distribution_provider() {
    let manifest = json!({"requires": [
        {"port": "mail.send", "version": 1},
        {"port": "search.index", "version": 2, "optional": true},
        {"port": "files.store", "version": 3},
    ]});
    let providers = vec![
        ("notify".to_owned(), "mail.send".to_owned(), 1),
        ("search".to_owned(), "search.index".to_owned(), 1),
        ("files-b".to_owned(), "files.store".to_owned(), 3),
        ("files-a".to_owned(), "files.store".to_owned(), 4),
    ];
    let (shown, blockers, warnings) = requires(&manifest, &providers);
    assert_eq!(shown[0]["provider"], "notify");
    assert_eq!(shown[1]["provider"], Value::Null);
    assert_eq!(
        shown[2]["provider"], "files-a",
        "the least module id that provides the version"
    );
    assert!(blockers.is_empty());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, "PORT_UNAVAILABLE");
    assert_eq!(warnings[0].pointer.as_deref(), Some("/requires/1"));

    let (_, blockers, _) = requires(&manifest, &providers[1..]);
    assert_eq!(blockers.len(), 1);
    assert_eq!(blockers[0].pointer.as_deref(), Some("/requires/0"));
}

#[test]
fn egress_lists_the_base_url_host_first_once() {
    let manifest = json!({"egress": {"hosts": ["api.example.com:443", "modules.example.com:443"]}});
    assert_eq!(
        egress(&manifest, Some("https://modules.example.com/acc")),
        ["modules.example.com:443", "api.example.com:443"]
    );
}

#[test]
fn credentials_missing_are_warnings() {
    let manifest = json!({"credentials": [{"key": "relay", "type": "smtp-login"}, {"key": "api", "type": "bearer"}]});
    let present = ["api".to_owned()].into_iter().collect();
    let (shown, warnings) = credentials(&manifest, &present);
    assert_eq!(
        shown[0],
        json!({"key": "relay", "type": "smtp-login", "present": false})
    );
    assert_eq!(shown[1]["present"], true);
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].pointer.as_deref(), Some("/credentials/0"));
}

#[test]
fn ui_runs_same_origin_only_for_platform_source() {
    let manifest = json!({"ui": {}});
    assert_eq!(
        ui(&manifest, Some("cc"), true),
        json!({"sha256": "cc", "runs": "same-origin"})
    );
    assert_eq!(
        ui(&manifest, Some("cc"), false),
        json!({"sha256": "cc", "runs": "isolated"})
    );
    assert_eq!(ui(&json!({}), None, false), Value::Null);
}

fn body(attributes: Value, relationships: Value, kind: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"data": {"type": kind, "attributes": attributes, "relationships": relationships}}))
        .unwrap()
}

fn rel(kind: &str) -> Value {
    json!({"data": {"type": kind, "id": Uuid::nil()}})
}

fn pointer_of(error: &core_authz::error::ApiError) -> Option<&str> {
    error.errors().first()?.pointer("/source/pointer")?.as_str()
}

#[test]
fn requests_name_what_their_operation_needs() {
    let version = json!({"moduleVersion": rel("module-versions")});
    let both = json!({"moduleVersion": rel("module-versions"), "tenantModule": rel("tenant-modules")});
    let install = json!({"tenantModule": rel("tenant-modules")});

    let ok = parse(
        &body(json!({"operation": "install"}), version.clone(), installs::PLANS),
        false,
    )
    .unwrap();
    assert_eq!(ok.operation, Operation::Install);
    assert!(ok.version.is_some() && ok.install.is_none());
    parse(
        &body(json!({"operation": "upgrade"}), both.clone(), installs::PLANS),
        false,
    )
    .unwrap();
    let removal = parse(
        &body(
            json!({"operation": "uninstall", "removeData": true}),
            install.clone(),
            installs::PLANS,
        ),
        false,
    )
    .unwrap();
    assert!(removal.remove_data);

    for (attributes, relationships, pointer) in [
        (
            json!({"operation": "install"}),
            both.clone(),
            "/data/relationships/tenantModule",
        ),
        (
            json!({"operation": "upgrade"}),
            version.clone(),
            "/data/relationships/tenantModule",
        ),
        (
            json!({"operation": "uninstall"}),
            both,
            "/data/relationships/moduleVersion",
        ),
        (
            json!({"operation": "install", "removeData": false}),
            version.clone(),
            "/data/attributes/removeData",
        ),
        (
            json!({"operation": "reinstall"}),
            version.clone(),
            "/data/attributes/operation",
        ),
        (
            json!({"operation": "install", "planDigest": "x"}),
            version.clone(),
            "/data/attributes/planDigest",
        ),
    ] {
        let error = parse(&body(attributes, relationships, installs::PLANS), false).unwrap_err();
        assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
        assert_eq!(pointer_of(&error), Some(pointer));
    }

    let error = parse(
        &body(json!({"operation": "install"}), version.clone(), installs::APPLIES),
        true,
    )
    .unwrap_err();
    assert_eq!(pointer_of(&error), Some("/data/attributes/planDigest"));
    let apply = parse(
        &body(
            json!({"operation": "install", "planDigest": "ab", "allowDestructive": true}),
            version,
            installs::APPLIES,
        ),
        true,
    )
    .unwrap();
    assert_eq!(apply.plan_digest.as_deref(), Some("ab"));
    assert!(apply.allow_destructive);
}

#[test]
fn module_permission_names_carry_the_module_prefix() {
    assert_eq!(permission_prefix("acc-example"), "ACC_EXAMPLE__");
    let row = |extra: Value| -> serde_json::Map<String, Value> {
        let mut row = json!({"name": "ACC_EXAMPLE__SYNC"});
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        row.as_object().unwrap().clone()
    };
    let prefix = permission_prefix("acc-example");
    assert_eq!(
        module_permission_problem(&prefix, "ACC_EXAMPLE__SYNC", &row(json!({}))),
        None
    );
    assert!(module_permission_problem(&prefix, "SYNC", &row(json!({}))).is_some());
    assert!(module_permission_problem(&prefix, "OTHER__SYNC", &row(json!({}))).is_some());
    assert!(module_permission_problem(&prefix, "ACC_EXAMPLE__", &row(json!({}))).is_some());
}

#[test]
fn module_permissions_have_no_data_actions_or_copies() {
    let prefix = permission_prefix("acc-example");
    for extra in [
        json!({"dataActions": ["read"]}),
        json!({"copies": ["VIEW_SETUP"]}),
        json!({"platformOnly": true}),
        json!({"serviceGrantable": false}),
    ] {
        let mut row = json!({"name": "ACC_EXAMPLE__SYNC"});
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        assert!(
            module_permission_problem(&prefix, "ACC_EXAMPLE__SYNC", row.as_object().unwrap()).is_some(),
            "{extra}"
        );
    }
    let empty = json!({"name": "ACC_EXAMPLE__SYNC", "dataActions": [], "copies": [], "platformOnly": false});
    assert_eq!(
        module_permission_problem(&prefix, "ACC_EXAMPLE__SYNC", empty.as_object().unwrap()),
        None
    );
}

#[test]
fn decisions_name_the_engine_actions() {
    use core_config::plan::Action;
    for (action, decision) in [
        (Action::Create, "create"),
        (Action::Update, "update"),
        (Action::Replace, "update"),
        (Action::Delete, "delete"),
        (Action::Adopt, "adopt"),
        (Action::KeepModified, "keep-modified"),
        (Action::KeepDeleted, "keep-deleted"),
        (Action::Orphan, "orphan"),
    ] {
        assert_eq!(super::decision(action), decision, "{action:?}");
    }
}

#[test]
fn apply_counts_group_kept_rows() {
    let step = |decision: &'static str| ShownStep {
        action: decision,
        node: NodeId::new("fields", "a.b"),
        decision,
        item_hash: String::new(),
        destructive: false,
        cascade: Vec::new(),
        records: None,
    };
    let counted = counts(&[
        step("create"),
        step("create"),
        step("keep-modified"),
        step("keep"),
        step("orphan"),
    ]);
    assert_eq!(
        counted,
        json!({"create": 2, "update": 0, "adopt": 0, "delete": 0, "keep": 2, "orphan": 1})
    );
}

/// C7, C29: the module host writes the catalog's `moduleWrite: host` types, whatever a version's
/// files hold, so an uninstall (no files) removes a permission as the writer that created it.
#[test]
fn host_types_are_the_catalogs() {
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
    let types = core_metadata::config::ConfigTypes::new(std::sync::Arc::new(registry));
    let hosted = crate::plan::host_types(&types);
    assert!(hosted.contains("permissions"), "{hosted:?}");
    assert!(
        !hosted.contains("collections") && !hosted.contains("fields"),
        "{hosted:?}"
    );
    for name in &hosted {
        assert_eq!(
            types.collection(name).unwrap().spec.module_write,
            Some(core_model::ModuleWrite::Host)
        );
    }
}

fn routes_file(routes: Value) -> kn_routes::module::ModuleRoutesFile {
    kn_routes::module::check_value(&json!({"formatVersion": 1, "routes": routes})).unwrap()
}

/// Spec p4/06 C6: each kind of change to `module-routes.json` that widens consent, and each that
/// does not.
#[test]
fn route_widening_table() {
    let base = json!({"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required",
        "permission": "API_ACCESS"});
    let with = |change: Value| {
        let mut route = base.clone();
        for (name, value) in change.as_object().unwrap() {
            if value.is_null() {
                route.as_object_mut().unwrap().remove(name);
            } else {
                route[name] = value.clone();
            }
        }
        route
    };
    let old = routes_file(json!([base]));
    let widened = |after: Value| route_widening(Some(&old), Some(&routes_file(after)));

    // Each change that widens: (the new file, the pointer, before, after).
    for (name, after, pointer, was, now) in [
        (
            "an added route",
            json!([base, {"key": "me", "path": "/me", "methods": ["GET"], "auth": "required",
                "permission": "API_ACCESS"}]),
            "/routes/1",
            Value::Null,
            json!({"key": "me", "path": "/me", "methods": ["GET"], "kind": "http", "auth": "required",
                "permission": "API_ACCESS"}),
        ),
        (
            "a route that becomes public",
            json!([with(json!({"auth": "public", "permission": null}))]),
            "/routes/0",
            json!({"auth": "required", "permission": "API_ACCESS"}),
            json!({"auth": "public", "permission": null}),
        ),
        (
            "a changed permission",
            json!([with(json!({"permission": "ACC_BILLING__VIEW"}))]),
            "/routes/0",
            json!({"auth": "required", "permission": "API_ACCESS"}),
            json!({"auth": "required", "permission": "ACC_BILLING__VIEW"}),
        ),
        (
            "an added method",
            json!([with(json!({"methods": ["GET", "POST"]}))]),
            "/routes/0",
            json!({"methods": ["GET"]}),
            json!({"methods": ["GET", "POST"]}),
        ),
        (
            "a changed kind",
            json!([with(json!({"kind": "sse"}))]),
            "/routes/0",
            json!({"kind": "http"}),
            json!({"kind": "sse"}),
        ),
        (
            "a changed path",
            json!([with(json!({"path": "/plans/*"}))]),
            "/routes/0",
            json!({"path": "/plans"}),
            json!({"path": "/plans/*"}),
        ),
    ] {
        assert_eq!(
            widened(after),
            vec![
                json!({"kind": "capability", "file": "module-routes.json", "pointer": pointer,
                "before": was, "after": now})
            ],
            "{name}"
        );
    }

    // Each change that does not.
    let wide = routes_file(json!([
        with(json!({"methods": ["GET", "POST"]})),
        {"key": "hook", "path": "/hook", "methods": ["POST"], "auth": "public"},
    ]));
    for (name, after) in [
        ("the same file", json!([base])),
        ("a removed method", json!([with(json!({"methods": ["GET"]}))])),
        ("a removed route", json!([with(json!({"methods": ["GET", "POST"]}))])),
        (
            "a changed timeoutMs",
            json!([with(json!({"methods": ["GET", "POST"], "timeoutMs": 60000})), {"key": "hook", "path": "/hook", "methods": ["POST"], "auth": "public"}]),
        ),
        (
            "a changed maxBodyBytes",
            json!([with(json!({"methods": ["GET", "POST"], "maxBodyBytes": 1024})), {"key": "hook", "path": "/hook", "methods": ["POST"], "auth": "public"}]),
        ),
        (
            "a public route that needs a permission",
            json!([with(json!({"methods": ["GET", "POST"]})), {"key": "hook", "path": "/hook", "methods": ["POST"], "auth": "required", "permission": "API_ACCESS"}]),
        ),
    ] {
        assert_eq!(
            route_widening(Some(&wide), Some(&routes_file(after))),
            Vec::<Value>::new(),
            "{name}"
        );
    }
    // A version that drops the file widens nothing; a first file widens with every route.
    assert!(route_widening(Some(&old), None).is_empty());
    assert_eq!(route_widening(None, Some(&old)).len(), 1);
    // Several members of one route are one widening.
    let both = widened(json!([with(
        json!({"auth": "public", "permission": null, "methods": ["GET", "POST"]})
    )]));
    assert_eq!(both.len(), 1);
    assert_eq!(
        both[0]["after"],
        json!({"auth": "public", "permission": null, "methods": ["GET", "POST"]})
    );
}
