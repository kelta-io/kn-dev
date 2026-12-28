//! Integration tests of slice p2/02 (spec p2/02 §6) on the core process as `serve` wires it: the
//! handshake, subscribe, delivery across replicas and tenants, the scope recompute, the closes
//! (`4001`, `1008`, `1012`, `1013`) and `resync`. The narrowing and undecidable cases run a
//! second realtime service behind a gate that narrows reads, since core's own gate has no
//! narrowing read hook in Phase 2. Clients connect with `tokio-tungstenite` and sign their
//! handshake with `TestSigner::for_socket`, as the edge's `ws` route does.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_api::{ApiError, Gate, Operation};
use core_authz::{Authenticator, Grants, RecordGate};
use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request};
use core_model::kernel::{COLLECTIONS, USERS};
use core_model::{Collection, SystemCollectionRegistry};
use core_outbox::Emitter;
use core_query::grammar::query_field;
use core_query::{Condition, Engine, Operator, ReadScope, Typed};
use core_realtime::{Parts, Realtime};
use core_settings::TenantScopes as _;
use core_settings::api::RequestHead;
use core_storage::UserCollections;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use futures::future::BoxFuture;
use futures::{SinkExt as _, StreamExt as _};
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId, TenantScope, TenantTx};
use kn_nats::{Nats, NatsOptions};
use kn_service::assertion::testing::TestSigner;
use kn_service::assertion::{Credential, Verifier};
use kn_service::{Exit, Process, Routes, Service, SignalSender, Signals, Timings};
use kn_telemetry::testing::Traced;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

use crate::collections::Scopes;
use crate::tenancy::CoreSegments;
use crate::testing::{NatsHost, Running, migrated_with, nats, private_nats, tenant_and_user};

const PLATFORM: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
const JSON_API: &str = "application/vnd.api+json";
/// How long a test waits for a message it expects.
const WAIT: Duration = Duration::from_secs(10);
/// How long a test waits to be sure a message does not come.
const QUIET: Duration = Duration::from_millis(1500);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// One provisioned tenant.
#[derive(Clone, Debug)]
struct T {
    id: TenantId,
    slug: &'static str,
    admin: Uuid,
}

impl T {
    fn uuid(&self) -> Uuid {
        self.id.as_uuid()
    }

    fn socket_path(&self) -> String {
        format!("/{}/ws/realtime", self.slug)
    }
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

fn platform_setting(key: &str, value: &str) -> String {
    format!(
        "DELETE FROM setting_platform_value WHERE key = '{key}'; \
         INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES (gen_random_uuid(), 'platform', '{key}', '{value}', now())"
    )
}

fn epoch_seconds() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

async fn provision(db: &Db, provisioner: &Provisioner, emitter: &Emitter, slug: &'static str) -> (TenantId, Uuid) {
    let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
    let new = NewTenant {
        slug: slug.to_owned(),
        name: format!("Tenant {slug}"),
        edition: None,
        admin_email: format!("admin@{slug}.example.test"),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    };
    let done = provisioner.provision(&mut tx, &PLATFORM, None, new).await.unwrap();
    let id = TenantId::from_uuid(id_of(&done.tenant)).unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
    (id, done.admin_user_id)
}

/// Core's write path on `db`, as the harness and its template use it.
async fn parts(db: &Db) -> (Arc<SystemCollectionRegistry>, Emitter, Pipeline, Provisioner) {
    let settings = crate::settings::over(db, &TenantRegistry::new(db.clone()));
    settings.load().await.unwrap();
    let registry = Arc::new(crate::wiring::registry().unwrap());
    let emitter = crate::testing::emitter_on(db).await;
    let grants = Grants::new(db.clone(), TenantRegistry::new(db.clone()), emitter.clone());
    let hooks = crate::wiring::hooks(&registry, &settings, &grants).unwrap();
    let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
    let loader = Loader::new(registry.clone(), emitter.clone());
    let provisioner = Provisioner::new(pipeline.clone(), loader, settings, Arc::new(CoreSegments::new(None)));
    (registry, emitter, pipeline, provisioner)
}

/// The name of the template [`provision_both`] builds.
const TEMPLATE: &str = "realtime::it two tenants";

/// `acme` and `globex` provisioned on `tdb`, `acme`'s admin granted platform admin.
async fn provision_both(tdb: &TestDatabase) {
    let db = tdb.db();
    let (_, emitter, _, provisioner) = parts(&db).await;
    let (acme, admin) = provision(&db, &provisioner, &emitter, "acme").await;
    provision(&db, &provisioner, &emitter, "globex").await;
    let mut tx = db.begin_platform("test-bootstrap").await.unwrap();
    let granted = core_authz::grant::grant_platform_admin(&emitter, &mut tx, acme, admin)
        .await
        .unwrap();
    emitter.outbox().commit_platform(tx, granted.pending).await.unwrap();
}

/// The tenant `slug` of a copy of [`provision_both`]'s template.
async fn provisioned(tdb: &TestDatabase, slug: &'static str) -> T {
    let (id, admin) = tenant_and_user(tdb, slug, &format!("admin@{slug}.example.test")).await;
    T { id, slug, admin }
}

async fn connect_nats(server: &NatsHost) -> Nats {
    let nats = Nats::connect(&server.config(), crate::BUILD.name, NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    nats
}

/// Two tenants (`acme`'s admin holds the platform-admin grant), `gadgets` in both, and the
/// core process serving them.
struct Harness {
    tdb: TestDatabase,
    db: Db,
    registry: Arc<SystemCollectionRegistry>,
    pipeline: Pipeline,
    emitter: Emitter,
    a: T,
    b: T,
    running: Running,
    http: reqwest::Client,
    server: Arc<NatsHost>,
}

impl Harness {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, &[]).await
    }

    /// On a NATS server of its own, for a test that restarts it.
    async fn private(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::build(pool, connect, &[], true).await
    }

