//! Integration tests: the public routes served by a real `kn_service::Process` over a migrated
//! database (core's migrations, then `identity`'s), a stub core and in-memory KV; the NATS cases
//! run a NATS 2.11 container (`kn_nats::testing::NatsServer`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::testing::TestDatabase;
use kn_db::{DbOptions, TenantId};
use reqwest::header::{HeaderMap, SET_COOKIE};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use uuid::Uuid;

use crate::claim::{self, Minter};
use crate::core_client::Principal;
use crate::oidc::signin::{Checked, check_password};
use crate::pages::{LINK_EXPIRED_TEXT, PASSWORD_SET};
use crate::store::sql;
use crate::testing::{Harness, ISSUER_BASE, Served};
use crate::web::TenantCtx;

pub(crate) const SLUG: &str = "acme";
pub(crate) const CLIENT: &str = "kelta-platform";
pub(crate) const REDIRECT: &str = "http://localhost:5173/acme/auth/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
pub(crate) const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
pub(crate) const PASSWORD: &str = "a long sign-in passphrase 7";
pub(crate) const NEW_PASSWORD: &str = "orbit lantern meadow cobalt 42";

/// One response.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) headers: HeaderMap,
    pub(crate) body: String,
}

impl Answer {
    pub(crate) fn location(&self) -> String {
        self.headers
            .get("location")
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    /// The query pairs of the `Location`.
    pub(crate) fn location_query(&self) -> BTreeMap<String, String> {
        url::Url::parse(&self.location())
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }
}

/// A browser's cookies.
#[derive(Default)]
pub(crate) struct Jar(pub(crate) BTreeMap<String, String>);

impl Jar {
    pub(crate) fn take(&mut self, answer: &Answer) {
        for value in answer.headers.get_all(SET_COOKIE) {
            let text = value.to_str().unwrap();
            let pair = text.split(';').next().unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            if text.contains("Max-Age=0") {
                self.0.remove(name);
            } else {
                self.0.insert(name.to_owned(), value.to_owned());
            }
        }
    }

    pub(crate) fn header(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub(crate) fn session(&self) -> Option<String> {
        self.0.values().find(|v| v.contains('.')).cloned()
    }
}

/// A migrated database, a harness over it with the tenant `acme`, and the routes served.
pub(crate) struct Stack {
    pub(crate) tdb: TestDatabase,
    pub(crate) h: Harness,
    pub(crate) tenant: Uuid,
    pub(crate) served: Served,
    pub(crate) http: reqwest::Client,
    /// The `X-Forwarded-Host` the edge sends with every request ([`Stack::send`]); none by default.
    pub(crate) host: Option<String>,
}

pub(crate) async fn stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    stack_with(pool, connect, Vec::new(), false).await
}

pub(crate) async fn stack_with(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    values: Vec<(&str, Value)>,
    direct_login_allowed: bool,
) -> Stack {
    stack_with_pool_max(pool, connect, values, direct_login_allowed, None).await
}

pub(crate) async fn stack_with_pool_max(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    values: Vec<(&str, Value)>,
    direct_login_allowed: bool,
    pool_max: Option<u32>,
) -> Stack {
    stack_with_notify(pool, connect, values, direct_login_allowed, pool_max, None).await
}

/// A `sqlx::test` database with the role contract and core's and kn-identity's schemas at head (no
/// steps, so no package content): a copy of one template per Postgres server and set of
/// migrations, migrated once by the first test. Copies share the template's app role, so a test
/// must not alter it.
async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let sets = [kn_core::schema::migrations(), crate::migrate::migrations()];
    let fingerprint = kn_db::testing::migrations_fingerprint(&sets, "kn-identity schemas");
    TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| {
        if let Err(e) = kn_db::migrate::run(&tdb.database(), &sets, &[], &DbOptions::default()).await {
            panic!("migrate: {}", e.lines().join("\n"));
        }
    })
    .await
}

pub(crate) async fn stack_with_notify(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    values: Vec<(&str, Value)>,
    direct_login_allowed: bool,
    pool_max: Option<u32>,
    notify: Option<crate::delivery::notify::Client>,
) -> Stack {
    stack_at(
        ISSUER_BASE,
        pool,
        connect,
        values,
        direct_login_allowed,
        pool_max,
        notify,
    )
    .await
}

/// [`stack_with_notify`] with the issuer base `issuer`.
pub(crate) async fn stack_at(
    issuer: &str,
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    values: Vec<(&str, Value)>,
    direct_login_allowed: bool,
    pool_max: Option<u32>,
    notify: Option<crate::delivery::notify::Client>,
) -> Stack {
    let tdb = migrated(pool, connect).await;
    let db = if let Some(pool_max) = pool_max {
        let mut database = tdb.database();
        database.pool_max = pool_max;
        kn_db::Db::connect(&database, DbOptions::default()).unwrap()
    } else {
        tdb.db()
    };
    let h = crate::testing::harness_at(issuer, db, values, direct_login_allowed, notify).await;
    let tenant = Uuid::now_v7();
    let mut admin = tdb.admin().await;
    sqlx::query(
        "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
         VALUES ($1, $2, 'Acme', 'PROFESSIONAL', 'ACTIVE', now())",
    )
    .bind(tenant)
    .bind(SLUG)
    .execute(&mut admin)
    .await
    .unwrap();
    h.core.put_tenant(tenant, SLUG);
    h.state.tenants.load().await.unwrap();
    h.state.outbox.load(&h.state.db).await.unwrap();
    h.state.audit.outbox().load(&h.state.db).await.unwrap();
    h.core
        .enable_security_fixture(h.state.db.clone(), Duration::from_secs(30));
    let served = Served::start(h.state.clone()).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    Stack {
        tdb,
        h,
        tenant,
        served,
        http,
        host: None,
    }
}

impl Stack {
    /// A user in the database and in core.
    pub(crate) async fn user(&self, email: &str) -> Principal {
        self.user_with_kind(email, "INTERNAL").await
    }
    /// Create the immutable user classification at source; never mutate it as a test bypass.
    pub(crate) async fn user_with_kind(&self, email: &str, kind: &str) -> Principal {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO platform_user (id, tenant_id, email, user_type, status, updated_at) \
             VALUES ($1, $2, $3, $4, 'ACTIVE', now())",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(email)
        .bind(kind)
        .execute(&mut admin)
        .await
        .unwrap();
        let mut user = self.h.core.put_user(self.tenant, id, email);
        user.user_type = kind.to_owned();
        self.h.core.put_principal(user.clone());
        user
    }

