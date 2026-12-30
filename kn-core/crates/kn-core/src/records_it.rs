//! Integration tests of slice p1/08 (spec p1/08 §6) on a migrated database: the record routes
//! of `core-api` over the record engine of `core-query`, behind a test [`Gate`] (core-authz's
//! gate is a security path, rule 10, with its own tests). The spec names some of them
//! `core_query::it::…` and `core_api::records::tests::…`; they live here because only the core
//! service has the migrations and the hooks wired together.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_api::{ApiError, Gate, Operation, RecordsState};
use core_events::ConfigDispatcher;
use core_metadata::define;
use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_outbox::Emitter;
use core_query::grammar::query_field;
use core_query::{Condition, Engine, Fresh, Operator, ReadScope, Typed};
use core_settings::TenantScopes;
use core_settings::api::RequestHead;
use core_storage::UserCollections;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use futures::future::BoxFuture;
use kn_db::testing::TestDatabase;
use kn_db::{Db, DbOptions, TenantId, TenantScope, TenantTx};
use kn_outbox::{OutboxReceipt, PendingReceipt};
use kn_service::{BodyLimit, Exit, PayloadTooLarge, Process, Routes, Service, SignalSender, Signals, Timings};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::collections::Scopes;
use crate::tenancy::CoreSegments;
use crate::testing::migrated;

mod erasure;
mod flow_runs;
mod form_documents;
mod golden;
mod hierarchy;
mod history_it;
mod include;
mod jobs;
mod list;
mod metrics;
mod money;
mod protection;
mod retention;
mod rich_text_migration;

// Kn-dev spec p9/03.
mod calendars;
mod cascade;
mod hooks;
mod org_node;
// Kn-dev spec p9/06.
mod freeze;
mod outbox_it;
mod placement;
mod reach;
// Kn-dev spec p9/05.
mod aggregate;
mod analytics;
mod range_keys;
mod tree;
mod tree_scope;
mod unique;
// Kn-dev spec p9/11.
mod node_quotas;
// Kn-dev spec p10/02.
mod atomic;
mod ledger;
mod number_series;
// Kn-dev spec p11/01.
mod reports;

const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
const SLUG: &str = "tenant-a";
const ADMIN_EMAIL: &str = "admin@tenant-a.example.com";
const JSON_API: &str = "application/vnd.api+json";

/// A platform setting value, written before the settings load.
fn platform_setting(key: &str, value: &str) -> String {
    format!(
        "DELETE FROM setting_platform_value WHERE key = '{key}'; \
         INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES (gen_random_uuid(), 'platform', '{key}', '{value}', now())"
    )
}

pub(crate) use crate::testing::{bare, test_prefix};

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        other => panic!("not an object: {other}"),
    }
}

fn id_of(record: &Record) -> Uuid {
    crate::testing::parse_any(record["id"].as_str().unwrap()).unwrap()
}

fn code(body: &Value) -> &str {
    body["errors"][0]["code"].as_str().unwrap_or_default()
}

fn detail(body: &Value) -> &str {
    body["errors"][0]["detail"].as_str().unwrap_or_default()
}

fn document(attributes: Value) -> Value {
    json!({"data": {"attributes": attributes}})
}

/// A document whose `links` are references: `(field, target type, id)`, `None` to clear one
/// (spec p2/40 D6: a reference is written only as a relationship).
fn linked(attributes: Value, links: &[(&str, &str, Option<&str>)]) -> Value {
    let relationships: serde_json::Map<String, Value> = links
        .iter()
        .map(|(field, kind, id)| {
            let data = id.map_or(Value::Null, |id| json!({"type": kind, "id": id}));
            ((*field).to_owned(), json!({"data": data}))
        })
        .collect();
    json!({"data": {"attributes": attributes, "relationships": relationships}})
}

/// The id a record's relationship `field` names, or `Null`.
fn related<'a>(record: &'a Value, field: &str) -> &'a Value {
    &record["relationships"][field]["data"]["id"]
}

/// `body` with the resource object's `type` and, on `PATCH`, `id` taken from `rest`
/// (`<collection>[/<id>]`) when the body leaves them out, as a client fills them (spec p2/40
/// R10, R11). A body that is not a document is sent as given.
fn identified(method: &Method, rest: &str, body: &str) -> String {
    let path = rest.split('?').next().unwrap_or_default();
    let Ok(Value::Object(mut document)) = serde_json::from_str::<Value>(body) else {
        return body.to_owned();
    };
    if path.split('/').any(|s| s.starts_with('_')) {
        // `_revert` and the like name their own resource type.
        return body.to_owned();
    }
    let mut segments = path.split('/');
    let kind = segments.next().unwrap_or_default();
    let id = segments.next();
    if let Some(Value::Object(data)) = document.get_mut("data") {
        data.entry("type").or_insert_with(|| json!(kind));
        if *method == Method::PATCH
            && let Some(id) = id
        {
            data.entry("id").or_insert_with(|| json!(id));
        }
    }
    Value::Object(document).to_string()
}

/// The test gate's switches, and the steps it saw in order.
#[derive(Default)]
struct Rules {
    /// Collections whose access stage refuses every operation.
    deny: BTreeSet<String>,
    /// Write-only callers are admitted to mutations but refused read projection.
    deny_read: BTreeSet<String>,
    /// How long the access stage takes.
    delay: Option<Duration>,
    /// How long the access stage takes for one collection (before [`Self::delay`]).
    delay_on: BTreeMap<String, Duration>,
    /// Collections whose reads an access hook narrows to `size >= n` (spec p2/02: the read
    /// scope narrows every read path).
    narrow: BTreeMap<String, i64>,
    /// Test-only access-stage field restrictions, exercised on actual primary/includes.
    fields: BTreeMap<String, BTreeSet<String>>,
    /// Test-only denied setup/system permissions.
    permissions: BTreeSet<String>,
    /// The authorization snapshot is closed: the gate has no evidence to give yet.
    converging: bool,
    /// `caller` and `access <collection> <action>`, in call order.
    steps: Vec<String>,
    /// The node the requests bind (kn-dev spec p9/03 R2); the root when `None`.
    node: Option<Uuid>,
    /// The reach's array bound K (kn-dev spec p9/03 C6); the setting's default when `None`.
    reach_max: Option<u64>,
}

/// A gate that resolves the slug from a fixed list, admits one user, and refuses what
/// [`Rules`] says.
struct TestGate {
    tenants: Vec<(&'static str, TenantScope)>,
    user: Uuid,
    rules: Arc<Mutex<Rules>>,
}

impl Gate for TestGate {
    type Identity = TenantScope;
    type Caller = (TenantId, Uuid);

    fn admissions(
        &self,
        _caller: &Self::Caller,
        _collection: &Collection,
        _operation: Operation,
    ) -> Result<core_metadata::Admissions, ApiError> {
        Ok(core_metadata::Admissions::testing_open())
    }

    fn identify<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<TenantScope, ApiError>> {
        Box::pin(async move {
            let slug = head
                .uri
                .path()
                .trim_start_matches('/')
                .split('/')
                .next()
                .unwrap_or_default();
            self.tenants
                .iter()
                .find(|(known, _)| *known == slug)
                .map(|(_, scope)| scope.clone())
                .ok_or_else(|| ApiError::tenant_not_found(slug))
        })
    }

    fn scope(&self, identity: &TenantScope) -> TenantScope {
        identity.clone()
    }

    fn binding(&self, _identity: &TenantScope) -> kn_db::NodeBinding {
        match self.rules.lock().unwrap().node {
            Some(node) => kn_db::NodeBinding::node(node),
            None => kn_db::NodeBinding::root("test"),
        }
    }

    fn at_root(&self, identity: &TenantScope) -> bool {
        self.rules
            .lock()
            .unwrap()
            .node
            .is_none_or(|node| node == identity.id().as_uuid())
    }

    fn caller<'a>(
        &'a self,
        identity: &'a TenantScope,
        _tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<(TenantId, Uuid), ApiError>> {
        Box::pin(async move {
            self.rules.lock().unwrap().steps.push("caller".to_owned());
            Ok((identity.id(), self.user))
        })
    }

