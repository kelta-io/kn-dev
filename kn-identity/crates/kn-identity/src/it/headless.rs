//! The headless portal (kn-dev spec p5/11 → Test map, kn-identity rows): the headless request, its
//! floor and refusals, the link-code at the token endpoint, self-signup's work, its throttles and
//! cleanup, and C10's reconcile of link-codes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt as _;
use uuid::Uuid;

use super::{Answer, Captured, Jar, SLUG, Stack, stack_with};
use crate::audit::it::fast;
use crate::bot_challenge::{ChallengeKey, issue, solve};
use crate::connected_apps::registry::{self, tests::app as app_row};
use crate::core_client::ConnectedApp;
use crate::delivery::crypto::Purpose;
use crate::headless::core::{Activation, Expired, Refused, Signed};
use crate::settings::{MAGIC_LINK_MAX_PER_WINDOW, PORTAL_SIGNUP_TENANT_MAX_PER_HOUR};
use crate::store::sql;
use crate::testing::{SignInStub, seeded_sign_in};
use crate::util::{b64url, sha256};

const JSON_API: &str = "application/vnd.api+json";
const PORTAL_EMAIL: &str = "pat@example.test";
const CLIENT_ID: &str = "kca_0123456789abcdefghjkmnpqrs";
const OTHER_CLIENT: &str = "kca_0123456789abcdefghjkmnpqrt";
const REDIRECT: &str = "https://portal.example.test/cb";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// The seeded password row for internal users and a magic-link row for portal users.
fn portal_methods() -> Value {
    let mut data = seeded_sign_in();
    data["methods"][0]["userTypes"] = json!(["INTERNAL"]);
    data["methods"].as_array_mut().unwrap().push(json!({
        "name": "email-link", "kind": "magic-link", "label": null, "position": 200,
        "userTypes": ["PORTAL"], "provider": null, "mfa": {"required": "never"},
    }));
    data
}

/// A public portal app of the stack's tenant.
fn portal_app(s: &Stack, client: &str, signup: bool) -> ConnectedApp {
    let mut app = app_row(s.tenant, client);
    app.name = format!("portal-{client}");
    app.client_type = crate::clients::ClientType::Public;
    app.grant_types = vec!["authorization_code".into()];
    app.redirect_uris = vec![REDIRECT.into()];
    app.scopes = vec!["openid".into(), "email".into(), "profile".into()];
    app.principal_id = None;
    app.sign_in_links = true;
    app.self_signup = signup;
    app
}

