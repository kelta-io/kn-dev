//! Test doubles: a core that answers from memory, a clock the test moves, and an [`Identity`]
//! built over them (a lazy pool, in-memory KV), so handlers run without a database or NATS when
//! the path under test reaches neither.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::{DatabaseBootstrap, Secret};
use kn_db::{Db, DbOptions};
use kn_service::assertion::Verifier;
use kn_service::assertion::testing::TestSigner;
use kn_settings::Settings;
use kn_settings::testing::StaticLayers;
use uuid::Uuid;

use crate::config::IssuerBase;
use crate::core_client::{CoreApi, CoreError, LoginMatch, Principal, TenantDoc};
use crate::keys::SigningKeys;
use crate::keys::testing::jwk_set;
use crate::pages::Pages;
use crate::password::Hasher;
use crate::registry::Tenants;
use crate::settings::{IdentitySettings, fallback_registry};
use crate::store::kv::{KvStore, MemoryKv};
use crate::util::Clock;
use crate::web::{AppState, Identity};

/// The internal token of every test.
pub(crate) const INTERNAL_TOKEN: &str = "test-internal-token-0123456789abcdef";

/// A core that answers from memory.
#[derive(Default)]
pub(crate) struct StubCore {
    tenants: Mutex<HashMap<Uuid, TenantDoc>>,
    principals: Mutex<HashMap<(Uuid, Uuid), Principal>>,
    failing: Mutex<bool>,
    logins: Mutex<Vec<(Uuid, Uuid)>>,
}

impl StubCore {
    /// Adds an `ACTIVE` tenant; answers its id.
    pub(crate) fn add_tenant(&self, slug: &str) -> Uuid {
        let id = Uuid::now_v7();
        self.put_tenant(id, slug);
        id
    }

    /// Adds the `ACTIVE` tenant `id`.
    pub(crate) fn put_tenant(&self, id: Uuid, slug: &str) {
        self.tenants.lock().unwrap().insert(
            id,
            TenantDoc {
                id,
                slug: slug.to_owned(),
                status: "ACTIVE".to_owned(),
                status_changed_at: Timestamp::now() - jiff::SignedDuration::from_hours(1),
            },
        );
    }

    /// Sets a tenant's status (and its `statusChangedAt` to now).
    pub(crate) fn set_status(&self, id: Uuid, status: &str) {
        if let Some(t) = self.tenants.lock().unwrap().get_mut(&id) {
            t.status = status.to_owned();
            t.status_changed_at = Timestamp::now();
        }
    }

    /// Adds an `ACTIVE` `INTERNAL` user; answers its principal.
    pub(crate) fn add_user(&self, tenant: Uuid, email: &str) -> Principal {
        self.put_user(tenant, Uuid::now_v7(), email)
    }

    /// Adds the `ACTIVE` `INTERNAL` user `id`; answers its principal.
    pub(crate) fn put_user(&self, tenant: Uuid, id: Uuid, email: &str) -> Principal {
        let principal = Principal {
            user_id: id,
            tenant_id: tenant,
            email: email.to_owned(),
            user_type: "INTERNAL".to_owned(),
            status: "ACTIVE".to_owned(),
            status_changed_at: Timestamp::now() - jiff::SignedDuration::from_hours(1),
            profile_id: None,
            profile_name: None,
            display_name: Some(email.to_owned()),
            system_permissions: Vec::new(),
            platform_admin: false,
        };
        self.put_principal(principal.clone());
        principal
    }

    /// A principal, changed by `change` (and its `statusChangedAt` set to now).
    pub(crate) fn change_principal(&self, tenant: Uuid, user: Uuid, change: impl FnOnce(&mut Principal)) {
        let mut principals = self.principals.lock().unwrap();
        if let Some(p) = principals.get_mut(&(tenant, user)) {
            change(p);
            p.status_changed_at = Timestamp::now();
        }
    }

    /// Replaces a principal.
    pub(crate) fn put_principal(&self, principal: Principal) {
        self.principals
            .lock()
            .unwrap()
            .insert((principal.tenant_id, principal.user_id), principal);
    }

