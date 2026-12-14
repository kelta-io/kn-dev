//! Portal sign-in (kn-dev spec p5/10 → Test map, kn-identity rows): the magic-link request, its
//! floor and throttle, the landing and the redeem, the portal invite, and the retention cleanup.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt as _;
use uuid::Uuid;

use super::{Answer, Captured, ISSUER_BASE, Jar, SLUG, Stack, stack_with};
use crate::audit::it::{fast, named};
use crate::core_client::Principal;
use crate::delivery::crypto::Purpose;
use crate::settings::{ADMISSION_ADDRESS, ADMISSION_TENANT};
use crate::store::sql;
use crate::testing::{SignInStub, seeded_sign_in};

const PORTAL_EMAIL: &str = "pat@example.test";
const METHOD: &str = "email-link";

/// The seeded password row for internal users and a magic-link row for portal users.
fn portal_methods() -> Value {
    let mut data = seeded_sign_in();
    data["methods"][0]["userTypes"] = json!(["INTERNAL"]);
    data["methods"].as_array_mut().unwrap().push(json!({
        "name": METHOD, "kind": "magic-link", "label": null, "position": 200,
        "userTypes": ["PORTAL"], "provider": null, "mfa": {"required": "never"},
    }));
    data
}

/// A stack on the seeded floor whose tenant offers the magic link to portal users.
async fn portal_stack(pool: PgPoolOptions, connect: PgConnectOptions, extra: Vec<(&'static str, Value)>) -> Stack {
    let mut values = fast();
    values.extend(extra);
    let s = stack_with(pool, connect, values, false).await;
    s.h.core.set_sign_in(SignInStub::Data(portal_methods()));
    s
}

/// A fresh authorization's jar and `auth_request`.
async fn pending(s: &Stack) -> (Jar, String) {
    let mut jar = Jar::default();
    let answer = s.authorize(&mut jar).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    (jar, answer.location_query()["auth_request"].clone())
}

/// `POST I/magic-link` for `email` from the browser of `jar`.
async fn ask(s: &Stack, jar: &Jar, auth_request: &str, email: &str) -> Answer {
    s.form(
        &format!("/{SLUG}/magic-link"),
        jar,
        &[
            ("auth_request", auth_request),
            ("authorize_url", &Stack::authorize_path(&[])),
            ("method", METHOD),
            ("email", email),
        ],
    )
    .await
}

/// A fresh authorization, then a link request for `email`: the browser's jar and the answer.
async fn request(s: &Stack, email: &str) -> (Jar, Answer) {
    let (jar, auth_request) = pending(s).await;
    let answer = ask(s, &jar, &auth_request, email).await;
    (jar, answer)
}

/// The sign-in links of `user`, oldest first: `(id, purpose, open)`.
async fn links(s: &Stack, user: Uuid) -> Vec<(Uuid, String, bool)> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_as(
        "SELECT id, purpose, (redeemed_at IS NULL AND revoked_at IS NULL) FROM identity.claim_link \
         WHERE user_id = $1 ORDER BY id",
    )
    .bind(user)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// The token of the newest mail intent of `user`, opened as the dispatcher would: its purpose and
/// the `actionUrl` the mail carries.
async fn mailed(s: &Stack, user: Uuid) -> (Purpose, String) {
    let id: Uuid = {
        let mut admin = s.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT id FROM identity.delivery_intent WHERE user_id = $1 AND link_id IS NOT NULL ORDER BY id DESC LIMIT 1",
        )
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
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
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    let frozen: Value = serde_json::from_slice(request.bytes()).unwrap();
    let url = frozen["input"]["variables"]["actionUrl"].as_str().unwrap().to_owned();
    (intent.identity.purpose(), url)
}

/// The token after the `#` of a mailed URL, which must be the tenant's landing.
fn token_in(url: &str) -> String {
    let (landing, token) = url.split_once('#').unwrap();
    assert_eq!(landing, format!("{ISSUER_BASE}/{SLUG}/magic-link/continue"));
    token.to_owned()
}

/// `GET` the landing in the browser of `jar`: the answer and the form's `csrf`.
async fn land(s: &Stack, jar: &mut Jar) -> (Answer, String) {
    let answer = s
        .send(
            "GET",
            &format!("/{SLUG}/magic-link/continue"),
            None,
            &[("cookie", jar.header())],
            None,
        )
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    jar.take(&answer);
    let csrf = hidden(&answer.body, "csrf").unwrap();
    (answer, csrf)
}

/// The value of the hidden input `name` of a page.
fn hidden(body: &str, name: &str) -> Option<String> {
    let marker = format!(r#"name="{name}" value=""#);
    let start = body.find(&marker)? + marker.len();
    let end = start + body[start..].find('"')?;
    Some(body[start..end].to_owned())
}

/// `POST I/magic-link/redeem` from the browser of `jar`.
async fn redeem(s: &Stack, jar: &mut Jar, token: &str, csrf: &str, confirm: Option<&str>) -> Answer {
    let mut pairs = vec![("token", token), ("csrf", csrf)];
    if let Some(confirm) = confirm {
        pairs.push(("confirm", confirm));
    }
    let answer = s.form(&format!("/{SLUG}/magic-link/redeem"), jar, &pairs).await;
    jar.take(&answer);
    answer
}

/// Requests a link for `email` and answers its token, with the jar of the browser that asked.
async fn link_for(s: &Stack, user: &Principal) -> (Jar, String) {
    let (jar, answer) = request(s, user.email.as_deref().unwrap()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(r#"id="magic-link-sent""#), "{}", answer.body);
    let (purpose, url) = mailed(s, user.user_id).await;
    assert_eq!(purpose, Purpose::MagicLink);
    (jar, token_in(&url))
}

/// R2, C4, R14: the automatic invite on create mails a portal user a portal invite (no password
/// is set) to the magic-link landing; an internal user still gets the first-password invite.
#[sqlx::test(migrations = false)]
async fn auto_invite_chooses_the_portal_purpose(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::{Initiator, Origin};
    let s = portal_stack(pool, connect, Vec::new()).await;
    let caller = super::delivery::fixture_command_manager(&s).await;
    s.h.core.automatic_policy_value(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    for (email, kind, expected) in [
        (PORTAL_EMAIL, "PORTAL", Purpose::PortalInvite),
        ("ada@example.test", "INTERNAL", Purpose::FirstPassword),
    ] {
        let user = s.user_with_kind(email, kind).await;
        let initiator = Initiator::Oidc {
            tenant_id: s.tenant,
            user_id: caller.user_id,
        };
        let trigger =
            super::delivery::core_creation_trigger_fixture(&s, user.user_id, Origin::RuntimeUser, initiator, deadline)
                .await;
        let decision = crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap();
        assert_eq!(decision, crate::delivery::store::Decision::IntentCommitted, "{kind}");
        let (purpose, url) = mailed(&s, user.user_id).await;
        assert_eq!(purpose, expected, "{kind}");
        if kind == "PORTAL" {
            token_in(&url);
            assert_eq!(links(&s, user.user_id).await[0].1, "PORTAL_INVITE");
            assert!(s.credential(user.user_id).await.is_none(), "no password");
        } else {
            assert!(url.starts_with(&format!("{ISSUER_BASE}/{SLUG}/claim#")), "{url}");
        }
    }
}

/// R6, C6: a known and an unknown address answer the same page, both after the floor and both in
/// one interval above it: the known address's mint does not stand out.
#[sqlx::test(migrations = false)]
async fn request_answers_after_the_floor_whatever_the_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let floor = s.h.state.settings.platform().min_failure();
    let mut pages = Vec::new();
    let mut times = Vec::new();
    for email in [PORTAL_EMAIL, "nobody@example.test", PORTAL_EMAIL, "nobody@example.test"] {
        let (jar, auth_request) = pending(&s).await;
        let started = Instant::now();
        let answer = ask(&s, &jar, &auth_request, email).await;
        let took = started.elapsed();
        assert_eq!(answer.status, 200, "{email}: {}", answer.body);
        assert!(took >= floor, "{email}: {took:?} under the floor {floor:?}");
        times.push(took);
        pages.push(answer.body.replace(email, "EMAIL").replace(&auth_request, "REQUEST"));
    }
    assert!(pages.windows(2).all(|w| w[0] == w[1]), "one page for every address");
    let (low, high) = (times.iter().min().unwrap(), times.iter().max().unwrap());
    assert!(
        *high - *low < floor,
        "known and unknown answers fall in one interval: {times:?}, floor {floor:?}"
    );
}

/// R6: no outcome's reason reaches the page or a log line, and no log line names the address.
#[sqlx::test(migrations = false)]
async fn no_reason_reaches_the_answer_or_a_log_line(pool: PgPoolOptions, connect: PgConnectOptions) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = portal_stack(pool, connect, Vec::new()).await;
    s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    s.user_with_kind("ada@example.test", "INTERNAL").await;
    let addresses = [PORTAL_EMAIL, "nobody@example.test", "ada@example.test"];
    for email in addresses {
        let (_, answer) = request(&s, email).await;
        assert_eq!(answer.status, 200, "{email}");
        for reason in ["unknown-login", "inactive-user", "method-not-offered", "throttled"] {
            assert!(!answer.body.contains(reason), "{email}: {reason} in the page");
        }
    }
    let lines = captured.0.lock().unwrap().clone();
    for line in &lines {
        for email in addresses {
            assert!(!line.contains(email), "an address in a log line: {line}");
        }
        for reason in ["unknown-login", "inactive-user", "method-not-offered"] {
            assert!(!line.contains(reason), "a reason in a log line: {line}");
        }
    }
}

/// R7, C5, C11: a grant holder, an internal user and an inactive portal user get no link; an
/// eligible portal user does.
#[sqlx::test(migrations = false)]
async fn a_grant_holder_gets_no_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let holder = s.user_with_kind("holder@example.test", "PORTAL").await;
    s.h.core
        .change_principal(s.tenant, holder.user_id, |p| p.platform_admin = true);
    let internal = s.user_with_kind("ada@example.test", "INTERNAL").await;
    let eligible = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    for user in [&holder, &internal, &eligible] {
        let (_, answer) = request(&s, user.email.as_deref().unwrap()).await;
        assert_eq!(answer.status, 200);
    }
    assert!(links(&s, holder.user_id).await.is_empty(), "a grant holder");
    assert!(links(&s, internal.user_id).await.is_empty(), "an internal user");
    assert_eq!(links(&s, eligible.user_id).await.len(), 1, "an eligible portal user");
    let failed = named(&s, "sign-in.failed").await;
    let reason_of = |user: Uuid| {
        failed
            .iter()
            .find(|e| e["payload"]["user"] == json!(user))
            .map(|e| e["payload"]["details"]["reason"].clone())
    };
    assert_eq!(reason_of(holder.user_id), Some(json!("method-not-offered")));
    assert_eq!(reason_of(internal.user_id), Some(json!("method-not-offered")));
}

/// R8, C3: parallel requests count in turn under the user's lock: at most `max-links` links.
#[sqlx::test(migrations = false)]
async fn parallel_requests_mint_at_most_the_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    // Every post comes from one test address: admit them all at once, so they meet at the lock.
    let admission = vec![(ADMISSION_ADDRESS, json!(64)), (ADMISSION_TENANT, json!(64))];
    let s = portal_stack(pool, connect, admission).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let max = s.h.state.settings.platform().magic_link_max_per_window();
    let n = usize::try_from(max).unwrap() + 3;
    let mut browsers = Vec::new();
    for _ in 0..n {
        browsers.push(pending(&s).await);
    }
    let answers = futures::future::join_all(
        browsers
            .iter()
            .map(|(jar, auth_request)| ask(&s, jar, auth_request, PORTAL_EMAIL)),
    )
    .await;
    let statuses: Vec<u16> = answers.iter().map(|a| a.status).collect();
    assert!(
        statuses.iter().all(|s| *s == 200),
        "every request answers the same page: {statuses:?}"
    );
    let minted = i64::try_from(links(&s, user.user_id).await.len()).unwrap();
    assert_eq!(minted, max, "at most the window's links");
    let throttled = named(&s, "sign-in.failed")
        .await
        .into_iter()
        .filter(|e| e["payload"]["details"]["reason"] == "throttled")
        .count();
    assert!(throttled >= 1, "the extra requests are throttled");
}

/// R10, C7: a link opened in another browser, without a shell base, confirms the account and then
/// answers the "You are signed in" page.
#[sqlx::test(migrations = false)]
async fn without_a_shell_base_the_redeem_answers_signed_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let (_, token) = link_for(&s, &user).await;
    let mut other = Jar::default();
    let (_, csrf) = land(&s, &mut other).await;
    let first = redeem(&s, &mut other, &token, &csrf, None).await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert!(first.body.contains(r#"id="magic-link-confirm""#), "{}", first.body);
    assert!(
        first.body.contains("p\u{2022}\u{2022}\u{2022}@example.test"),
        "the masked address"
    );
    assert!(other.session().is_none(), "no session before the confirmation");
    let confirm = hidden(&first.body, "confirm").unwrap();
    let second = redeem(&s, &mut other, &token, &csrf, Some(&confirm)).await;
    assert_eq!(second.status, 200, "{}", second.body);
    assert!(second.body.contains(r#"id="magic-link-signed-in""#), "{}", second.body);
    assert!(other.session().is_some(), "a session cookie");
    let key = s.session_key_of(user.user_id, &other);
    assert!(s.has_session(&key).await);
    assert!(
        links(&s, user.user_id).await.iter().all(|(_, _, open)| !open),
        "the link is spent"
    );
    assert!(
        !other.0.keys().any(|k| k.ends_with("-ml")),
        "the landing cookie is cleared"
    );
    let (_, csrf) = land(&s, &mut other).await;
    let again = redeem(&s, &mut other, &token, &csrf, Some(&confirm)).await;
    assert!(
        again.body.contains(r#"id="magic-link-expired""#),
        "a link works once: {}",
        again.body
    );
}

/// R13, C17: the address typed is the `sign-in.failed` actor login only: no other field holds it.
#[sqlx::test(migrations = false)]
async fn the_email_is_actor_login_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let typed = "Nobody@Example.test";
    let (_, answer) = request(&s, typed).await;
    assert_eq!(answer.status, 200);
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed.len(), 1);
    let mut event = failed[0].clone();
    assert_eq!(event["payload"]["actor"]["login"], "nobody@example.test");
    assert_eq!(event["payload"]["details"]["reason"], "unknown-login");
    event["payload"]["actor"]["login"] = Value::Null;
    let text = event.to_string().to_lowercase();
    assert!(!text.contains("nobody@example.test"), "{text}");
}

/// C3: a new link revokes the open one as `superseded` and cancels its mail.
#[sqlx::test(migrations = false)]
async fn a_new_link_supersedes_the_open_one(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let (_, first) = link_for(&s, &user).await;
    let (_, _second) = link_for(&s, &user).await;
    let rows = links(&s, user.user_id).await;
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].2 && rows[1].2, "only the newest link is open");
    let mut admin = s.tdb.admin().await;
    let reason: String = sqlx::query_scalar("SELECT revoke_reason FROM identity.claim_link WHERE id = $1")
        .bind(rows[0].0)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(reason, "superseded");
    let mut jar = Jar::default();
    let (_, csrf) = land(&s, &mut jar).await;
    let answer = redeem(&s, &mut jar, &first, &csrf, None).await;
    assert!(
        answer.body.contains(r#"id="magic-link-expired""#),
        "the old link is refused"
    );
}

/// C3: a change to the user (the `kn.inval.principal` rule and the sweep) revokes open sign-in
/// links as `user-changed`.
#[sqlx::test(migrations = false)]
async fn a_user_change_revokes_open_sign_in_links(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    link_for(&s, &user).await;
    assert_eq!(
        crate::claim::sweep(&s.h.state).await.unwrap(),
        0,
        "an active portal user keeps the link"
    );
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(1);
    let revoked = crate::claim::revoke_for_event(&s.h.state, s.tenant, user.user_id, later)
        .await
        .unwrap();
    assert_eq!(revoked.len(), 1);
    let other = s.user_with_kind("pam@example.test", "PORTAL").await;
    link_for(&s, &other).await;
    s.h.core
        .change_principal(s.tenant, other.user_id, |p| p.status = "INACTIVE".to_owned());
    assert_eq!(
        crate::claim::sweep(&s.h.state).await.unwrap(),
        1,
        "the sweep revokes it"
    );
    let mut admin = s.tdb.admin().await;
    let reasons: Vec<String> =
        sqlx::query_scalar("SELECT revoke_reason FROM identity.claim_link WHERE user_id = ANY($1) ORDER BY id")
            .bind(vec![user.user_id, other.user_id])
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(reasons, ["user-changed", "user-changed"]);
}

/// C3: `claim-links` refuses a portal target: a portal user never sets a password.
#[sqlx::test(migrations = false)]
async fn claim_links_refuse_portal_targets(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let caller = s.admin_caller().await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let answer = s.mint(caller.user_id, user.user_id).await;
    assert!(
        answer.status >= 400 && answer.status < 500,
        "{}: {}",
        answer.status,
        answer.body
    );
    assert!(links(&s, user.user_id).await.is_empty());
}

/// C8: the landing sets one cookie: host-prefixed on https, per tenant, `HttpOnly`,
/// `SameSite=Strict`, `Path=/`, no `Domain`, ten minutes.
#[sqlx::test(migrations = false)]
async fn the_landing_cookie_is_host_prefixed_strict_and_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let answer = s
        .send("GET", &format!("/{SLUG}/magic-link/continue"), None, &[], None)
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let cookies: Vec<String> = answer
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect();
    assert_eq!(cookies.len(), 1, "{cookies:?}");
    let name = format!("__Host-{}-{}-ml", s.h.state.settings.platform().cookie_name(), s.tenant);
    let (pair, attributes) = cookies[0].split_once("; ").unwrap();
    let (cookie, value) = pair.split_once('=').unwrap();
    assert_eq!(cookie, name);
    assert!(value.len() >= 32, "a random value");
    assert_eq!(attributes, "Path=/; Max-Age=600; HttpOnly; SameSite=Strict; Secure");
    let csrf = hidden(&answer.body, "csrf").unwrap();
    assert_eq!(
        csrf,
        crate::util::sha256_hex(value.as_bytes()),
        "the form carries its digest"
    );
    assert!(!answer.body.contains(value), "the cookie value is not in the page");
}

/// C10: the redeem in the browser that asked resumes the pending request, ends that browser's
/// previous session of the same user and starts a new one.
#[sqlx::test(migrations = false)]
async fn redemption_starts_a_new_session_and_ends_the_old(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let (mut jar, token) = link_for(&s, &user).await;
    let (_, csrf) = land(&s, &mut jar).await;
    let first = redeem(&s, &mut jar, &token, &csrf, None).await;
    assert_eq!(first.status, 303, "the same browser resumes: {}", first.body);
    assert!(
        first
            .location()
            .starts_with(&format!("{ISSUER_BASE}/{SLUG}/oauth2/authorize?")),
        "{}",
        first.location()
    );
    let old = s.session_key_of(user.user_id, &jar);
    assert!(s.has_session(&old).await);
    let events = named(&s, "sign-in.succeeded").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["payload"]["details"]["method"], "magic-link");

    // A second link in the same browser, which now holds the first session.
    let answer = s.authorize(&mut jar).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    let auth_request = answer.location_query().get("auth_request").cloned();
    let token = if let Some(auth_request) = auth_request {
        let asked = ask(&s, &jar, &auth_request, PORTAL_EMAIL).await;
        assert_eq!(asked.status, 200, "{}", asked.body);
        token_in(&mailed(&s, user.user_id).await.1)
    } else {
        // A live session answers authorize with a code: ask from a fresh request instead.
        let mut fresh = Jar::default();
        let answer = s.authorize(&mut fresh).await;
        let auth_request = answer.location_query()["auth_request"].clone();
        let asked = ask(&s, &fresh, &auth_request, PORTAL_EMAIL).await;
        assert_eq!(asked.status, 200, "{}", asked.body);
        token_in(&mailed(&s, user.user_id).await.1)
    };
    let (_, csrf) = land(&s, &mut jar).await;
    let mut answer = redeem(&s, &mut jar, &token, &csrf, None).await;
    if answer.body.contains(r#"id="magic-link-confirm""#) {
        let confirm = hidden(&answer.body, "confirm").unwrap();
        answer = redeem(&s, &mut jar, &token, &csrf, Some(&confirm)).await;
    }
    assert!(answer.status == 200 || answer.status == 303, "{}", answer.body);
    let new = s.session_key_of(user.user_id, &jar);
    assert_ne!(old, new, "a new session id");
    assert!(s.has_session(&new).await);
    assert!(!s.has_session(&old).await, "the old session is purged");
}

