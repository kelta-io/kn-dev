//! Integration tests of the settings slice (spec p1/04 §6): a migrated database with core's
//! package installed in two tenants, the write paths, the hooks, the API over HTTP, and core
//! processes on NATS where events travel.

#![allow(clippy::unwrap_used)]

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_metadata::hooks::{HookContext, Hooks};
use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request, WriteError};
use core_model::SystemCollectionRegistry;
use core_outbox::Emitter;
use core_settings::api::{ApiState, PrincipalSource, Refusal, RequestHead};
use core_settings::authz::{Principal, VIEW_SETUP};
use core_settings::internal::LayersState;
use core_settings::{SettingsFailure, SettingsService, Target};
use futures::future::BoxFuture;
use kn_config::{Live, Secret};
use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions, SchemaName, TenantId, TenantScope};
use kn_nats::config::ConfigChange;
use kn_nats::testing::config_delivery;
use kn_service::Routes;
use kn_service::{Exit, Process, Service, SignalSender, Signals, Timings};
use kn_settings::{
    DEFAULT_WRITE_PERMISSION, HttpLayers, Registry, SETTING_PLATFORM_VALUES, SETTING_VALUES, Settings, SourceDoc, View,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::testing::{INTERNAL_TOKEN, Running, migrated_with, sqlstate, tenant_and_user};

/// A client setting every scope may hold (default 20, minimum 1).
const PAGE: &str = "query.page-size.default";
/// An admin setting of the platform and tenant scopes (default `UTC`).
const ZONE: &str = "users.timezone.default";
/// An admin setting of the platform and tenant scopes (default `en_US`).
const LOCALE: &str = "users.locale.default";
/// A protected tenant setting.
const TENANT_TIMEOUT: &str = "db.tenant-tx.statement-timeout-ms";
/// A platform-exposure setting.
const VALUE_MAX: &str = "settings.value-max-bytes";

/// Settings over `db`, their tenant scopes from a tenant registry of their own.
fn over(db: &Db) -> Settings {
    super::over(db, &core_tenancy::TenantRegistry::new(db.clone()))
}

/// Core's config dispatcher, with a tenant registry and a user-collection registry of its own.
fn dispatcher(db: &Db, settings: &Settings) -> core_events::ConfigDispatcher {
    let tenants = core_tenancy::TenantRegistry::new(db.clone());
    let collections = core_storage::UserCollections::new(
        db.clone(),
        std::sync::Arc::new(crate::collections::Scopes(tenants.clone())),
    );
    super::dispatcher(settings, &tenants, &collections)
}

/// Two tenants with core's package, settings loaded from the database, and the write service.
struct Fixture {
    tdb: TestDatabase,
    db: Db,
    settings: Settings,
    registry: Arc<SystemCollectionRegistry>,
    service: SettingsService,
    a: TenantScope,
    b: TenantScope,
    /// An `ACTIVE` System Administrator of `a`, and of `b`: the pipeline's `collection-permission`
    /// stage reads a writing user's permissions from the database (spec p1/08 C34).
    admin_a: Uuid,
    admin_b: Uuid,
}

async fn emitter(db: &Db) -> Emitter {
    crate::testing::emitter_on(db).await
}

async fn pipeline(db: &Db, registry: &Arc<SystemCollectionRegistry>, settings: &Settings) -> Pipeline {
    let hooks = crate::wiring::hooks(registry, settings, &crate::testing::grants_on(db)).unwrap();
    Pipeline::new(registry.clone(), Arc::new(hooks), emitter(db).await)
}

/// A new `PROFESSIONAL` tenant with core's package installed (as slice p1/06 will provision it).
async fn add_tenant(db: &Db, registry: &Arc<SystemCollectionRegistry>, slug: &str) -> TenantScope {
    let id = TenantId::generate();
    let schema = format!("t_{slug}");
    let mut tx = crate::testing::security_fixture_tx(db, &[id]).await;
    sqlx::query("INSERT INTO tenant(id,slug,data_schema,name,edition,status,updated_at) VALUES($1,$2,$3,$4,'PROFESSIONAL','ACTIVE',now())").bind(id.as_uuid()).bind(slug).bind(&schema).bind(format!("Tenant {slug}")).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let loader = Loader::new(registry.clone(), emitter(db).await);
    let mut tx = db.begin_platform("package-install").await.unwrap();
    let pending = loader.install(&mut tx, id, &mut Vec::new()).await.unwrap();
    emitter(db).await.outbox().commit_platform(tx, pending).await.unwrap();
    scope_of(id, slug)
}

/// An `ACTIVE` user of `tenant` with the package's System Administrator profile.
async fn add_admin(tdb: &TestDatabase, tenant: &TenantScope) {
    let id = Uuid::now_v7();
    let tenant_id = tenant.id();
    let tenant_id = tenant_id.as_uuid();
    let db = tdb.db();
    let mut tx = crate::testing::security_fixture_tx(&db, &[tenant.id()]).await;
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,$3,'INTERNAL','ACTIVE',now())").bind(id).bind(tenant_id).bind(ADMIN_EMAIL).execute(tx.conn()).await.unwrap();
    // Kn-dev spec p9/02 C2: the profile is the root assignment's.
    sqlx::query("SELECT kn_test.root_profile($2, $1, (SELECT p.id FROM profile p WHERE p.tenant_id=$2 AND p.name='System Administrator'))").bind(id).bind(tenant_id).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
}

/// The admins' email, in both tenants.
const ADMIN_EMAIL: &str = "admin@example.test";

/// The scope of the tenant `slug` [`add_tenant`] made.
fn scope_of(id: TenantId, slug: &str) -> TenantScope {
    TenantScope::new(id, SchemaName::parse(&format!("t_{slug}")).unwrap())
}

/// A migrated database with `alpha` and `beta` and their admins: a copy of one template.
async fn provisioned(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    migrated_with(pool, connect, "settings::it two tenants", async |tdb| {
        let db = tdb.db();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        for slug in ["alpha", "beta"] {
            let tenant = add_tenant(&db, &registry, slug).await;
            add_admin(tdb, &tenant).await;
        }
        // The installs' own versions and events are not what the tests count.
        let mut admin = tdb.admin().await;
        sqlx::raw_sql("DELETE FROM outbox; DELETE FROM platform_outbox; DELETE FROM record_version")
            .execute(&mut admin)
            .await
            .unwrap();
    })
    .await
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = provisioned(pool, connect).await;
        let db = tdb.db();
        let settings = over(&db);
        Self::with(tdb, db, settings).await
    }

    /// The fixture on `db` and `settings` (not loaded yet).
    async fn with(tdb: TestDatabase, db: Db, settings: Settings) -> Self {
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let (a, admin_a) = tenant_and_user(&tdb, "alpha", ADMIN_EMAIL).await;
        let (b, admin_b) = tenant_and_user(&tdb, "beta", ADMIN_EMAIL).await;
        let (a, b) = (scope_of(a, "alpha"), scope_of(b, "beta"));
        settings.load().await.unwrap();
        let service = SettingsService::new(
            db.clone(),
            settings.clone(),
            pipeline(&db, &registry, &settings).await,
            dispatcher(&db, &settings),
        );
        Self {
            tdb,
            db,
            settings,
            registry,
            service,
            a,
            b,
            admin_a,
            admin_b,
        }
    }

    /// The System Administrator of `tenant` (`a` or `b`) as a writing user.
    fn user_of(&self, tenant: &TenantScope) -> Actor {
        let user_id = if tenant.id() == self.b.id() {
            self.admin_b
        } else {
            self.admin_a
        };
        Actor::User {
            tenant_id: tenant.id(),
            user_id,
            via: None,
            credential: Default::default(),
        }
    }

    async fn view(&self, tenant: &TenantScope) -> View {
        self.settings.tenant(tenant.id()).await.unwrap()
    }

    async fn put(&self, actor: &Actor, key: &str, target: Target, value: Value) {
        self.service.put(actor, None, key, &target, value).await.unwrap();
    }

    /// `count(*)` of a query as the superuser.
    async fn count(&self, sql: &'static str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap()
    }
}

fn operator(home: &TenantScope) -> Actor {
    Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: home.id(),
    }
}

fn source(view: &View, key: &str) -> &'static str {
    SourceDoc::from(view.effective(key).unwrap().source).scope
}

/// Waits until `check` holds, at most `budget`; answers how long it took.
async fn within<F, Fut>(budget: Duration, what: &str, mut check: F) -> Duration
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let started = Instant::now();
    loop {
        if check().await {
            return started.elapsed();
        }
        assert!(started.elapsed() < budget, "{what}: not within {budget:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = provisioned(pool, connect).await;
    for slug in ["alpha", "beta"] {
        tenant_and_user(&tdb, slug, ADMIN_EMAIL).await;
    }
}

/// R4: a tenant's snapshot holds only its own values, read in its own transaction.
#[sqlx::test(migrations = false)]
async fn snapshot_never_crosses_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.put(&f.user_of(&f.a), PAGE, Target::Tenant(f.a.clone()), json!(50))
        .await;

    let (a, b) = (f.view(&f.a).await, f.view(&f.b).await);
    assert_eq!((a.u64_or(PAGE, 0), source(&a, PAGE)), (50, "tenant"));
    assert_eq!((b.u64_or(PAGE, 0), source(&b, PAGE)), (20, "default"));
    assert_eq!(a.snapshot().map(|s| s.tenant()), Some(f.a.id()));
    assert_eq!(b.snapshot().map(|s| s.tenant()), Some(f.b.id()));

    let layer = core_settings::layers::load_tenant(&f.db, &f.b).await.unwrap();
    assert_eq!(layer.tenant_id, f.b.id().as_uuid());
    assert!(layer.values.is_empty(), "{:?}", layer.values);
    // With RLS off, the explicit predicate alone isolates (spec p1/02 R9).
    for (scope, values) in [(&f.a, 1), (&f.b, 0)] {
        let tx = kn_db::testing::predicate_only_tx(&f.db, scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let layer = core_settings::layers::read_tenant(tx).await.unwrap();
        assert_eq!(layer.values.len(), values, "predicate only");
        assert_eq!(layer.edition.as_deref(), Some("PROFESSIONAL"));
    }
    let mut tx = f.db.begin_tenant(&f.b, kn_db::NodeBinding::root("test")).await.unwrap();
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM setting_value")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(seen, 0, "b's transaction sees none of a's rows");
    tx.rollback().await.unwrap();
}

/// C9: a tenant value, its version and its `ConfigChanged` commit in one `TenantTx`; a refused
/// value writes none of them.
#[sqlx::test(migrations = false)]
async fn write_version_and_outbox_row_commit_together(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let actor = f.user_of(&f.a);
    let rows = || async {
        (
            f.count("SELECT count(*) FROM setting_value").await,
            f.count("SELECT count(*) FROM record_version").await,
            f.count("SELECT count(*) FROM outbox WHERE kind LIKE 'kn.config.setting-values.changed.%'")
                .await,
        )
    };
    let refused = f
        .service
        .put(&actor, None, PAGE, &Target::Tenant(f.a.clone()), json!(0))
        .await;
    assert!(matches!(refused, Err(SettingsFailure::Invalid { .. })), "{refused:?}");
    assert_eq!(rows().await, (0, 0, 0));

    f.service
        .put(&actor, Some("req-1"), PAGE, &Target::Tenant(f.a.clone()), json!(50))
        .await
        .unwrap();
    f.put(&actor, PAGE, Target::Tenant(f.a.clone()), json!(60)).await;
    assert_eq!(rows().await, (1, 2, 2));

    let mut admin = f.tdb.admin().await;
    let versions: Vec<i32> = sqlx::query_scalar("SELECT version_number FROM record_version ORDER BY version_number")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    let payloads: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM outbox WHERE kind LIKE 'kn.config.%' ORDER BY created_at, seq")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    let events: Vec<Value> = payloads.iter().map(|p| serde_json::from_slice(p).unwrap()).collect();
    assert_eq!(versions, [1, 2]);
    let carried: Vec<(Value, Value, Value)> = events
        .iter()
        .map(|e| {
            (
                e["payload"]["version"].clone(),
                e["payload"]["change"].clone(),
                e["tenantId"].clone(),
            )
        })
        .collect();
    let tenant = json!(f.a.id().as_uuid());
    assert_eq!(
        carried,
        [
            (json!(1), json!("created"), tenant.clone()),
            (json!(2), json!("updated"), tenant)
        ]
    );
    assert_eq!(events[0]["correlationId"], "req-1");
    assert_eq!(
        f.view(&f.a).await.u64_or(PAGE, 0),
        60,
        "the writer reads its write (R9)"
    );
}

/// Spec p2/20 X04: a platform value is a catalog write, so it waits for an export's SHARE lock.
#[sqlx::test(migrations = false)]
async fn a_platform_value_waits_for_an_export(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let actor = operator(&f.a);
    let mut admin = f.tdb.admin().await;
    let mut export = sqlx::Connection::begin(&mut admin).await.unwrap();
    sqlx::query("LOCK TABLE ONLY public.kn_export_catalog_guard IN SHARE MODE")
        .execute(&mut *export)
        .await
        .unwrap();
    let blocked = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        f.put(&actor, PAGE, Target::Platform, json!(30)),
    )
    .await;
    assert!(blocked.is_err(), "the write waits for the export");
    export.rollback().await.unwrap();
    f.put(&actor, PAGE, Target::Platform, json!(30)).await;
}

