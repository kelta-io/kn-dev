//! Integration tests of slice p1/07 (spec p1/07 §6) on a migrated database: the definition
//! rules and their DDL in one transaction, the definition version, the user-collection registry,
//! `_define`, the schema endpoint and the `reconcile-collection-tables` step. The spec names
//! some of them `core_storage::it::…` and `core_metadata::define::it::…`; they live here because
//! only the core service has the migrations and the hooks wired together.

#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_metadata::collection_schema;
use core_metadata::define::{self, Defined};
use core_metadata::definitions::{COLUMN_NAME_CONFLICT, RESERVED_COLLECTION_NAME, SCHEMA_BUSY};
use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request, WriteError};
use core_model::SystemCollectionRegistry;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_outbox::Emitter;
use core_settings::TenantScopes;
use core_storage::UserCollections;
use core_storage::reconcile::{self, Report};
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_db::testing::{Convention, Exception, TestDatabase, check_catalog, history_exceptions};
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::config::ConfigChange;
use kn_nats::testing::{config_delivery, reloaded_delivery};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::Scopes;
use crate::tenancy::CoreSegments;
use crate::testing::{migrated_with, tenant_and_user};

const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);

/// `metadata.ddl.lock-timeout-ms` at 200 ms.
const SHORT_LOCK_TIMEOUT: &str = "DELETE FROM setting_platform_value WHERE key = 'metadata.ddl.lock-timeout-ms'; \
     INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
     VALUES (gen_random_uuid(), 'platform', 'metadata.ddl.lock-timeout-ms', '200', now())";

async fn emitter(db: &Db) -> Emitter {
    crate::testing::emitter_on(db).await
}

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        other => panic!("not an object: {other}"),
    }
}

fn id_of(record: &Record) -> Uuid {
    crate::testing::parse_any(record["id"].as_str().unwrap()).unwrap()
}

fn new_tenant(slug: &str) -> NewTenant {
    NewTenant {
        slug: slug.to_owned(),
        name: format!("Tenant {slug}"),
        edition: None,
        admin_email: format!("admin@{slug}.example.com"),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    }
}

/// (field, code) of a refused write.
fn fields(error: &WriteError) -> Vec<(String, String)> {
    match error {
        WriteError::Validation(errors) => errors
            .iter()
            .map(|e| (e.field.clone().unwrap_or_default(), e.code.clone().unwrap_or_default()))
            .collect(),
        other => panic!("not a validation error: {other:?}"),
    }
}

fn message(error: &WriteError) -> String {
    match error {
        WriteError::Validation(errors) => errors[0].message.clone(),
        other => panic!("not a validation error: {other:?}"),
    }
}

/// Provisions tenant `slug` and commits: its scope and first admin.
async fn provision(db: &Db, provisioner: &Provisioner, emitter: &Emitter, slug: &str) -> (TenantScope, Uuid) {
    let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
    let done = provisioner
        .provision(&mut tx, &PROVISIONING, None, new_tenant(slug))
        .await
        .unwrap();
    let id = TenantId::from_uuid(id_of(&done.tenant)).unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
    let scope = TenantRegistry::new(db.clone()).scope(id).await.unwrap().unwrap();
    (scope, done.admin_user_id)
}

/// Core's write path on `db`, as the fixture and its template use it.
async fn parts(db: &Db) -> (Arc<SystemCollectionRegistry>, Pipeline, Provisioner, Emitter) {
    let settings = crate::settings::over(db, &TenantRegistry::new(db.clone()));
    settings.load().await.unwrap();
    let registry = Arc::new(crate::wiring::registry().unwrap());
    let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(db)).unwrap();
    let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter(db).await);
    let loader = Loader::new(registry.clone(), emitter(db).await);
    let provisioner = Provisioner::new(pipeline.clone(), loader, settings, Arc::new(CoreSegments::new(None)));
    (registry, pipeline, provisioner, emitter(db).await)
}

/// The name of the template [`provision_acme`] builds.
const TEMPLATE: &str = "collections::it one tenant";

/// `acme` provisioned on `tdb`.
async fn provision_acme(tdb: &TestDatabase) {
    let db = tdb.db();
    let (_, _, provisioner, emitter) = parts(&db).await;
    provision(&db, &provisioner, &emitter, "acme").await;
}

/// One tenant, provisioned in the template, with core's hooks wired.
pub(super) struct Fixture {
    pub(super) tdb: TestDatabase,
    pub(super) db: Db,
    registry: Arc<SystemCollectionRegistry>,
    pipeline: Pipeline,
    provisioner: Provisioner,
    emitter: Emitter,
    pub(super) scope: TenantScope,
    admin: Uuid,
}