    /// With platform settings `(key, value)` written before the process starts.
    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        Self::build(pool, connect, settings, false).await
    }

    async fn build(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)], private: bool) -> Self {
        let tdb = migrated_with(pool, connect, TEMPLATE, provision_both).await;
        for (key, value) in settings {
            tdb.run_as_platform(&platform_setting(key, value)).await;
        }
        let db = tdb.db();
        let (registry, emitter, pipeline, _) = parts(&db).await;
        let a = provisioned(&tdb, "acme").await;
        let b = provisioned(&tdb, "globex").await;
        let (server, nats) = if private { private_nats().await } else { nats().await };
        let running = Running::start(db.clone(), nats).await;
        running.wait_ready().await;
        let h = Self {
            tdb,
            db,
            registry,
            pipeline,
            emitter,
            a,
            b,
            running,
            http: reqwest::Client::new(),
            server: Arc::new(server),
        };
        for tenant in [&h.a, &h.b] {
            h.define_gadgets(&h.running, tenant).await;
        }
        h
    }

    /// `gadgets` (`name`, `size`, `note`) in `tenant`, once `running` serves it.
    async fn define_gadgets(&self, running: &Running, tenant: &T) {
        let body = json!({"data": {"type": "collection-definitions", "attributes": {
        "idPrefix": crate::testing::test_prefix("gadgets"), "name": "gadgets", "displayName": "Gadgets", "displayField": "name", "fields": [
            {"name": "name", "type": "STRING", "required": true},
            {"name": "size", "type": "INTEGER"},
            {"name": "note", "type": "TEXT"}
        ]}}});
        let path = format!("/{}/api/collection-definitions", tenant.slug);
        let (status, body) = self
            .call(running, Method::POST, &path, tenant, tenant.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.served(running, tenant, "gadgets").await;
    }

    /// Waits until `running` lists `collection` of `tenant`.
    async fn served(&self, running: &Running, tenant: &T, collection: &str) {
        let path = format!("/{}/api/{collection}", tenant.slug);
        let started = Instant::now();
        loop {
            let (status, _) = self.call(running, Method::GET, &path, tenant, tenant.admin, None).await;
            if status == StatusCode::OK {
                return;
            }
            assert!(started.elapsed() < WAIT, "{collection} not served: {status}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn call(
        &self,
        running: &Running,
        method: Method,
        path: &str,
        tenant: &T,
        user: Uuid,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let path = &crate::testing::wire_path(self.registry.prefixes(), path);
        let body = body.map(|body| crate::testing::wire_body(self.registry.prefixes(), &body));
        let assertion = running.assertion(tenant.uuid(), Some(user), method.as_str(), path);
        let mut request = self
            .http
            .request(method, running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(body) = body {
            request = request.header("content-type", JSON_API).body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let bytes = response.bytes().await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// Creates a gadget through the record API as `tenant`'s admin; its id.
    async fn create(&self, tenant: &T, attributes: Value) -> String {
        let path = format!("/{}/api/gadgets", tenant.slug);
        let body = json!({"data": {"type": "gadgets", "attributes": attributes}});
        let (status, body) = self
            .call(&self.running, Method::POST, &path, tenant, tenant.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    async fn update(&self, tenant: &T, id: &str, attributes: Value) {
        let path = format!("/{}/api/gadgets/{id}", tenant.slug);
        let body = json!({"data": {"type": "gadgets", "id": id, "attributes": attributes}});
        let (status, body) = self
            .call(&self.running, Method::PATCH, &path, tenant, tenant.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn delete(&self, tenant: &T, id: &str) {
        let path = format!("/{}/api/gadgets/{id}", tenant.slug);
        let (status, body) = self
            .call(&self.running, Method::DELETE, &path, tenant, tenant.admin, None)
            .await;
        assert!(status.is_success(), "{status} {body}");
    }

    async fn scope(&self, tenant: &T) -> TenantScope {
        TenantRegistry::new(self.db.clone())
            .scope(tenant.id)
            .await
            .unwrap()
            .unwrap()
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

    /// A pipeline write of `kind` in `tenant` by `actor`, committed: create (`id` `None`) or
    /// update.
    async fn write(&self, tenant: &T, actor: &Actor, kind: &str, id: Option<Uuid>, body: Value) -> Record {
        if let Some(id) = id.filter(|_| kind == USERS || kind == core_org_tree::assignments::ASSIGNMENTS) {
            let scope = self.scope(tenant).await;
            let mut tx = self
                .db
                .begin_platform("test: declared realtime fixture mutation")
                .await
                .unwrap();
            tx.security_metadata_exclusive(scope.id()).await.unwrap();
            sqlx::query("SELECT pg_advisory_xact_lock($1)")
                .bind(0x6b6e_5f61_646d_696e_i64)
                .execute(tx.conn())
                .await
                .unwrap();
            let request = Request::testing(actor, None, None);
            let collection = self.registry.get(kind).unwrap();
            let written = self
                .pipeline
                .update(
                    &mut Tx::PlatformFor(&mut tx, scope.id()),
                    &request,
                    collection,
                    id,
                    record(body),
                )
                .await
                .unwrap();
            self.emitter
                .outbox()
                .commit_platform(tx, written.pending)
                .await
                .unwrap();
            return written.record;
        }
        let scope = self.scope(tenant).await;
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let request = Request::testing(actor, None, None);
        let collection = self.registry.get(kind).unwrap();
        let written = match id {
            None => self
                .pipeline
                .create(&mut Tx::Tenant(&mut tx), &request, collection, record(body))
                .await
                .unwrap(),
            Some(id) => self
                .pipeline
                .update(&mut Tx::Tenant(&mut tx), &request, collection, id, record(body))
                .await
                .unwrap(),
        };
        self.emitter.outbox().commit(tx, written.pending).await.unwrap();
        written.record
    }

    /// A user of `tenant` on `profile`.
    async fn user(&self, tenant: &T, email: &str, profile: &str) -> Uuid {
        let profile = self.profile(tenant, profile).await;
        let body = json!({"email": email, "firstName": "Test", "lastName": "User", "profileId": profile});
        id_of(&self.write(tenant, &PLATFORM, USERS, None, body).await)
    }

    /// Moves `user` to `profile`.
    async fn reassign(&self, tenant: &T, user: Uuid, profile: &str) {
        let profile = self.profile(tenant, profile).await;
        self.write(tenant, &PLATFORM, USERS, Some(user), json!({"profileId": profile}))
            .await;
    }

    /// A profile holding only `API_ACCESS`: it reads no collection. Its name and id.
    async fn bare_profile(&self, tenant: &T) -> (String, String) {
        let name = format!("Realtime Reader {}", Uuid::now_v7());
        let profile_path = format!("/{}/api/profiles", tenant.slug);
        let body = json!({"data": {"type": "profiles", "attributes": {"name": name}}});
        let (status, body) = self
            .call(
                &self.running,
                Method::POST,
                &profile_path,
                tenant,
                tenant.admin,
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = body["data"]["id"].as_str().unwrap().to_owned();
        let profile_ref = json!({"data": {"type": "profiles", "id": profile}});
        let permissions_path = format!("/{}/api/profile-system-permissions", tenant.slug);
        let body = json!({"data": {"type": "profile-system-permissions", "attributes": {"permissionName": "API_ACCESS"}, "relationships": {"profileId": profile_ref}}});
        let (status, body) = self
            .call(
                &self.running,
                Method::POST,
                &permissions_path,
                tenant,
                tenant.admin,
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        (name, profile)
    }

    /// An explicit P2/14 reader of gadgets, with no setup/global-data permissions. Built-in
    /// profiles remain fixed; all grants use production API transactions and local echoes.
    async fn reader_profile(&self, tenant: &T) -> String {
        let (name, profile) = self.bare_profile(tenant).await;
        let profile_ref = json!({"data": {"type": "profiles", "id": profile}});
        let mut admin = self.tdb.admin().await;
        let collection: Uuid =
            sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
                .bind(tenant.id.as_uuid())
                .fetch_one(&mut admin)
                .await
                .unwrap();
        let objects_path = format!("/{}/api/profile-object-permissions", tenant.slug);
        let body = json!({"data": {"type": "profile-object-permissions", "attributes": {"canRead": true}, "relationships": {"profileId": profile_ref, "collectionId": {"data": {"type": "collections", "id": collection}}}}});
        let (status, body) = self
            .call(
                &self.running,
                Method::POST,
                &objects_path,
                tenant,
                tenant.admin,
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        name
    }

    async fn reader_user(&self, tenant: &T, email: &str) -> Uuid {
        let profile = self.reader_profile(tenant).await;
        self.user(tenant, email, &profile).await
    }

    /// A socket to `running` as `user` of `tenant`, its credential expiring in an hour.
    async fn socket(&self, running: &Running, tenant: &T, user: Uuid) -> Ws {
        let cexp = epoch_seconds() + 3600;
        let jti = Uuid::now_v7().to_string();
        open(running, tenant, user, cexp, &jti, true).await.unwrap()
    }
}

/// A socket handshake to `running`; `subprotocol` offers `kn.realtime.v1`.
async fn open(
    running: &Running,
    tenant: &T,
    user: Uuid,
    cexp: i64,
    jti: &str,
    subprotocol: bool,
) -> Result<Ws, tungstenite::Error> {
    let path = tenant.socket_path();
    let assertion = running
        .signer
        .for_socket(crate::AUDIENCE, tenant.uuid(), user, &path, cexp, jti);
    handshake(running.addr, &path, &assertion, subprotocol).await
}

async fn handshake(
    addr: std::net::SocketAddr,
    path: &str,
    assertion: &str,
    subprotocol: bool,
) -> Result<Ws, tungstenite::Error> {
    let mut request = format!("ws://{addr}{path}").into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert(kn_service::assertion::HEADER, assertion.parse().unwrap());
    if subprotocol {
        headers.insert(
            "sec-websocket-protocol",
            "kn.realtime.v1, kn.bearer.not-read-by-core".parse().unwrap(),
        );
    }
    let (ws, response) = tokio_tungstenite::connect_async(request).await?;
    assert_eq!(
        response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok()),
        Some("kn.realtime.v1"),
        "core selects kn.realtime.v1 alone"
    );
    Ok(ws)
}

/// The next text message within `within`; `None` on timeout. Panics on a close.
async fn next_within(ws: &mut Ws, within: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next()).await.ok()?;
        match frame {
            Some(Ok(Message::Text(text))) => return Some(serde_json::from_str(text.as_str()).unwrap()),
            Some(Ok(Message::Close(frame))) => panic!("closed: {frame:?}"),
            Some(Ok(_)) => {}
            other => panic!("socket ended: {other:?}"),
        }
    }
}

async fn next(ws: &mut Ws) -> Value {
    loop {
        let message = next_within(ws, WAIT).await.expect("a message");
        // The fixtures' config events: the frame has its own test.
        if message["type"] != "manifest.changed" {
            return message;
        }
    }
}

/// Waits for the close frame; its code. Text before it is skipped.
async fn close_code(ws: &mut Ws) -> u16 {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("a close within the wait");
        match frame {
            Some(Ok(Message::Close(Some(frame)))) => return u16::from(frame.code),
            Some(Ok(Message::Close(None))) => return 1005,
            Some(Ok(_)) => {}
            Some(Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed)) | None => {
                return 1006;
            }
            Some(Err(e)) => panic!("socket failed: {e}"),
        }
    }
}

async fn send(ws: &mut Ws, message: Value) {
    ws.send(Message::Text(message.to_string().into())).await.unwrap();
}

async fn subscribe(ws: &mut Ws, collection: &str) -> Value {
    send(ws, json!({"type": "subscribe", "collection": collection})).await;
    next(ws).await
}

/// The answer to a `subscribe` of `collection` on a socket that may also carry events: the next
/// message that is not a `record.changed`. Events of a subscribed collection may arrive between
/// two subscribes (a write's event is relayed after its commit), and they never answer one.
async fn subscribe_answer(ws: &mut Ws, collection: &str) -> Value {
    send(ws, json!({"type": "subscribe", "collection": collection})).await;
    loop {
        let message = next(ws).await;
        if message["type"] != "record.changed" {
            return message;
        }
    }
}

async fn subscribed(ws: &mut Ws, collection: &str) {
    let answer = subscribe(ws, collection).await;
    assert_eq!(answer, json!({"type": "subscribed", "collection": collection}));
}

/// The next `record.changed`, checked to carry exactly the five members and no data (C2).
async fn change(ws: &mut Ws) -> (String, String) {
    let message = next(ws).await;
    let object = message.as_object().unwrap();
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["changeType", "collection", "recordId", "timestamp", "type"],
        "{message}"
    );
    assert_eq!(message["type"], "record.changed");
    let timestamp = message["timestamp"].as_str().unwrap();
    assert!(
        timestamp.ends_with('Z') && timestamp.len() == "2026-11-02T10:15:30.123Z".len(),
        "{timestamp}"
    );
    (
        message["changeType"].as_str().unwrap().to_owned(),
        message["recordId"].as_str().unwrap().to_owned(),
    )
}

async fn quiet(ws: &mut Ws) {
    if let Some(message) = next_within(ws, QUIET).await {
        panic!("unexpected message: {message}");
    }
}

// --- Handshake (C1, C9, D10) ---
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated_with(pool, connect, TEMPLATE, provision_both).await;
    assert_ne!(provisioned(&tdb, "acme").await.id, provisioned(&tdb, "globex").await.id);
}

/// C1: without `kn.realtime.v1` the handshake answers `400` with the envelope; without an upgrade
/// `400`; an assertion without the credential claims (an `http` route's) `401`.
#[sqlx::test(migrations = false)]
async fn handshake_refusals(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let refused = open(&h.running, &h.a, h.a.admin, epoch_seconds() + 60, &jti, false)
        .await
        .unwrap_err();
    let tungstenite::Error::Http(response) = refused else {
        panic!("not an HTTP refusal: {refused:?}")
    };
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(response.body().as_deref().unwrap()).unwrap();
    assert_eq!(body["errors"][0]["code"], "BAD_REQUEST");
    assert_eq!(body["errors"][0]["detail"], "Subprotocol kn.realtime.v1 required");

    let path = h.a.socket_path();
    let assertion = h.running.signer.for_socket(
        crate::AUDIENCE,
        h.a.uuid(),
        h.a.admin,
        &path,
        epoch_seconds() + 60,
        &jti,
    );
    let plain = h
        .http
        .get(h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion)
        .header("sec-websocket-protocol", "kn.realtime.v1")
        .send()
        .await
        .unwrap();
    assert_eq!(plain.status(), StatusCode::BAD_REQUEST);

    let http_assertion = h.running.assertion(h.a.uuid(), Some(h.a.admin), "GET", &path);
    let refused = handshake(h.running.addr, &path, &http_assertion, true)
        .await
        .unwrap_err();
    let tungstenite::Error::Http(response) = refused else {
        panic!("not an HTTP refusal: {refused:?}")
    };
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// D10: one socket over `realtime.socket.max-per-user` is upgraded, then closed with `1013`.
#[sqlx::test(migrations = false)]
async fn over_the_user_limit_closes_1013(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("realtime.socket.max-per-user", "1")]).await;
    let mut first = h.socket(&h.running, &h.a, h.a.admin).await;
    let mut second = h.socket(&h.running, &h.a, h.a.admin).await;
    assert_eq!(close_code(&mut second).await, 1013);
    subscribed(&mut first, "gadgets").await;
}

// --- Subscribe and delivery (R2–R6, C5, C11, C18, R16) ---

/// C11: each replica's socket receives a change written through either replica (one broadcast
/// consumer per replica); the latency is reported, not asserted.
#[sqlx::test(migrations = false)]
async fn two_instances_fan_out(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let second = Running::start(h.db.clone(), connect_nats(&h.server).await).await;
    second.wait_ready().await;
    h.served(&second, &h.a, "gadgets").await;
    let mut one = h.socket(&h.running, &h.a, h.a.admin).await;
    let mut two = h.socket(&second, &h.a, h.a.admin).await;
    subscribed(&mut one, "gadgets").await;
    subscribed(&mut two, "gadgets").await;
    let mut latencies = Vec::new();
    for n in 0..5 {
        let started = Instant::now();
        let id = h.create(&h.a, json!({"name": format!("g{n}"), "size": n})).await;
        for ws in [&mut one, &mut two] {
            assert_eq!(change(ws).await, ("CREATED".to_owned(), id.clone()));
        }
        latencies.push(started.elapsed());
    }
    latencies.sort_unstable();
    eprintln!(
        "realtime fan-out latency, write to both sockets: max {:?}",
        latencies.last()
    );
    assert_eq!(second.stop().await, Exit::Clean);
}

/// R6: a socket receives its own tenant's changes only; R5: only of collections it subscribed
/// to; R3: after an unsubscribe, none.
#[sqlx::test(migrations = false)]
async fn events_never_cross_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    h.create(&h.b, json!({"name": "other tenant"})).await;
    h.user(&h.a, "someone@acme.example.test", "Standard User").await;
    let id = h.create(&h.a, json!({"name": "own tenant"})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), id));
    send(&mut ws, json!({"type": "unsubscribe", "collection": "gadgets"})).await;
    assert_eq!(
        next(&mut ws).await,
        json!({"type": "unsubscribed", "collection": "gadgets"})
    );
    h.create(&h.a, json!({"name": "after unsubscribe"})).await;
    quiet(&mut ws).await;
}

/// R16: a write that rolls back sends nothing; the next committed write is the first event.
#[sqlx::test(migrations = false)]
async fn rolled_back_write_sends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    let scope = h.scope(&h.a).await;
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    let collections = UserCollections::new(h.db.clone(), Arc::new(Scopes(TenantRegistry::new(h.db.clone()))));
    collections.load().await.unwrap();
    let engine = Engine::new(h.pipeline.clone(), collections)
        .with_cascade_authority(Arc::new(core_query::cascade::OpenCascadeAuthority));
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = engine
        .resolve(&mut tx, "gadgets", core_query::Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let request = Request::testing(&actor, None, None);
    let written = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            &gadgets,
            record(json!({"name": "rolled back"})),
        )
        .await
        .unwrap();
    drop(written);
    tx.rollback().await.unwrap();
    let id = h.create(&h.a, json!({"name": "committed"})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), id));
}

/// C18: one record's changes reach a socket in commit order.
#[sqlx::test(migrations = false)]
async fn per_record_order_is_commit_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    let id = h.create(&h.a, json!({"name": "ordered", "size": 0})).await;
    for size in 1..=5 {
        h.update(&h.a, &id, json!({"size": size})).await;
    }
    h.delete(&h.a, &id).await;
    let mut seen = Vec::new();
    for _ in 0..7 {
        let (change_type, record) = change(&mut ws).await;
        assert_eq!(record, id);
        seen.push(change_type);
    }
    let mut expected = vec!["CREATED".to_owned()];
    expected.extend(std::iter::repeat_n("UPDATED".to_owned(), 5));
    expected.push("DELETED".to_owned());
    assert_eq!(seen, expected);
}