/// C9, Q24, Q25: a platform or tier value and its platform `ConfigChanged` commit in one
/// `PlatformTx`, with no version.
#[sqlx::test(migrations = false)]
async fn platform_value_and_platform_event_commit_together(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // Migrate's own platform events (the package's content, spec p2/06's seeded tier values
    // among them) come first.
    let before = f.count("SELECT count(*) FROM platform_outbox").await as usize;
    let actor = operator(&f.a);
    f.put(&actor, PAGE, Target::Platform, json!(30)).await;
    f.put(&actor, PAGE, Target::Platform, json!(31)).await;
    f.put(&actor, PAGE, Target::Tier("enterprise".into()), json!(100)).await;

    let mut admin = f.tdb.admin().await;
    let stored: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT v.scope, t.code, v.value::text FROM setting_platform_value v \
         LEFT JOIN tier t ON t.id = v.tier_id WHERE v.key = $1 ORDER BY v.scope",
    )
    .bind(PAGE)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        stored,
        [
            ("platform".to_owned(), None, "31".to_owned()),
            ("tier".to_owned(), Some("ENTERPRISE".to_owned()), "100".to_owned())
        ]
    );
    assert_eq!(f.settings.platform().u64_or(PAGE, 0), 31, "echoed to the writer (R9)");

    f.service.delete(&actor, None, PAGE, &Target::Platform).await.unwrap();
    f.service.delete(&actor, None, PAGE, &Target::Platform).await.unwrap();
    let events: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT kind, payload FROM platform_outbox ORDER BY created_at, seq")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    let seen: Vec<(String, Value, Value, Value)> = events[before..]
        .iter()
        .map(|(kind, payload)| {
            let e: Value = serde_json::from_slice(payload).unwrap();
            (
                kind.clone(),
                e["payload"]["change"].clone(),
                e["payload"]["version"].clone(),
                e["tenantId"].clone(),
            )
        })
        .collect();
    let event = |change: &str| {
        (
            "kn.config.setting-platform-values.changed".to_owned(),
            json!(change),
            Value::Null,
            Value::Null,
        )
    };
    assert_eq!(
        seen,
        [event("created"), event("updated"), event("created"), event("deleted")],
        "a second delete finds nothing and sends nothing (C13)"
    );
    assert_eq!(f.count("SELECT count(*) FROM record_version").await, 0);
    assert_eq!(f.count("SELECT count(*) FROM outbox").await, 0);
    assert_eq!(f.settings.platform().u64_or(PAGE, 0), 20);
}

/// R5, Q28: the four tiers are rows, and the default tier follows its setting.
#[sqlx::test(migrations = false)]
async fn four_tiers_seeded_as_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut admin = f.tdb.admin().await;
    let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM tier ORDER BY code")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(codes, ["ENTERPRISE", "FREE", "PROFESSIONAL", "UNLIMITED"]);
    let registry = f.settings.registry();
    let mut loaded: Vec<&str> = registry.tiers().iter().map(|t| t.code.as_str()).collect();
    loaded.sort_unstable();
    assert_eq!(loaded, codes);
    assert_eq!(registry.default_tier().map(|t| t.code.as_str()), Some("PROFESSIONAL"));
    assert_eq!(f.view(&f.a).await.tier().map(|t| t.code.as_str()), Some("PROFESSIONAL"));
}

/// C10: an edition change reaches the settings as a `tenants` `ConfigChanged`, which drops the
/// tenant's snapshot; the next read resolves through the new tier. An edition that names no
/// tier is refused (the `tenants` validator).
#[sqlx::test(migrations = false)]
async fn edition_change_drops_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.put(&operator(&f.a), PAGE, Target::Tier("ENTERPRISE".into()), json!(100))
        .await;
    assert_eq!(f.view(&f.a).await.u64_or(PAGE, 0), 20);
    assert!(f.settings.cached_tenant(f.a.id()).is_some());

    let pipeline = pipeline(&f.db, &f.registry, &f.settings).await;
    let tenants = f.registry.get("tenants").unwrap();
    let actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
    let request = Request::testing(&actor, None, None);
    let edition = |code: &str| {
        let mut body = Record::new();
        body.insert("edition".into(), json!(code));
        body
    };
    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let refused = pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            tenants,
            f.a.id().as_uuid(),
            edition("GOLD"),
        )
        .await;
    match refused {
        Err(WriteError::Validation(errors)) => {
            let codes: Vec<(Option<String>, &str)> = errors.iter().map(|e| (e.field.clone(), e.code())).collect();
            assert_eq!(codes, [(Some("edition".to_owned()), "enum")]);
        }
        other => panic!("GOLD was not refused: {other:?}"),
    }
    tx.rollback().await.unwrap();

    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let written = pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            tenants,
            f.a.id().as_uuid(),
            edition("ENTERPRISE"),
        )
        .await
        .unwrap();
    let receipts = pipeline.emitter().outbox().commit(tx, written.pending).await.unwrap();
    let dispatcher = dispatcher(&f.db, &f.settings);
    for receipt in &receipts {
        dispatcher.echo(receipt).await.unwrap();
    }
    assert!(f.settings.cached_tenant(f.a.id()).is_none(), "the snapshot is dropped");
    let a = f.view(&f.a).await;
    assert_eq!(a.tier().map(|t| t.code.as_str()), Some("ENTERPRISE"));
    assert_eq!((a.u64_or(PAGE, 0), source(&a, PAGE)), (100, "tier"));
    assert_eq!(f.view(&f.b).await.u64_or(PAGE, 0), 20, "b keeps its tier");
}

/// P2/06: every code accepted by the tier API can be assigned to a tenant's edition.
#[sqlx::test(migrations = false)]
async fn maximum_length_tier_code_is_assignable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = Api::serve(&f).await;
    let code = format!("T{}", "X".repeat(63));
    let body =
        |value: &str| json!({"data":{"type":"tiers","attributes":{"code":value,"label":"Boundary tier"}}}).to_string();
    let (status, response) = api
        .call(Method::POST, "/api/admin/tiers", Some("operator"), Some(body(&code)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{response}");
    let (status, _) = api
        .call(
            Method::POST,
            "/api/admin/tiers",
            Some("operator"),
            Some(body(&format!("{code}X"))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "65-character codes remain invalid");

    let pipeline = pipeline(&f.db, &f.registry, &f.settings).await;
    let actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
    let request = Request::testing(&actor, None, None);
    let mut record = Record::new();
    record.insert("edition".into(), json!(code));
    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let written = pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            f.registry.get("tenants").unwrap(),
            f.a.id().as_uuid(),
            record,
        )
        .await
        .unwrap();
    let receipts = pipeline.emitter().outbox().commit(tx, written.pending).await.unwrap();
    for receipt in &receipts {
        dispatcher(&f.db, &f.settings).echo(receipt).await.unwrap();
    }
    let mut tx =
        f.db.begin_tenant_read(&f.a, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let stored: String = sqlx::query_scalar("SELECT edition FROM tenant WHERE id = $1")
        .bind(f.a.id().as_uuid())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(stored, code);
    assert_eq!(f.view(&f.a).await.tier().map(|tier| tier.code.clone()), Some(code));
    assert_eq!(
        f.view(&f.b).await.tier().map(|tier| tier.code.as_str()),
        Some("PROFESSIONAL")
    );
    api.stop().await;
}

/// C11: a write whose event is lost (straight to the tables) shows after the backstop period.
#[sqlx::test(migrations = false)]
async fn ttl_backstop_reloads_after_lost_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (_server, nats) = crate::testing::nats().await;
    assert_eq!(f.view(&f.a).await.get::<String>(ZONE).unwrap(), "UTC");
    assert_eq!(super::backstop(&f.settings).get(), Duration::from_secs(600));

    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES ($1, 'platform', 'cache.backstop-ttl-seconds', '120', now())",
    )
    .bind(Uuid::now_v7())
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
         VALUES ($1, $2, 'tenant', 'users.timezone.default', '\"Europe/Amsterdam\"', now())",
    )
    .bind(Uuid::now_v7())
    .bind(f.a.id().as_uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(f.view(&f.a).await.get::<String>(ZONE).unwrap(), "UTC", "cached");

    let cancel = CancellationToken::new();
    let subscription = dispatcher(&f.db, &f.settings)
        .subscribe(&nats, "test-backstop", super::broadcast(&f.settings), &cancel)
        .await
        .unwrap()
        .with_backstop(Duration::from_millis(200));
    let run = tokio::spawn(subscription.run(cancel.clone()));
    // A reload flushes the tenants, then reloads the platform registry: the tenant value can show
    // first, so the check waits for both.
    within(
        Duration::from_secs(5),
        "the backstop reload and its live period",
        || async {
            f.view(&f.a).await.get::<String>(ZONE).ok().as_deref() == Some("Europe/Amsterdam")
                && super::backstop(&f.settings).get() == Duration::from_secs(120)
        },
    )
    .await;
    cancel.cancel();
    run.await.unwrap();
}

