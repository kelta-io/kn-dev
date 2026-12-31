use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::sha256_hex;

/// kn-protocol's `modules/`, read in place through the link `kn-core/modules` (kn-dev spec
/// ops/monorepo D6).
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules")
}

/// C21: core's `metadata/modules/index.json` lists module ids once each, every one of them a module
/// of kn-protocol's `modules/index.json` with its manifest and package document there, and
/// `metadata/modules/` holds nothing else. kn-protocol's index lists every distribution module; a
/// module that registers its own version (kn-notify, kn-dev spec p4/07 C27) is not in core's.
#[test]
fn index_is_the_directory() {
    let index: Value = serde_json::from_slice(index_bytes()).unwrap();
    assert_eq!(index["formatVersion"], 1);
    let listed: Vec<&str> = index["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(listed, super::index());
    let unique: BTreeSet<&str> = listed.iter().copied().collect();
    assert_eq!(
        unique.len(),
        listed.len(),
        "metadata/modules/index.json lists an id twice"
    );
    let protocol: Value = serde_json::from_slice(&std::fs::read(root().join("index.json")).unwrap()).unwrap();
    let published: BTreeSet<&str> = protocol["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for id in &listed {
        assert!(
            published.contains(id),
            "{id} is not in kn-protocol's modules/index.json"
        );
        for file in [MANIFEST_FILE, PACKAGE_FILE] {
            assert!(root().join(id).join(file).is_file(), "kn-protocol/modules/{id}/{file}");
        }
    }
    let own: Vec<String> = std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../metadata/modules"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(own, ["index.json"], "metadata/modules/ holds only core's index");
}

/// C21, C22: every seeded module passes the seed's checks, its manifest pins its package document's
/// bytes, and the embedded bytes are the files on disk.
#[test]
fn digests_match() {
    let modules = modules().unwrap_or_else(|problems| panic!("{problems:#?}"));
    assert_eq!(modules.len(), files().len());
    for module in modules {
        let dir = root().join(&module.id);
        let manifest = std::fs::read(dir.join(MANIFEST_FILE)).unwrap();
        let package = std::fs::read(dir.join(PACKAGE_FILE)).unwrap();
        assert_eq!(module.files[0].bytes.as_ref(), manifest.as_slice(), "{}", module.id);
        assert_eq!(module.files[1].bytes.as_ref(), package.as_slice(), "{}", module.id);
        assert_eq!(module.files[0].sha256, sha256_hex(&manifest));
        assert_eq!(module.manifest.package.sha256, sha256_hex(&package), "{}", module.id);
        assert_eq!(module.files[1].sha256, module.manifest.package.sha256);
        assert_eq!(module.metadata().key(), module.id);
        assert_eq!(module.metadata().version, module.version());
        assert!(module.id.starts_with(manifest::PLATFORM_PREFIX), "{}", module.id);
    }
}

/// C22: a changed package without its manifest's new digest is refused, naming the module.
#[test]
fn a_package_its_manifest_does_not_pin_is_refused() {
    let (id, manifest, package) = files()[0];
    let mut changed = package.to_vec();
    changed.push(b'\n');
    let changed: &'static [u8] = Box::leak(changed.into_boxed_slice());
    let problems = check(id, Bytes::from_static(manifest), Bytes::from_static(changed)).unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("module {id}: {PACKAGE_FILE} is "))),
        "{problems:?}"
    );
    // The manifest of another module is refused too.
    if let Some((other, _, _)) = files().get(1) {
        let problems = check(other, Bytes::from_static(manifest), Bytes::from_static(package)).unwrap_err();
        assert!(
            problems.iter().any(|p| p.contains("its manifest names the module")),
            "{problems:?}"
        );
    }
}

/// C21: the edge files of the seed are the packages' `routes.json` and `route-policies.cedar`.
#[test]
fn edge_files_come_from_the_packages() {
    let modules = modules().unwrap();
    assert!(modules.iter().any(|m| m.routes().is_some()));
    for module in modules {
        for file in &module.package.files {
            let edge = core_model::package::EDGE_FILES.contains(&file.path.as_str());
            if edge {
                assert_eq!(module.package.edge_file(&file.path), Some(file.content.as_str()));
            }
        }
    }
}

/// A seeded version of `acme-insights` at tier `tier` with `capabilities` (manifest members) and
/// `routes` as its `module-routes.json` entries: (manifest bytes, package bytes).
fn version(tier: &str, capabilities: Value, routes: Option<Value>) -> (Bytes, Bytes) {
    let package = json!({ "formatVersion": 1, "id": "acme-insights", "settingNamespaces": [] }).to_string();
    let mut files = vec![json!({ "path": "package.json", "content": package })];
    if let Some(routes) = routes {
        files.push(json!({
            "path": "module-routes.json",
            "content": json!({ "formatVersion": 1, "routes": routes }).to_string(),
        }));
    }
    let package = serde_json::to_vec(&json!({ "formatVersion": 1, "files": files })).unwrap();
    let mut manifest = json!({
        "protocolVersion": 2,
        "id": "acme-insights",
        "version": "1.0.0",
        "name": "Insights",
        "tier": tier,
        "package": { "path": PACKAGE_FILE, "sha256": sha256_hex(&package) },
    });
    for (key, value) in capabilities.as_object().unwrap() {
        manifest[key] = value.clone();
    }
    (
        Bytes::from(serde_json::to_vec(&manifest).unwrap()),
        Bytes::from(package),
    )
}