/// A stack whose tenant offers the magic link to portal users and has the portal app.
async fn headless_stack(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    signup: bool,
    extra: Vec<(&'static str, Value)>,
) -> Stack {
    let mut values = fast();
    values.extend(extra);
    let s = stack_with(pool, connect, values, false).await;
    s.h.core.set_sign_in(SignInStub::Data(portal_methods()));
    s.h.app(portal_app(&s, CLIENT_ID, signup)).await;
    s
}

/// A solved challenge of the stack's tenant.
fn challenge(s: &Stack) -> String {
    let key = ChallengeKey::derive(&s.h.state.hash_key);
    let expires = jiff::Timestamp::now().as_second() + 300;
    solve(&issue(&key, s.tenant, 1000, expires))
}

fn attributes(email: &str) -> Value {
    json!({
        "email": email, "clientId": CLIENT_ID, "redirectUri": REDIRECT, "scope": "openid email",
        "state": "s-1", "nonce": "n-1", "codeChallenge": b64url(&sha256(VERIFIER.as_bytes())),
    })
}

impl Stack {
    async fn headless(&self, kind: &str, attributes: Value) -> Answer {
        let body = json!({"data": {"type": kind, "attributes": attributes}});
        self.send(
            "POST",
            &format!("/{SLUG}/{kind}"),
            None,
            &[("accept", JSON_API.to_owned())],
            Some((JSON_API, body.to_string())),
        )
        .await
    }

    async fn ask_link(&self, email: &str) -> Answer {
        let mut attributes = attributes(email);
        attributes["botChallenge"] = challenge(self).into();
        self.headless("sign-in-links", attributes).await
    }

    async fn ask_signup(&self, email: &str) -> Answer {
        let mut attributes = attributes(email);
        attributes["botChallenge"] = challenge(self).into();
        attributes["firstName"] = "Pat".into();
        self.headless("portal-signups", attributes).await
    }

    async fn token_with(&self, code: &str, client: &str, redirect: &str) -> Answer {
        self.form(
            &format!("/{SLUG}/oauth2/token"),
            &Jar::default(),
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect),
                ("client_id", client),
                ("code_verifier", VERIFIER),
            ],
        )
        .await
    }

    /// The link-codes of `user`: `(id, purpose, open, revoke reason)`.
    async fn link_codes(&self, user: Uuid) -> Vec<(Uuid, String, bool, Option<String>)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT id, purpose, (redeemed_at IS NULL AND revoked_at IS NULL), revoke_reason \
             FROM identity.claim_link WHERE user_id = $1 AND client_id IS NOT NULL ORDER BY id",
        )
        .bind(user)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// The newest mailed link of `user`: its purpose and the link-code in its fragment.
    async fn mailed_code(&self, user: Uuid) -> (Purpose, String) {
        let id: Uuid = {
            let mut admin = self.tdb.admin().await;
            sqlx::query_scalar(
                "SELECT id FROM identity.delivery_intent WHERE user_id = $1 AND link_id IS NOT NULL \
                 ORDER BY id DESC LIMIT 1",
            )
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap()
        };
        let scope = crate::store::scope(self.tenant_id());
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let lock = sql::lock_user(&mut tx, user).await.unwrap();
        let intent = crate::delivery::store::intent(&mut tx, &lock, id, 65536)
            .await
            .unwrap()
            .unwrap();
        tx.rollback().await.unwrap();
        let request = self
            .h
            .state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
        let frozen: Value = serde_json::from_slice(request.bytes()).unwrap();
        let url = frozen["input"]["variables"]["actionUrl"].as_str().unwrap().to_owned();
        let (base, fragment) = url.split_once('#').unwrap();
        assert_eq!(base, REDIRECT);
        let pairs: Vec<(String, String)> = form_urlencoded::parse(fragment.as_bytes()).into_owned().collect();
        assert_eq!(pairs[1], ("state".to_owned(), "s-1".to_owned()), "{url}");
        assert_eq!(pairs[2].0, "iss", "{url}");
        (intent.identity.purpose(), pairs[0].1.clone())
    }

    /// The grants of `user`: `(id, revoke reason)`.
    async fn grants(&self, user: Uuid) -> Vec<(Uuid, Option<String>)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT id, revoke_reason FROM identity.\"grant\" WHERE user_id = $1 ORDER BY id")
            .bind(user)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    /// A self-signup user core created: `PORTAL`, `PENDING_ACTIVATION`, pending for an hour.
    async fn signup_user(&self, email: &str) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO platform_user (id, tenant_id, email, user_type, status, signup_pending_until, updated_at) \
             VALUES ($1, $2, $3, 'PORTAL', 'PENDING_ACTIVATION', now() + interval '1 hour', now())",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(email)
        .execute(&mut admin)
        .await
        .unwrap();
        let mut user = self.h.core.put_user(self.tenant, id, email);
        user.user_type = "PORTAL".to_owned();
        self.h.core.put_principal(user);
        id
    }

    /// The user's subject generation, as core's projection computes it.
    async fn generation(&self, user: Uuid) -> String {
        let scope = crate::store::scope(self.tenant_id());
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        tx.security_metadata_shared(tx.tenant()).await.unwrap();
        let row = core_identity_data::security::target(&mut tx, user)
            .await
            .unwrap()
            .unwrap();
        tx.rollback().await.unwrap();
        row.subject_generation
    }

    /// Core's create answers the pre-created signup user of each address.
    fn answer_signups(&self, users: Vec<(String, Uuid)>) {
        let db = self.h.state.db.clone();
        let tenant = self.tenant;
        self.h.core.signup.lock().unwrap().create = Some(std::sync::Arc::new(move |_, email| {
            let user = users.iter().find(|(e, _)| *e == email).map(|(_, u)| *u);
            let db = db.clone();
            Box::pin(async move {
                let user = user.ok_or(Refused::EmailTaken)?;
                let scope = crate::store::scope(kn_db::TenantId::from_uuid(tenant).unwrap());
                let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
                tx.security_metadata_shared(tx.tenant()).await.unwrap();
                let row = core_identity_data::security::target(&mut tx, user)
                    .await
                    .unwrap()
                    .unwrap();
                tx.rollback().await.unwrap();
                Ok(Signed {
                    user_id: user,
                    subject_generation: row.subject_generation,
                })
            })
        }));
    }

    /// Core's activation writes the user `ACTIVE`, verified and no longer pending.
    fn answer_activation(&self) {
        let db = self.h.state.db.clone();
        let tenant = self.tenant;
        self.h.core.signup.lock().unwrap().activate = Some(std::sync::Arc::new(move |_, user, _| {
            let db = db.clone();
            Box::pin(async move {
                let scope = crate::store::scope(kn_db::TenantId::from_uuid(tenant).unwrap());
                let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
                tx.security_metadata_exclusive(tx.tenant()).await.unwrap();
                sqlx::query(
                    "UPDATE platform_user SET status = 'ACTIVE', signup_pending_until = NULL, \
                     email_verified_at = now(), updated_at = now() WHERE id = $1",
                )
                .bind(user)
                .execute(tx.conn())
                .await
                .unwrap();
                let row = core_identity_data::security::target(&mut tx, user)
                    .await
                    .unwrap()
                    .unwrap();
                tx.commit().await.unwrap();
                Activation::Active {
                    subject_generation: row.subject_generation,
                    activated: true,
                }
            })
        }));
    }

    /// Waits until the detached signup work settled.
    async fn settled(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.h.state.signup_work.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            assert!(Instant::now() < deadline, "the signup work did not settle");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn accepted(answer: &Answer) {
    assert_eq!(answer.status, 202, "{}", answer.body);
    assert_eq!(
        serde_json::from_str::<Value>(&answer.body).unwrap(),
        json!({"jsonapi": {"version": "1.1"}, "meta": {"status": "accepted"}})
    );
    assert_eq!(answer.headers["cache-control"], "no-store");
}

/// R1, R4: a known and an unknown address answer the same `202`, after the floor and in one
/// interval above it.
#[sqlx::test(migrations = false)]
async fn request_answers_after_the_floor_whatever_the_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let floor = s.h.state.settings.platform().min_failure();
    let mut times = Vec::new();
    for email in [PORTAL_EMAIL, "nobody@example.test", PORTAL_EMAIL, "nobody@example.test"] {
        let started = Instant::now();
        let answer = s.ask_link(email).await;
        let took = started.elapsed();
        accepted(&answer);
        assert!(took >= floor, "{email}: {took:?} under the floor {floor:?}");
        times.push(took);
    }
    let (low, high) = (times.iter().min().unwrap(), times.iter().max().unwrap());
    assert!(*high - *low < floor, "one interval: {times:?}, floor {floor:?}");
    let (purpose, code) = s.mailed_code(user.user_id).await;
    assert_eq!(purpose, Purpose::MagicLink);
    assert!(code.starts_with("ksl_") && code.len() == 47, "{code}");
}

