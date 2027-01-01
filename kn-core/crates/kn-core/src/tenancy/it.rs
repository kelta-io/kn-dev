//! Integration tests of slice p1/06's tenancy and users rules (spec p1/06 §6) on a migrated
//! database: provisioning, the tenant registry and the internal reads, the users hooks and the
//! sign-in reads. The routes over them (and their permission checks) are the security PR's.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_identity_data::signin;
use core_identity_data::users::{MANAGED_BY_MODULE, NO_DELETE_DETAIL, NoDelete, ServiceUsers, USER_ANONYMIZED};
use core_metadata::hooks::{DeleteGuard, HookContext, ValidatorHook};
use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, PlatformWriter, Request, WriteError};
use core_model::SystemCollectionRegistry;
use core_model::kernel::USERS;
use core_outbox::Emitter;
use core_settings::TenantScopes;
use core_tenancy::provision::{PROVISION_TX, RESERVED};
use core_tenancy::{NewTenant, ProvisionError, Provisioner, ReservedSegments, TENANTS, TenantRegistry, reads};
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::config::ConfigChange;
use kn_nats::testing::{config_delivery, reloaded_delivery};
use kn_service::TenantStatus;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::{CoreSegments, tenants_on_segments, warn_edge_segments};
use crate::testing::migrated;

/// The platform writer that provisions.
const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);

/// Every table with a `tenant_id` column, and how many of its rows belong to a tenant other than
/// `$1` (static SQL: `query_to_xml` runs the count per table).
const OTHER_TENANT_ROWS: &str = "SELECT c.table_name::text, \
     (xpath('/row/n/text()', query_to_xml(format('SELECT count(*) AS n FROM %I WHERE tenant_id <> %L::uuid', \
       c.table_name, $1::text), false, true, '')))[1]::text::bigint \
     FROM information_schema.columns c JOIN information_schema.tables t \
       ON t.table_schema = c.table_schema AND t.table_name = c.table_name \
     WHERE c.table_schema = 'public' AND c.column_name = 'tenant_id' AND t.table_type = 'BASE TABLE' \
     ORDER BY 1";

/// A migrated database with core's settings loaded, the write pipeline with core's hooks, and
/// a provisioner refusing core's segments.
struct Fixture {
    tdb: TestDatabase,
    db: Db,
    registry: Arc<SystemCollectionRegistry>,
    pipeline: Pipeline,
    provisioner: Provisioner,
    emitter: Emitter,
}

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
        name: format!("Tenant {}", slug.trim()),
        edition: None,
        admin_email: format!("Admin@{}.example.com", slug.trim()),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    }
}

/// The field errors of a refused write, as (field, code).
fn fields(error: &WriteError) -> Vec<(String, String)> {
    match error {
        WriteError::Validation(errors) => errors
            .iter()
            .map(|e| (e.field.clone().unwrap_or_default(), e.code.clone().unwrap_or_default()))
            .collect(),
        other => panic!("not a validation error: {other:?}"),
    }
}

