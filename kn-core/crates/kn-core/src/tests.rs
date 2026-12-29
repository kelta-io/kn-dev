//! Crate-wide checks of generated contracts.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::Arc;

use core_metadata::config::ConfigTypes;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const TYPES: &str = "schemas/config/types";

/// Spec p2/08 → Publishing: kn-protocol's `schemas/config/types/<type>.v1.schema.json` (read and
/// written in place through the link `kn-core/schemas`, kn-dev spec ops/monorepo D6) is each core
/// config type's generated schema in canonical pretty form, and nothing else is there.
/// `KN_UPDATE_DOCS=1` writes the generated files into kn-protocol, so one PR changes both.
#[test]
fn published_config_schemas_are_generated() {
    let types = ConfigTypes::new(Arc::new(crate::wiring::registry().unwrap()));
    let dir = format!("{ROOT}/{TYPES}");
    let update = std::env::var_os("KN_UPDATE_DOCS").is_some();
    if update {
        std::fs::create_dir_all(&dir).unwrap();
    }
    let mut expected = BTreeSet::new();
    for t in types.iter() {
        let name = format!("{}.v{}.schema.json", t.name, core_metadata::schema::VERSION);
        let generated = core_model::canonical::to_canonical_pretty(&t.schema);
        let path = format!("{dir}/{name}");
        if update {
            std::fs::write(&path, &generated).unwrap();
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            on_disk == generated,
            "{TYPES}/{name} differs from the generated schema: run KN_UPDATE_DOCS=1 cargo test -p kn-core \
             published_config_schemas"
        );
        expected.insert(name);
    }
    let present: BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(present, expected, "{TYPES} holds exactly the config types' schemas");
}

/// Spec p4/07 C13: the two port call settings, each a platform-scoped guard setting with its
/// range and default, and the broker's readers clamp to the same bounds.
#[test]
fn module_port_settings_definitions() {
    let definitions = core_settings::definitions::embedded();
    for (key, min, max, default) in [
        ("modules.ports.max-calls-per-minute", 1, 60_000, 600),
        ("modules.ports.max-payload-bytes", 1024, 4_194_304, 262_144),
    ] {
        let definition = definitions
            .iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("{key} is not defined"));
        assert_eq!(definition.schema["type"], serde_json::json!("integer"), "{key}");
        assert_eq!(definition.schema["minimum"], serde_json::json!(min), "{key}");
        assert_eq!(definition.schema["maximum"], serde_json::json!(max), "{key}");
        assert_eq!(definition.default, serde_json::json!(default), "{key}");
        assert_eq!(definition.allowed_scopes, vec![kn_settings::Scope::Platform], "{key}");
        assert!(definition.guard, "{key} is a guard setting");
        assert!(!definition.protected, "{key}");
    }
    assert_eq!(
        core_modules::ports::MAX_CALLS_PER_MINUTE,
        "modules.ports.max-calls-per-minute"
    );
    assert_eq!(
        core_modules::ports::MAX_PAYLOAD_BYTES,
        "modules.ports.max-payload-bytes"
    );
}

/// Kn-dev spec p5/16 C7: the two direct action call rates, each a platform-scoped guard setting
/// with its range and default, and the route's readers clamp to the same bounds.
#[test]
fn module_action_settings_definitions() {
    let definitions = core_settings::definitions::embedded();
    for (key, min, max, default) in [
        (core_modules::direct::MAX_CALLS_PER_MINUTE, 1, 6000, 60),
        (core_modules::direct::MAX_CALLS_PER_MINUTE_PER_INSTALL, 1, 60_000, 600),
    ] {
        let definition = definitions
            .iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("{key} is not defined"));
        assert_eq!(definition.schema["type"], serde_json::json!("integer"), "{key}");
        assert_eq!(definition.schema["minimum"], serde_json::json!(min), "{key}");
        assert_eq!(definition.schema["maximum"], serde_json::json!(max), "{key}");
        assert_eq!(definition.default, serde_json::json!(default), "{key}");
        assert_eq!(definition.allowed_scopes, vec![kn_settings::Scope::Platform], "{key}");
        assert!(definition.guard, "{key} is a guard setting");
        assert!(!definition.protected, "{key}");
    }
    assert_eq!(
        core_modules::direct::MAX_CALLS_PER_MINUTE,
        "modules.actions.max-direct-calls-per-minute"
    );
    assert_eq!(
        core_modules::direct::MAX_CALLS_PER_MINUTE_PER_INSTALL,
        "modules.actions.max-direct-calls-per-minute-per-install"
    );
}