impl Fixture {
    pub(super) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, None).await
    }

    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, sql: Option<&str>) -> Self {
        let tdb = migrated_with(pool, connect, TEMPLATE, provision_acme).await;
        if let Some(sql) = sql {
            tdb.run_as_platform(sql).await;
        }
        let db = tdb.db();
        let (registry, pipeline, provisioner, emitter) = parts(&db).await;
        let (id, admin) = tenant_and_user(&tdb, "acme", "admin@acme.example.com").await;
        let scope = TenantRegistry::new(db.clone()).scope(id).await.unwrap().unwrap();
        Self {
            tdb,
            db,
            registry,
            pipeline,
            provisioner,
            emitter,
            scope,
            admin,
        }
    }

    /// Provisions tenant `slug`: its scope and first admin.
    pub(super) async fn tenant(&self, slug: &str) -> (TenantScope, Uuid) {
        provision(&self.db, &self.provisioner, &self.emitter, slug).await
    }

    /// The tenant admin, through the API.
    fn api(&self) -> Actor {
        Actor::User {
            tenant_id: self.scope.id(),
            user_id: self.admin,
            via: None,
            credential: Default::default(),
        }
    }

    /// Creates as `user`, a user of `scope` (the pipeline's `collection-permission` stage reads
    /// the user's permissions in `scope`).
    async fn create_in(
        &self,
        scope: &TenantScope,
        user: Uuid,
        kind: &str,
        mut body: Value,
    ) -> Result<Record, WriteError> {
        if kind == COLLECTIONS {
            crate::testing::add_id_prefix(&mut body);
        }
        let actor = Actor::User {
            tenant_id: scope.id(),
            user_id: user,
            via: None,
            credential: Default::default(),
        };
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let request = Request::testing(&actor, None, None);
        let collection = self.registry.get(kind).unwrap();
        match self
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, collection, record(body))
            .await
        {
            Ok(written) => {
                self.emitter.outbox().commit(tx, written.pending).await.unwrap();
                Ok(written.record)
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    async fn create(&self, kind: &str, body: Value) -> Result<Record, WriteError> {
        self.create_in(&self.scope, self.admin, kind, body).await
    }

    async fn update(&self, kind: &str, id: Uuid, body: Value) -> Result<Record, WriteError> {
        let actor = self.api();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let request = Request::testing(&actor, None, None);
        let collection = self.registry.get(kind).unwrap();
        match self
            .pipeline
            .update(&mut Tx::Tenant(&mut tx), &request, collection, id, record(body))
            .await
        {
            Ok(written) => {
                self.emitter.outbox().commit(tx, written.pending).await.unwrap();
                Ok(written.record)
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    async fn delete(&self, kind: &str, id: Uuid, confirmed: bool) -> Result<(), WriteError> {
        let actor = self.api();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let request = Request::testing(&actor, None, None);
        let collection = self.registry.get(kind).unwrap();
        match self
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collection, id, confirmed)
            .await
        {
            Ok(written) => {
                self.emitter.outbox().commit(tx, written.pending).await.unwrap();
                Ok(())
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    /// `_define` of `body`, committed on success.
    async fn define(&self, body: Value) -> Result<Defined, WriteError> {
        let actor = self.api();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let request = Request::testing(&actor, None, None);
        match define::define(&self.pipeline, &mut Tx::Tenant(&mut tx), &request, &body).await {
            Ok(mut defined) => {
                let pending = std::mem::take(&mut defined.pending);
                self.emitter.outbox().commit(tx, pending).await.unwrap();
                Ok(defined)
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    /// A user collection `name` with no fields of its own.
    pub(super) async fn collection(&self, name: &str) -> Uuid {
        id_of(
            &self
                .create(COLLECTIONS, json!({"name": name, "displayName": name}))
                .await
                .unwrap(),
        )
    }

    /// Field `name` of type `type_` on collection `collection`.
    async fn field(&self, collection: Uuid, name: &str, type_: &str) -> Result<Record, WriteError> {
        self.create(
            FIELDS,
            json!({"collectionId": collection.to_string(), "name": name, "fieldType": type_}),
        )
        .await
    }

    async fn reference(&self, collection: Uuid, name: &str, type_: &str, target: &str) -> Result<Record, WriteError> {
        self.create(
            FIELDS,
            json!({"collectionId": collection.to_string(), "name": name, "fieldType": type_, "referenceTarget": target}),
        )
        .await
    }

    fn schema(&self) -> String {
        self.scope.data_schema().as_str().to_owned()
    }

    /// (column, type) of user table `table` of `scope`, in column order.
    async fn columns_in(&self, scope: &TenantScope, table: &str) -> Vec<(String, String)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT column_name::text, data_type::text FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 ORDER BY ordinal_position",
        )
        .bind(scope.data_schema().as_str())
        .bind(table)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn columns(&self, table: &str) -> Vec<String> {
        self.columns_in(&self.scope, table)
            .await
            .into_iter()
            .map(|(c, _)| c)
            .collect()
    }

    async fn table_exists(&self, table: &str) -> bool {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT to_regclass(format('%I.%I', $1::text, $2::text)) IS NOT NULL")
            .bind(self.schema())
            .bind(table)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The definitions of `table`'s constraints, by name.
    async fn constraints(&self, table: &str) -> Vec<(String, String)> {
        self.constraints_in(&self.scope, table).await
    }

    /// The definitions of the constraints of `scope`'s user table `table`, by name.
    async fn constraints_in(&self, scope: &TenantScope, table: &str) -> Vec<(String, String)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT conname::text, pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = to_regclass(format('%I.%I', $1::text, $2::text)) ORDER BY conname",
        )
        .bind(scope.data_schema().as_str())
        .bind(table)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn indexes(&self, table: &str) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT indexname::text FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY 1")
            .bind(self.schema())
            .bind(table)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    /// The names of the table's exclusion constraints (`contype = 'x'`).
    async fn exclusions(&self, table: &str) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT c.conname::text FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             WHERE n.nspname = $1 AND t.relname = $2 AND c.contype = 'x' ORDER BY 1",
        )
        .bind(self.schema())
        .bind(table)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn version(&self, collection: Uuid) -> i32 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT current_version FROM collection WHERE id = $1")
            .bind(collection)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The field names of `collection`, in field order.
    async fn field_names(&self, collection: Uuid) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT name FROM field WHERE collection_id = $1 ORDER BY field_order, name")
            .bind(collection)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    async fn collection_count(&self, name: &str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM collection WHERE tenant_id = $1 AND name = $2")
            .bind(self.scope.id().as_uuid())
            .bind(name)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Inserts a record of user table `table` as the app role; `values` are (column, SQL type,
    /// text value).
    async fn insert(&self, table: &str, values: &[(&str, &str, &str)]) -> Uuid {
        let id = Uuid::now_v7();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let quoted = tx.user_table(table).unwrap().quoted();
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "INSERT INTO {quoted} (id, tenant_id, org_node_id, created_at, updated_at"
        ));
        for (column, _, _) in values {
            qb.push(format!(", \"{column}\""));
        }
        qb.push(") VALUES (");
        qb.push_bind(id);
        qb.push(", ");
        qb.push_bind(self.scope.id().as_uuid());
        // Kn-dev spec p9/03 R15: at the tenant's root, whose id is the tenant's.
        qb.push(", ");
        qb.push_bind(self.scope.id().as_uuid());
        qb.push(", now(), now()");
        for (_, sql_type, value) in values {
            qb.push(", ");
            qb.push_bind((*value).to_owned());
            qb.push(format!("::text::{sql_type}"));
        }
        qb.push(")");
        qb.build().execute(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        id
    }

    /// `migrate`'s reconcile over `scopes`: the report lines, and whether the step failed.
    async fn reconcile(&self, scopes: &[TenantScope]) -> (Vec<Value>, bool) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let out = move |line: &str| sink.lock().unwrap().push(serde_json::from_str::<Value>(line).unwrap());
        let result: Result<Report, _> =
            reconcile::run(&self.db, &self.registry, scopes, Duration::from_secs(5), &out).await;
        let lines = lines.lock().unwrap().clone();
        (lines, result.is_err())
    }

    /// Runs `sql` as `kn_platform`, the owner of every user table: what an operator's hand
    /// change would be.
    async fn by_hand(&self, sql: &str) {
        self.tdb.run_as_platform(sql).await;
    }
}

/// The item lines of a report, as (action, object).
fn items(lines: &[Value]) -> Vec<(String, String)> {
    lines
        .iter()
        .filter(|l| l["kind"] == "item")
        .map(|l| {
            (
                l["action"].as_str().unwrap().to_owned(),
                l["object"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

// --- Create, records, DDL in the write's transaction (R15, C1, C16, C19) ---
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated_with(pool, connect, TEMPLATE, provision_acme).await;
    tenant_and_user(&tdb, "acme", "admin@acme.example.com").await;
}

/// R15, C16: a new collection has its table and the four audit fields first; a new field is a
/// column at once, writable and readable in the next transaction.
#[sqlx::test(migrations = false)]
async fn create_collection_then_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let created = f
        .create(COLLECTIONS, json!({"name": "projects", "displayName": "Projects"}))
        .await
        .unwrap();
    assert_eq!(created["path"], json!("/api/projects"), "R3");
    assert_eq!(created["currentVersion"], json!(1), "C19");
    let id = id_of(&created);
    assert_eq!(
        f.field_names(id).await,
        ["createdAt", "createdBy", "updatedAt", "updatedBy"]
    );
    assert_eq!(
        f.columns("projects").await,
        [
            "id",
            "tenant_id",
            "created_at",
            "created_by",
            "updated_at",
            "updated_by",
            "erased_at",
            "org_node_id"
        ]
    );
    let title = f.field(id, "projectTitle", "string").await.unwrap();
    assert_eq!(title["fieldType"], json!("STRING"), "R12");
    assert_eq!(title["columnName"], json!("project_title"), "C6");
    assert_eq!(title["fieldOrder"], json!(4));
    assert!(f.columns("projects").await.contains(&"project_title".to_owned()));

    f.insert("projects", &[("project_title", "text", "Apollo")]).await;
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let quoted = tx.user_table("projects").unwrap().quoted();
    let titles: Vec<String> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT project_title FROM {quoted}"))
        .build_query_scalar()
        .fetch_all(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(titles, ["Apollo"]);
}

/// C1: a failed DDL statement rolls back the definition row with it.
#[sqlx::test(migrations = false)]
async fn failed_ddl_rolls_back_the_definition(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    // A column no field names: the field's ADD COLUMN fails.
    f.by_hand(&format!(
        "ALTER TABLE \"{}\".projects ADD COLUMN budget text",
        f.schema()
    ))
    .await;
    let error = f.field(id, "budget", "DOUBLE").await.unwrap_err();
    assert!(matches!(error, WriteError::Db(_)), "{error:?}");
    assert_eq!(f.field_names(id).await.len(), 4, "no field row");
    assert_eq!(f.version(id).await, 1);
}

/// C1: a definition write that fails after its DDL ran rolls the DDL back.
#[sqlx::test(migrations = false)]
async fn failed_definition_write_rolls_back_the_ddl(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let error = f
        .define(json!({"data": {"type": define::RESOURCE_TYPE, "attributes": {
            "idPrefix": crate::testing::test_prefix("projects"), "name": "projects",
            "fields": [
                {"name": "title", "type": "STRING"},
                // Only the write pipeline's generic checks see this: the table exists by then.
                {"name": "done", "type": "BOOLEAN", "required": "yes"},
            ],
        }}}))
        .await
        .unwrap_err();
    let pointers: Vec<String> = fields(&error).into_iter().map(|(p, _)| p).collect();
    assert_eq!(pointers, ["fields/1/required"], "{error:?}");
    assert!(!f.table_exists("projects").await, "the table rolled back");
    assert_eq!(f.collection_count("projects").await, 0);
}

/// C1, R20: the table is dropped in the delete's own transaction.
#[sqlx::test(migrations = false)]
async fn drop_table_in_delete_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    f.field(id, "title", "STRING").await.unwrap();

    let actor = f.api();
    let request = Request::testing(&actor, None, None);
    let collections = f.registry.get(COLLECTIONS).unwrap();
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    f.pipeline
        .delete(&mut Tx::Tenant(&mut tx), &request, collections, id, false)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(f.table_exists("projects").await, "a rolled-back delete keeps the table");
    assert_eq!(f.field_names(id).await.len(), 5);

    f.delete(COLLECTIONS, id, false).await.unwrap();
    assert!(!f.table_exists("projects").await);
    assert_eq!(f.field_names(id).await.len(), 0, "its field rows went with it");
}

/// Q10, C19: every definition write adds 1 to `currentVersion`, once per transaction; a create
/// with its audit fields (or `_define` with its fields) is version 1; a write that changes
/// nothing adds nothing.
#[sqlx::test(migrations = false)]
async fn version_increases_with_each_definition_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    assert_eq!(f.version(id).await, 1);
    let title = id_of(&f.field(id, "title", "STRING").await.unwrap());
    assert_eq!(f.version(id).await, 2);
    f.update(FIELDS, title, json!({"displayName": "Name"})).await.unwrap();
    assert_eq!(f.version(id).await, 3);
    f.update(COLLECTIONS, id, json!({"description": "All projects"}))
        .await
        .unwrap();
    assert_eq!(f.version(id).await, 4);
    f.update(COLLECTIONS, id, json!({"description": "All projects"}))
        .await
        .unwrap();
    assert_eq!(f.version(id).await, 4, "nothing changed");
    f.delete(FIELDS, title, false).await.unwrap();
    assert_eq!(f.version(id).await, 5);
    let refused = f
        .update(COLLECTIONS, id, json!({"currentVersion": 9}))
        .await
        .unwrap_err();
    assert_eq!(
        fields(&refused),
        [("currentVersion".to_owned(), "systemMaintained".to_owned())]
    );

    let defined = f
        .define(json!({"data": {"type": define::RESOURCE_TYPE, "attributes": {
            "idPrefix": crate::testing::test_prefix("tasks"), "name": "tasks",
            "displayField": "title",
            "fields": [{"name": "title", "type": "STRING"}, {"name": "done", "type": "BOOLEAN"}],
        }}}))
        .await
        .unwrap();
    assert_eq!(f.version(id_of(&defined.collection)).await, 1);
}

// --- Rules (C7, C9, C11–C13, C15–C18, C22, C23, R6) ---

/// C7, C9, R6, C15, C18, C22: the definition rules that need the database.
#[sqlx::test(migrations = false)]
async fn definition_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // R4, R6.
    let duplicate = f.create(COLLECTIONS, json!({"name": "projects"})).await;
    assert!(duplicate.is_ok());
    let error = f
        .create(COLLECTIONS, json!({"name": "projects", "idPrefix": "xpr"}))
        .await
        .unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), "unique".to_owned())]);
    let error = f.create(COLLECTIONS, json!({"name": "users"})).await.unwrap_err();
    assert_eq!(
        fields(&error),
        [("name".to_owned(), RESERVED_COLLECTION_NAME.to_owned())]
    );
    let id = id_of(&duplicate.unwrap());

    // C7.
    f.field(id, "first_name", "STRING").await.unwrap();
    let error = f.field(id, "firstName", "STRING").await.unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), COLUMN_NAME_CONFLICT.to_owned())]);
    let error = f.field(id, "created_at", "STRING").await.unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), COLUMN_NAME_CONFLICT.to_owned())]);
    let error = f.field(id, "first_name", "TEXT").await.unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), "unique".to_owned())]);

    // R9, R11.
    let error = f.field(id, "createdAt", "DATETIME").await.unwrap_err();
    assert_eq!(message(&error), "Field name 'createdAt' is reserved and cannot be used");
    let error = f.field(id, "price", "VECTOR").await.unwrap_err();
    assert_eq!(message(&error), "Invalid field type: 'VECTOR'");

    // C9.
    let title = id_of(&f.field(id, "title", "STRING").await.unwrap());
    let error = f.update(FIELDS, title, json!({"name": "heading"})).await.unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), "immutable".to_owned())]);
    assert_eq!(
        message(&error),
        "Field name cannot be changed after creation (it is 'title')"
    );
    let error = f.update(FIELDS, title, json!({"fieldType": "TEXT"})).await.unwrap_err();
    assert_eq!(fields(&error), [("fieldType".to_owned(), "immutable".to_owned())]);
    f.update(FIELDS, title, json!({"fieldType": "string", "name": "title"}))
        .await
        .unwrap();

    // R5, C10.
    let error = f.update(COLLECTIONS, id, json!({"name": "renamed"})).await.unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), "immutable".to_owned())]);

    // C15.
    let users = {
        let mut admin = f.tdb.admin().await;
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'users'")
            .bind(f.scope.id().as_uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let error = f.field(users, "nickname", "STRING").await.unwrap_err();
    assert!(matches!(error, WriteError::Forbidden(_)), "{error:?}");

    // C18.
    let error = f.reference(id, "ref", "LOOKUP", "nothing").await.unwrap_err();
    assert_eq!(
        message(&error),
        "Reference target 'nothing' is not an active collection"
    );
    let error = f.reference(id, "tenant", "LOOKUP", "tenants").await.unwrap_err();
    assert_eq!(
        fields(&error),
        [("referenceTarget".to_owned(), "VALIDATION_FAILED".to_owned())]
    );
    let error = f
        .create(
            FIELDS,
            json!({"collectionId": id.to_string(), "name": "x", "fieldType": "LOOKUP"}),
        )
        .await;
    assert_eq!(
        message(&error.unwrap_err()),
        "A reference field needs referenceTarget or referenceCollectionId"
    );

    // C22.
    let other = f.collection("others").await;
    let foreign = id_of(&f.field(other, "label", "STRING").await.unwrap());
    let error = f
        .update(COLLECTIONS, id, json!({"displayFieldId": foreign.to_string()}))
        .await
        .unwrap_err();
    assert_eq!(
        fields(&error),
        [("displayFieldId".to_owned(), "VALIDATION_FAILED".to_owned())]
    );
    f.update(COLLECTIONS, id, json!({"displayFieldId": title.to_string()}))
        .await
        .unwrap();
}

/// R18, C17: a reference target by name or by id fills the other; the derived attributes
/// follow the type and refuse another value.
#[sqlx::test(migrations = false)]
async fn reference_attributes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let projects = f.collection("projects").await;
    let tasks = f.collection("tasks").await;
    let by_name = f.reference(tasks, "project", "reference", "projects").await.unwrap();
    assert_eq!(by_name["fieldType"], json!("MASTER_DETAIL"));
    assert_eq!(by_name["referenceCollectionId"], json!(projects.to_string()));
    assert_eq!(by_name["relationshipType"], json!("MASTER_DETAIL"));
    assert_eq!(by_name["cascadeDelete"], json!(true));
    assert_eq!(by_name["indexed"], json!(true));
    let by_id = f
        .create(
            FIELDS,
            json!({"collectionId": tasks.to_string(), "name": "related", "fieldType": "LOOKUP",
                   "referenceCollectionId": projects.to_string()}),
        )
        .await
        .unwrap();
    assert_eq!(by_id["referenceTarget"], json!("projects"));
    assert_eq!(by_id["cascadeDelete"], json!(false));
    let error = f
        .create(
            FIELDS,
            json!({"collectionId": tasks.to_string(), "name": "other", "fieldType": "LOOKUP",
                   "referenceTarget": "projects", "cascadeDelete": true}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        fields(&error),
        [("cascadeDelete".to_owned(), "systemMaintained".to_owned())]
    );
    let plain = f.field(tasks, "notes", "TEXT").await.unwrap();
    assert_eq!(plain["relationshipType"], Value::Null);
    assert_eq!(plain["indexed"], json!(false));

    let constraints = f.constraints("tasks").await;
    let definition = |name: &str| {
        constraints
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d.clone())
            .unwrap_or_else(|| panic!("{name} missing from {constraints:?}"))
    };
    assert_eq!(
        definition("fk_tasks_project"),
        format!(
            "FOREIGN KEY (tenant_id, project) REFERENCES {}.projects(tenant_id, id) ON DELETE CASCADE",
            f.schema()
        ),
        "R17"
    );
    assert_eq!(
        definition("fk_tasks_related"),
        format!(
            "FOREIGN KEY (tenant_id, related) REFERENCES {}.projects(tenant_id, id) ON DELETE SET NULL (related)",
            f.schema()
        ),
        "R16"
    );
    let indexes = f.indexes("tasks").await;
    assert!(indexes.contains(&"ix_tasks_project".to_owned()), "{indexes:?}");
    assert!(indexes.contains(&"ix_tasks_related".to_owned()), "{indexes:?}");
}