    /// A module install's `ACTIVE` `SERVICE` principal in the database and in core: no email
    /// (kn-dev spec p4/02 C14).
    pub(crate) async fn service_user(&self) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO platform_user (id, tenant_id, user_type, status, updated_at) \
             VALUES ($1, $2, 'SERVICE', 'ACTIVE', now())",
        )
        .bind(id)
        .bind(self.tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        self.h.core.put_service(self.tenant, id);
        id
    }

    pub(crate) fn tenant_id(&self) -> TenantId {
        TenantId::from_uuid(self.tenant).unwrap()
    }

    /// A user with an argon2id password.
    pub(crate) async fn user_with_password(&self, email: &str, password: &str) -> Principal {
        let user = self.user(email).await;
        let values = self.h.state.settings.platform();
        let hash = self
            .h
            .state
            .hasher
            .hash(Secret::new(password.to_owned()), values.argon2(), values.hash_queue())
            .await
            .unwrap()
            .unwrap();
        self.store_hash(user.user_id, &hash).await;
        user
    }

    pub(crate) async fn store_hash(&self, user: Uuid, hash: &Secret<String>) {
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&crate::store::scope(self.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        assert!(
            sql::insert_credential(&mut tx, user, hash, sql::Standing::Chosen)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
    }

    pub(crate) async fn credential(&self, user: Uuid) -> Option<sql::Credential> {
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&crate::store::scope(self.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let credential = sql::credential(&mut tx, user).await.unwrap();
        tx.commit().await.unwrap();
        credential
    }

    /// One request through the process, with the edge's assertion for `sub`.
    pub(crate) async fn send(
        &self,
        method: &str,
        path: &str,
        sub: Option<Uuid>,
        headers: &[(&str, String)],
        body: Option<(&str, String)>,
    ) -> Answer {
        let url = format!("http://{}{path}", self.served.addr);
        let mut request = self
            .http
            .request(method.parse().unwrap(), &url)
            .header("kn-assertion", self.h.assertion(self.tenant, sub, method, path));
        if let Some(host) = &self.host {
            request = request.header("x-forwarded-host", host);
        }
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if let Some((content_type, body)) = body {
            request = request.header("content-type", content_type).body(body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response.text().await.unwrap();
        Answer { status, headers, body }
    }

    pub(crate) async fn form(&self, path: &str, jar: &Jar, pairs: &[(&str, &str)]) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        self.send(
            "POST",
            path,
            None,
            &[("cookie", jar.header()), ("origin", self.h.state.issuer.origin())],
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    pub(crate) fn authorize_path(extra: &[(&str, &str)]) -> String {
        let mut pairs = vec![
            ("response_type", "code"),
            ("client_id", CLIENT),
            ("redirect_uri", REDIRECT),
            ("scope", "openid profile email"),
            ("state", "s1"),
            ("nonce", "n1"),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
        ];
        pairs.extend_from_slice(extra);
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        format!("/{SLUG}/oauth2/authorize?{query}")
    }

    /// `GET authorize` with the jar's cookies.
    pub(crate) async fn authorize(&self, jar: &mut Jar) -> Answer {
        self.authorize_with(jar, &[]).await
    }

    /// `GET authorize` with the jar's cookies and `extra` parameters.
    pub(crate) async fn authorize_with(&self, jar: &mut Jar, extra: &[(&str, &str)]) -> Answer {
        let answer = self
            .send(
                "GET",
                &Self::authorize_path(extra),
                None,
                &[("cookie", jar.header())],
                None,
            )
            .await;
        jar.take(&answer);
        answer
    }

    /// Authorize, then the sign-in form posted with `password`: the form post's answer.
    pub(crate) async fn sign_in(&self, jar: &mut Jar, email: &str, password: &str) -> Answer {
        self.sign_in_with(jar, email, password, &[]).await
    }

    /// [`Self::sign_in`] with `extra` authorization parameters.
    pub(crate) async fn sign_in_with(
        &self,
        jar: &mut Jar,
        email: &str,
        password: &str,
        extra: &[(&str, &str)],
    ) -> Answer {
        let answer = self.authorize_with(jar, extra).await;
        assert_eq!(answer.status, 302, "{}", answer.body);
        let login = answer
            .location()
            .strip_prefix(self.h.state.issuer.as_str())
            .unwrap()
            .to_owned();
        let auth_request = answer.location_query()["auth_request"].clone();
        let page = self.send("GET", &login, None, &[("cookie", jar.header())], None).await;
        assert_eq!(page.status, 200, "{}", page.body);
        let posted = self
            .form(
                &format!("/{SLUG}/login"),
                jar,
                &[
                    ("auth_request", &auth_request),
                    ("authorize_url", &Self::authorize_path(extra)),
                    ("username", email),
                    ("password", password),
                ],
            )
            .await;
        jar.take(&posted);
        posted
    }

    /// A code for `email` (signs in through the form).
    pub(crate) async fn code(&self, jar: &mut Jar, email: &str) -> String {
        let posted = self.sign_in(jar, email, PASSWORD).await;
        assert_eq!(posted.status, 303, "{}", posted.body);
        posted.location_query()["code"].clone()
    }

    pub(crate) async fn redeem(&self, code: &str) -> Answer {
        self.form(
            &format!("/{SLUG}/oauth2/token"),
            &Jar::default(),
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", REDIRECT),
                ("client_id", CLIENT),
                ("code_verifier", VERIFIER),
            ],
        )
        .await
    }

    pub(crate) async fn userinfo(&self, access_token: &str) -> Answer {
        self.send(
            "GET",
            &format!("/{SLUG}/userinfo"),
            None,
            &[("authorization", format!("Bearer {access_token}"))],
            None,
        )
        .await
    }

    /// A tenant context as a handler gets it.
    pub(crate) fn ctx(&self) -> TenantCtx {
        let path = format!("/{SLUG}/login");
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "kn-assertion",
            self.h.assertion(self.tenant, None, "POST", &path).parse().unwrap(),
        );
        crate::web::resolve(
            &self.h.state,
            &headers,
            &axum::http::Method::POST,
            &path.parse().unwrap(),
            SLUG,
        )
        .unwrap()
    }

    /// One sign-in check; a proof is committed, as a sign-in commits it after writing the
    /// session.
    pub(crate) async fn check(&self, login: &str, password: &str) -> Check {
        let values = self.h.state.settings.tenant(self.tenant_id()).await.unwrap();
        let attempt = crate::audit::attempt::admitted(&self.h.state, &self.ctx()).await;
        // The password row of the stub core's current sign-in data, as the form reads it.
        // A failed read (a test of core's outage) keeps the seeded row: the check's own lookup
        // then meets the outage.
        let method = match crate::core_client::CoreApi::sign_in_data(
            &*self.h.core,
            self.tenant,
            crate::core_client::sign_in::Query::default(),
            &[],
        )
        .await
        {
            Ok(data) => data.password_method().cloned(),
            Err(_) => Some(crate::core_client::sign_in::SignInMethod::seeded_password()),
        };
        let how = crate::oidc::signin::SignInHow {
            client_id: "kelta-platform",
            method: crate::oidc::signin::PASSWORD,
            password_method: method.as_ref(),
            federation: None,
            assignment: None,
        };
        let checked = check_password(
            &self.h.state,
            &attempt,
            &self.ctx(),
            &values,
            login,
            Secret::new(password.to_owned()),
            how,
        )
        .await;
        match checked {
            Checked::Ok(_, proven) => {
                let proven = *proven;
                proven.audit.commit(&self.h.state.audit, proven.tx).await.unwrap();
                Check::Ok
            }
            Checked::MustChange(..) => Check::MustChange,
            Checked::Step(..) => Check::Step,
            Checked::Failed | Checked::NotOffered => Check::Failed,
            Checked::Limited(_) => Check::Unavailable,
            Checked::Unavailable => Check::Unavailable,
        }
    }

    pub(crate) async fn mint(&self, caller: Uuid, target: Uuid) -> Answer {
        let body = json!({ "data": { "type": "claim-links", "attributes": { "userId": crate::wire::wire(crate::wire::USER, target) } } });
        self.send(
            "POST",
            &format!("/{SLUG}/claim-links"),
            Some(caller),
            &[],
            Some(("application/vnd.api+json", body.to_string())),
        )
        .await
    }

    pub(crate) async fn claim(&self, token: &str, password: &str) -> Answer {
        self.form(
            &format!("/{SLUG}/claim"),
            &Jar::default(),
            &[
                ("token", token),
                ("newPassword", password),
                ("confirmPassword", password),
            ],
        )
        .await
    }

    /// A tenant admin who may mint.
    pub(crate) async fn admin_caller(&self) -> Principal {
        let mut caller = self.user("admin@example.test").await;
        let profile = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO profile(id,tenant_id,name,updated_at) VALUES($1,$2,'Manager fixture',clock_timestamp())",
        )
        .bind(profile)
        .bind(self.tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        // Kn-core spec p9/01 C2: only the root assignment's projection writes `profile_id`; this
        // fixture writes the projection itself.
        sqlx::query("SET kn.profile_projection = 'on'")
            .execute(&mut admin)
            .await
            .unwrap();
        sqlx::query("UPDATE platform_user SET profile_id=$2,updated_at=clock_timestamp() WHERE id=$1")
            .bind(caller.user_id)
            .bind(profile)
            .execute(&mut admin)
            .await
            .unwrap();
        caller.profile_id = Some(profile);
        caller.system_permissions = vec![claim::MANAGE_USERS.to_owned()];
        self.h.core.put_principal(caller.clone());
        caller
    }

    pub(crate) async fn open_links(&self, user: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT count(*) FROM identity.claim_link WHERE user_id = $1 AND redeemed_at IS NULL AND revoked_at IS NULL",
        )
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }
}

/// Spec p1/09b helpers: sessions, end-session and the sweeps (`it/sessions.rs`,
/// `it/logout.rs`, `it/sweeps.rs`).
impl Stack {
    /// Signs `email` in through the form in `jar` and redeems the code: the token answer, and a
    /// jar with the refresh cookie the answer set.
    pub(crate) async fn tokens(&self, jar: &mut Jar, email: &str) -> (Value, Jar) {
        let code = self.code(jar, email).await;
        let answer = self.redeem(&code).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let mut refresh = Jar::default();
        refresh.take(&answer);
        (answer.json(), refresh)
    }

    /// A refresh with the refresh cookie in `refresh` (the platform SPA's way).
    pub(crate) async fn refresh(&self, refresh: &mut Jar) -> Answer {
        let answer = self
            .form(
                &format!("/{SLUG}/oauth2/token"),
                refresh,
                &[("grant_type", "refresh_token"), ("client_id", CLIENT)],
            )
            .await;
        refresh.take(&answer);
        answer
    }

    /// `GET` (query) or `POST` (form) `I/connect/logout` with `jar`'s cookies; the jar takes the
    /// answer's cookies.
    pub(crate) async fn end_session(&self, jar: &mut Jar, method: &str, pairs: &[(&str, &str)]) -> Answer {
        let encoded = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let answer = if method == "GET" {
            self.send(
                "GET",
                &format!("/{SLUG}/connect/logout?{encoded}"),
                None,
                &[("cookie", jar.header())],
                None,
            )
            .await
        } else {
            self.send(
                "POST",
                &format!("/{SLUG}/connect/logout"),
                None,
                &[("cookie", jar.header())],
                Some(("application/x-www-form-urlencoded", encoded)),
            )
            .await
        };
        jar.take(&answer);
        answer
    }

    /// The KV key of the session in `jar`.
    pub(crate) fn session_key_of(&self, user: Uuid, jar: &Jar) -> String {
        let id = jar.session().unwrap().split_once('.').unwrap().1.to_owned();
        crate::session::session_key(self.tenant, user, &id)
    }

    /// Whether `key` still holds a session value (any idle state).
    pub(crate) async fn has_session(&self, key: &str) -> bool {
        self.h
            .state
            .kv
            .read::<crate::session::Session>(crate::store::kv::Bucket::Sessions, key, Timestamp::now())
            .await
            .unwrap()
            .is_some()
    }

    /// The user's unrevoked grants.
    pub(crate) async fn live_grants(&self, user: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM identity.grant WHERE user_id = $1 AND revoked_at IS NULL")
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The revoke reasons of the user's revoked grants.
    pub(crate) async fn revoke_reasons(&self, user: Uuid) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT revoke_reason FROM identity.grant WHERE user_id = $1 AND revoked_at IS NOT NULL ORDER BY id",
        )
        .bind(user)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// Waits until `waiters` transactions of this test database wait for an advisory lock.
    /// Purges a session the way every ending path does: `session::purge` under the user lock.
    pub(crate) async fn purge_session(&self, user: Uuid, key: &str) {
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&crate::store::scope(self.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let lock = sql::lock_user(&mut tx, user).await.unwrap();
        crate::session::purge(&self.h.state.kv, &tx, &lock, key).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// Cancels the statements waiting on an advisory lock once `waiters` wait: each waiting
    /// call fails as a database error would.
    pub(crate) async fn cancel_lock_waiters(&self, waiters: i64) {
        self.wait_for_lock_waiters(waiters).await;
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "SELECT pg_cancel_backend(pid) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted \
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .execute(&mut admin)
        .await
        .unwrap();
    }

    pub(crate) async fn wait_for_lock_waiters(&self, waiters: i64) {
        let mut admin = self.tdb.admin().await;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted \
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .fetch_one(&mut admin)
            .await
            .unwrap();
            if waiting >= waiters {
                return;
            }
            assert!(Instant::now() < deadline, "{waiting} of {waiters} lock waiters");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// A sign-in check's outcome in a test ([`Stack::check`]).
#[derive(Debug)]
pub(crate) enum Check {
    Ok,
    MustChange,
    /// A second factor is due (kn-dev spec p5/05).
    Step,
    Failed,
    Unavailable,
}

/// A grant seeded the way code redemption writes one: its id, its access token (and `jti`),
/// its ID token, and its refresh token for a client with `refreshTokens`.
pub(crate) struct Seeded {
    pub(crate) grant: Uuid,
    pub(crate) jti: Uuid,
    pub(crate) access: String,
    pub(crate) id_token: String,
    pub(crate) refresh: Option<String>,
}

/// One `identity.outbox` row, as kn-identity's relay would publish it.
#[derive(Debug)]
pub(crate) struct Queued {
    subject: String,
    headers: Value,
    payload: Value,
}

/// One `identity.grant_token` row (times in epoch microseconds, the database clock).
#[derive(Debug)]
pub(crate) struct TokenRow {
    generation: i32,
    jti: Uuid,
    access_expires_us: i64,
    refresh_expires_us: Option<i64>,
    rotated: bool,
    created_us: i64,
}

/// The claims of a JWT, unverified.
fn claims_of(token: &str) -> Value {
    let part = token.split('.').nth(1).unwrap();
    serde_json::from_slice(&crate::util::b64url_decode(part).unwrap()).unwrap()
}

/// Spec p1/09b helpers: refresh, revocation and kn-identity's outbox (`it/refresh.rs`,
/// `it/revoke.rs`, `it/outbox.rs`, `it/store.rs`).
impl Stack {
    /// A grant of `client_id` for `user`, written as code redemption writes one (generation 0,
    /// under the user lock, `iat` on the transaction's clock), for a client the form flow of
    /// these tests does not reach.
    pub(crate) async fn seed_grant(&self, user: &Principal, client_id: &str, sid: Option<Uuid>) -> Seeded {
        self.seed_grant_with(user, client_id, sid, sql::DeviceFields::default())
            .await
    }

    /// [`Stack::seed_grant`] with a grant's device fields (kn-dev spec p8/03 R6, R12).
    pub(crate) async fn seed_grant_with(
        &self,
        user: &Principal,
        client_id: &str,
        sid: Option<Uuid>,
        device: sql::DeviceFields<'_>,
    ) -> Seeded {
        let values = self.h.state.settings.tenant(self.tenant_id()).await.unwrap();
        // A platform client, or one of the tenant's connected apps (kn-dev spec p5/08).
        let client = values
            .client(client_id)
            .or_else(|| self.h.state.connected_apps.client(self.tenant, client_id))
            .unwrap();
        let scope = client.scopes.clone();
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&crate::store::scope(self.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let issued_at = sql::now(&mut tx).await.unwrap();
        let subject = crate::oidc::claims::Subject {
            user_id: user.user_id,
            email: user.email.clone(),
            profile_id: user.profile_id,
            profile_name: user.profile_name.clone(),
            user_type: user.user_type.clone(),
            display_name: user.name().to_owned(),
            email_verified: false,
            binding: Some(crate::testing::root_pick(self.tenant, user.user_id)),
        };
        let issuer = format!("{ISSUER_BASE}/{SLUG}");
        let tokens = crate::oidc::claims::issue(
            &self.h.state.keys,
            &crate::oidc::claims::Issue {
                issuer: &issuer,
                tenant_id: self.tenant,
                client: &client,
                scope: &scope,
                subject: &subject,
                auth_time: issued_at,
                nonce: Some("n1"),
                sid,
                acr: None,
                amr: &[],
                issued_at,
            },
        );
        let refresh = client.refresh_tokens.then(|| {
            let (expires_at, family) = crate::oidc::refresh::lifetimes(&values, issued_at, None);
            (crate::oidc::refresh::new_token(), expires_at, family)
        });
        let grant = Uuid::now_v7();
        sql::insert_grant(
            &mut tx,
            &lock,
            &sql::NewGrant {
                id: grant,
                client_id,
                session_sid: sid,
                code_hash: None,
                scope: &scope,
                auth_time: issued_at,
                acr: None,
                amr: &[],
                access_jti: tokens.access_jti,
                access_expires_at: tokens.access_expires_at,
                device,
                refresh: refresh.as_ref().map(|(token, expires_at, family)| sql::NewRefresh {
                    hash: Secret::new(*token.hash.expose()),
                    expires_at: *expires_at,
                    family_expires_at: *family,
                }),
                binding: crate::testing::root_bound(self.tenant, user.user_id),
                sign_in_method: None,
                method: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Seeded {
            grant,
            jti: tokens.access_jti,
            access: tokens.access_token,
            id_token: tokens.id_token,
            refresh: refresh.map(|(token, ..)| token.value.expose().clone()),
        }
    }

    /// A refresh of a client that keeps its refresh token in the body.
    pub(crate) async fn refresh_body(&self, client_id: &str, token: &str, scope: Option<&str>) -> Answer {
        let mut pairs = vec![
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", token),
        ];
        if let Some(scope) = scope {
            pairs.push(("scope", scope));
        }
        self.form(&format!("/{SLUG}/oauth2/token"), &Jar::default(), &pairs)
            .await
    }

    /// `POST I/oauth2/revoke` with `pairs`, the issuer's `Origin` and `headers`.
    pub(crate) async fn revoke_with(&self, pairs: &[(&str, &str)], headers: &[(&str, String)]) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let mut all = vec![("origin", ISSUER_BASE.to_owned())];
        all.extend(headers.iter().cloned());
        self.send(
            "POST",
            &format!("/{SLUG}/oauth2/revoke"),
            None,
            &all,
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    /// Every row waiting in kn-identity's outbox, oldest first.
    pub(crate) async fn queued(&self) -> Vec<Queued> {
        let mut admin = self.tdb.admin().await;
        let rows: Vec<(String, String, Vec<u8>)> =
            sqlx::query_as("SELECT kind, headers::text, payload FROM identity.outbox ORDER BY seq")
                .fetch_all(&mut admin)
                .await
                .unwrap();
        rows.into_iter()
            .map(|(subject, headers, payload)| Queued {
                subject,
                headers: serde_json::from_str(&headers).unwrap(),
                payload: serde_json::from_slice(&payload).unwrap(),
            })
            .collect()
    }

    /// The subjects of the markers waiting in kn-identity's outbox, sorted.
    pub(crate) async fn marker_subjects(&self) -> Vec<String> {
        let mut subjects: Vec<String> = self.queued().await.into_iter().map(|q| q.subject).collect();
        subjects.sort();
        subjects
    }

    /// The tokens of `grant`, oldest first.
    pub(crate) async fn token_rows(&self, grant: Uuid) -> Vec<TokenRow> {
        let mut admin = self.tdb.admin().await;
        let rows: Vec<(i32, Uuid, i64, Option<i64>, bool, i64)> = sqlx::query_as(
            "SELECT generation, access_jti, (extract(epoch FROM access_expires_at) * 1000000)::bigint, \
             (extract(epoch FROM refresh_expires_at) * 1000000)::bigint, rotated_at IS NOT NULL, \
             (extract(epoch FROM created_at) * 1000000)::bigint \
             FROM identity.grant_token WHERE grant_id = $1 ORDER BY generation",
        )
        .bind(grant)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        rows.into_iter()
            .map(
                |(generation, jti, access_expires_us, refresh_expires_us, rotated, created_us)| TokenRow {
                    generation,
                    jti,
                    access_expires_us,
                    refresh_expires_us,
                    rotated,
                    created_us,
                },
            )
            .collect()
    }

    /// The user's only grant.
    pub(crate) async fn grant_of(&self, user: Uuid) -> Uuid {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM identity.grant WHERE user_id = $1")
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// `(expires_at, refresh_expires_at)` of a grant, in epoch microseconds.
    pub(crate) async fn grant_times(&self, grant: Uuid) -> (i64, Option<i64>) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT (extract(epoch FROM expires_at) * 1000000)::bigint, \
             (extract(epoch FROM refresh_expires_at) * 1000000)::bigint FROM identity.grant WHERE id = $1",
        )
        .bind(grant)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }
}

/// The access token of a token answer.
fn access_of(tokens: &Value) -> String {
    tokens["access_token"].as_str().unwrap().to_owned()
}

/// The `$KV.KN_REVOCATIONS.j.<jti>` subject of an access token's marker.
fn marker_subject(jti: Uuid) -> String {
    format!("$KV.KN_REVOCATIONS.j.{jti}")
}

mod assignments;
mod audit;
mod bearer;
mod bind;
mod branding;
mod connected_apps;
mod consent;
pub(crate) mod delivery;
mod device;
mod direct;
mod dpop;
mod federation;
mod headless;
pub(crate) mod hosts;
mod id_token;
mod impersonation;
mod logout;
mod mfa;
mod oauth_resources;
mod outbox;
pub(crate) mod password;
pub(crate) mod picker;
mod portal;
mod provisioning;
mod recovery;
mod refresh;
mod revoke;
mod routes;
pub(crate) mod secrets;
mod sessions;
mod sign_in;
mod sign_in_methods;
mod store;
mod sweeps;
pub(crate) mod switch;
mod token;

fn token_of(minted: &Answer) -> String {
    let url = minted.json()["data"]["attributes"]["url"].as_str().unwrap().to_owned();
    url.split_once('#').unwrap().1.to_owned()
}

/// Every field value of every event and span, as text.
#[derive(Clone, Default)]
pub(crate) struct Captured(pub(crate) Arc<Mutex<Vec<String>>>);

struct Fields<'a>(&'a mut Vec<String>);

impl Visit for Fields<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.push(format!("{}={value}", field.name()));
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.push(format!("{}={value:?}", field.name()));
    }
}

impl<S: tracing::Subscriber> Layer<S> for Captured {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut lines = Vec::new();
        event.record(&mut Fields(&mut lines));
        self.0.lock().unwrap().extend(lines);
    }
    fn on_new_span(&self, attrs: &tracing::span::Attributes<'_>, _: &tracing::span::Id, _: Context<'_, S>) {
        let mut lines = Vec::new();
        attrs.record(&mut Fields(&mut lines));
        self.0.lock().unwrap().extend(lines);
    }
    fn on_record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>, _: Context<'_, S>) {
        let mut lines = Vec::new();
        values.record(&mut Fields(&mut lines));
        self.0.lock().unwrap().extend(lines);
    }
}

/// R2, R14, R19, R20 and finding 18: a sign-in, the token exchange and userinfo; a claim and a
/// direct login; no value listed under Secrets reaches `tracing`.
#[sqlx::test(migrations = false)]
async fn full_flow_and_no_secret_reaches_tracing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    // tracing caches each callsite's interest. With one registered dispatcher it asks only the
    // registering thread's default, so a callsite another test thread hits first would be
    // cached as `never`. A second (no-op) dispatcher makes every registration ask both.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        true,
    )
    .await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    s.h.core
        .set_names(s.tenant, user.user_id, Some("Ada"), Some("Lovelace"));
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let query = posted.location_query();
    assert_eq!(query["state"], "s1");
    assert_eq!(query["iss"], format!("{ISSUER_BASE}/{SLUG}"));
    let cookie = posted.headers.get(SET_COOKIE).unwrap().to_str().unwrap().to_owned();
    assert!(
        cookie.starts_with(&format!("__Host-kelta_auth_session-{}=", s.tenant)),
        "{cookie}"
    );
    assert!(cookie.contains("Secure") && cookie.contains("SameSite=Lax") && cookie.contains("Path=/"));
    let code = query["code"].clone();
    let tokens = s.redeem(&code).await;
    assert_eq!(tokens.status, 200, "{}", tokens.body);
    assert_eq!(tokens.headers["cache-control"], "no-store");
    let tokens = tokens.json();
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let id_token = tokens["id_token"].as_str().unwrap().to_owned();
    let info = s.userinfo(&access).await;
    assert_eq!(info.status, 200, "{}", info.body);
    assert_eq!(info.json()["sub"], json!(user.user_id));
    assert_eq!(info.json()["email"], "ada@example.test");
    // Claim decisions (Craig 2026-11-01): `email_verified` and the `profile` claims Kelta holds.
    assert_eq!(info.json()["email_verified"], json!(false));
    assert_eq!(info.json()["given_name"], "Ada");
    assert_eq!(info.json()["family_name"], "Lovelace");
    assert!(info.json()["updated_at"].is_i64(), "{}", info.body);
    // The SPA client's `idTokenClaims` keep today's 7 in its ID token (R17).
    let id_claims = claims_of(&id_token);
    for name in ["email", "name", "preferred_username", "tenant_id", "user_type"] {
        assert!(id_claims.get(name).is_some(), "{name}");
    }
    assert_eq!(s.h.core.logins(), vec![(s.tenant, user.user_id)]);

    // A claim.
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let minted = s.mint(caller.user_id, target.user_id).await;
    assert_eq!(minted.status, 201, "{}", minted.body);
    let claim_token = token_of(&minted);
    let claimed = s.claim(&claim_token, NEW_PASSWORD).await;
    assert_eq!(claimed.status, 200, "{}", claimed.body);
    assert!(claimed.body.contains(PASSWORD_SET.en()));

    // A direct login.
    let direct = s
        .send(
            "POST",
            &format!("/{SLUG}/auth/direct-login"),
            None,
            &[],
            Some((
                "application/json",
                json!({ "username": "grace@example.test", "password": NEW_PASSWORD }).to_string(),
            )),
        )
        .await;
    assert_eq!(direct.status, 200, "{}", direct.body);
    let direct_access = direct.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(
        s.userinfo(&direct_access).await.status,
        200,
        "direct login records a grant"
    );

    let session_id = jar.session().unwrap().split_once('.').unwrap().1.to_owned();
    let private_d = serde_json::from_str::<Value>(&crate::keys::testing::jwk_set()).unwrap()["keys"][0]["d"]
        .as_str()
        .unwrap()
        .to_owned();
    let secrets = [
        PASSWORD.to_owned(),
        NEW_PASSWORD.to_owned(),
        code,
        access,
        id_token,
        direct_access,
        session_id,
        claim_token,
        private_d,
        crate::testing::INTERNAL_TOKEN.to_owned(),
    ];
    s.served.stop().await;
    let lines = captured.0.lock().unwrap().clone();
    assert!(lines.len() > 10, "the capture saw the flow: {}", lines.len());
    for line in &lines {
        for secret in &secrets {
            assert!(!line.contains(secret.as_str()), "a secret reached tracing: {line}");
        }
    }
}

/// The seeded clients, with the SPA's `idTokenClaims` emptied.
fn clients_without_id_token_claims() -> Value {
    let file: Value = serde_json::from_str(crate::settings::DEFINITIONS_JSON).unwrap();
    let mut clients = file["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "identity.clients")
        .unwrap()["default"]
        .clone();
    for client in clients.as_array_mut().unwrap() {
        client["idTokenClaims"] = json!([]);
    }
    clients
}

/// C12 and the claim decisions (Craig 2026-11-01), end to end: with scope `openid profile email`
/// and a client without `idTokenClaims`, the code-flow ID token has no scope claim and userinfo
/// serves them. A `claims` parameter asking for `acr` and `name` changes neither: the parameter
/// is not supported.
#[sqlx::test(migrations = false)]
async fn scope_claims_come_from_userinfo_not_the_id_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.clients", clients_without_id_token_claims())],
        false,
    )
    .await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let claims = r#"{"id_token":{"acr":{"essential":true},"name":null},"userinfo":{"name":{"essential":true}}}"#;
    let posted = s
        .sign_in_with(&mut Jar::default(), "ada@example.test", PASSWORD, &[("claims", claims)])
        .await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let tokens = s.redeem(&posted.location_query()["code"]).await;
    assert_eq!(tokens.status, 200, "{}", tokens.body);
    let tokens = tokens.json();
    let id = claims_of(tokens["id_token"].as_str().unwrap());
    for name in [
        "email",
        "email_verified",
        "name",
        "given_name",
        "family_name",
        "preferred_username",
        "updated_at",
        "tenant_id",
        "profile_id",
        "profile_name",
        "user_type",
        "acr",
    ] {
        assert!(id.get(name).is_none(), "{name} in the ID token: {id}");
    }
    let info = s.userinfo(tokens["access_token"].as_str().unwrap()).await;
    assert_eq!(info.status, 200, "{}", info.body);
    let info = info.json();
    assert_eq!(info["email"], "ada@example.test");
    assert_eq!(info["email_verified"], json!(false));
    assert_eq!(info["preferred_username"], "ada@example.test");
    assert!(info["name"].is_string() && info["updated_at"].is_i64(), "{info}");
    assert!(info.get("given_name").is_none(), "no first name held: {info}");
}

/// C13, spec 09b X5: reusing a code revokes its grant; the first access token stops working.
#[sqlx::test(migrations = false)]
async fn code_reuse_revokes_the_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let first = s.redeem(&code).await;
    assert_eq!(first.status, 200);
    let access = first.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(s.userinfo(&access).await.status, 200);
    let second = s.redeem(&code).await;
    assert_eq!(second.status, 400);
    assert_eq!(second.json()["error"], "invalid_grant");
    let info = s.userinfo(&access).await;
    assert_eq!(info.status, 401);
    assert_eq!(info.headers["www-authenticate"], r#"Bearer error="invalid_token""#);
}

/// Spec 09b finding 10: two redemptions of one code race; one wins, then both end.
#[sqlx::test(migrations = false)]
async fn concurrent_redemptions_one_wins_then_both_end(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let (a, b) = tokio::join!(s.redeem(&code), s.redeem(&code));
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "{} / {}", a.body, b.body);
    let winner = if a.status == 200 { a } else { b };
    let access = winner.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(
        s.userinfo(&access).await.status,
        401,
        "the reuse revoked the winner's grant"
    );
    // Spec 09b C11: the winner's refresh cookie is dead too.
    let mut refresh = Jar::default();
    refresh.take(&winner);
    let refreshed = s.refresh(&mut refresh).await;
    assert_eq!(refreshed.status, 400, "{}", refreshed.body);
    assert_eq!(refreshed.json()["error"], "invalid_grant");
}

