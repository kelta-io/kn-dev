#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use core_model::Package;
use core_modules::seed::SeedModule;
use kn_db::testing::TestDatabase;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;
use crate::testing::migrated;

/// A seeded module of `id` at `version` whose package is one `package.json` (`package_json`),
/// leaked so it is `'static` as the embedded seed is.
fn module(id: &'static str, version: &str, package_json: &str) -> Result<SeedModule, Vec<String>> {
    let leak = |text: String| -> &'static [u8] { Box::leak(text.into_bytes().into_boxed_slice()) };
    let package =
        leak(json!({ "formatVersion": 1, "files": [{ "path": "package.json", "content": package_json }] }).to_string());
    let manifest = leak(
        json!({
            "protocolVersion": 2,
            "id": id,
            "version": version,
            "name": "Test module",
            "tier": "system",
            "package": { "path": seed::PACKAGE_FILE, "sha256": core_modules::sha256_hex(package) },
        })
        .to_string(),
    );
    seed::check(id, manifest, package)
}

fn package_json(id: &str, namespaces: &[&str]) -> String {
    json!({ "formatVersion": 1, "id": id, "settingNamespaces": namespaces }).to_string()
}

/// Spec p1/04 Q5, p4/01 C22: each seeded package passes checks 9 and 7 against core's platform
/// resources, owns its namespace (core does not), and its definitions are owned by `module:<id>`
/// (kn-edge: `edge`; kn-identity: `identity`, spec p1/09a §9 item 2). kn-shell ships routes and no
/// settings (spec p1/11: its knobs are core's `ui.*`).
#[test]
fn packages_pass_their_checks() {
    let registry = crate::wiring::registry().unwrap();
    let packages = seed::packages(&registry).unwrap();
    let ids: Vec<&str> = packages.iter().map(Package::key).collect();
    assert_eq!(ids, ["kn-edge", "kn-identity", "kn-notify", "kn-shell"]);
    let mut altered = packages[2].clone();
    altered.hash.push('a');
    assert!(
        core_metadata::checks::platform_package_problems(&registry, &altered)
            .iter()
            .any(|problem| problem.contains("checked compiled registry package"))
    );
    assert!(packages[3].manifest.setting_namespaces.is_empty());
    assert!(core_settings::definitions::of_package(&packages[3]).is_empty());
    for (package, namespace) in packages.iter().zip(["edge", "identity", "notify"]) {
        assert_eq!(package.manifest.setting_namespaces, [namespace]);
        let definitions = core_settings::definitions::of_package(package);
        assert!(!definitions.is_empty());
        let owner = format!("module:{}", package.key());
        let prefix = format!("{namespace}.");
        assert!(
            definitions
                .iter()
                .all(|d| d.owner == owner && d.key.starts_with(&prefix))
        );
    }
}

/// A module that claims a namespace core or another module owns is refused, and so is a package
/// whose id is not the module's (C8 `ID_MISMATCH`, at the seed's check).
#[test]
fn a_namespace_has_one_owner() {
    let registry = crate::wiring::registry().unwrap();
    assert!(
        !registry
            .package()
            .manifest
            .setting_namespaces
            .contains(&"edge".to_owned()),
        "core does not own edge"
    );
    let takes_events = module("kn-test", "1.0.0", &package_json("kn-test", &["events", "test"])).unwrap();
    let takes_test = module("kn-other", "1.0.0", &package_json("kn-other", &["test"])).unwrap();
    let problems = seed::packages_of(&registry, &[takes_events, takes_test]).unwrap_err();
    assert_eq!(
        problems,
        [
            "module kn-test: setting namespace events is already core's",
            "module kn-other: setting namespace test is already kn-test's",
        ]
    );
    let problems = module("kn-other", "1.0.0", &package_json("kn-another", &[])).unwrap_err();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with("module kn-other: kn-package.json:"),
        "{problems:?}"
    );
}

/// Every module default passes its own value check at the platform scope: the seeded
/// `edge.response-headers` its `response-header-profiles`, the seeded `identity.clients` its
/// `oidc-clients`, and the identity lifetimes their `at-most-inherited`.
#[test]
fn module_defaults_pass_their_checks() {
    let registry = crate::wiring::registry().unwrap();
    let packages = seed::packages(&registry).unwrap();
    let definitions: Vec<kn_settings::Definition> = packages
        .iter()
        .flat_map(core_settings::definitions::of_package)
        .collect();
    let view = kn_settings::View::new(Arc::new(kn_settings::Registry::fallback(definitions.clone())), None);
    let limits = core_settings::value::Limits {
        max_bytes: 65_536,
        backtrack_limit: 1_000_000,
    };
    for key in [
        "edge.response-headers",
        "identity.clients",
        "identity.session.max-age-seconds",
        "identity.refresh.max-age-seconds",
    ] {
        let definition = definitions.iter().find(|d| d.key == key).unwrap();
        assert!(
            definition.schema.get("x-kn-check").is_some(),
            "{key} carries a value check"
        );
    }
    for definition in &definitions {
        let violations = core_settings::value::check(
            definition,
            &definition.default,
            kn_settings::Scope::Platform,
            &view,
            limits,
        );
        assert!(violations.is_empty(), "{}: {violations:?}", definition.key);
    }
}

async fn emitter(db: &Db) -> Emitter {
    Emitter::new(Outbox::connect(db).await.unwrap(), || None)
}