fn provision_fields(error: &ProvisionError) -> Vec<(String, String)> {
    match error {
        ProvisionError::Write(e) => fields(e),
        other => panic!("not a write error: {other:?}"),
    }
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, None).await
    }

    /// The fixture after `sql` ran as the platform, before the settings load.
    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, sql: Option<&str>) -> Self {
        Self::with_segments(pool, connect, sql, CoreSegments::new(None)).await
    }

    /// [`Fixture::with`], the provisioner refusing `segments`.
    async fn with_segments(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        sql: Option<&str>,
        segments: CoreSegments,
    ) -> Self {
        let tdb = migrated(pool, connect).await;
        if let Some(sql) = sql {
            tdb.run_as_platform(sql).await;
        }
        let db = tdb.db();
        let settings = crate::settings::over(&db, &TenantRegistry::new(db.clone()));
        settings.load().await.unwrap();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(&db)).unwrap();
        let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter(&db).await);
        let loader = Loader::new(registry.clone(), emitter(&db).await);
        let provisioner = Provisioner::new(pipeline.clone(), loader, settings, Arc::new(segments));
        let emitter = emitter(&db).await;
        Self {
            tdb,
            db,
            registry,
            pipeline,
            provisioner,
            emitter,
        }
    }

    /// Provisions `new` and commits; the tenant and its first admin.
    async fn provision(&self, new: NewTenant) -> Result<(TenantId, Uuid), ProvisionError> {
        let mut tx = self.db.begin_platform(PROVISION_TX).await.unwrap();
        match self.provisioner.provision(&mut tx, &PROVISIONING, None, new).await {
            Ok(done) => {
                let id = TenantId::from_uuid(id_of(&done.tenant)).unwrap();
                self.emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
                Ok((id, done.admin_user_id))
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    async fn scope(&self, tenant: TenantId) -> TenantScope {
        TenantRegistry::new(self.db.clone())
            .scope(tenant)
            .await
            .unwrap()
            .unwrap()
    }

    async fn create_user(&self, scope: &TenantScope, actor: &Actor, body: Value) -> Result<Record, WriteError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let request = Request::testing(actor, None, None);
        let users = self.registry.get(USERS).unwrap();
        match self
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, users, record(body))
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

    async fn update_user(
        &self,
        scope: &TenantScope,
        actor: &Actor,
        id: Uuid,
        body: Value,
    ) -> Result<Record, WriteError> {
        let mut tx = self
            .db
            .begin_platform("test: declared user lifecycle fixture")
            .await
            .unwrap();
        tx.security_metadata_exclusive(scope.id()).await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(0x6b6e_5f61_646d_696e_i64)
            .execute(tx.conn())
            .await
            .unwrap();
        let request = Request::testing(actor, None, None);
        let users = self.registry.get(USERS).unwrap();
        match self
            .pipeline
            .update(
                &mut Tx::PlatformFor(&mut tx, scope.id()),
                &request,
                users,
                id,
                record(body),
            )
            .await
        {
            Ok(written) => {
                self.emitter
                    .outbox()
                    .commit_platform(tx, written.pending)
                    .await
                    .unwrap();
                Ok(written.record)
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    async fn user(&self, scope: &TenantScope, email: &str, username: Option<&str>) -> Uuid {
        let body = json!({"email": email, "username": username, "firstName": "Test", "lastName": "User"});
        id_of(&self.create_user(scope, &PROVISIONING, body).await.unwrap())
    }

    async fn scalar_i64(&self, sql: &'static str, bind: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql).bind(bind).fetch_one(&mut admin).await.unwrap()
    }

    async fn execute(&self, sql: &'static str, bind: Uuid) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(sql).bind(bind).execute(&mut admin).await.unwrap();
    }

    /// (table, rows of a tenant other than `tenant`) for every tenant table.
    async fn other_tenant_rows(&self, tenant: Uuid) -> Vec<(String, i64)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(OTHER_TENANT_ROWS)
            .bind(tenant.to_string())
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }
}

// --- Provisioning (C1, C6–C8, C17, C21, C26) ---
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let tenants: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant")
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(tenants, 0);
}

/// C7: a slug too long for `t_<slug>` keeps 54 characters and ends with a hash, so the name fits
/// Postgres' 63 and two long slugs sharing a prefix do not collide.
#[sqlx::test(migrations = false)]
async fn a_long_slug_gets_a_shortened_schema_name(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = format!("tenant-{}-a", "x".repeat(54));
    let b = format!("tenant-{}-b", "x".repeat(54));
    let mut schemas = Vec::new();
    for slug in [&a, &b] {
        let (id, _) = f.provision(new_tenant(slug)).await.unwrap();
        let mut conn = f.tdb.admin().await;
        let schema: String = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_one(&mut conn)
            .await
            .unwrap();
        assert_eq!(schema.len(), 63, "{schema}");
        assert!(schema.starts_with("t_tenant_xxxx"), "{schema}");
        schemas.push(schema);
    }
    assert_ne!(schemas[0], schemas[1]);
}

/// C7, C8, C17, C26: an `ACTIVE` tenant with its derived data schema, the core package (profile
/// grants resolved to the tenant's own profiles) and one admin on the admin profile; nothing in
/// the new tenant is stamped with an actor.
#[sqlx::test(migrations = false)]
async fn provisions_an_active_tenant_with_its_package_and_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (id, admin) = f.provision(new_tenant(" Acme-One ")).await.unwrap();
    let mut conn = f.tdb.admin().await;
    let (slug, status, schema, changed): (String, String, String, bool) =
        sqlx::query_as("SELECT slug, status, data_schema, status_changed_at IS NOT NULL FROM tenant WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(slug, "acme-one", "trimmed and lower-cased (R1)");
    assert_eq!(status, "ACTIVE");
    assert_eq!(schema, "t_acme_one", "C7: t_ and the slug, hyphens as underscores");
    assert!(changed, "X17");

    let users: Vec<(Uuid, String, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT u.id, u.email, u.user_type, p.name, u.created_by FROM platform_user u \
         JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id WHERE u.tenant_id = $1",
    )
    .bind(id.as_uuid())
    .fetch_all(&mut conn)
    .await
    .unwrap();
    assert_eq!(
        users,
        [(
            admin,
            "admin@acme-one.example.com".to_owned(),
            "INTERNAL".to_owned(),
            "System Administrator".to_owned(),
            None
        )]
    );

    let grants: Vec<(String, String)> = sqlx::query_as(
        "SELECT p.name, g.permission_name FROM profile_system_permission g \
         JOIN profile p ON p.tenant_id = g.tenant_id AND p.id = g.profile_id WHERE g.tenant_id = $1",
    )
    .bind(id.as_uuid())
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let profiles: BTreeSet<&str> = grants.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        profiles.len(),
        8,
        "every built-in profile but Minimum Access holds one: {profiles:?}"
    );
    // 33 before p6/12: spec p3/06 C17 took Solution Manager's `MANAGE_WORKFLOWS`, kn-dev spec p3/11 C17
    // Contract Manager's `MANAGE_APPROVALS`, spec p4/01 C18 System Administrator's
    // `MANAGE_MODULES`, kn-dev spec p6/03 System Administrator's `MANAGE_SANDBOXES`, kn-dev spec p6/10 System
    // Administrator's `MANAGE_EGRESS`, kn-dev spec p6/09 System Administrator's `BULK_RECORD_JOBS`;
    // 40: kn-dev spec p6/12 C34 gives `GENERATE_DOCUMENTS` to the six `INTERNAL` profiles and
    // `DELETE_DOCUMENTS` to System Administrator; 41: kn-dev spec p9/01 C9 gives System
    // Administrator `MANAGE_ORG_TREE`; 42: kn-dev spec p9/10 R4 gives it `MANAGE_DOMAINS`; 43: kn-dev spec p9/11 R25 gives it
    // `VIEW_NODE_USAGE`; 44: kn-dev spec p9/12 R22 gives it `OFFBOARD_ORG_NODES`; 45: kn-dev spec p2/47 R9 gives it `OVERRIDE_SEAL`. kn-notify's `SEND_EMAIL` and `VIEW_EMAIL_LOG`
    // come with its registered
    // version (kn-dev spec p4/07 C27), which this stack does not have.
    // 56: the p10 slices' grants (kn-dev spec p10/03 to p10/19) are seeded rows of System Administrator and the
    // other seeded profiles; 57: kn-dev spec p8/25 R12 gives System Administrator `MANAGE_RECORD_ENTRIES`; 59: kn-dev spec p8/26 R9, R21 give it `RUN_BULK_ACTIONS` and `EXPORT_RECORDS`.
    // 65: kn-dev spec p6/17 gives `START_FORM_DOCUMENTS` to the six `INTERNAL` profiles.
    // 71: kn-dev spec p11/01 R45 gives `CREATE_REPORTS` to the same six.
    // 81: kn-dev spec p11/02 R21 gives `SHARE_REPORTS` to the same six, `PUBLISH_REPORTS` to System Administrator,
    // Contract Manager and Solution Manager, and `MANAGE_REPORTS` to System Administrator.
    // 87: kn-dev spec p11/05 R17 gives `EXPORT_REPORTS` to the same six.
    assert_eq!(grants.len(), 87, "the row is the grant (spec p2/04 R3): only held rows");
    let admin_grants = grants.iter().filter(|(p, _)| p == "System Administrator").count();
    assert_eq!(admin_grants, 46);
    assert!(
        grants.iter().all(|(_, name)| name != "MANAGE_TENANTS"),
        "no profile row names the grant (C10)"
    );

    let stamped: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND (created_by IS NOT NULL OR updated_by IS NOT NULL)) \
         + (SELECT count(*) FROM profile WHERE tenant_id = $1 AND (created_by IS NOT NULL OR updated_by IS NOT NULL))",
    )
    .bind(id.as_uuid())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(stamped, 0, "C26: provisioning stamps no actor in the new tenant");
}

/// R1, R2, C6: a slug is normalized, then checked against the pattern and the served segments.
#[sqlx::test(migrations = false)]
async fn slug_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for segment in ["actuator", " Internal "] {
        let error = f.provision(new_tenant(segment)).await.unwrap_err();
        assert_eq!(error.status(), 400);
        assert_eq!(provision_fields(&error), [("slug".to_owned(), RESERVED.to_owned())]);
    }
    for bad in ["a", "1abc", "ab-", "under_score"] {
        let error = f.provision(new_tenant(bad)).await.unwrap_err();
        assert_eq!(error.status(), 400, "{bad}");
        assert_eq!(provision_fields(&error)[0].0, "slug", "{bad}");
    }
    assert!(f.provision(new_tenant("ok-1")).await.is_ok());
}