/// Kn-dev spec p8/17 R12: the problems a refused plan answers, a platform knob of 10–1000.
#[test]
fn plan_problem_settings_definition() {
    let definitions = core_settings::definitions::embedded();
    let key = "config.plan.max-problems";
    let definition = definitions
        .iter()
        .find(|d| d.key == key)
        .unwrap_or_else(|| panic!("{key} is not defined"));
    assert_eq!(definition.schema["type"], serde_json::json!("integer"));
    assert_eq!(definition.schema["minimum"], serde_json::json!(10));
    assert_eq!(definition.schema["maximum"], serde_json::json!(1000));
    assert_eq!(definition.default, serde_json::json!(200));
    assert_eq!(definition.allowed_scopes, vec![kn_settings::Scope::Platform]);
}

/// Kn-dev spec p9/06 R59: `audit.ancestor-reads` is `on`/`off`, default `on`, a protected tenant
/// setting an admin changes, with no org-node or profile value; its node cap and the fan-out batch
/// are platform knobs.
#[test]
fn ancestor_reads_setting_is_tenant_scope_only() {
    let definitions = core_settings::definitions::embedded();
    let find = |key: &str| {
        definitions
            .iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("{key} is not defined"))
    };
    let switch = find(core_authz::audit::ANCESTOR_READS);
    assert_eq!(switch.allowed_scopes, vec![kn_settings::Scope::Tenant]);
    assert_eq!(switch.schema["enum"], serde_json::json!(["on", "off"]));
    assert_eq!(switch.default, serde_json::json!("on"));
    assert_eq!(switch.exposure, kn_settings::Exposure::Admin);
    assert!(switch.protected, "only an admin changes it");
    for (key, min, max, default) in [
        (core_authz::audit::ANCESTOR_READS_MAX_NODES, 1, 100, 20),
        ("jobs.fan-out.batch-size", 1, 1000, 200),
    ] {
        let definition = find(key);
        assert_eq!(definition.schema["type"], serde_json::json!("integer"), "{key}");
        assert_eq!(definition.schema["minimum"], serde_json::json!(min), "{key}");
        assert_eq!(definition.schema["maximum"], serde_json::json!(max), "{key}");
        assert_eq!(definition.default, serde_json::json!(default), "{key}");
        assert_eq!(definition.allowed_scopes, vec![kn_settings::Scope::Platform], "{key}");
    }
    assert_eq!(core_authz::audit::ANCESTOR_READS, "audit.ancestor-reads");
    assert_eq!(
        core_authz::audit::ANCESTOR_READS_MAX_NODES,
        "audit.ancestor-reads.max-nodes"
    );
}

