//! The integration harness (kn-dev spec p6/04 → Test map, "kn-files integration"): a migrated
//! database (core's schema, then kn-files'), a core stand-in for C6's record-access check, the
//! tenant list and the receipt lookup, the in-memory store, and the module built as `wiring`
//! builds it, called through kn-module's test platform with signed native calls.
//!
//! The tests of this module are `kn_files::it::*`: the audit events, the logs and the tenant
//! scope.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::attachments::{Attachment, Creator};
use crate::core::Core;
use crate::ops::{Caller, CreateInput, Files};
use crate::settings::{FilesSettings, definitions, fallback_registry};
use crate::store::it::MemoryStore;
use crate::store::slot::StoreSlot;
use crate::store::{ObjectKey, ObjectStore};
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::future::BoxFuture;
use http::{Method, StatusCode};
use kn_config::Secret;
use kn_db::testing::TestDatabase;
use kn_db::{DbOptions, TenantId};
use kn_module::Module;
use kn_module::installs::{KeyRefresh, KeyRefreshSender, TenantCheck, TenantCheckError};
use kn_module::testing::{Answer, CallOptions, TestPlatform};
use kn_settings::{Layers, PlatformValue, Scope, Settings, testing::StaticLayers};
use serde_json::{Value, json};
use sha2::Digest as _;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Every tenant is active.
struct Active;

impl TenantCheck for Active {
    fn active(&self, _tenant_id: Uuid) -> BoxFuture<'_, Result<bool, TenantCheckError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
}

/// What core's stand-in answers for one record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Access {
    pub(crate) read: bool,
    pub(crate) update: bool,
    pub(crate) exists: bool,
}

impl Default for Access {
    fn default() -> Self {
        Self {
            read: true,
            update: true,
            exists: true,
        }
    }
}

/// One record-access request core's stand-in received.
#[derive(Clone, Debug)]
pub(crate) struct AccessAsked {
    pub(crate) assertion: String,
    pub(crate) collection: String,
    pub(crate) action: String,
}

/// Core's internal routes, as kn-files calls them.
#[derive(Default)]
pub(crate) struct CoreState {
    /// Per `(collection, record)`; a record not named is [`Access::default`].
    pub(crate) records: Mutex<BTreeMap<(String, String), Access>>,
    /// Collections that do not exist.
    pub(crate) gone_collections: Mutex<Vec<String>>,
    /// `Some(status)`: record-access answers it.
    pub(crate) fail: AtomicU16,
    /// Record-access waits past every deadline.
    pub(crate) hang: AtomicBool,
    pub(crate) asked: Mutex<Vec<AccessAsked>>,
    pub(crate) tenants: Mutex<Vec<Uuid>>,
    /// Calls to a route the stand-in does not answer (the store credential read: `404`).
    pub(crate) unanswered: std::sync::atomic::AtomicU32,
}

impl CoreState {
    pub(crate) fn set(&self, collection: &str, record: &str, access: Access) {
        self.records
            .lock()
            .unwrap()
            .insert((collection.to_owned(), record.to_owned()), access);
    }

    fn access(&self, collection: &str, record: &str) -> Access {
        self.records
            .lock()
            .unwrap()
            .get(&(collection.to_owned(), record.to_owned()))
            .copied()
            .unwrap_or_default()
    }
}

