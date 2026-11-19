//! Sign-in methods and tenant sign-in pages (kn-dev spec p5/02 → Test map, kn-identity rows): the
//! password post refuses a user type the method does not offer, a tenant without a password method
//! checks nothing, a core outage fails the form closed, and the two `404`s are told apart.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Instant;

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing_subscriber::layer::SubscriberExt as _;

use super::{Answer, Check, ISSUER_BASE, Jar, PASSWORD, SLUG, Stack, stack_with};
use crate::audit::it::{fast, named};
use crate::pages::read;
use crate::testing::{SignInStub, seeded_sign_in};

const WRONG: &str = "wrong password here";

/// A stack on the seeded floor with direct login on.
async fn methods_stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    let mut values = fast();
    values.push(("identity.direct-login.enabled", json!(true)));
    stack_with(pool, connect, values, true).await
}

/// The seeded data with a password row that omits `PORTAL`: a PORTAL user's type is not offered.
fn internal_only() -> Value {
    let mut data = seeded_sign_in();
    data["methods"][0]["userTypes"] = json!(["INTERNAL"]);
    data
}

/// The sign-in data without any method row a sign-in page serves.
fn no_password_method() -> Value {
    let mut data = seeded_sign_in();
    data["methods"] = json!([{
        "name": "sso", "kind": "oidc", "label": null, "position": 0,
        "userTypes": ["INTERNAL"], "provider": "corp", "mfa": {"required": "never"},
    }]);
    data
}

/// The page with the per-request hidden value blanked, so two answers compare byte for byte.
fn comparable(answer: &Answer) -> String {
    // The request id is per request: in the hidden field and in the "Forgot password?" link.
    let mut body = answer.body.clone();
    for marker in [r#"name="auth_request" value=""#, "forgot-password?auth_request="] {
        if let Some(at) = body.find(marker) {
            let start = at + marker.len();
            let end = start + body[start..].find('"').unwrap();
            body = format!("{}{}", &body[..start], &body[end..]);
        }
    }
    body
}

/// `(argon2, bcrypt)` runs so far.
fn hashes(s: &Stack) -> (u64, u64) {
    let counts = s.h.state.hasher.counts();
    (counts.argon2(), counts.bcrypt())
}

async fn set_failures(s: &Stack, user: uuid::Uuid, failed: i32) {
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.password_credential SET failed_attempts = $2 WHERE user_id = $1")
        .bind(user)
        .bind(failed)
        .execute(&mut admin)
        .await
        .unwrap();
}

/// GET the sign-in page of a fresh authorization: `(jar, auth_request, page)`.
async fn sign_in_page(s: &Stack) -> (Jar, String, Answer) {
    let mut jar = Jar::default();
    let answer = s.authorize(&mut jar).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    let login = answer.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
    let auth_request = answer.location_query()["auth_request"].clone();
    let page = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
    (jar, auth_request, page)
}

async fn post(s: &Stack, jar: &Jar, auth_request: &str, login: &str, password: &str) -> Answer {
    s.form(
        &format!("/{SLUG}/login"),
        jar,
        &[
            ("auth_request", auth_request),
            ("authorize_url", &Stack::authorize_path(&[])),
            ("username", login),
            ("password", password),
        ],
    )
    .await
}