/// Q8: a reference to a system collection is a composite key to its `public` table; a table
/// without `UNIQUE (tenant_id, id)` cannot be a target.
#[sqlx::test(migrations = false)]
async fn reference_to_a_system_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    f.reference(id, "owner", "LOOKUP", "users").await.unwrap();
    let constraints = f.constraints("projects").await;
    assert!(
        constraints.iter().any(|(name, def)| name == "fk_projects_owner"
            && def
                == "FOREIGN KEY (tenant_id, owner) REFERENCES platform_user(tenant_id, id) ON DELETE SET NULL (owner)"),
        "{constraints:?}"
    );
    // The audit lookups have no key (spec 03).
    assert!(
        !constraints.iter().any(|(name, _)| name.contains("created_by")),
        "{constraints:?}"
    );

    let mut admin = f.tdb.admin().await;
    let key: String = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint WHERE conrelid = 'public.profile'::regclass AND contype = 'u' \
         AND pg_get_constraintdef(oid) = 'UNIQUE (tenant_id, id)'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    f.by_hand(&format!("ALTER TABLE profile DROP CONSTRAINT {key} CASCADE"))
        .await;
    let error = f.reference(id, "profile", "LOOKUP", "profiles").await.unwrap_err();
    assert_eq!(
        fields(&error),
        [("referenceTarget".to_owned(), "VALIDATION_FAILED".to_owned())]
    );
    assert_eq!(message(&error), "Collection 'profiles' cannot be a reference target");
    assert!(!f.columns("projects").await.contains(&"profile".to_owned()));
}

/// C11, C12, C13: deleting values or records needs confirmation; a referenced collection
/// cannot be deleted (spec p2/08 G2: `409 IN_USE`, confirmed or not).
#[sqlx::test(migrations = false)]
async fn deletes_that_destroy_data(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let projects = f.collection("projects").await;
    let title = id_of(&f.field(projects, "title", "STRING").await.unwrap());
    let empty = id_of(&f.field(projects, "notes", "TEXT").await.unwrap());
    f.insert("projects", &[("title", "text", "Apollo")]).await;

    // C11.
    f.delete(FIELDS, empty, false).await.unwrap();
    assert!(
        !f.columns("projects").await.contains(&"notes".to_owned()),
        "an empty field drops its column"
    );
    match f.delete(FIELDS, title, false).await.unwrap_err() {
        WriteError::ConfirmationRequired { meta, .. } => assert_eq!(meta["records"], json!(1)),
        other => panic!("{other:?}"),
    }
    assert!(f.columns("projects").await.contains(&"title".to_owned()));

    // C13.
    let tasks = f.collection("tasks").await;
    f.reference(tasks, "project", "LOOKUP", "projects").await.unwrap();
    match f.delete(COLLECTIONS, projects, true).await.unwrap_err() {
        WriteError::Conflict { code, detail, meta } => {
            assert_eq!(code, core_metadata::guards::references::IN_USE);
            assert_eq!(
                detail,
                "collections 'projects' is used by fields 'tasks.project'; change or delete them first"
            );
            assert_eq!(
                meta["dependants"],
                json!([{"type": "fields", "key": "tasks.project", "path": "/referenceCollectionId"}])
            );
            assert_eq!(meta["dependantCount"], json!(1));
        }
        other => panic!("{other:?}"),
    }
    let mut admin = f.tdb.admin().await;
    let project_field: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'project'")
        .bind(tasks)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    f.delete(FIELDS, project_field, false).await.unwrap();

    // C12.
    match f.delete(COLLECTIONS, projects, false).await.unwrap_err() {
        WriteError::ConfirmationRequired { meta, .. } => assert_eq!(meta["records"], json!(1)),
        other => panic!("{other:?}"),
    }
    assert!(f.table_exists("projects").await);
    f.delete(FIELDS, title, true).await.unwrap();
    assert!(!f.columns("projects").await.contains(&"title".to_owned()));
    f.delete(COLLECTIONS, projects, true).await.unwrap();
    assert!(!f.table_exists("projects").await);
    f.delete(COLLECTIONS, tasks, false).await.unwrap();
    assert!(
        !f.table_exists("tasks").await,
        "an empty collection deletes without confirmation"
    );
}