/// C6: `tenancy.reserved-slugs` adds to the served segments and never removes one.
#[sqlx::test(migrations = false)]
async fn reserved_slugs_setting_only_adds(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with(
        pool,
        connect,
        Some(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', 'tenancy.reserved-slugs', '[\"brand-word\", \"actuator\"]', now())",
        ),
    )
    .await;
    let reserved = f.provisioner.reserved_slugs();
    assert!(reserved.is_superset(&CoreSegments::new(None).segments()));
    assert!(reserved.contains("brand-word"));
    for slug in ["brand-word", "actuator", "internal"] {
        let error = f.provision(new_tenant(slug)).await.unwrap_err();
        assert_eq!(
            provision_fields(&error),
            [("slug".to_owned(), RESERVED.to_owned())],
            "{slug}"
        );
    }
}

/// C6, spec p1/10 Q7: with an issuer base that has a path, its first segment is refused like a
/// route's, whatever the case sent; other slugs still pass.
#[sqlx::test(migrations = false)]
async fn a_slug_equal_to_the_issuer_segment_is_reserved(pool: PgPoolOptions, connect: PgConnectOptions) {
    let issuer = crate::config::issuer_from(Some("https://example.test/login-base/next-part")).unwrap();
    let segments = CoreSegments::new(issuer.as_ref().map(crate::config::IssuerBase::path));
    let f = Fixture::with_segments(pool, connect, None, segments).await;
    assert!(f.provisioner.reserved_slugs().contains("login-base"));
    for slug in ["login-base", " Login-Base "] {
        let error = f.provision(new_tenant(slug)).await.unwrap_err();
        assert_eq!(error.status(), 400, "{slug}");
        assert_eq!(
            provision_fields(&error),
            [("slug".to_owned(), RESERVED.to_owned())],
            "{slug}"
        );
    }
    assert!(
        f.provision(new_tenant("next-part")).await.is_ok(),
        "only the first segment"
    );
    assert!(f.provision(new_tenant("login-other")).await.is_ok());
}

/// C21: a pod whose core package is not the installed one refuses to create (`503`).
#[sqlx::test(migrations = false)]
async fn refuses_while_the_package_is_behind(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut admin = f.tdb.admin().await;
    sqlx::query("UPDATE package_state SET package_hash = 'an-older-package'")
        .execute(&mut admin)
        .await
        .unwrap();
    let error = f.provision(new_tenant("behind")).await.unwrap_err();
    assert!(matches!(error, ProvisionError::PackageNotCurrent), "{error:?}");
    assert_eq!(error.status(), 503);
    assert!(f.other_tenant_rows(Uuid::nil()).await.iter().all(|(_, n)| *n == 0));
}

/// C1: a failed create (here the admin's email) leaves no row in any table.
#[sqlx::test(migrations = false)]
async fn failure_rolls_back_everything(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let events = f
        .scalar_i64("SELECT count(*) FROM platform_outbox WHERE id <> $1", Uuid::nil())
        .await;
    let mut new = new_tenant("rolled-back");
    new.admin_email = "not-an-email".into();
    let error = f.provision(new).await.unwrap_err();
    assert_eq!(error.status(), 400);
    assert_eq!(provision_fields(&error)[0].0, "email");
    let tenants = f
        .scalar_i64("SELECT count(*) FROM tenant WHERE id <> $1", Uuid::nil())
        .await;
    assert_eq!(tenants, 0);
    let left: Vec<(String, i64)> = f
        .other_tenant_rows(Uuid::nil())
        .await
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .collect();
    assert!(left.is_empty(), "rows left behind: {left:?}");
    let after = f
        .scalar_i64("SELECT count(*) FROM platform_outbox WHERE id <> $1", Uuid::nil())
        .await;
    assert_eq!(after, events, "no event of the failed create");
}

/// C1 (review finding 13): provisioning runs with row security bypassed, so every row it writes
/// must carry the new tenant's id.
#[sqlx::test(migrations = false)]
async fn every_written_row_has_the_new_tenant_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (id, _) = f.provision(new_tenant("only-one")).await.unwrap();
    let rows = f.other_tenant_rows(id.as_uuid()).await;
    let tables: BTreeSet<&str> = rows.iter().map(|(t, _)| t.as_str()).collect();
    for table in ["platform_user", "profile", "profile_system_permission", "outbox"] {
        assert!(tables.contains(table), "{table} has no tenant_id: {tables:?}");
    }
    let foreign: Vec<&(String, i64)> = rows.iter().filter(|(_, n)| *n > 0).collect();
    assert!(foreign.is_empty(), "rows of another tenant: {foreign:?}");
    let own = f
        .scalar_i64("SELECT count(*) FROM profile WHERE tenant_id = $1", id.as_uuid())
        .await;
    assert_eq!(own, 9);
}

/// Finding 16: two concurrent creates of one slug: the second waits on the slug's unique index
/// and answers `400` `unique`, never `500`.
#[sqlx::test(migrations = false)]
async fn concurrent_duplicate_slug_is_400_unique(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut first = f.db.begin_platform(PROVISION_TX).await.unwrap();
    let done = f
        .provisioner
        .provision(&mut first, &PROVISIONING, None, new_tenant("twin"))
        .await
        .unwrap();
    let (db, provisioner) = (f.db.clone(), f.provisioner.clone());
    let second = tokio::spawn(async move {
        let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
        let result = provisioner
            .provision(&mut tx, &PROVISIONING, None, new_tenant("twin"))
            .await
            .map(drop);
        tx.rollback().await.unwrap();
        result
    });
    // Commit once the second create waits on the slug.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut admin = f.tdb.admin().await;
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        if waiting > 0 {
            break;
        }
        assert!(Instant::now() < deadline, "the second create never waited on the slug");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    f.emitter.outbox().commit_platform(first, done.pending).await.unwrap();
    let error = second.await.unwrap().unwrap_err();
    assert_eq!(error.status(), 400, "{error:?}");
    assert_eq!(provision_fields(&error), [("slug".to_owned(), "unique".to_owned())]);
}

// --- The registry and the internal reads (C3, rule 3) ---

/// Rule 3: after the load, only a `tenants` delivery (or `reloaded`) changes the registry; a
/// scope it has not heard of is read through without changing it.
#[sqlx::test(migrations = false)]
async fn registry_changes_only_on_a_delivery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, _) = f.provision(new_tenant("alpha")).await.unwrap();
    let registry = TenantRegistry::new(f.db.clone());
    assert!(registry.snapshot().is_empty());
    registry.load().await.unwrap();
    assert_eq!(registry.by_slug("alpha").unwrap().id, a);

    let (b, _) = f.provision(new_tenant("beta")).await.unwrap();
    assert!(registry.get(b).is_none());
    let scope = registry.scope(b).await.unwrap().unwrap();
    assert_eq!(scope.id(), b);
    assert!(registry.get(b).is_none(), "a scope read never changes the registry");

    registry
        .apply(&config_delivery(TENANTS, Some(b), b.as_uuid(), ConfigChange::Created))
        .await
        .unwrap();
    assert_eq!(registry.by_slug("beta").unwrap().id, b);
    assert_eq!(registry.snapshot().routable().count(), 2);

    f.execute("UPDATE tenant SET name = 'Renamed' WHERE id = $1", a.as_uuid())
        .await;
    registry
        .apply(&config_delivery(
            "profiles",
            Some(a),
            Uuid::now_v7(),
            ConfigChange::Updated,
        ))
        .await
        .unwrap();
    assert_eq!(
        registry.get(a).unwrap().name,
        "Tenant alpha",
        "another collection's event"
    );
    registry.apply(&reloaded_delivery()).await.unwrap();
    assert_eq!(registry.get(a).unwrap().name, "Renamed");
}