/// Redeem step 5 with kn-dev spec p5/03 C6: a sign-in link supersedes credential-class links only,
/// so the user's open verification link survives both its mint and its redeem.
#[sqlx::test(migrations = false)]
async fn a_sign_in_link_leaves_the_verification_link_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let manager = super::delivery::fixture_command_manager(&s).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let asked = super::delivery::command(&s, manager.user_id, user.user_id, "email-verifications").await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let (mut jar, token) = link_for(&s, &user).await;
    assert_eq!(s.open_links(user.user_id).await, 2, "one link of each class");
    let (_, csrf) = land(&s, &mut jar).await;
    let answer = redeem(&s, &mut jar, &token, &csrf, None).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    assert_eq!(s.open_links(user.user_id).await, 1, "the verification link stays open");
}

/// C18: the cleanup deletes spent sign-in links (and their mail intents) after the retention, and
/// keeps open ones and claim links.
#[sqlx::test(migrations = false)]
async fn spent_sign_in_links_are_deleted_after_retention(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    link_for(&s, &user).await;
    link_for(&s, &user).await;
    let rows = links(&s, user.user_id).await;
    let (spent, open) = (rows[0].0, rows[1].0);
    assert_eq!(
        crate::magic_link::cleanup::run_once(&s.h.state).await,
        0,
        "within the retention"
    );
    let retention = s.h.state.settings.platform().sign_in_link_retention();
    let days = i64::try_from(retention.as_secs() / 86_400).unwrap() + 1;
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.claim_link SET revoked_at = revoked_at - make_interval(days => $2::int), \
         updated_at = updated_at - make_interval(days => $2::int) WHERE id = $1",
    )
    .bind(spent)
    .bind(i32::try_from(days).unwrap())
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(crate::magic_link::cleanup::run_once(&s.h.state).await, 1);
    let left: Vec<Uuid> = links(&s, user.user_id).await.into_iter().map(|r| r.0).collect();
    assert_eq!(left, [open]);
    let intents: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE link_id = $1")
        .bind(spent)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(intents, 0, "its mail intent goes with it");
}