/// C16: the audit field rows refuse API writes and deletes.
#[sqlx::test(migrations = false)]
async fn audit_fields_refuse_api_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    let mut admin = f.tdb.admin().await;
    let created_at: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'createdAt'")
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let error = f
        .update(FIELDS, created_at, json!({"displayName": "Born"}))
        .await
        .unwrap_err();
    assert!(matches!(error, WriteError::Forbidden(_)), "{error:?}");
    let error = f.delete(FIELDS, created_at, true).await.unwrap_err();
    assert!(matches!(error, WriteError::Forbidden(_)), "{error:?}");
}

/// C23: turning `uniqueConstraint` on builds the unique index; duplicates refuse it.
#[sqlx::test(migrations = false)]
async fn unique_follows_the_flag(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    let code = id_of(&f.field(id, "code", "STRING").await.unwrap());
    f.insert("projects", &[("code", "text", "A")]).await;
    f.insert("projects", &[("code", "text", "A")]).await;
    let error = f
        .update(FIELDS, code, json!({"uniqueConstraint": true}))
        .await
        .unwrap_err();
    assert_eq!(fields(&error), [("uniqueConstraint".to_owned(), "unique".to_owned())]);
    assert!(!f.indexes("projects").await.contains(&"uq_projects_code".to_owned()));

    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let quoted = tx.user_table("projects").unwrap().quoted();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "DELETE FROM {quoted} WHERE id IN (SELECT id FROM {quoted} LIMIT 1)"
    ))
    .build()
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let updated = f.update(FIELDS, code, json!({"uniqueConstraint": true})).await.unwrap();
    assert_eq!(updated["indexed"], json!(true));
    assert!(f.indexes("projects").await.contains(&"uq_projects_code".to_owned()));
    f.update(FIELDS, code, json!({"uniqueConstraint": false}))
        .await
        .unwrap();
    assert!(!f.indexes("projects").await.contains(&"uq_projects_code".to_owned()));
}

// --- The DDL engine (DDL engine contract, C2) ---

/// A table lock held past `metadata.ddl.lock-timeout-ms` answers `503` `SCHEMA_BUSY`, and
/// nothing is written.
#[sqlx::test(migrations = false)]
async fn lock_timeout_answers_schema_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with(pool, connect, Some(SHORT_LOCK_TIMEOUT)).await;
    let id = f.collection("projects").await;
    let mut holder = f.tdb.admin().await;
    let mut lock = sqlx::Connection::begin(&mut holder).await.unwrap();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("LOCK TABLE \"{}\".projects IN ACCESS SHARE MODE", f.schema()))
        .build()
        .execute(&mut *lock)
        .await
        .unwrap();
    let error = f.field(id, "title", "STRING").await.unwrap_err();
    match error {
        WriteError::Unavailable { code, .. } => assert_eq!(code, SCHEMA_BUSY),
        other => panic!("{other:?}"),
    }
    lock.rollback().await.unwrap();
    assert_eq!(f.field_names(id).await.len(), 4);
    f.field(id, "title", "STRING").await.unwrap();
}

/// Two field adds on one collection serialize: the second waits for the first and both land.
#[sqlx::test(migrations = false)]
async fn concurrent_field_adds_serialize(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    let actor = f.api();
    let fields_collection = f.registry.get(FIELDS).unwrap();
    let add = |name: &'static str, hold: Duration, wait: Duration| {
        let (f, actor) = (&f, &actor);
        async move {
            tokio::time::sleep(wait).await;
            let mut tx =
                f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let request = Request::testing(actor, None, None);
            let body = record(json!({"collectionId": id.to_string(), "name": name, "fieldType": "STRING"}));
            let written = f
                .pipeline
                .create(&mut Tx::Tenant(&mut tx), &request, fields_collection, body)
                .await
                .unwrap();
            tokio::time::sleep(hold).await;
            f.emitter.outbox().commit(tx, written.pending).await.unwrap();
        }
    };
    tokio::join!(
        add("alpha", Duration::from_millis(300), Duration::ZERO),
        add("beta", Duration::ZERO, Duration::from_millis(50)),
    );
    let columns = f.columns("projects").await;
    assert!(
        columns.contains(&"alpha".to_owned()) && columns.contains(&"beta".to_owned()),
        "{columns:?}"
    );
    assert_eq!(f.version(id).await, 3);
}

/// Spec p1/07 §9: a collection create takes the tenant's DDL lock before it stores its row. A
/// row stored first would hold `public.tenant` (the row's foreign key) while the create waits for
/// the lock, and a `DROP TABLE` under that lock waits for `public.tenant` too: a deadlock.
#[sqlx::test(migrations = false)]
async fn a_create_never_deadlocks_with_a_drop(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let old = f.collection("old").await;
    let other = f.collection("other").await;
    let actor = f.api();
    let request = Request::testing(&actor, None, None);
    let collections = f.registry.get(COLLECTIONS).unwrap();
    let fields = f.registry.get(FIELDS).unwrap();
    // Takes the DDL lock (a field add), then drops a table while it holds it.
    let drop = async {
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let body = record(json!({"collectionId": other.to_string(), "name": "title", "fieldType": "STRING"}));
        let mut pending = f
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, fields, body)
            .await
            .unwrap()
            .pending;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let deleted = f
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collections, old, false)
            .await
            .unwrap();
        pending.extend(deleted.pending);
        f.emitter.outbox().commit(tx, pending).await.unwrap();
    };
    // Starts while the drop's transaction holds the DDL lock.
    let create = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let body = record(json!({"name": "fresh", "displayName": "fresh", "idPrefix": "xfr"}));
        let written = f
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, collections, body)
            .await
            .unwrap();
        f.emitter.outbox().commit(tx, written.pending).await.unwrap();
    };
    tokio::join!(drop, create);
    assert!(!f.table_exists("old").await);
    assert!(f.table_exists("fresh").await);
    assert!(f.columns("other").await.contains(&"title".to_owned()));
}

/// Spec p1/07 §9: a collection delete takes the tenant's DDL lock before it deletes its field rows
/// and writes their history and events, which hold `public.tenant` like any tenant row write.
#[sqlx::test(migrations = false)]
async fn a_delete_never_deadlocks_with_a_drop(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let old = f.collection("old").await;
    let gone = f.collection("gone").await;
    let other = f.collection("other").await;
    let actor = f.api();
    let request = Request::testing(&actor, None, None);
    let collections = f.registry.get(COLLECTIONS).unwrap();
    let fields = f.registry.get(FIELDS).unwrap();
    // Takes the DDL lock (a field add), then drops a table while it holds it.
    let drop = async {
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let body = record(json!({"collectionId": other.to_string(), "name": "title", "fieldType": "STRING"}));
        let mut pending = f
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, fields, body)
            .await
            .unwrap()
            .pending;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let deleted = f
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collections, old, false)
            .await
            .unwrap();
        pending.extend(deleted.pending);
        f.emitter.outbox().commit(tx, pending).await.unwrap();
    };
    // Starts while the drop's transaction holds the DDL lock.
    let delete = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let deleted = f
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collections, gone, false)
            .await
            .unwrap();
        f.emitter.outbox().commit(tx, deleted.pending).await.unwrap();
    };
    tokio::join!(drop, delete);
    assert!(!f.table_exists("old").await);
    assert!(!f.table_exists("gone").await);
}

/// Spec p1/07 §9: a field add locks its collection's row before it takes the DDL lock, in the
/// order a collection delete takes them, so the two never deadlock: the add waits for the delete,
/// then finds no collection.
#[sqlx::test(migrations = false)]
async fn a_field_add_never_deadlocks_with_its_collection_delete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let doomed = f.collection("doomed").await;
    let actor = f.api();
    let request = Request::testing(&actor, None, None);
    let collections = f.registry.get(COLLECTIONS).unwrap();
    let fields = f.registry.get(FIELDS).unwrap();
    // Locks the collection's row, as a delete's first stage does, then deletes it.
    let delete = async {
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        tx.export_write_guard(kn_db::ExportGuardMode::RowExclusive)
            .await
            .unwrap();
        tx.security_metadata_exclusive(f.scope.id()).await.unwrap();
        core_metadata::store::find(&mut Tx::Tenant(&mut tx), collections, doomed, true)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let deleted = f
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collections, doomed, false)
            .await
            .unwrap();
        f.emitter.outbox().commit(tx, deleted.pending).await.unwrap();
    };
    // Starts while the delete holds the row.
    let add = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let body = record(json!({"collectionId": doomed.to_string(), "name": "title", "fieldType": "STRING"}));
        let result = f
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, fields, body)
            .await;
        tx.rollback().await.unwrap();
        result
    };
    let ((), added) = tokio::join!(delete, add);
    let error = added.unwrap_err();
    assert!(matches!(error, WriteError::Validation(_)), "{error:?}");
    assert!(!f.table_exists("doomed").await);
}