/// R8, C16: a write reaches two other core processes within the 1 s budget, through the
/// outbox, the relay and `KN_CONFIG`; so does a delete and a platform value.
#[sqlx::test(migrations = false)]
async fn two_instances_see_write_within_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    const BUDGET: Duration = Duration::from_secs(1);
    let f = Fixture::new(pool, connect).await;
    let (_server, nats) = crate::testing::nats().await;
    let (one, two) = (over(&f.db), over(&f.db));
    let first = Running::start_with(f.tdb.db(), nats.clone(), one.clone()).await;
    let second = Running::start_with(f.tdb.db(), nats.clone(), two.clone()).await;
    first.wait_ready().await;
    second.wait_ready().await;
    let page = |s: &Settings| {
        let s = s.clone();
        let tenant = f.a.id();
        async move { s.tenant(tenant).await.unwrap().u64_or(PAGE, 0) }
    };
    for s in [&one, &two] {
        assert_eq!(page(s).await, 20, "each holds a's snapshot");
    }

    let actor = f.user_of(&f.a);
    f.put(&actor, PAGE, Target::Tenant(f.a.clone()), json!(50)).await;
    for s in [&one, &two] {
        within(BUDGET, "the tenant write", || async { page(s).await == 50 }).await;
    }
    f.service
        .delete(&actor, None, PAGE, &Target::Tenant(f.a.clone()))
        .await
        .unwrap();
    for s in [&one, &two] {
        within(BUDGET, "the tenant delete", || async { page(s).await == 20 }).await;
    }
    f.put(&operator(&f.a), PAGE, Target::Platform, json!(30)).await;
    for s in [&one, &two] {
        within(BUDGET, "the platform write", || async {
            s.platform().u64_or(PAGE, 0) == 30
        })
        .await;
    }
    assert_eq!(first.stop().await, Exit::Clean);
    assert_eq!(second.stop().await, Exit::Clean);
}

/// R8: a slow unrelated configuration handler cannot delay a committed settings
/// change. Run the real settings tasks on the receiving replica and keep the
/// ordinary dispatcher blocked until tenant writes, deletes and platform writes
/// have reached that replica through the outbox and JetStream.
#[sqlx::test(migrations = false)]
async fn settings_converge_while_the_primary_config_handler_is_blocked(pool: PgPoolOptions, connect: PgConnectOptions) {
    const BUDGET: Duration = Duration::from_secs(1);
    let f = Fixture::new(pool, connect).await;
    let (_server, nats) = crate::testing::nats().await;
    let writer = Running::start(f.tdb.db(), nats.clone()).await;
    writer.wait_ready().await;

    let tenants = core_tenancy::TenantRegistry::new(f.db.clone());
    let settings = super::over(&f.db, &tenants);
    let collections =
        core_storage::UserCollections::new(f.db.clone(), Arc::new(crate::collections::Scopes(tenants.clone())));
    let quotas = core_settings::quota::Quotas::new(f.db.clone(), settings.clone());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = CancellationToken::new();
    let _release_on_exit = release.clone().drop_guard();
    let primary = super::dispatcher(&settings, &tenants, &collections).on("settings-backlog-test", {
        let entered = entered.clone();
        let release = release.clone();
        move |_| {
            let entered = entered.clone();
            let release = release.clone();
            async move {
                entered.notify_one();
                release.cancelled().await;
                Ok(())
            }
        }
    });
    let (load, events) = super::tasks(nats, settings.clone(), tenants, collections, quotas, primary);
    let process = Process::new(crate::BUILD)
        .timings(Timings {
            drain_delay: Duration::ZERO,
            ..Timings::default()
        })
        .service(
            Service::new("settings-replica", Routes::new())
                .startup_task(load)
                .background_task(events),
        );
    let ready = process.readiness();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (stop, signals) = Signals::channel();
    let task = tokio::spawn(process.run(vec![listener], signals));
    within(Duration::from_secs(30), "settings replica startup", || async {
        ready.is_ready()
    })
    .await;
    assert_eq!(settings.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 20);

    let emitter = emitter(&f.db).await;
    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let pending = core_events::emit_config_changed(
        &emitter,
        &mut tx,
        &kn_nats::EventContext::default(),
        core_events::ConfigChanged {
            collection: "settings-backlog-test".into(),
            record_id: Uuid::now_v7(),
            change: ConfigChange::Updated,
            version: None,
            changed_fields: Vec::new(),
            parents: Default::default(),
        },
    )
    .await
    .unwrap();
    emitter.outbox().commit(tx, vec![pending]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();

    let actor = f.user_of(&f.a);
    f.put(&actor, PAGE, Target::Tenant(f.a.clone()), json!(50)).await;
    within(BUDGET, "tenant write behind blocked metadata", || async {
        settings.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0) == 50
    })
    .await;
    f.service
        .delete(&actor, None, PAGE, &Target::Tenant(f.a.clone()))
        .await
        .unwrap();
    within(BUDGET, "tenant delete behind blocked metadata", || async {
        settings.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0) == 20
    })
    .await;
    f.put(&operator(&f.a), PAGE, Target::Platform, json!(30)).await;
    within(BUDGET, "platform write behind blocked metadata", || async {
        settings.platform().u64_or(PAGE, 0) == 30
    })
    .await;
    assert!(!release.is_cancelled(), "the primary handler must still be blocked");

    release.cancel();
    stop.send();
    assert_eq!(task.await.unwrap(), Exit::Clean);
    assert_eq!(writer.stop().await, Exit::Clean);
}

/// C16: a cold tenant snapshot of 1,000 values loads within 20 ms at p99.
#[sqlx::test(migrations = false)]
async fn cold_load_p99(pool: PgPoolOptions, connect: PgConnectOptions) {
    const SAMPLES: usize = 100;
    let f = Fixture::new(pool, connect).await;
    let mut admin = f.tdb.admin().await;
    // Any key: the load reads every row of the tenant.
    sqlx::query(
        "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
         SELECT gen_random_uuid(), $1, 'tenant', 'test.key-' || n, to_jsonb(n), now() \
         FROM generate_series(1, 1000) n",
    )
    .bind(f.a.id().as_uuid())
    .execute(&mut admin)
    .await
    .unwrap();

    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let settings = over(&f.db);
        settings.load().await.unwrap();
        let started = Instant::now();
        let view = settings.tenant(f.a.id()).await.unwrap();
        samples.push(started.elapsed());
        assert_eq!(
            view.snapshot().and_then(|s| s.value("test.key-1000")),
            Some(&json!(1000))
        );
    }
    samples.sort_unstable();
    let p99 = samples[SAMPLES * 99 / 100 - 1];
    eprintln!("cold tenant load p50 {:?} p99 {p99:?}", samples[SAMPLES / 2]);
    assert!(p99 <= Duration::from_millis(20), "p99 {p99:?}");
}

/// C21: `/internal/settings/layers` answers only the internal token, and the kn-settings
/// client resolves over it as core does.
#[sqlx::test(migrations = false)]
async fn internal_layers_requires_internal_auth(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (_server, nats) = crate::testing::nats().await;
    f.put(&f.user_of(&f.a), PAGE, Target::Tenant(f.a.clone()), json!(50))
        .await;
    f.put(&operator(&f.a), PAGE, Target::Platform, json!(30)).await;
    let running = Running::start(f.tdb.db(), nats).await;
    running.wait_ready().await;
    let base = reqwest::Url::parse(&format!("http://{}", running.addr)).unwrap();
    let client = |token: &str| {
        let layers = HttpLayers::new(
            &base,
            Secret::new(token.to_owned()),
            vec!["query.".to_owned()],
            Duration::from_secs(5),
        )
        .unwrap();
        Settings::new(Arc::new(layers), Registry::fallback(Vec::new()))
    };

    let remote = client(INTERNAL_TOKEN);
    remote.load().await.unwrap();
    assert!(remote.registry().definitions().all(|d| d.key.starts_with("query.")));
    assert_eq!(remote.registry().tiers().len(), 4);
    assert_eq!(remote.platform().u64_or(PAGE, 0), 30);
    let (theirs, ours) = (remote.tenant(f.a.id()).await.unwrap(), f.view(&f.a).await);
    assert_eq!(theirs.u64_or(PAGE, 0), 50);
    assert_eq!(
        serde_json::to_value(theirs.chain(PAGE).unwrap()).unwrap(),
        serde_json::to_value(ours.chain(PAGE).unwrap()).unwrap(),
        "one resolver"
    );
    assert!(theirs.definition(ZONE).is_none(), "only the prefixes asked for");

    assert!(client("wrong-token-0123456789abcdef0123").load().await.is_err());
    let url = format!("http://{}{}", running.addr, kn_settings::LAYERS_PATH);
    let http = reqwest::Client::new();
    let status = |request: reqwest::RequestBuilder| async move { request.send().await.unwrap().status() };
    assert_eq!(status(http.get(&url)).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        status(http.get(&url).bearer_auth("wrong")).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(http.get(format!("{url}?tenantId=nope")).bearer_auth(INTERNAL_TOKEN)).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(running.stop().await, Exit::Clean);
}

/// `/internal/settings/layers` on a loopback port over a fixture's database, beside `core`:
/// core's own settings on that pod, loaded once and then changed only by what a test applies, as
/// on a pod whose config handler has not run yet (spec p1/04 §9).
struct LayersEndpoint {
    base: reqwest::Url,
    stop: SignalSender,
    task: JoinHandle<Exit>,
}

impl LayersEndpoint {
    async fn serve(f: &Fixture, core: &Settings) -> Self {
        let state = LayersState::new(
            super::layers(&f.db, &core_tenancy::TenantRegistry::new(f.db.clone())),
            super::request_deadline(core),
            Secret::new(INTERNAL_TOKEN.to_owned()),
        );
        let routes = core_settings::internal::add(Routes::<LayersState>::new()).with_state(state);
        let timings = Timings {
            drain_delay: Duration::ZERO,
            ..Timings::default()
        };
        let process = Process::new(crate::BUILD)
            .timings(timings)
            .service(Service::new("settings-layers", routes));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = reqwest::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let (stop, signals) = Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self { base, stop, task }
    }

    /// The answer for `query.` keys, with `tenant`'s layer when given.
    async fn get(&self, tenant: Option<TenantId>) -> Value {
        let mut url = self.base.join(kn_settings::LAYERS_PATH).unwrap();
        url.query_pairs_mut().append_pair("prefix", "query.");
        if let Some(tenant) = tenant {
            url.query_pairs_mut().append_pair("tenantId", &tenant.to_string());
        }
        let response = reqwest::Client::new()
            .get(url)
            .bearer_auth(INTERNAL_TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
    }

    /// Settings over this endpoint, as kn-identity and kn-edge load theirs.
    fn consumer(&self) -> Settings {
        let layers = HttpLayers::new(
            &self.base,
            Secret::new(INTERNAL_TOKEN.to_owned()),
            vec!["query.".to_owned()],
            Duration::from_secs(5),
        )
        .unwrap();
        Settings::new(Arc::new(layers), Registry::fallback(Vec::new()))
    }

    async fn stop(self) {
        self.stop.send();
        assert_eq!(self.task.await.unwrap(), Exit::Clean);
    }
}

/// Spec p1/04 §9 (2026-11-01): `/internal/settings/layers` reads the database. A platform and a
/// tenant write are in its answer at once, on a core whose registry and tenant snapshot have not
/// seen either event, and the answer has the shape an up-to-date registry gives.
#[sqlx::test(migrations = false)]
async fn internal_layers_answer_a_write_core_has_not_applied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let core = over(&f.db);
    core.load().await.unwrap();
    assert_eq!(core.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 20);
    let endpoint = LayersEndpoint::serve(&f, &core).await;

    f.put(&operator(&f.a), PAGE, Target::Platform, json!(30)).await;
    f.put(&operator(&f.a), PAGE, Target::Tier("enterprise".into()), json!(40))
        .await;
    f.put(&f.user_of(&f.a), PAGE, Target::Tenant(f.a.clone()), json!(50))
        .await;
    assert_eq!(core.platform().u64_or(PAGE, 0), 20, "core's registry is behind");
    assert_eq!(
        core.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0),
        20,
        "core's snapshot of a is behind"
    );

    let answer = endpoint.get(Some(f.a.id())).await;
    // The writer's own settings applied its echoes (R9): the answer an up-to-date registry and
    // snapshot give.
    let prefixes = vec!["query.".to_owned()];
    let mut current = f.settings.registry().to_layers(&prefixes);
    current.tenant = f.view(&f.a).await.snapshot().map(|s| s.to_layer(&prefixes));
    assert_eq!(answer, serde_json::to_value(&current).unwrap());
    let values: Vec<(Value, Value)> = answer["values"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["key"] == PAGE)
        .map(|v| (v["scope"].clone(), v["value"].clone()))
        .collect();
    assert_eq!(values, [(json!("platform"), json!(30)), (json!("tier"), json!(40))]);
    assert_eq!(
        answer["tenant"]["values"],
        json!([{"scope": "tenant", "key": PAGE, "value": 50}])
    );

    let consumer = endpoint.consumer();
    consumer.load().await.unwrap();
    assert_eq!(consumer.platform().u64_or(PAGE, 0), 30);
    assert_eq!(consumer.tenant(f.b.id()).await.unwrap().u64_or(PAGE, 0), 30);
    assert_eq!(consumer.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 50);
    endpoint.stop().await;
}

