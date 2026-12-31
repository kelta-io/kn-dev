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
            delegated_grants: None,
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
        entitlement_rows: 0,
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
    let old = side(&before, Some("https://modules.example.com/acc"), "tenant");
    let new = side(&after, Some("https://modules.example.com/acc/v2"), "tenant");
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
    // Kn-dev spec p8/41 R14, R25, R27: a second address is a new route with its own permission,
    // so the upgrade asks for consent again; another title alone grants nothing.
    let route = |key: &str, path: &str, permission: &str, title: Option<&str>| {
        let mut route = json!({"key": key, "path": path, "methods": ["GET", "POST"], "auth": "required",
            "permission": permission, "kind": "sse", "actsFor": "caller", "oauthResource": true});
        if let Some(title) = title {
            route["title"] = json!(title);
        }
        route
    };
    let user = route("mcp", "/", "KN_MCP__USE", None);
    let one = routes_file(json!([user]));
    let two = |title: &str| {
        routes_file(json!([
            user,
            route("mcp-admin", "/admin", "KN_MCP__ADMIN", Some(title))
        ]))
    };
    let added = route_widening(Some(&one), Some(&two("workspace setup")));
    assert_eq!(added.len(), 1, "{added:?}");
    assert_eq!(added[0]["pointer"], "/routes/1");
    assert_eq!(added[0]["after"]["permission"], "KN_MCP__ADMIN");
    assert_eq!(added[0]["after"]["oauthResource"], true);
    assert!(route_widening(Some(&two("workspace setup")), Some(&two("setup"))).is_empty());
}

/// Kn-dev spec p4/16 C6: a stored version whose manifest has a `ui` is retired. A plan to install
/// it, to upgrade to it or to enable an install on it (an enable re-plans the install's own
/// version as an upgrade to it) carries the blocker `MODULE_UI_RETIRED` at `/ui`; a version
/// without one carries none, and a `ui` no longer widens or adds a consent member.
#[test]
fn retired_version_blocks_install_upgrade_enable() {
    let retired = json!({"ui": {"manifest": {"path": "ui/ui-manifest.json", "sha256": "a".repeat(64)}}});
    let found = retired_ui(&retired).expect("a retired version is blocked");
    assert_eq!(found.code, "MODULE_UI_RETIRED");
    assert_eq!(found.pointer.as_deref(), Some("/ui"));
    assert_eq!(
        found.detail,
        "This version ships UI code, which Kelta no longer runs. Install a version without it."
    );
    assert!(retired_ui(&json!({"jobs": []})).is_none());
    // The `ui` member is no consent item: moving to or from a retired version widens nothing.
    let plain = json!({});
    assert!(widened(&side(&plain, None, "tenant"), &side(&retired, None, "tenant")).is_empty());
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

fn provided(module: &str, port: &str, version: u64, description: Option<&str>) -> Provided {
    Provided {
        module: module.to_owned(),
        port: port.to_owned(),
        version,
        description: description.map(str::to_owned),
    }
}

/// Spec p4/03 C12, kn-dev spec p4/07 C3: a required port is met by its namespace's module at the
/// version or later, an enabled install's or a distribution version's; the consent names the
/// provider and its description.
#[test]
fn required_port_needs_an_enabled_or_distribution_provider() {
    let manifest = json!({"requires": [
        {"port": "kn-notify.send", "version": 1},
        {"port": "acc-search.index", "version": 2, "optional": true},
        {"port": "acc-files.store", "version": 3},
    ]});
    let providers = vec![
        // The distribution's kn-notify.
        provided("kn-notify", "kn-notify.send", 1, Some("Sends one templated mail.")),
        // An enabled install below the version.
        provided("acc-search", "acc-search.index", 1, None),
        // A later version meets an earlier requirement.
        provided("acc-files", "acc-files.store", 4, Some("Stores files.")),
    ];
    let (shown, blockers, warnings) = requires(&manifest, &providers);
    assert_eq!(
        shown[0],
        json!({"port": "kn-notify.send", "version": 1, "optional": false, "provider": "kn-notify",
            "description": "Sends one templated mail."})
    );
    assert_eq!(
        shown[1],
        json!({"port": "acc-search.index", "version": 2, "optional": true, "provider": null,
            "description": null})
    );
    assert_eq!(shown[2]["provider"], "acc-files");
    assert_eq!(shown[2]["description"], "Stores files.");
    assert!(blockers.is_empty());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, "PORT_UNAVAILABLE");
    assert_eq!(warnings[0].pointer.as_deref(), Some("/requires/1"));

    // No provider: the blocker at the entry.
    let (shown, blockers, _) = requires(&manifest, &providers[1..]);
    assert_eq!(shown[0]["provider"], Value::Null);
    assert_eq!(blockers.len(), 1);
    assert_eq!(blockers[0].code, "PORT_UNAVAILABLE");
    assert_eq!(blockers[0].pointer.as_deref(), Some("/requires/0"));

    // Only the port's namespace provides it: another module's entry for the name (a version
    // stored before C1) is no provider.
    let foreign = vec![provided("acc-other", "kn-notify.send", 1, None)];
    let (_, blockers, _) = requires(
        &json!({"requires": [{"port": "kn-notify.send", "version": 1}]}),
        &foreign,
    );
    assert_eq!(blockers.len(), 1);

    // `provides` reads the description.
    let found = provides(
        "acc-files",
        &json!({"provides": [{"port": "acc-files.store", "version": 4, "description": "Stores files.",
            "operations": [{"op": "put"}]}]}),
    );
    assert_eq!(
        found,
        [provided("acc-files", "acc-files.store", 4, Some("Stores files."))]
    );
}

fn provider_manifest(ports: &[(&str, u64)]) -> Value {
    json!({"provides": ports.iter().map(|(port, version)| json!({
        "port": port, "version": version, "operations": [{"op": "send"}]
    })).collect::<Vec<_>>()})
}

/// The prefix table a refusal's ids are wired with.
fn installs_table() -> Prefixes {
    Prefixes::of([(installs::TYPE, "tmo")])
}

fn dependant(install: u128, module: &str, port: &str, version: u64, optional: bool) -> Vec<Required> {
    required(
        Uuid::from_u128(install),
        module,
        &json!({"requires": [{"port": port, "version": version, "optional": optional}]}),
    )
}