/// Kn-dev spec p5/05 C1, C6 (the invariant): a magic link is not a way around the second factor.
/// A `magic-link` row serves only `never`, so only an enrolled user has a step, and the landing,
/// which has no page for it, fails closed: the refusal page, no session, the link left unredeemed,
/// and `sign-in.failed` `mfa-required`.
#[sqlx::test(migrations = false)]
async fn the_step_follows_a_magic_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    s.seed_factor(user.user_id).await;
    let (mut jar, token) = link_for(&s, &user).await;
    let (_, csrf) = land(&s, &mut jar).await;
    let answer = redeem(&s, &mut jar, &token, &csrf, None).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert!(answer.body.contains(r#"id="magic-link-expired""#), "{}", answer.body);
    assert!(jar.session().is_none(), "no session cookie");
    assert!(named(&s, "sign-in.succeeded").await.is_empty());
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed.last().unwrap()["payload"]["details"]["reason"], "mfa-required");
    assert!(
        links(&s, user.user_id)
            .await
            .iter()
            .any(|(_, purpose, open)| purpose == "MAGIC_LINK" && *open),
        "the link is left open"
    );
}

/// Kn-dev spec p9/02 R33: the magic link's method is judged on the user's live assignments, not
/// the root profile. A method limited to the profile "Portal Team": a user holding it only at a
/// node (no root assignment) gets a link, redeems it, and the code binds that assignment; a user
/// with only a root assignment of another profile gets none.
#[sqlx::test(migrations = false)]
async fn a_non_root_assignment_signs_in_by_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let mut methods = portal_methods();
    methods["methods"][1]["profiles"] = json!(["Portal Team"]);
    s.h.core.set_sign_in(SignInStub::Data(methods));
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    s.h.core
        .remove_assignment(crate::testing::root_assignment(s.tenant, user.user_id));
    let node = s.h.core.add_node("Partners", None);
    let team =
        s.h.core
            .add_assignment(s.tenant, user.user_id, node, "Portal Team", &[]);

    let (mut jar, token) = link_for(&s, &user).await;
    let (_, csrf) = land(&s, &mut jar).await;
    let redeemed = redeem(&s, &mut jar, &token, &csrf, None).await;
    assert_eq!(redeemed.status, 303, "{}", redeemed.body);
    let answer = s.authorize(&mut jar).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    let code = answer.location_query()["code"].clone();
    let issued = s.redeem(&code).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    let claims = super::oauth_resources::claims_of(issued.json()["access_token"].as_str().unwrap());
    assert_eq!(claims["org_assignment"], json!(team));

    // The root profile alone does not pass.
    let other = s.user_with_kind("root-only@example.test", "PORTAL").await;
    let (_, asked) = request(&s, "root-only@example.test").await;
    assert_eq!(asked.status, 200, "{}", asked.body);
    assert!(links(&s, other.user_id).await.is_empty(), "no link");
}