/// C5: a subscribe is answered as a list read of the collection is (`200` → `subscribed`,
/// `403` → `FORBIDDEN`, `404` → `NOT_FOUND`, with the list's detail), for users on several
/// profiles and collections.
#[sqlx::test(migrations = false)]
async fn subscribe_decision_equals_list_decision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let standard = h.user(&h.a, "standard@acme.example.test", "Standard User").await;
    let administrator = h.user(&h.a, "sysadmin@acme.example.test", "System Administrator").await;
    let collections = ["gadgets", "setting-values", "users", "profiles", "no-such-collection"];
    let mut outcomes = Vec::new();
    for user in [h.a.admin, standard, administrator] {
        let mut ws = h.socket(&h.running, &h.a, user).await;
        for collection in collections {
            let path = format!("/{}/api/{collection}", h.a.slug);
            let (status, body) = h.call(&h.running, Method::GET, &path, &h.a, user, None).await;
            // The admins may list `users`, so the `users` events of the two users made above can
            // reach this socket after its subscribe, whenever the relay publishes them.
            let answer = subscribe_answer(&mut ws, collection).await;
            match status {
                StatusCode::OK => {
                    assert_eq!(answer, json!({"type": "subscribed", "collection": collection}));
                }
                StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                    let code = if status == StatusCode::FORBIDDEN {
                        "FORBIDDEN"
                    } else {
                        "NOT_FOUND"
                    };
                    assert_eq!(
                        answer,
                        json!({"type": "error", "code": code,
                            "detail": body["errors"][0]["detail"], "collection": collection}),
                        "{collection}"
                    );
                }
                other => panic!("{collection}: list answered {other}"),
            }
            outcomes.push(status);
        }
    }
    for status in [StatusCode::OK, StatusCode::FORBIDDEN, StatusCode::NOT_FOUND] {
        assert!(outcomes.contains(&status), "the corpus covers {status}");
    }
}

// --- Owner scope (spec p2/25 R28, C13) ---

/// R28, C13: a scoped subscriber hears a row entering and leaving its scope and nothing of a
/// foreign one, and a scope turned on under a live socket narrows that socket.
#[sqlx::test(migrations = false)]
async fn owner_scope_on_images(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let collection: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
        .bind(h.a.id.as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let body = json!({"data": {"type": "fields", "attributes": {
        "name": "assignee", "fieldType": "LOOKUP", "referenceTarget": "users"}, "relationships": {
        "collectionId": {"data": {"type": "collections", "id": collection}}}}});
    let path = format!("/{}/api/fields", h.a.slug);
    let (status, body) = h
        .call(&h.running, Method::POST, &path, &h.a, h.a.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reader = h.reader_user(&h.a, "scoped@acme.example.test").await;
    let gadgets = format!("/{}/api/gadgets", h.a.slug);
    let assigned = |name: &str, assignee: Uuid, id: Option<&str>| {
        let mut body = json!({"data": {"type": "gadgets", "attributes": {"name": name}, "relationships": {
            "assignee": {"data": {"type": "users", "id": assignee}}}}});
        if let Some(id) = id {
            body["data"]["id"] = json!(id);
        }
        body
    };
    let add = async |name: &str, assignee: Uuid| {
        let body = assigned(name, assignee, None);
        let (status, body) = h
            .call(&h.running, Method::POST, &gadgets, &h.a, h.a.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    };
    let reassign = async |id: &str, assignee: Uuid| {
        let body = assigned("moved", assignee, Some(id));
        let path = format!("{gadgets}/{id}");
        let (status, body) = h
            .call(&h.running, Method::PATCH, &path, &h.a, h.a.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    };

    let mut ws = h.socket(&h.running, &h.a, reader).await;
    subscribed(&mut ws, "gadgets").await;
    let before = add("open", h.a.admin).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), before));

    // The scope turned on under the live socket.
    let body = json!({"data": {"type": "collections", "id": collection, "attributes": {
        "ownerField": "assignee", "ownerScope": "ALL", "ownerScopeReads": true}}});
    let path = format!("/{}/api/collections/{collection}", h.a.slug);
    let (status, body) = h
        .call(&h.running, Method::PATCH, &path, &h.a, h.a.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = async || {
        let (status, body) = h.call(&h.running, Method::GET, &gadgets, &h.a, reader, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"].as_array().unwrap().len()
    };
    for _ in 0..100 {
        if list().await == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(list().await, 0, "the scope reached the reader");
    tokio::time::sleep(Duration::from_secs(1)).await;
    while next_within(&mut ws, Duration::from_millis(200)).await.is_some() {}

    // Foreign: nothing, not even the id.
    let foreign = add("foreign", h.a.admin).await;
    quiet(&mut ws).await;
    // Enter: an update whose new image is in scope.
    reassign(&foreign, reader).await;
    assert_eq!(change(&mut ws).await, ("UPDATED".to_owned(), foreign.clone()));
    // Leave: an update whose old image was in scope.
    reassign(&foreign, h.a.admin).await;
    assert_eq!(change(&mut ws).await, ("UPDATED".to_owned(), foreign.clone()));
    // Out of scope again: its delete sends nothing.
    h.delete(&h.a, &foreign).await;
    quiet(&mut ws).await;
    // Its own row's delete does.
    let own = add("own", reader).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), own.clone()));
    h.delete(&h.a, &own).await;
    assert_eq!(change(&mut ws).await, ("DELETED".to_owned(), own));
}

// --- Closes (C9, R11) ---

/// R11: the socket closes with `4001` when the access token (`cexp`) expires.
#[sqlx::test(migrations = false)]
async fn closes_4001_at_cexp(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let mut ws = open(&h.running, &h.a, h.a.admin, epoch_seconds() + 2, &jti, true)
        .await
        .unwrap();
    subscribed(&mut ws, "gadgets").await;
    let started = Instant::now();
    assert_eq!(close_code(&mut ws).await, 4001);
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
}

/// C9: a revoked token's socket closes with `4001` (the revocation view, as the edge's).
#[sqlx::test(migrations = false)]
async fn revoked_token_closes_4001(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let cexp = epoch_seconds() + 3600;
    let mut ws = open(&h.running, &h.a, h.a.admin, cexp, &jti, true).await.unwrap();
    let mut other = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    subscribed(&mut other, "gadgets").await;
    let nats = connect_nats(&h.server).await;
    let bucket = nats.jetstream().get_key_value("KN_REVOCATIONS").await.unwrap();
    let marker = kn_revocation::Marker {
        revoked_at_ms: kn_revocation::now_ms(),
        expires_at_ms: cexp * 1000 + 60_000,
    };
    bucket
        .put(
            kn_revocation::jwt_key(&jti),
            serde_json::to_vec(&marker).unwrap().into(),
        )
        .await
        .unwrap();
    let started = Instant::now();
    assert_eq!(close_code(&mut ws).await, 4001);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    let id = h.create(&h.a, json!({"name": "still open"})).await;
    assert_eq!(change(&mut other).await, ("CREATED".to_owned(), id));
}

/// C9: a user set `INACTIVE` (a principal invalidation) has its sockets closed with `4001`.
#[sqlx::test(migrations = false)]
async fn inactive_user_closes_4001(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.reader_user(&h.a, "member@acme.example.test").await;
    let mut ws = h.socket(&h.running, &h.a, member).await;
    let mut admin = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    subscribed(&mut admin, "gadgets").await;
    h.write(&h.a, &PLATFORM, USERS, Some(member), json!({"status": "INACTIVE"}))
        .await;
    assert_eq!(close_code(&mut ws).await, 4001);
    let id = h.create(&h.a, json!({"name": "admin still sees it"})).await;
    assert_eq!(change(&mut admin).await, ("CREATED".to_owned(), id));
}

/// C9: a user moved to a profile without `API_ACCESS` has its sockets closed with `4001`.
#[sqlx::test(migrations = false)]
async fn lost_api_access_closes_4001(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.reader_user(&h.a, "member@acme.example.test").await;
    let mut ws = h.socket(&h.running, &h.a, member).await;
    subscribed(&mut ws, "gadgets").await;
    h.reassign(&h.a, member, "Read Only").await;
    assert_eq!(close_code(&mut ws).await, 4001);
}

/// Spec p2/33 R26: committed route writes reach a socket that subscribes to nothing as a
/// payload-free frame, a burst coalesces, and another tenant's socket hears nothing.
#[sqlx::test(migrations = false)]
async fn a_saved_route_sends_the_manifest_frame(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.reader_user(&h.a, "member@acme.example.test").await;
    let mut ws = h.socket(&h.running, &h.a, member).await;
    let mut foreign = h.socket(&h.running, &h.b, h.b.admin).await;
    // The fixtures' own config events reach the sockets first.
    let quiet = Duration::from_millis(800);
    while next_within(&mut ws, quiet).await.is_some() {}
    while next_within(&mut foreign, quiet).await.is_some() {}

    let scope = h.scope(&h.a).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let request = Request::testing(&PLATFORM, None, None);
    let routes = h.registry.get("ui-routes").unwrap();
    let mut pending = Vec::new();
    for index in 0..3 {
        let attributes = json!({
            "name": format!("tenant.page-{index}"), "path": format!("/page-{index}"), "area": "app", "chrome": "app",
            "target": {"kind": "component", "ref": "shell.app-home"},
        });
        let written = h
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, routes, record(attributes))
            .await
            .unwrap();
        pending.extend(written.pending);
    }
    h.emitter.outbox().commit(tx, pending).await.unwrap();

    assert_eq!(
        next_within(&mut ws, WAIT).await,
        Some(json!({"type": "manifest.changed"}))
    );
    assert_eq!(next_within(&mut ws, quiet).await, None, "a burst is one frame");
    assert_eq!(next_within(&mut foreign, Duration::from_millis(100)).await, None);
}

/// R26–R29: a committed route must be visible to another replica while a preceding,
/// unrelated config handler keeps that replica's ordinary dispatcher blocked.
#[sqlx::test(migrations = false)]
async fn a_route_notice_outpaces_a_blocked_metadata_handler(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tokio_util::sync::CancellationToken;

    let h = Harness::private(pool, connect).await;
    let member = h.reader_user(&h.a, "member@acme.example.test").await;
    let receiver = Narrowed::start_with(&h, None, h.db.clone()).await;
    let mut ws = receiver.socket(&h.a, member).await;
    let quiet = Duration::from_millis(800);
    while next_within(&mut ws, quiet).await.is_some() {}

    let entered = Arc::new(tokio::sync::Notify::new());
    let handled = Arc::new(tokio::sync::Notify::new());
    let release = CancellationToken::new();
    let cancel = CancellationToken::new();
    let _release_on_exit = release.clone().drop_guard();
    let _cancel_on_exit = cancel.clone().drop_guard();
    let primary = core_events::ConfigDispatcher::new()
        .on("realtime-route-backlog-test", {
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
        })
        .on("ui-routes", {
            let realtime = receiver.realtime.clone();
            let handled = handled.clone();
            move |delivery| {
                let realtime = realtime.clone();
                let handled = handled.clone();
                async move {
                    realtime.on_config(delivery).await?;
                    handled.notify_one();
                    Ok(())
                }
            }
        });
    let tenants = TenantRegistry::new(h.db.clone());
    let settings = crate::settings::over(&h.db, &tenants);
    settings.load().await.unwrap();
    let nats = connect_nats(&h.server).await;
    let primary = primary
        .subscribe(
            &nats,
            "realtime-route-blocked-primary",
            crate::settings::broadcast(&settings),
            &cancel,
        )
        .await
        .unwrap();
    let primary_task = tokio::spawn(primary.run(cancel.clone()));

    let scope = h.scope(&h.a).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let pending = core_events::emit_config_changed(
        &h.emitter,
        &mut tx,
        &kn_nats::EventContext::default(),
        core_events::ConfigChanged {
            collection: "realtime-route-backlog-test".into(),
            record_id: Uuid::now_v7(),
            change: core_events::ConfigChange::Updated,
            version: None,
            changed_fields: Vec::new(),
            parents: Default::default(),
        },
    )
    .await
    .unwrap();
    h.emitter.outbox().commit(tx, vec![pending]).await.unwrap();
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();

    h.write(
        &h.a,
        &PLATFORM,
        "ui-routes",
        None,
        json!({
            "name": "tenant.route-notice",
            "path": "/route-notice",
            "area": "app",
            "chrome": "app",
            "target": {"kind": "component", "ref": "shell.app-home"}
        }),
    )
    .await;
    assert_eq!(
        next_within(&mut ws, Duration::from_secs(5)).await,
        Some(json!({"type": "manifest.changed"}))
    );
    assert!(!release.is_cancelled(), "the ordinary handler must still be blocked");

    // Delivery through the ordinary follower still does its scope work, but must not
    // issue another manifest frame for the same event.
    release.cancel();
    tokio::time::timeout(WAIT, handled.notified()).await.unwrap();
    assert_eq!(
        next_within(&mut ws, quiet).await,
        None,
        "the route notice is deduplicated"
    );

    cancel.cancel();
    primary_task.await.unwrap();
    ws.close(None).await.unwrap();
    receiver.stop().await;
    assert_eq!(h.running.stop().await, Exit::Clean);
}

