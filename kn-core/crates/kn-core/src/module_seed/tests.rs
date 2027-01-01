#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use core_model::Package;
use core_modules::seed::SeedModule;
use kn_db::testing::TestDatabase;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;
use crate::testing::migrated;

#[test]
fn public_media_profile_and_admission_are_derived_only_for_the_native_distribution() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../kn-protocol/modules/kn-files/");
    let mut module = seed::check(
        "kn-files",
        std::fs::read(format!("{root}kn-module.json")).unwrap().into(),
        std::fs::read(format!("{root}kn-package.json")).unwrap().into(),
    )
    .unwrap();
    // The released Files manifest now enables the capability. Verify the four actual
    // routes derived from its checked package, including the stream response profile.
    assert_eq!(module.manifest.document["publicMedia"], json!(true));
    let derived = platform_routes(&module);
    let media: Vec<_> = derived.iter().filter(|route| route.guest_media).collect();
    assert_eq!(media.len(), 4);
    for operation in [
        kn_jose::guest_media::GuestMediaAdmission::Intake,
        kn_jose::guest_media::GuestMediaAdmission::Completion,
        kn_jose::guest_media::GuestMediaAdmission::List,
        kn_jose::guest_media::GuestMediaAdmission::Content,
    ] {
        let route = media
            .iter()
            .find(|route| kn_routes::guest_media_operation(route) == Some(operation))
            .unwrap();
        assert_eq!(
            route.response_headers == kn_routes::module::PUBLIC_MEDIA_PROFILE,
            operation == kn_jose::guest_media::GuestMediaAdmission::Content
        );
    }
    // A copy with the capability disabled receives no Guest marker, even with these
    // same routes. A different module id cannot derive the native capability either.
    module.manifest.document["publicMedia"] = json!(false);
    let ordinary = platform_routes(&module);
    assert_eq!(ordinary.len(), derived.len());
    assert!(ordinary.iter().all(|route| !route.guest_media));
    module.manifest.document["publicMedia"] = json!(true);
    module.id = "other-module".to_owned();
    module.manifest.id = module.id.clone();
    module.manifest.document["id"] = json!(module.id);
    let other = platform_routes(&module);
    assert_eq!(other.len(), derived.len());
    assert!(other.iter().all(|route| !route.guest_media));
}

/// A seeded module of `id` at `version` whose package is one `package.json` (`package_json`),
/// leaked so it is `'static` as the embedded seed is.
fn module(id: &str, version: &str, package_json: &str) -> Result<SeedModule, Vec<String>> {
    module_of(id, version, &[("package.json", package_json)])
}

/// A seeded module of `id` at `version` whose package is `files` (path, content).
fn module_of(id: &str, version: &str, files: &[(&str, &str)]) -> Result<SeedModule, Vec<String>> {
    let files: Vec<serde_json::Value> = files
        .iter()
        .map(|(path, content)| json!({ "path": path, "content": content }))
        .collect();
    let package = bytes::Bytes::from(json!({ "formatVersion": 1, "files": files }).to_string());
    let manifest = bytes::Bytes::from(
        json!({
            "protocolVersion": 2,
            "id": id,
            "version": version,
            "name": "Test module",
            "tier": "system",
            "package": { "path": seed::PACKAGE_FILE, "sha256": core_modules::sha256_hex(&package) },
        })
        .to_string(),
    );
    seed::check(id, manifest, package)
}

/// `kn-extra` at `version`: a distribution module outside core's index, as another service's
/// seeder registers one (kn-dev spec p4/07 C27): a setting definition, a credential type and a
/// route.
pub(crate) fn extra(version: &str) -> SeedModule {
    let definitions = json!({ "resource": "setting-definitions", "records": [{
        "key": "extra.greeting",
        "label": "Greeting",
        "description": "A test module's setting.",
        "category": "extra",
        "schema": { "type": "string", "maxLength": 40 },
        "default": "hello",
        "allowedScopes": ["platform"],
        "exposure": "platform",
    }]})
    .to_string();
    let types = json!({ "collection": "credential-types", "records": [{
        "key": "extra-login",
        "displayName": "Extra login",
        "description": "A test module's credential type.",
        "owner": "module:kn-extra",
        "scopes": ["platform"],
        "propertiesSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["username"],
            "properties": { "username": { "type": "string", "title": "Username", "minLength": 1, "maxLength": 80 } },
        },
        "secretSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["password"],
            "properties": { "password": { "type": "string", "title": "Password", "writeOnly": true, "minLength": 1, "maxLength": 80 } },
        },
    }]})
    .to_string();
    let routes = json!({ "formatVersion": 1, "owner": "kn-extra", "routes": [{
        "id": "extra.api",
        "base": "root",
        "tenant": true,
        "path": "/api/notify/extra",
        "methods": ["GET"],
        "target": { "service": "kn-notify" },
        "auth": "required",
    }]})
    .to_string();
    module_of(
        "kn-extra",
        version,
        &[
            ("package.json", &package_json("kn-extra", &["extra"])),
            ("platform/setting-definitions.json", &definitions),
            ("records/credential-types.json", &types),
            ("routes.json", &routes),
        ],
    )
    .unwrap()
}