    /// Makes every call fail as unavailable (or succeed again).
    pub(crate) fn set_failing(&self, failing: bool) {
        *self.failing.lock().unwrap() = failing;
    }

    /// Every recorded login, as `(tenant, user)`.
    pub(crate) fn logins(&self) -> Vec<(Uuid, Uuid)> {
        self.logins.lock().unwrap().clone()
    }

    fn check(&self) -> Result<(), CoreError> {
        if *self.failing.lock().unwrap() {
            Err(CoreError::Unavailable("stub failing".to_owned()))
        } else {
            Ok(())
        }
    }
}

impl CoreApi for StubCore {
    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CoreError>> {
        Box::pin(async move {
            self.check()?;
            Ok(self.tenants.lock().unwrap().values().cloned().collect())
        })
    }

    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.tenants
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .ok_or(CoreError::NotFound)
        })
    }

    fn principal(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<Principal, CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.principals
                .lock()
                .unwrap()
                .get(&(tenant, user))
                .cloned()
                .ok_or(CoreError::NotFound)
        })
    }

    fn lookup<'a>(&'a self, tenant: Uuid, login: &'a str) -> BoxFuture<'a, Result<LoginMatch, CoreError>> {
        Box::pin(async move {
            self.check()?;
            let principals = self.principals.lock().unwrap();
            let found = principals
                .values()
                .find(|p| p.tenant_id == tenant && p.email.eq_ignore_ascii_case(login) && p.status == "ACTIVE")
                .ok_or(CoreError::NotFound)?;
            Ok(LoginMatch {
                user_id: found.user_id,
                email: found.email.clone(),
                profile_id: found.profile_id,
                profile_name: found.profile_name.clone(),
                user_type: found.user_type.clone(),
                display_name: found.name().to_owned(),
                status_changed_at: found.status_changed_at,
            })
        })
    }

    fn record_login(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.logins.lock().unwrap().push((tenant, user));
            Ok(())
        })
    }
}

/// A clock the test sets.
#[derive(Debug)]
pub(crate) struct ManualClock(Mutex<Timestamp>);