    fn access<'a>(
        &'a self,
        _caller: &'a (TenantId, Uuid),
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        operation: Operation,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>> {
        Box::pin(async move {
            let (denied, delay, narrow) = {
                let mut rules = self.rules.lock().unwrap();
                rules
                    .steps
                    .push(format!("access {} {}", collection.name(), operation.action()));
                (
                    rules.deny.contains(collection.name())
                        || (operation == Operation::Read && rules.deny_read.contains(collection.name())),
                    rules.delay_on.get(collection.name()).copied().or(rules.delay),
                    rules.narrow.get(collection.name()).copied(),
                )
            };
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            if denied {
                return Err(ApiError::forbidden(operation.action(), collection.name()));
            }
            let mut scope = match narrow {
                Some(min) => ReadScope::testing_rows(vec![Condition::Compare {
                    field: query_field(collection, "size").unwrap(),
                    op: Operator::Gte,
                    value: Typed::Integer(min),
                }]),
                None => ReadScope::testing_all(),
            };
            if let Some(fields) = self.rules.lock().unwrap().fields.get(collection.name()) {
                scope = scope.testing_fields(&fields.iter().map(String::as_str).collect::<Vec<_>>());
            }
            // Kn-dev spec p9/03 R20: the reach, as core-authz's gate adds it.
            let max = self
                .rules
                .lock()
                .unwrap()
                .reach_max
                .unwrap_or(core_org_tree::REACH_ARRAY_MAX_DEFAULT);
            core_authz::read_scope::with_reach(tx, collection, scope, max).await
        })
    }

    fn holds(&self, _caller: &(TenantId, Uuid), permission: &str) -> bool {
        !self.rules.lock().unwrap().permissions.contains(permission)
    }

    fn subject(&self, _identity: &TenantScope) -> Option<Uuid> {
        Some(self.user)
    }

    fn credential(&self, _identity: &TenantScope) -> Option<kn_service::assertion::Credential> {
        None
    }

    fn authorization_converging(&self, _caller: &(TenantId, Uuid)) -> bool {
        self.rules.lock().unwrap().converging
    }

    fn actor(&self, caller: &(TenantId, Uuid)) -> Option<Actor> {
        Some(Actor::User {
            tenant_id: caller.0,
            user_id: caller.1,
            via: None,
            credential: Default::default(),
        })
    }
}

/// The record routes alone, as a process on a loopback port.
struct Server {
    addr: std::net::SocketAddr,
    stop: SignalSender,
    task: JoinHandle<Exit>,
}

impl Server {
    async fn start(state: RecordsState<TestGate>, settings: kn_settings::Settings, limit: BodyLimit) -> Self {
        let method_settings = settings.clone();
        let too_large_settings = settings.clone();
        // Kn-dev spec p8/09: the metric routes over the same gate, ahead of the record routes.
        let routes = crate::metric_definitions::add::<RecordsState<TestGate>, TestGate>(Routes::new());
        // Kn-dev spec p11/01: the report routes.
        let routes = crate::reports::add::<RecordsState<TestGate>, TestGate>(routes, Default::default());
        // Kn-dev spec p9/11 R23–R25: a node's usage, over the same gate.
        let routes = crate::node_usage::api::add::<RecordsState<TestGate>, TestGate>(routes);
        let routes = crate::defined_fields::add::<RecordsState<TestGate>, TestGate>(routes);
        let routes = core_api::routes::add::<RecordsState<TestGate>, TestGate>(routes)
            .method_not_allowed_fallback(move |id: kn_service::RequestId, head: RequestHead| {
                core_api::routes::method_not_allowed(method_settings.clone(), id, head)
            })
            .with_state(state);
        // The body limit and its answer as `service()` wires them (spec p1/10 X13).
        let service = Service::new("records-test", routes)
            .fallback(move |id: kn_service::RequestId, head: RequestHead| {
                core_api::routes::not_found(settings.clone(), id, head)
            })
            .body_limit(limit)
            .payload_too_large(
                move |id: kn_service::RequestId, head: RequestHead, too_large: PayloadTooLarge| {
                    core_api::routes::payload_too_large(too_large_settings.clone(), id, head, too_large)
                },
            );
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
        tokio::time::timeout(Duration::from_secs(10), async {
            while !readiness.is_ready() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        Self { addr, stop, task }
    }
}

/// What [`Harness`] and [`provisioned`]'s template build on `db`: the tenant and settings
/// registries (settings loaded), the emitter, the pipeline with core's hooks and the provisioner.
struct Parts;

impl Parts {
    async fn on(db: &Db) -> (TenantRegistry, kn_settings::Settings, Emitter, Pipeline, Provisioner) {
        let tenants = TenantRegistry::new(db.clone());
        let settings = crate::settings::over(db, &tenants);
        settings.load().await.unwrap();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let emitter = crate::testing::emitter_on(db).await;
        let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(db)).unwrap();
        let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone())
            .with_field_keys(crate::testing::test_field_keys_on(db))
            .with_settings(settings.clone());
        let loader = Loader::new(registry, emitter.clone());
        let provisioner = Provisioner::new(
            pipeline.clone(),
            loader,
            settings.clone(),
            Arc::new(CoreSegments::new(None)),
        );
        (tenants, settings, emitter, pipeline, provisioner)
    }
}

/// A migrated database with [`SLUG`] provisioned: a copy of one template per Postgres server,
/// provisioned once (its outbox rows still pending, as after a provision here).
pub(crate) async fn provisioned(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let sets = [crate::schema::migrations()];
    let fingerprint =
        kn_db::testing::migrations_fingerprint(&sets, &crate::testing::template_extra("\nrecords_it one tenant"));
    TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| {
        crate::testing::migrate(tdb).await;
        provision_tenant(tdb).await;
    })
    .await
}

/// Provisions [`SLUG`] on `tdb`; its outbox rows stay pending.
async fn provision_tenant(tdb: &TestDatabase) {
    let db = tdb.db();
    let (_, _, emitter, _, provisioner) = Parts::on(&db).await;
    let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
    let new = NewTenant {
        slug: SLUG.to_owned(),
        name: "Tenant A".to_owned(),
        edition: None,
        admin_email: ADMIN_EMAIL.to_owned(),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    };
    let done = provisioner.provision(&mut tx, &PROVISIONING, None, new).await.unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
}

/// [`SLUG`]'s id in a copy of [`provisioned`] and its first admin's user id.
pub(crate) async fn provisioned_tenant(tdb: &TestDatabase) -> (TenantId, Uuid) {
    let mut admin = tdb.admin().await;
    let (id, user): (Uuid, Uuid) = sqlx::query_as(
        "SELECT t.id, u.id FROM tenant t JOIN platform_user u ON u.tenant_id = t.id \
         WHERE t.slug = $1 AND u.email = $2",
    )
    .bind(SLUG)
    .bind(ADMIN_EMAIL)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    (TenantId::from_uuid(id).unwrap(), user)
}

/// One tenant on a migrated database, core's hooks, and the record routes serving it.
struct Harness {
    tdb: TestDatabase,
    db: Db,
    pipeline: Pipeline,
    emitter: Emitter,
    dispatcher: ConfigDispatcher,
    engine: Engine,
    scope: TenantScope,
    admin: Uuid,
    rules: Arc<Mutex<Rules>>,
    server: Server,
    http: reqwest::Client,
    provisioner: Provisioner,
    tenants: TenantRegistry,
    settings: kn_settings::Settings,
}