/// R9, C12 (review finding 17): a user whose type the password method does not offer fails like
/// a wrong password, with the right password too: the dummy hashes run (one argon2id, one bcrypt),
/// never the user's own, so no branch is taken; the same page bytes and the same floor; no rehash
/// write, no reset; the attempt is counted.
#[sqlx::test(migrations = false)]
async fn a_type_not_offered_fails_like_a_wrong_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = methods_stack(pool, connect).await;
    s.h.core.set_sign_in(SignInStub::Data(internal_only()));
    s.user_with_password("ada@example.test", PASSWORD).await;
    let portal = s.user_with_kind("pat@example.test", "PORTAL").await;
    let values = s.h.state.settings.platform();
    let hash = s.h.state.hasher.hash(
        kn_config::Secret::new(PASSWORD.to_owned()),
        values.argon2(),
        values.hash_queue(),
    );
    let hash = hash.await.unwrap().unwrap();
    s.store_hash(portal.user_id, &hash).await;
    set_failures(&s, portal.user_id, 2).await;
    let stored = s
        .credential(portal.user_id)
        .await
        .unwrap()
        .password_hash
        .expose()
        .clone();
    let floor = s.h.state.settings.platform().min_failure();

    for (n, password) in [WRONG, PASSWORD].into_iter().enumerate() {
        let before = hashes(&s);
        let started = Instant::now();
        assert!(
            matches!(s.check("pat@example.test", password).await, Check::Failed),
            "{password}"
        );
        assert!(started.elapsed() >= floor, "{password}: the failure floor");
        let after = hashes(&s);
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (1, 1),
            "{password}: one dummy pair"
        );
        let credential = s.credential(portal.user_id).await.unwrap();
        assert_eq!(
            credential.failed_attempts,
            3 + i32::try_from(n).unwrap(),
            "{password}: counted, never reset"
        );
        assert_eq!(
            credential.password_hash.expose(),
            &stored,
            "{password}: no rehash write"
        );
    }

    // The form answers the same bytes as a wrong password of an offered user.
    let (jar, auth_request, _) = sign_in_page(&s).await;
    let wrong = post(&s, &jar, &auth_request, "ada@example.test", WRONG).await;
    for password in [WRONG, PASSWORD] {
        let (jar, auth_request, _) = sign_in_page(&s).await;
        let refused = post(&s, &jar, &auth_request, "pat@example.test", password).await;
        assert_eq!(refused.status, wrong.status, "{password}");
        assert_eq!(comparable(&refused), comparable(&wrong), "{password}");
    }
    assert!(wrong.body.contains(r#"class="alert-error""#), "{}", wrong.body);

    // Direct login: the same `401` as a wrong password.
    let direct_wrong = s.direct("ada@example.test", WRONG).await;
    let direct_refused = s.direct("pat@example.test", PASSWORD).await;
    assert_eq!(direct_wrong.status, 401, "{}", direct_wrong.body);
    assert_eq!(
        (direct_refused.status, direct_refused.body.as_str()),
        (401, direct_wrong.body.as_str())
    );
}

/// R9, C12: a tenant whose data offers no password method to `INTERNAL` users shows `#no-method`;
/// its post and direct login look nobody up, run no hash and count nothing, and answer like a
/// failure after the floor.
#[sqlx::test(migrations = false)]
async fn no_password_method_checks_nothing_and_counts_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = methods_stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.h.core.set_sign_in(SignInStub::Data(no_password_method()));
    let floor = s.h.state.settings.platform().min_failure();

    let (jar, auth_request, page) = sign_in_page(&s).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains(r#"id="no-method""#), "{}", page.body);
    assert!(!page.body.contains("<form"), "{}", page.body);

    let before = hashes(&s);
    for password in [WRONG, PASSWORD] {
        let started = Instant::now();
        let posted = post(&s, &jar, &auth_request, "ada@example.test", password).await;
        assert!(started.elapsed() >= floor, "{password}: the failure floor");
        assert_eq!(posted.status, 200, "{}", posted.body);
        assert!(posted.body.contains(r#"id="no-method""#), "{}", posted.body);
        assert!(posted.headers.get("location").is_none(), "{password}: no code");
        let direct = s.direct("ada@example.test", password).await;
        assert_eq!(direct.status, 401, "{}", direct.body);
        assert_eq!(direct.json()["error"], "invalid_credentials");
    }
    assert_eq!(hashes(&s), before, "no hash ran");
    assert_eq!(
        s.credential(ada.user_id).await.unwrap().failed_attempts,
        0,
        "nothing counted"
    );
    // The seeded data again: the same password signs in.
    s.h.core.set_sign_in(SignInStub::Seeded);
    let mut jar = Jar::default();
    assert_eq!(s.sign_in(&mut jar, "ada@example.test", PASSWORD).await.status, 303);
}

/// C7 (review finding 13): a failed read fails the sign-in form, its post and direct login closed
/// (`503`), and every other tenant page open with the packaged copy and its usual status.
#[sqlx::test(migrations = false)]
async fn core_outage_fails_the_form_closed_and_other_pages_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = methods_stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    for failure in [
        SignInStub::Fail,
        SignInStub::Hang,
        SignInStub::NotActive,
        SignInStub::RouteMissing,
    ] {
        let name = format!("{failure:?}");
        s.h.core.set_sign_in(SignInStub::Seeded);
        let (jar, auth_request, page) = sign_in_page(&s).await;
        assert_eq!(page.status, 200, "{name}: {}", page.body);
        s.h.core.set_sign_in(failure);

        let reads = s.h.core.sign_in_reads().len();
        let mut jar2 = Jar::default();
        let answer = s.authorize(&mut jar2).await;
        let login = answer.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
        let form = s.send("GET", &login, None, &[("cookie", jar2.header())], None).await;
        assert_eq!(form.status, 503, "{name}: {}", form.body);
        assert_eq!(form.headers["retry-after"], "1", "{name}");
        assert!(!form.body.contains("<form"), "{name}: {}", form.body);
        assert!(s.h.core.sign_in_reads().len() > reads, "{name}: read per request");

        let posted = post(&s, &jar, &auth_request, "ada@example.test", PASSWORD).await;
        assert_eq!(posted.status, 503, "{name}: {}", posted.body);
        assert!(posted.headers.get("location").is_none(), "{name}");

        let direct = s.direct("ada@example.test", PASSWORD).await;
        assert_eq!(direct.status, 503, "{name}: {}", direct.body);
        assert!(
            direct.headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("application/json"),
            "{name}"
        );
        assert!(direct.json().get("access_token").is_none(), "{name}");

        // Another tenant page: its own status, the built-in look and the packaged copy.
        let error = s
            .send(
                "GET",
                &format!("/{SLUG}/connect/logout?id_token_hint=not-a-token"),
                None,
                &[],
                None,
            )
            .await;
        assert_eq!(error.status, 400, "{name}: {}", error.body);
        assert!(error.body.contains(r#"<html lang="en">"#), "{name}");
        assert!(error.body.contains(r#"<p id="error">"#), "{name}: {}", error.body);
        assert!(
            !error.body.contains("kn-theme") && !error.body.contains("module.kn-identity."),
            "{name}"
        );
        let csp = error.headers["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("img-src 'none'"), "{name}: {csp}");
    }
}

/// C7 (review finding 13): a `404` without the tenant-not-active body is `ERROR
/// sign-in-data.route-missing`, apart from the `INFO` of a tenant that is not active and the
/// `WARN sign-in-data.unavailable` of an outage; each at most once per tenant per minute.
#[sqlx::test(migrations = false)]
async fn a_missing_route_is_logged_apart_from_an_inactive_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = methods_stack(pool, connect).await;
    let ctx = s.ctx();
    let lines = Levels::default();
    let subscriber = tracing_subscriber::registry().with(lines.clone());
    let _guard = tracing::subscriber::set_default(subscriber);
    for (stub, event, level) in [
        (SignInStub::RouteMissing, read::ROUTE_MISSING_EVENT, "ERROR"),
        (SignInStub::NotActive, read::NOT_ACTIVE_EVENT, "INFO"),
        (SignInStub::Fail, read::UNAVAILABLE_EVENT, "WARN"),
    ] {
        s.h.core.set_sign_in(stub);
        for _ in 0..3 {
            assert_eq!(
                read::sign_in_data(&s.h.state, &ctx, &[]).await,
                Err(read::Unreadable::Failed),
                "{event}"
            );
        }
        let logged: Vec<String> = lines
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, e)| e.as_deref() == Some(event))
            .map(|(l, _)| l.clone())
            .collect();
        assert_eq!(logged, [level], "{event}: its level, once per tenant per minute");
    }
    // The seeded answer logs nothing.
    s.h.core.set_sign_in(SignInStub::Seeded);
    let before = lines.0.lock().unwrap().len();
    assert!(read::sign_in_data(&s.h.state, &ctx, &[]).await.is_ok());
    assert_eq!(lines.0.lock().unwrap().len(), before);
    // The throttle is per tenant and event: another tenant's line is logged.
    let throttle = read::Throttle::default();
    let other = uuid::Uuid::now_v7();
    assert!(throttle.due(other, read::ROUTE_MISSING_EVENT));
    assert!(!throttle.due(other, read::ROUTE_MISSING_EVENT));
    assert!(throttle.due(other, read::UNAVAILABLE_EVENT));
    assert!(throttle.due(ctx.id(), read::ROUTE_MISSING_EVENT));
}

/// Each event's level and its `event` field.
type Lines = std::sync::Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

#[derive(Clone, Default)]
struct Levels(Lines);

struct EventField(Option<String>);

impl tracing::field::Visit for EventField {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "event" {
            self.0 = Some(value.to_owned());
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Levels {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let mut field = EventField(None);
        event.record(&mut field);
        self.0
            .lock()
            .unwrap()
            .push((event.metadata().level().to_string(), field.0));
    }
}

/// C11, C12: a refused type is a `sign-in.failed` with reason `method-not-offered`, individual and
/// counted; a tenant without a password method records the same reason, coalesced, with no user.
#[sqlx::test(migrations = false)]
async fn method_not_offered_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.h.core.set_sign_in(SignInStub::Data(internal_only()));
    let portal = s.user_with_kind("pat@example.test", "PORTAL").await;
    let values = s.h.state.settings.platform();
    let hash =
        s.h.state
            .hasher
            .hash(
                kn_config::Secret::new(PASSWORD.to_owned()),
                values.argon2(),
                values.hash_queue(),
            )
            .await
            .unwrap()
            .unwrap();
    s.store_hash(portal.user_id, &hash).await;

    assert!(matches!(s.check("pat@example.test", PASSWORD).await, Check::Failed));
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed.len(), 1, "{failed:?}");
    let payload = &failed[0]["payload"];
    assert_eq!(payload["details"]["reason"], "method-not-offered");
    assert_eq!(payload["user"], json!(portal.user_id));
    assert_eq!(payload["actor"]["login"], "pat@example.test");
    assert!(
        payload["details"].get("coalescing").is_none_or(Value::is_null),
        "{payload}"
    );

    // No password method: the reason is recorded without a user.
    s.h.core.set_sign_in(SignInStub::Data(no_password_method()));
    let (jar, auth_request, _) = sign_in_page(&s).await;
    post(&s, &jar, &auth_request, "pat@example.test", PASSWORD).await;
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed.len(), 2, "{failed:?}");
    let payload = &failed[1]["payload"];
    assert_eq!(payload["details"]["reason"], "method-not-offered");
    assert!(payload["user"].is_null(), "{payload}");
    assert_eq!(s.credential(portal.user_id).await.unwrap().failed_attempts, 1);
}

/// C11: a sign-in records the method row's name as `authMethod`, beside `method`, the entry point.
#[sqlx::test(migrations = false)]
async fn a_sign_in_records_its_method(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.h.core.set_sign_in(SignInStub::Data(seeded_sign_in()));
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    assert_eq!(s.sign_in(&mut jar, "ada@example.test", PASSWORD).await.status, 303);
    let succeeded = named(&s, "sign-in.succeeded").await;
    assert_eq!(succeeded.len(), 1, "{succeeded:?}");
    let details = &succeeded[0]["payload"]["details"];
    assert_eq!(details["authMethod"], "password", "{details}");
    assert_eq!(details["method"], "password", "{details}");
}
