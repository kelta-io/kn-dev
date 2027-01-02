//! Kn-dev spec p5/03: password recovery and email verification over the migrated database and
//! the served routes (the test map's `kn_identity::it::recovery::*` rows).
use super::*;
use crate::delivery::notify::testing::{answering, harness_broker, stamps};
use crate::delivery::store as delivery;
use crate::testing::SignInStub;
use std::collections::BTreeSet;

const RESET: &str = "PASSWORD_RESET";
const VERIFY: &str = "EMAIL_VERIFICATION";

fn forgot_path() -> String {
    format!("/{SLUG}/forgot-password")
}

async fn forgot(s: &Stack, jar: &Jar, email: &str) -> Answer {
    s.form(&forgot_path(), jar, &[("email", email)]).await
}

async fn forgot_for(s: &Stack, jar: &Jar, email: &str, auth_request: &str) -> Answer {
    s.form(&forgot_path(), jar, &[("email", email), ("auth_request", auth_request)])
        .await
}

/// Every link of `user` and `purpose`, open or not.
async fn links(s: &Stack, user: Uuid, purpose: &str) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM identity.claim_link WHERE user_id = $1 AND purpose = $2")
        .bind(user)
        .bind(purpose)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The newest intent of `user` and `purpose`: its id and the token of its link.
async fn mailed(s: &Stack, user: Uuid, purpose: &str) -> (Uuid, String) {
    let mut admin = s.tdb.admin().await;
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM identity.delivery_intent WHERE user_id = $1 AND purpose = $2 ORDER BY id DESC LIMIT 1",
    )
    .bind(user)
    .bind(purpose)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    tx.rollback().await.unwrap();
    let body: Value = serde_json::from_slice(request.bytes()).unwrap();
    let url = body["input"]["variables"]["actionUrl"].as_str().unwrap().to_owned();
    (id, url.split_once('#').unwrap().1.to_owned())
}

/// Notify took the mail (p2/17 R12): the link is a mailed link.
async fn accept(s: &Stack, intent: Uuid) {
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.delivery_intent SET state = 'ACCEPTED', message_id = $2, accepted_at = clock_timestamp(), \
         updated_at = clock_timestamp() WHERE id = $1",
    )
    .bind(intent)
    .bind(Uuid::now_v7())
    .execute(&mut admin)
    .await
    .unwrap();
}

/// How many `password-reset.refused` attempts `reason` counted.
async fn refusals(s: &Stack, reason: &str) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT COALESCE(sum(observed), 0)::bigint FROM identity.audit_window \
         WHERE event_type = 'password-reset.refused' AND reason = $1",
    )
    .bind(reason)
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// The revoke reasons of `user`'s claim links.
async fn link_revocations(s: &Stack, user: Uuid) -> Vec<String> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar("SELECT revoke_reason FROM identity.claim_link WHERE user_id = $1 AND revoked_at IS NOT NULL")
        .bind(user)
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

async fn claim_in(s: &Stack, jar: &Jar, token: &str, password: &str) -> Answer {
    s.form(
        &format!("/{SLUG}/claim"),
        jar,
        &[
            ("token", token),
            ("newPassword", password),
            ("confirmPassword", password),
        ],
    )
    .await
}

async fn verify(s: &Stack, token: &str) -> Answer {
    s.form(&format!("/{SLUG}/verify-email"), &Jar::default(), &[("token", token)])
        .await
}

async fn ask_verification(s: &Stack, caller: Uuid, target: Uuid) -> Answer {
    super::delivery::command(s, caller, target, "email-verifications").await
}

/// A user with a profile, so core admits it as a caller of its own verification.
async fn self_caller(s: &Stack, email: &str) -> Principal {
    let mut user = s.user(email).await;
    s.h.core
        .enable_security_fixture(s.h.state.db.clone(), Duration::from_secs(30));
    let profile = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query("INSERT INTO profile (id,tenant_id,name,updated_at) VALUES ($1,$2,$3,clock_timestamp())")
        .bind(profile)
        .bind(s.tenant)
        .bind(format!("Self {email}"))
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
        .bind(user.user_id)
        .bind(profile)
        .execute(&mut admin)
        .await
        .unwrap();
    user.profile_id = Some(profile);
    s.h.core.put_principal(user.clone());
    user
}

