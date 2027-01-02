//! Integration tests of slice p1/06's security paths (spec p1/06 §6) on the core process as
//! `serve` wires it: the caller check (C22, C24), `/api/me` (R22–R28, C18), the platform tenant
//! API and the grant (C2, C4, C10, C26), the `users` access stages (R15, C23) and the internal
//! tenancy API; spec p1/07's collection definition routes behind the caller check. Callers sign
//! with `kn_service::assertion::testing::TestSigner`.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_authz::grant::{LAST_PLATFORM_ADMIN, grant_platform_admin};
use core_authz::records::forbidden_detail as permission_detail;
use core_authz::users::GRANT_HOLDER_DETAIL;
use core_authz::{Grants, LAST_PLATFORM_ADMIN as LAST};
use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request, WriteError};
use core_model::SystemCollectionRegistry;
use core_model::kernel::USERS;
use core_outbox::Emitter;
use core_settings::TenantScopes;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions, TenantId, TenantScope};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use uuid::Uuid;

use crate::tenancy::CoreSegments;
use crate::testing::INTERNAL_TOKEN as TOKEN;
use crate::testing::{NatsHost, Running, migrated, nats, private_nats};

const PLATFORM: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);

/// One provisioned tenant.
#[derive(Clone, Debug)]
pub(crate) struct T {
    pub(crate) id: TenantId,
    pub(crate) slug: &'static str,
    pub(crate) admin: Uuid,
}

impl T {
    pub(crate) fn uuid(&self) -> Uuid {
        self.id.as_uuid()
    }
}

/// Two tenants (`a`'s admin holds the only grant) and the core process serving them.
pub(crate) struct Harness {
    pub(crate) tdb: TestDatabase,
    db: Db,
    registry: Arc<SystemCollectionRegistry>,
    pipeline: Pipeline,
    grants: Grants,
    emitter: Emitter,
    pub(crate) a: T,
    pub(crate) b: T,
    running: Running,
    http: reqwest::Client,
    pub(crate) nats: kn_nats::Nats,
    _server: Arc<NatsHost>,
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

async fn provision(db: &Db, provisioner: &Provisioner, emitter: &Emitter, slug: &'static str) -> T {
    let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
    let new = NewTenant {
        slug: slug.to_owned(),
        name: format!("Tenant {slug}"),
        edition: None,
        admin_email: format!("admin@{slug}.example.com"),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    };
    let done = provisioner.provision(&mut tx, &PLATFORM, None, new).await.unwrap();
    let id = TenantId::from_uuid(id_of(&done.tenant)).unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
    T {
        id,
        slug,
        admin: done.admin_user_id,
    }
}

/// The pipeline and the rest of core's write path on `db`, as the harness and its template use them.
struct Parts;

impl Parts {
    async fn on(db: &Db) -> (Arc<SystemCollectionRegistry>, Emitter, Grants, Pipeline, Provisioner) {
        let settings = crate::settings::over(db, &TenantRegistry::new(db.clone()));
        settings.load().await.unwrap();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let emitter = crate::testing::emitter_on(db).await;
        let grants = Grants::new(db.clone(), TenantRegistry::new(db.clone()), emitter.clone());
        let hooks = crate::wiring::hooks(&registry, &settings, &grants).unwrap();
        let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
        let loader = Loader::new(registry.clone(), emitter.clone());
        let provisioner = Provisioner::new(pipeline.clone(), loader, settings, Arc::new(CoreSegments::new(None)));
        (registry, emitter, grants, pipeline, provisioner)
    }
}

/// `tenant-a` and `tenant-b` provisioned on `tdb`, `a`'s admin granted platform admin.
async fn provision_both(tdb: &TestDatabase) {
    let db = tdb.db();
    let (_, emitter, _, _, provisioner) = Parts::on(&db).await;
    let a = provision(&db, &provisioner, &emitter, "tenant-a").await;
    provision(&db, &provisioner, &emitter, "tenant-b").await;
    let mut tx = db.begin_platform("test-bootstrap").await.unwrap();
    let granted = grant_platform_admin(&emitter, &mut tx, a.id, a.admin).await.unwrap();
    emitter.outbox().commit_platform(tx, granted.pending).await.unwrap();
}

/// A migrated database with both tenants, on a stack with kn-notify as `kn migrate` leaves it
/// (kn-dev spec p4/07 C27: kn-notify's step registers its version after core's, and this process
/// loads the set as serve does): a copy of one template per Postgres server, provisioned once (its
/// outbox rows still pending, as after a provision here). Platform settings are written into the
/// copy, after the tenants and before the process loads its settings: provisioning both tenants
/// per test took most of a module test's time.
async fn provisioned(pool: PgPoolOptions, connect: PgConnectOptions, platform: &[(&str, &str)]) -> TestDatabase {
    crate::testing::load_kn_notify();
    let sets = [crate::schema::migrations()];
    let fingerprint = kn_db::testing::migrations_fingerprint(
        &sets,
        &crate::testing::template_extra("\nauthz_it two tenants with kn-notify"),
    );
    let tdb = TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| {
        crate::testing::migrate(tdb).await;
        crate::testing::register_kn_notify(&tdb.db()).await;
        provision_both(tdb).await;
    })
    .await;
    for (key, value) in platform {
        tdb.run_as_platform(&format!(
            "DELETE FROM setting_platform_value WHERE key = '{key}'; \
             INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', '{key}', '{value}', now())"
        ))
        .await;
    }
    tdb
}

/// The tenant `slug` of [`provisioned`] and its first admin.
async fn provisioned_tenant(tdb: &TestDatabase, slug: &'static str) -> T {
    let mut admin = tdb.admin().await;
    let (id, user): (Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, u.id FROM tenant t JOIN platform_user u ON u.tenant_id = t.id \
         WHERE t.slug = $1 AND u.email = $2",
    )
    .bind(slug)
    .bind(format!("admin@{slug}.example.com"))
    .fetch_one(&mut admin)
    .await
    .unwrap();
    T {
        id: TenantId::from_uuid(id).unwrap(),
        slug,
        admin: user,
    }
}

