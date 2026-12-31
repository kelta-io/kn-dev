//! An MCP server for AI agents that act as the signed-in user (kn-dev spec p5/14): record tools
//! and collection resources generated from the caller's view of the tenant. A `tenant`-tier
//! native distribution module on `kn-module` (C1, C6): a tenant admin installs it, core calls its
//! one route `mcp` at its native address for that install (C2), and every tool reaches the
//! platform API with the caller's delegated token (C11–C14). It holds no data and opens no
//! database (C20).
pub mod automation;
pub mod automation_tools;
pub mod cache;
pub mod catalog;
pub mod cli;
mod compact;
pub mod components;
pub mod config;
pub mod config_schema;
pub mod config_tools;
pub mod describe;
pub mod metrics;
pub mod migrate;
pub mod open;
pub mod operations;
pub mod package;
pub mod parts;
pub mod platform;
pub mod reports;
pub mod resources;
pub mod results;
pub mod schema_deref;
pub mod servers;
pub mod settings;
pub mod tools;
pub mod transport;
pub mod tree;
pub mod view;
pub mod wiring;

#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod route_harness;

use kn_config::Bootstrap;
use kn_module::installs::KeyRefresh;
use kn_nats::{Nats, NatsOptions};
use kn_service::{BoxError, BuildInfo, Service};
use kn_settings::{HttpLayers, Settings};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The service inventory name in split and all-in-one processes.
pub const SERVICE_NAME: &str = "mcp";
/// Services hosted by the split binary.
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];
/// Split executable build identity.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-mcp",
    version: env!("CARGO_PKG_VERSION"),
};

/// The settings client's request deadline (rule 8).
const CORE_TIMEOUT: Duration = Duration::from_secs(10);

/// Builds the module service, the same in both topologies (C20, C21). It opens no database: the
/// version is registered by the migrate command alone, so there is no startup version check;
/// `migrate_command` is kept for the uniform service signature.
///
/// # Errors
/// A client cannot be set up.
pub fn service(
    bootstrap: &Bootstrap,
    config: &config::Config,
    topology: config::Topology,
    binary: &'static str,
    migrate_command: &'static str,
) -> Result<Service, BoxError> {
    let _ = migrate_command;
    let nats = Nats::connect(&bootstrap.nats, binary, NatsOptions::default())?;
    let layers = Arc::new(HttpLayers::new(
        &config.core_url,
        bootstrap.internal_token.clone(),
        settings::PREFIXES.iter().map(|p| (*p).to_owned()).collect(),
        CORE_TIMEOUT,
    )?);
    let settings = settings::McpSettings::new(Settings::new(layers, settings::fallback_registry()));
    let catalogs = cache::CatalogCache::new(settings.cache_limits(), metrics::Metrics::global());
    let tenants = Arc::new(wiring::CoreTenants::new(
        config.core_url.clone(),
        bootstrap.internal_token.clone(),
    )?);
    let (keys, refresh) = KeyRefresh::channel();
    let loaded = Arc::new(AtomicBool::new(false));
    let parts = Arc::new(wiring::ModuleParts {
        config: config.clone(),
        internal_token: bootstrap.internal_token.clone(),
        settings: settings.clone(),
        loaded: loaded.clone(),
        mcp: {
            let settings = settings.clone();
            let limiter = settings.in_flight();
            let cores = open::ViewCores::new(settings.view_cores());
            transport::Mcp::new(&package::version())
                .with_origin(move || settings.platform().public_base_url())
                .with_in_flight(limiter)
                .with_cache(catalogs.clone())
                .with_view_cores(cores)
        },
        tenants,
        refresh: Mutex::new(Some(refresh)),
        slot: wiring::Slot::default(),
    });
    let mut service = Service::new(SERVICE_NAME, wiring::routes(parts.clone()))
        .timings(wiring::timings(&settings))
        .before_ready_task(wiring::config_task(
            nats.clone(),
            settings.clone(),
            keys,
            loaded,
            &catalogs,
        ))
        .background_task(wiring::catalog_config_task(
            nats.clone(),
            &settings,
            catalogs.clone(),
        ))
        .background_task(wiring::catalog_task(nats.clone(), &settings, catalogs))
        .startup_task(wiring::module_task(parts))
        .health_check(wiring::health(nats.clone()))
        .shutdown_step(wiring::shutdown(nats));
    if topology == config::Topology::Split
        && let Some(address) = config.probe_listen
    {
        service = service.intake(wiring::health_listener(address));
    }
    Ok(service)
}