async fn make_grant_holder(s: &Stack, user: &mut Principal) {
    let mut admin = s.tdb.admin().await;
    sqlx::query("INSERT INTO platform_admin (id, grantee_tenant_id, grantee_user_id) VALUES ($1, $2, $3)")
        .bind(Uuid::now_v7())
        .bind(s.tenant)
        .bind(user.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    user.platform_admin = true;
    s.h.core.put_principal(user.clone());
}

async fn federate(s: &Stack, user: Uuid, email: &str) {
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO identity.federated_identity (id, tenant_id, user_id, provider, issuer, subject, linked_via, email_at_link) \
         VALUES ($1, $2, $3, 'corp', 'https://idp.example.test', $4, 'verified-email', $5)",
    )
    .bind(Uuid::now_v7())
    .bind(s.tenant)
    .bind(user)
    .bind(Uuid::now_v7().to_string())
    .bind(email)
    .execute(&mut admin)
    .await
    .unwrap();
}

/// R1, R12, C4: one page in one time for a known, an unknown, an inactive and a contended
/// address.
#[sqlx::test(migrations = false)]
async fn request_answers_after_the_floor_whatever_the_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let known = s.user_with_password("known@example.test", PASSWORD).await;
    let mut inactive = s.user("inactive@example.test").await;
    inactive.status = "INACTIVE".to_owned();
    s.h.core.put_principal(inactive);
    let floor = s.h.state.settings.platform().min_failure();
    let mut bodies = Vec::new();
    // A held user lock: the post's bounded try gives up within the floor (review finding 3).
    let scope = crate::store::scope(s.tenant_id());
    let mut held =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut held, known.user_id).await.unwrap();
    for email in ["known@example.test", "unknown@example.test", "inactive@example.test"] {
        let started = Instant::now();
        let answer = forgot(&s, &Jar::default(), email).await;
        assert!(started.elapsed() >= floor, "{email}: the floor");
        assert_eq!(answer.status, 200, "{email}: {}", answer.body);
        assert!(answer.body.contains(r#"id="password-reset-sent""#), "{}", answer.body);
        assert!(answer.headers.get("set-cookie").is_none());
        let names: BTreeSet<String> = answer.headers.keys().map(ToString::to_string).collect();
        bodies.push((answer.body.replace(email, "EMAIL"), names));
    }
    held.rollback().await.unwrap();
    assert!(bodies.windows(2).all(|w| w[0] == w[1]), "one body and one header set");
    assert_eq!(refusals(&s, crate::recovery::THROTTLED).await, 1);
    assert_eq!(refusals(&s, crate::recovery::UNKNOWN_LOGIN).await, 1);
    assert_eq!(refusals(&s, crate::recovery::INACTIVE_USER).await, 1);
    // Uncontended, the known address mints, and still answers the same page after the floor.
    let started = Instant::now();
    let answer = forgot(&s, &Jar::default(), "known@example.test").await;
    assert!(started.elapsed() >= floor);
    assert_eq!(answer.body.replace("known@example.test", "EMAIL"), bodies[0].0);
    assert_eq!(links(&s, known.user_id, RESET).await, 1);
}

/// R1, C4, step 5: no refusal reason reaches the answer or a log line.
#[sqlx::test(migrations = false)]
async fn no_reason_reaches_the_answer_or_a_log_line(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tracing_subscriber::layer::SubscriberExt as _;
    let s = stack(pool, connect).await;
    // After the migrations, whose SQL names the revoke reasons.
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(captured.clone());
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut inactive = s.user("gone@example.test").await;
    inactive.status = "INACTIVE".to_owned();
    s.h.core.put_principal(inactive);
    let mut answers = Vec::new();
    for email in ["nobody@example.test", "gone@example.test"] {
        answers.push(forgot(&s, &Jar::default(), email).await.body);
    }
    let lines = captured.0.lock().unwrap().join("\n");
    for reason in [
        crate::recovery::UNKNOWN_LOGIN,
        crate::recovery::INACTIVE_USER,
        crate::recovery::NOT_RECOVERABLE,
        crate::recovery::THROTTLED,
        crate::recovery::LINK_OPEN,
    ] {
        assert!(!lines.contains(reason), "{reason} in a log line");
        assert!(
            answers.iter().all(|body| !body.contains(reason)),
            "{reason} in the answer"
        );
    }
    assert!(!lines.contains("nobody@example.test"), "the address in a log line");
}

/// C15 (review finding 15): the tenant's hourly budget is shared by every user.
#[sqlx::test(migrations = false)]
async fn a_tenant_over_its_hourly_budget_mints_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![(crate::settings::RESET_TENANT_MAX, json!(10))],
        false,
    )
    .await;
    let mut users = Vec::new();
    for n in 0..11 {
        users.push(s.user_with_password(&format!("u{n}@example.test"), PASSWORD).await);
    }
    for user in &users {
        forgot(&s, &Jar::default(), user.login()).await;
    }
    let minted: i64 = {
        let mut admin = s.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM identity.claim_link WHERE purpose = 'PASSWORD_RESET'")
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(minted, 10);
    assert_eq!(links(&s, users[10].user_id, RESET).await, 0);
    assert_eq!(refusals(&s, crate::recovery::THROTTLED).await, 1);
}