/// Spec p1/04 §9, the order measured on kn-dev's stack (spec p1/09b follow-up): a consumer
/// applies a `ConfigChanged` before core's registry does, then skips core's later copy of the
/// same event. It still holds the write, for a platform value and for a tenant value.
#[sqlx::test(migrations = false)]
async fn consumer_ahead_of_core_keeps_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let core = over(&f.db);
    core.load().await.unwrap();
    let endpoint = LayersEndpoint::serve(&f, &core).await;
    let consumer = endpoint.consumer();
    consumer.load().await.unwrap();
    assert_eq!(consumer.platform().u64_or(PAGE, 0), 20);
    assert_eq!(consumer.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 20);

    f.put(&operator(&f.a), PAGE, Target::Platform, json!(30)).await;
    let event = config_delivery(SETTING_PLATFORM_VALUES, None, Uuid::now_v7(), ConfigChange::Updated);
    consumer.apply(&event).await.unwrap();
    assert_eq!(core.platform().u64_or(PAGE, 0), 20, "core's registry is behind");
    assert_eq!(consumer.platform().u64_or(PAGE, 0), 30, "the consumer read the write");
    core.apply(&event).await.unwrap();
    // Core's later copy of the same event: skipped by its id, and nothing is lost.
    consumer.apply(&event).await.unwrap();
    assert_eq!(consumer.platform().u64_or(PAGE, 0), 30);
    assert_eq!(core.platform().u64_or(PAGE, 0), 30);

    assert_eq!(core.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 30);
    f.put(&f.user_of(&f.a), PAGE, Target::Tenant(f.a.clone()), json!(50))
        .await;
    let event = config_delivery(SETTING_VALUES, Some(f.a.id()), Uuid::now_v7(), ConfigChange::Updated);
    consumer.apply(&event).await.unwrap();
    assert_eq!(
        core.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0),
        30,
        "core's snapshot of a is behind"
    );
    assert_eq!(consumer.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 50);
    core.apply(&event).await.unwrap();
    consumer.apply(&event).await.unwrap();
    assert_eq!(consumer.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 50);
    assert_eq!(core.tenant(f.a.id()).await.unwrap().u64_or(PAGE, 0), 50);
    endpoint.stop().await;
}

/// C22: a tenant transaction reads no platform settings row and cannot write one.
#[sqlx::test(migrations = false)]
async fn tenant_tx_reads_no_platform_setting_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.put(&operator(&f.a), PAGE, Target::Platform, json!(30)).await;
    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let seen: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM tier), (SELECT count(*) FROM setting_definition), \
                (SELECT count(*) FROM setting_platform_value)",
    )
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(seen, (0, 0, 0));
    let denied = sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES ($1, 'platform', 'query.page-size.max-http', '5', now())",
    )
    .bind(Uuid::now_v7())
    .execute(tx.conn())
    .await
    .unwrap_err();
    assert_eq!(sqlstate(&denied), "42501", "{denied}");
    tx.rollback().await.unwrap();
    // The platform value written above, and core's seeded tier values (spec p2/06).
    assert_eq!(
        f.count("SELECT count(*) FROM setting_platform_value WHERE key = 'query.page-size.default'")
            .await,
        1
    );
    assert_eq!(f.count("SELECT count(*) FROM tier").await, 4);
}

/// C22: the registry is the platform tables, read in one `PlatformTx`.
#[sqlx::test(migrations = false)]
async fn registry_loads_through_platform_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let layers = core_settings::layers::load_platform(&f.db).await.unwrap();
    // The core package's definitions and the system modules' (kn-edge's, spec p1/04 Q5).
    let modules: usize = core_modules::seed::packages(&crate::wiring::registry().unwrap())
        .unwrap()
        .iter()
        .map(|p| core_settings::definitions::of_package(p).len())
        .sum();
    assert!(modules > 0);
    assert_eq!(
        layers.definitions.len(),
        core_settings::definitions::embedded().len() + modules
    );
    assert!(
        layers
            .definitions
            .iter()
            .filter(|d| d.key.starts_with("edge."))
            .all(|d| d.owner == "module:kn-edge")
    );
    assert_eq!(layers.tiers.len(), 4);

    // A definition only the database holds (a module's) is in the loaded registry.
    let mut admin = f.tdb.admin().await;
    sqlx::raw_sql(
        "INSERT INTO setting_definition (id, key, label, category, schema, default_value, allowed_scopes, \
                                         exposure, owner, updated_at) \
         VALUES (gen_random_uuid(), 'query.test-only', 'Test', 'query', '{\"type\": \"integer\"}', '1', \
                 '[\"platform\"]', 'platform', 'module:test', now())",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    let settings = over(&f.db);
    assert!(
        settings.registry().definition("query.test-only").is_none(),
        "not loaded yet"
    );
    settings.load().await.unwrap();
    assert_eq!(settings.platform().u64_or("query.test-only", 0), 1);
}

/// C17: the statement timeout of every transaction follows its setting: a tenant's own value,
/// else the platform's.
#[sqlx::test(migrations = false)]
async fn statement_timeout_follows_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = provisioned(pool, connect).await;
    let (db, settings, _tenants) = super::connect(&tdb.database(), DbOptions::default()).unwrap();
    let f = Fixture::with(tdb, db, settings).await;
    async fn shown<'c>(conn: impl sqlx::PgExecutor<'c>) -> String {
        sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(conn)
            .await
            .unwrap()
    }
    let tenant = |scope: TenantScope| {
        let (db, settings) = (f.db.clone(), f.settings.clone());
        async move {
            // A transaction reads the cached snapshot; warm it as a request would.
            settings.tenant(scope.id()).await.unwrap();
            let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
            let shown = shown(tx.conn()).await;
            tx.rollback().await.unwrap();
            shown
        }
    };
    let platform = || async {
        let mut tx = f.db.begin_platform("test").await.unwrap();
        let shown = shown(tx.conn()).await;
        tx.rollback().await.unwrap();
        shown
    };
    assert_eq!(tenant(f.a.clone()).await, "30s");
    assert_eq!(platform().await, "2min");

    let actor = operator(&f.a);
    f.put(&actor, TENANT_TIMEOUT, Target::Tenant(f.a.clone()), json!(1500))
        .await;
    f.put(
        &actor,
        "db.platform-tx.statement-timeout-ms",
        Target::Platform,
        json!(2500),
    )
    .await;
    assert_eq!(tenant(f.a.clone()).await, "1500ms");
    assert_eq!(tenant(f.b.clone()).await, "30s");
    assert_eq!(platform().await, "2500ms");
}

fn context<'a>(registry: &'a SystemCollectionRegistry, collection: &str, actor: &'a Actor) -> HookContext<'a> {
    static EMITTER: std::sync::LazyLock<Emitter> =
        std::sync::LazyLock::new(|| Emitter::new(kn_outbox::Outbox::new(), || None));
    // The defaults hooks under test write no other rows: a pipeline without hooks will do.
    let pipeline: &'a core_metadata::Pipeline = Box::leak(Box::new(core_metadata::Pipeline::new(
        std::sync::Arc::new(registry.clone()),
        std::sync::Arc::new(Hooks::default()),
        EMITTER.clone(),
    )));
    HookContext {
        transfer: false,
        admissions: None,
        collection: registry.get(collection).unwrap(),
        actor,
        user_authorization: None,
        correlation_id: None,
        client: None,
        registry,
        emitter: &EMITTER,
        pipeline,
        in_cascade: false,
        calculation: false,
        lookups: None,
    }
}

async fn fill(hooks: &Hooks, context: HookContext<'_>, tx: &mut Tx<'_, '_>, record: &mut Record) {
    for (_, hook) in &hooks.of(context.collection.name()).defaults {
        hook.fill(context, tx, record).await.unwrap();
    }
}

/// C32: the `tenants` and `users` defaults read settings; the `tenants` validator reads the tier
/// list.
#[sqlx::test(migrations = false)]
async fn tenant_and_user_defaults_follow_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let f = &fixture;
    let hooks = crate::wiring::hooks(&f.registry, &f.settings, &crate::testing::grants_on(&f.db)).unwrap();
    let actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);

    let edition = || async {
        let mut tx = f.db.begin_platform("test").await.unwrap();
        let mut record = Record::new();
        record.insert("edition".into(), json!(" "));
        fill(
            &hooks,
            context(&f.registry, "tenants", &actor),
            &mut Tx::Platform(&mut tx),
            &mut record,
        )
        .await;
        tx.rollback().await.unwrap();
        record["edition"].clone()
    };
    assert_eq!(edition().await, "PROFESSIONAL");
    f.put(
        &operator(&f.a),
        "tenancy.default-tier",
        Target::Platform,
        json!("ENTERPRISE"),
    )
    .await;
    assert_eq!(edition().await, "ENTERPRISE");
    let refused = f
        .service
        .put(
            &operator(&f.a),
            None,
            "tenancy.default-tier",
            &Target::Platform,
            json!("GOLD"),
        )
        .await;
    assert!(matches!(refused, Err(SettingsFailure::Invalid { .. })), "{refused:?}");

    f.put(
        &f.user_of(&f.a),
        ZONE,
        Target::Tenant(f.a.clone()),
        json!("Europe/Amsterdam"),
    )
    .await;
    let user = |tenant: TenantScope, given: Option<&'static str>| {
        let (hooks, actor) = (&hooks, &actor);
        async move {
            let mut tx =
                f.db.begin_tenant(&tenant, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let mut record = Record::new();
            if let Some(zone) = given {
                record.insert("timezone".into(), json!(zone));
            }
            fill(
                hooks,
                context(&f.registry, "users", actor),
                &mut Tx::Tenant(&mut tx),
                &mut record,
            )
            .await;
            tx.rollback().await.unwrap();
            (record["locale"].clone(), record["timezone"].clone())
        }
    };
    assert_eq!(
        user(f.a.clone(), None).await,
        (json!("en_US"), json!("Europe/Amsterdam"))
    );
    assert_eq!(user(f.b.clone(), None).await, (json!("en_US"), json!("UTC")));
    assert_eq!(
        user(f.a.clone(), Some("Asia/Tokyo")).await,
        (json!("en_US"), json!("Asia/Tokyo")),
        "a given value stays"
    );
}