/// Finding 10: a redeemed link-code presented by another app revokes nothing; by its own app with
/// its redirect URI it revokes the grant it issued.
#[sqlx::test(migrations = false)]
async fn reuse_by_another_client_revokes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    s.h.app(portal_app(&s, OTHER_CLIENT, false)).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    let (_, code) = s.mailed_code(user.user_id).await;
    // A mismatch spends nothing.
    let wrong = s.token_with(&code, OTHER_CLIENT, REDIRECT).await;
    assert_eq!(wrong.status, 400, "{}", wrong.body);
    assert!(s.link_codes(user.user_id).await[0].2, "the link stays open");
    let issued = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    let tokens = issued.json();
    assert!(tokens["id_token"].is_string() && tokens["access_token"].is_string());
    let reused = s.token_with(&code, OTHER_CLIENT, REDIRECT).await;
    assert_eq!(reused.json()["error"], "invalid_grant");
    assert_eq!(s.grants(user.user_id).await[0].1, None, "another app revokes nothing");
    let reused = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(reused.json()["error"], "invalid_grant");
    assert_eq!(s.grants(user.user_id).await[0].1.as_deref(), Some("code-reuse"));
}

/// R4: two parallel redemptions of one link-code issue one grant.
#[sqlx::test(migrations = false)]
async fn parallel_redemptions_issue_one_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    let (_, code) = s.mailed_code(user.user_id).await;
    let (a, b) = tokio::join!(
        s.token_with(&code, CLIENT_ID, REDIRECT),
        s.token_with(&code, CLIENT_ID, REDIRECT)
    );
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "{} / {}", a.body, b.body);
    assert_eq!(s.grants(user.user_id).await.len(), 1);
}