fn route(key: &str, access: Value, kind: &str) -> Value {
    let mut route = json!({ "key": key, "path": format!("/{key}"), "methods": ["GET"], "kind": kind });
    for (name, value) in access.as_object().unwrap() {
        route[name] = value.clone();
    }
    route
}

fn required(key: &str) -> Value {
    route(key, json!({ "auth": "required", "permission": "VIEW_SETUP" }), "http")
}

fn refused(problems: &[String]) -> bool {
    problems.iter().any(|p| p.contains(ROUTE_NOT_ALLOWED))
}

/// Kn-dev spec p5/17 C20 as spec p5/14 C2 amends it: only a platform or tenant version whose
/// capabilities are all native holds `module-routes.json` (a version with only routes counts); a
/// system version or one with an `http` capability is refused `MODULE_ROUTE_NOT_ALLOWED`. No
/// seeded version of core's index holds one.
#[test]
fn only_a_native_platform_or_tenant_version_holds_module_routes() {
    for module in modules().unwrap() {
        assert!(module.package.routes.is_none(), "{}", module.id);
    }
    let native = json!({ "jobs": [{ "key": "sweep", "runtime": "native", "timeoutMs": 1000 }] });
    for tier in ["platform", "tenant"] {
        for capabilities in [json!({}), native.clone()] {
            let (manifest, package) = version(tier, capabilities, Some(json!([required("reports")])));
            let module = check("acme-insights", manifest, package).unwrap_or_else(|p| panic!("{p:?}"));
            assert_eq!(module.package.routes.as_ref().unwrap().routes.len(), 1);
            assert_eq!(serves_every_tenant(&module.manifest), tier == "platform");
            assert_eq!(installs_natively(&module.manifest), tier == "tenant");
        }
    }
    let http = json!({ "baseUrl": "https://insights.example.test",
        "jobs": [{ "key": "sweep", "runtime": "http", "timeoutMs": 1000 }] });
    for (tier, capabilities) in [("system", json!({})), ("platform", http.clone()), ("tenant", http)] {
        let (manifest, package) = version(tier, capabilities, Some(json!([required("reports")])));
        let problems = check("acme-insights", manifest, package).unwrap_err();
        assert!(refused(&problems), "{tier}: {problems:?}");
    }
    // Without routes, a system version is a seed as before.
    let (manifest, package) = version("system", json!({}), None);
    assert!(check("acme-insights", manifest, package).is_ok());
}

/// Kn-dev spec p5/14 C1, C2: a tenant-tier version whose capabilities are all native seeds, with
/// every route kind an install may hold: a public route, an `sse` route that acts for its caller.
#[test]
fn a_tenant_tier_native_version_seeds() {
    let mut acting = route("mcp", json!({ "auth": "required", "permission": "VIEW_SETUP" }), "sse");
    acting["actsFor"] = json!("caller");
    acting["methods"] = json!(["GET", "POST"]);
    let routes = json!([acting, route("hook", json!({ "auth": "public" }), "http")]);
    let (manifest, package) = version("tenant", json!({}), Some(routes));
    let module = check("acme-insights", manifest, package).unwrap_or_else(|p| panic!("{p:?}"));
    assert!(installs_natively(&module.manifest));
    assert!(!serves_every_tenant(&module.manifest));
    assert_eq!(module.package.routes.as_ref().unwrap().routes.len(), 2);
}

/// Kn-dev spec p5/14 C1: the seed is the one source of `native`; a fetched or registered
/// tenant version with a native capability is `RUNTIME_NOT_ALLOWED`.
#[test]
fn a_fetched_native_version_is_refused() {
    let native = json!({ "jobs": [{ "key": "sweep", "runtime": "native", "timeoutMs": 1000 }] });
    let (manifest, _) = version("tenant", native, None);
    for source in [crate::manifest::Source::Fetched, crate::manifest::Source::Registered] {
        let problems = crate::manifest::check(&manifest, source).unwrap_err();
        assert!(
            problems.iter().any(|p| p.code() == "RUNTIME_NOT_ALLOWED"),
            "{source:?}: {problems:?}"
        );
    }
}