/// C3, C4, C20: generic CRUD on `setting-values` runs the key, scope and value checks.
#[sqlx::test(migrations = false)]
async fn generic_setting_values_writes_are_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let pipeline = pipeline(&f.db, &f.registry, &f.settings).await;
    let collection = f.registry.get(kn_settings::SETTING_VALUES).unwrap();
    let actor = f.user_of(&f.a);
    let request = Request::testing(&actor, None, None);
    let create = |scope: &str, key: &str, value: Value| {
        let mut body = Record::new();
        body.insert("scope".into(), json!(scope));
        body.insert("key".into(), json!(key));
        body.insert("value".into(), value);
        let (pipeline, request, db, a) = (&pipeline, &request, &f.db, &f.a);
        async move {
            let mut tx = db.begin_tenant(a, kn_db::NodeBinding::root("test")).await.unwrap();
            let result = pipeline
                .create(&mut Tx::Tenant(&mut tx), request, collection, body)
                .await;
            tx.rollback().await.unwrap();
            match result {
                Ok(_) => Vec::new(),
                Err(WriteError::Validation(errors)) => errors
                    .iter()
                    .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
                    .collect(),
                Err(other) => panic!("{other}"),
            }
        }
    };
    let error = |field: &str, code: &str| vec![(field.to_owned(), code.to_owned())];
    assert_eq!(create("tenant", PAGE, json!(50)).await, Vec::new());
    assert_eq!(create("tenant", "query.nope", json!(50)).await, error("key", "enum"));
    assert_eq!(create("platform", PAGE, json!(50)).await, error("scope", "enum"));
    assert_eq!(create("tier", PAGE, json!(50)).await, error("scope", "enum"));
    assert_eq!(create("tenant", PAGE, json!(0)).await, error("value", "minValue"));
    assert_eq!(
        create("tenant", VALUE_MAX, json!(2048)).await,
        error("scope", "SCOPE_NOT_ALLOWED")
    );
}

/// A `null` value of a setting whose schema allows `null` (`quota.max-collections`: "no limit")
/// is a value on the generic write path: created and updated as JSON `null` (never SQL `NULL`).
/// An absent `value` is still missing, and a schema that forbids `null` still refuses it.
#[sqlx::test(migrations = false)]
async fn generic_setting_values_accept_null_where_the_schema_does(pool: PgPoolOptions, connect: PgConnectOptions) {
    const LIMIT: &str = "quota.max-collections";
    let f = Fixture::new(pool, connect).await;
    let pipeline = pipeline(&f.db, &f.registry, &f.settings).await;
    let collection = f.registry.get(kn_settings::SETTING_VALUES).unwrap();
    let actor = f.user_of(&f.a);
    let request = Request::testing(&actor, None, None);
    let body = |key: &str, value: Option<Value>| {
        let mut body = Record::new();
        body.insert("scope".into(), json!("tenant"));
        body.insert("key".into(), json!(key));
        if let Some(value) = value {
            body.insert("value".into(), value);
        }
        body
    };
    let refused = |result: Result<core_metadata::pipeline::Written, WriteError>| match result {
        Err(WriteError::Validation(errors)) => errors
            .iter()
            .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
            .collect::<Vec<_>>(),
        Ok(_) => Vec::new(),
        Err(other) => panic!("{other}"),
    };
    let error = |field: &str, code: &str| vec![(field.to_owned(), code.to_owned())];

    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let absent = pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, collection, body(LIMIT, None))
        .await;
    assert_eq!(refused(absent), error("value", "nullable"), "absent stays missing");
    tx.rollback().await.unwrap();

    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let forbidden = pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            collection,
            body(PAGE, Some(Value::Null)),
        )
        .await;
    assert!(
        !refused(forbidden).is_empty(),
        "a schema that forbids null refuses an explicit null"
    );
    tx.rollback().await.unwrap();

    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let written = pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            collection,
            body(LIMIT, Some(json!(5))),
        )
        .await
        .unwrap();
    let id: Uuid = written.record["id"].as_str().unwrap().parse().unwrap();
    pipeline.emitter().outbox().commit(tx, written.pending).await.unwrap();

    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let mut patch = Record::new();
    patch.insert("value".into(), Value::Null);
    let updated = pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, collection, id, patch)
        .await
        .unwrap();
    assert_eq!(updated.record["value"], Value::Null);
    pipeline.emitter().outbox().commit(tx, updated.pending).await.unwrap();
    let stored = f
        .count("SELECT count(*) FROM setting_value WHERE key = 'quota.max-collections' AND value = 'null'::jsonb")
        .await;
    assert_eq!(stored, 1, "an update to null stores JSON null");

    let mut tx = f.db.begin_tenant(&f.a, kn_db::NodeBinding::root("test")).await.unwrap();
    let created = pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            collection,
            body("quota.max-users", Some(Value::Null)),
        )
        .await
        .unwrap();
    assert_eq!(created.record["value"], Value::Null);
    tx.rollback().await.unwrap();

    // The settings service resolves a stored null as the tenant's value: no limit.
    f.put(&actor, "quota.max-users", Target::Tenant(f.a.clone()), Value::Null)
        .await;
    let view = f.view(&f.a).await;
    assert_eq!(source(&view, "quota.max-users"), "tenant");
    assert_eq!(view.get::<Option<i64>>("quota.max-users").unwrap(), None);
}

/// The callers of the API tests, named by the `x-test-caller` header. Core's own source (the
/// assertion check, core-authz) has its tests in `crate::authz_it`.
struct Callers(Vec<(&'static str, Principal)>);

impl PrincipalSource for Callers {
    fn principal<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Principal, Refusal>> {
        Box::pin(async move {
            let name = head
                .headers
                .get("x-test-caller")
                .and_then(|v| v.to_str().ok())
                .ok_or(Refusal::Unauthorized)?;
            self.0
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, p)| p.clone())
                .ok_or(Refusal::Unauthorized)
        })
    }
}

/// The tenant prefix the edge forwards under; [`Callers`] does not read it.
const SLUG_PREFIX: &str = "/test-tenant";

fn principal(
    tenant: &TenantScope,
    user_id: Uuid,
    permissions: &[&str],
    platform_admin: bool,
    portal: bool,
) -> Principal {
    Principal {
        tenant: tenant.clone(),
        user_id,
        profile_id: None,
        permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
        platform_admin,
        portal,
        org_node: None,
    }
}

/// The settings API on a loopback port (slice p1/06 mounts it on core's router).
struct Api {
    base: String,
    http: reqwest::Client,
    stop: SignalSender,
    task: JoinHandle<Exit>,
}

impl Api {
    async fn serve(f: &Fixture) -> Self {
        Self::serve_with(f, Vec::new()).await
    }