/// Spec 09b finding 1: a code whose session was purged is `invalid_grant`.
#[sqlx::test(migrations = false)]
async fn code_from_a_purged_session_is_invalid_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let code = s.code(&mut jar, "ada@example.test").await;
    let session_id = jar.session().unwrap().split_once('.').unwrap().1.to_owned();
    let key = crate::session::session_key(s.tenant, user.user_id, &session_id);
    s.purge_session(user.user_id, &key).await;
    let answer = s.redeem(&code).await;
    assert_eq!(answer.status, 400);
    assert_eq!(answer.json()["error"], "invalid_grant");
}

/// Spec 09b finding 2: a user who stopped being `ACTIVE` after the code gets no tokens, and the
/// session is purged.
#[sqlx::test(migrations = false)]
async fn user_check_failure_at_redemption_purges_and_is_invalid_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let code = s.code(&mut jar, "ada@example.test").await;
    s.h.core
        .change_principal(s.tenant, user.user_id, |p| p.status = "INACTIVE".to_owned());
    let answer = s.redeem(&code).await;
    assert_eq!(answer.json()["error"], "invalid_grant");
    let session_id = jar.session().unwrap().split_once('.').unwrap().1.to_owned();
    let key = crate::session::session_key(s.tenant, user.user_id, &session_id);
    let read =
        s.h.state
            .kv
            .read::<crate::session::Session>(crate::store::kv::Bucket::Sessions, &key, Timestamp::now())
            .await
            .unwrap();
    assert!(read.is_none(), "the session is purged");
}