/// C3 (findings 3 and 13), X17: the internal read answers the committed status before the
/// registry applies the event; the status change moves `statusChangedAt`.
#[sqlx::test(migrations = false)]
async fn tenant_read_is_current_before_the_registry_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (id, _) = f.provision(new_tenant("gamma")).await.unwrap();
    let registry = TenantRegistry::new(f.db.clone());
    registry.load().await.unwrap();
    let before = registry.get(id).unwrap();
    f.execute(
        "UPDATE tenant SET status = 'SUSPENDED', name = 'Renamed tenant' WHERE id = $1",
        id.as_uuid(),
    )
    .await;

    let read = reads::tenant(&f.db, id).await.unwrap().unwrap();
    assert_eq!(read.status, TenantStatus::Suspended);
    assert!(read.status_changed_at > before.status_changed_at, "X17");
    assert_eq!(reads::tenant_doc(&read)["status"], "SUSPENDED");
    assert_eq!(reads::tenant_doc(&read)["name"], "Renamed tenant");
    assert_ne!(
        registry.get(id).unwrap().name,
        read.name,
        "internal reads use committed display names"
    );
    assert_eq!(
        registry.get(id).unwrap().status,
        TenantStatus::Active,
        "not applied yet"
    );

    registry
        .apply(&config_delivery(TENANTS, Some(id), id.as_uuid(), ConfigChange::Updated))
        .await
        .unwrap();
    let after = registry.get(id).unwrap();
    assert_eq!(after.status, TenantStatus::Suspended);
    assert!(!after.is_routable());
    assert_eq!(after.status_changed_at, read.status_changed_at);

    f.execute("UPDATE tenant SET name = 'Same status' WHERE id = $1", id.as_uuid())
        .await;
    let unchanged = reads::tenant(&f.db, id).await.unwrap().unwrap();
    assert_eq!(
        unchanged.status_changed_at, read.status_changed_at,
        "only a status change moves it"
    );
}

/// C3: `GET /internal/tenants` leaves out decommissioned tenants; the by-id read does not.
#[sqlx::test(migrations = false)]
async fn tenants_excludes_decommissioned(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, _) = f.provision(new_tenant("kept")).await.unwrap();
    let (b, _) = f.provision(new_tenant("gone")).await.unwrap();
    f.execute("UPDATE tenant SET status = 'DECOMMISSIONED' WHERE id = $1", b.as_uuid())
        .await;
    let listed: Vec<TenantId> = reads::tenants(&f.db).await.unwrap().iter().map(|t| t.id).collect();
    assert_eq!(listed, [a]);
    let gone = reads::tenant(&f.db, b).await.unwrap().unwrap();
    assert_eq!(gone.status, TenantStatus::Decommissioned);
    assert!(reads::tenant(&f.db, TenantId::generate()).await.unwrap().is_none());
}

// --- `migrate` (C6) ---

/// C6: `migrate` names a tenant whose slug is a served segment, and does not fail for it.
#[sqlx::test(migrations = false)]
async fn warns_about_a_tenant_on_an_edge_segment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.provision(new_tenant("fine")).await.unwrap();
    let fixture_id =
        TenantId::from_uuid(crate::testing::parse_any("00000000-0000-7000-8000-0000000000c6").unwrap()).unwrap();
    let mut tx = crate::testing::security_fixture_tx(&f.db, &[fixture_id]).await;
    sqlx::query(
        "INSERT INTO tenant(id,slug,name,edition,status,updated_at) VALUES($1,$2,$3,'PROFESSIONAL','ACTIVE',now())",
    )
    .bind(fixture_id.as_uuid())
    .bind("internal")
    .bind("Before the route")
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    // Kn-dev spec p5/19 C25: kn-cli's `/cli/**` reserves `cli`.
    let cli_id =
        TenantId::from_uuid(crate::testing::parse_any("00000000-0000-7000-8000-0000000000c8").unwrap()).unwrap();
    let mut tx = crate::testing::security_fixture_tx(&f.db, &[cli_id]).await;
    sqlx::query(
        "INSERT INTO tenant(id,slug,name,edition,status,updated_at) VALUES($1,$2,$3,'PROFESSIONAL','ACTIVE',now())",
    )
    .bind(cli_id.as_uuid())
    .bind("cli")
    .bind("Before the CLI")
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut on = tenants_on_segments(&f.db, &CoreSegments::new(None).segments())
        .await
        .unwrap();
    on.sort();
    assert_eq!(on, ["cli", "internal"]);
    let sets = [crate::schema::migrations()];
    let step = warn_edge_segments(CoreSegments::new(None));
    let report = kn_db::migrate::run(&f.tdb.database(), &sets, &[step], &Default::default()).await;
    assert!(report.is_ok(), "a warning, not a failure");

    // Spec p1/10 Q7: the issuer base's segment, once `migrate` reads one.
    let fixture_id =
        TenantId::from_uuid(crate::testing::parse_any("00000000-0000-7000-8000-0000000000c7").unwrap()).unwrap();
    let mut tx = crate::testing::security_fixture_tx(&f.db, &[fixture_id]).await;
    sqlx::query(
        "INSERT INTO tenant(id,slug,name,edition,status,updated_at) VALUES($1,$2,$3,'PROFESSIONAL','ACTIVE',now())",
    )
    .bind(fixture_id.as_uuid())
    .bind("login-base")
    .bind("Before the issuer")
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let with_issuer = CoreSegments::new(Some("/login-base"));
    let mut on = tenants_on_segments(&f.db, &with_issuer.segments()).await.unwrap();
    on.sort();
    assert_eq!(on, ["cli", "internal", "login-base"]);
    let step = warn_edge_segments(with_issuer);
    let report = kn_db::migrate::run(&f.tdb.database(), &sets, &[step], &Default::default()).await;
    assert!(report.is_ok(), "a warning, not a failure");
}

// --- Users (R12, R13, R18, R21, C12, C14, C16) ---