/// R4: a platform grant holder gets no link-code.
#[sqlx::test(migrations = false)]
async fn a_grant_holder_gets_no_link_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let mut user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    user.platform_admin = true;
    s.h.core.put_principal(user.clone());
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    assert!(s.link_codes(user.user_id).await.is_empty());
}

/// C12: a user with an MFA factor gets no link-code: headless sign-in has no MFA step.
#[sqlx::test(migrations = false)]
async fn an_mfa_user_gets_no_link_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    s.seed_factor(user.user_id).await;
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    assert!(s.link_codes(user.user_id).await.is_empty());
}

/// Kn-dev spec p9/09 R27: headless sign-in has no MFA step, so a node that requires a factor
/// refuses it as the method's rule does: a person bound there gets no link-code, and a code minted
/// before the node required one is refused at the token endpoint and left open.
#[sqlx::test(migrations = false)]
async fn node_mfa_refuses_a_link_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let node = s.h.core.add_node("Partners", None);
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    s.h.core
        .remove_assignment(crate::testing::root_assignment(s.tenant, user.user_id));
    s.h.core
        .add_assignment(s.tenant, user.user_id, node, "Portal Team", &[]);
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    let (_, code) = s.mailed_code(user.user_id).await;
    s.h.core.set_node_policy(node, crate::it::assignments::mfa_required());
    let refused = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");
    let codes = s.link_codes(user.user_id).await;
    assert!(codes.iter().all(|(_, _, open, _)| *open), "left open: {codes:?}");
    // Asked while the node requires a factor: no new link-code.
    let before = codes.len();
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    assert_eq!(s.link_codes(user.user_id).await.len(), before);
}

/// C1, C10: an app that stops being a portal app has its open link-codes revoked `ineligible`.
#[sqlx::test(migrations = false)]
async fn turning_sign_in_links_off_revokes_open_link_codes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    let (_, code) = s.mailed_code(user.user_id).await;
    let mut app = portal_app(&s, CLIENT_ID, false);
    app.sign_in_links = false;
    s.h.app(app).await;
    let done = registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    assert_eq!(done.link_codes_revoked, 1);
    let codes = s.link_codes(user.user_id).await;
    assert_eq!((codes[0].2, codes[0].3.as_deref()), (false, Some("ineligible")));
    assert_eq!(s.token_with(&code, CLIENT_ID, REDIRECT).await.status, 400);
}

/// Finding 1: the fences admit the signup user for `PORTAL_SIGNUP`, activation's generation is the
/// one the redemption compares, and the redemption signs the new user in.
#[sqlx::test(migrations = false)]
async fn signup_mint_dispatch_and_redeem_end_to_end(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, true, Vec::new()).await;
    let user = s.signup_user(PORTAL_EMAIL).await;
    s.answer_signups(vec![(PORTAL_EMAIL.to_owned(), user)]);
    s.answer_activation();
    accepted(&s.ask_signup(PORTAL_EMAIL).await);
    s.settled().await;
    let (purpose, code) = s.mailed_code(user).await;
    assert_eq!(purpose, Purpose::PortalSignup);
    let before = s.generation(user).await;
    let issued = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    assert_ne!(s.generation(user).await, before, "activation wrote the user");
    assert_eq!(s.h.core.signup.lock().unwrap().activations, [(s.tenant, user)]);
    assert_eq!(s.grants(user).await.len(), 1);
    let codes = s.link_codes(user).await;
    assert!(!codes[0].2, "redeemed");
    let events = crate::audit::it::events(&s).await;
    assert!(
        events.iter().any(|e| e["eventType"] == "portal-signup.completed"),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e["eventType"] == "sign-in.succeeded" && e["payload"]["details"]["headless"] == true),
        "{events:?}"
    );
}

/// Finding 2: the address's window is counted before core is called.
#[sqlx::test(migrations = false)]
async fn the_address_window_runs_before_core(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, true, vec![(MAGIC_LINK_MAX_PER_WINDOW, json!(1))]).await;
    let user = s.signup_user(PORTAL_EMAIL).await;
    s.answer_signups(vec![(PORTAL_EMAIL.to_owned(), user)]);
    accepted(&s.ask_signup(PORTAL_EMAIL).await);
    s.settled().await;
    accepted(&s.ask_signup(PORTAL_EMAIL).await);
    s.settled().await;
    assert_eq!(s.h.core.signup.lock().unwrap().creates.len(), 1, "core called once");
    assert_eq!(s.link_codes(user).await.len(), 1);
}