    /// The usual callers and `more`.
    async fn serve_with(f: &Fixture, more: Vec<(&'static str, Principal)>) -> Self {
        let editor = [VIEW_SETUP, DEFAULT_WRITE_PERMISSION];
        let mut callers = vec![
            ("member", principal(&f.a, f.admin_a, &[VIEW_SETUP], false, false)),
            ("admin", principal(&f.a, f.admin_a, &editor, false, false)),
            ("operator", principal(&f.a, f.admin_a, &editor, true, false)),
            ("portal", principal(&f.a, f.admin_a, &editor, false, true)),
            ("other", principal(&f.b, f.admin_b, &editor, false, false)),
        ];
        callers.extend(more);
        let state = ApiState::new(f.service.clone(), Arc::new(Callers(callers)));
        let timings = Timings {
            drain_delay: Duration::ZERO,
            ..Timings::default()
        };
        let process = Process::new(crate::BUILD)
            .timings(timings)
            .service(Service::new("settings-api", core_settings::api::routes(state)));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (stop, signals) = Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self {
            base,
            http: reqwest::Client::new(),
            stop,
            task,
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        caller: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Value, Option<String>) {
        let mut request = self.http.request(method, format!("{}{SLUG_PREFIX}{path}", self.base));
        if let Some(caller) = caller {
            request = request.header("x-test-caller", caller);
        }
        if let Some(body) = body {
            request = request.header("content-type", core_settings::api::JSON_API).body(body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = response.bytes().await.unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, body, location)
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        caller: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Value) {
        let (status, body, _) = self.send(method, path, caller, body).await;
        (status, body)
    }

    async fn get(&self, path: &str, caller: &str) -> (StatusCode, Value) {
        self.call(Method::GET, path, Some(caller), None).await
    }

    /// `POST /api/admin/setting-values`: `key` at `scope` (`tier` for a tier value).
    async fn create(
        &self,
        caller: &str,
        key: &str,
        scope: &str,
        tier: Option<&str>,
        value: Value,
    ) -> (StatusCode, Value) {
        let body = json!({"data": {"type": "setting-values", "attributes": {
            "key": key, "scope": scope, "tier": tier, "value": value,
        }}});
        let (status, body, location) = self
            .send(Method::POST, VALUES, Some(caller), Some(body.to_string()))
            .await;
        if status == StatusCode::CREATED {
            assert_eq!(location.as_deref(), body["data"]["links"]["self"].as_str(), "Location");
        }
        (status, body)
    }

    /// `PATCH /api/admin/setting-values/{id}` with `value`.
    async fn update(&self, caller: &str, id: &str, value: Value) -> (StatusCode, Value) {
        let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
        self.call(
            Method::PATCH,
            &format!("{VALUES}/{id}"),
            Some(caller),
            Some(body.to_string()),
        )
        .await
    }

    async fn delete(&self, id: &str, caller: &str) -> StatusCode {
        self.call(Method::DELETE, &format!("{VALUES}/{id}"), Some(caller), None)
            .await
            .0
    }

    async fn stop(self) {
        self.stop.send();
        self.task.await.unwrap();
    }
}

/// The `setting-values` resource API (spec p2/40 → Settings).
const VALUES: &str = "/api/admin/setting-values";

fn error_of(body: &Value) -> (String, Value) {
    let error = &body["errors"][0];
    (
        error["code"].as_str().unwrap_or_default().to_owned(),
        error["source"].clone(),
    )
}

/// `id` as the API serves and takes it (kn-dev spec p10/09 R1); this `Api` sends and reads the
/// bytes as they are.
fn wire(prefix: &str, id: Uuid) -> String {
    kn_wire_id::encode(kn_wire_id::Prefix::parse(prefix).unwrap(), id)
}

fn id_of(body: &Value) -> String {
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// Spec p1/08 C34: the pipeline's `collection-permission` stage reads the writer's permissions
/// from the database. A writer whose profile lost `VIEW_SETUP` (the `setting-values`
/// `writePermission`) is `403 FORBIDDEN`, never a `503`.
#[sqlx::test(migrations = false)]
async fn api_pipeline_refusal_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenant_id = f.a.id();
    let tenant_id = tenant_id.as_uuid();
    let mut tx = crate::testing::security_fixture_tx(&f.db, &[f.a.id()]).await;
    sqlx::query(
        "SELECT kn_test.root_profile($1, $2, (SELECT id FROM profile WHERE tenant_id=$1 AND name='Standard User'))",
    )
    .bind(tenant_id)
    .bind(f.admin_a)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let api = Api::serve(&f).await;
    let (status, body) = api.create("admin", PAGE, "tenant", None, json!(50)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(error_of(&body).0, "FORBIDDEN");
    assert_eq!(
        body["errors"][0]["detail"],
        "Insufficient permissions for create on setting-values"
    );
    api.stop().await;
}

/// R1, R4, R9; spec p2/40 → Settings, C12: a tenant value round-trips with its JSON type as a
/// `setting-values` resource (`201` with `Location`, `GET`, `PATCH`); a second create for the
/// same key and scope is `409 CONFLICT` naming the value; the other tenant does not see it.
#[sqlx::test(migrations = false)]
async fn api_tenant_value_round_trips(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = Api::serve(&f).await;
    let (status, body) = api.create("admin", PAGE, "tenant", None, json!(50)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = id_of(&body);
    assert_eq!(body["data"]["type"], "setting-values");
    let attributes = body["data"]["attributes"].as_object().unwrap();
    assert_eq!(
        (&attributes["key"], &attributes["scope"], &attributes["value"]),
        (&json!(PAGE), &json!("tenant"), &json!(50))
    );
    assert!(attributes.get("tier").is_none(), "tier only on a tier value");
    assert!(attributes["createdAt"].is_string() && attributes["updatedAt"].is_string());
    let link = format!("{SLUG_PREFIX}{VALUES}/{id}");
    assert_eq!(body["data"]["links"]["self"], link);
    assert_eq!(body["jsonapi"]["version"], "1.1");
    assert!(body["meta"]["requestId"].is_string());
    assert_eq!(
        api.get(&format!("{VALUES}/{id}"), "member").await.1["data"],
        body["data"]
    );

    let (status, again) = api.create("admin", PAGE, "tenant", None, json!(60)).await;
    assert_eq!(
        (status, error_of(&again).0.as_str()),
        (StatusCode::CONFLICT, "CONFLICT")
    );
    assert_eq!(again["errors"][0]["meta"]["id"], id);
    let (status, body) = api.update("admin", &id, json!(60)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["value"], json!(60));
    assert_eq!(id_of(&body), id);

    let (status, body) = api.get(&format!("/api/me/settings/{PAGE}"), "member").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["type"], "effective-settings");
    assert_eq!(body["data"]["attributes"]["value"], json!(60));
    assert_eq!(
        body["data"]["links"]["self"],
        format!("{SLUG_PREFIX}/api/me/settings/{PAGE}")
    );
    let (_, body) = api.get(&format!("/api/admin/settings/{PAGE}"), "admin").await;
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["source"]["scope"], "tenant");
    assert_eq!(attributes["definition"]["exposure"], "client");
    assert!(attributes["definition"].get("key").is_none());
    assert!(attributes["chain"].is_array());
    let related = body["data"]["relationships"]["values"]["links"]["related"]
        .as_str()
        .unwrap();
    let (_, listed) = api.get(related.strip_prefix(SLUG_PREFIX).unwrap(), "admin").await;
    assert_eq!(listed["data"].as_array().map(Vec::len), Some(1), "{listed}");
    assert_eq!(id_of(&json!({"data": listed["data"][0]})), id);

    let (_, body) = api.get(&format!("/api/me/settings/{PAGE}"), "other").await;
    assert_eq!(body["data"]["attributes"]["value"], json!(20));
    assert_eq!(body["data"]["attributes"]["source"]["scope"], "default");
    let (status, _) = api.get(&format!("{VALUES}/{id}"), "other").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another tenant's value");
    api.stop().await;
}

/// R2, R3, R6, C3, C4, C5, C19; spec p2/40 R10, R11: the body's rules, then the write checks in
/// order, and their error documents.
#[sqlx::test(migrations = false)]
async fn api_write_checks_run_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = Api::serve(&f).await;

    let (status, _) = api.call(Method::POST, VALUES, None, Some("{}".to_owned())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = api
        .call(Method::POST, VALUES, Some("admin"), Some("not json".to_owned()))
        .await;
    assert_eq!(
        (status, error_of(&body).0.as_str()),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD")
    );
    for (body, code) in [
        (json!({"data": {}}), "INVALID_PAYLOAD"),
        (json!({"data": {"type": "settings"}}), "TYPE_CONFLICT"),
        (
            json!({"data": {"type": "setting-values", "id": "x"}}),
            "CLIENT_ID_UNSUPPORTED",
        ),
        (
            json!({"data": {"type": "setting-values", "attributes": {"key": PAGE, "scope": "user", "value": 1}}}),
            "enum",
        ),
        (
            json!({"data": {"type": "setting-values", "attributes": {"key": PAGE, "scope": "tenant"}}}),
            "INVALID_PAYLOAD",
        ),
    ] {
        let (_, answer) = api
            .call(Method::POST, VALUES, Some("admin"), Some(body.to_string()))
            .await;
        assert_eq!(error_of(&answer).0, code, "{body}");
    }
    let (status, body) = api.create("admin", "query.nope", "tenant", None, json!(1)).await;
    assert_eq!(
        (status, error_of(&body).0.as_str()),
        (StatusCode::NOT_FOUND, "NOT_FOUND")
    );
    // The key is in the body (spec p2/40 → Settings): the error points at it.
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/key", "{body}");
    let (status, body) = api
        .create("operator", LOCALE, "tier", Some("PROFESSIONAL"), json!("nl_NL"))
        .await;
    assert_eq!(
        (status, error_of(&body)),
        (
            StatusCode::BAD_REQUEST,
            (
                "SCOPE_NOT_ALLOWED".to_owned(),
                json!({"pointer": "/data/attributes/scope"})
            )
        )
    );
    for (key, scope, tier, caller) in [
        (TENANT_TIMEOUT, "tenant", None, "admin"),
        (PAGE, "platform", None, "admin"),
        (PAGE, "tier", Some("ENTERPRISE"), "admin"),
        (PAGE, "tenant", None, "portal"),
        (PAGE, "tenant", None, "member"),
    ] {
        let (status, _) = api.create(caller, key, scope, tier, json!(30)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{caller} {key} {scope}");
    }
    let (status, body) = api.create("operator", PAGE, "tier", Some("GOLD"), json!(30)).await;
    assert_eq!(
        (status, error_of(&body)),
        (
            StatusCode::BAD_REQUEST,
            ("enum".to_owned(), json!({"pointer": "/data/attributes/tier"}))
        )
    );
    let pointer = json!({"pointer": "/data/attributes/value"});
    for (value, code) in [(json!(0), "minValue"), (json!("x"), "type"), (Value::Null, "nullable")] {
        let (status, body) = api.create("admin", PAGE, "tenant", None, value).await;
        assert_eq!(
            (status, error_of(&body)),
            (StatusCode::BAD_REQUEST, (code.to_owned(), pointer.clone()))
        );
        assert_eq!(body["errors"][0]["meta"]["setting"], PAGE);
    }
    let (status, body) = api
        .create("admin", LOCALE, "tenant", None, json!("x".repeat(70_000)))
        .await;
    assert_eq!(
        (status, error_of(&body).0.as_str()),
        (StatusCode::BAD_REQUEST, "maxBytes")
    );
    assert_eq!(body["errors"].as_array().map(Vec::len), Some(1), "size alone");

    let (status, body) = api
        .create("operator", PAGE, "tier", Some("enterprise"), json!(100))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["tier"], "ENTERPRISE");
    let id = id_of(&body);
    let (_, body) = api.get(&format!("/api/admin/settings/{PAGE}"), "operator").await;
    assert_eq!(
        body["data"]["attributes"]["value"],
        json!(20),
        "a's tier is PROFESSIONAL"
    );
    assert_eq!(f.count("SELECT count(*) FROM setting_value").await, 0);

    let other = wire("sva", Uuid::now_v7());
    let wrong = json!({"data": {"type": "setting-values", "id": other, "attributes": {"value": 1}}});
    let (_, body) = api
        .call(
            Method::PATCH,
            &format!("{VALUES}/{id}"),
            Some("operator"),
            Some(wrong.to_string()),
        )
        .await;
    assert_eq!(error_of(&body).0, "ID_CONFLICT");
    let moved = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": 1, "scope": "platform"}}});
    let (status, body) = api
        .call(
            Method::PATCH,
            &format!("{VALUES}/{id}"),
            Some("operator"),
            Some(moved.to_string()),
        )
        .await;
    assert_eq!(
        (status, error_of(&body)),
        (
            StatusCode::BAD_REQUEST,
            (
                "INVALID_PAYLOAD".to_owned(),
                json!({"pointer": "/data/attributes/scope"})
            )
        )
    );
    assert_eq!(
        api.update("admin", &id, json!(1)).await.0,
        StatusCode::FORBIDDEN,
        "a tier value"
    );
    assert_eq!(api.update("operator", &other, json!(1)).await.0, StatusCode::NOT_FOUND);
    api.stop().await;
}

/// C6, C8, R13; spec p2/40 rule 2: reads follow exposure; admin items carry the definition;
/// portal users never reach `/api/admin`; a parameter a read does not take is `400`.
#[sqlx::test(migrations = false)]
async fn api_reads_follow_exposure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = Api::serve(&f).await;
    let keys = |body: &Value| -> Vec<String> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let (status, body) = api.get("/api/me/settings", "member").await;
    assert_eq!(status, StatusCode::OK);
    let client: Vec<String> = f
        .settings
        .registry()
        .definitions()
        .filter(|d| d.exposure == kn_settings::Exposure::Client)
        .map(|d| d.key.clone())
        .collect();
    assert_eq!(keys(&body), client);
    assert!(keys(&body).contains(&PAGE.to_owned()));
    assert_eq!(body["links"]["self"], format!("{SLUG_PREFIX}/api/me/settings"));
    assert_eq!(
        api.get(&format!("/api/me/settings/{LOCALE}"), "member").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.call(Method::GET, "/api/me/settings", None, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, body) = api
        .get(
            &format!("/api/me/settings?filter%5Bkey%5D%5Bin%5D={PAGE},{ZONE}"),
            "member",
        )
        .await;
    assert_eq!(keys(&body), [PAGE.to_owned()], "{body}");

    let (status, body) = api.get("/api/admin/settings", "member").await;
    assert_eq!(status, StatusCode::OK);
    let admin = keys(&body);
    assert!(admin.contains(&LOCALE.to_owned()) && !admin.contains(&VALUE_MAX.to_owned()));
    for item in body["data"].as_array().unwrap() {
        let definition = &item["attributes"]["definition"];
        assert!(definition.is_object(), "{item}");
        assert!(definition.get("secret").is_none() && definition.get("restartRequired").is_none());
    }
    let (_, body) = api
        .get("/api/admin/settings?filter[category][eq]=query", "member")
        .await;
    assert!(keys(&body).iter().all(|k| k.starts_with("query.")), "{body}");
    let (status, body) = api.get(&format!("/api/admin/settings/{PAGE}"), "member").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["data"]["attributes"]["chain"].is_array());

    for query in [
        "sort=key",
        "page[size]=1",
        "include=values",
        "foo=1",
        "filter[nope][eq]=1",
        "filter[key][eq]=query.page.size",
    ] {
        let (status, body) = api.get(&format!("/api/admin/settings?{query}"), "member").await;
        assert_eq!(
            (status, error_of(&body).0.as_str()),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{query}"
        );
        assert!(body["errors"][0]["source"]["parameter"].is_string(), "{body}");
    }

    assert_eq!(
        api.get(&format!("/api/admin/settings/{VALUE_MAX}"), "admin").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.get(&format!("/api/admin/settings/{VALUE_MAX}"), "operator").await.0,
        StatusCode::OK
    );
    assert_eq!(api.get("/api/admin/settings", "portal").await.0, StatusCode::FORBIDDEN);
    // The values list reads kn-protocol's `filter[key]` and `filter[scope]`, no operator.
    let (status, _) = api.get(&format!("{VALUES}?filter[scope][eq]=tenant"), "admin").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(api.get(VALUES, "portal").await.0, StatusCode::FORBIDDEN);
    api.stop().await;
}

/// C13: deleting a value inherits the next level; the value is gone (`404` on a second delete).
#[sqlx::test(migrations = false)]
async fn api_delete_inherits(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = Api::serve(&f).await;
    let me = format!("/api/me/settings/{PAGE}");
    let read = |body: &Value| {
        (
            body["data"]["attributes"]["value"].clone(),
            body["data"]["attributes"]["source"]["scope"].clone(),
        )
    };
    let (status, platform) = api.create("operator", PAGE, "platform", None, json!(30)).await;
    assert_eq!(status, StatusCode::CREATED, "{platform}");
    let (status, tenant) = api.create("admin", PAGE, "tenant", None, json!(50)).await;
    assert_eq!(status, StatusCode::CREATED, "{tenant}");
    let (_, listed) = api.get(&format!("{VALUES}?filter[key]={PAGE}"), "admin").await;
    let scopes: Vec<&str> = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["attributes"]["scope"].as_str().unwrap())
        .collect();
    assert_eq!(scopes, ["tenant", "platform"]);
    let (_, listed) = api
        .get(&format!("{VALUES}?filter[key]={PAGE}&filter[scope]=platform"), "admin")
        .await;
    assert_eq!(listed["data"].as_array().map(Vec::len), Some(1));
    assert_eq!(read(&api.get(&me, "member").await.1), (json!(50), json!("tenant")));
    assert_eq!(api.delete(&id_of(&tenant), "admin").await, StatusCode::NO_CONTENT);
    assert_eq!(api.delete(&id_of(&tenant), "admin").await, StatusCode::NOT_FOUND);
    assert_eq!(read(&api.get(&me, "member").await.1), (json!(30), json!("platform")));
    assert_eq!(api.delete(&id_of(&platform), "admin").await, StatusCode::FORBIDDEN);
    assert_eq!(api.delete(&id_of(&platform), "operator").await, StatusCode::NO_CONTENT);
    assert_eq!(read(&api.get(&me, "member").await.1), (json!(20), json!("default")));
    api.stop().await;
}

/// The live knobs read their settings at every call.
#[sqlx::test(migrations = false)]
async fn live_knobs_follow_platform_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (relay, timings, limit): (Live<_>, Live<_>, Live<_>) = (
        super::relay(&f.settings),
        super::timings(&f.settings),
        super::regex_backtrack_limit(&f.settings),
    );
    let before = (relay.get().poll, timings.get().drain_delay, limit.get());
    let actor = operator(&f.a);
    f.put(&actor, "events.outbox.relay.poll-ms", Target::Platform, json!(250))
        .await;
    f.put(&actor, "service.shutdown.drain-delay-ms", Target::Platform, json!(0))
        .await;
    f.put(
        &actor,
        "metadata.validation.regex-backtrack-limit",
        Target::Platform,
        json!(5000),
    )
    .await;
    let after = (relay.get().poll, timings.get().drain_delay, limit.get());
    assert_ne!(before, after);
    assert_eq!(after, (Duration::from_millis(250), Duration::ZERO, 5000));
    assert_eq!(super::max_payload(&f.settings).get(), 0, "0: the server's limit alone");
}