/// C16: a committed change to each principal field enqueues `kn.inval.principal.<userId>` in the
/// write's transaction; another field enqueues nothing, and a rolled-back write leaves nothing.
/// (`userType` is immutable; slice p1/08's trusted write changes it and shares this hook.)
#[sqlx::test(migrations = false)]
async fn each_listed_field_enqueues_principal_inval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("inval")).await.unwrap();
    let scope = f.scope(tenant).await;
    let user = f.user(&scope, "watched@example.com", Some("watched")).await;
    let standard: Uuid = {
        let mut admin = f.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = 'Standard User'")
            .bind(tenant.as_uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let count = || async {
        let mut admin = f.tdb.admin().await;
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM outbox WHERE kind = $1")
            .bind(format!("kn.inval.principal.{user}"))
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(count().await, 0, "a new user has no cached principal");
    let changes = [
        json!({"status": "INACTIVE"}),
        json!({"profileId": standard}),
        json!({"email": "moved@example.com"}),
        json!({"username": "renamed"}),
    ];
    let mut expected = 0;
    for change in changes {
        f.update_user(&scope, &PROVISIONING, user, change.clone())
            .await
            .unwrap();
        // A `profileId` write is also the root assignment's write, which enqueues its own
        // (kn-dev spec p9/02 R9).
        expected += if change.get("profileId").is_some() { 2 } else { 1 };
        assert_eq!(count().await, expected, "{change}");
    }
    f.update_user(&scope, &PROVISIONING, user, json!({"firstName": "Other"}))
        .await
        .unwrap();
    assert_eq!(count().await, expected, "firstName is not a principal field");

    let mut tx = f.db.begin_platform("test: rolled-back user fixture").await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    let request = Request::testing(&PROVISIONING, None, None);
    f.pipeline
        .update(
            &mut Tx::PlatformFor(&mut tx, scope.id()),
            &request,
            f.registry.get(USERS).unwrap(),
            user,
            record(json!({"status": "ACTIVE"})),
        )
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(count().await, expected, "a rolled-back write enqueues nothing");
}

/// R12, R13, C14 (finding 19): the email is stored trimmed and lower-cased, a blank username is
/// none, and a login name resolves to at most one user.
#[sqlx::test(migrations = false)]
async fn login_names_are_normalized_and_unique(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("logins")).await.unwrap();
    let scope = f.scope(tenant).await;
    let ada = f
        .create_user(
            &scope,
            &PROVISIONING,
            json!({"email": "  Ada@Example.COM ", "username": "  ada.l "}),
        )
        .await
        .unwrap();
    assert_eq!(ada["email"], "ada@example.com");
    assert_eq!(ada["username"], "ada.l");
    let blank = f
        .create_user(
            &scope,
            &PROVISIONING,
            json!({"email": "blank@example.com", "username": "   "}),
        )
        .await
        .unwrap();
    assert_eq!(blank["username"], Value::Null);
    f.user(&scope, "bob.real@example.com", Some("bob@example.com")).await;

    let refused = [
        (json!({"email": "ADA@example.com"}), "email"),
        (json!({"email": "x1@example.com", "username": "ADA.L"}), "username"),
        (
            json!({"email": "x2@example.com", "username": "Ada@Example.com"}),
            "username",
        ),
        (json!({"email": "Bob@Example.com"}), "email"),
    ];
    for (body, field) in refused {
        let error = f.create_user(&scope, &PROVISIONING, body.clone()).await.unwrap_err();
        assert_eq!(error.status(), 400, "{body}");
        assert!(
            fields(&error).contains(&(field.to_owned(), "unique".to_owned())),
            "{body}: {:?}",
            fields(&error)
        );
    }
    // A user keeps its own names.
    f.update_user(
        &scope,
        &PROVISIONING,
        id_of(&ada),
        json!({"username": "ADA.L", "email": "ADA@example.com"}),
    )
    .await
    .unwrap();
}

/// R18: only a platform writer (the anonymization feature) sets `ANONYMIZED`; a caller that
/// sets it, leaves it or changes an anonymized user's email gets `409` `USER_ANONYMIZED`.
#[sqlx::test(migrations = false)]
async fn anonymized_is_set_only_by_a_platform_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, admin) = f.provision(new_tenant("anon")).await.unwrap();
    let scope = f.scope(tenant).await;
    let caller = Actor::User {
        tenant_id: tenant,
        user_id: admin,
        via: None,
        credential: Default::default(),
    };
    let user = f.user(&scope, "gone@example.com", None).await;
    let conflict = |result: Result<Record, WriteError>| match result {
        Err(WriteError::Conflict { code, .. }) => assert_eq!(code, USER_ANONYMIZED),
        other => panic!("not a USER_ANONYMIZED conflict: {other:?}"),
    };
    conflict(
        f.update_user(&scope, &caller, user, json!({"status": "ANONYMIZED"}))
            .await,
    );
    let created = f
        .create_user(
            &scope,
            &caller,
            json!({"email": "new@example.com", "status": "ANONYMIZED"}),
        )
        .await;
    assert!(matches!(created, Err(WriteError::Conflict { .. })), "{created:?}");
    f.update_user(&scope, &PROVISIONING, user, json!({"status": "ANONYMIZED"}))
        .await
        .unwrap();
    conflict(f.update_user(&scope, &caller, user, json!({"status": "ACTIVE"})).await);
    conflict(
        f.update_user(&scope, &caller, user, json!({"email": "back@example.com"}))
            .await,
    );
    let error = f
        .update_user(&scope, &caller, user, json!({"status": "ACTIVE"}))
        .await
        .unwrap_err();
    assert_eq!(error.status(), 409);
}

/// R21, C12, kn-dev spec p4/02 C14, C16: a `SERVICE` user belongs to its module (a fixture
/// record), so every writer but the module host gets `403 MANAGED_BY_MODULE`, platform writers
/// included; no one deletes one, the module host included; and no caller deletes a user.
#[sqlx::test(migrations = false)]
async fn service_user_update_and_delete_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, admin) = f.provision(new_tenant("svc")).await.unwrap();
    let scope = f.scope(tenant).await;
    let caller = Actor::User {
        tenant_id: tenant,
        user_id: admin,
        via: None,
        credential: Default::default(),
    };
    let host = Actor::Platform(PlatformWriter::MODULE_HOST);
    let service = record(json!({"id": Uuid::now_v7(), "userType": "SERVICE", "status": "ACTIVE"}));
    let users = f.registry.get(USERS).unwrap();
    let context = |actor| HookContext {
        transfer: false,
        admissions: None,
        collection: users,
        actor,
        user_authorization: None,
        correlation_id: None,
        client: None,
        registry: &f.registry,
        emitter: &f.emitter,
        pipeline: &f.pipeline,
        in_cascade: false,
        calculation: false,
        lookups: None,
    };
    let managed =
        |refused: &WriteError| matches!(refused, WriteError::Refused { code, .. } if *code == MANAGED_BY_MODULE);
    let mut tx =
        f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut write = Tx::Tenant(&mut tx);
    for actor in [&caller, &PROVISIONING] {
        let refused = ServiceUsers
            .validate(context(actor), &mut write, Some(&service), &service)
            .await
            .unwrap_err();
        assert!(managed(&refused), "{refused:?}");
        assert_eq!(refused.status(), 403);
    }
    for actor in [&caller, &PROVISIONING, &host] {
        let refused = NoDelete
            .check(context(actor), &mut write, &service, true)
            .await
            .unwrap_err();
        assert!(managed(&refused), "{refused:?}");
    }
    assert!(
        ServiceUsers
            .validate(context(&host), &mut write, Some(&service), &service)
            .await
            .unwrap()
            .is_empty()
    );
    tx.rollback().await.unwrap();

    // C12 through the pipeline: an INTERNAL user is deactivated, not deleted.
    let mut tx =
        f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let request = Request::testing(&caller, None, None);
    let refused = f
        .pipeline
        .delete(&mut Tx::Tenant(&mut tx), &request, users, admin, true)
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, WriteError::Forbidden(d) if d == NO_DELETE_DETAIL),
        "{refused:?}"
    );
    assert_eq!(refused.status(), 403);
    tx.rollback().await.unwrap();
}

// --- The sign-in reads (R19, R20, C14) ---

/// R19, C14: the login is trimmed and lower-cased; the email matches first, then the username
/// ignoring case.
#[sqlx::test(migrations = false)]
async fn lookup_matches_email_then_username(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, admin) = f.provision(new_tenant("signin")).await.unwrap();
    let scope = f.scope(tenant).await;
    let carol = f.user(&scope, "carol@example.com", Some("CJ")).await;
    let dan = f.user(&scope, "dan@example.com", Some("Dan.W")).await;
    let mut tx =
        f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let found = signin::lookup(&mut tx, "  CAROL@example.com ").await.unwrap().unwrap();
    assert_eq!(found.user_id, carol);
    assert_eq!(found.display_name, "Test User");
    assert_eq!(found.profile_name, None);
    let doc = found.doc();
    assert_eq!(doc["userType"], "INTERNAL");
    assert!(doc["statusChangedAt"].is_string());
    // Spec p1/09a → Claims: userinfo's given_name, family_name and updated_at.
    assert_eq!(doc["firstName"], "Test");
    assert_eq!(doc["lastName"], "User");
    assert!(found.updated_at > found.status_changed_at - std::time::Duration::from_secs(60));
    assert_eq!(doc["updatedAt"], found.updated_at.to_string());
    assert_eq!(signin::lookup(&mut tx, "cj").await.unwrap().unwrap().user_id, carol);
    assert_eq!(signin::lookup(&mut tx, "DAN.w").await.unwrap().unwrap().user_id, dan);
    let first = signin::lookup(&mut tx, "admin@signin.example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.user_id, admin);
    assert_eq!(first.profile_name.as_deref(), Some("System Administrator"));
    assert_eq!(first.display_name, "Ada");
    assert_eq!(first.first_name.as_deref(), Some("Ada"));
    assert_eq!(first.last_name, None, "a blank last name is not held");
    assert!(first.doc()["lastName"].is_null());
    assert!(signin::lookup(&mut tx, "nobody").await.unwrap().is_none());
    assert!(signin::lookup(&mut tx, "   ").await.unwrap().is_none());
    tx.rollback().await.unwrap();
}

