//! A module install's service principal in `kn serve` (spec p4/02 C22, C24): core's
//! principal-token client mints through kn-identity's `POST /internal/oauth2/token` on the loopback
//! listener, the token reaches the public API through the edge as the `SERVICE` user, and a
//! suspend ends it: the revocation marker within 2 s, then the `statusChangedAt` rule, which a
//! resume never lifts.
//!
//! One `kn serve` runs in this process, so the test knows its loopback address and builds the
//! token client from the outbound values [`kn::ServeConfig::core_outbound`] hands core. The
//! principal's lifecycle runs as slice p4/03 will run it: `core_modules::principals` on core's
//! write pipeline, in the tenant's `TenantTx`, committed with its receipts. No module call is made
//! (slice p4/03 adds the installs that make them).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use common::{Client, Serve, database_url, free_port, migrate};
use core_modules::principals::{Grants, Install, Principal, Principals};
use core_modules::token::{Metrics, TokenClient, TokenFor};
use core_settings::TenantScopes as _;
use core_tenancy::TenantRegistry;
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::testing::NatsServer;
use kn_service::{Exit, Process, SignalSender, Signals, Timings};
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::TcpListener;
use uuid::Uuid;

const MODULE: &str = "sample-sync";
/// Spec p4/02 C24: the revocation marker of a suspended principal's token, within 2 s.
const MARKER_WITHIN: Duration = Duration::from_secs(2);

/// `kn serve` in this process on `port`, after `kn migrate` and `kn bootstrap` (tenant `acme`).
struct Stack {
    tdb: TestDatabase,
    nats: NatsServer,
    url: String,
    port: u16,
    config: kn::ServeConfig,
    loopback: SocketAddr,
    signals: SignalSender,
    running: tokio::task::JoinHandle<Exit>,
}

impl Stack {
    async fn start(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = TestDatabase::provision(pool, connect).await;
        let url = database_url(&tdb);
        let nats = NatsServer::start();
        let migrated = migrate(&url, &nats);
        assert!(migrated.status.success(), "{}", migrated.status);
        let port = free_port();
        common::bootstrap_with_claim_link(&url, port);
        let config = kn::config_from(common::serve_vars(&url, &nats, port)).unwrap();
        let loopback_listener = TcpListener::bind(kn::serve::LOOPBACK).await.unwrap();
        let loopback = loopback_listener.local_addr().unwrap();
        let listeners = kn::Listeners {
            loopback,
            public: kn_edge::bind(SocketAddr::from(([127, 0, 0, 1], port))).unwrap(),
            health: None,
        };
        let mut process = Process::new(kn::BUILD).timings(Timings {
            drain_delay: Duration::from_millis(200),
            shutdown_deadline: Duration::from_secs(10),
            ..Timings::default()
        });
        for service in kn::services(&config, listeners).unwrap() {
            process = process.service(service);
        }
        let readiness = process.readiness();
        let (signals, rx) = Signals::channel();
        let running = tokio::spawn(process.run(vec![loopback_listener], rx));
        let started = Instant::now();
        while !readiness.is_ready() {
            assert!(started.elapsed() < Duration::from_secs(90), "kn serve is not ready");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Self {
            tdb,
            nats,
            url,
            port,
            config,
            loopback,
            signals,
            running,
        }
    }

    async fn stop(self) {
        self.signals.send();
        assert_eq!(self.running.await.unwrap(), Exit::Clean);
    }

    fn db(&self) -> Db {
        self.tdb.db()
    }

    async fn tenant(&self) -> (TenantId, TenantScope) {
        let mut admin = self.tdb.admin().await;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM tenant WHERE slug = $1")
            .bind(common::SLUG)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        let id = TenantId::from_uuid(id).unwrap();
        let scope = TenantRegistry::new(self.db())
            .scope(id)
            .await
            .unwrap()
            .expect("the bootstrapped tenant");
        (id, scope)
    }

    /// Core's write pipeline over this database, as `kn serve` wires it for a module host write.
    async fn principals(&self) -> (Principals, core_outbox::Emitter) {
        let db = self.db();
        let tenants = TenantRegistry::new(db.clone());
        let settings = kn_core::settings::over(&db, &tenants);
        settings.load().await.unwrap();
        let registry = Arc::new(kn_core::wiring::registry().unwrap());
        let audit = kn_core::audit::outbox();
        audit.load(&db).await.unwrap();
        let emitter = core_outbox::Emitter::new(kn_outbox::Outbox::connect(&db).await.unwrap(), || None)
            .with_audit(kn_core::audit::queue(audit));
        let grants = core_authz::Grants::new(db, tenants, emitter.clone());
        let hooks = kn_core::wiring::hooks(&registry, &settings, &grants).unwrap();
        let pipeline = core_metadata::Pipeline::new(registry, Arc::new(hooks), emitter.clone());
        (Principals::new(pipeline), emitter)
    }

    /// Core's principal-token client on the outbound values `kn serve` hands core, signing with the
    /// rings `serve` filled at startup.
    async fn tokens(&self) -> TokenClient {
        let outbound = self.config.core_outbound(self.loopback).unwrap();
        let wired = outbound
            .principal_tokens
            .expect("kn serve hands core the token endpoint");
        assert_eq!(
            wired.identity_internal_url.as_str(),
            format!("http://{}/", self.loopback),
            "identity's internal routes are on the loopback listener"
        );
        assert_eq!(wired.issuer_base, common::issuer_base(self.port));
        let db = self.db();
        let field_keys =
            kn_core::config::field_keys_from(self.config.bootstrap().encryption_key.expose(), None).unwrap();
        let rings = core_modules::signing::Rings::new(db.clone(), Arc::new(field_keys));
        rings.load().await.unwrap();
        let settings = kn_core::settings::over(&db, &TenantRegistry::new(db.clone()));
        settings.load().await.unwrap();
        TokenClient::new(
            &wired.identity_internal_url,
            kn_config::Secret::new(common::INTERNAL_TOKEN.to_owned()),
            &wired.issuer_base,
            rings,
            settings,
            Metrics::global(),
        )
        .unwrap()
    }
}

/// The install of the test's principal.
fn install(id: Uuid) -> Install<'static> {
    Install {
        id,
        module_id: MODULE,
        correlation_id: None,
    }
}