/// C9: a suspended tenant's sockets close with `4001`; another tenant's stay open.
#[sqlx::test(migrations = false)]
async fn suspended_tenant_closes_4001(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut suspended = h.socket(&h.running, &h.b, h.b.admin).await;
    let mut other = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut suspended, "gadgets").await;
    subscribed(&mut other, "gadgets").await;
    let body = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let path = format!("/{}/api/admin/tenants/{}", h.a.slug, h.b.uuid());
    let (status, body) = h
        .call(&h.running, Method::PATCH, &path, &h.a, h.a.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(close_code(&mut suspended).await, 4001);
    let id = h.create(&h.a, json!({"name": "open"})).await;
    assert_eq!(change(&mut other).await, ("CREATED".to_owned(), id));
}

/// C9: shutdown closes every socket with `1012`.
#[sqlx::test(migrations = false)]
async fn shutdown_closes_1012(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    let Harness { running, tdb, .. } = h;
    let stopped = tokio::spawn(running.stop());
    assert_eq!(close_code(&mut ws).await, 1012);
    assert_eq!(stopped.await.unwrap(), Exit::Clean);
    drop(tdb);
}

/// C9: more than `realtime.socket.client-messages-per-minute` messages close with `1008`; a
/// message over `realtime.socket.max-message-bytes` with `1009`; a binary frame with `1003`.
#[sqlx::test(migrations = false)]
async fn rate_limit_closes_1008(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(
        pool,
        connect,
        &[
            ("realtime.socket.client-messages-per-minute", "10"),
            ("realtime.socket.max-message-bytes", "256"),
        ],
    )
    .await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    for _ in 0..10 {
        subscribed(&mut ws, "gadgets").await;
    }
    send(&mut ws, json!({"type": "subscribe", "collection": "gadgets"})).await;
    assert_eq!(close_code(&mut ws).await, 1008);

    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    send(&mut ws, json!({"type": "subscribe", "collection": "x".repeat(300)})).await;
    assert_eq!(close_code(&mut ws).await, 1009);

    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    ws.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
    assert_eq!(close_code(&mut ws).await, u16::from(CloseCode::Unsupported));
}

/// The protocol's error messages keep today's texts and leave the socket open.
#[sqlx::test(migrations = false)]
async fn invalid_messages_answer_errors(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    ws.send(Message::Text("[]".into())).await.unwrap();
    assert_eq!(
        next(&mut ws).await,
        json!({"type": "error", "code": "INVALID_MESSAGE", "detail": "Message must be a JSON object"})
    );
    send(&mut ws, json!({"type": "ping"})).await;
    assert_eq!(
        next(&mut ws).await,
        json!({"type": "error", "code": "UNKNOWN_TYPE", "detail": "Unknown message type: ping"})
    );
    subscribed(&mut ws, "gadgets").await;
}

// --- Resync and scope changes (C12, C15) ---

/// C12: a `reloaded` of the record consumer (a NATS restart loses the ephemeral consumer)
/// sends `resync` to every socket; deliveries continue after it.
#[sqlx::test(migrations = false)]
async fn reloaded_sends_resync(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::private(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    let server = h.server.clone();
    tokio::task::spawn_blocking(move || server.private().restart())
        .await
        .unwrap();
    let mut resynced = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !resynced && Instant::now() < deadline {
        if let Some(message) = next_within(&mut ws, Duration::from_secs(1)).await {
            resynced = message == json!({"type": "resync"});
        }
    }
    assert!(resynced, "no resync after the consumer was lost");
    h.running.wait_ready().await;
    let started = Instant::now();
    loop {
        let path = format!("/{}/api/gadgets", h.a.slug);
        let body = json!({"data": {"type": "gadgets", "attributes": {"name": "after the restart"}}});
        let (status, _) = h
            .call(&h.running, Method::POST, &path, &h.a, h.a.admin, Some(body))
            .await;
        if status == StatusCode::CREATED {
            break;
        }
        assert!(started.elapsed() < WAIT, "no write after the restart: {status}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let message = next_within(&mut ws, Duration::from_secs(20)).await.unwrap();
    assert!(
        message["type"] == "record.changed" || message["type"] == "resync",
        "{message}"
    );
}

/// C15: a user who loses read on a subscribed collection (a profile change: the principal
/// invalidation's recompute) gets `FORBIDDEN` with the list's detail, and the subscription
/// ends; its other subscriptions stay.
#[sqlx::test(migrations = false)]
async fn lost_read_access_sends_forbidden_and_unsubscribes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let reader = h.reader_profile(&h.a).await;
    let member = h.user(&h.a, "member@acme.example.test", "System Administrator").await;
    let mut ws = h.socket(&h.running, &h.a, member).await;
    subscribed(&mut ws, "setting-values").await;
    subscribed(&mut ws, "gadgets").await;
    h.reassign(&h.a, member, &reader).await;
    let path = format!("/{}/api/setting-values", h.a.slug);
    let (status, body) = h.call(&h.running, Method::GET, &path, &h.a, member, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        next(&mut ws).await,
        json!({"type": "error", "code": "FORBIDDEN", "detail": body["errors"][0]["detail"],
            "collection": "setting-values"})
    );
    let id = h.create(&h.a, json!({"name": "still subscribed"})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), id));
}

/// C15: a deactivated collection (a tenant `ConfigChanged`'s recompute) sends `NOT_FOUND` and
/// ends the subscription.
#[sqlx::test(migrations = false)]
async fn deleted_collection_sends_not_found(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    let mut admin = h.tdb.admin().await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
        .bind(h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    h.write(&h.a, &actor, COLLECTIONS, Some(id), json!({"active": false}))
        .await;
    let message = next(&mut ws).await;
    assert_eq!(message["type"], "error", "{message}");
    assert_eq!(message["code"], "NOT_FOUND", "{message}");
    assert_eq!(message["collection"], "gadgets", "{message}");
}

// --- The per-event check behind a narrowing gate (C3) ---

/// Core's gate, with an access hook that narrows reads of `gadgets` to `size >= min` (as
/// slices 14 and 25 will).
struct NarrowGate {
    inner: RecordGate,
    min: Arc<Mutex<Option<i64>>>,
}

impl Gate for NarrowGate {
    type Identity = <RecordGate as Gate>::Identity;
    type Caller = <RecordGate as Gate>::Caller;

    fn admissions(
        &self,
        caller: &Self::Caller,
        collection: &Collection,
        operation: Operation,
    ) -> Result<core_metadata::Admissions, ApiError> {
        self.inner.admissions(caller, collection, operation)
    }

    fn binding(&self, identity: &Self::Identity) -> kn_db::NodeBinding {
        self.inner.binding(identity)
    }

    fn at_root(&self, identity: &Self::Identity) -> bool {
        self.inner.at_root(identity)
    }

    fn bound(&self, identity: &Self::Identity) -> Option<(Uuid, Uuid)> {
        self.inner.bound(identity)
    }

    fn identify<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Self::Identity, ApiError>> {
        self.inner.identify(head)
    }

    fn scope(&self, identity: &Self::Identity) -> TenantScope {
        self.inner.scope(identity)
    }

    fn caller<'a>(
        &'a self,
        identity: &'a Self::Identity,
        tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<Self::Caller, ApiError>> {
        self.inner.caller(identity, tx)
    }

    fn access<'a>(
        &'a self,
        caller: &'a Self::Caller,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        operation: Operation,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>> {
        Box::pin(async move {
            let scope = self.inner.access(caller, tx, collection, operation).await?;
            let min = *self.min.lock().unwrap();
            Ok(match min {
                Some(min) if collection.name() == "gadgets" && operation == Operation::Read => {
                    ReadScope::testing_rows(vec![Condition::Compare {
                        field: query_field(collection, "size").unwrap(),
                        op: Operator::Gte,
                        value: Typed::Integer(min),
                    }])
                }
                _ => scope,
            })
        })
    }

    fn holds(&self, caller: &Self::Caller, permission: &str) -> bool {
        self.inner.holds(caller, permission)
    }

    fn subject(&self, identity: &Self::Identity) -> Option<Uuid> {
        self.inner.subject(identity)
    }

    fn credential(&self, identity: &Self::Identity) -> Option<Credential> {
        self.inner.credential(identity)
    }

    fn actor(&self, caller: &Self::Caller) -> Option<Actor> {
        self.inner.actor(caller)
    }
}

/// A realtime service behind [`NarrowGate`] on its own loopback port, beside the core process
/// (which writes and relays the events).
struct Narrowed {
    addr: std::net::SocketAddr,
    signer: TestSigner,
    realtime: Realtime<NarrowGate>,
    stop: SignalSender,
    task: JoinHandle<Exit>,
}

impl Narrowed {
    async fn start(h: &Harness, min: i64) -> Self {
        Self::start_with(h, Some(min), h.db.clone()).await
    }

    /// The service with `min` (`None`: core's gate as it is) and its delivery reads on `db`.
    async fn start_with(h: &Harness, min: Option<i64>, db: Db) -> Self {
        let tenants = TenantRegistry::new(h.db.clone());
        tenants.load().await.unwrap();
        let settings = crate::settings::over(&h.db, &tenants);
        settings.load().await.unwrap();
        let collections = UserCollections::new(h.db.clone(), Arc::new(Scopes(tenants.clone())));
        collections.load().await.unwrap();
        let signer = TestSigner::new();
        let auth = Authenticator::new(
            Verifier::new(signer.keys(), crate::AUDIENCE),
            tenants.clone(),
            h.db.clone(),
        );
        // Kn-dev spec p9/04 R14: the tree gate admits a socket bound below the root, as core's
        // routes mount it.
        let tree_gate = core_authz::tree_gate::TreeGate::new(&auth, settings.clone());
        let gate = NarrowGate {
            inner: RecordGate::new(auth, h.db.clone()),
            min: Arc::new(Mutex::new(min)),
        };
        let routable_tenants = tenants.clone();
        let realtime = Realtime::new(Parts {
            gate,
            engine: Engine::new(h.pipeline.clone(), collections)
                .with_cascade_authority(Arc::new(core_query::cascade::OpenCascadeAuthority)),
            db,
            settings: settings.clone(),
            routable: Arc::new(move |tenant| routable_tenants.get(tenant).is_some_and(|t| t.is_routable())),
        });
        let nats = connect_nats(&h.server).await;
        let (startup, background) = realtime.tasks(nats, crate::settings::broadcast(&settings));
        let routes = Realtime::<NarrowGate>::add(Routes::new())
            .route_layer(axum::middleware::from_fn_with_state(
                tree_gate,
                core_authz::tree_gate::layer,
            ))
            .with_state(realtime.clone());
        let mut service = Service::new("realtime-test", routes);
        for task in startup {
            service = service.startup_task(task);
        }
        for task in background {
            service = service.background_task(task);
        }
        let timings = Timings {
            drain_delay: Duration::ZERO,
            ..Timings::default()
        };
        let process = Process::new(crate::BUILD).timings(timings).service(service);
        let readiness = process.readiness();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, signals) = Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        tokio::time::timeout(WAIT, async {
            while !readiness.is_ready() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        Self {
            addr,
            signer,
            realtime,
            stop,
            task,
        }
    }

    async fn socket(&self, tenant: &T, user: Uuid) -> Ws {
        let path = tenant.socket_path();
        let jti = Uuid::now_v7().to_string();
        let assertion = self.signer.for_socket(
            crate::AUDIENCE,
            tenant.uuid(),
            user,
            &path,
            epoch_seconds() + 3600,
            &jti,
        );
        let mut ws = handshake(self.addr, &path, &assertion, true).await.unwrap();
        subscribed(&mut ws, "gadgets").await;
        ws
    }

    /// `user`'s socket bound to `(node, assignment)`, subscribed to `gadgets`.
    async fn node_socket(&self, tenant: &T, user: Uuid, node: Uuid, assignment: Uuid) -> Ws {
        let path = tenant.socket_path();
        let binding = kn_service::assertion::Binding { node, assignment };
        let assertion = self.signer.bound(binding).for_socket(
            crate::AUDIENCE,
            tenant.uuid(),
            user,
            &path,
            epoch_seconds() + 3600,
            &Uuid::now_v7().to_string(),
        );
        let mut ws = handshake(self.addr, &path, &assertion, true).await.unwrap();
        subscribed(&mut ws, "gadgets").await;
        ws
    }

    async fn stop(self) {
        self.stop.send();
        assert_eq!(self.task.await.unwrap(), Exit::Clean);
    }
}

/// A note long enough that the record event is stored slim (`events.max-payload-bytes`): no
/// images, so the check cannot decide.
fn long_note() -> String {
    "n".repeat(3000)
}

/// C5: a subscribe is always answered. One whose socket's scope never settles is closed with
/// `1013`, not left unanswered, and a new socket subscribes once the scope has settled.
#[sqlx::test(migrations = false)]
async fn a_subscribe_outrun_by_scope_changes_is_still_answered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let narrowed = Narrowed::start(&h, 5).await;
    let mut ws = narrowed.socket(&h.a, h.a.admin).await;
    let realtime = narrowed.realtime.clone();
    let churn = tokio::spawn(async move {
        loop {
            realtime.suspend_all();
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
    });
    send(&mut ws, json!({"type": "subscribe", "collection": "setting-values"})).await;
    assert_eq!(close_code(&mut ws).await, 1013);
    churn.abort();
    let _ = churn.await;
    narrowed.socket(&h.a, h.a.admin).await;
    narrowed.stop().await;
}

/// C3: with a narrowing read scope, an event is delivered when the record is in the
/// subscriber's view after (or, for an update, before) the change; else it is not.
#[sqlx::test(migrations = false)]
async fn narrowing_hook_filters_events(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let narrowed = Narrowed::start(&h, 5).await;
    let mut ws = narrowed.socket(&h.a, h.a.admin).await;
    h.create(&h.a, json!({"name": "small", "size": 1})).await;
    let big = h.create(&h.a, json!({"name": "big", "size": 9})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), big.clone()));
    // Leaving the view is a change the subscriber must see; outside it, none.
    h.update(&h.a, &big, json!({"size": 2})).await;
    assert_eq!(change(&mut ws).await, ("UPDATED".to_owned(), big.clone()));
    h.update(&h.a, &big, json!({"size": 3})).await;
    h.delete(&h.a, &big).await;
    let marker = h.create(&h.a, json!({"name": "marker", "size": 7})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), marker));
    narrowed.stop().await;
}

