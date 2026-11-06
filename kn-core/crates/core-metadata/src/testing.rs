//! Test support: a package with test collections over the core package.

#![allow(clippy::unwrap_used)]

use core_model::package::{CORE_FILES, CORE_VERSION};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{Collection, Package, PlatformResource, SystemCollectionRegistry};

/// `widgets`: one field per rule the validator knows.
pub(crate) const WIDGETS: &str = r#"{
  "name": "widgets", "displayName": "Widgets", "table": "widget",
  "fields": [
    {"name": "name", "type": "STRING", "required": true},
    {"name": "size", "type": "INTEGER", "validation": {"minValue": 0, "maxValue": 10}},
    {"name": "ratio", "type": "DOUBLE", "validation": {"maxValue": 1.0E7}},
    {"name": "colour", "type": "STRING", "enum": ["RED", "BLUE"]},
    {"name": "code", "type": "STRING", "unique": true,
     "validation": {"minLength": 2, "maxLength": 5, "pattern": "[a-z]+"}},
    {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
    {"name": "elsewhere", "type": "LOOKUP", "reference": {"collection": "users"}}
  ]
}"#;

/// The core package's files without its platform files: these tests declare their own platform
/// resources; kn-core declares core's (spec p1/04).
pub(crate) fn core_files() -> Vec<(&'static str, &'static str)> {
    CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect()
}

/// The core package plus `extra` files.
pub(crate) fn package_with(extra: &[(&str, &str)]) -> Package {
    let mut files: Vec<(&str, &str)> = core_files();
    files.extend_from_slice(extra);
    Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap()
}

/// A registry of the core package plus `extra` files and `platform` resources.
pub(crate) fn registry_with(extra: &[(&str, &str)], platform: Vec<PlatformResource>) -> SystemCollectionRegistry {
    SystemCollectionRegistry::build(package_with(extra), platform, &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap()
}

/// `widgets`, with `elsewhere` pointing at a collection the fake lookups do not know.
pub(crate) fn widgets() -> Collection {
    let registry = registry_with(&[("collections/widgets.json", WIDGETS)], Vec::new());
    let mut widgets = registry.get("widgets").unwrap().clone();
    for field in &mut widgets.fields {
        if field.spec.name == "elsewhere"
            && let Some(reference) = field.spec.reference.as_mut()
        {
            reference.collection = Some("nowhere".into());
        }
    }
    widgets
}

// ---- Database fixtures -------------------------------------------------------------------

use std::sync::Arc;

use core_outbox::Emitter;
use kn_db::migrate::Migrations;
use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions, PlatformTx, SchemaName, TenantId, TenantScope, TenantTx};
use kn_outbox::Outbox;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::hooks::Hooks;
use crate::loader::Loader;
use crate::pipeline::Pipeline;
use crate::store::Tx;

/// `tools` (config kind): one field per write rule the pipeline knows.
pub(crate) const TOOLS: &str = r#"{
  "name": "tools", "displayName": "Tools", "table": "tool", "immutableFields": ["code"],
  "fields": [
    {"name": "name", "type": "STRING", "required": true, "unique": true},
    {"name": "code", "type": "STRING"},
    {"name": "serial", "type": "STRING", "immutable": true},
    {"name": "secret", "type": "STRING", "serverOnly": true},
    {"name": "stamp", "type": "STRING", "systemMaintained": true},
    {"name": "size", "type": "INTEGER", "default": 3}
  ]
}"#;

/// `gadgets` (data kind).
pub(crate) const GADGETS: &str = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget", "kind": "data", "fields": [{"name": "name", "type": "STRING"}]}"#;

/// `entries` (log kind).
pub(crate) const ENTRIES: &str = r#"{"name": "entries", "displayName": "Entries", "table": "entry", "kind": "log", "fields": [{"name": "name", "type": "STRING"}]}"#;

/// The tables of the test collections, with spec p1/02's conventions.
pub(crate) const TEST_TABLES: &str = include_str!("../tests/fixtures/test_tables.sql");

/// The test package files: `tools`, `gadgets`, `entries`.
pub(crate) const TEST_FILES: &[(&str, &str)] = &[
    ("collections/tools.json", TOOLS),
    ("collections/gadgets.json", GADGETS),
    ("collections/entries.json", ENTRIES),
];