/// (module id, version, withdrawn, origin) of every registry row.
async fn rows(db: &Db) -> BTreeSet<(String, String, bool, String)> {
    let mut tx = db.begin_platform_read("test: module rows").await.unwrap();
    let rows: Vec<(String, String, bool, String)> =
        sqlx::query_as("SELECT module_id, version, withdrawn, origin FROM module_version")
            .fetch_all(tx.conn())
            .await
            .unwrap();
    tx.commit().await.unwrap();
    rows.into_iter().collect()
}

async fn config_events(db: &Db) -> i64 {
    let mut tx = db.begin_platform_read("test: module events").await.unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform_outbox WHERE kind = 'kn.config.module-versions.changed'")
            .fetch_one(tx.conn())
            .await
            .unwrap();
    tx.commit().await.unwrap();
    count
}

/// C22: `kn migrate` stores one distribution row per seeded module, with its files and blobs, then
/// applies the packages' platform content (kn-edge's definitions are there).
#[sqlx::test(migrations = false)]
async fn seed_writes_rows_then_platform_content(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb: TestDatabase = migrated(pool, connect).await;
    let db = tdb.db();
    let modules = seed::modules().unwrap();
    let expected: BTreeSet<(String, String, bool, String)> = modules
        .iter()
        .map(|m| {
            (
                m.id.to_owned(),
                m.version().to_owned(),
                false,
                "distribution".to_owned(),
            )
        })
        .collect();
    assert_eq!(rows(&db).await, expected);
    let mut tx = db.begin_platform_read("test: module seed").await.unwrap();
    for module in modules {
        let stored = platform::find(&mut tx, module.id, module.version(), true)
            .await
            .unwrap()
            .unwrap();
        assert!(stored.same_files(&module.files), "{}", module.id);
        assert_eq!(stored.url, None);
        assert_eq!(stored.manifest.as_ref().and_then(|m| m["id"].as_str()), Some(module.id));
        for file in &module.files {
            let blob = platform::blob(&mut tx, &PgBlobs, &file.sha256).await.unwrap().unwrap();
            assert_eq!(blob, file.bytes, "{} {}", module.id, file.path);
        }
    }
    let definitions: i64 = sqlx::query_scalar("SELECT count(*) FROM setting_definition WHERE key LIKE 'edge.%'")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(definitions > 0, "kn-edge's definitions were applied after the seed");
    check_seed(&db, "kn migrate").await.unwrap();
}

/// C22: a second run writes nothing and emits nothing.
#[sqlx::test(migrations = false)]
async fn rerun_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let before = rows(&db).await;
    let events = config_events(&db).await;
    let mut items = Vec::new();
    seed_registry(&db, &emitter(&db).await, seed::modules().unwrap(), &mut items)
        .await
        .unwrap();
    assert!(
        items.is_empty(),
        "{:?}",
        items.iter().map(|i| &i.natural_key).collect::<Vec<_>>()
    );
    assert_eq!(rows(&db).await, before);
    assert_eq!(config_events(&db).await, events);
}

/// C22: the same id and version with other bytes fails the step, and stores nothing.
#[sqlx::test(migrations = false)]
async fn changed_bytes_without_a_version_bump_fail(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let shell = seed::modules().unwrap().iter().find(|m| m.id == "kn-shell").unwrap();
    let changed = module("kn-shell", shell.version(), &package_json("kn-shell", &[])).unwrap();
    let before = rows(&db).await;
    let problems = seed_registry(&db, &emitter(&db).await, &[changed], &mut Vec::new())
        .await
        .unwrap_err();
    assert_eq!(
        problems,
        [format!(
            "module kn-shell {} is already registered with other content: bump its version",
            shell.version()
        )]
    );
    assert_eq!(rows(&db).await, before);
}

/// C22: a distribution version the seed dropped is withdrawn, never deleted, and comes back when
/// the seed has it again. C23: a withdrawn seed version still passes serve's check.
#[sqlx::test(migrations = false)]
async fn a_dropped_version_is_withdrawn(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let modules = seed::modules().unwrap();
    let kept: Vec<SeedModule> = modules.iter().filter(|m| m.id != "kn-shell").cloned().collect();
    let mut items = Vec::new();
    seed_registry(&db, &emitter(&db).await, &kept, &mut items)
        .await
        .unwrap();
    let shell = modules.iter().find(|m| m.id == "kn-shell").unwrap();
    let key = format!("kn-shell@{}", shell.version());
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].natural_key.as_str(), items[0].action),
        (key.as_str(), Action::Deactivate)
    );
    let withdrawn = (
        "kn-shell".to_owned(),
        shell.version().to_owned(),
        true,
        "distribution".to_owned(),
    );
    assert!(rows(&db).await.contains(&withdrawn));
    check_seed(&db, "kn migrate").await.unwrap();

    let mut items = Vec::new();
    seed_registry(&db, &emitter(&db).await, modules, &mut items)
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].natural_key.as_str(), items[0].action),
        (key.as_str(), Action::Update)
    );
    assert!(rows(&db).await.iter().all(|row| !row.2));
}

/// C23: serve's check names the migrate command until every seed version is stored.
#[sqlx::test(migrations = false)]
async fn serve_waits_for_every_seed_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let mut tx = db.begin_platform("test: drop a seed row").await.unwrap();
    sqlx::query("DELETE FROM module_version WHERE module_id = 'kn-shell'")
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let error = check_seed(&db, "kn migrate").await.unwrap_err().to_string();
    assert!(error.starts_with("module registry behind: run `kn migrate`"), "{error}");
    assert!(error.contains("kn-shell"), "{error}");
}