/// R19: an inactive user is not found. (`SERVICE` users: kn-dev spec p4/02's
/// `lookup_never_matches_service`.)
#[sqlx::test(migrations = false)]
async fn lookup_skips_inactive_and_service_users(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("inactive")).await.unwrap();
    let scope = f.scope(tenant).await;
    let user = f.user(&scope, "erin@example.com", Some("erin")).await;
    f.update_user(&scope, &PROVISIONING, user, json!({"status": "LOCKED"}))
        .await
        .unwrap();
    let mut tx =
        f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(signin::lookup(&mut tx, "erin@example.com").await.unwrap().is_none());
    assert!(signin::lookup(&mut tx, "erin").await.unwrap().is_none());
    tx.rollback().await.unwrap();
}

/// R20 (finding 18): a sign-in sets `lastLoginAt` and adds one to `loginCount`, and leaves
/// `updatedAt` and `updatedBy`.
#[sqlx::test(migrations = false)]
async fn record_login_sets_last_login_and_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("logged")).await.unwrap();
    let scope = f.scope(tenant).await;
    let user = f.user(&scope, "fay@example.com", None).await;
    let read = || async {
        let mut admin = f.tdb.admin().await;
        sqlx::query_as::<_, (Option<i32>, bool, String, Option<Uuid>)>(
            "SELECT login_count, last_login_at IS NOT NULL, updated_at::text, updated_by FROM platform_user WHERE id = $1",
        )
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    let before = read().await;
    for n in 1..=2 {
        let mut tx =
            f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        assert!(signin::record_login(&mut tx, user).await.unwrap());
        tx.commit().await.unwrap();
        let after = read().await;
        assert_eq!(after.0, Some(n));
        assert!(after.1);
        assert_eq!(
            (&after.2, after.3),
            (&before.2, before.3),
            "updatedAt and updatedBy unchanged"
        );
    }
}

/// R20: a missing or non-`ACTIVE` user is not recorded (`404`).
#[sqlx::test(migrations = false)]
async fn record_login_is_404_for_a_missing_or_inactive_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (tenant, _) = f.provision(new_tenant("missing")).await.unwrap();
    let scope = f.scope(tenant).await;
    let user = f.user(&scope, "gil@example.com", None).await;
    f.update_user(&scope, &PROVISIONING, user, json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    let mut tx =
        f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(!signin::record_login(&mut tx, user).await.unwrap());
    assert!(!signin::record_login(&mut tx, Uuid::now_v7()).await.unwrap());
    tx.rollback().await.unwrap();
}

/// X4: a tenant transaction never sees another tenant's users.
#[sqlx::test(migrations = false)]
async fn sign_in_reads_are_tenant_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, _) = f.provision(new_tenant("bound-a")).await.unwrap();
    let (b, _) = f.provision(new_tenant("bound-b")).await.unwrap();
    let user = f.user(&f.scope(a).await, "hal@example.com", None).await;
    let scope_b = f.scope(b).await;
    let mut tx = kn_db::testing::predicate_only_tx(&f.db, &scope_b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(signin::lookup(&mut tx, "hal@example.com").await.unwrap().is_none());
    assert!(!signin::record_login(&mut tx, user).await.unwrap());
    tx.rollback().await.unwrap();
}

async fn phase7_test_plan(f: &Fixture, slug: &str) -> core_tenancy::migration::SyntheticPlan {
    use core_tenancy::migration::{
        CollectionPlan, FieldKind, FieldPlan, MappedId, RecordPlan, RecordProvenance, SyntheticPlan, TargetIdentity,
    };
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    for migration in sqlx::migrate!("./migrations")
        .iter()
        .filter(|m| !m.migration_type.is_down_migration())
    {
        digest.update(migration.version.to_be_bytes());
        digest.update((migration.checksum.len() as u64).to_be_bytes());
        digest.update(&migration.checksum);
    }
    let mut conn = f.tdb.admin().await;
    sqlx::query("GRANT EXECUTE ON FUNCTION pg_control_system() TO kn_platform")
        .execute(&mut conn)
        .await
        .unwrap();
    let (system_identifier, database_oid, database_name) = sqlx::query_as("SELECT (pg_control_system()).system_identifier::text, oid::text, datname::text FROM pg_database WHERE datname=current_database()")
        .fetch_one(&mut conn).await.unwrap();
    let id = |n| MappedId {
        source_digest: [n; 32],
        target: Uuid::now_v7(),
    };
    SyntheticPlan {
        run: Uuid::now_v7(),
        tenant: id(1),
        slug: slug.to_owned(),
        name: "Migration fixture".to_owned(),
        source_commit: "8c7ea76e978892002741c76c426acbaf84186321".to_owned(),
        source_manifest_digest: [7; 32],
        target_schema_digest: digest.finalize().into(),
        target: TargetIdentity {
            system_identifier,
            database_oid,
            database_name,
        },
        collections: vec![CollectionPlan {
            identity: id(2),
            name: "migrationrows".into(),
            prefix: "mgr".into(),
            fields: vec![
                FieldPlan {
                    identity: id(3),
                    name: "label".into(),
                    kind: FieldKind::String,
                    required: false,
                    reference_collection: None,
                },
                FieldPlan {
                    identity: id(4),
                    name: "quantity".into(),
                    kind: FieldKind::Integer,
                    required: false,
                    reference_collection: None,
                },
            ],
            records: vec![RecordPlan {
                identity: id(5),
                values: [
                    ("label".into(), json!("synthetic fixture")),
                    ("quantity".into(), json!(17)),
                ]
                .into_iter()
                .collect(),
                provenance: RecordProvenance {
                    created_at: "2026-01-01T00:00:00.123456Z".into(),
                    updated_at: "2026-01-02T00:00:00.654321Z".into(),
                    created_by: None,
                    updated_by: Some([6; 32]),
                },
            }],
        }],
    }
}