/// A `PORTAL` user a node invitation created, `PENDING_ACTIVATION`, and the token of its
/// activating portal invite (kn-dev spec p9/07 R22).
async fn invited_portal(s: &Stack, caller: &Principal, email: &str) -> (Principal, String) {
    use core_events::invitations::Initiator;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let user = s.user_with_kind(email, "PORTAL").await;
    super::delivery::set_status(s, user.user_id, "PENDING_ACTIVATION").await;
    let oidc = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    // Invited at the root, so the link carries no `kn_org_node` (branding: `it::delivery`).
    let trigger = super::delivery::node_invitation_trigger_at(s, user.user_id, oidc, deadline, s.tenant, false).await;
    let decision =
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &kn_nats::EventContext::default())
            .await
            .unwrap();
    assert_eq!(decision, crate::delivery::store::Decision::IntentCommitted);
    assert_eq!(super::delivery::activating_links(s, user.user_id).await, vec![true]);
    let (purpose, url) = mailed(s, user.user_id).await;
    assert_eq!(purpose, Purpose::PortalInvite);
    (user, token_in(&url))
}

/// Kn-dev spec p9/07 R22 (decided, Craig, 2026-12-13): redeeming the portal invite a node
/// invitation mailed the `PORTAL` user it created signs that user in and activates it in the same
/// transaction, audited `user.status-changed`.
#[sqlx::test(migrations = false)]
async fn a_portal_invite_activates_its_invitee(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let caller = super::delivery::fixture_command_manager(&s).await;
    let (user, token) = invited_portal(&s, &caller, PORTAL_EMAIL).await;
    let mut other = Jar::default();
    let (_, csrf) = land(&s, &mut other).await;
    let first = redeem(&s, &mut other, &token, &csrf, None).await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert!(first.body.contains(r#"id="magic-link-confirm""#), "{}", first.body);
    assert_eq!(
        super::delivery::status_of(&s, user.user_id).await,
        "PENDING_ACTIVATION",
        "nothing is activated before the confirmation"
    );
    let confirm = hidden(&first.body, "confirm").unwrap();
    let second = redeem(&s, &mut other, &token, &csrf, Some(&confirm)).await;
    assert_eq!(second.status, 200, "{}", second.body);
    assert!(second.body.contains(r#"id="magic-link-signed-in""#), "{}", second.body);
    assert!(other.session().is_some(), "a session cookie");
    assert_eq!(super::delivery::status_of(&s, user.user_id).await, "ACTIVE");
    let activated = named(&s, "user.status-changed").await;
    assert_eq!(activated.len(), 1, "{activated:?}");
    assert_eq!(activated[0]["payload"]["user"], json!(user.user_id));
    assert_eq!(
        activated[0]["payload"]["details"],
        json!({"from": "PENDING_ACTIVATION", "to": "ACTIVE"})
    );
}

/// Kn-dev spec p9/07 R22: a portal invite activates nobody once its user was suspended or
/// deleted, and a pending portal user gets no sign-in link of its own asking: only the
/// invitation's link activates.
#[sqlx::test(migrations = false)]
async fn a_portal_invite_activates_no_suspended_invitee(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = portal_stack(pool, connect, Vec::new()).await;
    let caller = super::delivery::fixture_command_manager(&s).await;
    for (email, status) in [
        ("inactive@example.test", "INACTIVE"),
        ("locked@example.test", "LOCKED"),
        ("anonymized@example.test", "ANONYMIZED"),
    ] {
        let (user, token) = invited_portal(&s, &caller, email).await;
        super::delivery::set_status(&s, user.user_id, status).await;
        let mut other = Jar::default();
        let (_, csrf) = land(&s, &mut other).await;
        let answer = redeem(&s, &mut other, &token, &csrf, None).await;
        assert!(other.session().is_none(), "{status}: {}", answer.body);
        assert!(
            !answer.body.contains(r#"id="magic-link-confirm""#),
            "{status}: {}",
            answer.body
        );
        assert_eq!(super::delivery::status_of(&s, user.user_id).await, status, "{status}");
    }
    // A pending invitee asking for a sign-in link itself gets none.
    let (user, _) = invited_portal(&s, &caller, "asks@example.test").await;
    let (_, answer) = request(&s, "asks@example.test").await;
    assert_eq!(answer.status, 200);
    assert_eq!(
        links(&s, user.user_id).await.len(),
        1,
        "only the invitation's link: {:?}",
        links(&s, user.user_id).await
    );
    assert!(named(&s, "user.status-changed").await.is_empty());
}

/// Kn-dev spec p9/09 R18 with p9/07 R22: a pending invitee's portal invite judges a node-bound
/// magic link on the path of its assignment, as core's lookup does for an `ACTIVE` user. The
/// method is bound to North and the invitee assigned at North-East, below it, so only the path
/// (North-East, North, the root) allows it.
#[sqlx::test(migrations = false)]
async fn a_portal_invite_judges_a_node_method_on_the_path(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::Initiator;
    let s = portal_stack(pool, connect, Vec::new()).await;
    let caller = super::delivery::fixture_command_manager(&s).await;
    let user = s.user_with_kind(PORTAL_EMAIL, "PORTAL").await;
    let other = s.user_with_kind("other@example.test", "PORTAL").await;
    let north = super::delivery::node_assignment(&s, other.user_id, "North", false).await;
    let east = s.h.core.add_node("North-East", Some(north));
    {
        let mut admin = s.tdb.admin().await;
        sqlx::query("INSERT INTO org_node (id, tenant_id, parent_id, name, node_type) VALUES ($2, $1, $3, 'North-East', 'team')")
            .bind(s.tenant)
            .bind(east)
            .bind(north)
            .execute(&mut admin)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) \
             VALUES ($1, $2, $2, 0), ($1, $3, $2, 1), ($1, $1, $2, 2)",
        )
        .bind(s.tenant)
        .bind(east)
        .bind(north)
        .execute(&mut admin)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
             SELECT $1, $2, $3, $4, profile_id FROM org_assignment WHERE tenant_id = $2 AND org_node_id = $5",
        )
        .bind(Uuid::now_v7())
        .bind(s.tenant)
        .bind(user.user_id)
        .bind(east)
        .bind(north)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let mut data = portal_methods();
    let last = data["methods"].as_array().unwrap().len() - 1;
    data["methods"][last]["orgNodeId"] = json!(north);
    s.h.core.set_sign_in(SignInStub::Data(data));
    super::delivery::set_status(&s, user.user_id, "PENDING_ACTIVATION").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let oidc = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    let trigger = super::delivery::node_invitation_trigger_at(&s, user.user_id, oidc, deadline, east, false).await;
    let decision =
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &kn_nats::EventContext::default())
            .await
            .unwrap();
    assert_eq!(decision, crate::delivery::store::Decision::IntentCommitted);
    let (purpose, _) = mailed(&s, user.user_id).await;
    assert_eq!(
        purpose,
        Purpose::PortalInvite,
        "the method's node is on the assignment's path"
    );
}