/// kn-core's migrations, which create every table this crate writes.
pub(crate) fn migrations() -> Migrations {
    Migrations::new("core", sqlx::migrate!("../kn-core/migrations"))
}

/// A `sqlx::test` database with the role contract, kn-core's schema and the test tables.
pub(crate) async fn database(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let tdb = TestDatabase::provision(pool, connect).await;
    if let Err(e) = kn_db::migrate::run(&tdb.database(), &[migrations()], &[], &DbOptions::default()).await {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    tdb.run_as_platform(TEST_TABLES).await;
    tdb
}

/// A new `ACTIVE` tenant row (as slice p1/06 would provision it, without the package).
pub(crate) async fn tenant(tdb: &TestDatabase, slug: &str) -> TenantId {
    tenant_with_status(tdb, slug, "ACTIVE").await
}

/// A new tenant row with `status`.
pub(crate) async fn tenant_with_status(tdb: &TestDatabase, slug: &str, status: &str) -> TenantId {
    let id = TenantId::generate();
    let schema = format!("t_{}", slug.replace('-', "_"));
    let db = tdb.db();
    let mut tx = db.begin_platform("test: seed declared tenant").await.unwrap();
    tx.security_metadata_exclusive(id).await.unwrap();
    sqlx::query("INSERT INTO tenant (id,slug,data_schema,name,edition,status,updated_at) VALUES($1,$2,$3,$4,'PROFESSIONAL',$5,now())")
        .bind(id.as_uuid()).bind(slug).bind(schema).bind(format!("Tenant {slug}")).bind(status)
        .execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    id
}

/// The scope of `tenant` as a request would bind it.
pub(crate) fn scope(tenant: TenantId) -> TenantScope {
    TenantScope::new(
        tenant,
        SchemaName::parse(&format!("t_{}", tenant.as_uuid().simple())).unwrap(),
    )
}

/// An emitter on `db`'s outbox.
pub(crate) async fn emitter(db: &Db) -> Emitter {
    Emitter::new(Outbox::connect(db).await.unwrap(), || None)
}

/// The core package plus the test collections, with their tables.
pub(crate) fn test_registry() -> Arc<SystemCollectionRegistry> {
    Arc::new(registry_with(TEST_FILES, Vec::new()))
}

/// Installs `registry`'s package into `tenant` and commits.
pub(crate) async fn install(
    db: &Db,
    registry: Arc<SystemCollectionRegistry>,
    tenant: TenantId,
) -> Vec<crate::loader::Item> {
    let loader = Loader::new(registry, emitter(db).await);
    let mut tx: PlatformTx<'_> = db.begin_platform("package-install").await.unwrap();
    let mut items = Vec::new();
    let pending = loader.install(&mut tx, tenant, &mut items).await.unwrap();
    Emitter::outbox(&emitter(db).await)
        .commit_platform(tx, pending)
        .await
        .unwrap();
    items
}

/// A tenant transaction of `tenant`.
pub(crate) async fn begin(db: &Db, tenant: TenantId) -> TenantTx<'_> {
    db.begin_tenant(&scope(tenant)).await.unwrap()
}

/// The outbox rows (subject, envelope), tenant and platform, oldest first.
pub(crate) async fn events(tdb: &TestDatabase) -> Vec<(String, Value)> {
    let mut admin = tdb.admin().await;
    let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT kind, payload FROM (SELECT kind, payload, created_at, seq FROM outbox \
         UNION ALL SELECT kind, payload, created_at, seq FROM platform_outbox) e ORDER BY created_at, seq",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(subject, body)| (subject, serde_json::from_slice(&body).unwrap()))
        .collect()
}