/// Finding 3, spec 09b X17: a session older than the user's status change gets the form again,
/// not a code.
#[sqlx::test(migrations = false)]
async fn session_older_than_status_change_gets_no_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    s.code(&mut jar, "ada@example.test").await;
    let again = s.authorize(&mut jar).await;
    assert_eq!(again.status, 302);
    assert!(
        again.location().starts_with(REDIRECT),
        "a live session gets a code at once"
    );
    tokio::time::sleep(Duration::from_millis(5)).await;
    s.h.core.change_principal(s.tenant, user.user_id, |_| {});
    let after = s.authorize(&mut jar).await;
    assert_eq!(after.status, 302);
    assert!(
        after.location().starts_with(&format!("{ISSUER_BASE}/{SLUG}/login")),
        "{}",
        after.location()
    );
}

/// Spec 09b X17: a grant older than the user's status change is refused at userinfo.
#[sqlx::test(migrations = false)]
async fn grant_older_than_status_change_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let access = s.redeem(&code).await.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(s.userinfo(&access).await.status, 200);
    tokio::time::sleep(Duration::from_millis(5)).await;
    s.h.core.change_principal(s.tenant, user.user_id, |_| {});
    assert_eq!(s.userinfo(&access).await.status, 401);
}

/// Spec 09b X5: a well-signed token whose `jti` names no grant is refused.
#[sqlx::test(migrations = false)]
async fn unknown_jti_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let values = s.h.state.settings.platform();
    let client = values.client(CLIENT).unwrap();
    let scope = vec!["openid".to_owned(), "email".to_owned()];
    let subject = crate::oidc::claims::Subject {
        user_id: user.user_id,
        email: user.email.clone(),
        profile_id: None,
        profile_name: None,
        user_type: "INTERNAL".to_owned(),
        display_name: user.login().to_owned(),
        email_verified: false,
        binding: Some(crate::testing::root_pick(s.tenant, user.user_id)),
    };
    let issuer = format!("{ISSUER_BASE}/{SLUG}");
    let tokens = crate::oidc::claims::issue(
        &s.h.state.keys,
        &crate::oidc::claims::Issue {
            issuer: &issuer,
            tenant_id: s.tenant,
            client: &client,
            scope: &scope,
            subject: &subject,
            auth_time: Timestamp::now(),
            nonce: None,
            sid: None,
            acr: None,
            amr: &[],
            issued_at: Timestamp::now(),
        },
    );
    assert_eq!(s.userinfo(&tokens.access_token).await.status, 401);
}