/// C3: an undecidable `CREATED` (a slim event) is re-read as the subscriber with its scope:
/// delivered when readable, not when outside the view.
#[sqlx::test(migrations = false)]
async fn undecidable_create_rereads_as_subscriber(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("events.max-payload-bytes", "2000")]).await;
    let narrowed = Narrowed::start(&h, 5).await;
    let mut ws = narrowed.socket(&h.a, h.a.admin).await;
    h.create(&h.a, json!({"name": "slim small", "size": 1, "note": long_note()}))
        .await;
    let readable = h
        .create(&h.a, json!({"name": "slim big", "size": 9, "note": long_note()}))
        .await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), readable));
    narrowed.stop().await;
}

/// C3, D9: an undecidable `DELETED` is not delivered: the record is gone, so no re-read can
/// decide it.
#[sqlx::test(migrations = false)]
async fn undecidable_delete_is_not_delivered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("events.max-payload-bytes", "2000")]).await;
    let narrowed = Narrowed::start(&h, 5).await;
    let mut ws = narrowed.socket(&h.a, h.a.admin).await;
    let slim = h
        .create(&h.a, json!({"name": "slim big", "size": 9, "note": long_note()}))
        .await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), slim.clone()));
    h.delete(&h.a, &slim).await;
    let marker = h.create(&h.a, json!({"name": "marker", "size": 7})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), marker));
    narrowed.stop().await;
}

/// Spec p2/21 R6: a change of a collection with protected fields reaches a socket as an
/// invalidation that holds no value of them.
#[sqlx::test(migrations = false)]
async fn a_protected_field_never_reaches_a_socket(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let body = json!({"data": {"type": "collection-definitions", "attributes": {
    "idPrefix": crate::testing::test_prefix("safes"), "name": "safes", "displayName": "Safes", "fields": [
        {"name": "name", "type": "STRING"},
        {"name": "pin", "type": "STRING", "classification": "secret"},
        {"name": "note", "type": "STRING", "encrypted": true}
    ]}}});
    let path = format!("/{}/api/collection-definitions", h.a.slug);
    let (status, created) = h
        .call(&h.running, Method::POST, &path, &h.a, h.a.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    h.served(&h.running, &h.a, "safes").await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "safes").await;
    let document = json!({"data": {"type": "safes", "attributes": {
        "name": "a", "pin": "p221-sentinel-value", "note": "p221-sentinel-value"}}});
    let path = format!("/{}/api/safes", h.a.slug);
    let (status, created) = h
        .call(&h.running, Method::POST, &path, &h.a, h.a.admin, Some(document))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let frame = next(&mut ws).await;
    assert_eq!(frame["collection"], "safes", "{frame}");
    assert!(!frame.to_string().contains("p221-sentinel-value"), "{frame}");
}

/// Spec p2/41 R13: `config refresh` of a `ui-*` type for one tenant reaches the hub through
/// `kn.config.reload`: that tenant's open view watch ends and its sockets get one
/// `manifest.changed`; another tenant's socket hears nothing.
#[sqlx::test(migrations = false)]
async fn a_ui_config_refresh_closes_view_watches_and_sends_the_manifest_frame(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let mut ws = h.socket(&h.running, &h.a, h.a.admin).await;
    let mut foreign = h.socket(&h.running, &h.b, h.b.admin).await;
    let quiet = Duration::from_millis(800);
    while next_within(&mut ws, quiet).await.is_some() {}
    while next_within(&mut foreign, quiet).await.is_some() {}
    let subscription = Uuid::now_v7();
    send(
        &mut ws,
        json!({"type": "view.subscribe", "subscriptionId": subscription, "view": "core.views"}),
    )
    .await;
    let acked = next(&mut ws).await;
    assert_eq!(acked["type"], "view.subscribed", "{acked}");

    let emitter = crate::testing::emitter_on(&h.db).await;
    let mut out = Vec::new();
    let target = crate::cli::RefreshTarget::Tenant(h.a.slug.to_owned());
    assert!(
        crate::cli::config_refresh(&h.db, &emitter, &h.registry, &target, "ui-views", &mut out)
            .await
            .unwrap()
    );
    let mut seen = Vec::new();
    while let Some(frame) = next_within(&mut ws, WAIT.min(Duration::from_secs(3))).await {
        seen.push(frame);
    }
    assert!(
        seen.iter().any(|f| f["type"] == "view.invalidated"
            && f["subscriptionId"] == json!(subscription)
            && f["reason"] == "refresh"),
        "{seen:?}"
    );
    assert_eq!(
        seen.iter().filter(|f| f["type"] == "manifest.changed").count(),
        1,
        "{seen:?}"
    );
    assert_eq!(next_within(&mut foreign, Duration::from_millis(200)).await, None);
}

/// Kn-dev spec p3/12 C6: the record scope of flow runs is a list's, never a subscription's: a
/// member's subscribe to `flow-runs` is refused as their unfiltered list is, the admin's is not.
#[sqlx::test(migrations = false)]
async fn run_realtime_stays_admin_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.reader_user(&h.a, "member@acme.example.test").await;
    let mut ws = h.socket(&h.running, &h.a, member).await;
    subscribed(&mut ws, "gadgets").await;
    let answer = subscribe_answer(&mut ws, "flow-runs").await;
    assert_eq!(answer["type"], "error", "{answer}");
    assert_eq!(answer["code"], "FORBIDDEN", "{answer}");
    let mut admin = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut admin, "flow-runs").await;
}

/// `user`'s root assignment in `tenant`, read as the platform.
async fn root_assignment(h: &Harness, tenant: &T, user: Uuid) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1")
        .bind(tenant.uuid())
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Kn-dev spec p9/02 R32: a socket closes `4001` when its assignment is suspended (the
/// principal invalidation of the write); another user's socket stays.
#[sqlx::test(migrations = false)]
async fn a_suspended_assignment_closes_the_socket(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.reader_user(&h.a, "member@acme.example.test").await;
    let mut ws = h.socket(&h.running, &h.a, member).await;
    let mut admin = h.socket(&h.running, &h.a, h.a.admin).await;
    subscribed(&mut ws, "gadgets").await;
    subscribed(&mut admin, "gadgets").await;
    let root = root_assignment(&h, &h.a, member).await;
    h.write(
        &h.a,
        &PLATFORM,
        core_org_tree::assignments::ASSIGNMENTS,
        Some(root),
        json!({"status": "SUSPENDED"}),
    )
    .await;
    assert_eq!(close_code(&mut ws).await, 4001);
    let id = h.create(&h.a, json!({"name": "admin still sees it"})).await;
    assert_eq!(change(&mut admin).await, ("CREATED".to_owned(), id));
}

/// A region `North` under `tenant`'s root, and `member`'s assignment there with their profile.
async fn north_assignment(h: &Harness, tenant: &T, member: Uuid) -> (Uuid, Uuid) {
    let admin_actor = Actor::User {
        tenant_id: tenant.id,
        user_id: tenant.admin,
        via: None,
        credential: Default::default(),
    };
    h.write(
        tenant,
        &admin_actor,
        core_org_tree::TYPES,
        None,
        json!({"name": "region", "displayName": "Region", "allowedParents": ["root"]}),
    )
    .await;
    let north = id_of(
        &h.write(
            tenant,
            &admin_actor,
            core_org_tree::NODES,
            None,
            json!({"name": "North", "nodeType": "region", "parent": tenant.uuid().to_string()}),
        )
        .await,
    );
    let assignment = Uuid::now_v7();
    let mut db = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
         SELECT $1, $2, $3, $4, profile_id FROM platform_user WHERE tenant_id = $2 AND id = $3",
    )
    .bind(assignment)
    .bind(tenant.uuid())
    .bind(member)
    .bind(north)
    .execute(&mut db)
    .await
    .unwrap();
    (north, assignment)
}

/// `member`'s socket bound to `(node, assignment)`.
async fn node_socket(h: &Harness, tenant: &T, member: Uuid, node: Uuid, assignment: Uuid) -> Ws {
    let path = tenant.socket_path();
    let binding = kn_service::assertion::Binding { node, assignment };
    let assertion = h.running.signer.bound(binding).for_socket(
        crate::AUDIENCE,
        tenant.uuid(),
        member,
        &path,
        epoch_seconds() + 3600,
        &Uuid::now_v7().to_string(),
    );
    handshake(h.running.addr, &path, &assertion, true).await.unwrap()
}

/// A `gadgets` record placed at `node` by the admin.
async fn create_at(h: &Harness, tenant: &T, node: Uuid, attributes: Value) -> String {
    let path = format!("/{}/api/gadgets", tenant.slug);
    let body = json!({"data": {
        "type": "gadgets",
        "attributes": attributes,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node.to_string()}}},
    }});
    let (status, body) = h
        .call(&h.running, Method::POST, &path, tenant, tenant.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// Kn-dev spec p9/05 R17–R19: a binding below the root opens a socket, and one user's two
/// bindings are decided apart: the root socket gets every record, the node socket only those in
/// its reach (the probe). Kn-dev spec p9/02 R32: `kn.inval.org-node.<id>` recomputes the tenant's
/// sockets, so the node's suspension closes the node socket and leaves the root one open.
#[sqlx::test(migrations = false)]
async fn one_user_two_bindings_decided_apart(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let (north, assignment) = north_assignment(&h, tenant, member).await;
    let mut node = node_socket(&h, tenant, member, north, assignment).await;
    subscribed(&mut node, "gadgets").await;
    let mut root = h.socket(&h.running, tenant, member).await;
    subscribed(&mut root, "gadgets").await;
    // The node's creation recomputes the tenant's sockets (its `kn.inval.org-node`), which may
    // answer with a `resync`: wait until both sockets hear a record at North.
    // A `resync` may stand for the warm-up record itself, so each one is answered with another.
    for n in 0.. {
        assert!(n < 5, "the sockets never settled");
        let warm = create_at(&h, tenant, north, json!({"name": format!("warm {n}")})).await;
        let mut settled = true;
        for ws in [&mut node, &mut root] {
            loop {
                let message = next(ws).await;
                if message["type"] == "resync" {
                    settled = false;
                }
                if message["type"] == "record.changed" && message["recordId"] == json!(warm) {
                    break;
                }
                if message["type"] == "resync" {
                    break;
                }
            }
        }
        if settled {
            break;
        }
    }

    let at_root = h.create(tenant, json!({"name": "at the root"})).await;
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), at_root.clone()));
    let at_north = create_at(&h, tenant, north, json!({"name": "at north"})).await;
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), at_north.clone()));
    // The root's record never reached the node socket: its first change is North's.
    assert_eq!(change(&mut node).await, ("CREATED".to_owned(), at_north.clone()));
    // An update of the root's record is not delivered at the node either.
    h.update(tenant, &at_root, json!({"name": "still at the root"})).await;
    h.update(tenant, &at_north, json!({"name": "north again"})).await;
    assert_eq!(change(&mut node).await, ("UPDATED".to_owned(), at_north));

    let admin_actor = Actor::User {
        tenant_id: tenant.id,
        user_id: tenant.admin,
        via: None,
        credential: Default::default(),
    };
    h.write(
        tenant,
        &admin_actor,
        core_org_tree::NODES,
        Some(north),
        json!({"status": "SUSPENDED"}),
    )
    .await;
    assert_eq!(close_code(&mut node).await, 4001);
    let id = h.create(tenant, json!({"name": "the root socket stays"})).await;
    loop {
        let message = next(&mut root).await;
        if message["type"] == "resync" {
            // The create raced the recompute, which holds the tenant's events and answers them
            // with one `resync`; once it is sent, the socket is live again.
            let again = h.create(tenant, json!({"name": "after the recompute"})).await;
            // The first create's event may still arrive after the resync: it is delivered, not
            // refused, so skip it.
            let mut delivered = change(&mut root).await;
            if delivered.1 == id {
                delivered = change(&mut root).await;
            }
            assert_eq!(delivered, ("CREATED".to_owned(), again));
            break;
        }
        assert_eq!(message["type"], "record.changed", "{message}");
        if message["recordId"] == json!(id) {
            break;
        }
    }
}