/// Finding 2: the cleanup asks core again while it answers `more`.
#[sqlx::test(migrations = false)]
async fn the_cleanup_anonymizes_expired_signups(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, true, Vec::new()).await;
    s.h.core.signup.lock().unwrap().expired = [
        Expired {
            anonymized: 3,
            more: true,
        },
        Expired {
            anonymized: 2,
            more: false,
        },
    ]
    .into();
    let anonymized = crate::magic_link::cleanup::expire_signups(&s.h.state, s.tenant).await;
    assert_eq!(anonymized, 5);
    assert_eq!(s.h.core.signup.lock().unwrap().cleanups, [s.tenant, s.tenant]);
    crate::magic_link::cleanup::run_once(&s.h.state).await;
    assert_eq!(
        s.h.core.signup.lock().unwrap().cleanups.len(),
        3,
        "each run visits the tenant"
    );
}

/// Finding 4: created, staff, seat limit and core down answer the same `202` in one interval.
#[sqlx::test(migrations = false)]
async fn signup_answers_at_the_floor_whatever_core_does(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, true, Vec::new()).await;
    let created = s.signup_user("new@example.test").await;
    s.user_with_kind("staff@example.test", "INTERNAL").await;
    s.answer_signups(vec![("new@example.test".to_owned(), created)]);
    let floor = s.h.state.settings.platform().min_failure();
    let mut times = Vec::new();
    for email in ["new@example.test", "staff@example.test", "full@example.test"] {
        let started = Instant::now();
        accepted(&s.ask_signup(email).await);
        times.push(started.elapsed());
    }
    s.h.core.signup.lock().unwrap().create = Some(std::sync::Arc::new(|_, _| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Err(Refused::Unavailable)
        })
    }));
    let started = Instant::now();
    accepted(&s.ask_signup("down@example.test").await);
    times.push(started.elapsed());
    for took in &times {
        assert!(*took >= floor, "{took:?} under the floor {floor:?}");
    }
    let (low, high) = (times.iter().min().unwrap(), times.iter().max().unwrap());
    assert!(*high - *low < floor, "one interval: {times:?}, floor {floor:?}");
}

/// C10: turning `selfSignup` off revokes the app's open `PORTAL_SIGNUP` links.
#[sqlx::test(migrations = false)]
async fn turning_signup_off_stops_open_signup_links(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, true, Vec::new()).await;
    let user = s.signup_user(PORTAL_EMAIL).await;
    s.answer_signups(vec![(PORTAL_EMAIL.to_owned(), user)]);
    accepted(&s.ask_signup(PORTAL_EMAIL).await);
    s.settled().await;
    assert!(s.link_codes(user).await[0].2);
    s.h.app(portal_app(&s, CLIENT_ID, false)).await;
    registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    let codes = s.link_codes(user).await;
    assert_eq!((codes[0].2, codes[0].3.as_deref()), (false, Some("ineligible")));
}

/// R6, finding 9: parallel signups mint at most the tenant's hourly cap.
#[sqlx::test(migrations = false)]
async fn the_tenant_signup_cap_throttles(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, true, vec![(PORTAL_SIGNUP_TENANT_MAX_PER_HOUR, json!(2))]).await;
    let mut users = Vec::new();
    for n in 0..5 {
        let email = format!("p{n}@example.test");
        users.push((email.clone(), s.signup_user(&email).await));
    }
    s.answer_signups(users.clone());
    // The answers come at the floor; the work of each runs detached, so the mints overlap.
    for (email, _) in &users {
        accepted(&s.ask_signup(email).await);
    }
    s.settled().await;
    let mut admin = s.tdb.admin().await;
    let minted: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.claim_link WHERE purpose = 'PORTAL_SIGNUP'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert!(minted <= 2, "{minted} signup links");
    assert!(minted >= 1);
}