/// R12: concurrent failures all count. What this checks is the count, not the floor: the four
/// attempts run side by side beside the rest of the suite, and on a CPU-throttled runner their
/// hashes and the pool's first connections outlast the seeded 400 ms floor, which answers
/// `Unavailable` by design. A 3 s floor keeps an overrun from standing in for a lost count.
#[sqlx::test(migrations = false)]
async fn concurrent_failures_all_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(crate::settings::MIN_FAILURE, json!(3000))], false).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let attempts = (0..4).map(|_| s.check("ada@example.test", "wrong password here"));
    for checked in futures::future::join_all(attempts).await {
        assert!(matches!(checked, Check::Failed));
    }
    assert_eq!(s.credential(user.user_id).await.unwrap().failed_attempts, 4);
}

/// R12: at the threshold the account locks; attempts while locked are not counted and a right
/// password fails too; an expired lock starts a fresh count.
#[sqlx::test(migrations = false)]
async fn locked_attempts_are_not_counted_and_an_expired_lock_starts_fresh(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    for _ in 0..5 {
        assert!(matches!(
            s.check("ada@example.test", "wrong password here").await,
            Check::Failed
        ));
    }
    let locked = s.credential(user.user_id).await.unwrap();
    assert_eq!(locked.failed_attempts, 5);
    assert!(locked.locked_until.is_some());
    assert!(matches!(
        s.check("ada@example.test", "wrong password here").await,
        Check::Failed
    ));
    assert!(
        matches!(s.check("ada@example.test", PASSWORD).await, Check::Failed),
        "locked"
    );
    assert_eq!(s.credential(user.user_id).await.unwrap().failed_attempts, 5);

    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.password_credential SET locked_until = now() - interval '1 second' WHERE user_id = $1",
    )
    .bind(user.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    s.h.clock.advance(Duration::from_secs(3600));
    assert!(matches!(
        s.check("ada@example.test", "wrong password here").await,
        Check::Failed
    ));
    let fresh = s.credential(user.user_id).await.unwrap();
    assert_eq!(fresh.failed_attempts, 1, "an expired lock starts a fresh count");
}

/// R12: a success resets the count.
#[sqlx::test(migrations = false)]
async fn success_resets(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    for _ in 0..2 {
        s.check("ada@example.test", "wrong password here").await;
    }
    assert!(matches!(s.check("ada@example.test", PASSWORD).await, Check::Ok));
    assert_eq!(s.credential(user.user_id).await.unwrap().failed_attempts, 0);
}

/// R11, C7: unknown login, no credential and wrong password fail alike, with the same work.
#[sqlx::test(migrations = false)]
async fn unknown_and_no_credential_logins_fail_alike(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    s.user("nopass@example.test").await;
    let counts = || (s.h.state.hasher.counts().argon2(), s.h.state.hasher.counts().bcrypt());
    for login in ["nobody@example.test", "nopass@example.test", "ada@example.test"] {
        let before = counts();
        assert!(
            matches!(s.check(login, "wrong password here").await, Check::Failed),
            "{login}"
        );
        let after = counts();
        assert_eq!((after.0 - before.0, after.1 - before.1), (1, 1), "{login}");
    }
}

/// R11 (finding 8), spec p2/11 → Equal timing: failure timing is equal. 200 attempts each of a
/// wrong password, a locked account, a user without a credential, an unknown login's repeats, and
/// new windows that pass the cap into the aggregate, the kinds side by side, on the seeded 400 ms
/// floor. The bar is the spec's: every kind's work (lookup, credential read, one argon2id and one
/// bcrypt, the outcome write) finishes under the floor at the 99th percentile, so at most 1 % of a
/// kind's attempts overrun it and answer `Unavailable` (the `503`), at the floor all the same.
/// Every other attempt answers `Failed`. Each answer, an overrun too, takes the floor plus the same
/// 0–50 ms jitter whatever the kind; the trimmed means (10 % cut at each end) of the answers are
/// within 10 ms. Medians within 5 ms (the draft's rule) fail about one run in seven on the jitter
/// alone (spec p1/09a §6, design call recorded there). One untimed attempt per kind first opens
/// the pool's connections, whose first use costs a connection setup no attempt makes after.
#[sqlx::test(migrations = false)]
async fn failure_timing_is_equal(pool: PgPoolOptions, connect: PgConnectOptions) {
    const ATTEMPTS: usize = 200;
    let values = vec![
        (crate::settings::ADMISSION_TENANT, json!(64)),
        (crate::settings::ADMISSION_ADDRESS, json!(64)),
        (crate::settings::AUDIT_MAX_WINDOWS, json!(100)),
    ];
    let s = stack_with(pool, connect, values, false).await;
    let wrong = s.user_with_password("ada@example.test", PASSWORD).await;
    s.user("nopass@example.test").await;
    let locked = s.user_with_password("locked@example.test", PASSWORD).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.password_credential SET locked_until = now() + interval '1 day', failed_attempts = 5 \
         WHERE user_id = $1",
    )
    .bind(locked.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    const KINDS: [&str; 5] = [
        "nobody@example.test",
        "ada@example.test",
        "locked@example.test",
        "nopass@example.test",
        "window-#@example.test",
    ];
    let s_ref = &s;
    let warm = KINDS.map(|login| async move {
        s_ref.check(&login.replace('#', "warm"), "wrong password here").await;
    });
    futures::future::join_all(warm).await;
    let kind = |login: &'static str| {
        let s = &s;
        async move {
            let mut admin = s.tdb.admin().await;
            let mut times = Vec::with_capacity(ATTEMPTS);
            let mut overruns = 0_usize;
            for attempt in 0..ATTEMPTS {
                // A wrong password stays a wrong password: its count never reaches the lock.
                sqlx::query("UPDATE identity.password_credential SET failed_attempts = 0 WHERE user_id = $1")
                    .bind(wrong.user_id)
                    .execute(&mut admin)
                    .await
                    .unwrap();
                let typed = login.replace('#', &attempt.to_string());
                let started = tokio::time::Instant::now();
                let checked = s.check(&typed, "wrong password here").await;
                match checked {
                    Check::Failed => {}
                    Check::Unavailable => overruns += 1,
                    other => panic!("{typed}: {other:?}"),
                }
                times.push(started.elapsed());
            }
            times.sort_unstable();
            let cut = ATTEMPTS / 10;
            let kept = &times[cut..ATTEMPTS - cut];
            let mean = kept.iter().sum::<Duration>() / u32::try_from(kept.len()).unwrap();
            (login, mean, overruns)
        }
    };
    let means = futures::future::join_all(KINDS.map(kind)).await;
    for (login, _, overruns) in &means {
        assert!(
            *overruns * 100 <= ATTEMPTS,
            "{login}: {overruns} of {ATTEMPTS} overran the floor: {means:?}"
        );
    }
    let (min, max) = (
        means.iter().map(|m| m.1).min().unwrap(),
        means.iter().map(|m| m.1).max().unwrap(),
    );
    assert!(max - min <= Duration::from_millis(10), "{means:?}");
}

/// The kinds of the `503` rate bar (spec p2/11 → Equal timing). `%` is an account of the wrong-password
/// kind, `#` a login no one holds.
const RATE_KINDS: [&str; 5] = [
    "nobody@example.test",
    "ada-%@example.test",
    "locked@example.test",
    "nopass@example.test",
    "window-#@example.test",
];
/// The wrong-password kind's index in [`RATE_KINDS`].
const RATE_WRONG_PASSWORD: usize = 1;
/// Attempts per kind of the measured phase.
const RATE_ATTEMPTS: usize = 2_000;
/// Attempts of one tuning round.
const RATE_TUNING: usize = 100;
/// Attempts in flight at once.
const RATE_CONCURRENT: usize = 16;
/// The lock's threshold under these loads.
const RATE_LOCKOUT: usize = 10;

/// A stack with `accounts` wrong-password accounts, a locked account and one without a password, and
/// admission wide enough that the load's only `503`s are the floor's.
async fn rate_stack(pool: PgPoolOptions, connect: PgConnectOptions, accounts: usize) -> Stack {
    let values = vec![
        (crate::settings::ADMISSION_TENANT, json!(64)),
        (crate::settings::ADMISSION_ADDRESS, json!(64)),
        (crate::settings::AUDIT_MAX_WINDOWS, json!(100)),
        (crate::settings::LOCKOUT_THRESHOLD, json!(RATE_LOCKOUT)),
    ];
    let s = stack_with(pool, connect, values, false).await;
    let first = s.user_with_password("ada-0@example.test", PASSWORD).await;
    let hash = s.credential(first.user_id).await.unwrap().password_hash;
    for account in 1..accounts {
        let user = s.user(&format!("ada-{account}@example.test")).await;
        s.store_hash(user.user_id, &hash).await;
    }
    s.user("nopass@example.test").await;
    let locked = s.user_with_password("locked@example.test", PASSWORD).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.password_credential SET locked_until = now() + interval '1 day', failed_attempts = 5 \
         WHERE user_id = $1",
    )
    .bind(locked.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    s
}