impl ManualClock {
    /// Starts at the system time.
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Timestamp::now()))
    }

    /// Sets the clock.
    pub(crate) fn set(&self, to: Timestamp) {
        *self.0.lock().unwrap() = to;
    }

    /// Moves the clock by `by`.
    pub(crate) fn advance(&self, by: std::time::Duration) {
        let mut now = self.0.lock().unwrap();
        *now += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

/// The parts of a test [`Identity`] a test drives.
pub(crate) struct Harness {
    /// The state handlers get.
    pub(crate) state: AppState,
    /// Its core.
    pub(crate) core: Arc<StubCore>,
    /// Its KV.
    pub(crate) kv: Arc<MemoryKv>,
    /// The edge's assertion signer.
    pub(crate) signer: TestSigner,
    /// Its clock.
    pub(crate) clock: Arc<ManualClock>,
}

/// The issuer base of every test.
pub(crate) const ISSUER_BASE: &str = "https://auth.example.test";

/// A lazy pool that never connects (paths that reach the database fail with `503`).
pub(crate) fn lazy_db() -> Db {
    let database = DatabaseBootstrap::from_vars([("DATABASE_URL", "postgres://kelta@127.0.0.1:1/none")])
        .unwrap()
        .database;
    Db::connect(&database, DbOptions::default()).unwrap()
}

/// A loaded [`Identity`] over `db` and a stub core, with no platform setting values.
pub(crate) async fn harness(db: Db) -> Harness {
    harness_with(db, Vec::new(), false).await
}

/// A loaded [`Identity`] over `db`, with these platform setting values.
pub(crate) async fn harness_with(
    db: Db,
    values: Vec<(&str, serde_json::Value)>,
    direct_login_allowed: bool,
) -> Harness {
    let core = Arc::new(StubCore::default());
    let source = Arc::new(StaticLayers::new(crate::settings::tests::layers(values)));
    let settings = IdentitySettings::new(Settings::new(source, fallback_registry()));
    settings.settings().load().await.unwrap();
    settings.observe();
    let tenants = Tenants::new(core.clone());
    let kv = Arc::new(MemoryKv::new());
    let signer = TestSigner::new();
    let clock = Arc::new(ManualClock::new());
    let state = Arc::new(Identity {
        issuer: IssuerBase::parse(ISSUER_BASE).unwrap(),
        keys: Arc::new(SigningKeys::from_jwk_set(&jwk_set()).unwrap()),
        hash_key: Secret::new(vec![7_u8; 32]),
        direct_login_allowed,
        internal_token: Secret::new(INTERNAL_TOKEN.to_owned()),
        settings,
        tenants,
        core: core.clone(),
        kv: KvStore::new(kv.clone()),
        db,
        hasher: Hasher::new(4),
        verifier: Verifier::new(signer.keys(), crate::AUDIENCE),
        clock: clock.clone(),
        pages: Pages::new(),
    });
    Harness {
        state,
        core,
        kv,
        signer,
        clock,
    }
}

impl Harness {
    /// Adds a tenant and reloads the registry the way a delivery would.
    pub(crate) async fn tenant(&self, slug: &str) -> Uuid {
        let id = self.core.add_tenant(slug);
        if self.state.tenants.is_loaded() {
            self.state
                .tenants
                .apply(&kn_nats::testing::reloaded_delivery())
                .await
                .unwrap();
        } else {
            self.state.tenants.load().await.unwrap();
        }
        id
    }

    /// A tenant context as a handler gets it (the tenant must be in the registry).
    pub(crate) fn ctx(&self, tenant: Uuid, slug: &str) -> crate::web::TenantCtx {
        let path = format!("/{slug}/login");
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "kn-assertion",
            self.assertion(tenant, None, "GET", &path).parse().unwrap(),
        );
        crate::web::resolve(
            &self.state,
            &headers,
            &axum::http::Method::GET,
            &path.parse().unwrap(),
            slug,
        )
        .unwrap()
    }

    /// One request to `served`, with the edge's assertion for `tenant`.
    pub(crate) async fn call(
        &self,
        served: &Served,
        tenant: Uuid,
        method: &str,
        path: &str,
        body: Option<(&str, String)>,
    ) -> (u16, axum::http::HeaderMap, String) {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap();
        let mut request = client
            .request(method.parse().unwrap(), format!("http://{}{path}", served.addr))
            .header("kn-assertion", self.assertion(tenant, None, method, path));
        if let Some((content_type, body)) = body {
            request = request.header("content-type", content_type).body(body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        (status, headers, response.text().await.unwrap())
    }

    /// The edge's assertion for one request.
    pub(crate) fn assertion(&self, tenant: Uuid, subject: Option<Uuid>, method: &str, path_and_query: &str) -> String {
        self.signer
            .for_request(crate::AUDIENCE, tenant, subject, method, path_and_query)
    }
}

/// The public routes over a harness's state, served on a loopback port by a real
/// `kn_service::Process` (no startup task: ready at once).
pub(crate) struct Served {
    /// `127.0.0.1:<port>`.
    pub(crate) addr: std::net::SocketAddr,
    stop: kn_service::SignalSender,
    task: tokio::task::JoinHandle<kn_service::Exit>,
}

impl Served {
    /// Serves `state`.
    pub(crate) async fn start(state: AppState) -> Self {
        let timings = kn_service::Timings {
            drain_delay: std::time::Duration::ZERO,
            ..kn_service::Timings::default()
        };
        let service = kn_service::Service::new(crate::SERVICE_NAME, crate::routes::routes(state));
        let process = kn_service::Process::new(crate::BUILD).timings(timings).service(service);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, signals) = kn_service::Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self { addr, stop, task }
    }

    /// Stops the process.
    pub(crate) async fn stop(self) {
        self.stop.send();
        let _ = self.task.await;
    }
}