/// Kn-dev spec p4/07 C5: an uninstall of a provider an enabled install requires is in use, and
/// names the dependants.
#[test]
fn uninstall_of_a_required_provider_is_in_use() {
    let before = provider_manifest(&[("acc-mail.send", 2), ("acc-mail.lists", 1)]);
    let mut dependants = dependant(1, "acc-crm", "acc-mail.send", 1, false);
    dependants.extend(dependant(2, "acc-shop", "acc-other.thing", 1, false));
    let finding = in_use(&installs_table(), "acc-mail", &before, None, &dependants).expect("in use");
    assert_eq!(finding.code, "MODULE_PORT_IN_USE");
    assert_eq!(
        finding.meta,
        Some(json!({"dependants": [{
            "tenantModule": installs_table().wire(installs::TYPE, &Uuid::from_u128(1).to_string()),
            "moduleId": "acc-crm",
            "port": "acc-mail.send",
            "version": 1,
        }]}))
    );
    // Nothing requires its ports: no blocker.
    assert_eq!(
        in_use(&installs_table(), "acc-mail", &before, None, &dependants[1..]),
        None
    );
    assert_eq!(in_use(&installs_table(), "acc-mail", &before, None, &[]), None);
}

/// Kn-dev spec p4/07 C5: an upgrade that drops a required port, or serves it below a dependant's
/// version, is in use; one that keeps it at the version or later is not.
#[test]
fn an_upgrade_that_drops_a_required_port_is_in_use() {
    let before = provider_manifest(&[("acc-mail.send", 2), ("acc-mail.lists", 1)]);
    let mut dependants = dependant(1, "acc-crm", "acc-mail.send", 2, false);
    dependants.extend(dependant(2, "acc-shop", "acc-mail.lists", 1, false));

    let dropped = provider_manifest(&[("acc-mail.send", 2)]);
    let finding = in_use(&installs_table(), "acc-mail", &before, Some(&dropped), &dependants).expect("dropped");
    let listed = &finding.meta.as_ref().unwrap()["dependants"];
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["moduleId"], "acc-shop");
    assert_eq!(listed[0]["port"], "acc-mail.lists");

    let lowered = provider_manifest(&[("acc-mail.send", 1), ("acc-mail.lists", 1)]);
    let finding = in_use(&installs_table(), "acc-mail", &before, Some(&lowered), &dependants).expect("lowered");
    let listed = &finding.meta.as_ref().unwrap()["dependants"];
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["moduleId"], "acc-crm");
    assert_eq!(listed[0]["version"], 2);

    let kept = provider_manifest(&[("acc-mail.send", 3), ("acc-mail.lists", 1), ("acc-mail.extra", 1)]);
    assert_eq!(
        in_use(&installs_table(), "acc-mail", &before, Some(&kept), &dependants),
        None
    );
    // Enable plans the installed version against itself: nothing is dropped.
    assert_eq!(
        in_use(&installs_table(), "acc-mail", &before, Some(&before), &dependants),
        None
    );
}

/// Kn-dev spec p4/07 C5: an optional dependant blocks neither an uninstall nor an upgrade.
#[test]
fn an_optional_dependant_does_not_block() {
    let before = provider_manifest(&[("acc-mail.send", 2)]);
    let dependants = dependant(1, "acc-crm", "acc-mail.send", 2, true);
    assert_eq!(in_use(&installs_table(), "acc-mail", &before, None, &dependants), None);
    let dropped = provider_manifest(&[]);
    assert_eq!(
        in_use(&installs_table(), "acc-mail", &before, Some(&dropped), &dependants),
        None
    );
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
    assert!(hosted.contains(SYSTEM_GRANTS), "{hosted:?}");
    for name in hosted.iter().filter(|name| *name != SYSTEM_GRANTS) {
        assert_eq!(
            types.collection(name).unwrap().spec.module_write,
            Some(core_model::ModuleWrite::Host)
        );
    }
}