/// Runs `(kind, account)` attempts with a wrong password; each kind's count of `503`s. `first`
/// keeps the `#` logins of one run apart from another's.
async fn rate_run(s: &Stack, schedule: Vec<(usize, usize)>, first: usize) -> [usize; RATE_KINDS.len()] {
    let unavailable = Arc::new(Mutex::new([0_usize; RATE_KINDS.len()]));
    futures::stream::iter(schedule.into_iter().enumerate())
        .map(|(n, (kind, account))| {
            let unavailable = unavailable.clone();
            async move {
                let typed = RATE_KINDS[kind]
                    .replace('#', &(first + n).to_string())
                    .replace('%', &account.to_string());
                if matches!(s.check(&typed, "wrong password here").await, Check::Unavailable) {
                    unavailable.lock().unwrap()[kind] += 1;
                }
            }
        })
        .buffer_unordered(RATE_CONCURRENT)
        .collect::<Vec<()>>()
        .await;
    *unavailable.lock().unwrap()
}

/// The load: a core call long enough that about half of the writes outrun the floor. The node's
/// speed decides how long that is, so this finds it. `schedule` gives each round's attempts.
async fn rate_tune(s: &Stack, mut schedule: impl FnMut() -> Vec<(usize, usize)>) {
    let (mut low, mut high) = (0_u64, 800_u64);
    for round in 0..8 {
        let delay = (low + high) / 2;
        s.h.core
            .delay_security_subjects(Duration::from_millis(delay / 2), Duration::from_millis(delay * 3 / 2));
        let refused: usize = rate_run(s, schedule(), 1_000_000 * (round + 1)).await.iter().sum();
        match refused * 100 / RATE_TUNING {
            0..35 => low = delay,
            66.. => high = delay,
            _ => break,
        }
    }
}

fn rate_shuffle<T>(items: &mut [T]) {
    for index in (1..items.len()).rev() {
        let other = usize::try_from(crate::util::random_below(u64::try_from(index + 1).unwrap())).unwrap();
        items.swap(index, other);
    }
}

/// The bar: a tuned rate for every kind, and a two-sided two-proportion test of every pair,
/// Bonferroni-corrected over the pairs.
fn assert_rates_equal(counts: [usize; RATE_KINDS.len()]) {
    /// z for two-sided 0.01 over ten pairs (Bonferroni): p = 0.001.
    const Z: f64 = 3.29;
    let n = f64::from(u32::try_from(RATE_ATTEMPTS).unwrap());
    let rates: Vec<f64> = counts
        .iter()
        .map(|c| f64::from(u32::try_from(*c).unwrap()) / n)
        .collect();
    for rate in &rates {
        assert!((0.2..=0.8).contains(rate), "the load is not tuned: {rates:?}");
    }
    for (a, first) in rates.iter().enumerate() {
        for (b, second) in rates.iter().enumerate().skip(a + 1) {
            let pooled = (first + second) / 2.0;
            let error = (pooled * (1.0 - pooled) * 2.0 / n).sqrt();
            let z = (first - second).abs() / error;
            assert!(z < Z, "{} and {}: {rates:?}", RATE_KINDS[a], RATE_KINDS[b]);
        }
    }
}

/// Spec p2/11 → Equal timing: under a load that makes `503`s, every kind's rate of them is equal.
/// A slow core pushes the outcome write past the seeded floor for a share of the attempts the test
/// tunes to, kinds randomly interleaved in one load phase, 2,000 attempts per kind. Wrong passwords
/// spread over 260 accounts, so none reaches the lock; [`failure_rate_on_one_account_is_equal`]
/// measures the contention of one account. Nightly: `#[ignore]`.
#[sqlx::test(migrations = false)]
#[ignore = "nightly: about 10 minutes"]
async fn failure_rate_is_equal(pool: PgPoolOptions, connect: PgConnectOptions) {
    /// Accounts of the wrong-password kind, so none reaches the lock's threshold of ten.
    const ACCOUNTS: usize = 260;
    let s = rate_stack(pool, connect, ACCOUNTS).await;
    let next_account = std::sync::atomic::AtomicUsize::new(0);
    let account = |kind: usize| {
        if kind == RATE_WRONG_PASSWORD {
            next_account.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % ACCOUNTS
        } else {
            0
        }
    };
    rate_tune(&s, || {
        (0..RATE_TUNING)
            .map(|n| n % RATE_KINDS.len())
            .map(|kind| (kind, account(kind)))
            .collect()
    })
    .await;
    let mut kinds: Vec<usize> = (0..RATE_KINDS.len())
        .flat_map(|kind| std::iter::repeat_n(kind, RATE_ATTEMPTS))
        .collect();
    rate_shuffle(&mut kinds);
    let schedule = kinds.into_iter().map(|kind| (kind, account(kind))).collect();
    assert_rates_equal(rate_run(&s, schedule, 0).await);
}

/// Spec p2/11 → Equal timing: the same bar when one account takes every wrong password it can. Each
/// burst is the lock's threshold of wrong passwords on one fresh account, all in flight at once and
/// contending for that account's row, the last reaching the lock; the other kinds' attempts fill
/// the gaps between bursts. No account takes an attempt past the threshold: a locked account is its own
/// kind. Nightly: `#[ignore]`.
#[sqlx::test(migrations = false)]
#[ignore = "nightly: about 10 minutes"]
async fn failure_rate_on_one_account_is_equal(pool: PgPoolOptions, connect: PgConnectOptions) {
    const BURSTS: usize = RATE_ATTEMPTS / RATE_LOCKOUT;
    /// Bursts of one tuning round, which keeps the five kinds at equal shares.
    const TUNING_BURSTS: usize = RATE_TUNING / RATE_KINDS.len() / RATE_LOCKOUT;
    const TUNING_ROUNDS: usize = 8;
    /// The bursts, as `(kind, account)` attempts, of `count` fresh accounts from `from`: each burst
    /// is contiguous, so all of it is in flight together, with its share of the other kinds shuffled
    /// between bursts.
    fn bursts(from: usize, count: usize) -> Vec<(usize, usize)> {
        let others: Vec<usize> = (0..RATE_KINDS.len())
            .filter(|kind| *kind != RATE_WRONG_PASSWORD)
            .collect();
        let mut filler: Vec<(usize, usize)> = others
            .iter()
            .flat_map(|kind| std::iter::repeat_n((*kind, 0), count * RATE_LOCKOUT))
            .collect();
        rate_shuffle(&mut filler);
        let gap = filler.len() / count;
        let mut schedule = Vec::with_capacity(filler.len() + count * RATE_LOCKOUT);
        for (burst, gap_attempts) in filler.chunks(gap).enumerate() {
            schedule.extend(std::iter::repeat_n((RATE_WRONG_PASSWORD, from + burst), RATE_LOCKOUT));
            schedule.extend_from_slice(gap_attempts);
        }
        schedule
    }
    let s = rate_stack(pool, connect, BURSTS + TUNING_BURSTS * TUNING_ROUNDS).await;
    let mut next_account = BURSTS;
    rate_tune(&s, || {
        let schedule = bursts(next_account, TUNING_BURSTS);
        next_account += TUNING_BURSTS;
        schedule
    })
    .await;
    let counts = rate_run(&s, bursts(0, BURSTS), 0).await;
    // The load is what it claims: every burst reached the threshold. Tuning's bursts count too;
    // the seeded locked account does not.
    let mut admin = s.tdb.admin().await;
    let locked: i64 =
        sqlx::query_scalar("SELECT count(*) - 1 FROM identity.password_credential WHERE locked_until IS NOT NULL")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(
        locked >= i64::try_from(BURSTS).unwrap(),
        "{locked} of {BURSTS} bursts reached the lock"
    );
    assert_rates_equal(counts);
}

/// R13, finding 12: a bcrypt credential signs in and is rehashed to argon2id; the rehash never
/// overwrites a hash that changed since the read.
#[sqlx::test(migrations = false)]
async fn bcrypt_is_rehashed_and_rehash_does_not_overwrite_a_changed_hash(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let user = s.user("ada@example.test").await;
    let bcrypt = crate::password::verify::bcrypt_hash(PASSWORD.as_bytes()).unwrap();
    s.store_hash(user.user_id, &Secret::new(bcrypt.clone())).await;
    assert!(matches!(s.check("ada@example.test", PASSWORD).await, Check::Ok));
    let stored = s.credential(user.user_id).await.unwrap();
    assert!(stored.password_hash.expose().starts_with("{argon2}$argon2id$"));

    let changed = Secret::new("$argon2id$changed-by-another-writer".to_owned());
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.password_credential SET password_hash = $2 WHERE user_id = $1")
        .bind(user.user_id)
        .bind(changed.expose())
        .execute(&mut admin)
        .await
        .unwrap();
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let wrote = sql::rehash(&mut tx, stored.id, &stored.password_hash, &Secret::new(bcrypt))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(!wrote);
    assert_eq!(
        s.credential(user.user_id).await.unwrap().password_hash.expose(),
        changed.expose()
    );
}

/// R22: direct login is `404` unless both keys are on.
#[sqlx::test(migrations = false)]
async fn direct_login_off_answers_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        false,
    )
    .await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let answer = s
        .send(
            "POST",
            &format!("/{SLUG}/auth/direct-login"),
            None,
            &[],
            Some((
                "application/json",
                json!({ "username": "ada@example.test", "password": PASSWORD }).to_string(),
            )),
        )
        .await;
    assert_eq!(answer.status, 404);
    assert!(answer.body.is_empty());
}

/// Kn-dev spec p9/09 R27: direct login has no page for a second factor: binding an assignment at
/// a node that requires one is `401 mfa_required`, though the password method's rule is `never`.
#[sqlx::test(migrations = false)]
async fn direct_login_refuses_node_mfa(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        true,
    )
    .await;
    let node = s.h.core.add_node("Customer", None);
    assignments::at_node(&s, node, "ada@example.test").await;
    let direct = async || {
        let body = json!({ "username": "ada@example.test", "password": PASSWORD }).to_string();
        s.send(
            "POST",
            &format!("/{SLUG}/auth/direct-login"),
            None,
            &[],
            Some(("application/json", body)),
        )
        .await
    };
    assert_eq!(direct().await.status, 200);
    s.h.core.set_node_policy(node, assignments::mfa_required());
    let refused = direct().await;
    assert_eq!(refused.status, 401, "{}", refused.body);
    assert_eq!(refused.json()["error"], "mfa_required");
}