impl Harness {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with_pool_limit(pool, connect, None).await
    }

    /// On a NATS server of its own, for a test that stops or restarts it.
    async fn private(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::build(
            pool,
            connect,
            None,
            true,
            &[],
            core_modules::native::NativeAddresses::none(),
        )
        .await
    }

    async fn with_pool_limit(pool: PgPoolOptions, connect: PgConnectOptions, max: Option<u32>) -> Self {
        Self::build(
            pool,
            connect,
            max,
            false,
            &[],
            core_modules::native::NativeAddresses::none(),
        )
        .await
    }

    /// With platform settings `(key, value)` written before the settings load.
    async fn with_settings(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        Self::build(
            pool,
            connect,
            None,
            false,
            settings,
            core_modules::native::NativeAddresses::none(),
        )
        .await
    }

    /// With platform settings and `native` as the native modules' addresses (kn-dev spec p4/07
    /// C16).
    async fn with_native(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        settings: &[(&str, &str)],
        native: core_modules::native::NativeAddresses,
    ) -> Self {
        Self::build(pool, connect, None, false, settings, native).await
    }

    async fn build(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        max: Option<u32>,
        private: bool,
        platform: &[(&str, &str)],
        native: core_modules::native::NativeAddresses,
    ) -> Self {
        let tdb = provisioned(pool, connect, platform).await;
        let db = if let Some(max) = max {
            let mut configuration = tdb.database();
            configuration.pool_max = max;
            tdb.db_for(&configuration)
        } else {
            tdb.db()
        };
        Self::on(tdb, db, private, crate::testing::outbound(native), None).await
    }

    /// With platform settings and the module call client on, kn-identity's grant route at
    /// `identity` and `lookup` as its resolver (kn-dev spec p4/03's lifecycle notices). The
    /// startup task `module signing keys` fills both rings.
    /// On a NATS server of its own when `private`.
    async fn with_module_calls_on(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        platform: &[(&str, &str)],
        identity: url::Url,
        lookup: core_modules::call::SharedLookup,
        private: bool,
    ) -> Self {
        let tdb = provisioned(pool, connect, platform).await;
        // Two concurrent applies (C30) each hold more than one connection beside the
        // background tasks': the default pool of 10 answers one of them `503 DATABASE_BUSY`.
        let mut configuration = tdb.database();
        configuration.pool_max = 30;
        let db = tdb.db_for(&configuration);
        let mut outbound = crate::testing::outbound(core_modules::native::NativeAddresses::none());
        outbound.principal_tokens = Some(crate::config::PrincipalTokens {
            identity_internal_url: identity,
            issuer_base: module_calls::ISSUER_BASE.to_owned(),
        });
        Self::on(tdb, db, private, outbound, Some(lookup)).await
    }

    /// With platform settings, kn-identity's internal listener at `identity` (its JWKS, kn-dev
    /// spec p4/07 C9) and the native modules at `native`.
    async fn with_identity(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        platform: &[(&str, &str)],
        identity: url::Url,
        native: core_modules::native::NativeAddresses,
    ) -> Self {
        let tdb = provisioned(pool, connect, platform).await;
        let db = tdb.db();
        let mut outbound = crate::testing::outbound(native);
        outbound.principal_tokens = Some(crate::config::PrincipalTokens {
            identity_internal_url: identity,
            issuer_base: module_calls::ISSUER_BASE.to_owned(),
        });
        Self::on(tdb, db, false, outbound, None).await
    }

    /// Every connection through PgBouncer in transaction mode.
    async fn through_pgbouncer(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = provisioned(pool, connect, &[]).await;
        let db = tdb.db_for(&tdb.database_via_pgbouncer());
        Self::on(
            tdb,
            db,
            false,
            crate::testing::outbound(core_modules::native::NativeAddresses::none()),
            None,
        )
        .await
    }

    async fn on(
        tdb: TestDatabase,
        db: Db,
        private: bool,
        outbound: crate::config::Outbound,
        module_lookup: Option<core_modules::call::SharedLookup>,
    ) -> Self {
        let (registry, emitter, grants, pipeline, _) = Parts::on(&db).await;
        let a = provisioned_tenant(&tdb, "tenant-a").await;
        let b = provisioned_tenant(&tdb, "tenant-b").await;
        let (server, nats) = if private { private_nats().await } else { nats().await };
        // As `settings::connect`: the service's transactions take their timeouts from settings
        // (`db.tenant-tx.statement-timeout-ms`, …), which a kn-dev spec p3/06 C13 test lowers.
        let timeouts = core_settings::SettingsTimeouts::new(DbOptions::default());
        let served = db.clone().with_timeouts(Arc::new(timeouts.clone()));
        let tenants = TenantRegistry::new(served.clone());
        let settings = crate::settings::over(&served, &tenants);
        timeouts.bind(settings.clone());
        let running =
            Running::start_with_lookup(served, nats.clone(), settings, tenants, outbound, module_lookup).await;
        running.wait_ready().await;
        Self {
            tdb,
            db,
            registry,
            pipeline,
            grants,
            emitter,
            a,
            b,
            running,
            http: reqwest::Client::new(),
            nats,
            _server: Arc::new(server),
        }
    }

    /// A signed request: the assertion names `tenant` and `user`, the URL `path`.
    async fn call(
        &self,
        method: Method,
        path: &str,
        tenant: &T,
        user: Option<Uuid>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        read(self.send(method, path, tenant, user, body).await).await
    }

    /// [`Self::call`]'s response, headers included.
    async fn send(
        &self,
        method: Method,
        path: &str,
        tenant: &T,
        user: Option<Uuid>,
        body: Option<Value>,
    ) -> reqwest::Response {
        let path = &crate::testing::wire_path(self.registry.prefixes(), path);
        let body = body.map(|b| crate::testing::wire_body(self.registry.prefixes(), &b));
        self.send_exact(method, path, tenant, user, body).await
    }

    /// Sends a deliberately exact public wire request without rewriting ids. Used for the
    /// negative contract checks of malformed, bare and wrong-prefix IDs.
    async fn send_exact(
        &self,
        method: Method,
        path: &str,
        tenant: &T,
        user: Option<Uuid>,
        body: Option<Value>,
    ) -> reqwest::Response {
        let assertion = self.running.assertion(tenant.uuid(), user, method.as_str(), path);
        let mut request = self
            .http
            .request(method, self.running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        request.send().await.unwrap()
    }

    async fn get(&self, path: &str, tenant: &T, user: Uuid) -> (StatusCode, Value) {
        self.call(Method::GET, path, tenant, Some(user), None).await
    }

    pub(crate) async fn internal(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = self.http.request(method, self.running.url(path));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        read(request.send().await.unwrap()).await
    }

    async fn scope(&self, tenant: &T) -> TenantScope {
        TenantRegistry::new(self.db.clone())
            .scope(tenant.id)
            .await
            .unwrap()
            .unwrap()
    }

    /// Takes the seeded schedules `names` off the clock in both tenants: the next slot of each is
    /// a day away, and none of their runs is under way. For a test that does such a job's work
    /// itself: this process's scheduler runs the same schedules, so a slot that comes due during
    /// the test does the work first. Call it before preparing the rows the job acts on. A run now
    /// still works, and the schedule's config stays as seeded.
    async fn off_the_clock(&self, names: &[&str]) {
        let mut admin = self.tdb.admin().await;
        for name in names {
            // Waits for a scheduler pass that holds the row, whose run the count below then sees.
            let moved = sqlx::query("UPDATE scheduled_job SET next_run_at = now() + interval '1 day' WHERE name = $1")
                .bind(name)
                .execute(&mut admin)
                .await
                .unwrap();
            assert!(moved.rows_affected() > 0, "no schedule is named {name}");
            let mut under_way = 1_i64;
            for _ in 0..600 {
                under_way = sqlx::query_scalar(
                    "SELECT count(*) FROM job_run r JOIN scheduled_job s ON s.id = r.scheduled_job_id \
                     WHERE s.name = $1 AND r.status IN ('QUEUED', 'RUNNING')",
                )
                .bind(name)
                .fetch_one(&mut admin)
                .await
                .unwrap();
                if under_way == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert_eq!(under_way, 0, "a scheduled run of {name} never ended");
        }
    }

    async fn profile(&self, tenant: &T, name: &str) -> Uuid {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.uuid())
            .bind(name)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn write_user(&self, tenant: &T, actor: &Actor, id: Option<Uuid>, body: Value) -> Result<Record, WriteError> {
        // User cases exercise the actual production prepared/narrowed HTTP path. Trusted
        // fixture maintenance remains an explicitly labelled, guarded platform transaction.
        if let Actor::User { tenant_id, user_id, .. } = actor {
            assert_eq!(*tenant_id, tenant.id, "test user targets its asserted tenant");
            let (status, answer) = if let Some(id) = id {
                self.patch(tenant, *user_id, "users", &id.to_string(), body).await
            } else {
                self.post(tenant, *user_id, "users", body).await
            };
            return match status {
                StatusCode::OK | StatusCode::CREATED => {
                    let mut row = record(answer["data"]["attributes"].clone());
                    row.insert("id".into(), answer["data"]["id"].clone());
                    Ok(row)
                }
                StatusCode::BAD_REQUEST => Err(WriteError::Validation(vec![core_metadata::error::FieldError::new(
                    "_record",
                    code(&answer),
                    detail(&answer),
                )])),
                StatusCode::FORBIDDEN => Err(WriteError::Forbidden(detail(&answer).into())),
                StatusCode::NOT_FOUND => Err(WriteError::NotFound),
                StatusCode::CONFLICT if code(&answer) == "USER_ANONYMIZED" => Err(WriteError::Conflict {
                    code: "USER_ANONYMIZED",
                    detail: detail(&answer).into(),
                    meta: serde_json::Map::new(),
                }),
                StatusCode::CONFLICT if code(&answer) == LAST => Err(WriteError::Conflict {
                    code: LAST,
                    detail: detail(&answer).into(),
                    meta: serde_json::Map::new(),
                }),
                _ => panic!("unexpected user write outcome: {status} {answer}"),
            };
        }
        let mut tx = self.db.begin_platform("test: closed trusted user write").await.unwrap();
        tx.security_metadata_exclusive(tenant.id).await.unwrap();
        if id.is_some() {
            sqlx::query("SELECT pg_advisory_xact_lock($1)")
                .bind(0x6b6e_5f61_646d_696e_i64)
                .execute(tx.conn())
                .await
                .unwrap();
        }
        let request = Request::testing(actor, None, None);
        let users = self.registry.get(USERS).unwrap();
        let written = match id {
            None => {
                self.pipeline
                    .create(&mut Tx::PlatformFor(&mut tx, tenant.id), &request, users, record(body))
                    .await
            }
            Some(id) => {
                self.pipeline
                    .update(
                        &mut Tx::PlatformFor(&mut tx, tenant.id),
                        &request,
                        users,
                        id,
                        record(body),
                    )
                    .await
            }
        };
        match written {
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

    /// A user of `tenant` on the profile `profile`, made by a platform writer.
    async fn user(&self, tenant: &T, email: &str, profile: &str) -> Uuid {
        let profile = self.profile(tenant, profile).await;
        let body = json!({"email": email, "firstName": "Test", "lastName": "User", "profileId": profile});
        id_of(&self.write_user(tenant, &PLATFORM, None, body).await.unwrap())
    }

    /// A user of `a` whose profile holds `API_ACCESS`, `MANAGE_WORKFLOWS` and `VIEW_SETUP` and may create, read
    /// and edit `collection`, but may not read `users`. Kn-dev spec p3/06 C17 (b) took
    /// `MANAGE_WORKFLOWS` from the seeded Solution Manager, which these tests used.
    async fn blind_author(&self, collection: &str) -> Uuid {
        let admin = self.a.admin;
        let (status, body) = self
            .post(&self.a, admin, "profiles", json!({"name": "Blind Author"}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = body["data"]["id"].as_str().unwrap().to_owned();
        for permission in ["API_ACCESS", "MANAGE_WORKFLOWS", "VIEW_SETUP"] {
            let grant = json!({"profileId": profile, "permissionName": permission});
            let (status, body) = self.post(&self.a, admin, "profile-system-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let id = self.collection_id(&self.a, collection).await;
        let object = json!({"profileId": profile, "collectionId": id,
            "canCreate": true, "canRead": true, "canEdit": true});
        let (status, body) = self.post(&self.a, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.user(&self.a, "blind@tenant-a.example.com", "Blind Author").await
    }

    async fn execute(&self, sql: &'static str, a: Uuid, b: Uuid) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(sql).bind(a).bind(b).execute(&mut admin).await.unwrap();
    }
}

/// `GET path` sent and read as it is: no id is turned into a wire id or back.
async fn raw(h: &Harness, path: &str, tenant: &T, user: Uuid) -> (StatusCode, Value) {
    let assertion = h.running.assertion(tenant.uuid(), Some(user), "GET", path);
    let response = h
        .http
        .get(h.running.url(path))
        .header(kn_service::assertion::HEADER, assertion)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.bytes().await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Read the literal public JSON:API wire document, without the legacy harness's UUID normalization.
async fn read_exact(response: reqwest::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.bytes().await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn read(response: reqwest::Response) -> (StatusCode, Value) {
    let status = response.status();
    // An internal route speaks UUIDs (kn-protocol `openapi/internal`), except the module routes
    // (kn-dev spec p10/09 R38).
    let path = response.url().path();
    let public = !path.starts_with("/internal/") || path.starts_with("/internal/modules/");
    let bytes = response.bytes().await.unwrap();
    let mut body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    if public {
        crate::testing::assert_wire_errors(&body);
    }
    crate::testing::unwire_value(&mut body);
    (status, body)
}

pub(crate) fn code(body: &Value) -> &str {
    body["errors"][0]["code"].as_str().unwrap_or_default()
}

fn detail(body: &Value) -> &str {
    body["errors"][0]["detail"].as_str().unwrap_or_default()
}

/// `GET /{slug}/api/me`: the caller's `principals` resource.
fn me_resource(tenant: &T) -> String {
    format!("/{}/api/me", tenant.slug)
}

fn me(tenant: &T, what: &str) -> String {
    format!("/{}/api/me/{what}", tenant.slug)
}

fn admin_path(tenant: &T, rest: &str) -> String {
    format!("/{}/api/admin/{rest}", tenant.slug)
}

fn forbidden_detail(error: &WriteError) -> &str {
    match error {
        WriteError::Forbidden(detail) => detail,
        other => panic!("not a 403: {other:?}"),
    }
}

// --- Caller identity (C22, C24) ---
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = provisioned(pool, connect, &[]).await;
    assert_ne!(
        provisioned_tenant(&tdb, "tenant-a").await.id,
        provisioned_tenant(&tdb, "tenant-b").await.id
    );
}

/// C22: no assertion is `401`, whatever identity headers a caller sends; a `tid` other than the
/// URL's tenant is `401`; a `tid`-only assertion has no user; health needs no assertion.
#[sqlx::test(migrations = false)]
async fn the_caller_comes_only_from_the_assertion(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = me_resource(&h.a);
    let forged = h
        .http
        .get(h.running.url(&path))
        .header("x-user-id", h.a.admin.to_string())
        .header("x-tenant-id", h.a.uuid().to_string())
        .header("x-user-profile-id", Uuid::now_v7().to_string())
        .send()
        .await
        .unwrap();
    let (status, body) = read(forged).await;
    assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"));

    let (status, _) = h.call(Method::GET, &path, &h.b, Some(h.a.admin), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "tid of another tenant");
    let (status, _) = h.call(Method::GET, &path, &h.a, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no sub on a signed-in route");
    // The assertion binds the method and the path: replayed on another route it fails.
    let assertion = h
        .running
        .assertion(h.a.uuid(), Some(h.a.admin), "GET", &me(&h.a, "permissions"));
    let replayed = h
        .http
        .get(h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion)
        .send()
        .await
        .unwrap();
    assert_eq!(replayed.status(), StatusCode::UNAUTHORIZED);

    // A non-admin's forged headers do not make it a platform admin.
    let forged_admin = h
        .http
        .get(h.running.url(&admin_path(&h.b, "tenants")))
        .header(
            kn_service::assertion::HEADER,
            h.running
                .assertion(h.b.uuid(), Some(h.b.admin), "GET", &admin_path(&h.b, "tenants")),
        )
        .header("x-user-id", h.a.admin.to_string())
        .header("x-platform-admin", "true")
        .send()
        .await
        .unwrap();
    assert_eq!(forged_admin.status(), StatusCode::FORBIDDEN);

    let health = h
        .http
        .get(h.running.url("/actuator/health/liveness"))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);
}

/// C24: an unknown or suspended tenant is `404` `TENANT_NOT_FOUND` in core; a user who is missing
/// or not `ACTIVE` is `401`.
#[sqlx::test(migrations = false)]
async fn core_checks_the_tenant_and_the_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let unknown = T {
        id: h.b.id,
        slug: "no-such-tenant",
        admin: h.b.admin,
    };
    let (status, body) = h.get(&me_resource(&unknown), &unknown, unknown.admin).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "TENANT_NOT_FOUND"));
    assert_eq!(detail(&body), "Tenant not found: no-such-tenant");

    let (status, _) = h.get(&me_resource(&h.b), &h.b, Uuid::now_v7()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "unknown user");
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    assert_eq!(h.get(&me_resource(&h.b), &h.b, member).await.0, StatusCode::OK);
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2",
        h.b.uuid(),
        member,
    )
    .await;
    assert_eq!(
        h.get(&me_resource(&h.b), &h.b, member).await.0,
        StatusCode::UNAUTHORIZED,
        "inactive user"
    );

    let body = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let path = admin_path(&h.a, &format!("tenants/{}", h.b.uuid()));
    let (status, _) = h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = h.get(&me_resource(&h.b), &h.b, h.b.admin).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "TENANT_NOT_FOUND"));
}

// --- /api/me (R22–R28, C18) ---

/// R22, R23, R25, R28, C10: the caller's identity; every profile row, false ones included;
/// `MANAGE_TENANTS` only from the grant. C18: read per request, with no event.
#[sqlx::test(migrations = false)]
async fn me_answers_the_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = format!("/{}/api/me", h.a.slug);
    let (status, body) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = &body["data"];
    assert_eq!(data["type"], json!("principals"));
    assert_eq!(data["id"], json!(h.a.admin.to_string()));
    assert_eq!(data["links"]["self"], json!(path));
    assert_eq!(data["attributes"]["email"], json!("admin@tenant-a.example.com"));
    assert_eq!(
        data["relationships"]["profile"]["data"]["id"],
        json!(h.profile(&h.a, "System Administrator").await.to_string())
    );
    assert!(body.get("included").is_none(), "permissions only on include");
    let (_, body) = h.get(&format!("{path}?include=permissions"), &h.a, h.a.admin).await;
    assert_eq!(body["included"][0]["type"], json!("principal-permissions"));
    assert_eq!(
        body["included"][0]["attributes"]["systemPermissions"]["MANAGE_TENANTS"],
        json!(true)
    );
    let (status, body) = h.get(&format!("{path}?include=tenant"), &h.a, h.a.admin).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_QUERY"));

    let (_, body) = h.get(&me(&h.a, "permissions"), &h.a, h.a.admin).await;
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_TENANTS"],
        json!(true)
    );
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_USERS"],
        json!(true)
    );
    // Spec p2/04 R11: every collection the caller can see, with its effective access.
    assert_eq!(
        body["data"]["attributes"]["objectPermissions"]["permissions"],
        json!({"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false})
    );
    assert_eq!(
        body["data"]["attributes"]["objectPermissions"]["profiles"],
        json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true})
    );
    assert!(body["data"]["attributes"]["fieldPermissions"].is_object());
    let (_, body) = h.get(&me(&h.b, "permissions"), &h.b, h.b.admin).await;
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_TENANTS"],
        json!(false)
    );

    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (_, body) = h.get(&me(&h.b, "permissions"), &h.b, member).await;
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["API_ACCESS"],
        json!(true)
    );
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_USERS"],
        json!(false)
    );
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_TENANTS"],
        json!(false)
    );
    // C18: a profile change shows on the next call.
    let admin_profile = h.profile(&h.b, "System Administrator").await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
        .bind(admin_profile)
        .bind(member)
        .execute(&mut admin)
        .await
        .unwrap();
    let (_, body) = h.get(&me(&h.b, "permissions"), &h.b, member).await;
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_USERS"],
        json!(true)
    );
}