/// R2: a user whose `password` method is not offered gets no link.
#[sqlx::test(migrations = false)]
async fn a_user_without_the_password_method_gets_no_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("sso-only@example.test", PASSWORD).await;
    let mut data = crate::testing::seeded_sign_in();
    data["methods"] = json!([{
        "name": "sso", "kind": "oidc", "label": null, "position": 0,
        "userTypes": ["INTERNAL"], "provider": "corp", "mfa": {"required": "never"},
    }]);
    s.h.core.set_sign_in(SignInStub::Data(data));
    let answer = forgot(&s, &Jar::default(), user.login()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(links(&s, user.user_id, RESET).await, 0);
    assert_eq!(refusals(&s, crate::recovery::NOT_RECOVERABLE).await, 1);
}

/// R2, review finding 5: a federated user without a password never gets one from a mailbox.
#[sqlx::test(migrations = false)]
async fn a_federated_user_without_a_password_gets_no_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user("federated@example.test").await;
    federate(&s, user.user_id, user.login()).await;
    forgot(&s, &Jar::default(), user.login()).await;
    assert_eq!(links(&s, user.user_id, RESET).await, 0);
    assert_eq!(refusals(&s, crate::recovery::NOT_RECOVERABLE).await, 1);
    // A federated user who also has a password may reset it.
    let both = s.user_with_password("both@example.test", PASSWORD).await;
    federate(&s, both.user_id, both.login()).await;
    forgot(&s, &Jar::default(), both.login()).await;
    assert_eq!(links(&s, both.user_id, RESET).await, 1);
}

/// R3, C6: parallel requests for one address mint at most the window's links.
#[sqlx::test(migrations = false)]
async fn parallel_requests_mint_at_most_the_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("parallel@example.test", PASSWORD).await;
    let max = s.h.state.settings.platform().recovery().max_per_window;
    let jars: Vec<Jar> = (0..(max + 3)).map(|_| Jar::default()).collect();
    let posts = jars.iter().map(|jar| forgot(&s, jar, user.login()));
    let answers = futures::future::join_all(posts).await;
    // The pre-authentication admission may refuse some posts (p2/11); none mints past the window.
    assert!(answers.iter().all(|a| a.status == 200 || a.status == 503));
    assert!(answers.iter().any(|a| a.status == 200));
    let minted = links(&s, user.user_id, RESET).await;
    assert!(minted >= 1 && u64::try_from(minted).unwrap() <= max, "{minted}");
    assert_eq!(
        s.open_links(user.user_id).await,
        1,
        "a new link supersedes the earlier one"
    );
}