/// Spec 09b findings 1 and 2: direct login records a grant under the user lock (userinfo needs
/// it), and a wrong password is a uniform `401`.
#[sqlx::test(migrations = false)]
async fn direct_login_records_a_grant_under_the_user_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        true,
    )
    .await;
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let stack = &s;
    let send = |password: &str| {
        let body = json!({ "username": "ada@example.test", "password": password }).to_string();
        let path = format!("/{SLUG}/auth/direct-login");
        async move {
            stack
                .send("POST", &path, None, &[], Some(("application/json", body)))
                .await
        }
    };
    let wrong = send("wrong password here").await;
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.json()["error"], "invalid_credentials");
    let right = send(PASSWORD).await;
    assert_eq!(right.status, 200, "{}", right.body);
    let access = right.json()["access_token"].as_str().unwrap().to_owned();
    let mut admin = s.tdb.admin().await;
    let grants: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.grant WHERE user_id = $1")
        .bind(user.user_id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(grants, 1);
    assert_eq!(s.userinfo(&access).await.status, 200);
}

/// C19, claim links: a tenant admin mints, the user sets a password once, signs in with it.
#[sqlx::test(migrations = false)]
async fn claim_link_mint_redeem_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let minted = s.mint(caller.user_id, target.user_id).await;
    assert_eq!(minted.status, 201, "{}", minted.body);
    assert_eq!(minted.headers["content-type"], "application/vnd.api+json");
    // Spec p2/40 A23: no `Location` and no `links` (the link is shown once, no read URL).
    assert!(minted.headers.get("location").is_none());
    assert_eq!(minted.headers["cache-control"], "no-store");
    assert_eq!(minted.json()["jsonapi"], json!({"version": "1.1"}));
    assert!(minted.json()["data"].get("links").is_none());
    let url = minted.json()["data"]["attributes"]["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with(&format!("{ISSUER_BASE}/{SLUG}/claim#")), "{url}");
    let token = token_of(&minted);

    let mismatch = s
        .form(
            &format!("/{SLUG}/claim"),
            &Jar::default(),
            &[
                ("token", &token),
                ("newPassword", NEW_PASSWORD),
                ("confirmPassword", "another one entirely 9"),
            ],
        )
        .await;
    assert_eq!(mismatch.status, 400);
    assert!(mismatch.body.contains(&token), "the link stays in the hidden field");
    let weak = s.claim(&token, "short pass 14c").await;
    assert_eq!(weak.status, 400);

    let claimed = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(claimed.status, 200, "{}", claimed.body);
    assert_eq!(claimed.headers["referrer-policy"], "no-referrer");
    let replay = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(replay.status, 400);
    assert!(replay.body.contains(LINK_EXPIRED_TEXT.en()));
    assert!(matches!(s.check("grace@example.test", NEW_PASSWORD).await, Check::Ok));
    let again = s.mint(caller.user_id, target.user_id).await;
    assert_eq!(again.status, 409);
    assert_eq!(again.json()["errors"][0]["code"], "CREDENTIAL_EXISTS");
}

/// Finding 16: concurrent mints leave one open link.
#[sqlx::test(migrations = false)]
async fn concurrent_mints_leave_one_open_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let answers = futures::future::join_all((0..4).map(|_| s.mint(caller.user_id, target.user_id))).await;
    for answer in &answers {
        assert!(matches!(answer.status, 201 | 409), "{}", answer.body);
    }
    assert!(answers.iter().any(|a| a.status == 201));
    assert_eq!(s.open_links(target.user_id).await, 1);
}

/// Concurrent redeems of one link store one credential.
#[sqlx::test(migrations = false)]
async fn concurrent_redeems_store_one_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let token = token_of(&s.mint(caller.user_id, target.user_id).await);
    let (a, b) = tokio::join!(s.claim(&token, NEW_PASSWORD), s.claim(&token, NEW_PASSWORD));
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400]);
    let mut admin = s.tdb.admin().await;
    let credentials: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.password_credential WHERE user_id = $1")
        .bind(target.user_id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(credentials, 1);
}

/// An actually expired persisted link is refused using the fresh database clock.
#[sqlx::test(migrations = false)]
async fn expired_link_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let token = token_of(&s.mint(caller.user_id, target.user_id).await);
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.claim_link SET expires_at=clock_timestamp()-interval '1 second' WHERE tenant_id=$1 AND user_id=$2")
        .bind(s.tenant).bind(target.user_id).execute(&mut admin).await.unwrap();
    drop(admin);
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 400);
    assert!(answer.body.contains(LINK_EXPIRED_TEXT.en()));
}

/// Spec 10 review: a user who became a platform admin after a tenant admin's mint cannot redeem;
/// a platform admin's link (and the bootstrap's) redeems.
#[sqlx::test(migrations = false)]
async fn grant_holders_at_redeem(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let token = token_of(&s.mint(caller.user_id, target.user_id).await);
    s.h.core
        .change_principal(s.tenant, target.user_id, |p| p.platform_admin = true);
    let refused = s.claim(&token, NEW_PASSWORD).await;
    assert!(refused.body.contains(LINK_EXPIRED_TEXT.en()));
    assert!(s.credential(target.user_id).await.is_none());
    let mut admin = s.tdb.admin().await;
    let reason: Option<String> = sqlx::query_scalar("SELECT revoke_reason FROM identity.claim_link WHERE user_id = $1")
        .bind(target.user_id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(reason.as_deref(), Some("grant-holder"));

    // The bootstrap's link counts as a platform admin's.
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut staged = crate::audit::Staged::new();
    let minted = claim::mint(
        &mut tx,
        target.user_id,
        target.login(),
        Timestamp::now() + Duration::from_secs(3600),
        Minter {
            caller: None,
            platform_admin: true,
        },
        &s.h.state.audit,
        &mut staged,
    )
    .await
    .unwrap();
    staged.commit(&s.h.state.audit, tx).await.unwrap();
    let redeemed = s.claim(minted.token.expose(), NEW_PASSWORD).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
}

/// Finding 16: an invalidation event revokes the user's links created before it, not after.
#[sqlx::test(migrations = false)]
async fn inval_event_revokes_older_links_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let before_mint = Timestamp::now() - jiff::SignedDuration::from_secs(60);
    s.mint(caller.user_id, target.user_id).await;
    let kept = claim::revoke_for_event(&s.h.state, s.tenant, target.user_id, before_mint)
        .await
        .unwrap();
    assert!(kept.is_empty(), "an event older than the link keeps it");
    assert_eq!(s.open_links(target.user_id).await, 1);
    let later = Timestamp::now() + jiff::SignedDuration::from_secs(1);
    let revoked = claim::revoke_for_event(&s.h.state, s.tenant, target.user_id, later)
        .await
        .unwrap();
    assert_eq!(revoked.len(), 1);
    assert_eq!(s.open_links(target.user_id).await, 0);
}

/// Finding 16: the sweep revokes the links of users whose principal no longer matches.
#[sqlx::test(migrations = false)]
async fn gap_sweep_revokes_links_of_changed_users(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let changed = s.user("grace@example.test").await;
    let unchanged = s.user("alan@example.test").await;
    s.mint(caller.user_id, changed.user_id).await;
    s.mint(caller.user_id, unchanged.user_id).await;
    s.h.core.change_principal(s.tenant, changed.user_id, |p| {
        p.email = Some("grace.h@example.test".to_owned())
    });
    assert_eq!(claim::sweep(&s.h.state).await.unwrap(), 1);
    assert_eq!(s.open_links(changed.user_id).await, 0);
    assert_eq!(s.open_links(unchanged.user_id).await, 1);
}

/// Every mint, redeem and revoke writes one `security` line, with no token.
#[sqlx::test(migrations = false)]
async fn every_mint_redeem_and_revoke_logs_one_security_line(pool: PgPoolOptions, connect: PgConnectOptions) {
    #[derive(Clone, Default)]
    struct Actions(Arc<Mutex<Vec<String>>>);
    impl<S: tracing::Subscriber> Layer<S> for Actions {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if event.metadata().target() != "security" {
                return;
            }
            let mut lines = Vec::new();
            event.record(&mut Fields(&mut lines));
            let all = lines.join(" ");
            if let Some(action) = lines.iter().find_map(|l| l.strip_prefix("action=")) {
                self.0.lock().unwrap().push(format!("{action} {all}"));
            }
        }
    }
    let actions = Actions::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(actions.clone()));
    let s = stack(pool, connect).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let first = token_of(&s.mint(caller.user_id, target.user_id).await);
    let second = token_of(&s.mint(caller.user_id, target.user_id).await);
    s.claim(&second, NEW_PASSWORD).await;
    let lines = actions.0.lock().unwrap().clone();
    let claim_lines: Vec<&String> = lines.iter().filter(|l| l.starts_with("claim_link.")).collect();
    let names: Vec<&str> = claim_lines.iter().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(
        names,
        [
            "claim_link.minted",
            "claim_link.revoked",
            "claim_link.minted",
            "claim_link.redeemed"
        ],
        "{lines:?}"
    );
    for line in &lines {
        assert!(
            !line.contains(&first) && !line.contains(&second),
            "a token reached the audit: {line}"
        );
    }
}