/// Spec p1/10 X13: core's body limit is `edge.request.max-body-bytes`, read for each request: a
/// `/{slug}/…` request of a known tenant (including composed Identity) reads that tenant's value, any other the
/// platform's; with no value, the setting's default (10 MiB).
#[sqlx::test(migrations = false)]
async fn body_limit_follows_the_edge_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenants = core_tenancy::TenantRegistry::new(f.db.clone());
    tenants.load().await.unwrap();
    let limit = super::body_limit(&f.settings, &tenants);
    let of = |path: &'static str| {
        let limit = limit.clone();
        async move {
            let (parts, ()) = axum::http::Request::post(path).body(()).unwrap().into_parts();
            limit.of(&parts).await
        }
    };
    assert_eq!(of("/alpha/api/gadgets").await, 10 * 1024 * 1024);
    assert_eq!(of("/internal/users/lookup").await, 10 * 1024 * 1024);

    let actor = operator(&f.a);
    f.put(&actor, super::MAX_BODY_BYTES, Target::Platform, json!(2048))
        .await;
    f.put(&actor, super::MAX_BODY_BYTES, Target::Tenant(f.a.clone()), json!(4096))
        .await;
    for path in [
        "/alpha/api/gadgets",
        "/alpha/api",
        "/alpha/api/gadgets/1/_revert",
        "/alpha/oauth2/token",
        "/alpha/login",
        "/alpha/claim",
        "/alpha/apis/gadgets",
        "/alpha",
    ] {
        assert_eq!(of(path).await, 4096, "{path}");
    }
    for path in ["/beta/api/gadgets", "/gamma/api/gadgets", "/internal/users/lookup", "/"] {
        assert_eq!(of(path).await, 2048, "{path}");
    }
}

/// The caller's own values (spec p2/23).
const OWN: &str = "/api/me/setting-values";

/// A second user of tenant `a`, with no profile yet.
async fn add_mate(f: &Fixture) -> Uuid {
    let id = Uuid::now_v7();
    let db = f.tdb.db();
    let mut tx = crate::testing::security_fixture_tx(&db, &[f.a.id()]).await;
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES ($1,$2,'mate@example.test','INTERNAL','ACTIVE',now())")
        .bind(id)
        .bind(f.a.id().as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

/// A new profile of tenant `a`, by `name`.
async fn add_profile(f: &Fixture, name: &str) -> Uuid {
    let id = Uuid::now_v7();
    let db = f.tdb.db();
    let mut tx = crate::testing::security_fixture_tx(&db, &[f.a.id()]).await;
    sqlx::query("INSERT INTO profile(id,tenant_id,name,updated_at) VALUES ($1,$2,$3,now())")
        .bind(id)
        .bind(f.a.id().as_uuid())
        .bind(name)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

fn own_body(key: &str, value: Value) -> Option<String> {
    Some(json!({"data": {"type": "setting-values", "attributes": {"key": key, "value": value}}}).to_string())
}

fn profile_body(key: &str, profile: Uuid, value: Value) -> Option<String> {
    let linkage = json!({"data": {"type": "profiles", "id": wire("prf", profile)}});
    Some(
        json!({"data": {
            "type": "setting-values",
            "attributes": {"key": key, "scope": "profile", "value": value},
            "relationships": {"profileId": linkage},
        }})
        .to_string(),
    )
}

/// R4, R6, R9, R10, C1, C2, P1–P3: a user value is its owner's alone.
#[sqlx::test(migrations = false)]
async fn a_user_value_is_private_to_its_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mate = add_mate(&f).await;
    let api = Api::serve_with(&f, vec![("mate", principal(&f.a, mate, &[], false, false))]).await;

    let (status, body, location) = api
        .send(Method::POST, OWN, Some("mate"), own_body(PAGE, json!(50)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(location.as_deref(), body["data"]["links"]["self"].as_str());
    let attributes = body["data"]["attributes"].as_object().unwrap();
    assert_eq!(attributes["key"], json!(PAGE));
    assert_eq!(attributes["value"], json!(50));
    assert!(!attributes.contains_key("scope") && !attributes.contains_key("userId"));
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let path = format!("{OWN}/{id}");

    let (status, body) = api
        .call(Method::POST, OWN, Some("mate"), own_body(PAGE, json!(60)))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("CONFLICT"));
    assert_eq!(body["errors"][0]["meta"]["id"], json!(id));

    let (status, body) = api.get(&format!("/api/me/settings/{PAGE}"), "mate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["value"], json!(50));
    assert_eq!(body["data"]["attributes"]["source"]["scope"], json!("user"));
    assert_eq!(api.get(&path, "mate").await.0, StatusCode::OK);
    let (_, list) = api.get(&format!("{OWN}?filter[key]={PAGE}"), "mate").await;
    assert_eq!(list["data"].as_array().unwrap().len(), 1, "{list}");

    // Another user, and an admin, reach none of it.
    let patch = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": 70}}}).to_string();
    assert_eq!(api.get(&path, "admin").await.0, StatusCode::NOT_FOUND);
    let (status, _) = api.call(Method::PATCH, &path, Some("admin"), Some(patch.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        api.call(Method::DELETE, &path, Some("admin"), None).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, list) = api.get(OWN, "admin").await;
    assert_eq!(list["data"], json!([]), "{list}");
    let (_, read) = api.get(&format!("/api/me/settings/{PAGE}"), "admin").await;
    assert_eq!(read["data"]["attributes"]["value"], json!(20), "{read}");
    assert_eq!(
        api.get(&format!("{VALUES}/{id}"), "operator").await.0,
        StatusCode::NOT_FOUND
    );
    let (_, list) = api.get(VALUES, "operator").await;
    let keyed = list["data"].as_array().unwrap().iter();
    assert!(keyed.into_iter().all(|v| v["id"] != json!(id)), "{list}");
    assert_eq!(
        api.update("operator", &id, json!(70)).await.0,
        StatusCode::NOT_FOUND,
        "the admin route"
    );
    let (status, body) = api.create("admin", PAGE, "user", None, json!(70)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], json!("/data/attributes/scope"));

    let (status, body) = api.call(Method::PATCH, &path, Some("mate"), Some(patch)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["value"], json!(70));
    assert_eq!(
        api.call(Method::DELETE, &path, Some("mate"), None).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, read) = api.get(&format!("/api/me/settings/{PAGE}"), "mate").await;
    assert_eq!(read["data"]["attributes"]["value"], json!(20), "{read}");
    api.stop().await;
}

/// R9, R10: only a `client`, `userEditable` key, with a value its schema takes.
#[sqlx::test(migrations = false)]
async fn own_writes_refuse_what_a_user_cannot_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = Api::serve(&f).await;
    for key in [ZONE, VALUE_MAX, "no.such-key"] {
        let (status, body) = api
            .call(Method::POST, OWN, Some("member"), own_body(key, json!(1)))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{key}: {body}");
        assert_eq!(body["errors"][0]["source"]["pointer"], json!("/data/attributes/key"));
    }
    let (status, body) = api
        .call(Method::POST, OWN, Some("member"), own_body(PAGE, json!(0)))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let scoped =
        json!({"data": {"type": "setting-values", "attributes": {"key": PAGE, "value": 5, "scope": "tenant"}}});
    let (status, body) = api
        .call(Method::POST, OWN, Some("member"), Some(scoped.to_string()))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], json!("/data/attributes/scope"));
    assert_eq!(api.call(Method::GET, OWN, None, None).await.0, StatusCode::UNAUTHORIZED);
    api.stop().await;
}

/// C4, P4: no version row, no event, and the layers never carry a user value (C3).
#[sqlx::test(migrations = false)]
async fn user_values_write_no_history_and_no_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let actor = f.user_of(&f.a);
    let events = "SELECT count(*) FROM outbox WHERE kind LIKE 'kn.config.%'";
    let versions = "SELECT count(*) FROM record_version";
    let (before_events, before_versions) = (f.count(events).await, f.count(versions).await);

    let stored = f
        .service
        .create_own(&actor, None, &f.a, f.admin_a, PAGE, json!(40))
        .await
        .unwrap();
    f.service
        .update_own(&actor, None, &f.a, f.admin_a, stored.id, json!(41))
        .await
        .unwrap();
    assert_eq!(f.count(events).await, before_events);
    assert_eq!(f.count(versions).await, before_versions);
    assert_eq!(source(&f.view(&f.a).await, PAGE), "default", "no cached view holds it");

    f.service
        .delete_own(&actor, None, &f.a, f.admin_a, stored.id)
        .await
        .unwrap();
    assert_eq!(f.count(events).await, before_events);
    assert_eq!(f.count(versions).await, before_versions);
}