/// A distribution module `id` outside core's index whose package differs at each `version`, as a
/// release's does: a setting definition and a credential type, which the package hash covers.
pub(crate) fn release(id: &str, version: &str) -> SeedModule {
    let definitions = json!({ "resource": "setting-definitions", "records": [{
        "key": format!("{id}.greeting"),
        "label": format!("Greeting {version}"),
        "description": "A test module's setting.",
        "category": id,
        "schema": { "type": "string", "maxLength": 40 },
        "default": "hello",
        "allowedScopes": ["platform"],
        "exposure": "platform",
    }]})
    .to_string();
    let object = json!({ "type": "object", "additionalProperties": false, "properties": {} });
    let types = json!({ "collection": "credential-types", "records": [{
        "key": format!("{id}-login"),
        "displayName": format!("Login {version}"),
        "description": "A test module's credential type.",
        "owner": format!("module:{id}"),
        "scopes": ["platform"],
        "propertiesSchema": object,
        "secretSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["password"],
            "properties": { "password": { "type": "string", "title": "Password", "writeOnly": true, "minLength": 1, "maxLength": 80 } },
        },
    }]})
    .to_string();
    module_of(
        id,
        version,
        &[
            ("package.json", &package_json(id, &[id])),
            ("platform/setting-definitions.json", &definitions),
            ("records/credential-types.json", &types),
        ],
    )
    .unwrap()
}

fn package_json(id: &str, namespaces: &[&str]) -> String {
    json!({ "formatVersion": 1, "id": id, "settingNamespaces": namespaces }).to_string()
}