#[sqlx::test(migrations = false)]
async fn phase7_migration_provision_map_restart_and_verify(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_tenancy::migration::{ImportStage, MigrationError, SyntheticImporter};
    let f = Fixture::new(pool, connect).await;
    let importer = || {
        SyntheticImporter::new(
            f.db.clone(),
            f.pipeline.clone(),
            f.provisioner.clone(),
            f.emitter.clone(),
        )
    };
    let plan = phase7_test_plan(&f, "migration-fixture").await;
    assert_eq!(importer().provision(&plan).await.unwrap(), ImportStage::Provisioned);
    assert_eq!(importer().provision(&plan).await.unwrap(), ImportStage::Provisioned);
    assert!(matches!(importer().verify(&plan).await, Err(MigrationError::Stage)));
    let mut conn = f.tdb.admin().await;
    let (status, admins): (String, i64) = sqlx::query_as(
        "SELECT status,(SELECT count(*) FROM platform_user WHERE tenant_id=$1 AND user_type='INTERNAL') FROM tenant WHERE id=$1")
        .bind(plan.tenant.target).fetch_one(&mut conn).await.unwrap();
    assert_eq!(status, "PROVISIONING");
    assert_eq!(admins, 0);
    assert_eq!(importer().map(&plan).await.unwrap(), ImportStage::Mapped);
    assert_eq!(importer().map(&plan).await.unwrap(), ImportStage::Mapped);
    assert_eq!(importer().verify(&plan).await.unwrap(), ImportStage::Verified);
    assert_eq!(importer().verify(&plan).await.unwrap(), ImportStage::Verified);
    assert!(matches!(importer().activate(), Err(MigrationError::ActivationBlocked)));
    assert!(matches!(importer().rollback(), Err(MigrationError::RollbackBlocked)));
    let mut changed = plan.clone();
    changed.collections[0].records[0]
        .values
        .insert("quantity".into(), json!(18));
    assert!(matches!(
        importer().map(&changed).await,
        Err(MigrationError::Commitment)
    ));
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM legacy_migration_identity WHERE tenant_id=$1")
        .bind(plan.tenant.target)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(receipts, 5);
    sqlx::query("UPDATE legacy_migration_identity SET target_id=$2 WHERE tenant_id=$1 AND target_id=$3")
        .bind(plan.tenant.target)
        .bind(Uuid::now_v7())
        .bind(plan.collections[0].records[0].identity.target)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(importer().verify(&plan).await, Err(MigrationError::Readback)));
}

#[sqlx::test(migrations = false)]
async fn phase7_migration_refuses_conflicts_and_rolls_back_failed_stage(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use core_tenancy::migration::{ImportStage, MigrationError, SyntheticImporter};
    let f = Fixture::new(pool, connect).await;
    let importer = SyntheticImporter::new(
        f.db.clone(),
        f.pipeline.clone(),
        f.provisioner.clone(),
        f.emitter.clone(),
    );
    let mut invalid_schema = phase7_test_plan(&f, "wrong-schema").await;
    invalid_schema.target_schema_digest = [8; 32];
    assert!(matches!(
        importer.provision(&invalid_schema).await,
        Err(MigrationError::Commitment)
    ));
    f.provision(new_tenant("occupied")).await.unwrap();
    let occupied = phase7_test_plan(&f, "occupied").await;
    assert!(matches!(
        importer.provision(&occupied).await,
        Err(MigrationError::Conflict)
    ));

    let mut invalid = phase7_test_plan(&f, "migration-rollback").await;
    invalid.collections[0].fields[0].name = "invalid!".into();
    let value = invalid.collections[0].records[0].values.remove("label").unwrap();
    invalid.collections[0].records[0]
        .values
        .insert("invalid!".into(), value);
    assert_eq!(importer.provision(&invalid).await.unwrap(), ImportStage::Provisioned);
    assert!(importer.map(&invalid).await.is_err());
    let mut conn = f.tdb.admin().await;
    let (stage, receipts): (String,i64) = sqlx::query_as("SELECT stage,(SELECT count(*) FROM legacy_migration_identity WHERE tenant_id=$1) FROM legacy_migration_run WHERE tenant_id=$1")
        .bind(invalid.tenant.target).fetch_one(&mut conn).await.unwrap();
    assert_eq!(stage, "PROVISIONED");
    assert_eq!(receipts, 1);
    assert!(matches!(importer.verify(&invalid).await, Err(MigrationError::Stage)));
}