/// C4, Q7: a tenant's user tables follow the schema conventions, checked like `public`.
#[sqlx::test(migrations = false)]
async fn user_table_passes_check_catalog(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let projects = f.collection("projects").await;
    f.field(projects, "title", "STRING").await.unwrap();
    f.reference(projects, "owner", "LOOKUP", "users").await.unwrap();
    let items = f.collection("order-items").await;
    f.reference(items, "project", "MASTER_DETAIL", "projects")
        .await
        .unwrap();
    f.update(
        FIELDS,
        id_of(&f.field(items, "sku", "STRING").await.unwrap()),
        json!({"uniqueConstraint": true}),
    )
    .await
    .unwrap();

    let schema = f.schema();
    let mut tx = f.db.begin_platform("test: catalog").await.unwrap();
    let mut exceptions = history_exceptions(&[crate::schema::migrations()]);
    exceptions.extend(kn_outbox::testing::catalog_exceptions());
    exceptions.extend(crate::testing::module_store_exceptions());
    exceptions.extend(crate::testing::federation_exceptions());
    exceptions.extend(crate::testing::org_tree_exceptions());
    exceptions.extend(crate::testing::tree_scope_exceptions());
    exceptions.extend(crate::testing::certificate_exceptions());
    exceptions.extend(crate::testing::data_key_exceptions());
    exceptions.extend(crate::testing::custom_host_exceptions());
    // A number series' counter is keyed by (tenant, field, scope key), not by an id (spec p10/04 R24).
    exceptions.push(Exception::new(
        "auto_number_counter",
        Convention::Ids,
        "keyed by the series scope, a text key",
    ));
    // Kn-dev spec ops/tenant-provisioning A1: what the packages ship, readable by every tenant.
    exceptions.push(Exception::new(
        "ui_message_packaged",
        Convention::OnePolicyForm,
        "one SELECT policy: every tenant reads the packages' copy, and none writes it",
    ));
    exceptions.push(Exception::new(
        format!("{schema}.order-items"),
        Convention::Names,
        "a collection name may hold a hyphen (spec p1/07 R2)",
    ));
    // The export fence is a lock target with no column and no row (spec p2/20).
    for table in [
        "kn_export_catalog_guard".to_owned(),
        format!("{schema}._kn_export_snapshot_guard"),
    ] {
        exceptions.extend(
            [Convention::Ids, Convention::Types, Convention::Names]
                .map(|c| Exception::new(table.clone(), c, "a lock target")),
        );
    }
    if let Err(violations) = check_catalog(&mut tx, &["public", &schema], &exceptions).await {
        panic!("a user table breaks the conventions:\n{violations}");
    }
    tx.rollback().await.unwrap();
}

// --- User tables without the tenant foreign key (spec p2/12) ---

/// Opens a transaction on `conn` that holds what an open write of `scope`'s tenant holds:
/// `FOR KEY SHARE` on its `tenant` row (every insert into a table with a tenant foreign key
/// takes it) and a new row in its user table `table`.
async fn open_write<'c>(
    conn: &'c mut sqlx::PgConnection,
    scope: &TenantScope,
    table: &str,
) -> sqlx::Transaction<'c, sqlx::Postgres> {
    let mut tx = sqlx::Connection::begin(conn).await.unwrap();
    sqlx::query("SELECT 1 FROM tenant WHERE id = $1 FOR KEY SHARE")
        .bind(scope.id().as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "INSERT INTO \"{}\".\"{table}\" (id, tenant_id, org_node_id, updated_at) VALUES (",
        scope.data_schema().as_str()
    ))
    .push_bind(Uuid::now_v7())
    .push(", ")
    .push_bind(scope.id().as_uuid())
    // Kn-dev spec p9/03 R15: the tenant's root node, whose id is the tenant's.
    .push(", ")
    .push_bind(scope.id().as_uuid())
    .push(", now())")
    .build()
    .execute(&mut *tx)
    .await
    .unwrap();
    tx
}

/// R2: `ck_<t>_tenant` pins the schema's tenant for every role. The superuser, which bypasses
/// row-level security as `kn_platform` does (and every other check but a constraint), cannot
/// store another tenant's id in a tenant's user table.
#[sqlx::test(migrations = false)]
async fn a_row_of_another_tenant_is_refused_by_the_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (other, _) = f.tenant("globex").await;
    f.collection("projects").await;
    let constraints = f.constraints("projects").await;
    assert!(
        constraints.contains(&(
            "ck_projects_tenant".into(),
            format!("CHECK ((tenant_id = '{}'::uuid))", f.scope.id())
        )),
        "{constraints:?}"
    );
    assert!(
        constraints.iter().all(|(_, def)| !def.contains("REFERENCES tenant")),
        "no tenant foreign key: {constraints:?}"
    );
    let mut admin = f.tdb.admin().await;
    let insert = |tenant: Uuid| {
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "INSERT INTO \"{}\".projects (id, tenant_id, org_node_id, updated_at) VALUES (",
            f.schema()
        ));
        qb.push_bind(Uuid::now_v7())
            .push(", ")
            .push_bind(tenant)
            .push(", ")
            .push_bind(tenant)
            .push(", now())");
        qb
    };
    let error = insert(other.id().as_uuid())
        .build()
        .execute(&mut admin)
        .await
        .unwrap_err();
    assert_eq!(crate::testing::sqlstate(&error), "23514", "{error}");
    assert_eq!(
        error.as_database_error().and_then(|e| e.constraint()),
        Some("ck_projects_tenant")
    );
    insert(f.scope.id().as_uuid())
        .build()
        .execute(&mut admin)
        .await
        .unwrap();
}

/// R3, the reproduction: with tenant B's write open (its `tenant` row held `FOR KEY SHARE`, a
/// row in its user table, a row in a `public` tenant table), tenant A deletes a field and a
/// collection within a 200 ms DDL lock timeout. With `fk_<t>_tenant` the `DROP TABLE` needed
/// `ACCESS EXCLUSIVE` on `public.tenant` and answered `SCHEMA_BUSY`.
#[sqlx::test(migrations = false)]
async fn a_drop_does_not_wait_for_another_tenants_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with(pool, connect, Some(SHORT_LOCK_TIMEOUT)).await;
    let (other, other_admin) = f.tenant("globex").await;
    f.create_in(&other, other_admin, COLLECTIONS, json!({"name": "invoices"}))
        .await
        .unwrap();
    let projects = f.collection("projects").await;
    let title = id_of(&f.field(projects, "title", "STRING").await.unwrap());
    let mut conn = f.tdb.admin().await;
    let mut held = open_write(&mut conn, &other, "invoices").await;
    // A row of B in a `public` tenant table too, whose foreign key to `tenant` stays.
    sqlx::query("UPDATE platform_user SET updated_at = now() WHERE tenant_id = $1")
        .bind(other.id().as_uuid())
        .execute(&mut *held)
        .await
        .unwrap();

    // A drop that waited on B would answer `SCHEMA_BUSY` after the 200 ms lock timeout, so the
    // deletes succeeding is the proof. The timeout only turns a hang into a failure: a wall-clock
    // bound on the deletes themselves failed under CI load.
    tokio::time::timeout(Duration::from_secs(30), async {
        f.delete(FIELDS, title, false).await.unwrap();
        f.delete(COLLECTIONS, projects, false).await.unwrap();
    })
    .await
    .expect("the deletes waited on another tenant's write");
    assert!(!f.table_exists("projects").await);
    held.rollback().await.unwrap();
}

/// R3: an open write of the same tenant on another user table does not hold up the drop.
#[sqlx::test(migrations = false)]
async fn a_drop_does_not_wait_for_the_same_tenants_other_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with(pool, connect, Some(SHORT_LOCK_TIMEOUT)).await;
    f.collection("notes").await;
    let projects = f.collection("projects").await;
    let title = id_of(&f.field(projects, "title", "STRING").await.unwrap());
    let mut conn = f.tdb.admin().await;
    let held = open_write(&mut conn, &f.scope, "notes").await;

    f.delete(FIELDS, title, false).await.unwrap();
    f.delete(COLLECTIONS, projects, false).await.unwrap();
    assert!(!f.table_exists("projects").await);
    assert!(f.table_exists("notes").await);
    held.rollback().await.unwrap();
}