/// Kn-dev spec p9/05 R21 (b), p9/02 R32 (the coverage p9/03 C12 held back until realtime opened
/// below the root): a socket bound below a node closes `4001` when that node is suspended, and a
/// socket of the same user at the root stays open.
#[sqlx::test(migrations = false)]
async fn a_suspended_ancestor_closes_a_socket_below_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let admin_actor = Actor::User {
        tenant_id: tenant.id,
        user_id: tenant.admin,
        via: None,
        credential: Default::default(),
    };
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let (north, _) = north_assignment(&h, tenant, member).await;
    h.write(
        tenant,
        &admin_actor,
        core_org_tree::TYPES,
        None,
        json!({"name": "team", "displayName": "Team", "allowedParents": ["region"]}),
    )
    .await;
    let team = id_of(
        &h.write(
            tenant,
            &admin_actor,
            core_org_tree::NODES,
            None,
            json!({"name": "North team", "nodeType": "team", "parent": north.to_string()}),
        )
        .await,
    );
    let assignment = Uuid::now_v7();
    let mut db = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
         SELECT $1, $2, $3, $4, profile_id FROM platform_user WHERE tenant_id = $2 AND id = $3",
    )
    .bind(assignment)
    .bind(tenant.uuid())
    .bind(member)
    .bind(team)
    .execute(&mut db)
    .await
    .unwrap();
    drop(db);
    let mut below = node_socket(&h, tenant, member, team, assignment).await;
    subscribed(&mut below, "gadgets").await;
    let mut root = h.socket(&h.running, tenant, member).await;
    subscribed(&mut root, "gadgets").await;
    h.write(
        tenant,
        &admin_actor,
        core_org_tree::NODES,
        Some(north),
        json!({"status": "SUSPENDED"}),
    )
    .await;
    assert_eq!(close_code(&mut below).await, 4001);
    let id = h.create(tenant, json!({"name": "the root socket stays"})).await;
    loop {
        let message = next(&mut root).await;
        if message["type"] == "resync" {
            let again = h.create(tenant, json!({"name": "after the recompute"})).await;
            // The first create's event may still arrive after the resync: it is delivered, not
            // refused, so skip it.
            let mut delivered = change(&mut root).await;
            if delivered.1 == id {
                delivered = change(&mut root).await;
            }
            assert_eq!(delivered, ("CREATED".to_owned(), again));
            break;
        }
        assert_eq!(message["type"], "record.changed", "{message}");
        if message["recordId"] == json!(id) {
            break;
        }
    }
}

// --- Kn-dev spec p9/05: reach decided at delivery (R17, R19–R21) ---

fn admin_of(tenant: &T) -> Actor {
    Actor::User {
        tenant_id: tenant.id,
        user_id: tenant.admin,
        via: None,
        credential: Default::default(),
    }
}

/// A tree under `tenant`'s root: regions North and South, and a team under North.
struct Tree {
    north: Uuid,
    team: Uuid,
    south: Uuid,
}

async fn tree(h: &Harness, tenant: &T) -> Tree {
    let actor = admin_of(tenant);
    for (name, parent) in [("region", "root"), ("team", "region")] {
        h.write(
            tenant,
            &actor,
            core_org_tree::TYPES,
            None,
            json!({"name": name, "displayName": name, "allowedParents": [parent]}),
        )
        .await;
    }
    let node = async |name: &str, kind: &str, parent: Uuid| {
        id_of(
            &h.write(
                tenant,
                &actor,
                core_org_tree::NODES,
                None,
                json!({"name": name, "nodeType": kind, "parent": parent.to_string()}),
            )
            .await,
        )
    };
    let north = node("North", "region", tenant.uuid()).await;
    let team = node("North team", "team", north).await;
    let south = node("South", "region", tenant.uuid()).await;
    // Each node's `kn.inval.org-node` recompute, over before a socket opens.
    tokio::time::sleep(QUIET).await;
    Tree { north, team, south }
}

/// `member`'s assignment at `node`, with their profile.
async fn assign(h: &Harness, tenant: &T, member: Uuid, node: Uuid) -> Uuid {
    let assignment = Uuid::now_v7();
    let mut db = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
         SELECT $1, $2, $3, $4, profile_id FROM platform_user WHERE tenant_id = $2 AND id = $3",
    )
    .bind(assignment)
    .bind(tenant.uuid())
    .bind(member)
    .bind(node)
    .execute(&mut db)
    .await
    .unwrap();
    assignment
}

/// Moves the leaf `node` from under `from` to under `to` in the tables alone: no write, so no
/// `kn.inval.org-node` reaches the hub (its recompute held back for good).
async fn move_leaf(h: &Harness, tenant: &T, node: Uuid, from: Uuid, to: Uuid) {
    let mut db = h.tdb.admin().await;
    let tenant = tenant.uuid();
    sqlx::query("DELETE FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3")
        .bind(tenant)
        .bind(from)
        .bind(node)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES ($1, $2, $3, 1)")
        .bind(tenant)
        .bind(to)
        .bind(node)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("UPDATE org_node SET parent_id = $2 WHERE tenant_id = $1 AND id = $3")
        .bind(tenant)
        .bind(to)
        .bind(node)
        .execute(&mut db)
        .await
        .unwrap();
}

/// Waits until `ws` hears a record created at `node` with no `resync` before it, then drains
/// what else it holds.
async fn settle(h: &Harness, tenant: &T, ws: &mut Ws, node: Uuid) {
    for n in 0..5 {
        let warm = create_at(h, tenant, node, json!({"name": format!("warm {n}")})).await;
        loop {
            let message = next(ws).await;
            if message["type"] == "resync" {
                break;
            }
            if message["type"] == "record.changed" && message["recordId"] == json!(warm) {
                while next_within(ws, Duration::from_millis(300)).await.is_some() {}
                return;
            }
        }
    }
    panic!("the socket never settled");
}

/// Writes with `make` until `ws` hears the record it names: a `resync` (a recompute holding
/// the tenant's events) may stand for one.
async fn hear(ws: &mut Ws, mut make: impl AsyncFnMut() -> String) {
    for _ in 0..5 {
        let id = make().await;
        loop {
            let message = next(ws).await;
            if message["type"] == "resync" {
                break;
            }
            assert_eq!(message["type"], "record.changed", "{message}");
            if message["recordId"] == json!(id) {
                return;
            }
        }
    }
    panic!("never heard on this socket");
}

/// The probes the hub ran so far (kn-dev spec p9/05 R19): one span each.
fn probes(traced: &Traced) -> Vec<opentelemetry_sdk::trace::SpanData> {
    traced
        .spans()
        .into_iter()
        .filter(|span| span.name == core_realtime::PROBE_SPAN)
        .collect()
}

/// Kn-dev spec p9/05 R17: a view watch is admitted as the render is at the binding. A `setup`
/// view a render below the root answers `404 VIEW_NOT_FOUND` gets the not-found frame there;
/// the same user's root socket watches it.
#[sqlx::test(migrations = false)]
async fn view_watch_follows_render_admission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let member = h.user(tenant, "member@acme.example.test", "System Administrator").await;
    let t = tree(&h, tenant).await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let watch = json!({"type": "view.subscribe", "subscriptionId": Uuid::now_v7(), "view": "core.views"});
    let mut root = h.socket(&h.running, tenant, member).await;
    send(&mut root, watch.clone()).await;
    let answer = next(&mut root).await;
    assert_eq!(answer["type"], "view.subscribed", "{answer}");
    let mut node = node_socket(&h, tenant, member, t.north, assignment).await;
    send(&mut node, watch).await;
    let answer = next(&mut node).await;
    assert_eq!(answer["type"], "view.denied", "{answer}");
    assert_eq!(answer["code"], "VIEW_NOT_FOUND", "{answer}");
}

/// Kn-dev spec p9/05 R19: one probe per event, whatever its targets: two bindings at two nodes
/// (one of them with two sockets) cost one closure read, which carries both nodes.
#[sqlx::test(migrations = false)]
async fn probe_is_one_statement_per_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let north_member = h.reader_user(tenant, "north@acme.example.test").await;
    let south_member = h.reader_user(tenant, "south@acme.example.test").await;
    let at_north = assign(&h, tenant, north_member, t.north).await;
    let at_south = assign(&h, tenant, south_member, t.south).await;
    let mut north = node_socket(&h, tenant, north_member, t.north, at_north).await;
    let mut north_too = node_socket(&h, tenant, north_member, t.north, at_north).await;
    let mut south = node_socket(&h, tenant, south_member, t.south, at_south).await;
    for ws in [&mut north, &mut north_too, &mut south] {
        subscribed(ws, "gadgets").await;
    }
    settle(&h, tenant, &mut north, t.north).await;
    settle(&h, tenant, &mut south, t.south).await;
    while next_within(&mut north_too, Duration::from_millis(300)).await.is_some() {}

    let before = probes(&traced).len();
    let id = create_at(&h, tenant, t.team, json!({"name": "one event"})).await;
    assert_eq!(change(&mut north).await, ("CREATED".to_owned(), id.clone()));
    assert_eq!(change(&mut north_too).await, ("CREATED".to_owned(), id));
    // South heard only its own record: the team's was decided out of its reach.
    let marker = create_at(&h, tenant, t.south, json!({"name": "marker"})).await;
    assert_eq!(change(&mut south).await, ("CREATED".to_owned(), marker));
    let after = probes(&traced);
    assert_eq!(after.len() - before, 2, "one probe per event");
    for span in &after[before..] {
        let targets = span
            .attributes
            .iter()
            .find(|kv| kv.key.as_str() == "kn.realtime.targets")
            .map(|kv| kv.value.to_string());
        assert_eq!(targets.as_deref(), Some("2"), "the distinct target nodes");
    }
}