/// Kn-dev spec p5/14 C7: a package grants only a permission it declares itself, in its own
/// namespace and not `setupGrade`.
#[test]
fn a_package_grants_only_its_own_permissions() {
    let files = |grants: Value| {
        vec![
            crate::package::TreeFile {
                path: "records/permissions.json".into(),
                content: json!({"collection": "permissions", "records": [
                    {"name": "ACC_EXAMPLE__USE"},
                    {"name": "ACC_EXAMPLE__ADMIN", "setupGrade": true},
                ]})
                .to_string(),
            },
            crate::package::TreeFile {
                path: "records/profile-system-permissions.json".into(),
                content: json!({"collection": "profile-system-permissions", "records": grants}).to_string(),
            },
        ]
    };
    let prefix = permission_prefix("acc-example");
    let own = grantable_own_permissions(&files(json!([])), &prefix);
    assert_eq!(own, BTreeSet::from(["ACC_EXAMPLE__USE".to_owned()]));
    let row = |name: &str| json!({"profileId": "Standard User", "permissionName": name});
    assert_eq!(
        module_grant_problem(&prefix, &own, row("ACC_EXAMPLE__USE").as_object().unwrap()),
        None
    );
    for name in [
        "ACC_EXAMPLE__ADMIN",
        "ACC_EXAMPLE__UNDECLARED",
        "MANAGE_USERS",
        "OTHER__USE",
        "",
    ] {
        assert!(
            module_grant_problem(&prefix, &own, row(name).as_object().unwrap()).is_some(),
            "{name}"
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
        (
            "a route that acts and becomes an OAuth protected resource (kn-dev spec p8/07 C1)",
            json!([with(json!({"actsFor": "caller", "oauthResource": true}))]),
            "/routes/0",
            json!({"actsFor": null, "oauthResource": null}),
            json!({"actsFor": "caller", "oauthResource": true}),
        ),
        (
            "a newly listed request header (kn-dev spec p5/14 C4)",
            json!([with(json!({"requestHeaders": ["MCP-Protocol-Version"]}))]),
            "/routes/0",
            json!({"requestHeaders": []}),
            json!({"requestHeaders": ["MCP-Protocol-Version"]}),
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
    // Kn-dev spec p5/14 C4: a removed request header, or one listed again in another case,
    // widens nothing; a header added beside them does.
    let listing = routes_file(json!([with(
        json!({"requestHeaders": ["MCP-Protocol-Version", "X-Trace"]})
    )]));
    for (name, after) in [
        (
            "a removed request header",
            json!([with(json!({"requestHeaders": ["X-Trace"]}))]),
        ),
        ("every request header removed", json!([base])),
        (
            "a request header in another case",
            json!([with(json!({"requestHeaders": ["mcp-protocol-version", "X-Trace"]}))]),
        ),
    ] {
        assert_eq!(
            route_widening(Some(&listing), Some(&routes_file(after))),
            Vec::<Value>::new(),
            "{name}"
        );
    }
    assert_eq!(
        route_widening(
            Some(&listing),
            Some(&routes_file(json!([with(
                json!({"requestHeaders": ["X-Trace", "X-Hint"]})
            )])))
        ),
        vec![
            json!({"kind": "capability", "file": "module-routes.json", "pointer": "/routes/0",
            "before": {"requestHeaders": ["MCP-Protocol-Version", "X-Trace"]},
            "after": {"requestHeaders": ["X-Trace", "X-Hint"]}})
        ]
    );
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

/// Kn-dev spec p8/07 C1: an acting route that gains `oauthResource` widens (`before.oauthResource`
/// null, `after.oauthResource` true); one that keeps or drops it does not; a new resource route
/// shows the flag.
/// Kn-dev spec p9/06 R46: an upgrade that opens a route below the root, or moves it from `self`
/// to `reach`, widens; one that closes it does not, and an added route names its `tree`.
#[test]
fn opening_a_route_below_the_root_widens() {
    let route = |tree: Option<&str>| {
        let mut route = json!({"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required",
            "permission": "API_ACCESS", "actsFor": "caller"});
        if let Some(tree) = tree {
            route["tree"] = json!(tree);
        }
        routes_file(json!([route]))
    };
    let entry = |before: Value, after: Value| {
        vec![
            json!({"kind": "capability", "file": "module-routes.json", "pointer": "/routes/0",
            "before": {"tree": before}, "after": {"tree": after}}),
        ]
    };
    assert_eq!(
        route_widening(Some(&route(None)), Some(&route(Some("self")))),
        entry(Value::Null, json!("self"))
    );
    assert_eq!(
        route_widening(Some(&route(Some("root-only"))), Some(&route(Some("self")))),
        entry(json!("root-only"), json!("self"))
    );
    assert_eq!(
        route_widening(Some(&route(Some("self"))), Some(&route(Some("reach")))),
        entry(json!("self"), json!("reach"))
    );
    // Closing, or keeping, widens nothing.
    for (before, after) in [
        (Some("reach"), Some("self")),
        (Some("self"), None),
        (Some("self"), Some("root-only")),
        (Some("self"), Some("self")),
        (None, Some("root-only")),
    ] {
        assert!(
            route_widening(Some(&route(before)), Some(&route(after))).is_empty(),
            "{before:?} -> {after:?}"
        );
    }
    // A new route below the root names its tree.
    let added = route_widening(None, Some(&route(Some("self"))));
    assert_eq!(added[0]["after"]["tree"], "self");
}

#[test]
fn oauth_resource_widens() {
    let route = |flag: bool| {
        let mut route = json!({"key": "mcp", "path": "/", "methods": ["POST"], "auth": "required",
            "permission": "API_ACCESS", "kind": "sse", "actsFor": "caller"});
        if flag {
            route["oauthResource"] = json!(true);
        }
        routes_file(json!([route]))
    };
    assert_eq!(
        route_widening(Some(&route(false)), Some(&route(true))),
        vec![
            json!({"kind": "capability", "file": "module-routes.json", "pointer": "/routes/0",
            "before": {"oauthResource": null}, "after": {"oauthResource": true}})
        ]
    );
    assert!(route_widening(Some(&route(true)), Some(&route(true))).is_empty());
    assert!(route_widening(Some(&route(true)), Some(&route(false))).is_empty());
    let added = route_widening(None, Some(&route(true)));
    assert_eq!(added.len(), 1);
    assert_eq!(added[0]["after"]["oauthResource"], true);
    assert_eq!(added[0]["after"]["actsFor"], "caller");
    assert!(
        route_widening(None, Some(&route(false)))[0]["after"]
            .get("oauthResource")
            .is_none()
    );
}

/// Kn-dev spec p4/12 C19: a new redirect answer and an added host widen, at the answer's own
/// pointer; a removed host or answer does not, and a new route carries its answer.
#[test]
fn redirect_host_widens() {
    let route = |answer: Option<Value>| {
        let mut route = json!({"key": "checkout", "path": "/checkout", "methods": ["POST"], "auth": "required",
            "permission": "API_ACCESS"});
        if let Some(answer) = answer {
            route["answer"] = answer;
        }
        route
    };
    let redirect = |hosts: &[&str]| json!({"kind": "redirect", "hosts": hosts});
    let file = |answer: Option<Value>| routes_file(json!([route(answer)]));
    let widened = |before: Option<Value>, after: Option<Value>| route_widening(Some(&file(before)), Some(&file(after)));

    let one = redirect(&["checkout.example.com"]);
    let two = redirect(&["checkout.example.com", "pay.example.com"]);
    for (name, before, after) in [
        ("a new redirect answer", None, Some(one.clone())),
        ("an added host", Some(one.clone()), Some(two.clone())),
    ] {
        let found = widened(before.clone(), after.clone());
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        assert_eq!(found[0]["kind"], "capability", "{name}");
        assert_eq!(found[0]["file"], "module-routes.json", "{name}");
        assert_eq!(found[0]["pointer"], "/routes/0/answer", "{name}");
        assert_eq!(found[0]["before"], json!(before), "{name}");
        assert_eq!(found[0]["after"], json!(after), "{name}");
    }
    for (name, before, after) in [
        ("a removed host", Some(two.clone()), Some(one.clone())),
        ("a removed answer", Some(one.clone()), None),
        ("the same hosts", Some(two.clone()), Some(two.clone())),
    ] {
        assert!(widened(before, after).is_empty(), "{name}");
    }
    // A new route with a redirect answer widens once, as a route, and shows its hosts.
    let found = route_widening(None, Some(&file(Some(one.clone()))));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["pointer"], "/routes/0");
    assert_eq!(found[0]["after"]["answer"], one);
}

#[test]
fn an_invalid_tree_is_one_row_blocker_per_problem() {
    let first = NodeId::new("fields", "orders.amount");
    let second = NodeId::new("collections", "orders");
    let mut items = Items::default();
    for (node, path) in [(&first, "records/fields.json"), (&second, "records/collections.json")] {
        items.items.insert(node.clone(), serde_json::Map::new());
        items.files.insert(node.clone(), path.to_owned());
    }
    let error = PlanError::TreeInvalid(vec![(1, "bad name".to_owned()), (0, "bad type".to_owned())]);
    let findings = refusal(&error, &items, &BTreeSet::new());
    let by_order: Vec<&NodeId> = items.items.keys().collect();
    assert_eq!(findings.len(), 2);
    for (finding, (index, detail)) in findings.iter().zip([(1usize, "bad name"), (0, "bad type")]) {
        let node = by_order[index];
        assert_eq!(finding.code, "PACKAGE_ROW_INVALID");
        assert_eq!(
            finding.meta,
            Some(json!({"type": node.kind, "key": node.key, "file": items.files[node], "detail": detail}))
        );
    }
}

/// Kn-dev spec p5/01 C3, C4: the consent's `delegated` and an install's delegated grants are in the
/// digest; a plan without them keeps spec p4/03's input, so its vector digest holds.
#[test]
fn digest_covers_delegated_and_acts_for() {
    let file = vectors();
    let plans = file["plans"].as_array().unwrap();
    for plan in plans {
        let assembly = assembly_of(&plan["input"]);
        assert!(assembly.digest_input()["consent"].get("delegated").is_none());
        assert_eq!(assembly.finish().digest, plan["digest"], "{}", plan["name"]);
    }
    let with_install = plans
        .iter()
        .find(|plan| plan["input"]["install"].is_object())
        .expect("a vector with an install");
    let mut assembly = assembly_of(&with_install["input"]);
    let digest = assembly.finish().digest;
    let delegated = json!({"system": ["API_ACCESS", "CUSTOMIZE_APPLICATION"], "objects": [], "fields": []});
    assembly.install.as_mut().unwrap().delegated_grants = Some(delegated.clone());
    let with_grants = assembly.finish().digest;
    assert_ne!(with_grants, digest, "an install's delegated grants are in the digest");
    assert_eq!(
        assembly.digest_input()["install"]["delegatedGrantsDigest"],
        json!(grants::grants_digest(&delegated))
    );
    // `consent.delegated`, and an acting route's capability, are consent: both move the digest.
    let mut consent = assembly.consent.clone();
    consent["delegated"] = json!({"system": [{"name": "API_ACCESS"}]});
    assembly.consent = consent.clone();
    let with_consent = assembly.finish().digest;
    assert_ne!(with_consent, with_grants);
    consent["capabilities"] = json!([{"kind": "route", "key": "act", "actsFor": "caller"}]);
    assembly.consent = consent;
    assert_ne!(assembly.finish().digest, with_consent);
}

/// Kn-dev spec p5/01 C5: an added delegated grant widens at its `/permissions/delegated` pointer,
/// a delegated field that relaxes too; a route that starts acting widens at its route; the
/// reverse of each does not.
#[test]
fn widening_table_delegated() {
    let before = json!({
        "permissions": {
            "system": ["VIEW_SETUP"],
            "delegated": {
                "system": ["VIEW_SETUP"],
                "objects": [{"collection": "invoices", "actions": ["read"]}],
                "fields": [{"collection": "invoices", "field": "total", "visibility": "HIDDEN"}],
            },
        },
    });
    let after = json!({
        "permissions": {
            "system": ["VIEW_SETUP"],
            "delegated": {
                "system": ["VIEW_SETUP", "CUSTOMIZE_APPLICATION"],
                "objects": [{"collection": "invoices", "actions": ["read", "edit"]}],
                "fields": [{"collection": "invoices", "field": "total", "visibility": "READ_ONLY"}],
            },
        },
    });
    let old = side(&before, None, "tenant");
    let new = side(&after, None, "tenant");
    let kinds = |found: &[Value]| -> Vec<(String, String)> {
        found
            .iter()
            .map(|w| {
                (
                    w["kind"].as_str().unwrap().to_owned(),
                    w["pointer"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(
        kinds(&widened(&old, &new)),
        [
            ("system".to_owned(), "/permissions/delegated/system/1".to_owned()),
            (
                "object".to_owned(),
                "/permissions/delegated/objects/0/actions".to_owned()
            ),
            ("field".to_owned(), "/permissions/delegated/fields/0".to_owned()),
        ]
    );
    // A principal grant the version only moves to `delegated` is not a delegated widening of
    // its own, and a narrower version widens nothing.
    assert!(widened(&new, &old).is_empty());
    let first = json!({"permissions": {"delegated": {"system": ["VIEW_SETUP"]}}});
    assert_eq!(
        kinds(&widened(
            &side(&json!({}), None, "tenant"),
            &side(&first, None, "tenant")
        )),
        [("system".to_owned(), "/permissions/delegated/system/0".to_owned())]
    );

    let plain = json!({"key": "act", "path": "/act", "methods": ["POST"], "auth": "required",
        "permission": "API_ACCESS"});
    let mut acting = plain.clone();
    acting["actsFor"] = json!("caller");
    let started = route_widening(
        Some(&routes_file(json!([plain]))),
        Some(&routes_file(json!([acting.clone()]))),
    );
    assert_eq!(started.len(), 1, "{started:?}");
    assert_eq!(started[0]["pointer"], "/routes/0");
    assert_eq!(started[0]["before"]["actsFor"], Value::Null);
    assert_eq!(started[0]["after"]["actsFor"], "caller");
    let added = route_widening(
        Some(&routes_file(json!([]))),
        Some(&routes_file(json!([acting.clone()]))),
    );
    assert_eq!(added[0]["after"]["actsFor"], "caller");
    assert!(route_widening(Some(&routes_file(json!([acting]))), Some(&routes_file(json!([plain])))).is_empty());
}

/// Kn-dev spec p8/05 C9, p8/06 R7: a module route key added to `moduleRoutes` widens (`kind:
/// capability` at its module entry, `after` the added keys); the same or fewer keys do not. A route
/// that newly sets `delegatedCallers` widens at its route; one that drops it does not, and a new
/// route shows it.
#[test]
fn module_routes_widen() {
    let manifest = |routes: Value| json!({"permissions": {"delegated": {"moduleRoutes": routes}}});
    let before = manifest(json!([{"module": "kn-files", "routes": ["attachments"]}]));
    let after = manifest(json!([
        {"module": "kn-files", "routes": ["attachments", "content"]},
        {"module": "kn-observability", "routes": ["logs"]},
    ]));
    let found = widened(&side(&before, None, "tenant"), &side(&after, None, "tenant"));
    assert_eq!(
        found,
        vec![
            json!({"kind": "capability", "pointer": "/permissions/delegated/moduleRoutes/0",
                "before": null, "after": {"module": "kn-files", "routes": ["content"]}}),
            json!({"kind": "capability", "pointer": "/permissions/delegated/moduleRoutes/1",
                "before": null, "after": {"module": "kn-observability", "routes": ["logs"]}}),
        ]
    );
    assert!(widened(&side(&after, None, "tenant"), &side(&before, None, "tenant")).is_empty());
    assert!(widened(&side(&after, None, "tenant"), &side(&after, None, "tenant")).is_empty());

    let route = |flag: bool| {
        let mut route = json!({"key": "attachments", "path": "/attachments", "methods": ["GET", "POST"],
            "auth": "required", "permission": "KN_FILES__USE"});
        if flag {
            route["delegatedCallers"] = json!(true);
        }
        routes_file(json!([route]))
    };
    assert_eq!(
        route_widening(Some(&route(false)), Some(&route(true))),
        vec![
            json!({"kind": "capability", "file": "module-routes.json", "pointer": "/routes/0",
            "before": {"delegatedCallers": null}, "after": {"delegatedCallers": true}})
        ]
    );
    assert!(route_widening(Some(&route(true)), Some(&route(false))).is_empty());
    assert_eq!(
        route_widening(None, Some(&route(true)))[0]["after"]["delegatedCallers"],
        true
    );
    assert!(
        route_widening(None, Some(&route(false)))[0]["after"]
            .get("delegatedCallers")
            .is_none()
    );
}

/// Kn-dev spec p5/14 C5: adding `permissions.delegated.userCollections`, or an action to it,
/// widens (`kind: object` at its `actions`); the same or fewer actions do not. Its consent entry is
/// consent, so it moves the digest.
#[test]
fn user_collections_widens() {
    let manifest = |user: Option<Value>| {
        let mut delegated = json!({"objects": [{"collection": "users", "actions": ["read"]}]});
        if let Some(user) = user {
            delegated["userCollections"] = json!({"actions": user});
        }
        json!({"permissions": {"delegated": delegated}})
    };
    let none = manifest(None);
    let read = manifest(Some(json!(["read"])));
    let all = manifest(Some(json!(["read", "create", "edit", "delete"])));
    let found = |before: &Value, after: &Value| widened(&side(before, None, "tenant"), &side(after, None, "tenant"));
    let added = found(&none, &read);
    assert_eq!(added.len(), 1, "{added:?}");
    assert_eq!(added[0]["kind"], "object");
    assert_eq!(added[0]["pointer"], "/permissions/delegated/userCollections/actions");
    assert_eq!(added[0]["before"], Value::Null);
    assert_eq!(added[0]["after"], json!({"actions": ["read"]}));
    let more = found(&read, &all);
    assert_eq!(more.len(), 1, "{more:?}");
    assert_eq!(more[0]["before"], json!({"actions": ["read"]}));
    assert_eq!(
        more[0]["after"],
        json!({"actions": ["read", "create", "edit", "delete"]})
    );
    assert!(found(&all, &all).is_empty(), "the same actions widen nothing");
    assert!(found(&all, &read).is_empty(), "fewer actions are no widening");
    assert!(found(&read, &none).is_empty(), "dropping it is no widening");
    // Through the consent, it is part of the digest.
    let file = vectors();
    let plan = &file["plans"].as_array().unwrap()[0];
    let mut assembly = assembly_of(&plan["input"]);
    let mut consent = assembly.consent.clone();
    consent["delegated"] = json!({"system": [{"name": "API_ACCESS"}], "objects": [], "fields": []});
    assembly.consent = consent.clone();
    let without = assembly.finish().digest;
    consent["delegated"]["userCollections"] = json!({
        "kind": "userCollections",
        "actions": ["read"],
        "dataWide": true,
        "disclosure": grants::USER_COLLECTIONS_DISCLOSURE,
    });
    assembly.consent = consent;
    assert_ne!(assembly.finish().digest, without);
}

/// Kn-dev spec p5/15 C1, p8/05 C10: kn-mcp's delegated system grants are exactly its three setup
/// grants, each setup-grade, and `GENERATE_DOCUMENTS`, `CREATE_REPORTS` (p11/01 R46) and `SHARE_REPORTS` (p11/02 R45), which are not, with p8/06 R2's generated
/// ones (p8/05 C9's `KN_FILES__USE` and p8/06 R7's `KN_OBSERVABILITY__READ` among them); every one is
/// delegation-grantable in core's seeded catalog, and the consenting admin must hold every one.
#[test]
fn delegated_setup_grants_are_setup_grade_and_bound() {
    let manifest: Value = serde_json::from_str(include_str!("../../../../modules/kn-mcp/kn-module.json")).unwrap();
    let mut catalog = Catalog::default();
    // Core's catalog, kn-notify's, and (kn-dev spec p8/05 C9, p8/06 R7) the route permissions of
    // kn-files and kn-observability: kn-dev spec p8/06 R2 generates grants of each.
    for seed in [
        include_str!("../../../../metadata/system/records/permissions.json"),
        include_str!("../../../../modules/kn-notify/package/records/permissions.json"),
        include_str!("../../../../modules/kn-files/package/records/permissions.json"),
        include_str!("../../../../modules/kn-observability/package/records/permissions.json"),
    ] {
        let seed: Value = serde_json::from_str(seed).unwrap();
        for row in seed["records"].as_array().unwrap() {
            let row = row.as_object().unwrap();
            catalog
                .permissions
                .insert(row["name"].as_str().unwrap().to_owned(), permission_facts(row));
        }
    }
    let delegated = grants::declared_delegated(&manifest);
    // The grant `agent-grant.mjs` generates from the collection tags (kn-dev spec p8/06 R2).
    assert_eq!(
        delegated.system,
        [
            "VIEW_SETUP",
            "CUSTOMIZE_APPLICATION",
            "MANAGE_WORKFLOWS",
            "GENERATE_DOCUMENTS",
            "CREATE_REPORTS",
            "SHARE_REPORTS",
            "VIEW_ANALYTICS",
            "RUN_CALCULATIONS",
            "VIEW_CONNECTOR_LOG",
            "VIEW_CREDENTIALS",
            "VIEW_ALL_DATA",
            "VIEW_NODE_USAGE",
            "VIEW_NOTIFICATION_LOG",
            "VIEW_EMAIL_LOG",
            "SEND_EMAIL",
            "KN_FILES__USE",
            "KN_OBSERVABILITY__READ"
        ]
    );
    assert_eq!(
        delegated.read_only_system,
        ["MANAGE_USERS", "MANAGE_CONNECTED_APPS", "MANAGE_SANDBOXES"]
    );
    let not_setup_grade = [
        "GENERATE_DOCUMENTS",
        "CREATE_REPORTS",
        "SHARE_REPORTS",
        "VIEW_CONNECTOR_LOG",
        "VIEW_CREDENTIALS",
        "VIEW_NODE_USAGE",
        "VIEW_NOTIFICATION_LOG",
        "SEND_EMAIL",
        "KN_FILES__USE",
    ];
    for name in &delegated.system {
        let facts = &catalog.permissions[name];
        assert!(facts.delegation_grantable && !facts.platform_only, "{name}");
        assert_eq!(facts.setup_grade, !not_setup_grade.contains(&name.as_str()), "{name}");
    }
    for name in &delegated.read_only_system {
        let facts = &catalog.permissions[name];
        assert!(facts.delegation_readable && !facts.platform_only, "{name}");
    }
    let delegated_findings = |found: Vec<Finding>| -> Vec<(String, Option<String>)> {
        found
            .into_iter()
            .filter(|f| {
                f.pointer.as_deref().is_some_and(|p| {
                    p.starts_with("/permissions/delegated/system")
                        || p.starts_with("/permissions/delegated/readOnlySystem")
                })
            })
            .map(|f| (f.code.to_owned(), f.pointer))
            .collect()
    };
    assert_eq!(
        delegated_findings(grants::check_delegated(&delegated, &catalog)),
        Vec::new()
    );
    let mut caller = core_authz::access::Inputs::default();
    let mut refused = delegated_findings(grants::bound_delegated(
        &delegated,
        &catalog,
        &grants::Owned::default(),
        &caller,
    ));
    refused.sort();
    let mut expected: Vec<(String, Option<String>)> = (0..delegated.system.len())
        .map(|i| format!("/permissions/delegated/system/{i}"))
        .chain((0..delegated.read_only_system.len()).map(|i| format!("/permissions/delegated/readOnlySystem/{i}")))
        .map(|pointer| ("CONSENT_EXCEEDS_CALLER".to_owned(), Some(pointer)))
        .collect();
    expected.sort();
    refused.sort();
    assert_eq!(refused, expected);
    caller.grants.held = delegated
        .system
        .iter()
        .chain(&delegated.read_only_system)
        .cloned()
        .collect();
    assert_eq!(
        delegated_findings(grants::bound_delegated(
            &delegated,
            &catalog,
            &grants::Owned::default(),
            &caller
        )),
        Vec::new()
    );
}

/// One action `export` with `members`, as a manifest's `actions`.
fn with_export(members: Value) -> Value {
    let mut action = json!({"key": "export", "permission": "ACC_EXAMPLE__EXPORT"});
    for (name, value) in members.as_object().unwrap() {
        action[name] = value.clone();
    }
    json!({"actions": [action]})
}

/// Kn-dev spec p5/16 C1: turning `direct` on widens (`kind: capability` at the action); turning it
/// off narrows. The consent's action capability carries `direct` and its disclosure only on a
/// direct action.
#[test]
fn direct_widens() {
    let flow_only = with_export(json!({}));
    let direct = with_export(json!({"direct": true}));
    let found = |before: &Value, after: &Value| widened(&side(before, None, "tenant"), &side(after, None, "tenant"));
    let on = found(&flow_only, &direct);
    assert_eq!(on.len(), 1, "{on:?}");
    assert_eq!(on[0]["kind"], "capability");
    assert_eq!(on[0]["pointer"], "/actions/0");
    assert_eq!(on[0]["after"]["direct"], json!(true));
    assert!(found(&direct, &flow_only).is_empty(), "turning direct off narrows");
    assert!(found(&direct, &with_export(json!({"direct": false}))).is_empty());
    assert!(found(&direct, &direct).is_empty());

    let declared = crate::contributors::actions::declared(&direct);
    assert!(declared[0].direct);
    assert!(!crate::contributors::actions::declared(&flow_only)[0].direct);
    assert_eq!(
        crate::contributors::actions::direct_disclosure("ACC_EXAMPLE__EXPORT"),
        "Users holding ACC_EXAMPLE__EXPORT may call this action directly, outside a flow. It runs with this \
         module's own access, and its answer goes to the caller."
    );
}

/// Kn-dev spec p5/16 C1 (§9 N14): changing a direct action's `permission` widens; turning
/// `direct` off while changing anything else still widens.
#[test]
fn direct_permission_change_widens() {
    let direct = with_export(json!({"direct": true}));
    let mut other = direct.clone();
    other["actions"][0]["permission"] = json!("ACC_EXAMPLE__USE");
    let found = |before: &Value, after: &Value| widened(&side(before, None, "tenant"), &side(after, None, "tenant"));
    let changed = found(&direct, &other);
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(changed[0]["kind"], "capability");
    assert_eq!(changed[0]["before"]["permission"], "ACC_EXAMPLE__EXPORT");
    assert_eq!(changed[0]["after"]["permission"], "ACC_EXAMPLE__USE");
    let mut off_and_longer = with_export(json!({}));
    off_and_longer["actions"][0]["timeoutMs"] = json!(60_000);
    assert_eq!(found(&direct, &off_and_longer).len(), 1);
}

/// Kn-dev spec p5/16 C6: adding `permissions.delegated.directActions` widens (`kind: system` at its
/// pointer); dropping it does not. Its consent entry is consent, so it moves the digest.
#[test]
fn direct_actions_widens() {
    let manifest = |direct: Option<bool>| {
        let mut delegated = json!({"system": ["MANAGE_WORKFLOWS"]});
        if let Some(direct) = direct {
            delegated["directActions"] = json!(direct);
        }
        json!({"permissions": {"delegated": delegated}})
    };
    let (none, off, on) = (manifest(None), manifest(Some(false)), manifest(Some(true)));
    let found = |before: &Value, after: &Value| widened(&side(before, None, "tenant"), &side(after, None, "tenant"));
    for before in [&none, &off] {
        let added = found(before, &on);
        assert_eq!(added.len(), 1, "{added:?}");
        assert_eq!(added[0]["kind"], "system");
        assert_eq!(added[0]["pointer"], "/permissions/delegated/directActions");
        assert_eq!(added[0]["after"], json!(true));
    }
    assert!(found(&on, &on).is_empty());
    assert!(found(&on, &none).is_empty(), "dropping it is no widening");
    assert!(grants::declared_delegated(&on).direct_actions);
    assert!(!grants::declared(&on).direct_actions);

    let consent =
        grants::delegated_consent(&on, false, &grants::Catalog::default(), &grants::Owned::default()).unwrap();
    assert_eq!(
        consent["directActions"],
        json!({"kind": "directActions", "dataWide": true, "disclosure": grants::DIRECT_ACTIONS_DISCLOSURE})
    );
    let without =
        grants::delegated_consent(&none, false, &grants::Catalog::default(), &grants::Owned::default()).unwrap();
    assert!(without.get("directActions").is_none());

    let file = vectors();
    let plan = &file["plans"].as_array().unwrap()[0];
    let mut assembly = assembly_of(&plan["input"]);
    let mut shown = assembly.consent.clone();
    shown["delegated"] = without;
    assembly.consent = shown.clone();
    let before = assembly.finish().digest;
    shown["delegated"] = consent;
    assembly.consent = shown;
    assert_ne!(assembly.finish().digest, before);
}

/// Kn-dev spec p5/16 C8: every delegated consent says that the module can submit, read and answer
/// approvals as each caller, an acting route's `API_ACCESS` alone included; a version with no
/// delegated grant has no delegated consent.
#[test]
fn delegated_consent_discloses_approvals() {
    let (catalog, owned) = (grants::Catalog::default(), grants::Owned::default());
    let with = json!({"permissions": {"delegated": {"system": ["MANAGE_WORKFLOWS"]}}});
    let consent = grants::delegated_consent(&with, false, &catalog, &owned).unwrap();
    assert_eq!(
        consent["disclosure"],
        "This module can submit, read, recall and decide approvals assigned to each caller, as that caller."
    );
    let acting_only = grants::delegated_consent(&json!({}), true, &catalog, &owned).unwrap();
    assert_eq!(acting_only["disclosure"], grants::APPROVALS_DISCLOSURE);
    assert!(grants::delegated_consent(&json!({}), false, &catalog, &owned).is_none());
}

/// Kn-dev spec p6/01 C9: a packaged rule on the package's own collection passes; one on a tenant
/// collection, a system collection or another module's collection is `MODULE_COLLECTION_NOT_OWN`
/// with the row's type, key, file and collection.
#[test]
fn packaged_rule_names_an_own_collection() {
    let mut items = Items::default();
    let mut add = |kind: &str, key: &str, row: Value| {
        let node = NodeId::new(kind, key);
        items.files.insert(node.clone(), format!("records/{kind}.json"));
        items.items.insert(node, row.as_object().cloned().unwrap());
    };
    add(
        installs::COLLECTIONS,
        "acc_plans_items",
        json!({"name": "acc_plans_items"}),
    );
    for collection in ["acc_plans_items", "invoices", "users", "acc_other_items"] {
        add(
            VALIDATION_RULES,
            &format!("{collection}:dates-in-order"),
            json!({"collectionId": collection, "name": "dates-in-order"}),
        );
    }
    let found = packaged_rules(&items);
    let refused: Vec<&str> = found
        .iter()
        .map(|finding| {
            assert_eq!(finding.code, COLLECTION_NOT_OWN);
            assert_eq!(finding.pointer, None);
            let meta = finding.meta.as_ref().unwrap();
            assert_eq!(meta["type"], VALIDATION_RULES);
            assert_eq!(meta["file"], "records/validation-rules.json");
            assert_eq!(
                meta["key"],
                format!("{}:dates-in-order", meta["collection"].as_str().unwrap())
            );
            meta["collection"].as_str().unwrap()
        })
        .collect();
    assert_eq!(refused, ["acc_other_items", "invoices", "users"]);
}

/// The shipped permission catalog, as the plan reads it.
fn seeded_catalog() -> grants::Catalog {
    let seed: Value =
        serde_json::from_str(include_str!("../../../../metadata/system/records/permissions.json")).unwrap();
    let mut catalog = grants::Catalog::default();
    for row in seed["records"].as_array().unwrap() {
        let row = row.as_object().unwrap();
        catalog
            .permissions
            .insert(row["name"].as_str().unwrap().to_owned(), permission_facts(row));
    }
    catalog
}

/// Kn-dev spec p8/06 R3: a `readOnlySystem` name must be `delegationReadable` and not in
/// `system`; otherwise `PERMISSION_NOT_GRANTABLE` with `meta.reason: delegated-read`. The shipped
/// catalog flags exactly the four admin permissions and `VIEW_NODE_USAGE` (kn-dev spec p9/11 R25).
#[test]
fn read_only_system_needs_delegation_readable() {
    let catalog = seeded_catalog();
    let readable: Vec<&str> = catalog
        .permissions
        .iter()
        .filter(|(_, facts)| facts.delegation_readable)
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        readable,
        [
            "MANAGE_CONNECTED_APPS",
            "MANAGE_EGRESS",
            "MANAGE_SANDBOXES",
            "MANAGE_USERS",
            "VIEW_NODE_USAGE"
        ]
    );
    let manifest = json!({"permissions": {"delegated": {
        "system": ["VIEW_SETUP"],
        "readOnlySystem": ["MANAGE_USERS", "MODIFY_ALL_DATA", "VIEW_SETUP", "NO_SUCH_PERMISSION"],
    }}});
    let delegated = grants::declared_delegated(&manifest);
    let found: Vec<(String, Option<String>, Value)> = grants::check_delegated(&delegated, &catalog)
        .into_iter()
        .filter(|f| f.pointer.as_deref().is_some_and(|p| p.contains("readOnlySystem")))
        .map(|f| {
            (
                f.code.to_owned(),
                f.pointer.clone(),
                f.meta.clone().unwrap_or(Value::Null),
            )
        })
        .collect();
    assert_eq!(
        found,
        vec![
            (
                "PERMISSION_NOT_GRANTABLE".to_owned(),
                Some("/permissions/delegated/readOnlySystem/1".to_owned()),
                json!({"reason": "delegated-read"})
            ),
            (
                "PERMISSION_NOT_GRANTABLE".to_owned(),
                Some("/permissions/delegated/readOnlySystem/2".to_owned()),
                json!({"reason": "delegated-read"})
            ),
            (
                "PERMISSION_UNKNOWN".to_owned(),
                Some("/permissions/delegated/readOnlySystem/3".to_owned()),
                Value::Null
            ),
        ]
    );
    assert!(
        grants::declared(&manifest).read_only_system.is_empty(),
        "only the delegated set"
    );
}

/// Kn-dev spec p8/06 R3, §5 Q4: the consent lists the read-only grants with their disclosure, the
/// consenting admin must hold each one, an added name widens, and the stored form round-trips.
#[test]
fn read_only_system_is_consented_and_widens() {
    let catalog = seeded_catalog();
    let owned = grants::Owned::default();
    let manifest = |names: &[&str]| json!({"permissions": {"delegated": {"readOnlySystem": names}}});
    let (none, one, two) = (
        manifest(&[]),
        manifest(&["MANAGE_USERS"]),
        manifest(&["MANAGE_USERS", "MANAGE_SANDBOXES"]),
    );
    let consent = grants::delegated_consent(&two, false, &catalog, &owned).unwrap();
    assert_eq!(consent["readOnlySystem"]["kind"], "readOnlySystem");
    assert_eq!(
        consent["readOnlySystem"]["permissions"],
        json!(["MANAGE_USERS", "MANAGE_SANDBOXES"])
    );
    assert_eq!(
        consent["readOnlySystem"]["disclosure"],
        grants::READ_ONLY_SYSTEM_DISCLOSURE
    );
    assert!(consent["readOnlySystem"]["setupGrade"].is_boolean());
    assert!(
        grants::delegated_consent(&none, false, &catalog, &owned)
            .unwrap()
            .get("readOnlySystem")
            .is_none()
    );

    let found = |before: &Value, after: &Value| widened(&side(before, None, "tenant"), &side(after, None, "tenant"));
    let added = found(&one, &two);
    assert_eq!(added.len(), 1, "{added:?}");
    assert_eq!(added[0]["pointer"], "/permissions/delegated/readOnlySystem/1");
    assert_eq!(added[0]["after"], json!("MANAGE_SANDBOXES"));
    assert_eq!(found(&none, &one).len(), 1);
    assert!(found(&two, &one).is_empty(), "dropping one is no widening");

    // The bound: the consenting admin holds each name in full.
    let delegated = grants::declared_delegated(&two);
    let mut caller = core_authz::access::Inputs::default();
    caller.grants.held.insert("MANAGE_USERS".to_owned());
    let refused: Vec<Value> = grants::bound_delegated(&delegated, &catalog, &owned, &caller)
        .into_iter()
        .filter_map(|f| f.meta)
        .collect();
    assert_eq!(refused, vec![json!({"grant": {"readOnlySystem": "MANAGE_SANDBOXES"}})]);
    caller.grants.read_only.insert("MANAGE_SANDBOXES".to_owned());
    assert_eq!(
        grants::bound_delegated(&delegated, &catalog, &owned, &caller).len(),
        1,
        "a read-only grant of the admin's own is not a full grant"
    );

    let stored = grants::stored(&delegated);
    assert_eq!(stored["readOnlySystem"], json!(["MANAGE_SANDBOXES", "MANAGE_USERS"]));
    assert_eq!(
        grants::of_stored(&stored).read_only_system,
        ["MANAGE_SANDBOXES", "MANAGE_USERS"]
    );
    assert!(
        grants::stored(&grants::declared_delegated(&none))
            .get("readOnlySystem")
            .is_none()
    );
}

/// Kn-dev spec p8/21 C3: a seeded version's platform settings are the seed's, never a tenant
/// item; any other `platform/` file still blocks the plan.
#[test]
fn seeded_platform_settings_are_no_tenant_item() {
    let file = |path: &str, content: &str| crate::package::TreeFile {
        path: path.into(),
        content: content.into(),
    };
    let types = core_types();
    let rows = json!({"resource": "setting-definitions", "records": []}).to_string();
    let seeded = items(
        &[file(crate::package::SEEDED_PLATFORM_SETTINGS, &rows)],
        "acc-example",
        &types,
    );
    assert!(seeded.blockers.is_empty(), "{:?}", seeded.blockers);
    assert!(seeded.items.is_empty());
    let other = items(&[file("platform/tiers.json", "{}")], "acc-example", &types);
    assert_eq!(other.blockers.len(), 1);
}

/// Kn-dev spec p5/01 C23: a principal route's capability is consent, so it moves the digest.
#[test]
fn digest_covers_principal() {
    let file = vectors();
    let plan = &file["plans"].as_array().unwrap()[0];
    let mut assembly = assembly_of(&plan["input"]);
    let mut consent = assembly.consent.clone();
    consent["capabilities"] = json!([{"kind": "route", "key": "act", "actsFor": "caller"}]);
    assembly.consent = consent.clone();
    let acting = assembly.finish().digest;
    consent["capabilities"] = json!([{"kind": "route", "key": "act", "actsFor": "caller", "principal": true}]);
    assembly.consent = consent;
    assert_ne!(assembly.finish().digest, acting);
}

/// Kn-dev spec p5/01 C23: a route that gains `principal` widens at its route; losing it does not;
/// a grant added beside a `principal` route widens (as any added grant).
#[test]
fn widening_table_principal() {
    let acting = json!({"key": "checkout", "path": "/checkout", "methods": ["POST"], "auth": "required",
        "permission": "API_ACCESS", "actsFor": "caller"});
    let mut principal = acting.clone();
    principal["permission"] = json!("ACC__CHECKOUT");
    let mut plain_acting = acting.clone();
    plain_acting["permission"] = json!("ACC__CHECKOUT");
    principal["principal"] = json!(true);
    let gained = route_widening(
        Some(&routes_file(json!([plain_acting.clone()]))),
        Some(&routes_file(json!([principal.clone()]))),
    );
    assert_eq!(gained.len(), 1, "{gained:?}");
    assert_eq!(gained[0]["pointer"], "/routes/0");
    assert_eq!(gained[0]["before"]["principal"], Value::Null);
    assert_eq!(gained[0]["after"]["principal"], true);
    let added = route_widening(
        Some(&routes_file(json!([]))),
        Some(&routes_file(json!([principal.clone()]))),
    );
    assert_eq!(added[0]["after"]["principal"], true);
    assert!(
        route_widening(
            Some(&routes_file(json!([principal]))),
            Some(&routes_file(json!([plain_acting])))
        )
        .is_empty(),
        "losing principal does not widen"
    );
    let before = json!({"permissions": {"objects": [{"collection": "plans", "actions": ["read"]}]}});
    let after = json!({"permissions": {"objects": [
        {"collection": "plans", "actions": ["read"]},
        {"collection": "org-nodes", "actions": ["read"]},
    ]}});
    let found = widened(&side(&before, None, "tenant"), &side(&after, None, "tenant"));
    assert_eq!(found.len(), 1, "{found:?}");
    // An added object grant is a grant widening wherever its version has a `principal` route.
    assert_eq!(found[0]["pointer"], "/permissions/objects/1/actions");
}