/// Executed by the isolated legacy-source replay harness. It supplies a real encrypted artifact
/// and an independently computed approval digest; normal tests do not need a legacy checkout.
#[sqlx::test(migrations = false)]
#[ignore = "requires acceptance/migration synthetic artifact replay harness"]
async fn phase7_migration_artifact_to_target(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_tenancy::migration::{ImportStage, MigrationError, SyntheticImporter};
    use kn_migrate_from_kelta::synthetic_target::{Approval, load_plan};
    use std::path::PathBuf;

    let artifact = PathBuf::from(std::env::var("KN_MIGRATION_SYNTHETIC_ARTIFACT").unwrap());
    let key = PathBuf::from(std::env::var("KN_MIGRATION_SYNTHETIC_KEY").unwrap());
    let commitment = std::env::var("KN_MIGRATION_SYNTHETIC_COMMITMENT").unwrap();
    let manifest_digest: [u8; 32] = (0..32)
        .map(|n| u8::from_str_radix(&commitment[n * 2..n * 2 + 2], 16).unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let expected: Value = serde_json::from_str(&std::env::var("KN_MIGRATION_SYNTHETIC_EXPECTED").unwrap()).unwrap();
    let f = Fixture::new(pool, connect).await;
    let target_fixture = phase7_test_plan(&f, "unused-fixture").await;
    let approval = |digest| Approval {
        manifest_digest: digest,
        target_schema_digest: target_fixture.target_schema_digest,
        target: target_fixture.target.clone(),
    };
    let source_tag = "migration-source/v227-8c7ea76";
    assert!(load_plan(&artifact, &key, source_tag, "migration-alpha", approval([0; 32])).is_err());
    assert!(load_plan(&artifact, &key, source_tag, "migration-beta", approval(manifest_digest)).is_err());
    let plan = load_plan(
        &artifact,
        &key,
        source_tag,
        "migration-alpha",
        approval(manifest_digest),
    )
    .unwrap();
    assert_eq!(plan.run.to_string(), expected["runId"]);
    assert_eq!(plan.tenant.target.to_string(), expected["tenantId"]);
    assert_eq!(plan.collections.len(), 3);
    for collection in &plan.collections {
        assert_eq!(
            collection.identity.target.to_string(),
            expected["collectionIds"][&collection.name]
        );
        for field in &collection.fields {
            assert_eq!(
                field.identity.target.to_string(),
                expected["fieldIds"][&collection.name][&field.name]
            );
        }
        for record in &collection.records {
            assert_eq!(
                record.identity.target.to_string(),
                expected["recordIds"][&collection.name][record.values["label"].as_str().unwrap()]
            );
        }
    }
    let original = plan.collections.iter().find(|c| c.name == "fixture_records").unwrap();
    let related = plan.collections.iter().find(|c| c.name == "fixture_related").unwrap();
    let empty = plan.collections.iter().find(|c| c.name == "fixture_empty").unwrap();
    assert_eq!((original.fields.len(), original.records.len()), (9, 3));
    assert_eq!((related.fields.len(), related.records.len()), (2, 2));
    assert_eq!((empty.fields.len(), empty.records.len()), (1, 0));
    assert_ne!(original.prefix, related.prefix);
    assert_ne!(related.prefix, empty.prefix);
    for field in &original.fields {
        assert_eq!(field.required, field.name == "label");
    }
    let alpha = original.records.iter().find(|r| r.values["label"] == "alpha").unwrap();
    let beta = original.records.iter().find(|r| r.values["label"] == "beta").unwrap();
    let nulls = original.records.iter().find(|r| r.values["label"] == "nulls").unwrap();
    let related_alpha = related
        .records
        .iter()
        .find(|r| r.values["label"] == "related-alpha")
        .unwrap();
    let related_beta = related
        .records
        .iter()
        .find(|r| r.values["label"] == "related-beta")
        .unwrap();
    // Same raw legacy ID occurs in these different physical tables, but the authenticated
    // collection correspondence and scoped source identities must keep their targets distinct.
    assert_ne!(alpha.identity.target, related_alpha.identity.target);
    assert_ne!(alpha.identity.source_digest, related_alpha.identity.source_digest);
    assert_eq!(alpha.values["related_record"], json!(related_alpha.identity.target));
    assert_eq!(beta.values["related_record"], json!(related_beta.identity.target));
    assert_eq!(related_alpha.values["back_record"], json!(alpha.identity.target));
    assert_eq!(related_beta.values["back_record"], json!(beta.identity.target));
    assert_eq!(
        original
            .fields
            .iter()
            .find(|f| f.name == "related_record")
            .unwrap()
            .reference_collection,
        Some(related.identity.target)
    );
    assert_eq!(
        related
            .fields
            .iter()
            .find(|f| f.name == "back_record")
            .unwrap()
            .reference_collection,
        Some(original.identity.target)
    );
    assert_eq!(alpha.values["wide_number"], json!(9_007_199_254_740_993_i64));
    assert_eq!(beta.values["wide_number"], json!(i64::MIN));
    assert_eq!(alpha.values["ratio"], json!("-9999.9999"));
    assert_eq!(beta.values["ratio"], json!("12.3400"));
    assert_eq!(alpha.values["observed_on"], json!("2024-02-29"));
    assert_eq!(alpha.values["observed_at"], json!("2026-01-02T03:04:05.123456Z"));
    assert_eq!(beta.values["observed_at"], json!("2026-01-04T05:06:07.654321Z"));
    assert_eq!(alpha.values["parent_record"], json!(beta.identity.target));
    assert_eq!(beta.values["parent_record"], json!(alpha.identity.target));
    assert_eq!(alpha.values["score"], json!(0.125));
    assert_eq!(beta.values["score"], json!(-2.5));
    assert_eq!(alpha.values["flag"], json!(true));
    assert_eq!(beta.values["flag"], json!(false));
    for field in original.fields.iter().filter(|field| field.name != "label") {
        assert_eq!(nulls.values[&field.name], Value::Null);
    }
    assert_eq!(alpha.provenance.created_at, "2026-01-01T00:00:00.123456Z");
    assert_eq!(alpha.provenance.updated_at, "2026-01-02T00:00:00.654321Z");
    assert_eq!(
        json!(alpha.provenance.created_by),
        expected["actorDigests"]["fixture_records"]["alpha"]["createdBy"]
    );
    assert_eq!(
        json!(alpha.provenance.updated_by),
        expected["actorDigests"]["fixture_records"]["alpha"]["updatedBy"]
    );
    assert_eq!(alpha.provenance.created_by, alpha.provenance.updated_by);
    assert!(beta.provenance.created_by.is_none());

    let importer = || {
        SyntheticImporter::new(
            f.db.clone(),
            f.pipeline.clone(),
            f.provisioner.clone(),
            f.emitter.clone(),
        )
    };
    let mut wrong_target = plan.clone();
    wrong_target.target.database_oid = "0".into();
    assert!(matches!(
        importer().provision(&wrong_target).await,
        Err(MigrationError::Commitment)
    ));
    assert_eq!(importer().provision(&plan).await.unwrap(), ImportStage::Provisioned);
    assert_eq!(importer().map(&plan).await.unwrap(), ImportStage::Mapped);
    let restarted = load_plan(
        &artifact,
        &key,
        source_tag,
        "migration-alpha",
        approval(manifest_digest),
    )
    .unwrap();
    assert_eq!(restarted, plan);
    assert_eq!(importer().map(&restarted).await.unwrap(), ImportStage::Mapped);
    assert_eq!(importer().verify(&restarted).await.unwrap(), ImportStage::Verified);
    assert!(matches!(importer().activate(), Err(MigrationError::ActivationBlocked)));
    let mut conn = f.tdb.admin().await;
    let (status, admins, receipts): (String,i64,i64) = sqlx::query_as(
        "SELECT status,(SELECT count(*) FROM platform_user WHERE tenant_id=$1 AND user_type='INTERNAL'),(SELECT count(*) FROM legacy_migration_identity WHERE tenant_id=$1) FROM tenant WHERE id=$1")
        .bind(plan.tenant.target).fetch_one(&mut conn).await.unwrap();
    assert_eq!((status.as_str(), admins, receipts), ("PROVISIONING", 0, 21));
    // Use the actual target checked pipeline to change a valid cross-collection link and prove
    // independent verification detects the incorrect value even though counts still match.
    let scope = f.scope(TenantId::from_uuid(plan.tenant.target).unwrap()).await;
    for (target_id, must_match) in [
        (related_beta.identity.target, false),
        (related_alpha.identity.target, true),
    ] {
        let mut tx =
            f.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let definition = core_storage::definition::load_one(&mut tx, original.identity.target)
            .await
            .unwrap()
            .unwrap();
        let collection = definition.resolve(f.pipeline.registry()).unwrap();
        let written = f
            .pipeline
            .update(
                &mut Tx::Tenant(&mut tx),
                &Request::testing(&PROVISIONING, None, None),
                &collection,
                alpha.identity.target,
                record(json!({"related_record":target_id})),
            )
            .await
            .unwrap();
        f.emitter.outbox().commit(tx, written.pending).await.unwrap();
        if must_match {
            assert_eq!(importer().verify(&plan).await.unwrap(), ImportStage::Verified);
        } else {
            assert!(matches!(importer().verify(&plan).await, Err(MigrationError::Readback)));
        }
    }
    // Mutating target receipt provenance must invalidate independent verification.
    sqlx::query("UPDATE legacy_migration_identity SET source_provenance = jsonb_set(source_provenance,'{created_at}',to_jsonb('2020-01-01T00:00:00Z'::text)) WHERE tenant_id=$1 AND target_id=$2")
        .bind(plan.tenant.target).bind(alpha.identity.target).execute(&mut conn).await.unwrap();
    assert!(matches!(
        importer().verify(&restarted).await,
        Err(MigrationError::Readback)
    ));
}

/// Authenticated source artifacts with dangling lookups or unsupported metadata are refused
/// before the target importer receives a plan. The dedicated fixture runner invokes this test.
#[test]
#[ignore = "requires acceptance/migration synthetic artifact replay harness"]
fn phase7_migration_rejects_physical_artifact() {
    use core_tenancy::migration::TargetIdentity;
    use kn_migrate_from_kelta::synthetic_target::{Approval, load_plan};
    use std::path::PathBuf;
    let artifact = PathBuf::from(std::env::var("KN_MIGRATION_SYNTHETIC_ARTIFACT").unwrap());
    let key = PathBuf::from(std::env::var("KN_MIGRATION_SYNTHETIC_KEY").unwrap());
    let commitment = std::env::var("KN_MIGRATION_SYNTHETIC_COMMITMENT").unwrap();
    let manifest_digest = (0..32)
        .map(|n| u8::from_str_radix(&commitment[n * 2..n * 2 + 2], 16).unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let approval = Approval {
        manifest_digest,
        target_schema_digest: [1; 32],
        target: TargetIdentity {
            system_identifier: "1".into(),
            database_oid: "2".into(),
            database_name: "negative-fixture".into(),
        },
    };
    assert!(
        load_plan(
            &artifact,
            &key,
            "migration-source/v227-8c7ea76",
            "migration-alpha",
            approval
        )
        .is_err()
    );
}

// The identity test is a separate synthetic target stage, independent of typed records.
#[path = "it/identity_migration.rs"]
mod identity_migration;
mod provision_cost;