/// R3, not changed (D2): a table with a reference to a system collection keeps its composite
/// foreign key to that `public` table, so its drop waits for that table's writers, bounded by
/// `metadata.ddl.lock-timeout-ms`: `503 SCHEMA_BUSY`, and the table stays.
#[sqlx::test(migrations = false)]
async fn a_drop_with_a_system_reference_is_bounded_by_the_lock_timeout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with(pool, connect, Some(SHORT_LOCK_TIMEOUT)).await;
    let tasks = f.collection("tasks").await;
    f.reference(tasks, "owner", "LOOKUP", "users").await.unwrap();
    let mut holder = f.tdb.admin().await;
    let mut lock = sqlx::Connection::begin(&mut holder).await.unwrap();
    sqlx::query("LOCK TABLE platform_user IN ROW EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    // The bound is the server's own clock: how long the drop's backend has waited for
    // `platform_user` (`pg_locks.waitstart`), sampled while it waits. A sample is never longer
    // than the real wait, so load cannot fail a 200 ms timeout, and the 5 s default would be seen
    // past half of it. A wall-clock bound on the whole delete measured the pipeline under CI load.
    let deleted = AtomicBool::new(false);
    let delete = async {
        let outcome = f.delete(COLLECTIONS, tasks, false).await;
        deleted.store(true, Ordering::SeqCst);
        outcome
    };
    let longest_wait = async {
        let mut observer = f.tdb.admin().await;
        let mut longest = Duration::ZERO;
        while !deleted.load(Ordering::SeqCst) {
            // `pg_locks` is the whole server's: other test databases copy the same template, so
            // `platform_user` has the same oid there.
            let waited: f64 = sqlx::query_scalar(
                "SELECT coalesce(max(greatest(extract(epoch FROM clock_timestamp() - waitstart), 0)), 0)::float8 \
                 FROM pg_locks WHERE relation = 'public.platform_user'::regclass AND NOT granted \
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .fetch_one(&mut observer)
            .await
            .unwrap();
            longest = longest.max(Duration::from_secs_f64(waited));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        longest
    };
    let (outcome, longest) = tokio::join!(delete, longest_wait);
    match outcome.unwrap_err() {
        WriteError::Unavailable { code, .. } => assert_eq!(code, SCHEMA_BUSY),
        other => panic!("{other:?}"),
    }
    assert!(
        longest < super::DDL_LOCK_TIMEOUT_DEFAULT / 2,
        "the drop waited {longest:?} for platform_user: not the configured 200 ms"
    );
    lock.rollback().await.unwrap();
    assert!(f.table_exists("tasks").await);
    f.delete(COLLECTIONS, tasks, false).await.unwrap();
    assert!(!f.table_exists("tasks").await);
}

/// The SQL that turns `table` of `schema` back into the old template: no `ck_<t>_tenant`, and
/// the tenant foreign key under the name the old template gave it (bounded when long).
fn old_template(schema: &str, table: &str) -> String {
    let check = kn_db::ddl::names::tenant_check(table);
    let foreign = kn_db::ddl::names::bounded(&format!("fk_{table}_tenant"));
    format!(
        "ALTER TABLE \"{schema}\".\"{table}\" DROP CONSTRAINT \"{check}\"; \
         ALTER TABLE \"{schema}\".\"{table}\" ADD CONSTRAINT \"{foreign}\" FOREIGN KEY (tenant_id) \
         REFERENCES public.tenant (id) ON DELETE RESTRICT;"
    )
}

/// Every foreign key to `public.tenant` in `schema`.
async fn tenant_foreign_keys(f: &Fixture, schema: &str) -> Vec<String> {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT k.conname::text FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND k.contype = 'f' AND k.confrelid = 'public.tenant'::regclass ORDER BY 1",
    )
    .bind(schema)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// Runs `migrate` (core's migrations, then the reconcile step) and returns the step's lines.
async fn migrate_with_reconcile(f: &Fixture) -> Vec<Value> {
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let step = super::reconcile_step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
    let sets = [crate::schema::migrations()];
    kn_db::migrate::run(&f.tdb.database(), &sets, &[step], &kn_db::DbOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{}", e.lines().join("\n")));
    let lines = lines.lock().unwrap().clone();
    lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// R5, C3: tables built by an earlier release (the tenant foreign key, one under a bounded
/// name) in two tenants: `migrate`'s `0011` drops each key by definition, reconcile reports one
/// `CREATE` of `ck_<t>_tenant` per table, and a second `migrate` changes nothing.
#[sqlx::test(migrations = false)]
async fn migrate_converts_old_user_tables(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (other, other_admin) = f.tenant("globex").await;
    let long = format!("p{}", "a".repeat(59));
    f.collection("projects").await;
    f.collection(&long).await;
    f.create_in(&other, other_admin, COLLECTIONS, json!({"name": "invoices"}))
        .await
        .unwrap();
    let (schema, other_schema) = (f.schema(), other.data_schema().as_str().to_owned());
    f.by_hand(&format!(
        "{}{}{}",
        old_template(&schema, "projects"),
        old_template(&schema, &long),
        old_template(&other_schema, "invoices")
    ))
    .await;
    let bounded = kn_db::ddl::names::bounded(&format!("fk_{long}_tenant"));
    assert_ne!(bounded, format!("fk_{long}_tenant"), "the long name is bounded");
    assert_eq!(tenant_foreign_keys(&f, &schema).await.len(), 2);
    // As an earlier release left it: 0011 not applied yet.
    let mut admin = f.tdb.admin().await;
    sqlx::query("DELETE FROM _kn_migrations_core WHERE version = 11")
        .execute(&mut admin)
        .await
        .unwrap();

    let lines = migrate_with_reconcile(&f).await;
    assert!(tenant_foreign_keys(&f, &schema).await.is_empty());
    assert!(tenant_foreign_keys(&f, &other_schema).await.is_empty());
    let mut created: Vec<(String, String)> = lines
        .iter()
        .filter(|l| l["kind"] == "item")
        .map(|l| {
            assert_eq!(l["action"], json!("CREATE"), "{l}");
            (
                l["tenant"].as_str().unwrap().to_owned(),
                l["object"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    created.sort();
    let mut expected = vec![
        (f.scope.id().to_string(), "constraint ck_projects_tenant".to_owned()),
        (
            f.scope.id().to_string(),
            format!("constraint {}", kn_db::ddl::names::tenant_check(&long)),
        ),
        (other.id().to_string(), "constraint ck_invoices_tenant".to_owned()),
    ];
    expected.sort();
    assert_eq!(created, expected);
    assert!(f.constraints("projects").await.contains(&(
        "ck_projects_tenant".into(),
        format!("CHECK ((tenant_id = '{}'::uuid))", f.scope.id())
    )),);

    let lines = migrate_with_reconcile(&f).await;
    assert!(items(&lines).is_empty(), "{lines:#?}");
    assert!(tenant_foreign_keys(&f, &schema).await.is_empty());
}

/// R5: a row that violates the new check fails that table's `ADD CONSTRAINT` (`23514`): its
/// tenant is `FAILED` and left as found, the other tenant is reconciled, the step fails.
#[sqlx::test(migrations = false)]
async fn reconcile_fails_a_tenant_whose_rows_violate_the_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (other, other_admin) = f.tenant("globex").await;
    f.collection("projects").await;
    f.create_in(&other, other_admin, COLLECTIONS, json!({"name": "invoices"}))
        .await
        .unwrap();
    f.insert("projects", &[]).await;
    let (schema, other_schema) = (f.schema(), other.data_schema().as_str().to_owned());
    // Both tables lack the check; one row of `projects` names the other tenant.
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".projects DROP CONSTRAINT ck_projects_tenant; \
         UPDATE \"{schema}\".projects SET tenant_id = '{}'; \
         ALTER TABLE \"{other_schema}\".invoices DROP CONSTRAINT ck_invoices_tenant",
        other.id()
    ))
    .await;

    let (lines, failed) = f.reconcile(&[f.scope.clone(), other.clone()]).await;
    assert!(failed, "{lines:#?}");
    let failures: Vec<&Value> = lines.iter().filter(|l| l["action"] == "FAILED").collect();
    assert_eq!(failures.len(), 1, "{lines:#?}");
    assert_eq!(failures[0]["object"], json!("constraint ck_projects_tenant"));
    assert_eq!(failures[0]["tenant"], json!(f.scope.id().to_string()));
    assert!(
        !f.constraints("projects")
            .await
            .iter()
            .any(|(n, _)| n == "ck_projects_tenant"),
        "the failed tenant is left as found"
    );
    assert!(
        f.constraints_in(&other, "invoices")
            .await
            .iter()
            .any(|(n, _)| n == "ck_invoices_tenant"),
        "the other tenant was reconciled"
    );
    assert_eq!(
        lines.last().unwrap()["tenants"],
        json!({"reconciled": 1, "current": 0, "failed": 1})
    );
}

// --- The registry (Q17, C2) ---

/// Q17: the registry loads every tenant's user collections and changes only on a delivery.
#[sqlx::test(migrations = false)]
async fn registry_loads_every_tenant_and_applies_deliveries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (other, other_admin) = f.tenant("globex").await;
    let projects = f.collection("projects").await;
    f.field(projects, "title", "STRING").await.unwrap();
    f.create_in(&other, other_admin, COLLECTIONS, json!({"name": "invoices"}))
        .await
        .unwrap();

    let tenants = TenantRegistry::new(f.db.clone());
    tenants.load().await.unwrap();
    let registry = UserCollections::new(f.db.clone(), Arc::new(Scopes(tenants)));
    registry.load().await.unwrap();
    assert!(registry.is_loaded());
    let acme = f.scope.id();
    let loaded = registry.get(acme, "projects").unwrap();
    assert!(loaded.field("title").is_some());
    assert!(registry.get(other.id(), "invoices").is_some());
    assert!(registry.get(acme, "invoices").is_none(), "per tenant");
    assert!(registry.get(acme, "users").is_none(), "user collections only");

    // A write changes nothing until its delivery.
    let budget = id_of(&f.field(projects, "budget", "DOUBLE").await.unwrap());
    assert!(registry.get(acme, "projects").unwrap().field("budget").is_none());
    let mut delivery = config_delivery(FIELDS, Some(acme), budget, ConfigChange::Created);
    registry.apply(&delivery).await.unwrap();
    let applied = registry.get(acme, "projects").unwrap();
    assert!(applied.field("budget").is_some());
    assert_eq!(applied.version, 3, "created, then title and budget");

    let tasks = f.collection("tasks").await;
    delivery = config_delivery(COLLECTIONS, Some(acme), tasks, ConfigChange::Created);
    registry.apply(&delivery).await.unwrap();
    assert_eq!(registry.get(acme, "tasks").unwrap().fields.len(), 4);

    f.delete(COLLECTIONS, tasks, false).await.unwrap();
    registry
        .apply(&config_delivery(COLLECTIONS, Some(acme), tasks, ConfigChange::Deleted))
        .await
        .unwrap();
    assert!(registry.get(acme, "tasks").is_none());

    f.create_in(&other, other_admin, COLLECTIONS, json!({"name": "payments"}))
        .await
        .unwrap();
    registry.apply(&reloaded_delivery()).await.unwrap();
    assert!(registry.get(other.id(), "payments").is_some());
}

/// C2: a delivery rereads definitions and never runs DDL: only the writing pod changes tables.
#[sqlx::test(migrations = false)]
async fn only_the_writer_runs_ddl(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let projects = f.collection("projects").await;
    let title = id_of(&f.field(projects, "title", "STRING").await.unwrap());
    let tenants = TenantRegistry::new(f.db.clone());
    tenants.load().await.unwrap();
    let registry = UserCollections::new(f.db.clone(), Arc::new(Scopes(tenants)));
    registry.load().await.unwrap();
    f.by_hand(&format!("ALTER TABLE \"{}\".projects DROP COLUMN title", f.schema()))
        .await;
    let acme = f.scope.id();
    for delivery in [
        config_delivery(FIELDS, Some(acme), title, ConfigChange::Created),
        config_delivery(COLLECTIONS, Some(acme), projects, ConfigChange::Updated),
        reloaded_delivery(),
    ] {
        registry.apply(&delivery).await.unwrap();
    }
    assert!(registry.get(acme, "projects").unwrap().field("title").is_some());
    assert!(
        !f.columns("projects").await.contains(&"title".to_owned()),
        "no DDL on a delivery"
    );
}

// --- _define and the schema endpoint (C20, R23) ---

/// C20: one call writes the collection, its fields and its table; any failure writes nothing.
#[sqlx::test(migrations = false)]
async fn all_or_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let document = |name: &str, fields: Value| {
        json!({"data": {"type": define::RESOURCE_TYPE, "attributes": {
            "idPrefix": crate::testing::test_prefix(name), "name": name, "displayName": "Projects", "displayField": "title", "fields": fields,
        }}})
    };
    let defined = f
        .define(document(
            "projects",
            json!([
                {"name": "title", "type": "string", "required": true, "unique": true},
                {"name": "budget", "type": "number"},
                {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
                {"name": "status", "type": "STRING", "enum": ["open", "done"], "default": "open"},
            ]),
        ))
        .await
        .unwrap();
    let names: Vec<&str> = defined.fields.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "createdAt",
            "createdBy",
            "updatedAt",
            "updatedBy",
            "title",
            "budget",
            "owner",
            "status"
        ]
    );
    let title = defined.fields.iter().find(|r| r["name"] == "title").unwrap();
    assert_eq!(defined.collection["displayFieldId"], title["id"]);
    assert_eq!(title["uniqueConstraint"], json!(true));
    let status = defined.fields.iter().find(|r| r["name"] == "status").unwrap();
    assert_eq!(status["constraints"]["enumValues"], json!(["open", "done"]));
    let columns = f.columns("projects").await;
    for column in ["title", "budget", "owner", "status"] {
        assert!(columns.contains(&column.to_owned()), "{column}: {columns:?}");
    }
    assert!(f.indexes("projects").await.contains(&"uq_projects_title".to_owned()));

    // A taken name.
    let error = f
        .define(document("projects", json!([{"name": "title", "type": "STRING"}])))
        .await
        .unwrap_err();
    assert_eq!(fields(&error), [("name".to_owned(), "unique".to_owned())]);
    // Every error at once, the stored ones too (C20): a document error, a missing target, a
    // target that cannot be referenced.
    let error = f
        .define(json!({"data": {"type": define::RESOURCE_TYPE, "attributes": {
            "fields": [
                {"name": "id", "type": "STRING"},
                {"name": "ref", "type": "LOOKUP", "reference": {"collection": "nothing"}},
                {"name": "fooBar", "type": "STRING"},
                {"name": "foo_bar", "type": "STRING"},
                {"name": "tenant", "type": "LOOKUP", "reference": {"collection": "tenants"}},
                {"name": "parent", "type": "LOOKUP", "reference": {"collection": "projects"}},
            ],
        }}}))
        .await
        .unwrap_err();
    assert_eq!(
        fields(&error),
        [
            ("name".to_owned(), "VALIDATION_FAILED".to_owned()),
            ("fields/0/name".to_owned(), "VALIDATION_FAILED".to_owned()),
            ("fields/3/name".to_owned(), COLUMN_NAME_CONFLICT.to_owned()),
            (
                "fields/1/reference/collection".to_owned(),
                "VALIDATION_FAILED".to_owned()
            ),
            (
                "fields/4/reference/collection".to_owned(),
                "VALIDATION_FAILED".to_owned()
            ),
        ]
    );
    // A self-reference is allowed: the collection exists when its fields are written.
    let defined = f
        .define(document(
            "folders",
            json!([{"name": "title", "type": "STRING"},
                   {"name": "parent", "type": "LOOKUP", "reference": {"collection": "folders"}}]),
        ))
        .await
        .unwrap();
    assert_eq!(defined.fields.len(), 6);
    // A field the database refuses.
    let error = f
        .define(document(
            "tasks",
            json!([{"name": "title", "type": "STRING"}, {"name": "project", "type": "LOOKUP",
                    "reference": {"collection": "tenants"}}]),
        ))
        .await
        .unwrap_err();
    assert_eq!(
        fields(&error),
        [(
            "fields/1/reference/collection".to_owned(),
            "VALIDATION_FAILED".to_owned()
        )]
    );
    assert_eq!(f.collection_count("tasks").await, 0);
    assert!(!f.table_exists("tasks").await);
    // A document error.
    let error = f
        .define(document("tasks", json!([{"name": "title", "type": "VECTOR"}])))
        .await
        .unwrap_err();
    assert_eq!(
        fields(&error),
        [("fields/0/type".to_owned(), "VALIDATION_FAILED".to_owned())]
    );
    assert_eq!(f.collection_count("tasks").await, 0);
}

/// R23: the schema lists the active fields in order, the audit fields first; an unknown or
/// inactive collection has none.
#[sqlx::test(migrations = false)]
async fn schema_lists_active_fields_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    f.field(id, "title", "STRING").await.unwrap();
    let hidden = id_of(&f.field(id, "hidden", "STRING").await.unwrap());
    f.update(FIELDS, hidden, json!({"active": false})).await.unwrap();
    f.reference(id, "owner", "LOOKUP", "users").await.unwrap();

    let read = |name: &'static str| {
        let f = &f;
        async move {
            let mut tx =
                f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let schema = collection_schema::schema(&mut Tx::Tenant(&mut tx), &f.registry, name)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            schema
        }
    };
    let schema = read("projects").await.unwrap();
    assert_eq!(schema["name"], json!("projects"));
    assert_eq!(schema["systemCollection"], json!(false));
    let names: Vec<&str> = schema["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["createdAt", "createdBy", "updatedAt", "updatedBy", "title", "owner"]
    );
    let owner = &schema["fields"][5];
    assert_eq!(owner["isRelationship"], json!(true));
    assert_eq!(
        owner["reference"],
        json!({"target": "users", "targetField": "id", "relationshipType": "LOOKUP", "relationshipName": null, "inverseName": null})
    );
    assert!(read("nothing").await.is_none());
    f.update(COLLECTIONS, id, json!({"active": false})).await.unwrap();
    assert!(read("projects").await.is_none());
    assert!(read("users").await.is_some(), "a system collection has a schema too");
}