/// R3: a link past its TTL answers the expired page and sets nothing.
#[sqlx::test(migrations = false)]
async fn an_expired_reset_link_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("expired@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.claim_link SET expires_at = clock_timestamp() - interval '1 second' WHERE user_id = $1",
    )
    .bind(user.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 400);
    assert!(answer.body.contains(LINK_EXPIRED_TEXT.en()), "{}", answer.body);
    assert!(answer.body.contains(r#"id="request-new-link""#), "C8: {}", answer.body);
    assert!(matches!(s.check(user.login(), PASSWORD).await, Check::Ok));
}

/// R7, C12: a reset writes a `KN_REVOCATIONS` marker for every live access token.
#[sqlx::test(migrations = false)]
async fn a_reset_writes_markers_for_live_access_tokens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("markers@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&user, CLIENT, None).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(s.live_grants(user.user_id).await, 0);
    let markers = s.marker_subjects().await;
    assert!(markers.contains(&marker_subject(seeded.jti)), "{markers:?}");
}

/// R7, C12: every refresh token is revoked; the refresh grant answers `invalid_grant`.
#[sqlx::test(migrations = false)]
async fn a_reset_revokes_every_refresh_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("refresh@example.test", PASSWORD).await;
    // The suite's client keeps its refresh token in a cookie (review finding 19).
    let (_, mut refresh) = s.tokens(&mut Jar::default(), user.login()).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200);
    let refreshed = s.refresh(&mut refresh).await;
    assert_eq!(refreshed.status, 400, "{}", refreshed.body);
    assert_eq!(refreshed.json()["error"], "invalid_grant");
}

/// R7, review finding 4: a session from before the reset is purged, and the old password no
/// longer proves anything.
#[sqlx::test(migrations = false)]
async fn a_sign_in_proven_before_a_reset_commits_no_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("race@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    s.code(&mut jar, user.login()).await;
    let key = s.session_key_of(user.user_id, &jar);
    assert!(s.has_session(&key).await);
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200);
    assert!(!s.has_session(&key).await, "every session ends");
    assert!(matches!(s.check(user.login(), PASSWORD).await, Check::Failed));
    assert!(matches!(s.check(user.login(), NEW_PASSWORD).await, Check::Ok));
}