/// `count(*)` of `sql` as the superuser.
pub(crate) async fn count(tdb: &TestDatabase, sql: &str) -> i64 {
    let mut admin = tdb.admin().await;
    sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
        .build_query_scalar()
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The core package with `files` added or, at the same path, replaced, plus `platform`.
/// A replaced `records/profiles.json` keeps only the grants of the profiles it still has.
pub(crate) fn registry_of(files: &[(&str, &str)], platform: Vec<PlatformResource>) -> Arc<SystemCollectionRegistry> {
    let grants = files
        .iter()
        .find(|(path, _)| *path == "records/profiles.json")
        .map(|(_, profiles)| grants_of(profiles));
    let mut all: Vec<(&str, &str)> = core_files()
        .into_iter()
        .filter(|(path, _)| !files.iter().any(|(p, _)| p == path))
        .filter(|(path, _)| grants.is_none() || *path != GRANTS)
        .collect();
    all.extend_from_slice(files);
    if let Some(grants) = &grants {
        all.push((GRANTS, grants.as_str()));
    }
    let package = Package::parse(&all, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    Arc::new(SystemCollectionRegistry::build(package, platform, &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap())
}

const GRANTS: &str = "records/profile-system-permissions.json";

/// The core grants of the profiles `profiles` (a `records/profiles.json`) names.
fn grants_of(profiles: &str) -> String {
    let profiles: Value = serde_json::from_str(profiles).unwrap();
    let names: Vec<&Value> = profiles["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["name"])
        .collect();
    let (_, text) = CORE_FILES.iter().find(|(p, _)| *p == GRANTS).unwrap();
    let mut file: Value = serde_json::from_str(text).unwrap();
    file["records"]
        .as_array_mut()
        .unwrap()
        .retain(|r| names.contains(&&r["profileId"]));
    file.to_string()
}

/// The core `records/profiles.json` with `edit` applied to its records.
pub(crate) fn profiles_with(edit: impl FnOnce(&mut Vec<Value>)) -> String {
    let (_, text) = CORE_FILES.iter().find(|(p, _)| *p == "records/profiles.json").unwrap();
    let mut file: Value = serde_json::from_str(text).unwrap();
    edit(file["records"].as_array_mut().unwrap());
    file.to_string()
}

/// `test-tiers`: a platform resource on the platform table `test_tier`.
pub(crate) fn test_tiers() -> PlatformResource {
    let field = |name: &str, type_key: &str| core_model::FieldSpec::new(name, type_key);
    PlatformResource {
        name: "test-tiers".into(),
        table: "test_tier".into(),
        natural_key: vec!["code".into()],
        fields: vec![
            field("code", "STRING"),
            field("label", "STRING"),
            field("rank", "INTEGER"),
        ],
        check: None,
        owner_field: None,
        lookups: Vec::new(),
    }
}

/// `test-tier-values`: rows naming a `test-tiers` row by code (spec p2/06: a lookup).
pub(crate) fn test_tier_values() -> PlatformResource {
    let field = |name: &str, type_key: &str| core_model::FieldSpec::new(name, type_key);
    PlatformResource {
        name: "test-tier-values".into(),
        table: "test_tier_value".into(),
        natural_key: vec!["tier".into(), "name".into()],
        fields: vec![
            core_model::FieldSpec {
                column: Some("test_tier_id".to_owned()),
                reference: Some(core_model::ReferenceSpec::to_collection("test-tiers")),
                ..core_model::FieldSpec::new("tierId", "LOOKUP")
            },
            field("name", "STRING"),
            field("amount", "INTEGER"),
        ],
        check: None,
        owner_field: None,
        lookups: vec![core_model::PlatformLookup {
            field: "tier".into(),
            id_field: "tierId".into(),
            target: "test-tiers".into(),
        }],
    }
}

/// A seed file (`"apply": "seed"`) of `resource` with `records`.
pub(crate) fn seed_file(resource: &str, records: Value) -> String {
    serde_json::json!({"resource": resource, "apply": "seed", "records": records}).to_string()
}

/// A `platform/test-tiers.json` with `(code, label)` rows.
pub(crate) fn tiers_file(rows: &[(&str, &str)]) -> String {
    let records: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(i, (code, label))| serde_json::json!({"code": code, "label": label, "rank": i}))
        .collect();
    serde_json::json!({"resource": "test-tiers", "records": records}).to_string()
}

/// A migrated database with one tenant that has the test package installed, and a pipeline.
pub(crate) struct Fixture {
    pub(crate) tdb: TestDatabase,
    pub(crate) registry: Arc<SystemCollectionRegistry>,
    pub(crate) tenant: TenantId,
    pub(crate) pipeline: Pipeline,
}

impl Fixture {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with_hooks(
            pool,
            connect,
            crate::guards::SystemDefinitionGuard::bind(Hooks::builder()),
        )
        .await
    }

    pub(crate) async fn with_hooks(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        hooks: crate::hooks::HooksBuilder,
    ) -> Self {
        Self::with(pool, connect, test_registry(), |_| hooks).await
    }

    /// A fixture of `registry` with the hooks `hooks` binds for it.
    pub(crate) async fn with(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        registry: Arc<SystemCollectionRegistry>,
        hooks: impl FnOnce(&SystemCollectionRegistry) -> crate::hooks::HooksBuilder,
    ) -> Self {
        let tdb = database(pool, connect).await;
        let hooks = hooks(&registry);
        let tenant = tenant(&tdb, "acme").await;
        install(&tdb.db(), registry.clone(), tenant).await;
        let hooks = hooks.build(&|name| crate::hooks::is_bindable(&registry, name)).unwrap();
        let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter(&tdb.db()).await);
        // The install's own versions and events are not what the tests count.
        let mut admin = tdb.admin().await;
        sqlx::raw_sql("DELETE FROM outbox; DELETE FROM platform_outbox; DELETE FROM record_version")
            .execute(&mut admin)
            .await
            .unwrap();
        Self {
            tdb,
            registry,
            tenant,
            pipeline,
        }
    }

    pub(crate) fn collection(&self, name: &str) -> &Collection {
        self.registry.get(name).unwrap()
    }

    /// A user of the fixture's tenant.
    pub(crate) fn user(&self) -> crate::Actor {
        crate::Actor::User {
            tenant_id: self.tenant,
            user_id: uuid::Uuid::now_v7(),
        }
    }

    /// Commits `tx` with the write's events, or rolls it back on an error.
    pub(crate) async fn finish(
        &self,
        tx: TenantTx<'_>,
        result: Result<crate::Written, crate::WriteError>,
    ) -> Result<crate::Written, crate::WriteError> {
        match result {
            Ok(mut written) => {
                let pending = std::mem::take(&mut written.pending);
                self.pipeline.emitter().outbox().commit(tx, pending).await.unwrap();
                Ok(written)
            }
            Err(error) => {
                tx.rollback().await.unwrap();
                Err(error)
            }
        }
    }

    /// Creates a `collection` record as `actor`, committed.
    pub(crate) async fn create(
        &self,
        actor: &crate::Actor,
        collection: &str,
        value: Value,
    ) -> Result<crate::Written, crate::WriteError> {
        let db = self.tdb.db();
        let mut tx = begin(&db, self.tenant).await;
        let request = crate::Request {
            actor,
            correlation_id: Some("req-1"),
            client: None,
        };
        let result = self
            .pipeline
            .create(
                &mut Tx::Tenant(&mut tx),
                &request,
                self.collection(collection),
                body(value),
            )
            .await;
        self.finish(tx, result).await
    }

    /// Updates a `collection` record as `actor`, committed.
    pub(crate) async fn update(
        &self,
        actor: &crate::Actor,
        collection: &str,
        id: uuid::Uuid,
        value: Value,
    ) -> Result<crate::Written, crate::WriteError> {
        let db = self.tdb.db();
        let mut tx = begin(&db, self.tenant).await;
        let request = crate::Request {
            actor,
            correlation_id: Some("req-2"),
            client: None,
        };
        let result = self
            .pipeline
            .update(
                &mut Tx::Tenant(&mut tx),
                &request,
                self.collection(collection),
                id,
                body(value),
            )
            .await;
        self.finish(tx, result).await
    }

    /// Deletes a `collection` record as `actor`, committed.
    pub(crate) async fn delete(
        &self,
        actor: &crate::Actor,
        collection: &str,
        id: uuid::Uuid,
        confirmed: bool,
    ) -> Result<crate::Written, crate::WriteError> {
        let db = self.tdb.db();
        let mut tx = begin(&db, self.tenant).await;
        let request = crate::Request {
            actor,
            correlation_id: Some("req-3"),
            client: None,
        };
        let result = self
            .pipeline
            .delete(
                &mut Tx::Tenant(&mut tx),
                &request,
                self.collection(collection),
                id,
                confirmed,
            )
            .await;
        self.finish(tx, result).await
    }
}

/// A JSON object as a record.
pub(crate) fn body(value: Value) -> crate::Record {
    value.as_object().cloned().unwrap()
}