/// Kn-dev spec p9/05 R19: root targets, a `tenant` collection and a `root-write` collection
/// need no probe; each event is still delivered.
#[sqlx::test(migrations = false)]
async fn no_probe_for_root_tenant_or_root_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let body = json!({"data": {"type": "collection-definitions", "attributes": {
        "idPrefix": crate::testing::test_prefix("notes"), "name": "notes", "displayName": "Notes", "displayField": "name", "treeScope": "tenant",
        "fields": [{"name": "name", "type": "STRING", "required": true}]}}});
    let path = format!("/{}/api/collection-definitions", tenant.slug);
    let (status, body) = h
        .call(&h.running, Method::POST, &path, tenant, tenant.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.served(&h.running, tenant, "notes").await;
    let member = h.user(tenant, "member@acme.example.test", "System Administrator").await;
    let t = tree(&h, tenant).await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let mut root = h.socket(&h.running, tenant, member).await;
    subscribed(&mut root, "gadgets").await;
    let mut node = node_socket(&h, tenant, member, t.north, assignment).await;
    subscribed(&mut node, "notes").await;
    subscribed(&mut node, "list-views").await;
    settle(&h, tenant, &mut root, tenant.uuid()).await;
    let note = async |name: &str| {
        let path = format!("/{}/api/notes", tenant.slug);
        let body = json!({"data": {"type": "notes", "attributes": {"name": name}}});
        let (status, body) = h
            .call(&h.running, Method::POST, &path, tenant, tenant.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    };
    // The node socket settles on a note.
    let mut settled = false;
    for n in 0..5 {
        let warm = note(&format!("warm {n}")).await;
        let message = next(&mut node).await;
        if message["type"] == "record.changed" && message["recordId"] == json!(warm) {
            settled = true;
            break;
        }
    }
    assert!(settled, "the node socket never settled");
    while next_within(&mut node, Duration::from_millis(300)).await.is_some() {}

    let before = probes(&traced).len();
    hear(&mut root, async || {
        create_at(&h, tenant, t.north, json!({"name": "a root target's"})).await
    })
    .await;
    hear(&mut node, async || note("a tenant collection's").await).await;
    let mut admin = h.tdb.admin().await;
    let gadgets: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
        .bind(tenant.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    // A list view is config too: its write recomputes the tenant's sockets, which may answer
    // its event with the recompute's `resync`. Either way no probe runs.
    let body = json!({"data": {"type": "list-views",
        "attributes": {"name": "shared", "displayName": "Shared", "columns": ["name"]},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": gadgets}}}}});
    let path = format!("/{}/api/list-views", tenant.slug);
    let (status, body) = h
        .call(&h.running, Method::POST, &path, tenant, tenant.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let view = json!(body["data"]["id"].as_str().unwrap());
    loop {
        let message = next(&mut node).await;
        if message["type"] == "resync" || message["recordId"] == view {
            break;
        }
    }
    assert_eq!(probes(&traced).len(), before, "no probe");
}

/// Kn-dev spec p9/05 R19, R21 (d): the team moved from North to South with the
/// `kn.inval.org-node` recompute held back: the next team event is decided on the moved
/// closure and not delivered at North.
#[sqlx::test(migrations = false)]
async fn node_move_before_the_recompute_is_not_delivered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let mut ws = node_socket(&h, tenant, member, t.north, assignment).await;
    subscribed(&mut ws, "gadgets").await;
    settle(&h, tenant, &mut ws, t.north).await;
    let before = create_at(&h, tenant, t.team, json!({"name": "before the move"})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), before));
    move_leaf(&h, tenant, t.team, t.north, t.south).await;
    create_at(&h, tenant, t.team, json!({"name": "after the move"})).await;
    let marker = create_at(&h, tenant, t.north, json!({"name": "marker"})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), marker));
}

/// Kn-dev spec p9/05 R20: a slim event is re-read at the subscriber's binding: the node socket
/// hears North's subtree only, the same user's root socket every node.
#[sqlx::test(migrations = false)]
async fn slim_event_rereads_at_the_subscribers_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("events.max-payload-bytes", "2000")]).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let mut node = node_socket(&h, tenant, member, t.north, assignment).await;
    subscribed(&mut node, "gadgets").await;
    let mut root = h.socket(&h.running, tenant, member).await;
    subscribed(&mut root, "gadgets").await;
    settle(&h, tenant, &mut node, t.north).await;
    settle(&h, tenant, &mut root, tenant.uuid()).await;
    let south = create_at(&h, tenant, t.south, json!({"name": "slim south", "note": long_note()})).await;
    let team = create_at(&h, tenant, t.team, json!({"name": "slim team", "note": long_note()})).await;
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), south));
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), team.clone()));
    assert_eq!(change(&mut node).await, ("CREATED".to_owned(), team));
}

/// Kn-dev spec p9/05 R20: the re-read computes reach in its own transaction: after the team
/// moves out of North (no recompute), a slim team event is not delivered at North.
#[sqlx::test(migrations = false)]
async fn reread_reads_reach_afresh(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("events.max-payload-bytes", "2000")]).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let mut ws = node_socket(&h, tenant, member, t.north, assignment).await;
    subscribed(&mut ws, "gadgets").await;
    settle(&h, tenant, &mut ws, t.north).await;
    let before = create_at(&h, tenant, t.team, json!({"name": "slim before", "note": long_note()})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), before));
    move_leaf(&h, tenant, t.team, t.north, t.south).await;
    create_at(&h, tenant, t.team, json!({"name": "slim after", "note": long_note()})).await;
    let marker = create_at(&h, tenant, t.north, json!({"name": "slim marker", "note": long_note()})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), marker));
}

/// Kn-dev spec p9/05 R19: a failed probe (the delivery reads' pool closed) delivers nothing to
/// a binding below the root, while the same hub's root socket, which needs no probe, hears the
/// event.
#[sqlx::test(migrations = false)]
async fn probe_failure_delivers_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let reads = h.tdb.db();
    let hub = Narrowed::start_with(&h, None, reads.clone()).await;
    let mut node = hub.node_socket(tenant, member, t.north, assignment).await;
    let mut root = hub.socket(tenant, member).await;
    settle(&h, tenant, &mut node, t.north).await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}
    reads.close().await;
    let id = create_at(&h, tenant, t.north, json!({"name": "unprobed"})).await;
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), id));
    quiet(&mut node).await;
    hub.stop().await;
}

/// Tenant transactions that wait at most this long for a connection; platform ones as
/// configured.
struct Acquire(Duration);

impl kn_db::TxTimeouts for Acquire {
    fn tenant(&self, scope: &TenantScope) -> kn_db::Timeouts {
        kn_db::Timeouts {
            acquire: self.0,
            ..kn_db::DbOptions::default().tenant(scope)
        }
    }

    fn platform(&self, label: &'static str) -> kn_db::Timeouts {
        kn_db::DbOptions::default().platform(label)
    }
}

/// Kn-dev spec p9/05 R19 (rule 8): a probe past its transaction's timeout (the delivery reads'
/// one connection held, so its `begin` waits out the acquire timeout) delivers nothing to a
/// binding below the root, while the root socket hears the event; once the connection is back,
/// delivery goes on.
#[sqlx::test(migrations = false)]
async fn probe_timeout_delivers_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let mut database = h.tdb.database();
    database.pool_max = 1;
    let reads = h
        .tdb
        .db_for(&database)
        .with_timeouts(Arc::new(Acquire(Duration::from_millis(300))));
    let hub = Narrowed::start_with(&h, None, reads.clone()).await;
    let mut node = hub.node_socket(tenant, member, t.north, assignment).await;
    let mut root = hub.socket(tenant, member).await;
    settle(&h, tenant, &mut node, t.north).await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}
    let held = reads
        .begin_platform("test: the delivery reads' one connection")
        .await
        .unwrap();
    let id = create_at(&h, tenant, t.north, json!({"name": "unprobed"})).await;
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), id));
    quiet(&mut node).await;
    held.rollback().await.unwrap();
    let marker = create_at(&h, tenant, t.north, json!({"name": "marker"})).await;
    assert_eq!(change(&mut node).await, ("CREATED".to_owned(), marker));
    hub.stop().await;
}

/// Kn-dev spec p9/05 R21 (c): the assignment's profile changes to one that reads no gadgets:
/// the node socket's subscription is re-scoped (`FORBIDDEN`), the root socket's stays.
#[sqlx::test(migrations = false)]
async fn profile_change_rescopes_a_node_socket(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    // Creating this profile and its API_ACCESS grant is setup, not the profile change
    // we're measuring. Settle both subscriptions only after these config writes.
    let (_, bare) = h.bare_profile(tenant).await;
    let bare = crate::testing::parse_any(&bare).unwrap();
    let mut node = node_socket(&h, tenant, member, t.north, assignment).await;
    subscribed(&mut node, "gadgets").await;
    // Settle North before the root subscribes: each warm-up write at North would otherwise
    // also enter the root's queue. A setup resync followed by those earlier records must not
    // be mistaken for the profile change's resync and fresh marker below.
    settle(&h, tenant, &mut node, t.north).await;
    let mut root = h.socket(&h.running, tenant, member).await;
    subscribed(&mut root, "gadgets").await;
    let mut root_warm = Vec::new();
    hear(&mut root, async || {
        let id = create_at(&h, tenant, tenant.uuid(), json!({"name": "root warm-up"})).await;
        root_warm.push(id.clone());
        id
    })
    .await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}
    // North must never hear any root-only warm-up, including a late delivery. Setup's
    // resync/control frames may still be in flight before the actual profile change.
    let assert_no_root_warm = |message: &Value| {
        assert!(
            !root_warm
                .iter()
                .any(|id| message["recordId"].as_str() == Some(id.as_str())),
            "root warm-up reached the North socket: {message}"
        );
    };
    while let Some(message) = next_within(&mut node, Duration::from_millis(300)).await {
        assert_no_root_warm(&message);
        assert!(
            matches!(
                message["type"].as_str(),
                Some("record.changed" | "resync" | "manifest.changed")
            ),
            "{message}"
        );
    }
    h.write(
        tenant,
        &PLATFORM,
        core_org_tree::assignments::ASSIGNMENTS,
        Some(assignment),
        json!({"profile": bare}),
    )
    .await;
    loop {
        let message = next(&mut node).await;
        if message["type"] == "record.changed" || message["type"] == "resync" {
            assert_no_root_warm(&message);
            continue;
        }
        assert_eq!(message["type"], "error", "{message}");
        assert_eq!(message["code"], "FORBIDDEN", "{message}");
        assert_eq!(message["collection"], "gadgets", "{message}");
        break;
    }
    let id = h.create(tenant, json!({"name": "the root socket stays"})).await;
    loop {
        let message = next(&mut root).await;
        if message["type"] == "resync" {
            let again = h.create(tenant, json!({"name": "after the recompute"})).await;
            // The first create's event may still arrive after the resync: it is delivered, not
            // refused, so skip it.
            let mut delivered = change(&mut root).await;
            if delivered.1 == id {
                delivered = change(&mut root).await;
            }
            assert_eq!(delivered, ("CREATED".to_owned(), again));
            break;
        }
        assert_eq!(message["type"], "record.changed", "{message}");
        if message["recordId"] == json!(id) {
            break;
        }
    }
}

/// Kn-dev spec p9/05 R21 (f): `gadgets`' `treeReads` turns `down-and-up`: its `ConfigChanged`
/// suspends and re-scopes the node socket, which then hears a record at the root, its
/// ancestor, without closing.
#[sqlx::test(migrations = false)]
async fn tree_settings_change_suspends_then_rescopes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let mut ws = node_socket(&h, tenant, member, t.north, assignment).await;
    subscribed(&mut ws, "gadgets").await;
    settle(&h, tenant, &mut ws, t.north).await;
    create_at(&h, tenant, tenant.uuid(), json!({"name": "above, unheard"})).await;
    let marker = create_at(&h, tenant, t.north, json!({"name": "marker"})).await;
    assert_eq!(change(&mut ws).await, ("CREATED".to_owned(), marker));

    let mut admin = h.tdb.admin().await;
    let gadgets: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
        .bind(tenant.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    h.write(
        tenant,
        &admin_of(tenant),
        COLLECTIONS,
        Some(gadgets),
        json!({"treeReads": "down-and-up"}),
    )
    .await;
    // The change reaches the hub on its own stream: a record written before the hub re-scoped
    // is decided on the old settings, so the root's records repeat until one is heard.
    for n in 0.. {
        assert!(n < 10, "a record at the root was never heard");
        let above = create_at(&h, tenant, tenant.uuid(), json!({"name": format!("above {n}")})).await;
        let mut heard = false;
        while let Some(message) = next_within(&mut ws, Duration::from_millis(1000)).await {
            if message["type"] == "record.changed" && message["recordId"] == json!(above) {
                heard = true;
                break;
            }
        }
        if heard {
            break;
        }
    }
}