/// Kn-dev spec p5/04 C2, C3: kn-identity's tenant password policy is the category
/// `password-policy` (the setup page's one filter), each key at scopes P T N (and, kn-dev spec p9/09
/// R29, `org-node` with `combine` for the keys a node tightens), exposure `admin`,
/// `MANAGE_USERS`, a guard; the platform-only hashing keys stay `identity`. Read in place from
/// kn-protocol through the link `kn-core/modules`.
#[test]
fn identity_package_policy_keys_are_category_password_policy() {
    let path = format!("{ROOT}/modules/kn-identity/package/platform/setting-definitions.json");
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let records = file["records"].as_array().unwrap();
    let category = |key: &str| {
        records
            .iter()
            .find(|r| r["key"] == key)
            .unwrap_or_else(|| panic!("{key} is not defined"))
    };
    let policy: BTreeSet<&str> = records
        .iter()
        .filter(|r| r["category"] == "password-policy")
        .map(|r| r["key"].as_str().unwrap())
        .collect();
    let expected: BTreeSet<&str> = [
        "min-length",
        "max-length",
        "dictionary-check",
        "personal-data-check",
        "lockout-threshold",
        "lockout-duration-seconds",
        "history-depth",
        "history-refusal-limit",
        "max-age-days",
        "required-character-classes",
    ]
    .map(|key| Box::leak(format!("identity.password.{key}").into_boxed_str()) as &str)
    .into_iter()
    .collect();
    assert_eq!(policy, expected);
    // Kn-dev spec p9/09 R29: the keys a node may tighten take the org-node scope and combine.
    let node_keys: BTreeSet<(&str, &str)> = [
        ("min-length", "max"),
        ("dictionary-check", "any"),
        ("personal-data-check", "any"),
        ("history-depth", "max"),
        ("max-age-days", "min-nonzero"),
        ("required-character-classes", "union"),
    ]
    .into_iter()
    .collect();
    for key in &expected {
        let row = category(key);
        let short = key.trim_start_matches("identity.password.");
        let combine = node_keys.iter().find(|(k, _)| *k == short).map(|(_, c)| *c);
        let scopes = match combine {
            Some(_) => serde_json::json!(["platform", "tier", "tenant", "org-node"]),
            None => serde_json::json!(["platform", "tier", "tenant"]),
        };
        assert_eq!(row["allowedScopes"], scopes, "{key}");
        assert_eq!(row["combine"].as_str(), combine, "{key}");
        assert_eq!(row["exposure"], "admin", "{key}");
        assert_eq!(row["writePermission"], "MANAGE_USERS", "{key}");
        assert_eq!(row["guard"], true, "{key}");
    }
    for key in ["argon2", "hash-queue", "hash-workers"] {
        assert_eq!(
            category(&format!("identity.password.{key}"))["category"],
            "identity",
            "{key}"
        );
    }
    for (key, min, max, default) in [
        ("history-depth", 1, 24, serde_json::json!(3)),
        ("history-refusal-limit", 3, 20, serde_json::json!(5)),
        ("max-age-days", 0, 3650, serde_json::json!(0)),
    ] {
        let row = category(&format!("identity.password.{key}"));
        assert_eq!(row["schema"]["minimum"], min, "{key}");
        assert_eq!(row["schema"]["maximum"], max, "{key}");
        assert_eq!(row["default"], default, "{key}");
    }
    assert_eq!(
        category("identity.password.required-character-classes")["default"],
        serde_json::json!([])
    );
}

/// Kn-dev spec p5/15 C1: the config types kn-mcp's delegated setup grants open for writing,
/// derived from the compiled definitions and kn-mcp's manifest. A definition change that moves a
/// type in or out fails here, so spec p5/15 C1 and kn-mcp's `configuration` doc change with it.
#[test]
fn config_types_opened_by_kn_mcps_grants() {
    use std::collections::BTreeMap;
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../modules/kn-mcp/kn-module.json")).unwrap();
    let grants: Vec<&str> = manifest["permissions"]["delegated"]["system"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    let types = ConfigTypes::new(Arc::new(crate::wiring::registry().unwrap()));
    let mut opened: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for t in types.iter() {
        let spec = &types.collection(&t.name).unwrap().spec;
        if spec.read_only {
            continue;
        }
        for grant in spec.write_permission.iter().flatten() {
            if grants.contains(&grant.as_str()) {
                opened
                    .entry(grant_name(&grants, grant))
                    .or_default()
                    .insert(t.name.as_str());
            }
        }
    }
    let expected = |names: &[&'static str]| names.iter().copied().collect::<BTreeSet<&str>>();
    assert_eq!(
        opened,
        BTreeMap::from([
            (
                "CUSTOMIZE_APPLICATION",
                expected(&[
                    "collections",
                    "currencies",
                    "decision-tables",
                    "document-assets",
                    "document-templates",
                    "erasure-reasons",
                    "erasure-rules",
                    "field-types",
                    "fields",
                    "form-templates",
                    "global-picklists",
                    "lifecycles",
                    "list-views",
                    "member-quotas",
                    "message-templates",
                    "metrics",
                    "node-quotas",
                    "notification-categories",
                    "reach-relations",
                    "retention-policies",
                    "seal-rules",
                    "ui-hierarchies",
                    "ui-menus",
                    "ui-messages",
                    "ui-record-actions",
                    "ui-routes",
                    "ui-setup-categories",
                    "ui-slot-assignments",
                    "ui-themes",
                    "ui-view-templates",
                    "ui-views",
                    "validation-rules",
                ])
            ),
            (
                "MANAGE_WORKFLOWS",
                expected(&[
                    "apis",
                    "flow-tools",
                    "flows",
                    "llm-prompts",
                    "llm-recordings",
                    "scheduled-jobs"
                ])
            ),
            ("VIEW_SETUP", expected(&["setting-values"])),
        ]),
    );
    // C7 (a): the one type VIEW_SETUP opens is refused to a delegated caller, and so is `apis`
    // (kn-dev spec p6/10 C15), which MANAGE_WORKFLOWS opens.
    assert!(core_authz::delegated::REFUSED_TYPES.contains(&"setting-values"));
    assert!(core_authz::delegated::REFUSED_TYPES.contains(&"apis"));
}

fn grant_name<'a>(grants: &[&'a str], grant: &str) -> &'a str {
    grants.iter().copied().find(|name| *name == grant).unwrap()
}