/// Spec p2/09a C2: the manifest lists only the routes the caller may open, and only the setup
/// categories they name; private revalidation; `401` without a user, `403` without `API_ACCESS`, `400`
/// for a query parameter.
#[sqlx::test(migrations = false)]
async fn the_ui_manifest_lists_what_the_caller_may_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = format!("/{}/api/ui/manifest", h.b.slug);
    let names = |body: &Value, kind: &str| -> Vec<String> {
        body["included"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|resource| resource["type"] == kind)
            .map(|resource| resource["attributes"]["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let response = h.send(Method::GET, &path, &h.b, Some(h.b.admin), None).await;
    assert_eq!(response.headers()["cache-control"], "private, no-cache");
    assert!(response.headers().contains_key("etag"));
    assert_eq!(response.headers()["content-type"], "application/vnd.api+json");
    let (status, admin) = read(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(admin["data"]["type"], json!("ui-manifests"));
    assert_eq!(admin["data"]["id"], json!(h.b.admin));
    let get_with_validator = |tag: &str| {
        let assertion = h.running.assertion(h.b.uuid(), Some(h.b.admin), "GET", &path);
        h.http
            .get(h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("if-none-match", tag)
    };
    let fresh = h.send(Method::GET, &path, &h.b, Some(h.b.admin), None).await;
    let tag = fresh.headers()["etag"].to_str().unwrap();
    let unchanged = get_with_validator(tag).send().await.unwrap();
    assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
    assert!(unchanged.bytes().await.unwrap().is_empty());
    assert_eq!(
        get_with_validator("\"old\"").send().await.unwrap().status(),
        StatusCode::OK
    );
    let routes = names(&admin, "ui-routes");
    assert!(routes.contains(&"core.setup".to_owned()), "{routes:?}");
    let setup = admin["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["attributes"]["name"] == "core.setup")
        .unwrap();
    assert_eq!(setup["attributes"]["target"]["ref"], json!("core.setup"));
    assert!(setup["attributes"].get("enabled").is_none());
    assert_eq!(
        setup["links"]["self"],
        json!(format!("/{}/api/ui-routes/{}", h.b.slug, setup["id"].as_str().unwrap()))
    );
    assert!(!names(&admin, "ui-setup-categories").is_empty());

    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h.get(&path, &h.b, member).await;
    assert_eq!(status, StatusCode::OK);
    let routes = names(&body, "ui-routes");
    assert!(routes.contains(&"core.app.home".to_owned()), "{routes:?}");
    assert!(
        body["included"]
            .as_array()
            .unwrap()
            .iter()
            .all(|resource| resource["attributes"]["area"] != "setup"),
        "a member gets no setup route: {routes:?}"
    );
    assert_eq!(names(&body, "ui-setup-categories"), Vec::<String>::new());

    let (status, body) = h.call(Method::GET, &path, &h.b, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&body), "UNAUTHORIZED");

    let (status, body) = h.get(&format!("{path}?include=routes"), &h.b, member).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(code(&body), "INVALID_QUERY");
    assert_eq!(body["errors"][0]["source"]["parameter"], json!("include"));

    let profile = h.profile(&h.b, "Standard User").await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM profile_system_permission WHERE profile_id = $1 AND permission_name = 'API_ACCESS'")
        .bind(profile)
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = h.get(&path, &h.b, member).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(code(&body), "FORBIDDEN");
}

/// C10 (finding 15): a profile row naming `MANAGE_TENANTS` never confers the grant.
#[sqlx::test(migrations = false)]
async fn profile_rows_never_confer_the_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let profile = h.profile(&h.b, "System Administrator").await;
    h.execute(
        "INSERT INTO profile_system_permission (id, tenant_id, profile_id, permission_name, updated_at) \
         VALUES (gen_random_uuid(), $1, $2, 'MANAGE_TENANTS', now())",
        h.b.uuid(),
        profile,
    )
    .await;
    let (_, body) = h.get(&me(&h.b, "permissions"), &h.b, h.b.admin).await;
    assert_eq!(
        body["data"]["attributes"]["systemPermissions"]["MANAGE_TENANTS"],
        json!(false)
    );
    assert_eq!(
        h.get(&admin_path(&h.b, "tenants"), &h.b, h.b.admin).await.0,
        StatusCode::FORBIDDEN
    );
    let path = format!("/internal/principals/{}/{}", h.b.uuid(), h.b.admin);
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["platformAdmin"], json!(false));
    assert!(
        !body["systemPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("MANAGE_TENANTS"))
    );
}

// --- Platform tenant API (C2, C4, C5, C26, R5, R9–R11) ---

/// R9, finding 13: only a platform admin, checked before the body is read.
#[sqlx::test(migrations = false)]
async fn the_platform_api_needs_the_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let own = format!("tenants/{}", h.b.uuid());
    let grant = format!("platform-admins/{}", Uuid::now_v7());
    for (method, rest, body) in [
        (Method::GET, "tenants", None),
        (Method::POST, "tenants", Some(json!("not a document"))),
        (Method::GET, own.as_str(), None),
        (
            Method::PATCH,
            own.as_str(),
            Some(json!({"data": {"type": "tenants", "attributes": {"name": "Mine"}}})),
        ),
        (Method::GET, "platform-admins", None),
        (
            Method::POST,
            "platform-admins",
            Some(json!({"data": {"type": "platform-admins", "attributes": {
                "granteeTenantId": h.b.uuid(), "granteeUserId": h.b.admin}}})),
        ),
        (Method::DELETE, grant.as_str(), None),
    ] {
        let path = admin_path(&h.b, rest);
        let (status, body) = h.call(method.clone(), &path, &h.b, Some(h.b.admin), body).await;
        assert_eq!(
            (status, code(&body), detail(&body)),
            (StatusCode::FORBIDDEN, "FORBIDDEN", "Platform admin required"),
            "{method} {path}"
        );
    }
}

/// R5, R10, R11, C2, C4, C5, C11, C26: list, create, read, change and decommission a tenant.
#[sqlx::test(migrations = false)]
async fn tenant_lifecycle_through_the_platform_api(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let call = |method: Method, rest: String, body: Option<Value>| {
        let path = admin_path(&h.a, &rest);
        let h = &h;
        async move { h.call(method, &path, &h.a, Some(h.a.admin), body).await }
    };
    let (status, body) = call(Method::GET, "tenants".into(), None).await;
    assert_eq!(status, StatusCode::OK);
    let slugs: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["attributes"]["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["tenant-a", "tenant-b"]);
    assert_eq!(body["meta"]["page"]["total"], json!(2));
    let (_, body) = call(
        Method::GET,
        "tenants?filter[slug][eq]=tenant-b&page[size]=500".into(),
        None,
    )
    .await;
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    assert_eq!(body["meta"]["page"]["size"], json!(200));
    assert_eq!(body["meta"]["page"]["requestedSize"], json!(500));
    assert_eq!(body["meta"]["page"]["clamped"], json!(true));

    let create = json!({"data": {"type": "tenants", "attributes": {
        "slug": " Tenant-C ", "name": "Tenant C", "adminEmail": "Admin@Tenant-C.example.com",
        "status": "SUSPENDED", "parentTenantId": h.a.uuid()}}});
    let (status, body) = read_exact(
        h.send(
            Method::POST,
            &admin_path(&h.a, "tenants"),
            &h.a,
            Some(h.a.admin),
            Some(create.clone()),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["slug"], json!("tenant-c"));
    assert_eq!(attributes["status"], json!("ACTIVE"), "status is not on the allow-list");
    assert_eq!(attributes["parentTenantId"], Value::Null);
    let first_admin_id = body["meta"]["adminUserId"].as_str().unwrap();
    assert!(first_admin_id.starts_with("usr_"), "{body}");
    let first_admin = h.registry.prefixes().stored("users", first_admin_id).unwrap();
    let c = T {
        id: TenantId::from_uuid(crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()).unwrap(),
        slug: "tenant-c",
        admin: first_admin,
    };
    // Runtime first-admin trigger/receipt is source-finalized only after package/profile effects.
    let work = &body["meta"]["adminIdentityWork"];
    assert!(Uuid::parse_str(work["id"].as_str().unwrap()).is_ok());
    assert_eq!(work["subjectGeneration"].as_str().unwrap().len(), 130);
    let path = format!("/{}/api/users/{first_admin_id}", c.slug);
    let (status, row) = read_exact(h.send_exact(Method::GET, &path, &c, Some(c.admin), None).await).await;
    assert_eq!(status, StatusCode::OK, "{row}");
    assert_eq!(row["data"]["id"], first_admin_id);
    let request_id = Uuid::now_v7();
    let (receipt_status, receipt) = h.internal(Method::POST,"/internal/identity-security/creation-receipts",Some(TOKEN),Some(json!({"schemaVersion":1,"requestId":request_id,"tenantId":c.uuid(),"userId":c.admin,"operationId":work["id"]}))).await;
    assert_eq!(receipt_status, StatusCode::OK, "{receipt}");
    assert_eq!(receipt["requestId"], json!(request_id));
    assert_eq!(receipt["origin"], json!("RUNTIME_FIRST_ADMIN"));
    assert_eq!(receipt["subjectGeneration"], work["subjectGeneration"]);
    assert_eq!(receipt["initiator"]["credentialKind"], json!("OIDC"));
    // C11: the writing pod serves the new tenant at once (local echo).
    assert_eq!(h.get(&me_resource(&c), &c, c.admin).await.0, StatusCode::OK);
    let (status, body) = call(Method::POST, "tenants".into(), Some(create)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let reserved = json!({"data": {"type": "tenants", "attributes": {
        "slug": "internal", "name": "Reserved", "adminEmail": "admin@reserved.example.com"}}});
    let (status, body) = call(Method::POST, "tenants".into(), Some(reserved)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(code(&body), "reserved", "{body}");
    let missing = json!({"data": {"type": "tenants", "attributes": {"slug": "tenant-d", "name": "D"}}});
    let (status, body) = call(Method::POST, "tenants".into(), Some(missing)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/adminEmail")
    );

    let one = format!("tenants/{}", c.uuid());
    let id = c.uuid();
    let patch = |attributes: Value| Some(json!({"data": {"type": "tenants", "id": id, "attributes": attributes}}));
    let (status, body) = call(Method::GET, one.clone(), None).await;
    assert_eq!(
        (status, body["data"]["attributes"]["name"].clone()),
        (StatusCode::OK, json!("Tenant C"))
    );
    let (status, body) = call(
        Method::PATCH,
        one.clone(),
        patch(json!({"name": "Renamed", "slug": "tenant-c"})),
    )
    .await;
    assert_eq!(
        (status, body["data"]["attributes"]["name"].clone()),
        (StatusCode::OK, json!("Renamed"))
    );
    let (status, body) = call(Method::PATCH, one.clone(), patch(json!({"slug": "tenant-z"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "immutable", "{body}");
    // C26: the platform admin is never stamped into the target tenant.
    let mut admin = h.tdb.admin().await;
    let stamped: Option<Uuid> = sqlx::query_scalar("SELECT updated_by FROM tenant WHERE id = $1")
        .bind(c.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(stamped, None);

    let (status, _) = call(Method::PATCH, one.clone(), patch(json!({"status": "SUSPENDED"}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.get(&me_resource(&c), &c, c.admin).await.0, StatusCode::NOT_FOUND);
    let (status, body) = call(Method::PATCH, one.clone(), patch(json!({"status": "PROVISIONING"}))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "INVALID_STATUS_TRANSITION")
    );
    let (status, _) = call(Method::PATCH, one.clone(), patch(json!({"status": "ACTIVE"}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.get(&me_resource(&c), &c, c.admin).await.0, StatusCode::OK);
    let (status, _) = call(Method::PATCH, one.clone(), patch(json!({"status": "DECOMMISSIONED"}))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(Method::PATCH, one.clone(), patch(json!({"name": "Again"}))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "INVALID_STATUS_TRANSITION")
    );
    let (status, _) = call(Method::DELETE, one, None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let (_, body) = call(Method::GET, "tenants?filter[status][eq]=DECOMMISSIONED".into(), None).await;
    assert_eq!(body["meta"]["page"]["total"], json!(1));
}

// --- The grant (C10, C23, C26; findings 7, 8, 9) ---

/// C10, C26, findings 7 and 9: grant, list, duplicate, revoke (the row stays), and the last
/// effective grant stays, whether by revoke or by suspending its tenant. A revoke stops the
/// caller at once.
#[sqlx::test(migrations = false)]
async fn platform_admins_are_granted_and_revoked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let call = |method: Method, rest: String, body: Option<Value>| {
        let path = admin_path(&h.a, &rest);
        let h = &h;
        async move { h.call(method, &path, &h.a, Some(h.a.admin), body).await }
    };
    let (status, body) = read_exact(
        h.send(
            Method::GET,
            &admin_path(&h.a, "platform-admins"),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let first = body["data"][0]["id"].as_str().unwrap().to_owned();
    assert!(first.starts_with("pad_"));
    let (status, one) = read_exact(
        h.send_exact(
            Method::GET,
            &admin_path(&h.a, &format!("platform-admins/{first}")),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"], body["data"][0]);
    let stored = crate::testing::parse_any(&first).unwrap();
    for (invalid, reason) in [
        (stored.to_string(), "bareUuid"),
        (
            h.registry.prefixes().wire("users", &stored.to_string()),
            "wrongIdPrefix",
        ),
        ("bad-id".into(), "malformed"),
    ] {
        let path = admin_path(&h.a, &format!("platform-admins/{invalid}"));
        let (status, bad) = read(h.send_exact(Method::GET, &path, &h.a, Some(h.a.admin), None).await).await;
        assert_eq!((status, code(&bad)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
        assert_eq!(bad["errors"][0]["meta"]["reason"], reason);
        assert_eq!(bad["errors"][0]["meta"]["expectedPrefix"], "pad");
    }

    assert_eq!(
        body["data"][0]["attributes"]["email"],
        json!("admin@tenant-a.example.com")
    );
    assert_eq!(body["data"][0]["attributes"]["slug"], json!("tenant-a"));

    let (status, body) = call(Method::DELETE, format!("platform-admins/{first}"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST));
    let suspend = json!({"data": {"type": "tenants", "id": h.a.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let (status, body) = call(Method::PATCH, format!("tenants/{}", h.a.uuid()), Some(suspend)).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST));

    let grant = |user: Uuid, tenant: Uuid| {
        Some(json!({"data": {"type": "platform-admins", "attributes": {
            "granteeTenantId": tenant, "granteeUserId": user}}}))
    };
    let (status, body) = call(
        Method::POST,
        "platform-admins".into(),
        grant(Uuid::now_v7(), h.b.uuid()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a user: {body}");
    let portal = h.user(&h.b, "portal@tenant-b.example.com", "Standard User").await;
    h.execute(
        "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2",
        h.b.uuid(),
        portal,
    )
    .await;
    let (status, _) = call(Method::POST, "platform-admins".into(), grant(portal, h.b.uuid())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a portal user");
    let (status, body) = call(Method::POST, "platform-admins".into(), grant(h.b.admin, h.b.uuid())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["type"], json!("platform-admins"));
    let (status, body) = call(Method::POST, "platform-admins".into(), grant(h.b.admin, h.b.uuid())).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "DUPLICATE"));
    let (_, body) = call(Method::GET, "platform-admins".into(), None).await;
    assert_eq!(body["data"].as_array().unwrap().len(), 2);

    let (status, _) = call(Method::DELETE, format!("platform-admins/{first}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let mut admin = h.tdb.admin().await;
    let (revoked_at, revoked_by): (Option<i64>, Option<Uuid>) =
        sqlx::query_as("SELECT extract(epoch FROM revoked_at)::bigint, revoked_by FROM platform_admin WHERE id = $1")
            .bind(crate::testing::parse_any(&first).unwrap())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(revoked_at.is_some(), "the row stays, revoked");
    assert_eq!(revoked_by, Some(h.a.admin));
    // The revoke stops the caller at once.
    let (status, _) = call(Method::GET, "platform-admins".into(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .call(
            Method::DELETE,
            &admin_path(&h.b, &format!("platform-admins/{first}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "already revoked");
}

/// Finding 7: two concurrent revokes of the last two grants leave one effective grant.
#[sqlx::test(migrations = false)]
async fn concurrent_revokes_keep_one_effective_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
    let mut admin = h.tdb.admin().await;
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform_admin WHERE revoked_at IS NULL ORDER BY id")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(ids.len(), 2);
    let (one, two) = tokio::join!(
        h.grants.revoke(&PLATFORM, None, ids[0]),
        h.grants.revoke(&PLATFORM, None, ids[1])
    );
    let outcomes = [
        one.map_err(|e| e.code().to_owned()),
        two.map_err(|e| e.code().to_owned()),
    ];
    assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1, "{outcomes:?}");
    assert!(
        outcomes
            .iter()
            .any(|o| o.as_ref().err().map(String::as_str) == Some(LAST_PLATFORM_ADMIN))
    );
    assert_eq!(h.grants.effective(|_| false).await.unwrap(), 1);
}

/// Finding 7: a users write that moves the last holder out of `ACTIVE` is refused.
#[sqlx::test(migrations = false)]
async fn deactivating_the_last_holder_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let platform_admin = Actor::PlatformAdmin {
        user_id: h.a.admin,
        home_tenant_id: h.a.id,
    };
    let inactive = json!({"status": "INACTIVE"});
    match h
        .write_user(&h.a, &platform_admin, Some(h.a.admin), inactive.clone())
        .await
    {
        Err(WriteError::Conflict { code, .. }) => assert_eq!(code, LAST_PLATFORM_ADMIN),
        other => panic!("not refused: {other:?}"),
    }
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
    h.write_user(&h.a, &platform_admin, Some(h.a.admin), inactive)
        .await
        .unwrap();
    assert_eq!(h.grants.effective(|_| false).await.unwrap(), 1);
}

// --- The users access stages (R15, C23; findings 1, 11, 17) ---

/// R15, findings 11 and 17: `Actor::User` needs `MANAGE_USERS` or `MODIFY_ALL_DATA` (the `users`
/// collection's `writePermission` since spec p1/08, checked by the permission hook of every
/// collection) to create or update a user, before any value is checked; `PlatformAdmin` and
/// `Platform` pass.
#[sqlx::test(migrations = false)]
async fn permission_stage_by_actor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let as_member = Actor::User {
        tenant_id: h.b.id,
        user_id: member,
        via: None,
        credential: Default::default(),
    };
    let taken = json!({"email": "admin@tenant-b.example.com", "firstName": "Copy"});
    let refused = h.write_user(&h.b, &as_member, None, taken).await.unwrap_err();
    assert_eq!(
        forbidden_detail(&refused),
        permission_detail("create", "users"),
        "403, not 400 unique"
    );
    let refused = h
        .write_user(&h.b, &as_member, Some(h.b.admin), json!({"firstName": "Eve"}))
        .await
        .unwrap_err();
    assert_eq!(forbidden_detail(&refused), permission_detail("edit", "users"));

    let as_admin = Actor::User {
        tenant_id: h.b.id,
        user_id: h.b.admin,
        via: None,
        credential: Default::default(),
    };
    let created = h
        .write_user(&h.b, &as_admin, None, json!({"email": "new@tenant-b.example.com"}))
        .await
        .unwrap();
    let platform_admin = Actor::PlatformAdmin {
        user_id: h.a.admin,
        home_tenant_id: h.a.id,
    };
    for actor in [platform_admin, PLATFORM] {
        h.write_user(&h.b, &actor, Some(id_of(&created)), json!({"firstName": "Grace"}))
            .await
            .unwrap();
    }
}

/// C23, finding 1: a principal field of a grant holder changes only by a platform admin; other
/// fields by any users writer; a revoked grant no longer protects.
#[sqlx::test(migrations = false)]
async fn grant_holder_is_managed_by_platform_admins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
    let manager = h
        .user(&h.b, "manager@tenant-b.example.com", "System Administrator")
        .await;
    let as_manager = Actor::User {
        tenant_id: h.b.id,
        user_id: manager,
        via: None,
        credential: Default::default(),
    };
    for body in [
        json!({"email": "moved@tenant-b.example.com"}),
        json!({"username": "taken-over"}),
        json!({"status": "INACTIVE"}),
        json!({"profileId": h.profile(&h.b, "Standard User").await}),
    ] {
        let refused = h
            .write_user(&h.b, &as_manager, Some(h.b.admin), body.clone())
            .await
            .unwrap_err();
        assert_eq!(forbidden_detail(&refused), GRANT_HOLDER_DETAIL, "{body}");
    }
    h.write_user(
        &h.b,
        &as_manager,
        Some(h.b.admin),
        json!({"firstName": "Kept", "email": " Admin@Tenant-B.example.com "}),
    )
    .await
    .unwrap();
    // A holder (Actor::User with the grant) may.
    let as_holder = Actor::User {
        tenant_id: h.b.id,
        user_id: h.b.admin,
        via: None,
        credential: Default::default(),
    };
    h.write_user(&h.b, &as_holder, Some(h.b.admin), json!({"username": "holder"}))
        .await
        .unwrap();
    // Revoked: no longer protected.
    let mut admin = h.tdb.admin().await;
    let grant: Uuid =
        sqlx::query_scalar("SELECT id FROM platform_admin WHERE grantee_user_id = $1 AND revoked_at IS NULL")
            .bind(h.b.admin)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    h.grants.revoke(&PLATFORM, None, grant).await.unwrap();
    h.write_user(
        &h.b,
        &as_manager,
        Some(h.b.admin),
        json!({"email": "moved@tenant-b.example.com"}),
    )
    .await
    .unwrap();
}

/// C23: a grant waits for a users write holding the grantee's row, then sees what it wrote.
#[sqlx::test(migrations = false)]
async fn grant_and_holder_write_are_ordered_by_the_early_guard_and_row_lock(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.b).await;
    let mut write =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    write.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(write.conn())
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .execute(write.conn())
        .await
        .unwrap();
    let grants = h.grants.clone();
    let (tenant, user) = (h.b.uuid(), h.b.admin);
    let pending = tokio::spawn(async move { grants.grant(&PLATFORM, None, tenant, user).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!pending.is_finished(), "the grant waits for the row lock");
    sqlx::query("UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .execute(write.conn())
        .await
        .unwrap();
    write.commit().await.unwrap();
    let outcome = pending.await.unwrap();
    assert_eq!(
        outcome.unwrap_err().status(),
        StatusCode::BAD_REQUEST,
        "it read the committed row"
    );
}

// --- Security log (C26, finding 9) ---

/// The `action` of every `security` event.
#[derive(Clone, Default)]
struct Actions(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for Actions {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Action(Option<String>, bool);
        impl Visit for Action {
            fn record_str(&mut self, field: &Field, value: &str) {
                if field.name() == "action" {
                    self.0 = Some(value.to_owned());
                }
                if value.contains('@') {
                    self.1 = true;
                }
            }
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                let value = format!("{value:?}");
                if field.name() == "action" {
                    self.0 = Some(value.trim_matches('"').to_owned());
                }
                if value.contains('@') {
                    self.1 = true;
                }
            }
        }
        if event.metadata().target() != "security" {
            return;
        }
        let mut action = Action(None, false);
        event.record(&mut action);
        assert!(!action.1, "a security line holds no email");
        if let Some(action) = action.0 {
            self.0.lock().unwrap().push(action);
        }
    }
}

/// C26: a grant, a revoke, a tenant create and a status change each write one `security` line.
#[sqlx::test(migrations = false)]
async fn platform_actions_write_a_security_log_line(pool: PgPoolOptions, connect: PgConnectOptions) {
    let actions = Actions::default();
    // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(actions.clone()));
    let h = Harness::new(pool, connect).await;
    actions.0.lock().unwrap().clear();
    let call = |method: Method, rest: String, body: Option<Value>| {
        let path = admin_path(&h.a, &rest);
        let h = &h;
        async move { h.call(method, &path, &h.a, Some(h.a.admin), body).await }
    };
    let create = json!({"data": {"type": "tenants", "attributes": {
        "slug": "tenant-c", "name": "C", "adminEmail": "admin@tenant-c.example.com"}}});
    let (status, body) = call(Method::POST, "tenants".into(), Some(create)).await;
    assert_eq!(status, StatusCode::CREATED);
    let c = body["data"]["id"].as_str().unwrap().to_owned();
    let suspend = json!({"data": {"type": "tenants", "id": c, "attributes": {"status": "SUSPENDED"}}});
    assert_eq!(
        call(Method::PATCH, format!("tenants/{c}"), Some(suspend)).await.0,
        StatusCode::OK
    );
    let grant = json!({"data": {"type": "platform-admins", "attributes": {
        "granteeTenantId": h.b.uuid(), "granteeUserId": h.b.admin}}});
    let (_, body) = call(Method::POST, "platform-admins".into(), Some(grant)).await;
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        call(Method::DELETE, format!("platform-admins/{id}"), None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        *actions.0.lock().unwrap(),
        [
            "tenant.create",
            "tenant.status.SUSPENDED",
            "platform-admin.grant",
            "platform-admin.revoke"
        ]
    );
}

/// Every field of every `security` event, as `name=value`.
#[derive(Clone, Default)]
struct SecurityLines(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for SecurityLines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Fields(Vec<String>);
        impl Visit for Fields {
            fn record_str(&mut self, field: &Field, value: &str) {
                self.0.push(format!("{}={value}", field.name()));
            }
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                self.0.push(format!("{}={value:?}", field.name()));
            }
        }
        if event.metadata().target() != "security" {
            return;
        }
        let mut fields = Fields(Vec::new());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0.join(" "));
    }
}

/// Spec p2/06 C8: a platform admin writes another tenant's setting in that tenant's
/// `TenantTx`: `NULL` audit stamps, a `SYSTEM` history version, and one `security` line per
/// write that names the admin, the tenant and the key, never the value.
#[sqlx::test(migrations = false)]
async fn nested_setting_write_stamps_null_and_logs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = SecurityLines::default();
    // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    lines.0.lock().unwrap().clear();
    let path = admin_path(&h.a, &format!("tenants/{}/setting-values", h.b.uuid()));
    let create = json!({"data": {"type": "setting-values", "attributes": {
        "key": "query.page-size.default", "scope": "tenant", "value": 77}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(create)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();

    let mut admin = h.tdb.admin().await;
    let stamps: (Uuid, Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT tenant_id, created_by, updated_by FROM setting_value WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(stamps, (h.b.uuid(), None, None), "the target tenant's row, NULL stamps");
    let history: Vec<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT tenant_id, change_source, changed_by FROM record_version WHERE record_id = $1")
            .bind(id)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(history, [(h.b.uuid(), "SYSTEM".to_owned(), None)]);

    let lines = lines.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(line.contains("action=tenant.setting.create"), "{line}");
    assert!(line.contains(&format!("actor_user_id={}", h.a.admin)), "{line}");
    assert!(line.contains(&format!("tenant_id={}", h.b.uuid())), "{line}");
    assert!(line.contains("setting=query.page-size.default"), "{line}");
    let named: Vec<&str> = line
        .split(' ')
        .filter_map(|f| f.split_once('=').map(|(n, _)| n))
        .collect();
    assert_eq!(
        named,
        [
            "message",
            "action",
            "actor_tenant_id",
            "actor_user_id",
            "tenant_id",
            "setting"
        ],
        "no value in the line"
    );
}

// --- Internal tenancy API (C3, C20, C24, findings 13, 15, 18, 20) ---

/// Finding 13: every internal route needs the internal token.
#[sqlx::test(migrations = false)]
async fn missing_or_wrong_internal_token_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let lookup = json!({"tenantId": h.a.uuid(), "login": "admin@tenant-a.example.com"});
    let login = json!({"tenantId": h.a.uuid()});
    let routes = [
        (Method::GET, "/internal/tenants".to_owned(), None),
        (Method::GET, format!("/internal/tenants/{}", h.a.uuid()), None),
        (Method::GET, "/internal/tenants/by-slug/tenant-a".to_owned(), None),
        (
            Method::GET,
            format!("/internal/tenants/{}/authz-head", h.a.uuid()),
            None,
        ),
        (
            Method::GET,
            format!("/internal/principals/{}/{}", h.a.uuid(), h.a.admin),
            None,
        ),
        (Method::POST, "/internal/users/lookup".to_owned(), Some(lookup)),
        (
            Method::POST,
            format!("/internal/users/{}/logins", h.a.admin),
            Some(login),
        ),
    ];
    for (method, path, body) in &routes {
        for token in [None, Some("wrong-token-0123456789abcdef0123456789")] {
            let (status, _) = h.internal(method.clone(), path, token, body.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path} {token:?}");
        }
        let (status, _) = h.internal(method.clone(), path, Some(TOKEN), body.clone()).await;
        assert!(status.is_success(), "{method} {path}: {status}");
    }
}

/// C3, C20, C24, R19, R20: the internal reads answer the committed state; a tenant that is not
/// routable has no principal and no sign-in.
#[sqlx::test(migrations = false)]
async fn internal_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.internal(Method::GET, "/internal/tenants", Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    let slugs: Vec<&str> = body["tenants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["tenant-a", "tenant-b"]);
    let (status, _) = h
        .internal(
            Method::GET,
            &format!("/internal/tenants/{}", Uuid::now_v7()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Spec p2/14: one tenant by slug, and the durable authorization head.
    let (status, body) = h
        .internal(Method::GET, "/internal/tenants/by-slug/tenant-b", Some(TOKEN), None)
        .await;
    assert_eq!((status, body["id"].clone()), (StatusCode::OK, json!(h.b.uuid())));
    let (status, _) = h
        .internal(Method::GET, "/internal/tenants/by-slug/nobody", Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = h
        .internal(
            Method::GET,
            &format!("/internal/tenants/{}/authz-head", h.a.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["generation"].as_u64().is_some(), "{body}");
    let (status, _) = h
        .internal(
            Method::GET,
            &format!("/internal/tenants/{}/authz-head", Uuid::now_v7()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Kn-dev spec p9/02 C14: the platform-admin flag holds only with the root binding.
    let principal = format!("/internal/principals/{}/{}?orgAssignment=root", h.a.uuid(), h.a.admin);
    let (status, body) = h.internal(Method::GET, &principal, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["platformAdmin"], json!(true));
    assert_eq!(body["status"], json!("ACTIVE"));
    assert!(
        !body["systemPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("MANAGE_TENANTS"))
    );

    let lookup = json!({"tenantId": h.b.uuid(), "login": " ADMIN@tenant-b.example.com "});
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/users/lookup",
            Some(TOKEN),
            Some(lookup.clone()),
        )
        .await;
    assert_eq!((status, body["userId"].clone()), (StatusCode::OK, json!(h.b.admin)));
    let logins = format!("/internal/users/{}/logins", h.b.admin);
    let login = json!({"tenantId": h.b.uuid()});
    let (status, _) = h
        .internal(Method::POST, &logins, Some(TOKEN), Some(login.clone()))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Suspend tenant b directly: the internal reads read the table, not a registry.
    h.execute(
        "UPDATE tenant SET status = 'SUSPENDED' WHERE id = $1 AND id <> $2",
        h.b.uuid(),
        Uuid::nil(),
    )
    .await;
    let (_, body) = h
        .internal(
            Method::GET,
            &format!("/internal/tenants/{}", h.b.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(body["status"], json!("SUSPENDED"));
    let principal = format!("/internal/principals/{}/{}", h.b.uuid(), h.b.admin);
    assert_eq!(
        h.internal(Method::GET, &principal, Some(TOKEN), None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.internal(Method::POST, "/internal/users/lookup", Some(TOKEN), Some(lookup))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.internal(Method::POST, &logins, Some(TOKEN), Some(login)).await.0,
        StatusCode::NOT_FOUND
    );
}

/// X4: the principal read carries its own tenant predicate: under `predicate_only_tx` (RLS off)
/// tenant `b`'s transaction does not find tenant `a`'s user.
#[sqlx::test(migrations = false)]
async fn principal_reads_are_tenant_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope_b = h.scope(&h.b).await;
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &scope_b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(
        core_authz::principal::read(&mut tx, h.a.admin, false)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        core_authz::principal::read(&mut tx, h.b.admin, false)
            .await
            .unwrap()
            .is_some()
    );
    tx.rollback().await.unwrap();
}

// --- Collection definitions (spec p1/07 Wizard API and Schema endpoint contracts) ---

/// `/{slug}/api/collection-definitions`, or one definition's path (spec p2/40 →
/// `collection-definitions`).
fn definitions_path(tenant: &T, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("/{}/api/collection-definitions/{name}", tenant.slug),
        None => format!("/{}/api/collection-definitions", tenant.slug),
    }
}

fn definition(name: &str, fields: Value) -> Value {
    json!({"data": {"type": "collection-definitions", "attributes": {
        "idPrefix": crate::testing::test_prefix(name), "name": name, "displayName": "Projects", "displayField": "title", "fields": fields}}})
}

fn names(resources: &Value) -> Vec<String> {
    resources
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["name"].as_str().unwrap().to_owned())
        .collect()
}

/// A definition may create the collection inactive: it answers `201` with the collection and its
/// fields, as for an active one, and the collection stays inactive.
#[sqlx::test(migrations = false)]
async fn define_answers_for_a_collection_created_inactive(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut body = definition("dormant", json!([{"name": "title", "type": "STRING"}]));
    body["data"]["attributes"]["active"] = json!(false);
    let response = h
        .send(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["id"], json!("dormant"));
    let collection = body["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["type"] == json!("collections"))
        .expect("the collection is included");
    assert_eq!(collection["attributes"]["active"], json!(false), "{body}");
}

/// C20 through the router; spec p2/40 → `collection-definitions`: `201` with `Location` equal to
/// `links.self`, the `collection-definitions` resource linking the `collections` record and its
/// `fields` in field order (audit fields first), both included; `displayFieldId` as a
/// relationship; the table exists at once; the definition read serves the new collection; R23's
/// `404`.
#[sqlx::test(migrations = false)]
async fn define_answers_the_collection_and_its_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([
        {"name": "title", "type": "STRING", "required": true},
        {"name": "budget", "type": "number"}
    ]);
    let response = h
        .send(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("projects", fields)),
        )
        .await;
    let location = response
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned());
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let data = &body["data"];
    let link = definitions_path(&h.b, Some("projects"));
    assert_eq!(data["type"], json!("collection-definitions"));
    assert_eq!(data["id"], json!("projects"));
    assert_eq!(data["links"]["self"], json!(link));
    assert_eq!(location.as_deref(), Some(link.as_str()));
    let id = data["relationships"]["collection"]["data"]["id"].as_str().unwrap();
    let included = body["included"].as_array().unwrap();
    let collection = included
        .iter()
        .find(|r| r["type"] == json!("collections"))
        .expect("the collection is included");
    assert_eq!(collection["id"], json!(id));
    assert_eq!(collection["attributes"]["name"], json!("projects"));
    assert_eq!(collection["attributes"]["currentVersion"], json!(1));
    let fields: Vec<&Value> = included.iter().filter(|r| r["type"] == json!("fields")).collect();
    let linked: Vec<&Value> = data["relationships"]["fieldRecords"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["id"])
        .collect();
    assert_eq!(
        linked,
        fields.iter().map(|f| &f["id"]).collect::<Vec<_>>(),
        "in field order"
    );
    let field_names = names(&Value::Array(fields.iter().map(|f| (*f).clone()).collect()));
    assert_eq!(field_names.len(), 6, "{field_names:?}");
    assert_eq!(field_names[4..], ["title".to_owned(), "budget".to_owned()]);
    assert!(
        fields[..4]
            .iter()
            .all(|f| f["attributes"]["systemMaintained"] == json!(true)),
        "audit fields first"
    );
    let budget = fields[5];
    assert_eq!(
        budget["attributes"]["fieldType"],
        json!("DOUBLE"),
        "aliases are stored canonical"
    );
    assert_eq!(
        budget["relationships"]["collectionId"]["data"],
        json!({"type": "collections", "id": id})
    );
    assert_eq!(
        collection["relationships"]["displayFieldId"]["data"],
        json!({"type": "fields", "id": fields[4]["id"]})
    );
    let mut admin = h.tdb.admin().await;
    let columns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns WHERE table_name = 'projects' \
         AND column_name IN ('title', 'budget')",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(columns, 2, "the table commits with the definition");

    let (status, body) = h.get(&definitions_path(&h.b, Some("projects")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["name"], json!("projects"));
    let schema_fields: Vec<&str> = body["data"]["attributes"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        schema_fields,
        field_names.iter().map(String::as_str).collect::<Vec<_>>()
    );
    let (status, body) = h.get(&definitions_path(&h.a, Some("projects")), &h.a, h.a.admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::NOT_FOUND, "COLLECTION_NOT_FOUND"),
        "tenant a has none"
    );
    assert_eq!(detail(&body), "Collection not found: projects");
}

/// A define whose bundle closes as it commits answers `201` once and writes one collection. The
/// commit bumps the revision; here every rebuild of the define's own echo is overtaken, as a
/// newer event would, so the bundle stays closed after the commit (as the lost echo of kn-dev gate
/// 42808228438 left it) and opens again shortly after. A rerun of the attempt after the commit
/// waited for the bundle, then answered `400 unique` for the create that succeeded.
#[sqlx::test(migrations = false)]
async fn a_define_whose_bundle_closes_at_the_commit_answers_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let h = Harness::new(pool, connect).await;
    let follower = Arc::clone(&h.running.authorization);
    let scope = h.scope(&h.b).await;
    let tenant = scope.id();
    assert!(
        follower.settled(tenant, Duration::from_secs(10)).await,
        "the bundle is open before the write"
    );
    let armed = Arc::new(AtomicBool::new(true));
    let closed = Arc::new(AtomicU64::new(0));
    {
        let (weak, armed, closed) = (Arc::downgrade(&follower), Arc::clone(&armed), Arc::clone(&closed));
        follower.on_build(move |built| {
            if built == tenant
                && armed.load(Ordering::SeqCst)
                && let Some(follower) = weak.upgrade()
            {
                follower.invalidate(tenant, core_authz::snapshot::Generation::default());
                closed.fetch_add(1, Ordering::SeqCst);
            }
        });
    }
    // Opens the bundle again once its closing builds have stopped for a while.
    let reopen = {
        let (follower, armed, closed, scope) = (
            Arc::clone(&follower),
            Arc::clone(&armed),
            Arc::clone(&closed),
            scope.clone(),
        );
        tokio::spawn(async move {
            loop {
                let seen = closed.load(Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(250)).await;
                if seen > 0 && closed.load(Ordering::SeqCst) == seen {
                    break;
                }
            }
            armed.store(false, Ordering::SeqCst);
            // On a loaded runner an echo of the define can still be building when the closing
            // builds pause: it invalidates this rebuild's ticket, and a superseded build publishes
            // nothing. Like a resynchronization, try again a few times; one unrivalled build
            // must publish.
            for _ in 0..10 {
                if follower.rebuild(&scope).await.unwrap() {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            false
        })
    };
    let fields = json!([{"name": "title", "type": "STRING"}]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("once", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["id"], json!("once"));
    let included = body["included"].as_array().unwrap();
    assert_eq!(
        included.iter().filter(|r| r["type"] == json!("fields")).count(),
        5,
        "the answer carries the defined fields, audit fields first: {body}"
    );
    assert!(closed.load(Ordering::SeqCst) > 0, "the commit closed the bundle");
    let reopened = tokio::time::timeout(Duration::from_secs(30), reopen)
        .await
        .expect("the bundle opens again")
        .unwrap();
    assert!(reopened, "the rebuild publishes the bundle");
    let rows = h
        .count(
            "SELECT count(*) FROM collection WHERE tenant_id = $1 AND name = 'once'",
            &h.b,
        )
        .await;
    assert_eq!(rows, 1, "the definition is written once");
    let (status, body) = h.get(&definitions_path(&h.b, Some("once")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Spec p2/10 K1, K3, K5, K6 through the router: `GET /api/collection-definitions` lists every
/// active collection once, sorted by name, each with `schema` (a config type's is its config
/// type schema) and `schemaHash` (the SHA-256 of its canonical form); `filter[name]`, `sort`,
/// paging, `fields[collection-definitions]`; the hash changes when a field is added.
#[sqlx::test(migrations = false)]
async fn definitions_list_serves_each_schema(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = definitions_path(&h.b, None);
    let fields = json!([
        {"name": "title", "type": "STRING", "required": true},
        {"name": "owner", "type": "LOOKUP", "required": true, "reference": {"collection": "users"}}
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("projects", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = body["data"]["attributes"].clone();
    assert_eq!(
        created["schemaHash"],
        json!(core_metadata::schema::schema_hash(&created["schema"])),
        "the create answers the schema too"
    );

    let (status, body) = h.get(&format!("{path}?page[size]=1000"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = body["data"].as_array().unwrap();
    let listed: Vec<&str> = data.iter().map(|r| r["id"].as_str().unwrap()).collect();
    let mut sorted = listed.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(listed, sorted, "sorted by name, each once");
    assert!(
        listed.contains(&"projects") && listed.contains(&"ui-routes"),
        "{listed:?}"
    );
    for resource in data {
        let attributes = &resource["attributes"];
        assert_eq!(attributes["schema"]["x-kn-type"], resource["id"]);
        assert_eq!(
            attributes["schemaHash"],
            json!(core_metadata::schema::schema_hash(&attributes["schema"]))
        );
    }
    let projects = data.iter().find(|r| r["id"] == json!("projects")).unwrap();
    let schema = &projects["attributes"]["schema"];
    assert!(
        schema.get("$id").is_none() && schema.get("x-kn-package").is_none(),
        "{schema}"
    );
    assert_eq!(schema["properties"]["owner"]["x-kn-ref"]["by"], json!("id"));
    assert_eq!(schema["required"], json!(["title", "owner"]));
    // A list item is the read's resource (`definition_reads::a_list_item_is_the_single_read`):
    // the create's attributes plus what a read adds for its caller.
    let mut read = projects["attributes"].clone();
    for added in ["relatedLists", "formulaTimeZone"] {
        assert!(read.as_object_mut().unwrap().remove(added).is_some(), "{added}");
    }
    assert_eq!(read, created, "the list and the create agree");
    let routes = data.iter().find(|r| r["id"] == json!("ui-routes")).unwrap();
    let (status, config) = h
        .get(
            &format!("/{}/api/admin/config/types/ui-routes", h.b.slug),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{config}");
    assert_eq!(
        routes["attributes"]["schema"], config["data"]["attributes"]["schema"],
        "K3: one generator, one document"
    );
    assert_eq!(
        routes["attributes"]["schemaHash"],
        config["data"]["attributes"]["schemaHash"]
    );

    let (status, body) = h
        .get(&format!("{path}?filter[name][eq]=projects"), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    let (_, body) = h
        .get(
            &format!("{path}?filter[name][in]=projects,ui-routes&sort=-name"),
            &h.b,
            h.b.admin,
        )
        .await;
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["ui-routes", "projects"]);
    let (_, body) = h.get(&format!("{path}?page[size]=1"), &h.b, h.b.admin).await;
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    assert_eq!(body["meta"]["page"]["size"], json!(1));
    assert_eq!(body["meta"]["page"]["total"], json!(listed.len()));
    assert!(body["links"]["next"].is_string(), "{body}");
    // Only the requested page is built, but it is the same slice of the same list, descending too.
    for sort in ["", "&sort=-name"] {
        let (_, whole) = h.get(&format!("{path}?page[size]=1000{sort}"), &h.b, h.b.admin).await;
        let whole = whole["data"].as_array().unwrap();
        let (_, page) = h
            .get(&format!("{path}?page[size]=3&page[number]=2{sort}"), &h.b, h.b.admin)
            .await;
        assert_eq!(
            page["data"].as_array().unwrap().as_slice(),
            &whole[3..6],
            "sort {sort:?}"
        );
        assert_eq!(page["meta"]["page"]["total"], json!(whole.len()));
    }
    let (_, body) = h
        .get(
            &format!("{path}?filter[name]=projects&fields[collection-definitions]=name,schemaHash"),
            &h.b,
            h.b.admin,
        )
        .await;
    let attributes = body["data"][0]["attributes"].as_object().unwrap();
    assert_eq!(attributes.keys().collect::<Vec<_>>(), ["name", "schemaHash"]);
    assert!(body["data"][0].get("relationships").is_none());
    for bad in [
        "filter[kind]=config",
        "sort=kind",
        "fields[collection-definitions]=nope",
    ] {
        let (status, body) = h.get(&format!("{path}?{bad}"), &h.b, h.b.admin).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{bad}: {body}"
        );
    }

    let collection_id = projects["relationships"]["collection"]["data"]["id"].as_str().unwrap();
    let field = json!({"data": {"type": "fields", "attributes": {"name": "code", "fieldType": "STRING"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection_id}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/{}/api/fields", h.b.slug),
            &h.b,
            Some(h.b.admin),
            Some(field),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, body) = h.get(&definitions_path(&h.b, Some("projects")), &h.b, h.b.admin).await;
    let after = &body["data"]["attributes"];
    assert_ne!(after["schemaHash"], created["schemaHash"], "K6: a field added");
    assert!(after["schema"]["properties"]["code"].is_object());
    let (_, again) = h.get(&definitions_path(&h.b, Some("projects")), &h.b, h.b.admin).await;
    assert_eq!(
        again["data"]["attributes"]["schemaHash"], after["schemaHash"],
        "no change, same hash"
    );

    // Spec p2/40 rule 2 (kn-dev spec p5/21 C9): one definition takes sparse fieldsets too.
    let one = definitions_path(&h.b, Some("projects"));
    let (status, body) = h
        .get(
            &format!("{one}?fields[collection-definitions]=name,fields,displayField,readOnly,kind"),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut keys: Vec<&String> = body["data"]["attributes"].as_object().unwrap().keys().collect();
    keys.sort_unstable();
    assert_eq!(keys, ["displayField", "fields", "kind", "name", "readOnly"]);
    assert!(body["data"].get("relationships").is_none(), "{body}");
    let (status, body) = h
        .get(
            &format!("{one}?include=collection&fields[collection-definitions]=name&fields[collections]=name"),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let included = body["included"].as_array().unwrap();
    assert_eq!(included.len(), 1, "{body}");
    assert_eq!(
        included[0]["attributes"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["name"]
    );
    let (status, body) = h
        .get(&format!("{one}?fields[collection-definitions]=nope"), &h.b, h.b.admin)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );
}

/// Spec p2/05 item 1 through the router: a core field type is read-only, so its delete answers
/// `403` even while a system field uses it (`EMAIL`, `email-suppressions.address`), never the
/// reference guard's `409 IN_USE`.
#[sqlx::test(migrations = false)]
async fn a_core_field_type_in_use_is_read_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id: Uuid = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM field_type WHERE tenant_id = $1 AND key = 'EMAIL'")
            .bind(h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let (status, body) = h.delete(&h.b, h.b.admin, "field-types", &id.to_string()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["errors"][0]["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("comes from core"),
        "{body}"
    );
}

/// C20 through the router: every error at once, code = the constraint (spec p1/03 R10), on its
/// pointer under `/data/attributes/`; nothing is written. A body that is not JSON is `400`
/// `INVALID_PAYLOAD`.
#[sqlx::test(migrations = false)]
async fn define_answers_every_error_on_its_pointer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = definitions_path(&h.b, None);
    let (status, _) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("projects", json!([{"name": "title", "type": "STRING"}]))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let refused = definition(
        "projects",
        json!([
            {"name": "id", "type": "STRING"},
            {"name": "ref", "type": "LOOKUP", "reference": {"collection": "no_such_collection"}},
            {"name": "fooBar", "type": "STRING"},
            {"name": "foo_bar", "type": "STRING"},
            {"name": "title", "type": "VECTOR"}
        ]),
    );
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(refused)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let mut errors: Vec<(String, String)> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            assert_eq!(e["title"], json!("Validation Error"));
            (
                e["source"]["pointer"].as_str().unwrap().to_owned(),
                e["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    errors.sort();
    let at = |pointer: &str, code: &str| (format!("/data/attributes/{pointer}"), code.to_owned());
    let mut expected = vec![
        at("name", "unique"),
        at("fields/0/name", "VALIDATION_FAILED"),
        at("fields/1/reference/collection", "VALIDATION_FAILED"),
        at("fields/3/name", "COLUMN_NAME_CONFLICT"),
        at("fields/4/type", "VALIDATION_FAILED"),
    ];
    expected.sort();
    assert_eq!(errors, expected);

    let response = h
        .http
        .post(h.running.url(&path))
        .header(
            kn_service::assertion::HEADER,
            h.running.assertion(h.b.uuid(), Some(h.b.admin), "POST", &path),
        )
        .header(kn_service::REQUEST_ID_HEADER, "define-req-1")
        .header("content-type", "application/vnd.api+json")
        .body("{not json")
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()[kn_service::REQUEST_ID_HEADER], "define-req-1");
    let (status, body) = read(response).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"));
    assert_eq!(detail(&body), core_authz::collections::NOT_JSON);
    // Spec p1/08 C4, R31 (slice 07's leftover): the request id and the path in `meta`.
    assert_eq!(
        body["errors"][0]["meta"],
        json!({"requestId": "define-req-1", "path": "/api/collection-definitions"})
    );
}

/// Spec p1/08 finding 9: `_define` needs the `collections` collection's `writePermission`
/// (`CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA`, data since spec p1/08 C34), refused
/// before the body is read (a body an admin gets `400` for is still `403`); the schema read
/// needs only a signed-in caller; no user is `401`. The profile is reread on every call (C18).
#[sqlx::test(migrations = false)]
async fn define_needs_the_collections_write_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = definitions_path(&h.b, None);
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let bad = json!({"nope": true});
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(member), Some(bad.clone())).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"));
    assert_eq!(detail(&body), "Insufficient permissions for create on collections");
    let (status, _) = h
        .call(Method::POST, &path, &h.b, Some(h.b.admin), Some(bad.clone()))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an admin reaches the body");
    let (status, _) = h.call(Method::POST, &path, &h.b, None, Some(bad)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h
        .call(Method::GET, &definitions_path(&h.b, Some("projects")), &h.b, None, None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let projects = definition("projects", json!([{"name": "title", "type": "STRING"}]));
    let (status, _) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(projects)).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = h.get(&definitions_path(&h.b, Some("projects")), &h.b, member).await;
    assert_eq!(status, StatusCode::OK, "metadata reads need no permission: {body}");

    let (status, body) = h
        .post(&h.b, h.b.admin, "profiles", json!({"name": "Metadata customizer"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    // Spec p2/24 §7: a caller without READ pays the stored-value closure, and can add READ.
    for permission in ["API_ACCESS", "MODIFY_ALL_DATA", "VIEW_ALL_DATA", "VIEW_SETUP"] {
        let (status, body) = h
            .post(
                &h.b,
                h.b.admin,
                "profile-system-permissions",
                json!({"profileId": profile, "permissionName": permission}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    h.write_user(&h.b, &PLATFORM, Some(member), json!({"profileId": profile}))
        .await
        .unwrap();
    let tasks = definition("tasks", json!([{"name": "title", "type": "STRING"}]));
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(member), Some(tasks)).await;
    assert_eq!(status, StatusCode::CREATED, "MODIFY_ALL_DATA defines too: {body}");
}

// --- The record routes' gate (spec p1/08 C34, Q9; spec p1/06 §9 item 17) ---

fn api_path(tenant: &T, rest: &str) -> String {
    format!("/{}/api/{rest}", tenant.slug)
}

/// C34, Q9 (finding 9): through the record routes, a member gets `403` with today's gateway text
/// on a setup collection's write before the body is read (`collections`, `fields`), and on a
/// `users` read or write; reading `collections` needs nothing; an admin passes.
#[sqlx::test(migrations = false)]
async fn record_routes_check_the_collection_permissions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let invalid = json!({"data": {"attributes": {"nope": true}}});
    for (method, rest, refused) in [
        (Method::POST, "collections".to_owned(), "create on collections"),
        (Method::POST, "fields".to_owned(), "create on fields"),
        (Method::GET, "users".to_owned(), "read on users"),
        (Method::GET, format!("users/{}", h.b.admin), "read on users"),
        (Method::PATCH, format!("users/{member}"), "edit on users"),
        (Method::POST, "profiles".to_owned(), "create on profiles"),
        (
            Method::POST,
            "profile-system-permissions".to_owned(),
            "create on profile-system-permissions",
        ),
    ] {
        let body = (method != Method::GET).then(|| invalid.clone());
        let (status, response) = h
            .call(method.clone(), &api_path(&h.b, &rest), &h.b, Some(member), body)
            .await;
        assert_eq!(
            (status, code(&response)),
            (StatusCode::FORBIDDEN, "FORBIDDEN"),
            "{method} {rest}"
        );
        assert_eq!(detail(&response), format!("Insufficient permissions for {refused}"));
    }
    let (status, body) = h.get(&api_path(&h.b, "collections"), &h.b, member).await;
    assert_eq!(status, StatusCode::OK, "metadata reads need no permission: {body}");
    let (status, body) = h.get(&api_path(&h.b, "users"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["id"] == h.b.admin.to_string())
    );
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "collections"),
            &h.b,
            Some(h.b.admin),
            Some(invalid),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an admin reaches the body: {body}");
}

/// Q9: an anonymous caller (an assertion without `sub`) is `401` on a record route, an unknown
/// collection included (spec p2/25 C11: the two look alike); a signed-in member reads and
/// writes a user collection, which has no permission in Phase 1; a record of another tenant is
/// `404`.
#[sqlx::test(migrations = false)]
async fn anonymous_is_401_on_a_user_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let projects = definition("projects", json!([{"name": "title", "type": "STRING"}]));
    let define = definitions_path(&h.b, None);
    let (status, _) = h
        .call(Method::POST, &define, &h.b, Some(h.b.admin), Some(projects.clone()))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = h
        .call(
            Method::POST,
            &definitions_path(&h.a, None),
            &h.a,
            Some(h.a.admin),
            Some(projects),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = h.call(Method::GET, &api_path(&h.b, "projects"), &h.b, None, None).await;
    assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"));
    let (status, body) = h
        .call(Method::GET, &api_path(&h.b, "nothing-here"), &h.b, None, None)
        .await;
    assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"));

    let (status, body) = h
        .post(&h.b, h.b.admin, "profiles", json!({"name": "Project author"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    assert_eq!(
        h.post(
            &h.b,
            h.b.admin,
            "profile-system-permissions",
            json!({"profileId": profile, "permissionName": "API_ACCESS"})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let mut metadata = h.tdb.admin().await;
    let collection: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'projects'")
        .bind(h.b.uuid())
        .fetch_one(&mut metadata)
        .await
        .unwrap();
    assert_eq!(
        h.post(
            &h.b,
            h.b.admin,
            "profile-object-permissions",
            json!({"profileId": profile, "collectionId": collection, "canCreate": true, "canRead": true})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let member = h.user(&h.b, "member@tenant-b.example.com", "Project author").await;
    let title = json!({"data": {"type": "projects", "attributes": {"title": "Roadmap"}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "projects"),
            &h.b,
            Some(member),
            Some(title.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["createdBy"]["data"]["id"],
        member.to_string()
    );
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, _) = h.get(&api_path(&h.b, &format!("projects/{id}")), &h.b, member).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = h.get(&api_path(&h.a, &format!("projects/{id}")), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another tenant's record");
}

/// Spec p1/06 R8 and C22 (`public_route_takes_a_tid_only_assertion`): the tenant view takes an
/// assertion with `tid` only and answers the URL's tenant with `name` and `slug` alone; another
/// tenant's id is `404`; no assertion is `401`.
#[sqlx::test(migrations = false)]
async fn public_route_takes_a_tid_only_assertion(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.call(Method::GET, &api_path(&h.b, "tenants"), &h.b, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = body["data"].as_array().unwrap();
    assert_eq!(data.len(), 1);
    assert_eq!(data[0]["id"], h.b.uuid().to_string());
    let keys: Vec<&String> = data[0]["attributes"].as_object().unwrap().keys().collect();
    let mut keys: Vec<&str> = keys.into_iter().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["name", "slug"]);
    assert_eq!(data[0]["attributes"]["slug"], h.b.slug);

    let one = api_path(&h.b, &format!("tenants/{}", h.b.uuid()));
    let (status, body) = h.call(Method::GET, &one, &h.b, None, None).await;
    assert_eq!(
        (status, body["data"]["attributes"]["name"].as_str()),
        (StatusCode::OK, Some("Tenant tenant-b"))
    );
    let other = api_path(&h.b, &format!("tenants/{}", h.a.uuid()));
    let (status, _) = h.call(Method::GET, &other, &h.b, Some(h.b.admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let unsigned = h
        .http
        .get(h.running.url(&api_path(&h.b, "tenants")))
        .send()
        .await
        .unwrap();
    assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED);
}

/// Spec p1/06 C2 and X5: `tenants` is read-only through the generic API. Every write to
/// `/api/tenants` or `/api/tenants/{id}` answers `403 READ_ONLY_COLLECTION`, to a tenant admin
/// and to a platform admin alike, before the body is read (a body that is not a document gets the
/// same answer), and changes nothing; a caller without `sub` is `401`. Negotiation runs first
/// (spec p2/40 D3): a `POST` or `PATCH` with no JSON:API body is `415`.
#[sqlx::test(migrations = false)]
async fn tenants_writes_are_read_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let rename = json!({"data": {"type": "tenants", "attributes": {"name": "Renamed"}}});
    for (tenant, user) in [(&h.b, h.b.admin), (&h.a, h.a.admin)] {
        let one = format!("tenants/{}", tenant.uuid());
        let documents = vec![Some(rename.clone()), Some(json!("not a document"))];
        for (method, rest, bodies) in [
            (Method::POST, "tenants".to_owned(), documents.clone()),
            (Method::PATCH, one.clone(), documents.clone()),
            (Method::DELETE, one, vec![None]),
        ] {
            for body in bodies {
                let (status, response) = h
                    .call(method.clone(), &api_path(tenant, &rest), tenant, Some(user), body)
                    .await;
                assert_eq!(
                    (status, code(&response)),
                    (StatusCode::FORBIDDEN, "READ_ONLY_COLLECTION"),
                    "{method} {rest}: {response}"
                );
                assert_eq!(detail(&response), "Collection 'tenants' is read-only");
            }
        }
    }
    let (status, _) = h
        .call(Method::POST, &api_path(&h.b, "tenants"), &h.b, None, Some(rename))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no sub");
    let one = api_path(&h.b, &format!("tenants/{}", h.b.uuid()));
    let (status, body) = h.call(Method::GET, &one, &h.b, None, None).await;
    assert_eq!(
        (status, body["data"]["attributes"]["name"].as_str()),
        (StatusCode::OK, Some("Tenant tenant-b")),
        "nothing changed"
    );
}

/// The record gate holds one pooled connection at a time (spec p1/08 step 4, §9): it reads the
/// caller's grant before the request's transaction opens, so a pool of one connection serves a
/// signed-in record request, for a grant holder and for a tenant admin, and concurrent requests
/// do not each wait for a second connection until the acquire timeout (`503 DATABASE_BUSY`).
#[sqlx::test(migrations = false)]
async fn a_record_request_holds_one_connection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut database = h.tdb.database();
    database.pool_max = 1;
    let options = DbOptions {
        min_idle: 0,
        acquire_timeout: Duration::from_secs(5),
        ..DbOptions::default()
    };
    let (_server, nats) = nats().await;
    let running = Running::start(Db::connect(&database, options).unwrap(), nats).await;
    running.wait_ready().await;
    let mut requests = tokio::task::JoinSet::new();
    for (tenant, user) in [
        (&h.a, h.a.admin),
        (&h.b, h.b.admin),
        (&h.a, h.a.admin),
        (&h.b, h.b.admin),
    ] {
        let path = api_path(tenant, "users");
        let request = h
            .http
            .get(running.url(&path))
            .header(
                kn_service::assertion::HEADER,
                running.assertion(tenant.uuid(), Some(user), "GET", &path),
            )
            .timeout(Duration::from_secs(30));
        requests.spawn(async move { read(request.send().await.unwrap()).await });
    }
    while let Some(done) = requests.join_next().await {
        let (status, body) = done.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

/// Kn-dev spec p3/06 C3: the record entry splits at the transaction, so a write holds one
/// pooled connection too: identity, the grant and convergence run before its transaction opens,
/// and nothing inside it takes a second. Concurrent creates on a pool of one all succeed.
#[sqlx::test(migrations = false)]
async fn http_write_holds_one_connection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "collections",
            json!({"name": "widgets", "displayName": "Widgets"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = body["data"]["id"].as_str().unwrap().to_owned();
    let field = json!({"data": {"type": "fields", "attributes": {"name": "label", "fieldType": "STRING"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "fields"),
            &h.b,
            Some(h.b.admin),
            Some(field),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut database = h.tdb.database();
    database.pool_max = 1;
    let options = DbOptions {
        min_idle: 0,
        acquire_timeout: Duration::from_secs(5),
        ..DbOptions::default()
    };
    let (_server, nats) = nats().await;
    let running = Running::start(Db::connect(&database, options).unwrap(), nats).await;
    running.wait_ready().await;
    let path = api_path(&h.b, "widgets");
    let mut requests = tokio::task::JoinSet::new();
    for n in 0..4 {
        let request = h
            .http
            .post(running.url(&path))
            .header(
                kn_service::assertion::HEADER,
                running.assertion(h.b.uuid(), Some(h.b.admin), "POST", &path),
            )
            .header("content-type", "application/vnd.api+json")
            .body(json!({"data": {"type": "widgets", "attributes": {"label": format!("w{n}")}}}).to_string())
            .timeout(Duration::from_secs(30));
        requests.spawn(async move { read(request.send().await.unwrap()).await });
    }
    while let Some(done) = requests.join_next().await {
        let (status, body) = done.unwrap();
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

/// C34 (spec p1/06's `atomic_operations_check_the_permission`; atomic operations are a later
/// row): the permission hook runs in the pipeline's stage 1a for every write path, not only the
/// record routes. A member's direct pipeline write to `collections` is refused; a trusted
/// actor's is not.
#[sqlx::test(migrations = false)]
async fn every_write_path_checks_the_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let as_member = Actor::User {
        tenant_id: h.b.id,
        user_id: member,
        via: None,
        credential: Default::default(),
    };
    let scope = h.scope(&h.b).await;
    let collections = h.registry.get(core_model::kernel::COLLECTIONS).unwrap();
    for (actor, refused) in [(&as_member, true), (&PLATFORM, false)] {
        let mut tx =
            h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let request = Request::testing(actor, None, None);
        let written = h
            .pipeline
            .create(
                &mut Tx::Tenant(&mut tx),
                &request,
                collections,
                record(json!({"name": "widgets", "displayName": "Widgets", "idPrefix": "wdg"})),
            )
            .await;
        tx.rollback().await.unwrap();
        match written {
            Err(error) if refused => {
                assert_eq!(
                    forbidden_detail(&error),
                    "Insufficient permissions for create on collections"
                );
            }
            Ok(_) if !refused => {}
            other => panic!("{actor:?}: {other:?}"),
        }
    }
}

// --- Profiles and the permissions catalog (spec p2/04) ---

fn attributes(body: &Value) -> &Value {
    &body["data"]["attributes"]
}

fn resource_id(body: &Value) -> String {
    body["data"]["id"].as_str().unwrap_or_default().to_owned()
}

/// A create document; the grant references (`profileId`, `collectionId`, `fieldId`) go in
/// `relationships` (spec p2/40 D6).
fn create_body(collection: &str, attributes: Value) -> Value {
    let Value::Object(mut attributes) = attributes else {
        panic!("attributes must be an object");
    };
    let mut relationships = serde_json::Map::new();
    for (field, kind) in [
        ("profileId", "profiles"),
        ("collectionId", "collections"),
        ("fieldId", "fields"),
        ("orgNodeId", "org-nodes"),
    ] {
        if let Some(id) = attributes.remove(field) {
            let linkage = if id.is_null() {
                Value::Null
            } else {
                json!({"type":kind,"id":id})
            };
            relationships.insert(field.to_owned(), json!({"data":linkage}));
        }
    }
    json!({"data": {"type": collection, "attributes": attributes, "relationships": relationships}})
}

impl Harness {
    pub(crate) async fn post(
        &self,
        tenant: &T,
        user: Uuid,
        collection: &str,
        attributes: Value,
    ) -> (StatusCode, Value) {
        let body = create_body(collection, attributes);
        self.call(
            Method::POST,
            &api_path(tenant, collection),
            tenant,
            Some(user),
            Some(body),
        )
        .await
    }

    async fn patch(
        &self,
        tenant: &T,
        user: Uuid,
        collection: &str,
        id: &str,
        attributes: Value,
    ) -> (StatusCode, Value) {
        let mut body = create_body(collection, attributes);
        body["data"]["id"] = json!(id);
        let path = api_path(tenant, &format!("{collection}/{id}"));
        self.call(Method::PATCH, &path, tenant, Some(user), Some(body)).await
    }

    pub(crate) async fn delete(&self, tenant: &T, user: Uuid, collection: &str, id: &str) -> (StatusCode, Value) {
        let path = api_path(tenant, &format!("{collection}/{id}"));
        self.call(Method::DELETE, &path, tenant, Some(user), None).await
    }

    async fn count(&self, sql: &'static str, tenant: &T) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql)
            .bind(tenant.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

/// C1, R17: the catalog holds the core and module entries (kn-dev spec p5/12 C15 added kn-notify's
/// `MANAGE_EMAIL_RELAY`), `MANAGE_TENANTS` the only platform-only one, and the API cannot write
/// it. C2: built-in profiles hold rows only for what they hold (spec p3/06 C17 took Solution
/// Manager's `MANAGE_WORKFLOWS`, kn-dev spec p3/11 C17 Contract Manager's `MANAGE_APPROVALS`;
/// System Administrator holds `MANAGE_EMAIL_RELAY`).
#[sqlx::test(migrations = false)]
async fn the_catalog_and_the_held_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .get(&api_path(&h.b, "permissions?page[size]=100"), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries = body["data"].as_array().unwrap();
    // Kn-dev spec p6/12 C34: GENERATE_DOCUMENTS and DELETE_DOCUMENTS; p8/02 R52: SEND_PUSH;
    // p9/01 C9: MANAGE_ORG_TREE; p9/10 R4: MANAGE_DOMAINS; p9/11 R25: VIEW_NODE_USAGE;
    // p9/12: OFFBOARD_ORG_NODES; p8/25 R12: MANAGE_RECORD_ENTRIES; p8/26: RUN_BULK_ACTIONS, EXPORT_RECORDS;
    // p6/17 R8: START_FORM_DOCUMENTS; p11/01 R45: CREATE_REPORTS;
    // p11/02 R21: SHARE_REPORTS, PUBLISH_REPORTS, MANAGE_REPORTS; p11/05 R17: EXPORT_REPORTS;
    // p11/06 R21: SEND_REPORT_COPIES, which no seeded profile holds.
    assert_eq!(entries.len(), 59);
    let platform_only: Vec<&str> = entries
        .iter()
        .filter(|e| e["attributes"]["platformOnly"] == json!(true))
        .map(|e| e["attributes"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(platform_only, ["MANAGE_TENANTS"]);
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "permissions",
            json!({"name": "CUSTOM", "displayName": "C", "category": "C"}),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "READ_ONLY_COLLECTION"));
    assert_eq!(
        h.count(
            "SELECT count(*) FROM profile_system_permission WHERE tenant_id = $1",
            &h.b
        )
        .await,
        // Kn-dev spec p6/12 C34: seven rows of GENERATE_DOCUMENTS and DELETE_DOCUMENTS;
        // p8/02 R52: one row of SEND_PUSH; p9/01 C9: System Administrator's MANAGE_ORG_TREE;
        // p9/10 R4: System Administrator's MANAGE_DOMAINS; p9/11 R25: its VIEW_NODE_USAGE;
        // p9/12 R22: its OFFBOARD_ORG_NODES; the p10 slices' grants (spec p10/03 to p10/19); p8/25 R12: its MANAGE_RECORD_ENTRIES;
        // p8/26 R9, R21: its RUN_BULK_ACTIONS and EXPORT_RECORDS; p6/17 R8: START_FORM_DOCUMENTS of the six INTERNAL profiles;
        // p11/01 R45: CREATE_REPORTS of the same six; p11/02 R21: SHARE_REPORTS of the same six, PUBLISH_REPORTS of
        // three and MANAGE_REPORTS of System Administrator; p11/05 R17: EXPORT_REPORTS of the same six.
        92
    );
}

/// R1, R6, R7, C5, C15: a custom profile is created, renamed and deleted with its grants; names
/// are unique; a built-in profile is fixed; `isSystem` is the packages'; a held profile stays.
#[sqlx::test(migrations = false)]
async fn profiles_are_tenant_data(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Auditors"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["isSystem"], json!(false));
    let profile = resource_id(&body);
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Auditors"})).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "unique"), "{body}");
    let (status, body) = h
        .post(&h.b, admin, "profiles", json!({"name": "X", "isSystem": true}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{body}"
    );
    let (status, body) = h
        .patch(&h.b, admin, "profiles", &profile, json!({"name": "Auditors 2"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let builtin = h.profile(&h.b, "Marketing User").await.to_string();
    let (status, body) = h
        .patch(&h.b, admin, "profiles", &builtin, json!({"description": "x"}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        detail(&body),
        "Profile 'Marketing User' is built in: its name, description and system permissions cannot be changed"
    );
    let (status, body) = h.delete(&h.b, admin, "profiles", &builtin).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        detail(&body),
        "Profile 'Marketing User' is built in and cannot be deleted"
    );

    // A built-in profile's system grants are fixed; its object grants are not (R14).
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-system-permissions",
            json!({"profileId": builtin, "permissionName": "VIEW_SETUP"}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let users_collection = h.collection_id(&h.b, "users").await;
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-object-permissions",
            json!({"profileId": builtin, "collectionId": users_collection, "canRead": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Grants: one per pair, a catalog name, never MANAGE_TENANTS.
    let grant = |name: &str| json!({"profileId": profile, "permissionName": name});
    let (status, body) = h
        .post(&h.b, admin, "profile-system-permissions", grant("API_ACCESS"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(&h.b, admin, "profile-system-permissions", grant("API_ACCESS"))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "unique"), "{body}");
    let (status, body) = h
        .post(&h.b, admin, "profile-system-permissions", grant("NO_SUCH"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(detail(&body), "Unknown permission 'NO_SUCH'");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/permissionName")
    );
    let (status, body) = h
        .post(&h.b, admin, "profile-system-permissions", grant("MANAGE_TENANTS"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        detail(&body),
        "Permission 'MANAGE_TENANTS' is held only through the platform-admin grant"
    );
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-object-permissions",
            json!({"profileId": profile, "collectionId": users_collection, "canRead": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // R7: a held profile is not deleted, and keeps its grants.
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let mut db = h.tdb.admin().await;
    sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
        .bind(crate::testing::parse_any(&profile).unwrap())
        .bind(member)
        .execute(&mut db)
        .await
        .unwrap();
    let (status, body) = h.delete(&h.b, admin, "profiles", &profile).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REFERENCED_RECORD"),
        "{body}"
    );
    assert_eq!(
        detail(&body),
        format!(
            "Record '{profile}' in collection 'profiles' is still referenced by other records and cannot be deleted"
        )
    );
    let standard = h.profile(&h.b, "Standard User").await;
    sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
        .bind(standard)
        .bind(member)
        .execute(&mut db)
        .await
        .unwrap();

    // R6, C12: its grants go with it, each a config delete with its version (the pipeline
    // enqueues its ConfigChanged with it).
    let before = h
        .count(
            "SELECT count(*) FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
             WHERE v.tenant_id = $1 AND v.change_type = 'DELETED' AND c.name LIKE 'profile-%-permissions'",
            &h.b,
        )
        .await;
    let (status, body) = h.delete(&h.b, admin, "profiles", &profile).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let grants_left = h
        .count(
            "SELECT (SELECT count(*) FROM profile_system_permission WHERE tenant_id = $1 AND profile_id NOT IN \
             (SELECT id FROM profile)) + (SELECT count(*) FROM profile_object_permission WHERE tenant_id = $1 \
             AND profile_id NOT IN (SELECT id FROM profile))",
            &h.b,
        )
        .await;
    assert_eq!(grants_left, 0);
    let after = h
        .count(
            "SELECT count(*) FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
             WHERE v.tenant_id = $1 AND v.change_type = 'DELETED' AND c.name LIKE 'profile-%-permissions'",
            &h.b,
        )
        .await;
    assert_eq!(after - before, 2, "one version per deleted grant (C12)");
}

/// C3, C4, C7, R9–R12: `/api/me/permissions` reports every grantable permission and the access
/// model for every served collection, and the restricted fields of readable collections.
#[sqlx::test(migrations = false)]
async fn me_reports_the_access_model(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Readers"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for name in ["API_ACCESS", "VIEW_ALL_DATA"] {
        let grant = json!({"profileId": profile, "permissionName": name});
        assert_eq!(
            h.post(&h.b, admin, "profile-system-permissions", grant).await.0,
            StatusCode::CREATED
        );
    }
    let define = definition(
        "accounts",
        json!([{"name": "title", "type": "STRING"}, {"name": "secret", "type": "STRING"}, {"name": "fixed", "type": "STRING"}]),
    );
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(admin),
            Some(define),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .get(&api_path(&h.b, "fields?filter[name][eq]=secret"), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let secret = body["data"][0]["id"].as_str().unwrap().to_owned();
    let grant = json!({"profileId": profile, "fieldId": secret, "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.b, admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-field-permissions",
            json!({"profileId": profile, "fieldId": secret, "visibility": "MASKED"}),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "enum"), "{body}");

    let member = h.user(&h.b, "reader@tenant-b.example.com", "Standard User").await;
    let mut db = h.tdb.admin().await;
    sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
        .bind(crate::testing::parse_any(&profile).unwrap())
        .bind(member)
        .execute(&mut db)
        .await
        .unwrap();
    let (status, body) = h.get(&me(&h.b, "permissions"), &h.b, member).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let system = body["data"]["attributes"]["systemPermissions"].as_object().unwrap();
    assert_eq!(
        system.len(),
        59,
        "56 grantable entries (p11/06 R21: SEND_REPORT_COPIES; p11/05 R17: EXPORT_REPORTS; spec p10/14 R38: IMPERSONATE_USERS, IMPERSONATE_USERS_WRITE; the p10 permissions besides; kn-dev spec p5/12 C15: MANAGE_EMAIL_RELAY; p6/03: MANAGE_SANDBOXES; p6/10: MANAGE_EGRESS; p6/09: BULK_RECORD_JOBS; p6/12: GENERATE_DOCUMENTS, DELETE_DOCUMENTS; p8/02 R52: SEND_PUSH; p9/01 C9: MANAGE_ORG_TREE; p9/10 R4: MANAGE_DOMAINS; p9/11 R25: VIEW_NODE_USAGE; p9/12: OFFBOARD_ORG_NODES; p8/25 R12: MANAGE_RECORD_ENTRIES; p6/17 R8: START_FORM_DOCUMENTS; p11/01 R45: CREATE_REPORTS; p11/02 R21: SHARE_REPORTS, PUBLISH_REPORTS, MANAGE_REPORTS) and MANAGE_TENANTS: {system:?}"
    );
    assert_eq!(system["VIEW_ALL_DATA"], json!(true));
    assert_eq!(system["MANAGE_USERS"], json!(false));
    let read = json!({"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false});
    let objects = &body["data"]["attributes"]["objectPermissions"];
    assert_eq!(objects["accounts"], read, "VIEW_ALL_DATA reads a data collection");
    assert_eq!(objects["users"], read, "users' readPermission lists VIEW_ALL_DATA");
    assert_eq!(objects["permissions"], read);
    assert_eq!(objects["profiles"], read);
    assert_eq!(
        body["data"]["attributes"]["fieldPermissions"],
        json!({
            "accounts": {"secret": "HIDDEN"},
            // Closure-derived (spec p2/24 §1): the checks read `global-picklists`, `ui-views`,
            // `ui-menus`, `ui-slot-assignments` and `scheduled-jobs`, which need VIEW_SETUP; a
            // `trigger-types` key is named by `flows`, which need MANAGE_WORKFLOWS.
            // Kn-dev spec p3/11 B15: `approval-processes` name fields and collections by key and
            // are read by approvals admins and definers, which this reader is not.
            // Kn-dev spec p10/04 R1: the `ledger` attribute's check reads `seal-rules`, which need
            // CUSTOMIZE_APPLICATION.
            "collections": {"ledger": "READ_ONLY", "name": "READ_ONLY", "ownerField": "READ_ONLY"},
            "components": {"key": "READ_ONLY"},
            // Spec p3/05: the `credentials` reference check reads the catalog's key.
            "credential-types": {"key": "READ_ONLY"},
            "fields": {"collectionId": "READ_ONLY", "name": "READ_ONLY", "picklist": "READ_ONLY"},
            "job-types": {"key": "READ_ONLY"},
            // Kn-dev spec p8/43 R7: an `llm-models` row names its protocol by key, and this reader
            // does not read models.
            "llm-protocols": {"key": "READ_ONLY"},
            // Kn-dev spec p9/11 R1: a `node-quotas` row names `org-node-types` by key, which
            // need MANAGE_ORG_TREE.
            "org-node-types": {"name": "READ_ONLY"},
            "permissions": {"name": "READ_ONLY"},
            // No `profile-system-permissions` entry: the signup guard's app lookup is an
            // invariant check, not a caller read (kn-dev spec p5/11; Phase 5 gate diagnostic 1,
            // P6), so a grant's `profileId` stays writable to a user admin.
            "profiles": {"name": "READ_ONLY"},
            "trigger-types": {"key": "READ_ONLY"},
            "ui-setup-categories": {"name": "READ_ONLY"},
        })
    );

    // The admin: every action on a data collection, read only on the catalog, no field grant.
    let (_, body) = h.get(&me(&h.b, "permissions"), &h.b, admin).await;
    assert_eq!(
        body["data"]["attributes"]["objectPermissions"]["accounts"],
        json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true})
    );
    assert_eq!(body["data"]["attributes"]["objectPermissions"]["permissions"], read);
    assert_eq!(body["data"]["attributes"]["fieldPermissions"], json!({}));

    // C10: a collection's delete deletes its object grants and its fields' field grants.
    let accounts = h.collection_id(&h.b, "accounts").await;
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-object-permissions",
            json!({"profileId": profile, "collectionId": accounts, "canEdit": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.delete(&h.b, admin, "collections", &accounts.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM profile_object_permission WHERE tenant_id = $1",
            &h.b
        )
        .await,
        0
    );
    assert_eq!(
        h.count(
            "SELECT count(*) FROM profile_field_permission WHERE tenant_id = $1",
            &h.b
        )
        .await,
        0
    );
}

impl Harness {
    async fn collection_id(&self, tenant: &T, name: &str) -> Uuid {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.uuid())
            .bind(name)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

// --- The config read API (spec p2/08 → API; spec p2/40 S4–S6, S9) ---

fn config_path(tenant: &T, rest: &str) -> String {
    format!("/{}/api/admin/config/{rest}", tenant.slug)
}

/// The five routes: the types (sorted, with the schema on one), a type's items (filters, paging),
/// the graph (`filter[type]`), dependants and dependencies (`maxDepth`, `meta.found`); `404` on
/// an unknown type, `400` on a bad parameter, `403` without `VIEW_SETUP`.
#[sqlx::test(migrations = false)]
async fn config_read_api(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let projects = definition("projects", json!([{"name": "title", "type": "STRING"}]));
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(admin),
            Some(projects),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = h.get(&config_path(&h.b, "types"), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);
    for name in ["collections", "fields", "field-types", "setting-values", "ui-routes"] {
        assert!(ids.contains(&name), "{name}: {ids:?}");
    }
    assert!(!ids.contains(&"users") && !ids.contains(&"tenants"));
    let first = &body["data"][0];
    assert_eq!(first["type"], json!("config-types"));
    assert!(
        first["attributes"].get("schema").is_none(),
        "the list leaves the schema out"
    );

    let (status, body) = h.get(&config_path(&h.b, "types/collections"), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["naturalKey"], json!(["name"]));
    assert_eq!(
        attributes["schema"]["$id"], attributes["schemaId"],
        "the schema is served as a value"
    );
    assert_eq!(
        body["data"]["links"]["self"],
        json!(config_path(&h.b, "types/collections"))
    );
    let (status, body) = h.get(&config_path(&h.b, "types/nope"), &h.b, admin).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
    assert_eq!(detail(&body), "Config type 'nope' not found");

    let items = config_path(&h.b, "types/fields/items?filter[key]=projects.title");
    let (status, body) = h.get(&items, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = &body["data"][0];
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(item["type"], json!("config-items"));
    assert_eq!(item["id"], json!("fields/projects.title"));
    assert_eq!(item["attributes"]["configType"], json!("fields"));
    assert_eq!(item["attributes"]["provenance"], json!("tenant"));
    assert_eq!(item["attributes"]["inTree"], json!(true));
    assert_eq!(item["attributes"]["content"]["collectionId"], json!("projects"));
    assert_eq!(item["attributes"]["content"]["fieldType"], json!("STRING"));
    let (status, body) = h
        .get(
            &config_path(&h.b, "types/field-types/items?filter[provenance]=core&page[size]=1"),
            &h.b,
            admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"][0]["attributes"]["inTree"], json!(false));
    assert!(body["meta"]["page"]["totalPages"].as_u64().unwrap() > 1, "{body}");
    assert!(body["links"]["next"].is_string(), "{body}");
    let (status, body) = h
        .get(
            &config_path(&h.b, "types/fields/items?filter[inTree]=maybe"),
            &h.b,
            admin,
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_QUERY"));
    assert_eq!(body["errors"][0]["source"]["parameter"], json!("filter[inTree]"));

    let (status, body) = h
        .get(&config_path(&h.b, "graph?filter[type]=collections,fields"), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let graph = &body["data"]["attributes"];
    assert_eq!(body["data"]["id"], json!("current"));
    assert_eq!(graph["hasCycle"], json!(false));
    assert!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["type"] == json!("collections") || n["type"] == json!("fields"))
    );
    assert_eq!(graph["nodeCount"], json!(graph["nodes"].as_array().unwrap().len()));
    assert!(graph["edges"].as_array().unwrap().iter().any(|e| e
        == &json!({"from": {"type": "fields", "key": "projects.title"},
                   "to": {"type": "collections", "key": "projects", "scope": "tenant"},
                   "path": "/collectionId", "onDelete": "cascade", "required": true, "missing": false})));

    let (status, body) = h
        .get(
            &config_path(&h.b, "types/collections/items/projects/dependants"),
            &h.b,
            admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["found"], json!(true));
    let title = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!("fields/projects.title"))
        .expect("the field depends on its collection");
    assert_eq!(title["meta"]["distance"], json!(1));
    assert_eq!(
        title["meta"]["edges"],
        json!([{"path": "/collectionId", "onDelete": "cascade", "required": true, "missing": false}])
    );
    let (status, body) = h
        .get(
            &config_path(&h.b, "types/fields/items/projects.title/dependencies?maxDepth=1"),
            &h.b,
            admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["collections/projects", "field-types/STRING"]);
    let (status, body) = h
        .get(
            &config_path(&h.b, "types/collections/items/nothing/dependants"),
            &h.b,
            admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!((&body["meta"]["found"], &body["data"]), (&json!(false), &json!([])));
    let (status, body) = h
        .get(
            &config_path(&h.b, "types/collections/items/projects/dependants?maxDepth=0"),
            &h.b,
            admin,
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_QUERY"));
    assert_eq!(body["errors"][0]["source"]["parameter"], json!("maxDepth"));

    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    for rest in [
        "types",
        "types/collections",
        "types/collections/items",
        "graph",
        "types/collections/items/projects/dependants",
    ] {
        let (status, body) = h.get(&config_path(&h.b, rest), &h.b, member).await;
        assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{rest}");
    }
}

mod me_profile;
mod pats;
mod portal_signups;

mod revisions;

mod tenant_documents;

pub(crate) mod ancestor_reads;
pub(crate) mod apis;
mod apply_prereqs;
mod approvals;
mod auth_methods;
mod bulk_jobs;
mod calculations;
mod cascades;
mod connected_apps;
mod connector_audit;
mod connectors;
mod lifecycles;
mod llm;
pub(crate) mod operation_plans;
mod request_evidence;
mod touch;

mod event_triggers;
mod field_security;
mod flow_launch;
mod flow_runs;
mod flow_scripts;
mod flows;
pub(crate) mod form_documents;
#[cfg(test)]
mod owner_guest;
mod page_links;
mod record_triggers;

mod runtime_faults;

pub(crate) mod certificates;
mod config_api;
pub(crate) mod config_export;
mod config_git;
mod config_items;
mod config_order;
mod config_plan;
mod data_import;
mod data_snapshots;
mod defined_fields;
mod definition_reads;
mod delegated;
mod document_config;
mod documents;
pub(crate) mod domain_jobs;
pub(crate) mod domains;
pub(crate) mod email_domains;
mod email_suppressions;
mod lifecycle_builds;
mod member_quotas;
mod message_templates;
mod module_versions;
mod plan_checks;

mod identity_security;
mod internal;
// Kn-dev spec p8/06 R3–R5 (a): read-only delegated grants and the via-keyed principal read.
mod read_only;

mod admin_views;
mod agent_views;
mod federated_users;
mod launchable_flows;
mod list_views;
mod menus;
mod messages;
mod module_calls;
pub(crate) mod module_installs;
mod module_principals;
mod module_quotas;
mod module_signing;
mod module_tokens;
mod modules;
pub(crate) mod native_installs;
mod native_jobs;
mod natural_keys;
pub(crate) mod node_admin;
pub(crate) mod node_federation;
pub(crate) mod node_identity;
pub(crate) mod node_settings;
mod notify_seed;
mod offboarding;
mod offboarding_export;
mod offboarding_purge;
mod oidc_discovery;
mod oidc_providers;
mod org_assignments;
mod org_node_end_work;
mod org_node_provisions;
mod org_node_templates;
mod org_node_tools;
pub(crate) mod platform_modules;
mod record_access;
mod record_entries;
mod record_tools;
mod recovery;
mod report_access;
pub(crate) mod report_ai;
mod reports;
mod request_cpu;
mod routes;
mod run_as;
mod run_identity;
mod run_record_scope;
pub(crate) mod sandboxes;
mod setup_audit;
mod shared_package_rows;
mod sign_in;
mod slots;
mod system_calls;
pub(crate) mod telemetry;
mod themes;
mod user_entitlements;
mod users;
mod vault;
mod views;
mod web_push;
mod webhooks;

/// Kn-dev spec p9/09 R4: email domains are the root's; the body is in [`email_domains`].
#[sqlx::test(migrations = false)]
async fn email_domains_are_root_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    email_domains::email_domains_are_root_only(pool, connect).await;
}

/// P10/17 R42: a declaration author needs field read access even when both PII policy switches
/// permit the column. The same author can publish a null-redacted column.
#[sqlx::test(migrations = false)]
async fn analytics_publishing_a_pii_column_requires_field_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("analytics.enabled", "true"), ("analytics.pii.allowed", "true")],
    )
    .await;
    let admin = h.b.admin;
    let (status, body) = h.call(Method::POST, &definitions_path(&h.b, None), &h.b, Some(admin), Some(definition(
        "extract-people", json!([{"name":"title","type":"STRING"}, {"name":"privateName","type":"STRING","classification":"pii"}])))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(&h.b, admin, "profiles", json!({"name":"Analytics Author"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in ["API_ACCESS", "MANAGE_ANALYTICS", "VIEW_ANALYTICS"] {
        let (status, body) = h
            .post(
                &h.b,
                admin,
                "profile-system-permissions",
                json!({"profileId":profile,"permissionName":permission}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let collection = h.collection_id(&h.b, "extract-people").await;
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-object-permissions",
            json!({"profileId":profile,"collectionId":collection,"canRead":true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .get(&api_path(&h.b, "fields?filter[name][eq]=privateName"), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let field = body["data"][0]["id"].as_str().unwrap();
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profile-field-permissions",
            json!({"profileId":profile,"fieldId":field,"visibility":"HIDDEN"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let author = h.user(&h.b, "analytics-author@example.test", "Analytics Author").await;
    let mut declaration = json!({"name":"extraction","version":1,"policy":{"pii":"allow"},"views":[{"name":"people","collection":"extract-people","description":"People","columns":[{"field":"privateName","name":"private_name","description":"Private name"}]}]});
    let (status, body) = h.post(&h.b, author, "analytics-schemas", declaration.clone()).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "columnNotReadable"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["column"], "private_name", "{body}");
    declaration["views"][0]["columns"][0]["redaction"] = json!("null");
    let (status, body) = h.post(&h.b, author, "analytics-schemas", declaration).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