/// Kn-dev spec p9/05 §6 Timing (R19's budget, R19 → Batching): the probe on spike 00's shape,
/// 1,000 targets on 100 nodes (their 100 distinct nodes), events offered at 1,000 a second for
/// 60 s, each an update whose two images name two nodes. They are probed as a replica's
/// delivery probes them: one after another, the events offered while a probe ran joining the
/// next one's batch (up to `realtime.delivery.max-batch-events`' default), each batch one
/// statement in its own root-bound read transaction (`realtime-reach`). It reports the
/// statement's time, its cost per event (a batch's time over its events), the wait from an
/// event's offer to its probe's answer, the batches' sizes and the lag at the end. A wait p99
/// above 50 ms or a lag of a second or more fails it, a finding for Craig. The statement's own
/// p99 is reported, not gated: a slower probe only makes the next batch larger.
#[ignore = "timing: 60 s, run by the nightly job"]
#[sqlx::test(migrations = false)]
async fn probe_timing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let actor = admin_of(tenant);
    for (name, parent) in [("region", "root"), ("team", "region")] {
        h.write(
            tenant,
            &actor,
            core_org_tree::TYPES,
            None,
            json!({"name": name, "displayName": name, "allowedParents": [parent]}),
        )
        .await;
    }
    let mut nodes = Vec::with_capacity(100);
    for r in 0..10 {
        let region = id_of(
            &h.write(
                tenant,
                &actor,
                core_org_tree::NODES,
                None,
                json!({"name": format!("region {r}"), "nodeType": "region", "parent": tenant.uuid().to_string()}),
            )
            .await,
        );
        nodes.push(region);
        for n in 0..9 {
            nodes.push(id_of(
                &h.write(
                    tenant,
                    &actor,
                    core_org_tree::NODES,
                    None,
                    json!({"name": format!("team {r}.{n}"), "nodeType": "team", "parent": region.to_string()}),
                )
                .await,
            ));
        }
    }
    let scope = h.scope(tenant).await;
    let max = core_realtime::settings::MAX_BATCH_EVENTS_DEFAULT;
    const EVENTS: usize = 60_000;
    let started = tokio::time::Instant::now();
    let offered = |i: usize| started + Duration::from_millis(u64::try_from(i).unwrap());
    let mut cost = Vec::with_capacity(EVENTS);
    let mut waits = Vec::with_capacity(EVENTS);
    let mut sizes = Vec::new();
    let mut statements = Vec::new();
    let mut next = 0;
    while next < EVENTS {
        tokio::time::sleep_until(offered(next)).await;
        let now = tokio::time::Instant::now();
        let mut end = next + 1;
        while end < EVENTS && end - next < max && offered(end) <= now {
            end += 1;
        }
        // Each event an update's two images, at two nodes: the batch's union.
        let mut events: Vec<Uuid> = (next..end)
            .flat_map(|at| [nodes[at % 100], nodes[(at * 7 + 3) % 100]])
            .collect();
        events.sort_unstable();
        events.dedup();
        let begun = tokio::time::Instant::now();
        let mut tx =
            h.db.begin_tenant_read(&scope, kn_db::NodeBinding::root("realtime-reach"))
                .await
                .unwrap();
        core_org_tree::reach_pairs(&mut tx, &nodes, &events).await.unwrap();
        tx.commit().await.unwrap();
        let answered = tokio::time::Instant::now();
        let size = end - next;
        statements.push(answered - begun);
        let per_event = (answered - begun) / u32::try_from(size).unwrap();
        for at in next..end {
            cost.push(per_event);
            waits.push(answered - offered(at));
        }
        sizes.push(size);
        next = end;
    }
    let lag = started.elapsed().saturating_sub(Duration::from_secs(60));
    cost.sort_unstable();
    waits.sort_unstable();
    sizes.sort_unstable();
    statements.sort_unstable();
    let p99 = |values: &[Duration]| values[values.len() * 99 / 100];
    let (cost_p99, wait_p99) = (p99(&cost), p99(&waits));
    eprintln!(
        "probe_timing: {} probes for {EVENTS} events (batch median {}, p99 {}, max {}); statement p99 {:?}; cost per event p99 {cost_p99:?}, median {:?}; wait p99 {wait_p99:?}, median {:?}; lag at the end {lag:?}",
        sizes.len(),
        sizes[sizes.len() / 2],
        sizes[sizes.len() * 99 / 100],
        sizes[sizes.len() - 1],
        p99(&statements),
        cost[cost.len() / 2],
        waits[waits.len() / 2],
    );
    assert!(
        wait_p99 <= Duration::from_millis(50),
        "wait p99 {wait_p99:?} above 50 ms"
    );
    assert!(lag < Duration::from_secs(1), "one replica fell behind by {lag:?}");
}

// --- Kn-dev spec p9/05 R19 → Batching ---

/// A hub whose delivery reads have one connection and wait at most `acquire` for it: holding
/// that connection stalls the hub's next probe, so the events written meanwhile queue up behind
/// it and form one batch.
async fn stalling_hub(h: &Harness, acquire: Duration) -> (Narrowed, Db) {
    let mut database = h.tdb.database();
    database.pool_max = 1;
    let reads = h.tdb.db_for(&database).with_timeouts(Arc::new(Acquire(acquire)));
    (Narrowed::start_with(h, None, reads.clone()).await, reads)
}

/// The number of events each probe since `before` answered (`kn.realtime.events`).
fn batch_sizes(traced: &Traced, before: usize) -> Vec<String> {
    probes(traced)[before..]
        .iter()
        .map(|span| {
            span.attributes
                .iter()
                .find(|kv| kv.key.as_str() == "kn.realtime.events")
                .map(|kv| kv.value.to_string())
                .unwrap_or_default()
        })
        .collect()
}

/// Long enough for the events written before it to reach the hub's consumer.
const QUEUED: Duration = Duration::from_millis(1000);

/// Moves the record `id` to `node` (kn-dev spec p9/03 R26): an `UPDATED` whose two images name
/// two nodes.
async fn move_record(h: &Harness, tenant: &T, id: &str, node: Uuid) {
    let path = format!("/{}/api/gadgets/{id}", tenant.slug);
    let body = json!({"data": {"type": "gadgets", "id": id,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node.to_string()}}}}});
    let (status, body) = h
        .call(&h.running, Method::PATCH, &path, tenant, tenant.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Kn-dev spec p9/05 R19 → Batching, R21 (d): the team moves from North to South between two
/// events of one batch (the recompute held back). The batch's one probe reads the closure after
/// both arrived, so both are decided on the moved closure: neither is delivered at North, and
/// the batch's North event is.
#[sqlx::test(migrations = false)]
async fn a_node_move_partway_through_a_batch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let (hub, reads) = stalling_hub(&h, Duration::from_secs(20)).await;
    let mut node = hub.node_socket(tenant, member, t.north, assignment).await;
    let mut root = hub.socket(tenant, member).await;
    settle(&h, tenant, &mut node, t.north).await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}

    let before = probes(&traced).len();
    let held = reads.begin_platform("test: stall the hub's probe").await.unwrap();
    let stall = create_at(&h, tenant, t.north, json!({"name": "stall"})).await;
    tokio::time::sleep(QUEUED).await;
    let before_move = create_at(&h, tenant, t.team, json!({"name": "before the move"})).await;
    move_leaf(&h, tenant, t.team, t.north, t.south).await;
    let after_move = create_at(&h, tenant, t.team, json!({"name": "after the move"})).await;
    let marker = create_at(&h, tenant, t.north, json!({"name": "marker"})).await;
    tokio::time::sleep(QUEUED).await;
    held.rollback().await.unwrap();

    assert_eq!(change(&mut node).await, ("CREATED".to_owned(), stall.clone()));
    assert_eq!(change(&mut node).await, ("CREATED".to_owned(), marker.clone()));
    for id in [stall, before_move, after_move, marker] {
        assert_eq!(change(&mut root).await, ("CREATED".to_owned(), id));
    }
    assert_eq!(
        batch_sizes(&traced, before),
        ["1", "3"],
        "the stall, then one batch of three"
    );
    quiet(&mut node).await;
    hub.stop().await;
}

/// Kn-dev spec p9/05 R19 → Batching: one batch holds two gadget events at a node (probed) and
/// a `tenant` collection's note (no reach): its one probe answers the two, the note and the root
/// socket's events need none, and each socket hears its events in order.
#[sqlx::test(migrations = false)]
async fn a_mixed_batch_probes_only_its_probed_events(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let body = json!({"data": {"type": "collection-definitions", "attributes": {
        "idPrefix": crate::testing::test_prefix("notes"), "name": "notes", "displayName": "Notes", "displayField": "name", "treeScope": "tenant",
        "fields": [{"name": "name", "type": "STRING", "required": true}]}}});
    let path = format!("/{}/api/collection-definitions", tenant.slug);
    let (status, body) = h
        .call(&h.running, Method::POST, &path, tenant, tenant.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.served(&h.running, tenant, "notes").await;
    let member = h.user(tenant, "member@acme.example.test", "System Administrator").await;
    let t = tree(&h, tenant).await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let (hub, reads) = stalling_hub(&h, Duration::from_secs(20)).await;
    let mut node = hub.node_socket(tenant, member, t.north, assignment).await;
    subscribed(&mut node, "notes").await;
    let mut root = hub.socket(tenant, member).await;
    settle(&h, tenant, &mut node, t.north).await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}
    let note = async |name: &str| {
        let path = format!("/{}/api/notes", tenant.slug);
        let body = json!({"data": {"type": "notes", "attributes": {"name": name}}});
        let (status, body) = h
            .call(&h.running, Method::POST, &path, tenant, tenant.admin, Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    };

    let before = probes(&traced).len();
    let held = reads.begin_platform("test: stall the hub's probe").await.unwrap();
    let stall = create_at(&h, tenant, t.north, json!({"name": "stall"})).await;
    tokio::time::sleep(QUEUED).await;
    let team = create_at(&h, tenant, t.team, json!({"name": "in reach"})).await;
    let noted = note("a tenant collection's").await;
    let south = create_at(&h, tenant, t.south, json!({"name": "out of reach"})).await;
    tokio::time::sleep(QUEUED).await;
    held.rollback().await.unwrap();

    for id in [stall.clone(), team.clone(), noted] {
        assert_eq!(change(&mut node).await, ("CREATED".to_owned(), id));
    }
    for id in [stall, team, south] {
        assert_eq!(change(&mut root).await, ("CREATED".to_owned(), id));
    }
    assert_eq!(
        batch_sizes(&traced, before),
        ["1", "2"],
        "the stall, then one probe for the batch's two gadget events"
    );
    quiet(&mut node).await;
    hub.stop().await;
}

/// Kn-dev spec p9/05 R19 → Batching (rule 8): a batch of two whose probe times out (the
/// delivery reads' one connection held) delivers neither below the root, while the root socket
/// hears both; the batch after it, once the connection is back, is delivered.
#[sqlx::test(migrations = false)]
async fn a_failed_probe_fails_only_its_batch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let (hub, reads) = stalling_hub(&h, Duration::from_millis(1500)).await;
    let mut node = hub.node_socket(tenant, member, t.north, assignment).await;
    let mut root = hub.socket(tenant, member).await;
    settle(&h, tenant, &mut node, t.north).await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}

    let before = probes(&traced).len();
    let held = reads.begin_platform("test: time the hub's probes out").await.unwrap();
    let stall = create_at(&h, tenant, t.north, json!({"name": "stall"})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let first = create_at(&h, tenant, t.north, json!({"name": "first"})).await;
    let second = create_at(&h, tenant, t.team, json!({"name": "second"})).await;
    for id in [stall, first, second] {
        assert_eq!(change(&mut root).await, ("CREATED".to_owned(), id));
    }
    held.rollback().await.unwrap();
    let marker = create_at(&h, tenant, t.north, json!({"name": "marker"})).await;
    assert_eq!(change(&mut node).await, ("CREATED".to_owned(), marker.clone()));
    assert_eq!(change(&mut root).await, ("CREATED".to_owned(), marker));
    assert_eq!(batch_sizes(&traced, before), ["1", "2", "1"]);
    quiet(&mut node).await;
    hub.stop().await;
}

/// Kn-dev spec p9/05 R19 → Batching, R21 (e): within one batch a South record moves into the
/// team, changes there, and moves back out. Each socket hears its events in commit order; the
/// node socket hears the three `UPDATED`s (previous ∨ data), not the South create or the
/// update after the record left.
#[sqlx::test(migrations = false)]
async fn a_batch_keeps_each_sockets_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let tenant = &h.a;
    let t = tree(&h, tenant).await;
    let member = h.reader_user(tenant, "member@acme.example.test").await;
    let assignment = assign(&h, tenant, member, t.north).await;
    let (hub, reads) = stalling_hub(&h, Duration::from_secs(20)).await;
    let mut node = hub.node_socket(tenant, member, t.north, assignment).await;
    let mut root = hub.socket(tenant, member).await;
    settle(&h, tenant, &mut node, t.north).await;
    while next_within(&mut root, Duration::from_millis(300)).await.is_some() {}

    let before = probes(&traced).len();
    let held = reads.begin_platform("test: stall the hub's probe").await.unwrap();
    let stall = create_at(&h, tenant, t.north, json!({"name": "stall"})).await;
    tokio::time::sleep(QUEUED).await;
    let id = create_at(&h, tenant, t.south, json!({"name": "travels"})).await;
    move_record(&h, tenant, &id, t.team).await;
    h.update(tenant, &id, json!({"name": "in the team"})).await;
    move_record(&h, tenant, &id, t.south).await;
    h.update(tenant, &id, json!({"name": "back in the south"})).await;
    let marker = create_at(&h, tenant, t.north, json!({"name": "marker"})).await;
    tokio::time::sleep(QUEUED).await;
    held.rollback().await.unwrap();

    let created = |id: &str| ("CREATED".to_owned(), id.to_owned());
    let updated = || ("UPDATED".to_owned(), id.clone());
    assert_eq!(change(&mut node).await, created(&stall));
    for _ in 0..3 {
        assert_eq!(change(&mut node).await, updated());
    }
    assert_eq!(change(&mut node).await, created(&marker));
    assert_eq!(change(&mut root).await, created(&stall));
    assert_eq!(change(&mut root).await, created(&id));
    for _ in 0..4 {
        assert_eq!(change(&mut root).await, updated());
    }
    assert_eq!(change(&mut root).await, created(&marker));
    assert_eq!(
        batch_sizes(&traced, before),
        ["1", "6"],
        "the stall, then one batch of six"
    );
    quiet(&mut node).await;
    hub.stop().await;
}