/// Spec p1/11: the schema carries the collection's `readOnly` and `displayField`, and each field's
/// label, `unique`, `immutable` and client-side checks (`constraints` keys renamed, present only
/// when set); a system collection's come from its definition.
#[sqlx::test(migrations = false)]
async fn schema_carries_the_catalog_flags_and_checks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let id = f.collection("projects").await;
    let title = f
        .create(
            FIELDS,
            json!({"collectionId": id.to_string(), "name": "title", "fieldType": "STRING", "displayName": "Title",
                "uniqueConstraint": true, "constraints": {"minLength": 2, "maxLength": 120, "pattern": "^[A-Z].*$"}}),
        )
        .await
        .unwrap();
    f.create(
        FIELDS,
        json!({"collectionId": id.to_string(), "name": "budget", "fieldType": "DOUBLE",
            "constraints": {"minValue": 0, "maxValue": 1000}}),
    )
    .await
    .unwrap();
    f.create(
        FIELDS,
        json!({"collectionId": id.to_string(), "name": "code", "fieldType": "STRING", "immutable": true}),
    )
    .await
    .unwrap();

    let read = |name: &'static str| {
        let f = &f;
        async move {
            let mut tx =
                f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let schema = collection_schema::schema(&mut Tx::Tenant(&mut tx), &f.registry, name)
                .await
                .unwrap()
                .unwrap();
            tx.rollback().await.unwrap();
            schema
        }
    };
    let schema = read("projects").await;
    assert_eq!(schema["readOnly"], json!(false));
    assert_eq!(schema["displayField"], json!(null), "no displayFieldId yet");
    let field = |schema: &Value, name: &str| {
        schema["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap()
            .clone()
    };
    let title_field = field(&schema, "title");
    assert_eq!(
        (
            &title_field["displayName"],
            &title_field["unique"],
            &title_field["immutable"]
        ),
        (&json!("Title"), &json!(true), &json!(false))
    );
    assert_eq!(
        (
            &title_field["minLength"],
            &title_field["maxLength"],
            &title_field["pattern"]
        ),
        (&json!(2), &json!(120), &json!("^[A-Z].*$"))
    );
    assert!(title_field.get("minimum").is_none() && title_field.get("maximum").is_none());
    let budget = field(&schema, "budget");
    assert_eq!((&budget["minimum"], &budget["maximum"]), (&json!(0), &json!(1000)));
    assert!(budget.get("maxLength").is_none() && budget.get("pattern").is_none());
    let code = field(&schema, "code");
    assert_eq!((&code["immutable"], &code["unique"]), (&json!(true), &json!(false)));
    assert!(
        ["minLength", "maxLength", "pattern", "minimum", "maximum"]
            .iter()
            .all(|k| code.get(*k).is_none())
    );

    f.update(COLLECTIONS, id, json!({"displayFieldId": title["id"]}))
        .await
        .unwrap();
    assert_eq!(read("projects").await["displayField"], json!("title"));

    let routes = read("ui-routes").await;
    assert_eq!(
        (
            &routes["systemCollection"],
            &routes["readOnly"],
            &routes["displayField"]
        ),
        (&json!(true), &json!(false), &json!("name"))
    );
    let name = field(&routes, "name");
    assert_eq!((&name["unique"], &name["maxLength"]), (&json!(true), &json!(100)));
    assert_eq!(name["pattern"], json!("^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9-]*)+$"));
    let collections = read("collections").await;
    assert_eq!(
        (&collections["readOnly"], &collections["displayField"]),
        (&json!(false), &json!("name"))
    );
}

// --- reconcile-collection-tables (R24, R25, C21) ---

/// R24: a missing column, key or index is created; a second run creates nothing.
#[sqlx::test(migrations = false)]
async fn reconcile_creates_missing_objects_and_is_idempotent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let projects = f.collection("projects").await;
    f.field(projects, "title", "STRING").await.unwrap();
    f.reference(projects, "owner", "LOOKUP", "users").await.unwrap();
    let schema = f.schema();
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".projects DROP COLUMN title; DROP INDEX \"{schema}\".ix_projects_owner"
    ))
    .await;

    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    let created = items(&lines);
    assert!(
        created.contains(&("CREATE".into(), "column title".into())),
        "{created:?}"
    );
    assert!(
        created.contains(&("CREATE".into(), "index ix_projects_owner".into())),
        "{created:?}"
    );
    assert!(f.columns("projects").await.contains(&"title".to_owned()));
    assert!(
        lines.iter().all(|l| l["step"] == reconcile::STEP),
        "every line carries the step"
    );
    let summary = lines.last().unwrap();
    assert_eq!(summary["kind"], json!("summary"));
    assert_eq!(summary["tenants"]["reconciled"], json!(1));

    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed);
    assert!(items(&lines).is_empty(), "{lines:#?}");
    assert_eq!(
        lines.last().unwrap()["tenants"],
        json!({"reconciled": 0, "current": 1, "failed": 0})
    );
}