/// Kn-dev spec p8/07 C15: the `event_types` seed check of the three `consent.*` rows: a URL
/// client's details (`appId` null, its `clientName`, `clientHost` and `resource`) and a connected
/// app's (a UUID `appId`, no resource) both fit; an `appId` that is neither, an over-long name and
/// a `resource` that is not a URL are refused.
#[test]
fn consent_event_types_take_a_url_client() {
    use serde_json::{Value, json};
    let schemas = crate::audit::DetailsSchemas::load().unwrap();
    let url_client = json!({
        "appId": null,
        "clientId": "https://agent.example.test/client.json",
        "scope": [],
        "resource": "https://kelta.example.test/acme/modules/kn-mcp",
        "clientName": "Example agent",
        "clientHost": "agent.example.test",
    });
    let app = json!({
        "appId": "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0901",
        "clientId": "kca_0123456789abcdefghjkmnpqrs",
        "scope": ["openid", "api"],
    });
    let with = |base: &Value, extra: Value| {
        let mut out = base.clone();
        for (k, v) in extra.as_object().unwrap() {
            out[k] = v.clone();
        }
        out
    };
    for (event, extra) in [
        ("consent.granted", json!({"added": [], "prompted": false})),
        ("consent.denied", json!({})),
        ("consent.withdrawn", json!({"grantsRevoked": 1})),
    ] {
        assert!(
            schemas.accepts(event, &with(&url_client, extra.clone())),
            "{event} URL client"
        );
        assert!(
            schemas.accepts(event, &with(&app, extra.clone())),
            "{event} connected app"
        );
        // A dev stack's resource URI may be http (the base URL's scheme).
        let http = with(
            &url_client,
            json!({"resource": "http://localhost:8080/acme/modules/kn-mcp"}),
        );
        assert!(
            schemas.accepts(event, &with(&http, extra.clone())),
            "{event} http resource"
        );
        for bad in [
            json!({"appId": "not-a-uuid"}),
            json!({"clientName": "x".repeat(101)}),
            json!({"clientName": ""}),
            json!({"resource": "kn-mcp"}),
            json!({"clientId": "http://agent.example.test/client.json"}),
        ] {
            let details = with(&with(&url_client, extra.clone()), bad.clone());
            assert!(!schemas.accepts(event, &details), "{event} {bad}");
        }
    }
    // An approved resource is `resource`; `added` lists scopes only.
    let granted = with(&url_client, json!({"added": [], "prompted": false}));
    assert!(schemas.accepts("consent.granted", &granted));
    let listed = with(&granted, json!({"added": [url_client["resource"]]}));
    assert!(!schemas.accepts("consent.granted", &listed));
}