/// Kn-dev spec p5/14 C2: a tenant-tier version's routes are written per install, never as the
/// platform rows a platform version's are (`serves_every_tenant` is what writes them).
#[test]
fn a_tenant_tier_version_writes_no_platform_rows() {
    let (manifest, package) = version("tenant", json!({}), Some(json!([required("reports")])));
    let module = check("acme-insights", manifest, package).unwrap();
    assert!(!serves_every_tenant(&module.manifest));
    let (manifest, package) = version("platform", json!({}), Some(json!([required("reports")])));
    assert!(serves_every_tenant(
        &check("acme-insights", manifest, package).unwrap().manifest
    ));
}

/// Kn-dev spec p5/17 C20: every route of a platform version is `required` and `http`, acting for
/// no one; a `public`, `sse`, `ws` or acting route is refused.
#[test]
fn public_or_streaming_platform_routes_are_refused() {
    let cases = [
        route("open", json!({ "auth": "public" }), "http"),
        route(
            "events",
            json!({ "auth": "required", "permission": "VIEW_SETUP" }),
            "sse",
        ),
        route(
            "socket",
            json!({ "auth": "required", "permission": "VIEW_SETUP" }),
            "ws",
        ),
        {
            let mut acting = required("acting");
            acting["actsFor"] = json!("caller");
            acting
        },
    ];
    for case in cases {
        let (manifest, package) = version("platform", json!({}), Some(json!([required("reports"), case.clone()])));
        let problems = check("acme-insights", manifest, package).unwrap_err();
        assert!(refused(&problems), "{case}: {problems:?}");
        let key = case["key"].as_str().unwrap();
        assert!(
            problems.iter().any(|p| p.contains(&format!("route {key} "))),
            "{problems:?}"
        );
    }
}

/// P6/15: only the precise native Files declaration can compile public media admission.
#[test]
fn native_public_media_seed_is_exact_and_closed() {
    let (bytes, _) = version("platform", json!({"id":"kn-files","publicMedia":true}), None);
    let manifest = manifest::check(&bytes, Source::Seed).unwrap();
    let file = |route: Value| {
        kn_routes::module::check(&serde_json::to_vec(&json!({"formatVersion":1,"routes":[route]})).unwrap()).unwrap()
    };
    let content = json!({"key":"public-media-content","path":"/public-media/*/content","methods":["GET"],"auth":"public","kind":"http","responseMode":"stream","maxBodyBytes":1024,"timeoutMs":15000});
    let valid = file(content.clone());
    assert!(route_problems(&manifest, Some(&valid)).is_empty());
    let compiled = compile_platform_routes(&manifest, &valid);
    assert_eq!(
        kn_routes::guest_media_operation(&compiled[0]),
        Some(kn_jose::guest_media::GuestMediaAdmission::Content)
    );
    let mut wrong = content.clone();
    wrong["path"] = json!("/public-media/*/wrong");
    assert!(refused(&route_problems(&manifest, Some(&file(wrong)))));
    let mut wrong = content.clone();
    wrong["responseMode"] = json!("buffered");
    assert!(refused(&route_problems(&manifest, Some(&file(wrong)))));
    let (bytes, _) = version("platform", json!({"id":"kn-files"}), None);
    let unmarked = manifest::check(&bytes, Source::Seed).unwrap();
    assert!(refused(&route_problems(&unmarked, Some(&valid))));
}

/// Kn-dev spec p4/16 C2 (c): the distribution seed refuses a version whose manifest has a `ui`,
/// every tier, with C1's error naming the module, so `kn migrate` fails before anything is
/// written; a seeder's extra file is refused too, and a stored version with a `ui` is retired.
#[test]
fn seed_refuses_a_version_with_ui() {
    for tier in ["system", "platform", "tenant"] {
        let (manifest, package) = version(tier, json!({}), None);
        let mut manifest: Value = serde_json::from_slice(&manifest).unwrap();
        manifest["ui"] = json!({ "manifest": { "path": "ui/ui-manifest.json", "sha256": "a".repeat(64) } });
        let manifest = Bytes::from(serde_json::to_vec(&manifest).unwrap());
        assert!(retired(&manifest));
        let problems = check("acme-insights", manifest.clone(), package.clone()).unwrap_err();
        assert_eq!(
            problems,
            [format!(
                "module acme-insights: INVALID_MANIFEST at /ui: {}",
                manifest::UI_CODE_RETIRED_DETAIL
            )],
            "{tier}"
        );
        let extra = [("ui/ui-manifest.json".to_owned(), Bytes::from_static(b"{}"))];
        assert!(check_with_files("acme-insights", manifest, package, &extra).is_err());
    }
    let (manifest, package) = version("platform", json!({}), None);
    assert!(!retired(&manifest));
    let extra = [("ui/ui-manifest.json".to_owned(), Bytes::from_static(b"{}"))];
    let problems = check_with_files("acme-insights", manifest.clone(), package.clone(), &extra).unwrap_err();
    assert_eq!(
        problems,
        ["module acme-insights: ui/ui-manifest.json is not a file of its manifest"]
    );
    assert!(check_with_files("acme-insights", manifest, package, &[]).is_ok());
}