/// An access token's claims, unverified (the edge verified it).
fn claims(token: &str) -> Value {
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap()
}

/// A principal for a fresh install of `acme`, holding only `API_ACCESS`, committed.
async fn create(stack: &Stack, principals: &Principals, emitter: &core_outbox::Emitter) -> (Uuid, Principal) {
    let (_, scope) = stack.tenant().await;
    let id = Uuid::now_v7();
    let db = stack.db();
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    let done = principals
        .create(&mut tx, &install(id), "Sample Sync", &Grants::default())
        .await
        .unwrap();
    emitter.outbox().commit(tx, done.pending).await.unwrap();
    (id, done.value)
}

/// A lifecycle step of slice p4/03: disable or enable the install.
#[derive(Clone, Copy, Debug)]
enum Step {
    Suspend,
    Resume,
}

/// `step` on the principal of install `id`, in its own `TenantTx`, committed with its receipts.
async fn lifecycle(
    stack: &Stack,
    life: &(Principals, core_outbox::Emitter),
    id: Uuid,
    principal: &Principal,
    step: Step,
) {
    let (principals, emitter) = life;
    let (_, scope) = stack.tenant().await;
    let db = stack.db();
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    let pending = match step {
        Step::Suspend => principals.suspend(&mut tx, &install(id), principal).await,
        Step::Resume => principals.resume(&mut tx, &install(id), principal).await,
    }
    .unwrap();
    emitter.outbox().commit(tx, pending).await.unwrap();
}

async fn mint(stack: &Stack, tokens: &TokenClient, install: Uuid, principal: &Principal) -> String {
    let (tenant, _) = stack.tenant().await;
    let token = tokens
        .token(&TokenFor {
            install,
            principal: principal.user_id,
            tenant_id: tenant.as_uuid(),
            tenant_slug: common::SLUG,
        })
        .await
        .expect("kn-identity mints the principal's token");
    token.expose().clone()
}

fn me() -> String {
    format!("/{}/api/me", common::SLUG)
}