impl Harness {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, &[]).await
    }

    /// With platform settings `(key, value)` written before the settings load, on a copy of
    /// [`provisioned`]'s template.
    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        let tdb = provisioned(pool, connect).await;
        for (key, value) in settings {
            tdb.run_as_platform(&platform_setting(key, value)).await;
        }
        Self::on(tdb).await
    }

    async fn on(tdb: TestDatabase) -> Self {
        Self::on_checked(tdb, core_metadata::GroupChecks::default(), false).await
    }

    /// With the ledger's balance check registered, as `service()` wires it (kn-dev spec p10/04 R9).
    async fn with_ledger(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::on_checked(
            provisioned(pool, connect).await,
            core_metadata::GroupChecks::default(),
            true,
        )
        .await
    }

    /// [`Harness::with_ledger`] with platform settings `(key, value)` written first.
    async fn with_ledger_settings(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        let tdb = provisioned(pool, connect).await;
        for (key, value) in settings {
            tdb.run_as_platform(&platform_setting(key, value)).await;
        }
        Self::on_checked(tdb, core_metadata::GroupChecks::default(), true).await
    }

    /// With the group checks `checks` registered (kn-dev spec p10/02 R22), on [`provisioned`]'s
    /// template.
    async fn with_checks(pool: PgPoolOptions, connect: PgConnectOptions, checks: core_metadata::GroupChecks) -> Self {
        Self::on_checked(provisioned(pool, connect).await, checks, false).await
    }

    async fn on_checked(tdb: TestDatabase, checks: core_metadata::GroupChecks, ledger: bool) -> Self {
        let db = tdb.db();
        let (tenants, settings, emitter, pipeline, provisioner) = Parts::on(&db).await;
        let checks = if ledger {
            core_metadata::GroupChecks::new(vec![Arc::new(core_metadata::LedgerGroupCheck::new(settings.clone()))])
        } else {
            checks
        };
        let pipeline = pipeline.with_group_checks(checks);
        let (tenant, admin) = provisioned_tenant(&tdb).await;
        let scope = tenants.scope(tenant).await.unwrap().unwrap();
        let users = UserCollections::new(db.clone(), Arc::new(Scopes(tenants.clone())));
        users.load().await.unwrap();
        let host =
            crate::host_data::HostRegistry::new(db.clone(), tenants.clone(), settings.clone(), pipeline.registry_arc());
        host.bind_users(users.clone());
        let pipeline = pipeline.with_host_source(Arc::new(host.clone()));
        let dispatcher = host.follow(crate::settings::dispatcher(&settings, &tenants, &users));
        let engine = Engine::new(pipeline.clone(), users)
            .with_cascade_authority(Arc::new(core_query::cascade::OpenCascadeAuthority));
        let rules = Arc::new(Mutex::new(Rules::default()));
        let gate = TestGate {
            tenants: vec![(SLUG, scope.clone())],
            user: admin,
            rules: rules.clone(),
        };
        let state = RecordsState::new(gate, engine.clone(), db.clone(), settings.clone(), dispatcher.clone());
        let limit = crate::settings::body_limit(&settings, &tenants);
        let server = Server::start(state, settings.clone(), limit).await;
        crate::testing::learn("usr", admin);
        crate::testing::learn("org", scope.id().as_uuid());
        Self {
            tdb,
            db,
            pipeline,
            emitter,
            dispatcher,
            engine,
            scope,
            admin,
            rules,
            server,
            http: reqwest::Client::new(),
            provisioner,
            tenants,
            settings,
        }
    }

    /// Another tenant, `slug`, provisioned as the first: its scope and its admin's user id. The
    /// record routes do not serve it.
    async fn other_tenant(&self, slug: &str) -> (TenantScope, Uuid) {
        let mut tx = self.db.begin_platform(PROVISION_TX).await.unwrap();
        let new = NewTenant {
            slug: slug.to_owned(),
            name: slug.to_owned(),
            edition: None,
            admin_email: format!("admin@{slug}.example.com"),
            admin_first_name: None,
            admin_last_name: None,
        };
        let done = self
            .provisioner
            .provision(&mut tx, &PROVISIONING, None, new)
            .await
            .unwrap();
        let tenant = TenantId::from_uuid(id_of(&done.tenant)).unwrap();
        self.emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
        (self.tenants.scope(tenant).await.unwrap().unwrap(), done.admin_user_id)
    }

    fn actor(&self) -> Actor {
        Actor::User {
            tenant_id: self.scope.id(),
            user_id: self.admin,
            via: None,
            credential: Default::default(),
        }
    }

    /// Commits `pending` with `tx`; with `echo`, applies the events on this process as the
    /// record routes do (the registries change only through the dispatcher, rule 3).
    async fn commit(&self, tx: TenantTx<'_>, pending: Vec<PendingReceipt>, echo: bool) {
        let receipts: Vec<OutboxReceipt> = self.emitter.outbox().commit(tx, pending).await.unwrap();
        if echo {
            for receipt in &receipts {
                self.dispatcher.echo(receipt).await.unwrap();
            }
        }
    }

    /// `_define` of collection `name` with `fields`, committed; `echo` as in [`Self::commit`].
    async fn define(&self, name: &str, display_field: Option<&str>, fields: Value, echo: bool) -> Uuid {
        let mut attributes =
            json!({"name": name, "idPrefix": test_prefix(name), "displayName": name, "fields": fields});
        if let Some(field) = display_field {
            attributes["displayField"] = json!(field);
        }
        self.define_as(attributes, echo).await
    }

    /// [`Self::define`] with the definition's `attributes` as they are.
    async fn define_as(&self, attributes: Value, echo: bool) -> Uuid {
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let body = json!({"data": {"type": define::RESOURCE_TYPE, "attributes": attributes}});
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let mut defined = define::define(&self.pipeline, &mut Tx::Tenant(&mut tx), &request, &body)
            .await
            .unwrap();
        let pending = std::mem::take(&mut defined.pending);
        self.commit(tx, pending, echo).await;
        let id = id_of(&defined.collection);
        crate::testing::learn("col", id);
        id
    }

    /// A system record of `kind` written through the pipeline, committed without the echo.
    async fn system_write(&self, kind: &str, id: Option<Uuid>, body: Value) {
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let collection = self.pipeline.registry().get(kind).unwrap();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let written = match id {
            None => self
                .pipeline
                .create(&mut Tx::Tenant(&mut tx), &request, collection, record(body))
                .await
                .unwrap(),
            Some(id) => self
                .pipeline
                .delete(&mut Tx::Tenant(&mut tx), &request, collection, id, true)
                .await
                .unwrap(),
        };
        self.commit(tx, written.pending, false).await;
    }

    /// A system record of `kind` created through the pipeline, committed with the echo.
    async fn system_create(&self, kind: &str, body: Value) {
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let collection = self.pipeline.registry().get(kind).unwrap();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let written = self
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, collection, record(body))
            .await
            .unwrap();
        self.commit(tx, written.pending, true).await;
    }

    /// A system record of `kind` updated through the pipeline, committed; `echo` as in
    /// [`Self::commit`].
    async fn system_update(&self, kind: &str, id: Uuid, body: Value, echo: bool) {
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let collection = self.pipeline.registry().get(kind).unwrap();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let written = self
            .pipeline
            .update(&mut Tx::Tenant(&mut tx), &request, collection, id, record(body))
            .await
            .unwrap();
        self.commit(tx, written.pending, echo).await;
    }

    fn path(&self, rest: &str) -> String {
        format!("/{SLUG}/api/{rest}")
    }

    async fn send(
        &self,
        method: Method,
        rest: &str,
        body: Option<&str>,
        headers: &[(&str, &str)],
    ) -> reqwest::Response {
        self.send_with(true, method, rest, body, headers).await
    }

    /// [`Self::send`]; `wired` false leaves every id as the test wrote it.
    async fn send_with(
        &self,
        wired: bool,
        method: Method,
        rest: &str,
        body: Option<&str>,
        headers: &[(&str, &str)],
    ) -> reqwest::Response {
        // Kn-dev spec p10/09 R44: a test names a record by the UUID it holds; the routes take the
        // wire id, so a bare UUID in the path or a linkage is written as one here.
        let rest = &if wired {
            self.wired_path(&crate::testing::rewire(rest))
        } else {
            rest.to_owned()
        };
        let body = body.map(|b| {
            let b = identified(&method, rest, b);
            if wired { self.wired_body(&b) } else { b }
        });
        let mut request = self
            .http
            .request(method, format!("http://{}{}", self.server.addr, self.path(rest)));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        request.send().await.unwrap()
    }

    /// The wire id of `uuid` as a record of `collection` (a system collection's prefix, else the test
    /// prefix [`test_prefix`]).
    fn wire(&self, collection: &str, uuid: &str) -> String {
        let Ok(parsed) = Uuid::parse_str(uuid) else {
            return uuid.to_owned();
        };
        let prefix = self
            .pipeline
            .registry()
            .prefixes()
            .prefix_of(collection)
            .map_or_else(|| test_prefix(collection), |p| p.to_string());
        kn_wire_id::encode(kn_wire_id::Prefix::parse(&prefix).unwrap(), parsed)
    }

    /// `rest` with each bare-UUID path segment written as the wire id of the path's collection.
    fn wired_path(&self, rest: &str) -> String {
        let (path, query) = rest.split_once('?').map_or((rest, None), |(p, q)| (p, Some(q)));
        let mut segments = path.split('/');
        let collection = segments.next().unwrap_or_default().to_owned();
        let mut out = vec![collection.clone()];
        out.extend(segments.map(|s| self.wire(&collection, s)));
        let path = out.join("/");
        match query {
            Some(query) => format!("{path}?{query}"),
            None => path,
        }
    }

    /// A body whose identifiers (`{"type", "id"}`, at any depth) carry bare UUIDs, written as wire ids.
    fn wired_body(&self, body: &str) -> String {
        fn walk(this: &Harness, value: &mut Value) {
            match value {
                Value::Object(object) => {
                    if let (Some(Value::String(kind)), Some(Value::String(id))) = (object.get("type"), object.get("id"))
                    {
                        let wired = this.wire(kind, id);
                        object.insert("id".into(), Value::String(wired));
                    }
                    object.values_mut().for_each(|v| walk(this, v));
                }
                Value::Array(items) => items.iter_mut().for_each(|v| walk(this, v)),
                _ => {}
            }
        }
        let Ok(mut document) = serde_json::from_str::<Value>(body) else {
            return body.to_owned();
        };
        walk(self, &mut document);
        document.to_string()
    }

    /// A request with a JSON:API body (when given): status and document.
    async fn call(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let text = body.map(|b| b.to_string());
        let headers: &[(&str, &str)] = if text.is_some() {
            &[("content-type", JSON_API)]
        } else {
            &[]
        };
        read(self.send(method, rest, text.as_deref(), headers).await).await
    }

    /// [`Self::call`] with the ids exactly as written: a bare UUID stays bare.
    async fn call_raw(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let text = body.map(|b| b.to_string());
        let headers: &[(&str, &str)] = if text.is_some() {
            &[("content-type", JSON_API)]
        } else {
            &[]
        };
        read_wire(self.send_with(false, method, rest, text.as_deref(), headers).await).await
    }

    async fn create(&self, collection: &str, attributes: Value) -> Value {
        self.create_document(collection, document(attributes)).await
    }

    async fn create_document(&self, collection: &str, document: Value) -> Value {
        let (status, body) = self.call(Method::POST, collection, Some(document)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"].clone()
    }

    async fn count(&self, collection: &str) -> u64 {
        let (status, body) = self.call(Method::GET, collection, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["meta"]["page"]["total"].as_u64().unwrap()
    }

    fn steps(&self) -> Vec<String> {
        std::mem::take(&mut self.rules.lock().unwrap().steps)
    }

    fn narrow(&self, collection: &str, min_size: i64) {
        self.rules
            .lock()
            .unwrap()
            .narrow
            .insert(collection.to_owned(), min_size);
    }

    fn deny(&self, collection: &str) {
        self.rules.lock().unwrap().deny.insert(collection.to_owned());
    }

    async fn stop(self) {
        self.server.stop.send();
        let _ = self.server.task.await;
        drop(self.tdb);
    }
}

async fn read(response: reqwest::Response) -> (StatusCode, Value) {
    let (status, mut body) = read_wire(response).await;
    crate::testing::assert_wire_errors(&body);
    crate::testing::unwire_value(&mut body);
    (status, body)
}

/// [`read`] with the wire ids as served.
async fn read_wire(response: reqwest::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.bytes().await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}

fn gadget_fields() -> Value {
    json!([
        {"name": "name", "type": "STRING", "required": true, "unique": true},
        {"name": "size", "type": "INTEGER"},
    ])
}

// --- CRUD (R1, R5, R6, R8, R19, R21, R22, R29) ---
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = provisioned(pool, connect).await;
    provisioned_tenant(&tdb).await;
}