/// Spec p1/04 Q5, p4/01 C22: each seeded package passes checks 9 and 7 against core's platform
/// resources, owns its namespace (core does not), and its definitions are owned by `module:<id>`
/// (kn-edge: `edge`; kn-identity: `identity`, spec p1/09a §9 item 2). kn-shell ships routes and no
/// settings (spec p1/11: its knobs are core's `ui.*`); so does kn-cli (kn-dev spec p5/19 C25).
#[test]
fn packages_pass_their_checks() {
    let registry = crate::wiring::registry().unwrap();
    let packages = seed::packages(&registry).unwrap();
    let ids: Vec<&str> = packages.iter().map(Package::key).collect();
    assert_eq!(ids, ["kn-cli", "kn-edge", "kn-identity", "kn-shell"]);
    // A module's tenant content must be the checked graph's: kn-notify's (the index's modules ship
    // none), against the registry of a set that holds it.
    let mut set = seed::modules().unwrap().to_vec();
    set.push(crate::testing::kn_notify());
    let with_notify = crate::wiring::registry_of(
        set.iter().map(|m| m.metadata().clone()).collect(),
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let notify = set.last().unwrap().metadata().clone();
    assert!(core_metadata::checks::platform_package_problems(&with_notify, &notify).is_empty());
    let mut altered = notify;
    altered.hash.push('a');
    assert!(
        core_metadata::checks::platform_package_problems(&with_notify, &altered)
            .iter()
            .any(|problem| problem.contains("checked compiled registry package"))
    );
    // kn-cli (kn-dev spec p5/19 C25) and kn-shell ship routes and no settings.
    for package in packages.iter().filter(|p| matches!(p.key(), "kn-cli" | "kn-shell")) {
        assert!(package.manifest.setting_namespaces.is_empty(), "{}", package.key());
        assert!(
            core_settings::definitions::of_package(package).is_empty(),
            "{}",
            package.key()
        );
    }
    // kn-edge also owns `native` (kn-dev spec p8/03 R2: the native apps' redirect schemes).
    for (package, namespaces) in packages[1..].iter().zip([&["edge", "native"][..], &["identity"][..]]) {
        assert_eq!(package.manifest.setting_namespaces, namespaces);
        let definitions = core_settings::definitions::of_package(package);
        assert!(!definitions.is_empty());
        let owner = format!("module:{}", package.key());
        assert!(definitions.iter().all(|d| {
            d.owner == owner
                && namespaces
                    .iter()
                    .any(|namespace| d.key.starts_with(&format!("{namespace}.")))
        }));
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
        let stored = platform::find(&mut tx, &module.id, module.version(), true)
            .await
            .unwrap()
            .unwrap();
        assert!(stored.same_files(&module.files), "{}", module.id);
        assert_eq!(stored.url, None);
        assert_eq!(
            stored.manifest.as_ref().and_then(|m| m["id"].as_str()),
            Some(module.id.as_str())
        );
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
    seed(&db, &seed::index(), seed::modules().unwrap(), &mut items)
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
    let problems = seed(&db, &["kn-shell"], &[changed], &mut Vec::new()).await.unwrap_err();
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
    seed(&db, &seed::index(), &kept, &mut items).await.unwrap();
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
    seed(&db, &seed::index(), modules, &mut items).await.unwrap();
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

/// Kn-dev spec p4/07 C27: a seeder withdraws only distribution versions of its own module ids.
/// Core's step leaves another seeder's module alone, and that seeder's next version withdraws its
/// older one (kn-notify's `2.0.0` withdraws the `1.0.0` an earlier core seeded), leaving core's.
/// [`check_versions`] (another service's `module registry seed`) waits for the seeder's version.
#[sqlx::test(migrations = false)]
async fn a_seeder_withdraws_only_its_own_ids(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let (one, two) = (extra("1.0.0"), extra("2.0.0"));
    let waits = check_versions(&db, std::slice::from_ref(&one), "kn-extra migrate")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        waits.starts_with("module registry behind: run `kn-extra migrate`"),
        "{waits}"
    );
    let mut items = Vec::new();
    seed(&db, &["kn-extra"], std::slice::from_ref(&one), &mut items)
        .await
        .unwrap();
    assert!(
        items
            .iter()
            .any(|i| i.natural_key == "kn-extra@1.0.0" && i.action == Action::Create)
    );
    check_versions(&db, std::slice::from_ref(&one), "kn-extra migrate")
        .await
        .unwrap();
    let row = |version: &str, withdrawn: bool| {
        (
            "kn-extra".to_owned(),
            version.to_owned(),
            withdrawn,
            "distribution".to_owned(),
        )
    };

    // Core's seeder: its index only.
    let mut items = Vec::new();
    seed(&db, &seed::index(), seed::modules().unwrap(), &mut items)
        .await
        .unwrap();
    assert!(
        items.iter().all(|i| !i.natural_key.starts_with("kn-extra")),
        "{items:?}"
    );
    assert!(rows(&db).await.contains(&row("1.0.0", false)));

    // The module's own seeder, at its next version.
    let mut items = Vec::new();
    seed(&db, &["kn-extra"], std::slice::from_ref(&two), &mut items)
        .await
        .unwrap();
    let rows = rows(&db).await;
    assert!(rows.contains(&row("1.0.0", true)), "{rows:?}");
    assert!(rows.contains(&row("2.0.0", false)), "{rows:?}");
    for module in seed::modules().unwrap() {
        assert!(
            rows.contains(&(
                module.id.clone(),
                module.version().to_owned(),
                false,
                "distribution".to_owned()
            )),
            "{}",
            module.id
        );
    }
    check_versions(&db, &[one, two], "kn-extra migrate").await.unwrap();
}

/// Kn-dev spec p4/07 C27: [`register`] refuses a module outside core's index that ships route
/// policies (one platform set, which core's migrate writes), and writes nothing.
#[sqlx::test(migrations = false)]
async fn an_outside_module_ships_no_route_policies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let module = module_of(
        "kn-extra",
        "1.0.0",
        &[
            ("package.json", &package_json("kn-extra", &[])),
            ("route-policies.cedar", "// none\n"),
        ],
    )
    .unwrap();
    let before = rows(&db).await;
    let problems = register(&db, &module, &mut Vec::new()).await.unwrap_err();
    assert_eq!(
        problems,
        ["module kn-extra: a module outside core's index ships no route-policies.cedar"]
    );
    assert_eq!(rows(&db).await, before);
}

/// Kn-dev spec p4/07 C16: a native address whose module has no distribution version, or whose
/// version declares no native capability, is warned; one with a native capability is not.
#[test]
fn an_address_without_a_native_capability_is_warned() {
    let read = vec![
        ("acc-none".to_owned(), None),
        (
            "kn-edge".to_owned(),
            Some(json!({"id": "kn-edge", "jobs": [{"key": "x", "runtime": "http"}]})),
        ),
        (
            "kn-notify".to_owned(),
            Some(json!({"jobs": [{"key": "email-log.retention", "runtime": "native"}]})),
        ),
    ];
    assert_eq!(undeclared(&read), ["acc-none", "kn-edge"]);
}

/// The distribution read against `url`, which never answers: it returns its refusal within the
/// deadline (C28, D7: the fallback to core's index must not hold startup).
fn read_gives_up_within_the_deadline(url: &str) {
    let database = kn_config::DatabaseBootstrap::from_vars([("DATABASE_URL", url)])
        .unwrap()
        .database;
    let options = kn_db::DbOptions {
        acquire_timeout: std::time::Duration::from_millis(500),
        ..kn_db::DbOptions::default()
    };
    let deadline = options.acquire_timeout;
    let started = std::time::Instant::now();
    let read = read_distribution_within(&database, options);
    let took = started.elapsed();
    assert!(read.is_err(), "an unreachable database gives no modules");
    assert!(took < deadline * 4, "the read returned after {took:?}");
}

#[test]
fn a_refused_database_read_returns_within_its_deadline() {
    read_gives_up_within_the_deadline("postgres://kn@127.0.0.1:9/kn");
}

#[test]
fn an_unroutable_database_read_returns_within_its_deadline() {
    read_gives_up_within_the_deadline("postgres://kn@10.255.255.1:5432/kn");
}

/// The platform `edge_route` rows of owner `module:<module_id>`: (route id, version of the table).
async fn platform_rows(db: &Db, module_id: &str) -> (Vec<String>, i64) {
    let mut tx = db.begin_platform_read("test: edge routes").await.unwrap();
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT route_id FROM edge_route WHERE owner = $1 ORDER BY route_id COLLATE \"C\"")
            .bind(kn_routes::module::owner(module_id))
            .fetch_all(tx.conn())
            .await
            .unwrap();
    let version: Option<i64> = sqlx::query_scalar("SELECT version FROM edge_route_version")
        .fetch_optional(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (ids, version.unwrap_or(0))
}

/// Kn-dev spec p5/17 C20 (named `core_modules::seed::tests::…` in the spec's test map; the
/// register lives here): registering a native platform version writes its derived routes as
/// platform rows of owner `module:<id>`, with the table's version, in the version's commit; a
/// rerun writes nothing; a withdrawal of the module deletes them in its transaction.
#[sqlx::test(migrations = false)]
async fn register_writes_and_withdraw_deletes_platform_edge_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let module = crate::testing::platform_module();
    let id = module.id.clone();
    let (none, before) = platform_rows(&db, &id).await;
    assert!(none.is_empty());
    let mut items = Vec::new();
    seed(&db, &[id.as_str()], std::slice::from_ref(&module), &mut items)
        .await
        .unwrap();
    let (ids, after) = platform_rows(&db, &id).await;
    assert_eq!(ids, [format!("module.{id}.notes"), format!("module.{id}.reports")]);
    assert_eq!(after, before + 1);
    assert!(
        items
            .iter()
            .any(|i| i.resource.as_deref() == Some(crate::edge::ROUTES_RESOURCE) && i.action == Action::Create),
        "{items:?}"
    );
    // The stored rows are the derived routes, as the edge validates the whole table.
    let mut tx = db.begin_platform_read("test: edge routes").await.unwrap();
    let stored: Vec<serde_json::Value> = sqlx::query_scalar("SELECT route FROM edge_route WHERE owner = $1")
        .bind(kn_routes::module::owner(&id))
        .fetch_all(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for route in &stored {
        assert_eq!(route["target"], json!({"service": "kn-core"}), "{route}");
        assert_eq!(route["auth"], json!("required"), "{route}");
    }
    // A rerun writes nothing.
    let mut again = Vec::new();
    seed(&db, &[id.as_str()], std::slice::from_ref(&module), &mut again)
        .await
        .unwrap();
    assert_eq!(platform_rows(&db, &id).await, (ids.clone(), after));
    // The seeder no longer seeds it: the version is withdrawn and its rows go in that commit.
    let mut withdrawn = Vec::new();
    seed(&db, &[id.as_str()], &[], &mut withdrawn).await.unwrap();
    let (gone, last) = platform_rows(&db, &id).await;
    assert!(gone.is_empty(), "{gone:?}");
    assert_eq!(last, after + 1);
    let mut tx = db.begin_platform_read("test: registry").await.unwrap();
    let live: i64 = sqlx::query_scalar("SELECT count(*) FROM module_version WHERE module_id = $1 AND NOT withdrawn")
        .bind(&id)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(live, 0);
}