/// R9, C11: no refusal reason reaches an answer or a log line at `INFO` or above, and no line
/// names the address.
#[sqlx::test(migrations = false)]
async fn no_reason_reaches_the_answer_or_a_log_line(pool: PgPoolOptions, connect: PgConnectOptions) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::INFO),
    );
    let _guard = tracing::subscriber::set_default(subscriber);
    let s = headless_stack(pool, connect, true, Vec::new()).await;
    s.user_with_kind("staff@example.test", "INTERNAL").await;
    s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let mut bodies = Vec::new();
    for email in [PORTAL_EMAIL, "nobody@example.test", "staff@example.test"] {
        let answer = s.ask_link(email).await;
        accepted(&answer);
        bodies.push(answer.body);
        let answer = s.ask_signup(email).await;
        accepted(&answer);
        bodies.push(answer.body);
    }
    s.settled().await;
    let reasons = [
        "unknown-login",
        "inactive-user",
        "method-not-offered",
        "throttled",
        "staff-account",
        "email-taken",
        "signup-off",
        "seat-limit",
        "pending-limit",
        "mfa-required",
    ];
    let lines = captured.0.lock().unwrap().join("\n");
    for reason in reasons {
        assert!(!bodies.iter().any(|b| b.contains(reason)), "{reason} in an answer");
        assert!(!lines.contains(reason), "{reason} in a log line:\n{lines}");
    }
    for email in [PORTAL_EMAIL, "nobody@example.test", "staff@example.test"] {
        assert!(!lines.contains(email), "{email} in a log line");
    }
    let events = crate::audit::it::events(&s).await;
    assert!(
        events
            .iter()
            .any(|e| e["eventType"] == "portal-signup.refused" && e["payload"]["details"]["reason"] == "staff-account"),
        "{events:?}"
    );
}

/// Kn-dev spec p9/02 R15: a link-code redemption takes the default rule (the one used last); with
/// no live assignment it is `invalid_grant` and the link stays open.
#[sqlx::test(migrations = false)]
async fn link_code_takes_the_default_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let root = crate::testing::root_assignment(s.tenant, user.user_id);
    let node = s.h.core.add_node("Portal", None);
    let team = s.h.core.add_assignment(s.tenant, user.user_id, node, "Portal", &[]);
    s.h.core
        .change_assignment(team, |a| a.last_used_at = Some(jiff::Timestamp::now()));

    accepted(&s.ask_link(PORTAL_EMAIL).await);
    let (_, code) = s.mailed_code(user.user_id).await;
    s.h.core.suspend_assignment(root, jiff::Timestamp::now());
    s.h.core.suspend_assignment(team, jiff::Timestamp::now());
    let refused = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(refused.json()["error"], "invalid_grant", "{}", refused.body);
    assert!(s.link_codes(user.user_id).await[0].2, "the link stays open");

    s.h.core.resume_assignment(team);
    s.h.core.change_assignment(team, |a| a.cutoff = None);
    let issued = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    let claims = crate::it::oauth_resources::claims_of(issued.json()["access_token"].as_str().unwrap());
    assert_eq!(claims["org_assignment"], json!(team));
}

/// Kn-dev spec p9/02 R33: the headless link code's method is judged on the user's live
/// assignments, not the root profile: with the method limited to "Portal Team", a user holding it
/// only at a node (no root assignment) gets a code that binds that assignment; a user with only a
/// root assignment of another profile gets none.
#[sqlx::test(migrations = false)]
async fn a_non_root_assignment_signs_in_by_link_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = headless_stack(pool, connect, false, Vec::new()).await;
    let mut methods = portal_methods();
    methods["methods"][1]["profiles"] = json!(["Portal Team"]);
    s.h.core.set_sign_in(SignInStub::Data(methods));
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    assert!(
        s.link_codes(user.user_id).await.is_empty(),
        "the root profile alone gets no code"
    );

    s.h.core
        .remove_assignment(crate::testing::root_assignment(s.tenant, user.user_id));
    let node = s.h.core.add_node("Partners", None);
    let team =
        s.h.core
            .add_assignment(s.tenant, user.user_id, node, "Portal Team", &[]);
    accepted(&s.ask_link(PORTAL_EMAIL).await);
    let (_, code) = s.mailed_code(user.user_id).await;
    let issued = s.token_with(&code, CLIENT_ID, REDIRECT).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    let claims = crate::it::oauth_resources::claims_of(issued.json()["access_token"].as_str().unwrap());
    assert_eq!(claims["org_assignment"], json!(team));
}