/// R25: an orphan column or table is reported and kept.
#[sqlx::test(migrations = false)]
async fn reconcile_reports_orphans_and_keeps_them(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let schema = f.schema();
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".projects ADD COLUMN legacy text; \
         CREATE TABLE \"{schema}\".leftover (id uuid PRIMARY KEY); ALTER TABLE \"{schema}\".leftover OWNER TO kn_platform"
    ))
    .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    let found = items(&lines);
    assert!(
        found.contains(&("ORPHANED".into(), "column legacy".into())),
        "{found:?}"
    );
    assert!(
        found.contains(&("ORPHANED".into(), "table leftover".into())),
        "{found:?}"
    );
    assert!(f.columns("projects").await.contains(&"legacy".to_owned()));
    assert!(f.table_exists("leftover").await);
}

/// C21: a column of the wrong type fails the step and rolls back only its tenant; the other
/// tenants are reconciled.
#[sqlx::test(migrations = false)]
async fn reconcile_type_mismatch_fails_only_that_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (other, other_admin) = f.tenant("globex").await;
    let projects = f.collection("projects").await;
    f.field(projects, "title", "STRING").await.unwrap();
    f.field(projects, "budget", "DOUBLE").await.unwrap();
    let invoices = id_of(
        &f.create_in(&other, other_admin, COLLECTIONS, json!({"name": "invoices"}))
            .await
            .unwrap(),
    );
    f.create_in(
        &other,
        other_admin,
        FIELDS,
        json!({"collectionId": invoices.to_string(), "name": "total", "fieldType": "DOUBLE"}),
    )
    .await
    .unwrap();
    let schema = f.schema();
    let other_schema = other.data_schema().as_str().to_owned();
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".projects ALTER COLUMN budget TYPE text; \
         ALTER TABLE \"{schema}\".projects DROP COLUMN title; \
         ALTER TABLE \"{other_schema}\".invoices DROP COLUMN total"
    ))
    .await;
    let (lines, failed) = f.reconcile(&[f.scope.clone(), other.clone()]).await;
    assert!(failed, "{lines:#?}");
    let failures: Vec<&Value> = lines.iter().filter(|l| l["action"] == "FAILED").collect();
    assert_eq!(failures.len(), 1, "{lines:#?}");
    assert_eq!(failures[0]["object"], json!("column budget"));
    assert_eq!(failures[0]["tenant"], json!(f.scope.id().as_uuid().to_string()));
    assert!(failures[0]["detail"].as_str().is_some());
    assert!(
        !f.columns("projects").await.contains(&"title".to_owned()),
        "the failed tenant rolled back"
    );
    let other_columns: Vec<String> = f
        .columns_in(&other, "invoices")
        .await
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert!(
        other_columns.contains(&"total".to_owned()),
        "the other tenant was reconciled"
    );
    assert_eq!(
        lines.last().unwrap()["tenants"],
        json!({"reconciled": 1, "current": 0, "failed": 1})
    );
}

/// The step runs inside `migrate` (after the package install) and reports on its lines.
#[sqlx::test(migrations = false)]
async fn reconcile_step_runs_in_migrate(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let projects = f.collection("projects").await;
    f.field(projects, "title", "STRING").await.unwrap();
    f.by_hand(&format!("ALTER TABLE \"{}\".projects DROP COLUMN title", f.schema()))
        .await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let step = super::reconcile_step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
    assert_eq!(step.name(), reconcile::STEP);
    let sets = [crate::schema::migrations()];
    kn_db::migrate::run(&f.tdb.database(), &sets, &[step], &kn_db::DbOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{}", e.lines().join("\n")));
    assert!(f.columns("projects").await.contains(&"title".to_owned()));
    let lines = lines.lock().unwrap().clone();
    assert!(lines.iter().any(|l| l.contains("\"column title\"")), "{lines:?}");
}

/// Spec p2/32 §9.7, p1/03 → Report format: `enqueue-search-reindex` prints one item line per job,
/// with the report's `kind` and `step`, and a rerun prints none.
#[sqlx::test(migrations = false)]
async fn enqueue_search_reindex_prints_report_items(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let run = || async {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let step =
            super::enqueue_search_reindex_step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
        let sets = [crate::schema::migrations()];
        kn_db::migrate::run(&f.tdb.database(), &sets, &[step], &kn_db::DbOptions::default())
            .await
            .unwrap_or_else(|e| panic!("{}", e.lines().join("\n")));
        let lines = lines.lock().unwrap().clone();
        lines
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>()
    };
    let first = run().await;
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0]["kind"], "item");
    assert_eq!(first[0]["step"], super::ENQUEUE_SEARCH_REINDEX);
    assert_eq!(first[0]["action"], "CREATE");
    assert!(
        first[0]["tenant"].is_string() && first[0]["job"].is_string(),
        "{first:?}"
    );
    assert!(run().await.is_empty());
}

mod p2_05;
mod p2_48;

// --- kn-dev spec ops/db-query-load B1, B2: the creation-order index ---

/// The definition of `scope`'s index `name` as `pg_indexes` prints it.
async fn index_definition(f: &Fixture, name: &str) -> Option<String> {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT indexdef::text FROM pg_indexes WHERE schemaname = $1 AND indexname = $2")
        .bind(f.schema())
        .bind(name)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
}

/// B1: a new table has `co_<t>` on `(tenant_id, created_at, id)`, created with it.
#[sqlx::test(migrations = false)]
async fn a_new_table_has_a_creation_order_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let indexes = f.indexes("projects").await;
    assert!(indexes.contains(&"co_projects".to_owned()), "{indexes:?}");
    let definition = index_definition(&f, "co_projects").await.unwrap();
    assert!(
        definition.ends_with("USING btree (tenant_id, created_at, id)") && !definition.contains("UNIQUE"),
        "{definition}"
    );
    // Nothing for reconcile to do.
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed && items(&lines).is_empty(), "{lines:#?}");
}

/// B2: reconcile adds a missing `co_<t>` with the same name, and a second run is current.
#[sqlx::test(migrations = false)]
async fn reconcile_adds_a_missing_creation_order_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let before = index_definition(&f, "co_projects").await.unwrap();
    let schema = f.schema();
    f.by_hand(&format!("DROP INDEX \"{schema}\".co_projects")).await;
    assert!(index_definition(&f, "co_projects").await.is_none());

    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    assert_eq!(items(&lines), [("CREATE".to_owned(), "index co_projects".to_owned())]);
    assert_eq!(index_definition(&f, "co_projects").await.unwrap(), before);

    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed && items(&lines).is_empty(), "{lines:#?}");
}

/// Kn-dev spec p9/03 R18: a table from before the slice (no `org_node_id`, no `no_<t>`, no tree
/// policies) gets them, with every existing row at the tenant's root.
#[sqlx::test(migrations = false)]
async fn existing_tables_get_the_root_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let row = f.insert("projects", &[]).await;
    let schema = f.schema();
    // The column's policies and index depend on it and go with it.
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".projects DROP COLUMN org_node_id CASCADE"
    ))
    .await;
    assert!(index_definition(&f, "no_projects").await.is_none());

    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    let made = items(&lines);
    for object in ["column org_node_id", "index no_projects"] {
        assert!(made.contains(&("CREATE".to_owned(), object.to_owned())), "{made:?}");
    }
    assert!(index_definition(&f, "no_projects").await.is_some());
    let mut admin = f.tdb.admin().await;
    let mut read =
        sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT org_node_id FROM \"{schema}\".projects WHERE id = "));
    read.push_bind(row);
    let node: Uuid = read.build_query_scalar().fetch_one(&mut admin).await.unwrap();
    assert_eq!(node, f.scope.id().as_uuid());
    let policies: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_policies WHERE schemaname = $1 AND tablename = 'projects' \
         AND policyname <> 'tenant_isolation'",
    )
    .bind(&schema)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(policies > 0, "the node policy set is back");
}

/// Kn-dev spec p9/03 R18, C10: a second run finds nothing to do.
#[sqlx::test(migrations = false)]
async fn reconcile_is_rerunnable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let schema = f.schema();
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".projects DROP COLUMN org_node_id CASCADE"
    ))
    .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed && !items(&lines).is_empty(), "{lines:#?}");
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed && items(&lines).is_empty(), "{lines:#?}");
}

/// Kn-dev spec p9/11 R10: reconcile reports a node meter trigger and the active quotas that
/// disagree, as `ORPHANED` items, and changes neither.
#[sqlx::test(migrations = false)]
async fn reconcile_reports_a_missing_node_meter(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.collection("projects").await;
    let team = json!({"name": "team", "displayName": "team", "allowedParents": ["root"]});
    f.create(core_org_tree::TYPES, team).await.unwrap();
    let quota = json!({"name": "projects", "label": "Projects", "meter": "records", "collection": "projects",
        "nodeTypes": ["team"], "entitlement": "acc.projects", "default": 5});
    f.create("node-quotas", quota).await.unwrap();
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed && items(&lines).is_empty(), "a built meter agrees: {lines:#?}");
    let schema = f.schema();
    f.by_hand(&format!("DROP TRIGGER kn_node_meter_ins ON \"{schema}\".projects"))
        .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    assert_eq!(
        items(&lines),
        [("ORPHANED".to_owned(), "node meter projects".to_owned())],
        "an active quota with no trigger"
    );
    let (lines, _) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert_eq!(items(&lines).len(), 1, "reported again: reconcile adds no meter");
}