#[cfg(test)]
mod fixture;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::Value;

    /// The routes file in kn-protocol `modules/kn-mcp/package/`.
    const ROUTES: &str = include_str!("../module/package/module-routes.json");
    /// The module settings file in kn-protocol `modules/kn-mcp/package/`.
    const SETTINGS: &str = include_str!("../module/package/module-settings.json");
    /// The bound of a route call's signed `route.settings` claim (spec p4/12 C33): 8 KiB.
    const ROUTE_SETTINGS_BYTES: usize = 8 * 1024;

    /// Every route this binary has ever served: key, path, methods, kind. A release may add to
    /// it, never change or drop an entry (spec C1: one binary serves every installed version).
    const SERVED: &[(&str, &str, &[&str], &str)] = &[
        ("mcp", "/", &["GET", "POST"], "sse"),
        ("mcp-admin", "/admin", &["GET", "POST"], "sse"),
    ];

    /// C6, C7: the version files the module serves pack to kn-protocol's package, and the
    /// manifest and routes are kn-protocol's.
    #[test]
    fn version_files() {
        let packed = kn_module::pack::pack(&crate::package::version_files(), None).unwrap();
        assert_eq!(packed.package_bytes(), crate::package::PACKAGE);
        let registered: Value = serde_json::from_slice(crate::package::MANIFEST).unwrap();
        assert_eq!(packed.manifest()["package"], registered["package"]);
        let routes = packed.module_routes().unwrap().unwrap();
        let keys: Vec<&str> = routes.routes.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["mcp", "mcp-admin"]);
        // kn-dev spec p8/07 C18: each endpoint is an OAuth protected resource.
        assert!(routes.routes.iter().all(|route| route.oauth_resource));
        // Kn-dev spec p8/41 R14, R27: the admin address is the user address's twin but for its
        // key, path, permission and title.
        let [user, admin] = routes.routes.as_slice() else {
            unreachable!()
        };
        let mut twin = user.clone();
        "mcp-admin".clone_into(&mut twin.key);
        "/admin".clone_into(&mut twin.path);
        twin.access = kn_routes::module::Access::Required {
            permission: "KN_MCP__ADMIN".to_owned(),
        };
        twin.title = Some("workspace setup".to_owned());
        assert_eq!(*admin, twin);
        assert_eq!(user.title, None);
        assert_eq!(user.permission(), Some("KN_MCP__USE"));
        // Kn-dev spec p8/12 C4: core forwards the version and the two 2026 routing headers, and
        // no `Mcp-Param-*` (no tool marks a parameter `x-mcp-header`).
        let forwarded: Vec<&str> = routes.routes[0]
            .request_headers
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(
            forwarded,
            ["MCP-Protocol-Version", "Mcp-Method", "Mcp-Name"]
        );
        for name in &forwarded {
            assert!(
                [
                    crate::transport::VERSION_HEADER,
                    crate::transport::METHOD_HEADER,
                    crate::transport::NAME_HEADER
                ]
                .iter()
                .any(|read| read.eq_ignore_ascii_case(name)),
                "{name} is read by the transport"
            );
        }
        assert_eq!(crate::package::file("module-routes.json"), ROUTES);
        // Spec p5/15 C1, p5/16 C8 and p8/05 C10: the delegated grants the hand-written tools
        // need, each with its reason in the spec. p5/15's MANAGE_WORKFLOWS also covers p5/16's
        // flow tools; GENERATE_DOCUMENTS is p8/05's documents toolset. Spec p8/06 R2: the rest is
        // generated from the agent surface by kn-protocol `scripts/agent-grant.mjs` (its
        // `--check` and tests keep it current): the admin toolset's grantable reads and drafts,
        // and the read-only grants, which are never also in `system`; kn-dev spec p8/05 C9 and
        // p8/06 R7: the route permissions of the module routes it reads.
        let delegated = &registered["permissions"]["delegated"];
        assert_eq!(
            delegated["system"],
            serde_json::json!([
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
            ])
        );
        assert_eq!(
            delegated["readOnlySystem"],
            serde_json::json!(["MANAGE_USERS", "MANAGE_CONNECTED_APPS", "MANAGE_SANDBOXES"])
        );
        assert_eq!(delegated["directActions"], serde_json::json!(true));
        // Kn-dev spec p8/05 C9, p8/06 R7: the module routes its generated tools read, each a
        // `delegatedCallers` `GET` route, generated by `agent-grant.mjs` from the agent surface.
        assert_eq!(
            delegated["moduleRoutes"],
            serde_json::json!([
                {"module": "kn-files", "routes": ["attachment", "attachments", "content"]},
                {"module": "kn-observability", "routes": [
                    "logs", "metrics-endpoints", "metrics-series", "metrics-summary",
                    "request", "request-span", "request-spans", "requests"
                ]}
            ])
        );
        let mut members: Vec<&str> = delegated
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members,
            [
                "directActions",
                "moduleRoutes",
                "objects",
                "readOnlySystem",
                "system",
                "userCollections"
            ]
        );
        assert_eq!(registered["version"], env!("CARGO_PKG_VERSION"));
    }

    /// C1: the route table only grows from one release to the next.
    #[test]
    fn route_table_only_grows() {
        let routes: Value = serde_json::from_str(ROUTES).unwrap();
        let routes = routes["routes"].as_array().unwrap();
        for (key, path, methods, kind) in SERVED {
            let route = routes
                .iter()
                .find(|route| route["key"] == *key)
                .unwrap_or_else(|| panic!("the route {key} is gone"));
            assert_eq!(route["path"], *path, "{key}: path");
            assert_eq!(route["kind"], *kind, "{key}: kind");
            let now: Vec<&str> = route["methods"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_str().unwrap())
                .collect();
            for method in *methods {
                assert!(now.contains(method), "{key}: {method} is gone from {now:?}");
            }
        }
    }

    /// Spec p5/14 C17, p5/15 C13, p5/16 C9, p8/05 C7: the package's `module-settings.json` passes
    /// core's checks (module-settings.v1), with its settings. The keys are kebab-case: module-settings.v1's key pattern has no
    /// upper case.
    #[test]
    fn module_settings_parse() {
        let definitions = core_modules::module_settings::parse(SETTINGS, ROUTE_SETTINGS_BYTES)
            .unwrap_or_else(|problem| panic!("{problem:?}"));
        let keys: Vec<&str> = definitions.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "max-result-bytes",
                "max-collections",
                "max-flows",
                "max-action-tools",
                "max-wait-seconds",
                "instructions",
                "max-seed-records",
                "operation-toolsets",
                "max-operation-tools",
                "max-view-bytes",
                "max-listed-views",
                "list-ttl-ms",
                "max-in-flight-per-caller",
                "max-view-relays-in-flight",
                "max-view-open-reads",
                "view-open-wait-ms",
                "max-listed-collection-names",
                "max-listed-tool-bytes",
                "max-model-result-bytes"
            ]
        );
        // Kn-dev spec p8/37 C5: the package's defaults are the ones `Settings::of` falls back to,
        // and it reads both ends of each range.
        let fallback = crate::transport::Settings::default();
        let read = |values: &Value| {
            let s = crate::transport::Settings::of(values.as_object().unwrap());
            (
                s.max_view_open_reads as u64,
                s.view_open_wait_ms,
                s.max_listed_collection_names as u64,
            )
        };
        let packaged = core_modules::module_settings::defaults(&definitions);
        assert_eq!(
            read(&serde_json::json!(packaged)),
            read(&serde_json::json!({}))
        );
        assert_eq!(read(&serde_json::json!({})), (40, 1_500, 60));
        assert_eq!(fallback.max_view_open_reads, 40);
        for end in ["minimum", "maximum"] {
            let at = |key: &str| {
                let d = definitions.iter().find(|d| d.key == key).unwrap();
                d.schema[end].as_u64().unwrap()
            };
            let ends = (
                at("max-view-open-reads"),
                at("view-open-wait-ms"),
                at("max-listed-collection-names"),
            );
            assert_eq!(
                read(&serde_json::json!({
                    "max-view-open-reads": ends.0,
                    "view-open-wait-ms": ends.1,
                    "max-listed-collection-names": ends.2
                })),
                ends
            );
        }
        // Kn-dev spec p8/41 R1, R18: the two bounds, each with its range and default, read by
        // `Settings::of` at both ends.
        let read = |values: Value| {
            let s = crate::transport::Settings::of(values.as_object().unwrap());
            (s.max_listed_tool_bytes, s.max_model_result_bytes)
        };
        assert_eq!(read(serde_json::json!({})), (6_144, 49_152));
        assert_eq!(read(serde_json::json!(packaged)), (6_144, 49_152));
        for (key, ends) in [
            ("max-listed-tool-bytes", (2_048, 65_536)),
            ("max-model-result-bytes", (16_384, 4_194_304)),
        ] {
            let d = definitions.iter().find(|d| d.key == key).unwrap();
            assert_eq!(
                (&d.schema["minimum"], &d.schema["maximum"]),
                (&serde_json::json!(ends.0), &serde_json::json!(ends.1)),
                "{key}"
            );
        }
        for (listed, result) in [(2_048, 16_384), (65_536, 4_194_304)] {
            let values = serde_json::json!({
                "max-listed-tool-bytes": listed, "max-model-result-bytes": result
            });
            assert_eq!(read(values), (listed, result));
        }
        // Kn-dev spec p8/12 C7, Q3: 0–3600000 ms, a minute by default, as `Settings::of` reads it;
        // its presence makes the install a 2026 one (C11).
        assert_eq!(
            core_modules::module_settings::defaults(&definitions)["list-ttl-ms"],
            crate::transport::DEFAULT_LIST_TTL_MS
        );
        let ttl = definitions
            .iter()
            .find(|d| d.key == crate::transport::LIST_TTL_KEY)
            .unwrap();
        assert_eq!(ttl.schema["minimum"], 0);
        assert_eq!(ttl.schema["maximum"], 3_600_000);
        let defaults = core_modules::module_settings::defaults(&definitions);
        assert_eq!(defaults["max-result-bytes"], 1_048_576);
        assert_eq!(defaults["max-collections"], 500);
        assert_eq!(defaults["instructions"], Value::Null);
        assert_eq!(defaults["max-seed-records"], 200);
        assert_eq!(
            defaults["max-view-bytes"],
            crate::view::DEFAULT_MAX_VIEW_BYTES
        );
        // Kn-dev spec p8/10 R9, R22: 0–200, 50 by default, as `Settings::of` reads it.
        assert_eq!(
            defaults["max-listed-views"],
            crate::view::DEFAULT_MAX_LISTED_VIEWS
        );
        let listed = definitions
            .iter()
            .find(|d| d.key == "max-listed-views")
            .unwrap();
        assert_eq!(listed.schema["minimum"], 0);
        assert_eq!(listed.schema["maximum"], 200);
        let seed = definitions
            .iter()
            .find(|d| d.key == "max-seed-records")
            .unwrap();
        let bounded = |value: i64| {
            let mut values = serde_json::Map::new();
            values.insert("max-seed-records".to_owned(), value.into());
            core_modules::module_settings::check_values(std::slice::from_ref(seed), &values)
                .is_empty()
        };
        assert!(bounded(1) && bounded(1000));
        assert!(!bounded(0) && !bounded(1001));
        assert_eq!(defaults["max-flows"], 500);
        assert_eq!(defaults["max-action-tools"], 50);
        assert_eq!(defaults["max-wait-seconds"], 30);
        // Spec p8/05 C7: every toolset by default, in kn-protocol's order; `[]` is valid and lists
        // none; an unknown toolset is refused.
        assert_eq!(
            defaults["operation-toolsets"],
            serde_json::json!(*crate::operations::TOOLSET_NAMES)
        );
        assert_eq!(defaults["max-operation-tools"], 200);
        let toolsets = definitions
            .iter()
            .find(|d| d.key == "operation-toolsets")
            .unwrap();
        let toolsets_valid = |value: Value| {
            let mut values = serde_json::Map::new();
            values.insert("operation-toolsets".to_owned(), value);
            core_modules::module_settings::check_values(std::slice::from_ref(toolsets), &values)
                .is_empty()
        };
        assert!(toolsets_valid(serde_json::json!([])));
        assert!(toolsets_valid(serde_json::json!(["me", "records"])));
        assert!(!toolsets_valid(serde_json::json!(["elsewhere"])));
        // Kn-dev spec p8/09 R16: the closed enum is kn-protocol's toolsets, `metrics` included,
        // and `maxItems` admits every one of them; a stored value without `metrics` stays valid.
        assert_eq!(
            toolsets.schema["items"]["enum"],
            serde_json::json!(*crate::operations::TOOLSET_NAMES)
        );
        assert!(
            crate::operations::TOOLSET_NAMES
                .iter()
                .any(|t| t == "metrics")
        );
        assert_eq!(
            toolsets.schema["maxItems"],
            serde_json::json!(crate::operations::TOOLSET_NAMES.len())
        );
        assert_eq!(toolsets.schema["maxItems"], 11);
        assert!(toolsets_valid(serde_json::json!(
            *crate::operations::TOOLSET_NAMES
        )));
        assert!(toolsets_valid(serde_json::json!([
            "records",
            "config",
            "approvals",
            "flows",
            "documents",
            "checks",
            "me",
            "files"
        ])));
        assert!(toolsets_valid(serde_json::json!(["metrics"])));
        let mut none = defaults.clone();
        none.insert("operation-toolsets".to_owned(), serde_json::json!([]));
        assert!(
            crate::transport::Settings::of(&none)
                .operations
                .toolsets
                .is_empty()
        );
        let read = crate::transport::Settings::of(&defaults);
        assert_eq!(read, crate::transport::Settings::default());
    }

    /// Kn-dev spec p8/17 R7: the instructions of the address that writes views name
    /// `describe_view_components` and the views guide.
    #[test]
    fn instructions_name_describe_view_components() {
        let text = crate::transport::INSTRUCTIONS_ADMIN;
        assert!(text.contains("describe_view_components"));
        assert!(text.contains("kn://docs/views"));
    }

    /// Kn-dev spec p8/41 R13, R28: a client may cut longer instructions; each address's name
    /// `describe_tool`, the other address and only documents their address has.
    #[test]
    fn instructions_fit_4096_characters() {
        use crate::servers::Address;
        for (address, text, other) in [
            (
                Address::User,
                crate::transport::INSTRUCTIONS,
                ["Kelta MCP: workspace setup", "followed by /admin"],
            ),
            (
                Address::Admin,
                crate::transport::INSTRUCTIONS_ADMIN,
                ["everyday server, \"Kelta MCP\"", "without /admin"],
            ),
        ] {
            assert!(
                text.chars().count() < 4_096,
                "{address:?}: {} characters",
                text.chars().count()
            );
            assert!(text.contains("describe_tool"), "{address:?}");
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            for name in other {
                assert!(text.contains(name), "{address:?}: {name}");
            }
            let documents = crate::resources::list(address);
            for word in text.split(|c: char| c.is_whitespace() || "`,;()".contains(c)) {
                let word = word.trim_end_matches('.');
                if word.starts_with("kn://docs/") {
                    assert!(
                        documents.iter().any(|d| d["uri"] == word),
                        "{address:?}: {word}"
                    );
                }
            }
        }
    }

    /// Kn-dev spec p8/41 R25: the admin address's permission is a system administrator's unless a
    /// workspace grants it, is no setup permission, and is not the user address's.
    #[test]
    fn the_package_grants_admin_to_system_administrator_only() {
        let records = |file: &str| -> Vec<Value> {
            let doc: Value = serde_json::from_str(crate::package::file(file)).unwrap();
            doc["records"].as_array().unwrap().clone()
        };
        let permissions = records("records/permissions.json");
        let admin = permissions
            .iter()
            .find(|p| p["name"] == "KN_MCP__ADMIN")
            .expect("the permission");
        assert_eq!(admin["setupGrade"], false);
        assert_eq!(admin["platformOnly"], false);
        let holders = |permission: &str| -> Vec<String> {
            records("records/profile-system-permissions.json")
                .iter()
                .filter(|g| g["permissionName"] == permission)
                .map(|g| g["profileId"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(holders("KN_MCP__ADMIN"), ["System Administrator"]);
        assert_eq!(
            holders("KN_MCP__USE"),
            ["System Administrator", "Standard User"]
        );
    }

    /// C17: the largest settings object fits the signed `route.settings` bound. The widest
    /// 1000-character `instructions` is a control character, which JSON escapes to six bytes
    /// (`\u0001`); a four-byte UTF-8 character and a two-byte escape (`\\`) are narrower.
    #[test]
    fn instructions_fit_the_route_settings_bound() {
        let definitions =
            core_modules::module_settings::parse(SETTINGS, ROUTE_SETTINGS_BYTES).unwrap();
        let largest = serde_json::json!({
            "max-result-bytes": 4_194_304,
            "max-collections": 2000,
            "max-seed-records": 1000,
            "max-flows": 2000,
            "max-action-tools": 200,
            "max-wait-seconds": 60,
            "operation-toolsets": *crate::operations::TOOLSET_NAMES,
            "max-operation-tools": 200,
            "max-view-bytes": 262_144,
            "max-listed-views": 200,
            "list-ttl-ms": 3_600_000,
            "max-in-flight-per-caller": 64,
            "max-view-relays-in-flight": 16,
            "max-view-open-reads": 100,
            "view-open-wait-ms": 10_000,
            "max-listed-collection-names": 2000,
            "max-listed-tool-bytes": 65_536,
            "max-model-result-bytes": 4_194_304,
            "instructions": "\u{1}".repeat(1000),
        });
        let values = largest.as_object().unwrap().clone();
        assert!(
            core_modules::module_settings::check_values(&definitions, &values).is_empty(),
            "the largest values are valid"
        );
        let size = serde_json::to_vec(&largest).unwrap().len();
        assert!(size <= ROUTE_SETTINGS_BYTES, "{size} bytes");
        for widest in ["\\", "\u{1D11E}", "\u{1}"] {
            let mut values = values.clone();
            values.insert("instructions".to_owned(), widest.repeat(1000).into());
            assert!(core_modules::module_settings::check_values(&definitions, &values).is_empty());
            let size = serde_json::to_vec(&values).unwrap().len();
            assert!(size <= ROUTE_SETTINGS_BYTES, "{widest:?}: {size} bytes");
        }
        // One character more is refused, so nothing wider can be stored.
        let mut over = values;
        over.insert("instructions".to_owned(), "a".repeat(1001).into());
        assert!(!core_modules::module_settings::check_values(&definitions, &over).is_empty());
    }

    /// Kn-dev spec p8/12 §7: the OpenAPI's `MCP-Protocol-Version` enum is every version served,
    /// newest first, and it documents the two 2026 routing headers.
    #[test]
    fn openapi_versions_match() {
        let openapi = include_str!("../openapi.yaml");
        let line = openapi
            .lines()
            .skip_while(|line| !line.contains("- name: MCP-Protocol-Version"))
            .find(|line| line.contains("enum:"))
            .expect("the header's enum");
        let listed: Vec<String> = line
            .split('[')
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .unwrap_or_default()
            .split(',')
            .map(|v| v.trim().trim_matches('\'').to_owned())
            .collect();
        assert_eq!(listed, crate::transport::VERSIONS);
        for name in ["- name: Mcp-Method", "- name: Mcp-Name"] {
            assert!(openapi.contains(name), "{name}");
        }
    }
}