/// R8, C5: the browser of the pending sign-in returns to it; another gets the shell's sign-in.
#[sqlx::test(migrations = false)]
async fn another_browser_gets_the_shell_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("platform.ui-base-url", json!("https://app.example.test"))],
        false,
    )
    .await;
    let user = s.user_with_password("resume@example.test", PASSWORD).await;
    for same in [true, false] {
        let mut jar = Jar::default();
        let started = s.authorize(&mut jar).await;
        let auth_request = started.location_query()["auth_request"].clone();
        forgot_for(&s, &jar, user.login(), &auth_request).await;
        let (_, token) = mailed(&s, user.user_id, RESET).await;
        let redeemer = if same { Jar(jar.0.clone()) } else { Jar::default() };
        let password = if same {
            NEW_PASSWORD
        } else {
            "second orbit lantern meadow 43"
        };
        let answer = claim_in(&s, &redeemer, &token, password).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        assert!(answer.body.contains(r#"id="tokens-notice""#), "{}", answer.body);
        if same {
            assert!(
                answer
                    .body
                    .contains("auth.example.test&#x2f;acme&#x2f;oauth2&#x2f;authorize?"),
                "{}",
                answer.body
            );
            let resumed = s.authorize(&mut jar).await;
            let page = s
                .send(
                    "GET",
                    &resumed.location().replace(ISSUER_BASE, ""),
                    None,
                    &[("cookie", jar.header())],
                    None,
                )
                .await;
            assert!(page.body.contains(r#"id="password-reset-notice""#), "{}", page.body);
            assert!(page.body.contains(user.login()), "the login is pre-filled");
        } else {
            assert!(
                answer.body.contains("app.example.test&#x2f;acme&#x2f;login"),
                "{}",
                answer.body
            );
            assert!(!answer.body.contains("oauth2/authorize"), "{}", answer.body);
        }
    }
}

/// C15: the address is only the refusal's `actor.login`, never another field.
#[sqlx::test(migrations = false)]
async fn the_email_is_actor_login_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    forgot(&s, &Jar::default(), "Who@Example.TEST").await;
    let mut admin = s.tdb.admin().await;
    let rows: Vec<(Option<String>, Option<Uuid>, Value)> = sqlx::query_as(
        "SELECT login, user_id, COALESCE(details, 'null'::jsonb) FROM identity.audit_window \
         WHERE event_type = 'password-reset.refused'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    let (login, user, details) = &rows[0];
    assert_eq!(login.as_deref(), Some("who@example.test"));
    assert!(user.is_none());
    assert!(!details.to_string().contains("example.test"), "{details}");
}

/// C1, p2/17 R13: a user change revokes the open reset link before it sets anything.
#[sqlx::test(migrations = false)]
async fn a_user_change_revokes_an_open_reset_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("changes@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE platform_user SET email = 'moved@example.test', updated_at = clock_timestamp() WHERE id = $1")
        .bind(user.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert_eq!(s.open_links(user.user_id).await, 0);
    assert!(
        link_revocations(&s, user.user_id)
            .await
            .iter()
            .any(|r| r == "user-changed")
    );
}

/// C13, review finding 12: the switch is re-checked when the link is redeemed.
#[sqlx::test(migrations = false)]
async fn the_switch_is_checked_at_redemption(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("switch@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    s.platform_value(crate::settings::RESET_ENABLED, json!(false)).await;
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert!(matches!(s.check(user.login(), PASSWORD).await, Check::Ok));
    assert!(
        link_revocations(&s, user.user_id)
            .await
            .iter()
            .any(|r| r == crate::recovery::NOT_RECOVERABLE)
    );
    let page = s.send("GET", &forgot_path(), None, &[], None).await;
    assert_eq!(page.status, 404, "{}", page.body);
}

/// C14, Q1: a platform-admin grant holder gets no link.
#[sqlx::test(migrations = false)]
async fn a_grant_holder_gets_no_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut user = s.user_with_password("root@example.test", PASSWORD).await;
    make_grant_holder(&s, &mut user).await;
    let answer = forgot(&s, &Jar::default(), user.login()).await;
    assert!(answer.body.contains(r#"id="password-reset-sent""#));
    assert_eq!(links(&s, user.user_id, RESET).await, 0);
    assert_eq!(refusals(&s, crate::recovery::NOT_RECOVERABLE).await, 1);
}

/// C16: ended reset and verification links go after the retention, with their final intents.
#[sqlx::test(migrations = false)]
async fn spent_links_are_deleted_after_retention(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("retained@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200);
    forgot(&s, &Jar::default(), user.login()).await;
    assert_eq!(
        crate::link_cleanup::run_once(&s.h.state).await,
        0,
        "inside the retention"
    );
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.claim_link SET created_at = now() - interval '40 days', expires_at = now() - interval '39 days', updated_at = now() - interval '39 days', redeemed_at = now() - interval '39 days' WHERE user_id = $1 AND redeemed_at IS NOT NULL")
        .bind(user.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(crate::link_cleanup::run_once(&s.h.state).await, 1);
    assert_eq!(links(&s, user.user_id, RESET).await, 1, "the open link stays");
}

/// A redeemed or revoked first-password or admin-reset link goes after the retention, as the other
/// kinds do. An expired one that nobody used stays: it still holds back the automatic invite.
#[sqlx::test(migrations = false)]
async fn ended_password_links_are_deleted_after_retention(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin_user = s.admin_caller().await;
    let (redeemed, revoked, unused, open) = (
        s.user("redeemed@example.test").await,
        s.user("revoked@example.test").await,
        s.user("unused@example.test").await,
        s.user("open@example.test").await,
    );
    for user in [&redeemed, &revoked, &unused, &open] {
        let answer = s.mint(admin_user.user_id, user.user_id).await;
        assert_eq!(answer.status, 201, "{}", answer.body);
    }
    let mut admin = s.tdb.admin().await;
    for (user, purpose, redeem, revoke) in [
        (&redeemed, "FIRST_PASSWORD", true, false),
        (&revoked, "ADMIN_RESET", false, true),
        (&unused, "FIRST_PASSWORD", false, false),
    ] {
        sqlx::query(
            "UPDATE identity.claim_link SET purpose = $2, created_at = now() - interval '40 days', \
             expires_at = now() - interval '39 days', updated_at = now() - interval '39 days', \
             redeemed_at = CASE WHEN $3 THEN now() - interval '39 days' END, \
             revoked_at = CASE WHEN $4 THEN now() - interval '39 days' END, \
             revoke_reason = CASE WHEN $4 THEN 'superseded' END WHERE user_id = $1",
        )
        .bind(user.user_id)
        .bind(purpose)
        .bind(redeem)
        .bind(revoke)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    assert_eq!(crate::link_cleanup::run_once(&s.h.state).await, 2);
    let mut left: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM identity.claim_link")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    left.sort();
    let mut kept = vec![unused.user_id, open.user_id];
    kept.sort();
    assert_eq!(left, kept);
}

/// C9, review finding 8: only a link whose intent Notify accepted stamps the address.
#[sqlx::test(migrations = false)]
async fn only_an_accepted_intent_stamps(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (notify, _, _server) = harness_broker(answering(|_| (axum::http::StatusCode::OK, json!({})))).await;
    let s = stack_with_notify(pool, connect, Vec::new(), false, None, Some(notify)).await;
    let user = s.user_with_password("stamp@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200);
    assert!(
        stamps(&s.h.state.notify).iter().all(|stamp| stamp.user != user.user_id),
        "not mailed"
    );
    let other = s.user_with_password("stamp2@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), other.login()).await;
    let (intent, token) = mailed(&s, other.user_id, RESET).await;
    accept(&s, intent).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200);
    let stamped: Vec<_> = stamps(&s.h.state.notify)
        .into_iter()
        .filter(|stamp| stamp.user == other.user_id)
        .collect();
    assert_eq!(stamped.len(), 1);
    assert_eq!(stamped[0].email, other.login());
}

/// C9, review finding 11: two posts of one verification link redeem it once.
#[sqlx::test(migrations = false)]
async fn parallel_verification_posts_redeem_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (notify, _, _server) = harness_broker(answering(|_| (axum::http::StatusCode::OK, json!({})))).await;
    let s = stack_with_notify(pool, connect, Vec::new(), false, None, Some(notify)).await;
    let user = self_caller(&s, "verify@example.test").await;
    let asked = ask_verification(&s, user.user_id, user.user_id).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    assert!(!asked.body.contains("verify-email#"));
    let (_, token) = mailed(&s, user.user_id, VERIFY).await;
    let (a, b) = tokio::join!(verify(&s, &token), verify(&s, &token));
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "{} / {}", a.body, b.body);
    let mut admin = s.tdb.admin().await;
    let redeemed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.claim_link WHERE user_id = $1 AND purpose = 'EMAIL_VERIFICATION' AND redeemed_at IS NOT NULL",
    )
    .bind(user.user_id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(redeemed, 1);
}

/// C11: a manager who is not a platform admin may ask for a member of its tenant.
#[sqlx::test(migrations = false)]
async fn a_tenant_manager_may_ask_for_a_member(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let manager = super::delivery::fixture_command_manager(&s).await;
    assert!(!manager.platform_admin);
    let member = s.user("member@example.test").await;
    let asked = ask_verification(&s, manager.user_id, member.user_id).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    assert_eq!(asked.json()["data"]["type"], "email-verifications");
    assert_eq!(asked.json()["data"]["attributes"]["state"], "PENDING");
    assert_eq!(asked.headers["cache-control"], "no-store");
    assert_eq!(links(&s, member.user_id, VERIFY).await, 1);
    // A member asking for another member is refused before the target is looked up.
    let other = s.user("other@example.test").await;
    let mut plain = member.clone();
    plain.profile_id = manager.profile_id;
    s.h.core.put_principal(plain);
    let refused = ask_verification(&s, member.user_id, other.user_id).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
}

/// C6 (p6/03 C2): a request supersedes an open invite of a user without a password, so a lost
/// invite mail is recovered; the reset link sets the first password.
#[sqlx::test(migrations = false)]
async fn a_request_supersedes_an_open_invite(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let manager = super::delivery::fixture_command_manager(&s).await;
    let user = s.user("invited@example.test").await;
    let invited = super::delivery::command(&s, manager.user_id, user.user_id, "user-invitations").await;
    assert_eq!(invited.status, 202, "{}", invited.body);
    forgot(&s, &Jar::default(), user.login()).await;
    assert_eq!(refusals(&s, crate::recovery::LINK_OPEN).await, 0);
    assert_eq!(links(&s, user.user_id, RESET).await, 1);
    assert_eq!(s.open_links(user.user_id).await, 1, "the reset link alone");
    assert_eq!(link_revocations(&s, user.user_id).await, ["superseded"]);
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200, "the first password");
}

/// C6 (review finding 7): a request never supersedes an open admin reset.
#[sqlx::test(migrations = false)]
async fn a_request_never_supersedes_an_admin_reset(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let manager = super::delivery::fixture_command_manager(&s).await;
    let user = s.user_with_password("reset-open@example.test", PASSWORD).await;
    let reset = super::delivery::command(&s, manager.user_id, user.user_id, "admin-password-resets").await;
    assert_eq!(reset.status, 202, "{}", reset.body);
    forgot(&s, &Jar::default(), user.login()).await;
    assert_eq!(refusals(&s, crate::recovery::LINK_OPEN).await, 1);
    assert_eq!(links(&s, user.user_id, RESET).await, 0);
    assert!(link_revocations(&s, user.user_id).await.is_empty());
}

/// C6: a verification link and a reset link are of two classes; neither supersedes the other.
#[sqlx::test(migrations = false)]
async fn a_verification_link_never_supersedes_a_reset_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let manager = super::delivery::fixture_command_manager(&s).await;
    let user = s.user_with_password("classes@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), user.login()).await;
    assert_eq!(ask_verification(&s, manager.user_id, user.user_id).await.status, 202);
    assert_eq!(s.open_links(user.user_id).await, 2, "one of each class");
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(
        s.claim(&token, NEW_PASSWORD).await.status,
        200,
        "the reset link still works"
    );
}

/// Verify step 3: core's `409` (another email) revokes the link and verifies nothing.
#[sqlx::test(migrations = false)]
async fn a_changed_email_answer_revokes_the_verification_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (notify, _, _server) = harness_broker(answering(|_| (axum::http::StatusCode::OK, json!({})))).await;
    let s = stack_with_notify(pool, connect, Vec::new(), false, None, Some(notify)).await;
    let user = self_caller(&s, "changed@example.test").await;
    assert_eq!(ask_verification(&s, user.user_id, user.user_id).await.status, 202);
    let (_, token) = mailed(&s, user.user_id, VERIFY).await;
    crate::delivery::notify::testing::answer_stamps(user.user_id, axum::http::StatusCode::CONFLICT);
    let answer = verify(&s, &token).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert!(answer.body.contains(r#"id="verify-email-expired""#), "{}", answer.body);
    assert_eq!(s.open_links(user.user_id).await, 0);
    assert!(
        link_revocations(&s, user.user_id)
            .await
            .iter()
            .any(|r| r == "user-changed")
    );
}

/// Kn-dev spec p9/02 R33: recovery judges the `password` method on the user's live assignments,
/// not the root profile. With the method limited to "Engineers", a user holding it only at a node
/// (no root assignment) gets a link and resets; a user with only a root assignment of another
/// profile gets none.
#[sqlx::test(migrations = false)]
async fn a_non_root_assignment_recovers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut data = crate::testing::seeded_sign_in();
    data["methods"][0]["profiles"] = json!(["Engineers"]);
    s.h.core.set_sign_in(SignInStub::Data(data));
    let root_only = s.user_with_password("root-only@example.test", PASSWORD).await;
    forgot(&s, &Jar::default(), root_only.login()).await;
    assert_eq!(links(&s, root_only.user_id, RESET).await, 0);

    let user = s.user_with_password("engineer@example.test", PASSWORD).await;
    s.h.core
        .remove_assignment(crate::testing::root_assignment(s.tenant, user.user_id));
    let node = s.h.core.add_node("Engineering", None);
    s.h.core.add_assignment(s.tenant, user.user_id, node, "Engineers", &[]);
    forgot(&s, &Jar::default(), user.login()).await;
    let (_, token) = mailed(&s, user.user_id, RESET).await;
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 200);
    assert!(matches!(s.check(user.login(), NEW_PASSWORD).await, Check::Ok));
}