/// R1: create, read (by id and by display field), list, update and delete one record; each
/// answer carries the request id and, for one record, its ETag.
#[sqlx::test(migrations = false)]
async fn crud_round_trip(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;

    let response = h
        .send(
            Method::POST,
            "gadgets",
            Some(&document(json!({"name": "alpha", "size": 3})).to_string()),
            &[("content-type", JSON_API)],
        )
        .await;
    assert!(response.headers().contains_key(kn_service::REQUEST_ID_HEADER));
    let created_tag = response.headers()["etag"].to_str().unwrap().to_owned();
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(body["data"]["type"], "gadgets");
    assert_eq!(body["data"]["attributes"]["name"], "alpha");

    let response = h.send(Method::GET, &format!("gadgets/{id}"), None, &[]).await;
    assert_eq!(response.headers()["etag"].to_str().unwrap(), created_tag);
    let (status, body) = read(response).await;
    assert_eq!(
        (status, body["data"]["attributes"]["size"].as_i64()),
        (StatusCode::OK, Some(3))
    );
    let (status, body) = h.call(Method::GET, "gadgets/alpha", None).await;
    assert_eq!(
        (status, body["data"]["id"].as_str()),
        (StatusCode::OK, Some(id.as_str()))
    );

    h.create("gadgets", json!({"name": "beta", "size": 1})).await;
    let (status, body) = h
        .call(Method::GET, "gadgets?filter[size][gte]=2&sort=-name", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["page"]["total"], 1);
    assert_eq!(body["data"][0]["id"].as_str(), Some(id.as_str()));

    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{id}"),
            Some(document(json!({"size": 4}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["size"], 4);
    assert_eq!(body["data"]["attributes"]["name"], "alpha");

    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
    let (status, body) = h.call(Method::GET, &format!("gadgets/{id}"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
    assert_eq!(body["errors"][0]["meta"]["path"], format!("/api/gadgets/{id}"));
    let (status, body) = h.call(Method::GET, "nothing-here", None).await;
    assert_eq!(
        (status, detail(&body)),
        (StatusCode::NOT_FOUND, "Collection 'nothing-here' not found")
    );
    h.stop().await;
}

/// Spec p2/02: a read scope the access stage narrows applies to the list (rows and count) and
/// to a `GET`, which answers `404` for a record outside it.
/// A write whose evidence cannot be taken because the authorization snapshot is closed is a
/// replica converging, never a permission denial: it answers `503` and runs again, and it
/// writes nothing until the evidence exists.
#[sqlx::test(migrations = false)]
async fn a_write_without_evidence_during_convergence_is_retried_not_denied(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.rules.lock().unwrap().converging = true;
    let reopen = h.rules.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        reopen.lock().unwrap().converging = false;
    });
    let (status, body) = h
        .call(
            Method::POST,
            "gadgets",
            Some(document(json!({"name": "alpha", "size": 3}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.call(Method::GET, "gadgets", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");

    h.rules.lock().unwrap().converging = true;
    let (status, body) = h
        .call(
            Method::POST,
            "gadgets",
            Some(document(json!({"name": "beta", "size": 1}))),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errors"][0]["code"], "DATABASE_BUSY", "{body}");
    h.rules.lock().unwrap().converging = false;
    let (_, body) = h.call(Method::GET, "gadgets", None).await;
    assert_eq!(
        body["data"].as_array().map(Vec::len),
        Some(1),
        "the refused write left a row: {body}"
    );
}

#[sqlx::test(migrations = false)]
async fn a_narrowed_read_lists_and_gets_only_its_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let small = id(&h.create("gadgets", json!({"name": "small", "size": 1})).await);
    let big = id(&h.create("gadgets", json!({"name": "big", "size": 5})).await);
    h.narrow("gadgets", 3);
    let (status, body) = h.call(Method::GET, "gadgets", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["page"]["total"], 1);
    assert_eq!(body["data"][0]["id"].as_str(), Some(big.as_str()));
    let (status, _) = h.call(Method::GET, &format!("gadgets/{big}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = h.call(Method::GET, &format!("gadgets/{small}"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
    let (status, _) = h.call(Method::GET, "gadgets/small", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.stop().await;
}

/// R3, C2, C3: a path no route serves is the `404` envelope; a method the path does not serve
/// is the `405` envelope.
#[sqlx::test(migrations = false)]
async fn unserved_path_is_404_and_wrong_method_405(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.call(Method::GET, "gadgets/1/history/x", None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    assert_eq!(detail(&body), "No handler for GET /api/gadgets/1/history/x");
    let (status, body) = h.call(Method::POST, "gadgets/1", Some(document(json!({})))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::METHOD_NOT_ALLOWED, "METHOD_NOT_ALLOWED"),
        "{body}"
    );
    h.stop().await;
}

// --- A collection with no user fields (spec p1/07: its audit fields are its fields) ---

/// Spec p1/07, p1/08 R1: a user collection created with no field of its own (`POST
/// /api/collections` with a name only) serves list, get, create, update and delete, and their
/// negative paths answer the envelope: a body that is no object `400` `INVALID_PAYLOAD`, a
/// wrong media type `415`, a query on a field it lacks `400` `INVALID_QUERY`, a missing record
/// `404`.
#[sqlx::test(migrations = false)]
async fn collection_without_fields_serves_crud(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(
            Method::POST,
            "collections",
            Some(document(
                json!({"name": "bare", "idPrefix": "bre", "displayName": "Bare"}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // List: empty, then the query grammar on the audit fields.
    let (status, body) = h.call(Method::GET, "bare", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["data"].clone(), body["meta"]["page"]["total"].clone()),
        (json!([]), json!(0))
    );

    // Create: no attributes, an empty object, then the refusals.
    let (status, body) = h
        .call(Method::POST, "bare", Some(json!({"data": {"type": "bare"}})))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(body["data"]["type"], "bare");
    assert!(body["data"]["attributes"]["createdAt"].is_string(), "{body}");
    let second = h.create("bare", json!({})).await["id"].as_str().unwrap().to_owned();
    // Spec p2/08 C16: an attribute it does not define is refused at its pointer; p1/08 R21:
    // an audit value is ignored, the platform stamps the audit fields. `createdBy` is a
    // relationship (spec p2/40 D6), so the client's value comes as one.
    let stranger = Uuid::now_v7().to_string();
    let (status, body) = h
        .call(Method::POST, "bare", Some(document(json!({"colour": "red"}))))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "unknownAttribute"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/colour",
        "{body}"
    );
    let third = h
        .create_document("bare", linked(json!({}), &[("createdBy", "users", Some(&stranger))]))
        .await;
    assert_eq!(*related(&third, "createdBy"), json!(h.admin.to_string()), "{third}");
    let third = third["id"].as_str().unwrap().to_owned();
    let (status, body) = h.call(Method::POST, "bare", Some(json!(["not", "an", "object"]))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
        "{body}"
    );
    let (status, body) = read(
        h.send(Method::POST, "bare", Some("{}"), &[("content-type", "text/plain")])
            .await,
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, "UNSUPPORTED_MEDIA_TYPE"),
        "{body}"
    );
    assert_eq!(h.count("bare").await, 3);

    // Get: by id; an unknown id, a non-UUID (no display field) and a stray path are `404`.
    let (status, body) = h.call(Method::GET, &format!("bare/{first}"), None).await;
    assert_eq!(
        (status, body["data"]["id"].as_str()),
        (StatusCode::OK, Some(first.as_str())),
        "{body}"
    );
    let missing = Uuid::now_v7();
    for path in [format!("bare/{missing}"), "bare/not-an-id".to_owned()] {
        let (status, body) = h.call(Method::GET, &path, None).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{path}: {body}"
        );
    }

    // List: sort, filter and sparse fieldsets on audit fields; a field it lacks is refused.
    let (status, body) = h
        .call(
            Method::GET,
            "bare?sort=-createdAt&fields[bare]=createdAt&page[size]=1",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["page"]["total"], 3, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
    let (status, body) = h
        .call(Method::GET, &format!("bare?filter[createdBy][eq]={}", h.admin), None)
        .await;
    assert_eq!(
        (status, body["meta"]["page"]["total"].as_u64()),
        (StatusCode::OK, Some(3)),
        "{body}"
    );
    for query in [
        "bare?filter[colour][eq]=red",
        "bare?sort=colour",
        "bare?fields[bare]=colour",
    ] {
        let (status, body) = h.call(Method::GET, query, None).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{query}: {body}"
        );
    }

    // Update: an empty change stamps the record; the refusals change nothing.
    let (status, body) = h
        .call(Method::PATCH, &format!("bare/{first}"), Some(document(json!({}))))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"].as_str(), Some(first.as_str()));
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("bare/{first}"),
            Some(document(json!({"colour": "red"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "unknownAttribute"),
        "{body}"
    );
    let (status, body) = h
        .call(Method::PATCH, &format!("bare/{first}"), Some(json!("not an object")))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
        "{body}"
    );
    let (status, body) = h
        .call(Method::PATCH, &format!("bare/{missing}"), Some(document(json!({}))))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");

    // Delete: once, then `404`.
    let (status, body) = h.call(Method::DELETE, &format!("bare/{second}"), None).await;
    assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
    let (status, body) = h.call(Method::DELETE, &format!("bare/{second}"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    let (status, _) = h.call(Method::DELETE, &format!("bare/{third}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(h.count("bare").await, 1);

    // The same through `_define` with an empty field list.
    h.define("bare-defined", None, json!([]), true).await;
    let id = h.create("bare-defined", json!({})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, body) = h.call(Method::GET, &format!("bare-defined/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.stop().await;
}

// --- Body limit (spec p1/10 X13) ---

/// Spec p1/10 X13: a body over `edge.request.max-body-bytes` answers the `413`
/// `PAYLOAD_TOO_LARGE` envelope, whether its `Content-Length` says so or a chunked body passes
/// the limit, and nothing is written; a body up to the limit is served.
#[sqlx::test(migrations = false)]
async fn body_over_the_limit_is_the_413_envelope(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let h = Harness::with(pool, connect, &[(crate::settings::MAX_BODY_BYTES, "4096")]).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let big = document(json!({"name": "x".repeat(5000)})).to_string();
    let response = h
        .send(
            Method::POST,
            "gadgets",
            Some(&big),
            &[
                ("content-type", JSON_API),
                ("accept", JSON_API),
                ("x-request-id", "big-1"),
            ],
        )
        .await;
    assert_eq!(response.headers()["content-type"], JSON_API);
    assert_eq!(response.headers()[kn_service::REQUEST_ID_HEADER], "big-1");
    let (status, body) = read(response).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE"),
        "{body}"
    );
    assert_eq!(detail(&body), "The request body is larger than 4096 bytes");
    assert_eq!(body["errors"][0]["title"], "Payload Too Large");
    assert_eq!(
        body["errors"][0]["meta"],
        json!({"requestId": "big-1", "path": "/api/gadgets"})
    );

    // A chunked body, as the edge streams it: no length, so the limit trips while it is read.
    let mut socket = tokio::net::TcpStream::connect(h.server.addr).await.unwrap();
    let head = format!(
        "PATCH /{SLUG}/api/gadgets/{} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\
         Content-Type: {JSON_API}\r\nTransfer-Encoding: chunked\r\n\r\n",
        Uuid::now_v7()
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    for chunk in big.as_bytes().chunks(1000) {
        socket
            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
            .await
            .unwrap();
        socket.write_all(chunk).await.unwrap();
        socket.write_all(b"\r\n").await.unwrap();
    }
    socket.write_all(b"0\r\n\r\n").await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), socket.read_to_end(&mut answer))
        .await
        .unwrap()
        .unwrap();
    let answer = String::from_utf8(answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    let (_, json) = answer.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(json).unwrap();
    assert_eq!(code(&body), "PAYLOAD_TOO_LARGE", "{body}");
    assert!(
        body["errors"][0]["meta"]["path"]
            .as_str()
            .unwrap()
            .starts_with("/api/gadgets/"),
        "{body}"
    );

    assert_eq!(h.count("gadgets").await, 0);
    // Padded with whitespace: an unknown attribute would be refused (spec p2/08 C16).
    let small = format!("{}{}", document(json!({"name": "small"})), " ".repeat(3000));
    let (status, body) = read(
        h.send(Method::POST, "gadgets", Some(&small), &[("content-type", JSON_API)])
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.stop().await;
}

// --- Optimistic locking (R30, C5) ---

/// R30 (finding 21): a missing record is `404`, then a stale `If-Match` is `409` even with an
/// invalid body, then the body is validated; `*` and a blank `If-Match` skip the check; a stale
/// delete keeps the record.
#[sqlx::test(migrations = false)]
async fn if_match_before_validation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let stale = [("content-type", JSON_API), ("if-match", "\"c3RhbGU\"")];
    let invalid = document(json!({"size": "many"})).to_string();

    let missing = Uuid::now_v7();
    let (status, body) = read(
        h.send(Method::PATCH, &format!("gadgets/{missing}"), Some(&invalid), &stale)
            .await,
    )
    .await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"));

    let id = h.create("gadgets", json!({"name": "alpha"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, body) = read(
        h.send(Method::PATCH, &format!("gadgets/{id}"), Some(&invalid), &stale)
            .await,
    )
    .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "STALE_WRITE"), "{body}");

    let current = h.send(Method::GET, &format!("gadgets/{id}"), None, &[]).await.headers()["etag"]
        .to_str()
        .unwrap()
        .to_owned();
    let fresh = [("content-type", JSON_API), ("if-match", current.as_str())];
    let (status, body) = read(
        h.send(Method::PATCH, &format!("gadgets/{id}"), Some(&invalid), &fresh)
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let valid = document(json!({"size": 2})).to_string();
    for skip in ["*", ""] {
        let headers = [("content-type", JSON_API), ("if-match", skip)];
        let (status, body) = read(
            h.send(Method::PATCH, &format!("gadgets/{id}"), Some(&valid), &headers)
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "If-Match {skip:?}: {body}");
    }

    let (status, body) = read(h.send(Method::DELETE, &format!("gadgets/{id}"), None, &stale).await).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "STALE_WRITE"));
    assert_eq!(h.count("gadgets").await, 1);
    h.stop().await;
}

/// C5: two writes with the same `ETag`: one commits, the other answers `409`.
#[sqlx::test(migrations = false)]
async fn if_match_is_atomic(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let id = h.create("gadgets", json!({"name": "alpha"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tag = h.send(Method::GET, &format!("gadgets/{id}"), None, &[]).await.headers()["etag"]
        .to_str()
        .unwrap()
        .to_owned();
    let headers = [("content-type", JSON_API), ("if-match", tag.as_str())];
    let path = format!("gadgets/{id}");
    let one = document(json!({"size": 1})).to_string();
    let two = document(json!({"size": 2})).to_string();
    let (a, b) = tokio::join!(
        h.send(Method::PATCH, &path, Some(&one), &headers),
        h.send(Method::PATCH, &path, Some(&two), &headers),
    );
    let mut statuses = [a.status(), b.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    h.stop().await;
}

// --- Constraint races (R26) ---

/// R26: two transactions pass the unique validator; the second insert waits for the first and
/// answers `409 UNIQUE_VIOLATION` with the field's pointer.
#[sqlx::test(migrations = false)]
async fn unique_race_answers_409_with_pointer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut first =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = h
        .engine
        .resolve(&mut first, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let written = h
        .engine
        .create(&mut first, &request, &gadgets, record(json!({"name": "twin"})))
        .await
        .unwrap();

    let (db, scope, engine, collection) = (h.db.clone(), h.scope.clone(), h.engine.clone(), gadgets.clone());
    let second = tokio::spawn(async move {
        let actor = Actor::User {
            tenant_id: scope.id(),
            user_id: Uuid::now_v7(),
            via: None,
            credential: Default::default(),
        };
        let request = Request::testing(&actor, None, None);
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
        let result = engine
            .create(&mut tx, &request, &collection, record(json!({"name": "twin"})))
            .await;
        tx.rollback().await.unwrap();
        result.map(|_| ())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.commit(first, written.pending, false).await;
    let error = ApiError::from(second.await.unwrap().unwrap_err());
    assert_eq!(
        (error.status(), error.code()),
        (axum::http::StatusCode::CONFLICT, "UNIQUE_VIOLATION")
    );
    assert_eq!(error.errors()[0]["source"]["pointer"], "/data/attributes/name");
    h.stop().await;
}

// --- Cascade (C22) ---

/// Projects own tasks, tasks own notes (`MASTER_DETAIL`); linkrefs look up tasks (`LOOKUP`).
async fn cascade_collections(h: &Harness) {
    h.define("projects", None, json!([{"name": "title", "type": "STRING"}]), true)
        .await;
    h.define(
        "tasks",
        None,
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "project", "type": "MASTER_DETAIL", "reference": {"collection": "projects"}},
        ]),
        true,
    )
    .await;
    h.define(
        "notes",
        None,
        json!([
            {"name": "body", "type": "STRING"},
            {"name": "task", "type": "MASTER_DETAIL", "reference": {"collection": "tasks"}},
        ]),
        true,
    )
    .await;
    h.define(
        "linkrefs",
        None,
        json!([
            {"name": "label", "type": "STRING"},
            {"name": "task", "type": "LOOKUP", "reference": {"collection": "tasks"}},
        ]),
        true,
    )
    .await;
}

fn id(data: &Value) -> String {
    data["id"].as_str().unwrap().to_owned()
}

/// C22: deleting a parent deletes its `MASTER_DETAIL` children recursively, each once, and
/// clears the `LOOKUP`s that point at a deleted record, stamping the clearing write's audit.
#[sqlx::test(migrations = false)]
async fn cascade_collects_recursively_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    cascade_collections(&h).await;
    let project = id(&h.create("projects", json!({"title": "p"})).await);
    let other = id(&h.create("projects", json!({"title": "q"})).await);
    let t1 = id(&h
        .create_document(
            "tasks",
            linked(json!({"title": "t1"}), &[("project", "projects", Some(&project))]),
        )
        .await);
    h.create_document(
        "tasks",
        linked(json!({"title": "t2"}), &[("project", "projects", Some(&project))]),
    )
    .await;
    let kept = id(&h
        .create_document(
            "tasks",
            linked(json!({"title": "t3"}), &[("project", "projects", Some(&other))]),
        )
        .await);
    h.create_document("notes", linked(json!({"body": "n1"}), &[("task", "tasks", Some(&t1))]))
        .await;
    let cleared = id(&h
        .create_document(
            "linkrefs",
            linked(json!({"label": "l1"}), &[("task", "tasks", Some(&t1))]),
        )
        .await);
    let untouched = id(&h
        .create_document(
            "linkrefs",
            linked(json!({"label": "l2"}), &[("task", "tasks", Some(&kept))]),
        )
        .await);

    let (status, body) = h.call(Method::DELETE, &format!("projects/{project}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(h.count("projects").await, 1);
    assert_eq!(h.count("tasks").await, 1);
    assert_eq!(h.count("notes").await, 0);
    let (_, link) = h.call(Method::GET, &format!("linkrefs/{cleared}"), None).await;
    assert_eq!(link["data"]["relationships"]["task"]["data"], Value::Null, "{link}");
    assert_eq!(
        link["data"]["relationships"]["updatedBy"]["data"]["id"],
        h.admin.to_string()
    );
    let (_, link) = h.call(Method::GET, &format!("linkrefs/{untouched}"), None).await;
    assert_eq!(*related(&link["data"], "task"), json!(kept));

    // One record.deleted per deleted record, one record.updated for the cleared lookup.
    let mut admin = h.tdb.admin().await;
    let deleted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE convert_from(payload, 'UTF8')::jsonb ->> 'eventType' = 'record.deleted' AND tenant_id = $1",
    )
    .bind(h.scope.id().as_uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(deleted, 4, "the project, two tasks and a note");
    h.stop().await;
}

/// C22 (finding 10): past `query.cascade.max-records` the delete is `409 CASCADE_TOO_LARGE`
/// with the counts, and nothing is deleted.
#[sqlx::test(migrations = false)]
async fn cascade_limit_is_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("query.cascade.max-records", "2")]).await;
    cascade_collections(&h).await;
    let project = id(&h.create("projects", json!({"title": "p"})).await);
    let t1 = id(&h
        .create_document(
            "tasks",
            linked(json!({"title": "t1"}), &[("project", "projects", Some(&project))]),
        )
        .await);
    h.create_document(
        "tasks",
        linked(json!({"title": "t2"}), &[("project", "projects", Some(&project))]),
    )
    .await;
    h.create_document("notes", linked(json!({"body": "n1"}), &[("task", "tasks", Some(&t1))]))
        .await;

    let (status, body) = h.call(Method::DELETE, &format!("projects/{project}"), None).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "CASCADE_TOO_LARGE"),
        "{body}"
    );
    assert!(body["errors"][0]["meta"]["counts"].is_object(), "{body}");
    assert_eq!(h.count("projects").await, 1);
    assert_eq!(h.count("tasks").await, 2);
    assert_eq!(h.count("notes").await, 1);
    h.stop().await;
}

// --- Definitions under the request (C21) ---

/// C21: a collection the registry does not hold yet is read from the database.
#[sqlx::test(migrations = false)]
async fn registry_miss_reads_database(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), false).await;
    h.create("gadgets", json!({"name": "alpha"})).await;
    assert_eq!(h.count("gadgets").await, 1);
    h.stop().await;
}

/// C21: a field added after the registry loaded: the first attempt sees the old definition,
/// the retry reads the new one, for a write and for a read.
#[sqlx::test(migrations = false)]
async fn stale_definition_retries_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.system_write(
        FIELDS,
        None,
        json!({"collectionId": gadgets.to_string(), "name": "colour", "fieldType": "STRING"}),
    )
    .await;
    let created = h.create("gadgets", json!({"name": "alpha", "colour": "red"})).await;
    assert_eq!(created["attributes"]["colour"], "red");
    let (status, body) = h.call(Method::GET, "gadgets?filter[colour][eq]=red", None).await;
    assert_eq!(
        (status, body["meta"]["page"]["total"].as_u64()),
        (StatusCode::OK, Some(1)),
        "{body}"
    );
    h.stop().await;
}

/// C21 (finding 14): a collection deleted after the registry loaded is `404`.
#[sqlx::test(migrations = false)]
async fn dropped_table_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.system_write(COLLECTIONS, Some(gadgets), json!({})).await;
    let (status, body) = h.call(Method::GET, "gadgets", None).await;
    assert_eq!(
        (status, detail(&body)),
        (StatusCode::NOT_FOUND, "Collection 'gadgets' not found"),
        "{body}"
    );
    h.stop().await;
}

// --- The request deadline (finding 20) ---

/// Finding 20: a request past `api.request-timeout-seconds` is `503 QUERY_TIMEOUT` with
/// `Retry-After`, and nothing it wrote commits.
#[sqlx::test(migrations = false)]
async fn request_deadline_is_503_query_timeout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("api.request-timeout-seconds", "1")]).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.rules.lock().unwrap().delay = Some(Duration::from_millis(1500));
    let response = h
        .send(
            Method::POST,
            "gadgets",
            Some(&document(json!({"name": "late"})).to_string()),
            &[("content-type", JSON_API)],
        )
        .await;
    assert!(response.headers().contains_key("retry-after"));
    let (status, body) = read(response).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "QUERY_TIMEOUT"),
        "{body}"
    );
    h.rules.lock().unwrap().delay = None;
    assert_eq!(h.count("gadgets").await, 0);
    h.stop().await;
}

// --- The order of checks (steps 4 to 9, findings 25 and 30, C27) ---

/// Steps 6 and 7: a write to a read-only collection is refused before the access stage runs,
/// and before its content type is read.
#[sqlx::test(migrations = false)]
async fn read_only_before_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.deny("permissions");
    let (status, body) = h.call(Method::POST, "permissions", Some(document(json!({})))).await;
    assert_eq!(code(&body), "READ_ONLY_COLLECTION", "{status} {body}");
    assert_eq!(h.steps(), ["caller"]);
    h.deny("components");
    let (status, body) = h.call(Method::POST, "components", Some(document(json!({})))).await;
    assert_eq!(code(&body), "READ_ONLY_COLLECTION", "{status} {body}");
    let (_, body) = read(
        h.send(
            Method::POST,
            "permissions",
            Some("x"),
            &[("content-type", "text/plain")],
        )
        .await,
    )
    .await;
    // Spec p2/40 rule 2: the media type is negotiated before the handler runs, so a wrong
    // `Content-Type` is `415` before any check of the route.
    assert_eq!(code(&body), "UNSUPPORTED_MEDIA_TYPE", "negotiation first");
    h.stop().await;
}

/// Steps 7 to 9 (C27): the access stage refuses before the body and the query parameters are
/// read. The media type comes first of all (spec p2/40 rule 2: kn-jsonapi negotiates before the
/// handler runs).
#[sqlx::test(migrations = false)]
async fn access_before_content_type_and_parse(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.deny("gadgets");
    let (status, body) = read(
        h.send(Method::POST, "gadgets", Some("x"), &[("content-type", "text/plain")])
            .await,
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, "UNSUPPORTED_MEDIA_TYPE"),
        "negotiation first"
    );
    assert!(h.steps().is_empty(), "no check ran");
    let (status, _) = read(
        h.send(Method::POST, "gadgets", Some("{"), &[("content-type", JSON_API)])
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "access before the body");
    assert_eq!(h.steps(), ["caller", "access gadgets create"]);
    let (status, _) = h.call(Method::GET, "gadgets?filter[nothing][eq]=1", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "access before the query");
    h.stop().await;
}

// --- History (spec p1/03 → History contract) and relationship pointers (spec p1/07 C22) ---

fn versions(body: &Value) -> Vec<i64> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["attributes"]["versionNumber"].as_i64().unwrap())
        .collect()
}

fn revert_to(version: i64) -> Value {
    json!({"data": {"type": "metadata-reverts", "attributes": {"version": version}}})
}

/// Spec p1/03 C14 (mounted by spec p1/08), C7, finding 9: `_history`, `_history/{version}`
/// and `_diff` of a `config` record are reads of its collection, `_revert` is an update; the
/// revert writes a new version and answers the new `ETag`; a revert to the current state
/// writes nothing; a record without history and a version that does not exist are `404`.
#[sqlx::test(migrations = false)]
async fn history_routes_read_diff_and_revert(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let defined = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let path = format!("collections/{defined}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &path,
            Some(document(json!({"displayName": "Gadgets v2"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.steps();

    let (status, body) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.steps(), ["caller", "access collections read"]);
    let listed = versions(&body);
    let latest = listed[0];
    assert!(listed.windows(2).all(|w| w[0] > w[1]), "newest first: {listed:?}");
    assert_eq!(*listed.last().unwrap(), 1);
    assert_eq!(body["data"][0]["type"], "record-versions");
    assert_eq!(*related(&body["data"][0], "record"), json!(defined.to_string()));

    let (status, body) = h.call(Method::GET, &format!("{path}/_history/1"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["changeType"], "CREATED");
    assert_eq!(body["data"]["attributes"]["snapshot"]["displayName"], "gadgets");
    for missing in ["999", "0", "abc"] {
        let (status, body) = h.call(Method::GET, &format!("{path}/_history/{missing}"), None).await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{missing}");
        assert_eq!(
            detail(&body),
            format!("Version '{missing}' of record '{defined}' not found in collection 'collections'")
        );
    }

    let (status, body) = h
        .call(
            Method::GET,
            &format!("{path}/_diff?fromVersion=1&toVersion=current"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["type"], "metadata-diffs");
    assert_eq!(body["data"]["id"], format!("{defined}:1:current"));
    assert_eq!(body["data"]["attributes"]["toVersion"], "current");
    let changes = body["data"]["attributes"]["changes"].as_array().unwrap();
    assert!(
        changes.contains(&json!({"field": "displayName", "from": "gadgets", "to": "Gadgets v2"})),
        "{changes:?}"
    );
    let (status, body) = h
        .call(
            Method::GET,
            &format!("{path}/_diff?fromVersion=1&toVersion={latest}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["toVersion"], latest);
    for (query, parameter) in [
        ("toVersion=current", "fromVersion"),
        ("fromVersion=1&toVersion=next", "toVersion"),
        ("fromVersion=current&toVersion=1", "fromVersion"),
        ("from=1&to=current", "from"),
    ] {
        let (status, body) = h.call(Method::GET, &format!("{path}/_diff?{query}"), None).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{query}"
        );
        assert_eq!(body["errors"][0]["source"]["parameter"], parameter, "{query}");
    }
    h.steps();

    let (status, body) = h
        .call(Method::POST, &format!("{path}/_revert"), Some(revert_to(1)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Spec p2/24 R11: the response is a read, so the access stage answers for it too.
    assert_eq!(
        h.steps(),
        ["caller", "access collections edit", "access collections read"]
    );
    // Spec p2/40 → `_revert`: a `metadata-reverts` resource, the record included with its ETag.
    assert_eq!(body["data"]["type"], "metadata-reverts");
    assert_eq!(*related(&body["data"], "record"), json!(defined.to_string()));
    assert_eq!(body["included"][0]["attributes"]["displayName"], "gadgets");
    assert!(body["included"][0]["meta"]["etag"].is_string(), "{body}");
    let (_, after) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(versions(&after)[0], latest + 1, "the revert wrote a version");
    let response = h
        .send(
            Method::POST,
            &format!("{path}/_revert"),
            Some(&revert_to(1).to_string()),
            &[("content-type", JSON_API)],
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let (_, again) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(
        versions(&again)[0],
        latest + 1,
        "a revert to the current state writes nothing"
    );

    let (status, body) = h
        .call(
            Method::POST,
            &format!("{path}/_revert"),
            Some(json!({"data": {"type": "metadata-reverts"}})),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"));
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/version");

    // A live record of an untracked collection has an empty history; a malformed id names no
    // record.
    let gadget = h.create("gadgets", json!({"name": "g1", "size": 1})).await;
    let (status, body) = h
        .call(Method::GET, &format!("gadgets/{}/_history", id(&gadget)), None)
        .await;
    assert_eq!((status, versions(&body).len()), (StatusCode::OK, 0));
    let (status, _) = h.call(Method::GET, "collections/nope/_history", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The access stage runs before anything else.
    h.deny("collections");
    let (status, _) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .call(Method::POST, &format!("{path}/_revert"), Some(revert_to(1)))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    h.stop().await;
}

/// Spec p1/07 C22: an attribute the body sent as a relationship is refused at
/// `/data/relationships/<f>`; sent flat, at `/data/attributes/<f>`.
#[sqlx::test(migrations = false)]
async fn relationship_errors_point_at_the_relationship(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let own = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let other = h
        .define("widgets", None, json!([{"name": "title", "type": "STRING"}]), true)
        .await;
    let (status, body) = h
        .call(
            Method::GET,
            &format!("fields?filter[collectionId][eq]={other}&filter[name][eq]=title"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let title = body["data"][0]["id"].as_str().unwrap().to_owned();
    let path = format!("collections/{own}");

    let relationship = json!({"data": {"type": "collections", "relationships": {
        "displayFieldId": {"data": {"type": "fields", "id": title}}
    }}});
    let (status, body) = h.call(Method::PATCH, &path, Some(relationship)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let error = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["source"]["pointer"] == "/data/relationships/displayFieldId")
        .unwrap_or_else(|| panic!("{body}"));
    assert_eq!(error["code"], "VALIDATION_FAILED");
    assert_eq!(error["detail"], "Display field must be a field of this collection");

    let (status, body) = h
        .call(Method::PATCH, &path, Some(document(json!({"displayFieldId": title}))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        "/data/attributes/displayFieldId"
    );

    // Spec p2/40 D6: a required relationship the body leaves out points at the relationship too.
    let missing = json!({"data": {"type": "fields", "attributes": {"name": "extra", "fieldType": "STRING"}}});
    let (status, body) = h.call(Method::POST, "fields", Some(missing)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let pointers: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["source"]["pointer"].as_str())
        .collect();
    assert!(pointers.contains(&"/data/relationships/collectionId"), "{body}");
    assert!(
        !pointers.iter().any(|p| p.starts_with("/data/attributes/collectionId")),
        "{body}"
    );
    h.stop().await;
}

// --- Reserved names (finding 22) ---

/// Finding 22: `migrate` reports a tenant collection whose name a release reserves, and fails.
#[sqlx::test(migrations = false)]
async fn migrate_reports_a_colliding_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE collection SET name = 'files' WHERE tenant_id = $1 AND name = 'gadgets'")
        .bind(h.scope.id().as_uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let out = lines.clone();
    let step = crate::collections::reserved_names_step(Arc::new(move |line: &str| {
        out.lock().unwrap().push(line.to_owned());
    }));
    let result = kn_db::migrate::run(
        &h.tdb.database(),
        &[crate::schema::migrations()],
        &[step],
        &DbOptions::default(),
    )
    .await;
    assert!(result.is_err(), "a colliding collection fails migrate");
    let lines = lines.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(line["collection"], "files");
    assert_eq!(line["tenantId"], h.scope.id().as_uuid().to_string());
    drop(admin);
    h.stop().await;
}

// --- Spec p2/05: unique keys on record writes ---

/// `_define` of `name` with `fields` and `uniqueConstraints` `keys`, committed with the echo.
async fn define_keyed(h: &Harness, name: &str, fields: Value, keys: Value) {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let body = json!({"data": {"type": define::RESOURCE_TYPE, "attributes": {
        "name": name, "idPrefix": test_prefix(name), "displayName": name, "fields": fields, "uniqueConstraints": keys
    }}});
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut defined = define::define(&h.pipeline, &mut Tx::Tenant(&mut tx), &request, &body)
        .await
        .unwrap();
    let pending = std::mem::take(&mut defined.pending);
    h.commit(tx, pending, true).await;
}

/// Spec p2/05 C13, R6, R10, R11: a `uc_` index maps to its item, computed from the definition:
/// one error per field in key order, with `meta.fields`; a one-field index (`EXTERNAL_ID`'s
/// `uq_`) answers one error without it; a null never conflicts.
#[sqlx::test(migrations = false)]
async fn unique_key_violation_maps_to_its_item(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([
        {"name": "qty", "type": "INTEGER"},
        {"name": "region", "type": "STRING"},
        {"name": "ext", "type": "EXTERNAL_ID"},
    ]);
    define_keyed(&h, "stock", fields, json!([{"fields": ["region", "qty"]}])).await;
    h.create("stock", json!({"qty": 5, "region": "eu", "ext": "A"})).await;

    let (status, body) = h
        .call(Method::POST, "stock", Some(document(json!({"qty": 5, "region": "eu"}))))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let errors = body["errors"].as_array().unwrap();
    let got: Vec<(&str, &str, &str)> = errors
        .iter()
        .map(|e| {
            (
                e["code"].as_str().unwrap(),
                e["source"]["pointer"].as_str().unwrap(),
                e["detail"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "UNIQUE_VIOLATION",
                "/data/attributes/region",
                "Unique constraint violation: field 'region' in collection 'stock' already has value 'eu' in \
                 combination with 'qty'"
            ),
            (
                "UNIQUE_VIOLATION",
                "/data/attributes/qty",
                "Unique constraint violation: field 'qty' in collection 'stock' already has value '5' in \
                 combination with 'region'"
            ),
        ]
    );
    for error in errors {
        assert_eq!(error["meta"]["fields"], json!(["region", "qty"]));
    }

    let (status, body) = h
        .call(
            Method::POST,
            "stock",
            Some(document(json!({"qty": 6, "region": "eu", "ext": "A"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{body}");
    assert_eq!(errors[0]["source"]["pointer"], "/data/attributes/ext");
    assert!(errors[0]["meta"].get("fields").is_none(), "{body}");

    h.create("stock", json!({"qty": 5})).await;
    h.create("stock", json!({"qty": 5})).await;
    h.stop().await;
}

/// Spec p2/05 D9: a `CURRENCY` value of 18 digits, more than a double holds, is stored and read
/// back exact (as its decimal text); one a double holds is a JSON number.
#[sqlx::test(migrations = false)]
async fn decimals_beyond_a_double_round_trip_exact(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    define_keyed(&h, "ledgers", json!([{"name": "amount", "type": "RATE"}]), json!([])).await;
    let big = h.create("ledgers", json!({"amount": "9999999999999999.99"})).await;
    assert_eq!(big["attributes"]["amount"], json!("9999999999999999.99"));
    let id = big["id"].as_str().unwrap();
    let (status, body) = h.call(Method::GET, &format!("ledgers/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["amount"], json!("9999999999999999.99"));
    let small = h.create("ledgers", json!({"amount": "12.50"})).await;
    assert_eq!(small["attributes"]["amount"], json!(12.5));
    let (status, body) = h.call(Method::GET, "ledgers?sort=-amount", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let amounts: Vec<&Value> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["attributes"]["amount"])
        .collect();
    assert_eq!(amounts, [&json!("9999999999999999.99"), &json!(12.5)]);
}

#[path = "picklists_it.rs"]
mod picklists;

#[path = "formulas_it.rs"]
mod formulas;

mod conditional_fields;
mod decisions;
mod defined_fields;
mod derived_values;
mod lifecycles;
mod lookups;
mod related_formulas;
mod rollups;
mod rules;
mod seal;
mod wire_ids;

mod search;

pub(crate) mod telemetry;