async fn nats() -> (kn_nats::testing::NatsServer, kn_nats::Nats) {
    let server = kn_nats::testing::NatsServer::start();
    let nats = kn_nats::Nats::connect(&server.config(), crate::BUILD.name, kn_nats::NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    (server, nats)
}

/// C20, spec 05 C15: the migrate step provisions the five buckets (`KN_IDENTITY_TICKETS` since
/// spec p1/09b, `KN_IDENTITY_CHALLENGES` since kn-dev spec p5/11), each with its `max_age`, history 1 and `max_bytes`; a second run changes
/// nothing. Spec p1/09a §9 item 2: `max_bytes` is the platform value of
/// `identity.stream.<slug>.max-bytes` in core's tables (core's own steps install kn-identity's
/// definitions), else the package default, and a changed value applies at the next run.
#[sqlx::test(migrations = false)]
async fn provisions_identity_buckets(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::store::kv::Bucket;

    let tdb = TestDatabase::provision(pool, connect).await;
    let (server, nats) = nats().await;
    let sets = [kn_core::schema::migrations(), crate::migrate::migrations()];
    let migrate = |steps: Vec<kn_db::migrate::Step>| {
        let database = tdb.database();
        let sets = &sets;
        async move {
            if let Err(e) = kn_db::migrate::run(&database, sets, &steps, &DbOptions::default()).await {
                panic!("migrate: {}", e.lines().join("\n"));
            }
        }
    };
    let identity_step = || vec![crate::migrate::provision_buckets(server.config(), crate::BUILD.name)];
    let mut first = kn_core::migrate::database_steps(kn_core::tenancy::CoreSegments::new(None));
    first.extend(identity_step());
    migrate(first).await;
    migrate(identity_step()).await;
    let max_bytes = |bucket: Bucket| {
        let nats = nats.clone();
        async move {
            let mut stream = nats
                .jetstream()
                .get_stream(format!("KV_{}", bucket.name()))
                .await
                .unwrap();
            let config = stream.info().await.unwrap().config.clone();
            assert_eq!(config.max_age, bucket.max_age(), "{}", bucket.name());
            assert_eq!(config.max_messages_per_subject, 1, "{}", bucket.name());
            config.max_bytes
        }
    };
    for (bucket, default) in [
        (Bucket::Pending, 67_108_864),
        (Bucket::Codes, 67_108_864),
        (Bucket::Sessions, 268_435_456),
        (Bucket::Tickets, 67_108_864),
        (Bucket::Challenges, 67_108_864),
    ] {
        assert_eq!(max_bytes(bucket).await, default, "{}", bucket.name());
    }
    assert!(
        crate::store::kv::NatsKv::new(nats.jetstream().clone(), Duration::from_secs(1))
            .check()
            .await
            .is_ok()
    );

    let mut admin = tdb.admin().await;
    sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at) \
         VALUES ($1, 'platform', NULL, $2, '1048576'::jsonb, now())",
    )
    .bind(Uuid::now_v7())
    .bind(Bucket::Codes.max_bytes_key())
    .execute(&mut admin)
    .await
    .unwrap();
    migrate(identity_step()).await;
    assert_eq!(max_bytes(Bucket::Codes).await, 1_048_576);
    assert_eq!(max_bytes(Bucket::Sessions).await, 268_435_456);
}

/// C20 on NATS 2.11: create once, compare-and-swap, single-use take; a missing bucket fails
/// closed.
#[tokio::test]
async fn nats_kv_revisions_and_single_use() {
    use crate::store::kv::{Bucket, KvError, KvStore, NatsKv};

    let (server, nats) = nats().await;
    let unprovisioned = KvStore::new(Arc::new(NatsKv::new(nats.jetstream().clone(), Duration::from_secs(1))));
    let session = crate::session::Session::new(
        Timestamp::now(),
        Timestamp::now(),
        "INTERNAL".to_owned(),
        Duration::from_secs(600),
    );
    assert!(matches!(
        unprovisioned
            .create(Bucket::Tickets, "u.k", &session, Duration::from_secs(600), 4096)
            .await,
        Err(KvError::Unavailable(_))
    ));
    crate::migrate::provision(&server.config(), crate::BUILD.name, crate::migrate::default_max_bytes)
        .await
        .unwrap();
    let kv = KvStore::new(Arc::new(NatsKv::new(nats.jetstream().clone(), Duration::from_secs(1))));
    let ttl = Duration::from_secs(600);
    let revision = kv.create(Bucket::Tickets, "u.k", &session, ttl, 4096).await.unwrap();
    assert!(matches!(
        kv.create(Bucket::Tickets, "u.k", &session, ttl, 4096).await,
        Err(KvError::Exists)
    ));
    let read = kv
        .read::<crate::session::Session>(Bucket::Tickets, "u.k", Timestamp::now())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.revision, revision);
    let next = kv
        .update(Bucket::Tickets, "u.k", &session, revision, ttl, 4096)
        .await
        .unwrap();
    assert!(matches!(
        kv.update(Bucket::Tickets, "u.k", &session, revision, ttl, 4096).await,
        Err(KvError::Conflict)
    ));
    assert!(matches!(
        kv.take(Bucket::Tickets, "u.k", revision).await,
        Err(KvError::Conflict)
    ));
    kv.take(Bucket::Tickets, "u.k", next).await.unwrap();
    assert!(
        kv.read::<crate::session::Session>(Bucket::Tickets, "u.k", Timestamp::now())
            .await
            .unwrap()
            .is_none()
    );
}

/// Finding 16: the revocation task sweeps at start, then revokes on `kn.inval.principal`.
#[sqlx::test(migrations = false)]
async fn sweep_runs_at_start_and_inval_events_revoke(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_server, nats) = nats().await;
    kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, kn_nats::StreamDecl::defaults)
        .await
        .unwrap();
    let caller = s.admin_caller().await;
    let stale = s.user("grace@example.test").await;
    let live = s.user("alan@example.test").await;
    s.mint(caller.user_id, stale.user_id).await;
    s.mint(caller.user_id, live.user_id).await;
    s.h.core
        .change_principal(s.tenant, stale.user_id, |p| p.status = "INACTIVE".to_owned());

    let cancel = tokio_util::sync::CancellationToken::new();
    let task = {
        let (state, jetstream, cancel) = (s.h.state.clone(), nats.jetstream().clone(), cancel.clone());
        tokio::spawn(async move { claim::run_revocations(&state, &jetstream, cancel).await })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.open_links(stale.user_id).await != 0 {
        assert!(Instant::now() < deadline, "the start sweep did not revoke");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(s.open_links(live.user_id).await, 1);
    // Let the consumer exist before publishing (deliver policy New).
    let consumer_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let stream = nats.jetstream().get_stream(claim::INVAL_STREAM).await.unwrap();
        if stream.consumer_info(claim::INVAL_CONSUMER).await.is_ok() {
            break;
        }
        assert!(Instant::now() < consumer_deadline, "no consumer");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let event = json!({
        "eventId": Uuid::now_v7(),
        "eventType": "kn.cache.invalidated",
        "tenantId": s.tenant,
        "correlationId": null,
        "userId": null,
        "timestamp": (Timestamp::now() + jiff::SignedDuration::from_secs(1)).to_string(),
        "payload": { "cache": "principal", "key": live.user_id.to_string() },
    });
    // Core's outbox sets `X-Tenant-Id` (spec 05); the consumer's tenant check needs it.
    let mut headers = async_nats::HeaderMap::new();
    headers.insert(kn_nats::headers::TENANT_ID, s.tenant.to_string().as_str());
    nats.jetstream()
        .publish_with_headers(
            format!("kn.inval.principal.{}", live.user_id),
            headers,
            event.to_string().into(),
        )
        .await
        .unwrap()
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.open_links(live.user_id).await != 0 {
        assert!(Instant::now() < deadline, "the event did not revoke");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cancel.cancel();
    task.await.unwrap().unwrap();
}

/// Kn-dev spec p8/03 helpers: the native client's bound families, DPoP proofs and the routes a
/// code-flow token calls (`it/dpop.rs`, `it/device.rs`, `it/audit.rs`, `it/refresh.rs`).
pub(crate) const NATIVE: &str = "kelta-native";

impl Stack {
    /// The token endpoint's public URL, a proof's `htu`.
    pub(crate) fn token_htu() -> String {
        format!("{ISSUER_BASE}/{SLUG}/oauth2/token")
    }

    /// A valid proof by `key` for the token endpoint, on the service clock.
    pub(crate) fn proof(&self, key: &crate::oidc::dpop::testing::DeviceKey) -> String {
        key.proof(&Self::token_htu(), self.h.state.clock.now())
    }

    /// A `kelta-native` grant bound to `key`, with `user_agent`.
    pub(crate) async fn seed_native(
        &self,
        user: &Principal,
        key: &crate::oidc::dpop::testing::DeviceKey,
        user_agent: Option<&str>,
    ) -> Seeded {
        let jkt = key.jkt();
        self.seed_grant_with(
            user,
            NATIVE,
            None,
            sql::DeviceFields {
                dpop_jkt: Some(&jkt),
                user_agent,
                device_code: false,
                resource: None,
            },
        )
        .await
    }

    /// A refresh of `client_id` with `token` in the body and `proof` as the `DPoP` header.
    pub(crate) async fn refresh_proved(&self, client_id: &str, token: &str, proof: Option<&str>) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("refresh_token", token),
            ])
            .finish();
        let mut headers = vec![("user-agent", "Kelta/1.0 (test)".to_owned())];
        if let Some(proof) = proof {
            headers.push(("dpop", proof.to_owned()));
        }
        self.send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &headers,
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    /// One request as `user` holding the access token `jti`: the edge's assertion carries
    /// `cexp` and `cjti`, as on a route tagged `credential-issuance`.
    pub(crate) async fn send_as(&self, method: &str, path: &str, user: Uuid, jti: Uuid, body: Option<Value>) -> Answer {
        self.send_claims(method, path, user, jti, json!({}), body).await
    }

    /// [`Self::send_as`] with `extra` over the assertion's claims (a binding's `nid` and `aid`,
    /// another `amr`).
    pub(crate) async fn send_claims(
        &self,
        method: &str,
        path: &str,
        user: Uuid,
        jti: Uuid,
        extra: Value,
        body: Option<Value>,
    ) -> Answer {
        let now = Timestamp::now().as_second();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER,
            "aud": crate::AUDIENCE,
            "iat": now,
            "exp": now + 30,
            "tid": self.tenant.to_string(),
            "htm": method,
            "htu": path,
            "sub": user.to_string(),
            "nid": self.tenant.to_string(),
            "aid": crate::testing::root_assignment(self.tenant, user).to_string(),
            "amr": "oidc",
            "cexp": now + 600,
            "cjti": jti.to_string(),
        });
        for (key, value) in extra.as_object().unwrap() {
            claims[key] = value.clone();
        }
        let assertion = self.h.signer.sign_claims(&claims);
        let url = format!("http://{}{path}", self.served.addr);
        let mut request = self
            .http
            .request(method.parse().unwrap(), &url)
            .header("kn-assertion", assertion)
            .header("accept", "application/vnd.api+json");
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response.text().await.unwrap();
        Answer { status, headers, body }
    }

    /// `(user_agent, last_used_at in epoch µs, dpop_jkt)` of a grant.
    pub(crate) async fn grant_device(&self, grant: Uuid) -> (Option<String>, i64, Option<String>) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT user_agent, (extract(epoch FROM last_used_at) * 1000000)::bigint, dpop_jkt \
             FROM identity.grant WHERE id = $1",
        )
        .bind(grant)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }
}