/// Kn-dev spec p10/09 R14, R21, R22, R26: a value's id, the scopes of an effective setting and a
/// conflict's `meta.id` are wire ids, and a value is reached by its wire id alone.
#[sqlx::test(migrations = false)]
async fn settings_serve_and_take_wire_ids_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mate = add_mate(&f).await;
    let sales = add_profile(&f, "Sales").await;
    let mut seller = principal(&f.a, mate, &[], false, false);
    seller.profile_id = Some(sales);
    let api = Api::serve_with(&f, vec![("seller", seller)]).await;

    let (status, body) = api.create("admin", PAGE, "tenant", None, json!(30)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = id_of(&body);
    let (prefix, stored) = kn_wire_id::decode(&id).expect("a wire id");
    assert_eq!(prefix.to_string(), "sva");
    let known: Uuid = sqlx::query_scalar("SELECT id FROM setting_value WHERE scope = 'tenant' AND key = $1")
        .bind(PAGE)
        .fetch_one(&mut f.tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(stored, known, "the id is the row's");
    let (_, again) = api.create("admin", PAGE, "tenant", None, json!(31)).await;
    assert_eq!(again["errors"][0]["meta"]["id"], json!(id), "{again}");

    // The bare UUID, and the right UUID under another prefix, name nothing.
    for refused in [stored.to_string(), wire("prf", stored)] {
        let path = format!("{VALUES}/{refused}");
        assert_eq!(api.get(&path, "admin").await.0, StatusCode::NOT_FOUND, "{refused}");
        assert_eq!(
            api.update("admin", &refused, json!(1)).await.0,
            StatusCode::NOT_FOUND,
            "{refused}"
        );
        assert_eq!(api.delete(&refused, "admin").await, StatusCode::NOT_FOUND, "{refused}");
    }
    let bare = json!({"data": {
        "type": "setting-values",
        "attributes": {"key": PAGE, "scope": "profile", "value": 32},
        "relationships": {"profileId": {"data": {"type": "profiles", "id": sales}}},
    }});
    let (status, body) = api
        .call(Method::POST, VALUES, Some("admin"), Some(bare.to_string()))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/relationships/profileId")
    );
    let (status, body) = api
        .get(&format!("{VALUES}?filter[orgNodeId]={}", Uuid::now_v7()), "admin")
        .await;
    assert_eq!(
        (status, error_of(&body).0.as_str()),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );

    // Each scope's id carries its own collection's prefix.
    let (status, body) = api
        .call(
            Method::POST,
            VALUES,
            Some("admin"),
            profile_body(PAGE, sales, json!(32)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, own, _) = api
        .send(Method::POST, OWN, Some("seller"), own_body(PAGE, json!(33)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{own}");
    assert!(id_of(&own).starts_with("sva_"), "{own}");
    let (_, body) = api.get(&format!("/api/me/settings/{PAGE}"), "seller").await;
    assert_eq!(
        body["data"]["attributes"]["source"]["scopeId"],
        json!(wire("usr", mate)),
        "{body}"
    );
    let preview = format!("/api/admin/settings/{PAGE}?profileId={}", wire("prf", sales));
    let (_, body) = api.get(&preview, "admin").await;
    let chain = body["data"]["attributes"]["chain"].as_array().unwrap();
    let scope_id = |scope: &str| {
        let entry = chain.iter().find(|entry| entry["scope"] == scope);
        entry.map_or(Value::Null, |entry| entry["scopeId"].clone())
    };
    assert_eq!(scope_id("profile"), json!(wire("prf", sales)), "{body}");
    assert_eq!(scope_id("tenant"), json!(wire("tnt", f.a.id().as_uuid())), "{body}");
    assert_eq!(scope_id("tier"), json!("PROFESSIONAL"), "a tier's id is its code");
    api.stop().await;
}

/// R8, C10: user over profile over tenant; two profiles hold one key; a profile's delete takes
/// its values with it, and a profile value keeps its history and event.
#[sqlx::test(migrations = false)]
async fn precedence_walks_user_profile_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mate = add_mate(&f).await;
    let (sales, support) = (add_profile(&f, "Sales").await, add_profile(&f, "Support").await);
    let mut seller = principal(&f.a, mate, &[], false, false);
    seller.profile_id = Some(sales);
    let api = Api::serve_with(&f, vec![("seller", seller)]).await;
    let me = format!("/api/me/settings/{PAGE}");
    let read = async |caller: &str| {
        let (status, body) = api.get(&me, caller).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let attributes = &body["data"]["attributes"];
        (attributes["value"].clone(), attributes["source"]["scope"].clone())
    };

    assert_eq!(
        api.create("admin", PAGE, "tenant", None, json!(30)).await.0,
        StatusCode::CREATED
    );
    let versions = f.count("SELECT count(*) FROM record_version").await;
    for (profile, value) in [(sales, 31), (support, 32)] {
        let (status, body) = api
            .call(
                Method::POST,
                VALUES,
                Some("admin"),
                profile_body(PAGE, profile, json!(value)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["data"]["attributes"]["scope"], json!("profile"));
        assert_eq!(
            body["data"]["relationships"]["profileId"]["data"]["id"],
            json!(wire("prf", profile))
        );
    }
    assert_eq!(f.count("SELECT count(*) FROM record_version").await, versions + 2);
    assert_eq!(read("seller").await, (json!(31), json!("profile")));
    assert_eq!(read("member").await, (json!(30), json!("tenant")));

    let (status, body) = api
        .call(
            Method::POST,
            VALUES,
            Some("admin"),
            profile_body(PAGE, sales, json!(33)),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (_, preview) = api
        .get(
            &format!("/api/admin/settings/{PAGE}?profileId={}", wire("prf", support)),
            "admin",
        )
        .await;
    assert_eq!(preview["data"]["attributes"]["value"], json!(32), "{preview}");
    let (_, plain) = api.get(&format!("/api/admin/settings/{PAGE}"), "admin").await;
    assert_eq!(plain["data"]["attributes"]["value"], json!(30), "{plain}");
    let unknown = Uuid::now_v7();
    // An unknown profile, and a known one by its bare UUID (kn-dev spec p10/09 R26).
    for sent in [wire("prf", unknown), support.to_string()] {
        let (status, body) = api
            .get(&format!("/api/admin/settings/{PAGE}?profileId={sent}"), "admin")
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{sent}: {body}");
        assert_eq!(body["errors"][0]["source"]["parameter"], json!("profileId"));
    }
    let (status, body) = api
        .call(
            Method::POST,
            VALUES,
            Some("admin"),
            profile_body(PAGE, unknown, json!(33)),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/relationships/profileId")
    );

    let (status, _, _) = api
        .send(Method::POST, OWN, Some("seller"), own_body(PAGE, json!(34)))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(read("seller").await, (json!(34), json!("user")));

    // The tenant's layer (what every other service reads) holds no user value.
    let rows = "SELECT count(*) FROM setting_value WHERE scope = 'user'";
    assert_eq!(f.count(rows).await, 1);
    let mut admin = f.tdb.admin().await;
    sqlx::query("DELETE FROM profile WHERE id = $1")
        .bind(sales)
        .execute(&mut admin)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM setting_value WHERE profile_id = $1")
        .bind(sales)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
    api.stop().await;
}

/// Spec p2/31 R44: a route's own cap is read before the body; every other route keeps the
/// edge setting.
#[sqlx::test(migrations = false)]
async fn a_route_carries_its_own_body_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    const CAP: &str = "config.apply.max-request-bytes";
    const CAPS: &[super::RouteBodyCap] = &[super::RouteBodyCap {
        path: "/api/admin/widgets/{id}/run",
        setting: CAP,
        derive: super::same,
    }];
    let f = Fixture::new(pool, connect).await;
    let tenants = core_tenancy::TenantRegistry::new(f.db.clone());
    tenants.load().await.unwrap();
    let limit = super::body_limit_with(&f.settings, &tenants, CAPS);
    let of = |path: &'static str| {
        let limit = limit.clone();
        async move {
            let (parts, ()) = axum::http::Request::post(path).body(()).unwrap().into_parts();
            limit.of(&parts).await
        }
    };
    let capped = "/alpha/api/admin/widgets/1/run";
    assert_eq!(of(capped).await, 32 * 1024 * 1024, "the setting's seeded value");
    assert_eq!(of("/alpha/api/admin/widgets/1").await, 10 * 1024 * 1024);

    f.put(&operator(&f.a), CAP, Target::Platform, json!(2048)).await;
    assert_eq!(of(capped).await, 2048, "the live setting");
    assert_eq!(
        of("/unknown/api/admin/widgets/1/run").await,
        2048,
        "no tenant: the platform's"
    );
    assert_eq!(of("/alpha/api/gadgets").await, 10 * 1024 * 1024);
}

#[test]
fn a_cap_matches_its_route_only() {
    let caps = [super::RouteBodyCap {
        path: "/api/admin/widgets/{id}/run",
        setting: "cap",
        derive: super::same,
    }];
    let key = |path| super::limit_key(&caps, path).0;
    assert_eq!(key("/alpha/api/admin/widgets/1/run"), "cap");
    for path in [
        "/alpha/api/admin/widgets//run",
        "/alpha/api/admin/widgets/1/run/more",
        "/alpha/api/admin/widgets/1",
        "/api/admin/widgets/1/run",
        "/alpha",
        "/",
    ] {
        assert_eq!(key(path), super::MAX_BODY_BYTES, "{path}");
    }
}

/// Kn-dev spec p6/09 C5: the create's cap covers the largest file base64-encoded, with every `/`
/// escaped as `\\/` (arbitrary bytes: base64 holds `/` once in 64), inside its document; the setting's maximum bounds it.
#[test]
fn route_body_cap_derives_from_the_file_limit() {
    use base64::Engine as _;
    let (key, derive) = super::limit_key(super::ROUTE_BODY_CAPS, "/alpha/api/bulk-jobs");
    assert_eq!(key, "bulk.max-file-bytes");
    assert_eq!(key, super::limit_key(super::ROUTE_BODY_CAPS, "/alpha/api/bulk-jobs").0);
    assert_eq!(
        super::limit_key(super::ROUTE_BODY_CAPS, "/alpha/api/bulk-jobs/1").0,
        super::MAX_BODY_BYTES,
        "a job's own route keeps the default"
    );
    for n in [1_u64, 2, 3, 1000, 10_485_760] {
        // Arbitrary bytes (a fixed LCG): base64 holds `/` at its usual rate, which the 33/32
        // margin covers twice over.
        let mut state = 0x2545_f491_u32;
        let file: Vec<u8> = (0..n)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                state.to_be_bytes()[0]
            })
            .collect();
        let content = base64::engine::general_purpose::STANDARD.encode(&file);
        let escaped = content.replace('/', "\\/");
        let document = json!({"data": {"type": "bulk-jobs", "attributes": {
            "operation": "insert", "collection": "contacts",
            "file": {"name": "people.csv", "mediaType": "text/csv", "content": "X"}}}})
        .to_string()
        .replace("\"X\"", &format!("\"{escaped}\""));
        assert!(
            u64::try_from(document.len()).unwrap() <= derive(n),
            "{n}: {} over {}",
            document.len(),
            derive(n)
        );
    }
    assert_eq!(
        derive(u64::MAX),
        derive(52_428_800),
        "the schema maximum bounds the cap"
    );
    assert!(
        derive(52_428_800) <= 70 * 1024 * 1024,
        "the edge route's maxBodyBytes covers it"
    );
}