/// `GET /acme/api/me` with `token` until `want` answers, at most `within`.
async fn until(client: &Client, token: &str, want: u16, within: Duration) -> u16 {
    let started = Instant::now();
    loop {
        let status = client.get_as(token, &me()).await.status;
        if status == want || started.elapsed() > within {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn marker(stack: &Stack, jti: &str, within: Duration) -> Option<Value> {
    let nats = kn_nats::Nats::connect(&stack.nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let bucket = nats
        .jetstream()
        .get_key_value(kn_nats::buckets::KN_REVOCATIONS.name)
        .await
        .unwrap();
    let key = format!("j.{jti}");
    let started = Instant::now();
    loop {
        if let Some(value) = bucket.get(&key).await.unwrap() {
            return Some(serde_json::from_slice(&value).unwrap());
        }
        if started.elapsed() > within {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// C22: `kn serve` hands core kn-identity's internal routes on the loopback listener and the issuer
/// base, so a principal-grant assertion signed by core's ring mints a token there; the token is an
/// access token of the `SERVICE` user that the edge forwards to core. `KN_IDENTITY_INTERNAL_URL`
/// is refused: identity is in this process.
#[sqlx::test(migrations = false)]
async fn core_mints_a_principal_token_through_the_loopback_listener(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::start(pool, connect).await;
    let mut vars = common::serve_vars(&stack.url, &stack.nats, stack.port);
    vars.push(("KN_IDENTITY_INTERNAL_URL", format!("http://{}", stack.loopback)));
    let refused = kn::config_from(vars).unwrap_err();
    assert!(
        refused
            .iter()
            .flat_map(|errors| errors.0.iter())
            .any(|e| e.variable == "KN_IDENTITY_INTERNAL_URL"),
        "{refused:?}"
    );

    let (principals, emitter) = stack.principals().await;
    let (install, principal) = create(&stack, &principals, &emitter).await;
    let tokens = stack.tokens().await;
    let token = mint(&stack, &tokens, install, &principal).await;
    let claims = claims(&token);
    assert_eq!(claims["sub"], principal.user_id.to_string());
    assert_eq!(claims["auth_method"], "service");
    assert_eq!(claims["client_id"], "kn-module-host");
    assert!(claims.get("email").is_none(), "{claims}");

    let client = Client::new(stack.port);
    let answer = client.get_as(&token, &me()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(&principal.user_id.to_string()), "{}", answer.body);
    stack.stop().await;
}

/// C24: a suspend ends the principal's tokens: kn-identity writes the token's marker within 2 s of
/// core's commit, and the edge refuses the token.
#[sqlx::test(migrations = false)]
async fn a_suspended_principals_token_is_refused_at_the_edge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::start(pool, connect).await;
    let life = stack.principals().await;
    let (install_id, principal) = create(&stack, &life.0, &life.1).await;
    let tokens = stack.tokens().await;
    let token = mint(&stack, &tokens, install_id, &principal).await;
    let client = Client::new(stack.port);
    assert_eq!(client.get_as(&token, &me()).await.status, 200);

    lifecycle(&stack, &life, install_id, &principal, Step::Suspend).await;
    let jti = claims(&token)["jti"].as_str().unwrap().to_owned();
    let found = marker(&stack, &jti, MARKER_WITHIN).await;
    assert!(
        found.is_some(),
        "no marker for the token within {MARKER_WITHIN:?} of the suspend"
    );
    assert!(found.unwrap()["revokedAtMs"].as_i64().is_some());
    assert_eq!(
        until(&client, &token, 401, MARKER_WITHIN).await,
        401,
        "the edge still serves the token"
    );
    stack.stop().await;
}

/// C24: a resume revives no token. With the marker gone (a replica that never saw it), the old
/// token is refused by the `statusChangedAt` rule: it was issued before the principal's last
/// status change. The next mint is a new token, which works.
#[sqlx::test(migrations = false)]
async fn resume_revives_no_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::start(pool, connect).await;
    let life = stack.principals().await;
    let (install_id, principal) = create(&stack, &life.0, &life.1).await;
    let tokens = stack.tokens().await;
    let old = mint(&stack, &tokens, install_id, &principal).await;
    let client = Client::new(stack.port);
    assert_eq!(client.get_as(&old, &me()).await.status, 200);
    // The edge compares `iat` with `statusChangedAt` in whole seconds (spec p1/09b X17): the
    // status changes in a later second than the old token's.
    tokio::time::sleep(Duration::from_millis(1_100)).await;

    lifecycle(&stack, &life, install_id, &principal, Step::Suspend).await;
    let jti = claims(&old)["jti"].as_str().unwrap().to_owned();
    assert!(marker(&stack, &jti, MARKER_WITHIN).await.is_some());
    assert_eq!(until(&client, &old, 401, MARKER_WITHIN).await, 401);
    lifecycle(&stack, &life, install_id, &principal, Step::Resume).await;
    let fresh = mint(&stack, &tokens, install_id, &principal).await;
    assert_ne!(fresh, old);
    assert_eq!(until(&client, &fresh, 200, Duration::from_secs(5)).await, 200);
    assert_eq!(
        client.get_as(&old, &me()).await.status,
        401,
        "the marker keeps the old token refused"
    );

    // A second replica that never saw the marker: the `statusChangedAt` rule alone refuses it.
    let nats = kn_nats::Nats::connect(&stack.nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let bucket = nats
        .jetstream()
        .get_key_value(kn_nats::buckets::KN_REVOCATIONS.name)
        .await
        .unwrap();
    bucket.purge(format!("j.{jti}")).await.unwrap();
    let second_port = free_port();
    let second = Serve::start_with_issuer(&stack.url, &stack.nats, second_port, stack.port, "warn");
    common::wait_for("the second replica", Duration::from_secs(90), || {
        common::status(second_port, "/actuator/health/readiness") == Some(200)
    });
    let replica = Client::new(second_port);
    assert_eq!(replica.get_as(&fresh, &me()).await.status, 200);
    assert_eq!(
        replica.get_as(&old, &me()).await.status,
        401,
        "a token issued before the resume stays refused without its marker"
    );
    second.stop();
    stack.stop().await;
}