async fn core_route(State(state): State<Arc<CoreState>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let body = axum::body::to_bytes(request.into_body(), 1 << 20)
        .await
        .unwrap_or_default();
    match path.as_str() {
        crate::core::RECORD_ACCESS => {
            if state.hang.load(Ordering::Relaxed) {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
            let fail = state.fail.load(Ordering::Relaxed);
            if fail != 0 {
                return StatusCode::from_u16(fail).unwrap().into_response();
            }
            let asked: Value = serde_json::from_slice(&body).unwrap();
            let collection = asked["collection"].as_str().unwrap().to_owned();
            let action = asked["action"].as_str().unwrap().to_owned();
            state.asked.lock().unwrap().push(AccessAsked {
                assertion: asked["assertion"].as_str().unwrap().to_owned(),
                collection: collection.clone(),
                action: action.clone(),
            });
            let ids: Vec<String> = asked["records"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap().to_owned())
                .collect();
            if action == "exists" {
                let collection_exists =
                    !state.gone_collections.lock().unwrap().contains(&collection);
                let records: Vec<Value> = ids
                    .iter()
                    .map(|id| json!({"id": id, "exists": collection_exists && state.access(&collection, id).exists}))
                    .collect();
                return axum::Json(
                    json!({"collectionExists": collection_exists, "records": records}),
                )
                .into_response();
            }
            let records: Vec<Value> = ids
                .iter()
                .map(|id| {
                    let access = state.access(&collection, id);
                    let allowed = if action == "read" {
                        access.read
                    } else {
                        access.update
                    };
                    json!({"id": id, "allowed": allowed})
                })
                .collect();
            axum::Json(json!({"records": records})).into_response()
        }
        crate::core::TENANTS => {
            let tenants: Vec<Value> = state
                .tenants
                .lock()
                .unwrap()
                .iter()
                .map(|id| json!({"id": id, "status": "ACTIVE"}))
                .collect();
            axum::Json(json!({"tenants": tenants})).into_response()
        }
        _ => {
            state.unanswered.fetch_add(1, Ordering::Relaxed);
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

pub(crate) async fn start_core(state: Arc<CoreState>) -> url::Url {
    let app = axum::Router::new().fallback(core_route).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    url
}

/// Platform layers holding `values`.
pub(crate) fn layers(values: &[(&str, Value)]) -> Layers {
    Layers {
        definitions: definitions()
            .into_iter()
            .chain(crate::settings::tests::origin_definitions())
            .collect(),
        values: values
            .iter()
            .map(|(key, value)| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: (*key).to_owned(),
                value: value.clone(),
            })
            .collect(),
        ..Layers::default()
    }
}

/// A body's hex SHA-256.
pub(crate) fn sha256_hex(body: &[u8]) -> String {
    sha2::Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A PDF's first bytes.
pub(crate) const PDF: &[u8] = b"%PDF-1.7\n% kn-files test document\n";

/// The store slot a stack starts with.
pub(crate) enum Slot {
    /// Ready, over the stack's [`MemoryStore`].
    Memory,
    /// Built from settings, with the credential from core's stand-in (none: unavailable).
    Real,
    /// Fixed.
    State(crate::store::slot::State),
}

/// A create's input for `body`.
pub(crate) fn create_input(collection: &str, record: &str, body: &[u8]) -> CreateInput {
    CreateInput {
        collection: collection.to_owned(),
        record: record.to_owned(),
        name: "report.pdf".to_owned(),
        size: body.len() as u64,
        declared_type: "application/pdf".to_owned(),
        sha256: sha256_hex(body),
    }
}

/// The test stack.
pub(crate) struct Stack {
    pub(crate) tdb: TestDatabase,
    pub(crate) files: Files,
    pub(crate) store: Arc<MemoryStore>,
    pub(crate) core: Arc<CoreState>,
    /// The settings source: `set_platform` stores a change, a delivery applies it.
    pub(crate) source: Arc<StaticLayers>,
    pub(crate) platform: TestPlatform,
    pub(crate) router: axum::Router,
    /// The platform's tenant: the one every signed call names.
    pub(crate) tenant: TenantId,
    /// A second tenant.
    pub(crate) other: TenantId,
    /// The calling user.
    pub(crate) user: Uuid,
    dir: PathBuf,
    _keys: KeyRefreshSender,
}

impl Stack {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, &[]).await
    }

    pub(crate) async fn with(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        values: &[(&str, Value)],
    ) -> Self {
        Self::with_store(pool, connect, values, Arc::new(MemoryStore::default())).await
    }

    pub(crate) async fn with_store(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        values: &[(&str, Value)],
        store: Arc<MemoryStore>,
    ) -> Self {
        Self::build(pool, connect, values, store, Slot::Memory).await
    }

    pub(crate) async fn with_slot(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        values: &[(&str, Value)],
        slot: Slot,
    ) -> Self {
        Self::build(
            pool,
            connect,
            values,
            Arc::new(MemoryStore::default()),
            slot,
        )
        .await
    }

    async fn build(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        values: &[(&str, Value)],
        store: Arc<MemoryStore>,
        slot: Slot,
    ) -> Self {
        let tdb = TestDatabase::provision(pool, connect).await;
        kn_db::migrate::run(
            &tdb.database(),
            &[kn_core::schema::migrations(), crate::migrate::migrations()],
            &[],
            &DbOptions::default(),
        )
        .await
        .unwrap();
        let db = tdb.db();
        let platform = TestPlatform::start_native(crate::config::MODULE_ID).await;
        platform.set_module(crate::config::MODULE_ID, crate::package::version());
        let tenant = TenantId::from_uuid(platform.tenant_id()).unwrap();
        let other = TenantId::generate();
        let mut admin = tdb.admin().await;
        for (id, slug) in [
            (tenant, platform.tenant_slug().to_owned()),
            (other, "other".to_owned()),
        ] {
            sqlx::query("INSERT INTO public.tenant(id,slug,name,edition,status,updated_at) VALUES($1,$2,$2,'PROFESSIONAL','ACTIVE',now())")
                .bind(id.as_uuid())
                .bind(slug)
                .execute(&mut admin)
                .await
                .unwrap();
        }
        let core_state = Arc::new(CoreState::default());
        *core_state.tenants.lock().unwrap() = vec![tenant.as_uuid(), other.as_uuid()];
        let core_url = start_core(core_state.clone()).await;
        let core = Core::new(
            core_url,
            Secret::new("internal-token-0123456789".to_owned()),
        )
        .unwrap();
        let source = Arc::new(StaticLayers::new(layers(values)));
        let settings = FilesSettings::new(Settings::new(source.clone(), fallback_registry()));
        settings.settings().load().await.unwrap();
        let slot = match slot {
            Slot::Memory => StoreSlot::ready(store.clone() as Arc<dyn ObjectStore>),
            Slot::Real => StoreSlot::new(core.clone()),
            Slot::State(state) => StoreSlot::with_state(state),
        };
        let queue = crate::wiring::audit_queue();
        queue.outbox().load(&db).await.unwrap();
        let files = Files::new(db.clone(), settings, slot, Arc::new(core), queue);
        let dir = std::env::temp_dir().join(format!("kn-files-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = platform
            .native_config(crate::config::MODULE_ID, &dir.join("internal-token"))
            .unwrap();
        let (keys, refresh) = KeyRefresh::channel();
        let builder = Module::builder(config, crate::package::version_files());
        let builder = crate::api::Api::new(files.clone()).register(builder);
        let builder = crate::public_media_api::Api::new(files.clone()).register(builder);
        let builder = crate::public_media_state::register_proof(files.clone(), builder);
        let builder = crate::ports::register(files.clone(), builder);
        let builder = crate::sweep::register(files.clone(), builder);
        let module = builder
            .tenant_check(Active)
            .key_refresh(refresh)
            .build()
            .unwrap();
        let router = module.router();
        Self {
            tdb,
            files,
            store,
            core: core_state,
            source,
            platform,
            router,
            tenant,
            other,
            user: Uuid::now_v7(),
            dir,
            _keys: keys,
        }
    }

    fn user_caller(&self, user: Uuid) -> kn_jose::call::Caller {
        // Kn-dev spec p9/03 R39: core signs a native route call's user with the request's binding.
        let binding = kn_service::assertion::testing::default_binding(self.tenant.as_uuid(), user);
        kn_jose::call::Caller {
            sub: user.to_string(),
            user_type: "INTERNAL".to_owned(),
            source: None,
            via: None,
            nid: Some(binding.node.to_string()),
            aid: Some(binding.assignment.to_string()),
        }
    }

    /// A route call as the stack's user, acting through the install principal `via` (a delegated
    /// call, kn-dev spec p8/05 C9: core signs `caller.via`).
    pub(crate) async fn route_via(
        &self,
        via: Uuid,
        key: &str,
        method: Method,
        rest: &str,
    ) -> Answer {
        let mut caller = self.user_caller(self.user);
        caller.via = Some(kn_jose::call::CallerVia {
            kind: kn_jose::call::VIA_MODULE.to_owned(),
            user_id: via.to_string(),
        });
        let options = CallOptions {
            caller: Some(caller),
            ..CallOptions::default()
        };
        self.platform
            .call_route(self.router.clone(), key, method, rest, None, &options)
            .await
            .unwrap()
    }

    /// A route call as the stack's user.
    pub(crate) async fn route(
        &self,
        key: &str,
        method: Method,
        rest: &str,
        body: Option<Value>,
    ) -> Answer {
        self.route_as(self.user, key, method, rest, body).await
    }

    /// A route call as `user`.
    pub(crate) async fn route_as(
        &self,
        user: Uuid,
        key: &str,
        method: Method,
        rest: &str,
        body: Option<Value>,
    ) -> Answer {
        let options = CallOptions {
            caller: Some(self.user_caller(user)),
            ..CallOptions::default()
        };
        let body = body.map(|b| {
            (
                Bytes::from(serde_json::to_vec(&b).unwrap()),
                "application/vnd.api+json",
            )
        });
        self.platform
            .call_route(self.router.clone(), key, method, rest, body, &options)
            .await
            .unwrap()
    }

    /// A port call as the install principal `principal`.
    pub(crate) async fn port(&self, principal: Uuid, op: &str, input: Value) -> Answer {
        let options = CallOptions {
            caller: Some(kn_jose::call::Caller {
                sub: principal.to_string(),
                user_type: "SERVICE".to_owned(),
                source: Some(kn_jose::call::SOURCE_PORT.to_owned()),
                via: None,
                nid: None,
                aid: None,
            }),
            ..CallOptions::default()
        };
        self.platform
            .call_port(self.router.clone(), crate::ports::PORT, op, input, &options)
            .await
            .unwrap()
    }

    /// The sweep, as core's scheduler calls it.
    pub(crate) async fn sweep(&self) -> Answer {
        self.platform
            .call_job(
                self.router.clone(),
                crate::sweep::JOB,
                json!({}),
                &CallOptions::default(),
            )
            .await
            .unwrap()
    }

    /// The stack's user as an `ops` caller.
    pub(crate) fn caller(&self) -> Caller {
        Caller {
            tenant: self.tenant,
            creator: Creator::User(self.user),
            via: None,
            binding: None,
            assertion: Secret::new("assertion".to_owned()),
        }
    }

    /// A create's body.
    pub(crate) fn create_body(collection: &str, record: &str, body: &[u8]) -> Value {
        json!({"data": {"type": "attachments", "attributes": {
            "collection": collection, "record": record, "name": "report.pdf",
            "size": body.len(), "declaredType": "application/pdf", "sha256": sha256_hex(body),
        }}})
    }

    /// A create through `ops`.
    pub(crate) async fn create(&self, collection: &str, record: &str, body: &[u8]) -> Attachment {
        self.files
            .create(&self.caller(), create_input(collection, record, body))
            .await
            .unwrap()
            .attachment
    }

    /// The object key of `id`.
    pub(crate) fn key(&self, id: Uuid) -> ObjectKey {
        ObjectKey::attachment(self.tenant.as_uuid(), id)
    }

    /// A create, the upload and the completion: a `STORED` row.
    pub(crate) async fn stored(&self, collection: &str, record: &str, body: &[u8]) -> Attachment {
        let row = self.create(collection, record, body).await;
        self.store.put(&self.key(row.id), body);
        self.files.complete(&self.caller(), row.id).await.unwrap()
    }

    /// Runs `sql` as the database owner (RLS off): a test's way to move time.
    pub(crate) async fn admin(&self, sql: &str) {
        let mut admin = self.tdb.admin().await;
        sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
            .build()
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// A row's status, or `None` when gone (read as the owner).
    pub(crate) async fn status(&self, id: Uuid) -> Option<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT status FROM files.attachment WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
    }

    /// The audit events enqueued, oldest first (the queue's payloads).
    pub(crate) async fn audit_payloads(&self) -> Vec<Value> {
        let mut admin = self.tdb.admin().await;
        let rows: Vec<Vec<u8>> = sqlx::query_scalar("SELECT payload FROM files.outbox ORDER BY id")
            .fetch_all(&mut admin)
            .await
            .unwrap_or_default();
        rows.iter()
            .filter_map(|p| serde_json::from_slice(p).ok())
            .collect()
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

mod tests {
    use super::*;

    /// Kn-dev spec p9/01 C6: schema `files` follows spec p1/02's conventions, its
    /// `tenant_isolation` policies in the init-plan form; the queue tables are the exceptions
    /// kn-outbox names for the schema.
    #[sqlx::test(migrations = false)]
    async fn files_schema_follows_the_conventions(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        kn_db::migrate::run(
            &tdb.database(),
            &[kn_core::schema::migrations(), crate::migrate::migrations()],
            &[],
            &DbOptions::default(),
        )
        .await
        .unwrap();
        let db = tdb.db();
        let mut tx = db.begin_platform("test: catalog").await.unwrap();
        let schema = kn_db::SchemaName::parse(crate::audit::SCHEMA).unwrap();
        let mut exceptions =
            kn_outbox::testing::catalog_exceptions_in(kn_outbox::QueueSchema::named(&schema));
        exceptions.push(kn_db::testing::Exception::new(
            "files.public_media_daily",
            kn_db::testing::Convention::Ids,
            "Durable counter keyed by tenant, collection and UTC calendar day (P6/15)",
        ));
        // Kn-dev spec p9/03 R12, R38 and p9/06 R51: kn-files' own tables, read and written
        // root-bound. An attachment's reach is its record's, checked at the caller's binding.
        for (table, reason) in [
            (
                "files.attachment",
                "An attachment inherits its record's node, with no column of its own (kn-dev spec p9/06 R51)",
            ),
            (
                "files.public_media_daily",
                "Root-bound tenant public-media policy counters (P6/15)",
            ),
            (
                "files.public_media_intent",
                "Root-bound, exact public-media intent receipt (P6/15)",
            ),
            (
                "files.public_media_publication",
                "Root-bound public-media publication receipt (P6/15)",
            ),
            (
                "files.audit_pending",
                "kn-files' own audit queue, written root-bound (kn-dev spec p9/03 R12, R38)",
            ),
        ] {
            exceptions.push(kn_db::testing::Exception::new(
                table,
                kn_db::testing::Convention::TreeScoped,
                reason,
            ));
        }
        if let Err(violations) =
            kn_db::testing::check_catalog(&mut tx, &[crate::audit::SCHEMA], &exceptions).await
        {
            panic!("schema files breaks the conventions:\n{violations}");
        }
        tx.rollback().await.unwrap();
    }

    /// Each change writes its audit event, and no event carries a name, a digest or a link.
    #[sqlx::test(migrations = false)]
    async fn each_change_writes_its_audit_event_without_secrets(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let s = Stack::new(pool, connect).await;
        let row = s.stored("cases", "r1", PDF).await;
        let (_, link) = s.files.download_link(&s.caller(), row.id).await.unwrap();
        s.files.delete(&s.caller(), row.id).await.unwrap();
        let events = s.audit_payloads().await;
        let types: Vec<String> = events
            .iter()
            .filter_map(|e| {
                e["eventType"]
                    .as_str()
                    .or_else(|| e["type"].as_str())
                    .map(str::to_owned)
            })
            .collect();
        for expected in [
            "files.attachment.created",
            "files.attachment.stored",
            "files.attachment.download-link-issued",
            "files.attachment.deleted",
        ] {
            assert!(
                types.iter().any(|t| t == expected),
                "{expected} in {types:?}"
            );
        }
        let text = serde_json::to_string(&events).unwrap();
        assert!(!text.contains("report.pdf"), "{text}");
        assert!(!text.contains(&row.sha256), "{text}");
        assert!(!text.contains(link.link.url.as_str()), "{text}");
        assert!(!text.contains(s.key(row.id).as_str()), "{text}");
    }

    /// Rows are tenant scoped: another tenant's transaction sees none (RLS).
    #[sqlx::test(migrations = false)]
    async fn rows_are_tenant_scoped(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = Stack::new(pool, connect).await;
        let row = s.create("cases", "r1", PDF).await;
        let mut tx = s.files.begin(s.other).await.unwrap();
        assert!(
            crate::attachments::get(&mut tx, row.id)
                .await
                .unwrap()
                .is_none()
        );
        let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM files.attachment")
            .fetch_one(tx.conn())
            .await
            .unwrap();
        assert_eq!(seen, 0);
        tx.commit().await.unwrap();
        let mut tx = s.files.begin(s.tenant).await.unwrap();
        assert!(
            crate::attachments::get(&mut tx, row.id)
                .await
                .unwrap()
                .is_some()
        );
        tx.commit().await.unwrap();
    }

    /// No link, key or secret reaches a log line or a span.
    #[sqlx::test(migrations = false)]
    async fn no_link_key_or_secret_in_any_log_or_span(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let logs = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer = {
            let logs = logs.clone();
            move || CaptureWriter(logs.clone())
        };
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer)
            .with_max_level(tracing::Level::TRACE)
            .with_span_events(tracing_subscriber::fmt::format::FmtSpan::FULL)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let s = Stack::new(pool, connect).await;
        let answer = s
            .route(
                "attachments",
                Method::POST,
                "/attachments",
                Some(Stack::create_body("cases", "r1", PDF)),
            )
            .await;
        assert_eq!(answer.status, StatusCode::CREATED, "{:?}", answer.json());
        let created = answer.json().unwrap();
        let id = created["data"]["id"].as_str().unwrap().to_owned();
        let upload = created["data"]["meta"]["upload"]["url"]
            .as_str()
            .unwrap()
            .to_owned();
        let stored_id = crate::wire::stored(crate::wire::ATTACHMENT, &id).unwrap();
        let key = s.key(stored_id);
        s.store.put(&key, PDF);
        let completed = s
            .route(
                "completions",
                Method::POST,
                &format!("/attachments/{id}/completions"),
                None,
            )
            .await;
        assert_eq!(completed.status, StatusCode::OK, "{:?}", completed.json());
        let linked = s
            .route(
                "download-links",
                Method::POST,
                &format!("/attachments/{id}/download-links"),
                None,
            )
            .await;
        assert_eq!(linked.status, StatusCode::CREATED);
        let download = linked.json().unwrap()["data"]["attributes"]["url"]
            .as_str()
            .unwrap()
            .to_owned();
        let text = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
        for secret in [upload.as_str(), download.as_str(), key.as_str()] {
            assert!(!text.contains(secret), "{secret} logged");
        }
        assert!(!text.contains("report.pdf"));
        assert!(!text.contains(&sha256_hex(PDF)));
        let asked = s.core.asked.lock().unwrap().clone();
        assert!(!asked.is_empty());
        for ask in asked {
            assert!(!text.contains(&ask.assertion), "an assertion logged");
        }
    }

    #[derive(Clone)]
    struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for CaptureWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
}
