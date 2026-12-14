//! Spec p1/09b → End-session (R8–R11, C5–C7, Q12, Q19, findings 1, 7 and 12), over a migrated
//! database: `identity_logout::it::*`, the end-session cases of `identity_oidc::it::*` and
//! `identity_cookie`'s end-session case.

use super::*;
use crate::oidc::logout;
use crate::session::{self, CookieValue};

const SIGNED_OUT_TO: &str = "http://localhost:5173/acme/login";

fn id_token(tokens: &Value) -> String {
    tokens["id_token"].as_str().unwrap().to_owned()
}

fn access_token(tokens: &Value) -> String {
    tokens["access_token"].as_str().unwrap().to_owned()
}

fn set_cookies(answer: &Answer) -> Vec<String> {
    answer
        .headers
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

fn session_cookie_name(s: &Stack) -> String {
    format!("__Host-kelta_auth_session-{}", s.tenant)
}

/// A stack whose admission admits more sign-ins in flight than the defaults (4 per address): an
/// admitted attempt holds its permit until the failure floor even when it succeeds (spec p2/11 →
/// Pre-authentication admission), so a test that signs in five times within the floor needs it.
async fn sign_ins_stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    let values = vec![
        (crate::settings::ADMISSION_TENANT, serde_json::json!(64)),
        (crate::settings::ADMISSION_ADDRESS, serde_json::json!(64)),
    ];
    stack_with(pool, connect, values, false).await
}

/// R8, R9, C5, C7: end-session revokes the session's grants (refresh and access), purges the
/// session, clears both cookies and returns to the client with `state`.
#[sqlx::test(migrations = false)]
async fn end_session_revokes_the_sessions_grants_and_signs_out(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let key = s.session_key_of(ada.user_id, &jar);
    let mut stale = Jar(jar.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);

    let answer = s
        .end_session(
            &mut jar,
            "POST",
            &[
                ("id_token_hint", &id_token(&tokens)),
                ("post_logout_redirect_uri", SIGNED_OUT_TO),
                ("state", "xyz"),
            ],
        )
        .await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    assert_eq!(answer.location(), format!("{SIGNED_OUT_TO}?state=xyz"));
    let cookies = set_cookies(&answer);
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with(&format!("{}=;", session_cookie_name(&s))) && c.contains("Max-Age=0")),
        "{cookies:?}"
    );
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with("__Secure-kn_rt=;") && c.contains("Max-Age=0")),
        "{cookies:?}"
    );

    assert_eq!(s.userinfo(&access_token(&tokens)).await.status, 401, "C5: access ends");
    let refused = s.refresh(&mut refresh).await;
    assert_eq!(refused.json()["error"], "invalid_grant", "C5: refresh ends");
    assert!(!s.has_session(&key).await, "the session key is purged");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["sign-out"]);
    for browser in [&mut jar, &mut stale] {
        let again = s.authorize(browser).await;
        assert!(
            again.location().starts_with(&format!("{ISSUER_BASE}/{SLUG}/login")),
            "R9: the sign-in form again: {}",
            again.location()
        );
    }
}

/// C6, Q19: one device signs out, the other keeps its session and grant; a browser with no
/// session still ends the hint's session; the same hint twice still answers like a sign-out.
#[sqlx::test(migrations = false)]
async fn end_session_keeps_the_users_other_sessions_and_works_twice(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (mut laptop, mut phone) = (Jar::default(), Jar::default());
    let (here, _) = s.tokens(&mut laptop, "ada@example.test").await;
    let (there, _) = s.tokens(&mut phone, "ada@example.test").await;

    let signed_out = s
        .end_session(&mut laptop, "GET", &[("id_token_hint", &id_token(&here))])
        .await;
    assert_eq!(signed_out.status, 200, "{}", signed_out.body);
    assert!(signed_out.body.contains("<title>Tenant acme</title>"));
    assert!(signed_out.body.contains("You are signed out."));
    assert_eq!(signed_out.headers["cache-control"], "no-store");
    let other = s.authorize(&mut phone).await;
    assert!(other.location().starts_with(REDIRECT), "the phone keeps its session");
    assert_eq!(s.userinfo(&access_token(&there)).await.status, 200);
    assert_eq!(s.live_grants(ada.user_id).await, 1, "the phone's grant stays");

    let again = s
        .end_session(
            &mut laptop,
            "GET",
            &[
                ("id_token_hint", &id_token(&here)),
                ("post_logout_redirect_uri", SIGNED_OUT_TO),
            ],
        )
        .await;
    assert_eq!(again.status, 302, "Q19: a revoked hint signs out again");

    let mut elsewhere = Jar::default();
    let remote = s
        .end_session(&mut elsewhere, "POST", &[("id_token_hint", &id_token(&there))])
        .await;
    assert_eq!(remote.status, 200);
    assert!(set_cookies(&remote).is_empty(), "no cookie to clear");
    assert_eq!(s.userinfo(&access_token(&there)).await.status, 401);
    let ended = s.authorize(&mut phone).await;
    assert!(
        ended.location().starts_with(&format!("{ISSUER_BASE}/{SLUG}/login")),
        "the hint's session ended without its cookie"
    );
    assert_eq!(s.live_grants(ada.user_id).await, 0);
}

/// Finding 12: another user's valid hint in this browser ends that user's session only; this
/// browser's session cookie gets no `Set-Cookie`.
#[sqlx::test(migrations = false)]
async fn another_users_hint_keeps_this_browsers_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.user_with_password("bob@example.test", PASSWORD).await;
    let (mut victim, mut attacker) = (Jar::default(), Jar::default());
    s.tokens(&mut victim, "ada@example.test").await;
    let (own, _) = s.tokens(&mut attacker, "bob@example.test").await;
    let victim_key = s.session_key_of(ada.user_id, &victim);

    let answer = s
        .end_session(&mut victim, "GET", &[("id_token_hint", &id_token(&own))])
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(
        set_cookies(&answer)
            .iter()
            .all(|c| !c.starts_with(&format!("{}=", session_cookie_name(&s)))),
        "the victim's cookie is not touched"
    );
    assert!(set_cookies(&answer).is_empty(), "nor the refresh cookie");
    assert!(s.has_session(&victim_key).await);
    assert!(s.authorize(&mut victim).await.location().starts_with(REDIRECT));
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(
        s.authorize(&mut attacker)
            .await
            .location()
            .starts_with(&format!("{ISSUER_BASE}/{SLUG}/login")),
        "the hint's own session ended"
    );
}

/// `identity_cookie::tests::end_session_clears_it_only_with_the_session_cookie` (spec 11 X16,
/// finding 12): the refresh cookie (and the session cookie) are cleared when the session cookie
/// is this user's or anonymous, never with another user's session cookie or with none.
#[sqlx::test(migrations = false)]
async fn end_session_clears_it_only_with_the_session_cookie(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = sign_ins_stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    s.user_with_password("bob@example.test", PASSWORD).await;
    let mut bob = Jar::default();
    s.tokens(&mut bob, "bob@example.test").await;
    let mut anonymous = Jar::default();
    s.authorize(&mut anonymous).await;
    assert!(
        anonymous
            .0
            .values()
            .any(|v| matches!(session::parse(v), Some(CookieValue::Anonymous(_)))),
        "an anonymous cookie"
    );
    let cases: [(&str, Jar, bool); 4] = [
        ("own session", Jar::default(), true),
        ("anonymous", anonymous, true),
        ("another user's session", bob, false),
        ("no cookie", Jar::default(), false),
    ];
    for (name, mut jar, clears) in cases {
        let mut own = Jar::default();
        let (tokens, _) = s.tokens(&mut own, "ada@example.test").await;
        if name == "own session" {
            jar = own;
        }
        let answer = s
            .end_session(&mut jar, "POST", &[("id_token_hint", &id_token(&tokens))])
            .await;
        assert_eq!(answer.status, 200, "{name}: {}", answer.body);
        let cookies = set_cookies(&answer);
        let refresh_cleared = cookies
            .iter()
            .any(|c| c.starts_with("__Secure-kn_rt=;") && c.contains("Max-Age=0"));
        let session_cleared = cookies
            .iter()
            .any(|c| c.starts_with(&format!("{}=;", session_cookie_name(&s))) && c.contains("Max-Age=0"));
        assert_eq!(refresh_cleared, clears, "{name}: {cookies:?}");
        assert_eq!(session_cleared, clears, "{name}: {cookies:?}");
        assert_eq!(cookies.len(), if clears { 2 } else { 0 }, "{name}: {cookies:?}");
    }
}

/// The hidden `logout_request` of a sign-out confirmation.
fn logout_request_of(page: &Answer) -> String {
    let marker = r#"name="logout_request" value=""#;
    let start = page.body.find(marker).unwrap() + marker.len();
    page.body[start..start + page.body[start..].find('"').unwrap()].to_owned()
}

impl Stack {
    /// `POST I/connect/logout/confirm` with `jar`'s cookies; the jar takes the answer's cookies.
    async fn confirm_sign_out(&self, jar: &mut Jar, ticket: &str) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("logout_request", ticket)
            .finish();
        let answer = self
            .send(
                "POST",
                &format!("/{SLUG}/connect/logout/confirm"),
                None,
                &[("cookie", jar.header())],
                Some(("application/x-www-form-urlencoded", body)),
            )
            .await;
        jar.take(&answer);
        answer
    }
}

/// `identity_logout::it::confirm_ends_only_the_cookie_session` (P4, C20): end-session without a
/// hint ends nothing until this browser confirms. The confirmation then ends only the browser's
/// own session (its grant revoked, `sign-out`; its key purged), keeps the user's other device,
/// clears both cookies and returns to the post-logout URI with `state`; the ticket is single
/// use. A KV failure in the effect answers `503`, ends nothing and spends the ticket. An
/// anonymous browser's confirmation ends nothing and still succeeds.
#[sqlx::test(migrations = false)]
async fn confirm_ends_only_the_cookie_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (mut laptop, mut phone) = (Jar::default(), Jar::default());
    let (here, mut here_refresh) = s.tokens(&mut laptop, "ada@example.test").await;
    let (there, _) = s.tokens(&mut phone, "ada@example.test").await;
    let laptop_key = s.session_key_of(ada.user_id, &laptop);
    let phone_key = s.session_key_of(ada.user_id, &phone);

    let page = s
        .end_session(
            &mut laptop,
            "GET",
            &[
                ("client_id", CLIENT),
                ("post_logout_redirect_uri", SIGNED_OUT_TO),
                ("state", "xyz"),
            ],
        )
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("Do you want to sign out?"));
    assert!(set_cookies(&page).is_empty(), "a session cookie is left as it is");
    assert_eq!(s.live_grants(ada.user_id).await, 2, "asking ends nothing");
    assert!(s.has_session(&laptop_key).await);
    assert_eq!(s.userinfo(&access_token(&here)).await.status, 200);

    let ticket = logout_request_of(&page);
    let done = s.confirm_sign_out(&mut laptop, &ticket).await;
    assert_eq!(done.status, 302, "{}", done.body);
    assert_eq!(done.location(), format!("{SIGNED_OUT_TO}?state=xyz"));
    let cookies = set_cookies(&done);
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with(&format!("{}=;", session_cookie_name(&s))) && c.contains("Max-Age=0")),
        "{cookies:?}"
    );
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with("__Secure-kn_rt=;") && c.contains("Max-Age=0")),
        "{cookies:?}"
    );
    assert!(!s.has_session(&laptop_key).await, "this browser's session ended");
    assert_eq!(s.userinfo(&access_token(&here)).await.status, 401);
    assert_eq!(s.refresh(&mut here_refresh).await.json()["error"], "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["sign-out"]);
    assert!(s.has_session(&phone_key).await, "the other device keeps its session");
    assert_eq!(s.userinfo(&access_token(&there)).await.status, 200);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(s.authorize(&mut phone).await.location().starts_with(REDIRECT));
    assert!(
        s.authorize(&mut laptop)
            .await
            .location()
            .starts_with(&format!("{ISSUER_BASE}/{SLUG}/login")),
        "R9: this browser signs in again"
    );
    let spent = s.confirm_sign_out(&mut Jar(laptop.0.clone()), &ticket).await;
    assert_eq!(spent.status, 400, "{}", spent.body);
    assert!(spent.body.contains("<title>Tenant acme</title>"));

    // A KV failure in the effect: 503, nothing ended, the ticket spent.
    let page = s.end_session(&mut phone, "POST", &[]).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let ticket = logout_request_of(&page);
    s.h.kv.set_failing_session_purges(true);
    let failed = s.confirm_sign_out(&mut phone, &ticket).await;
    s.h.kv.set_failing_session_purges(false);
    assert_eq!(failed.status, 503, "{}", failed.body);
    assert!(failed.body.contains("Sign-out did not finish. Try again."));
    assert!(set_cookies(&failed).is_empty());
    assert!(s.has_session(&phone_key).await);
    assert_eq!(s.live_grants(ada.user_id).await, 1, "the revocation rolled back");
    let retried = s.confirm_sign_out(&mut phone, &ticket).await;
    assert_eq!(retried.status, 400, "the ticket is spent: {}", retried.body);

    // An anonymous browser: the confirmation ends nothing and still signs out.
    let mut anonymous = Jar::default();
    let page = s.end_session(&mut anonymous, "GET", &[("state", "s")]).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(anonymous.0.len(), 1, "an anonymous id first");
    let done = s.confirm_sign_out(&mut anonymous, &logout_request_of(&page)).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body.contains("You are signed out."));
    assert!(anonymous.0.is_empty(), "both cookies cleared");
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(s.has_session(&phone_key).await);
}

/// Q12 (finding 9): a purge that fails answers `503` with the error page and revokes nothing; a
/// retry with the same hint finishes it.
#[sqlx::test(migrations = false)]
async fn purge_failure_is_503_and_a_retry_finishes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    let key = s.session_key_of(ada.user_id, &jar);
    let hint = id_token(&tokens);

    s.h.kv.set_failing_purges(true);
    let failed = s.end_session(&mut jar, "POST", &[("id_token_hint", &hint)]).await;
    assert_eq!(failed.status, 503, "{}", failed.body);
    assert!(failed.body.contains("<title>Tenant acme</title>"));
    assert!(failed.body.contains("Sign-out did not finish. Try again."));
    assert_eq!(failed.headers["retry-after"], "1");
    assert!(set_cookies(&failed).is_empty(), "the cookie stays for the retry");
    assert_eq!(s.live_grants(ada.user_id).await, 1, "the revocation rolled back");
    assert_eq!(s.userinfo(&access_token(&tokens)).await.status, 200);
    assert!(s.has_session(&key).await);

    s.h.kv.set_failing_purges(false);
    let retried = s.end_session(&mut jar, "POST", &[("id_token_hint", &hint)]).await;
    assert_eq!(retried.status, 200, "{}", retried.body);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
    assert_eq!(s.userinfo(&access_token(&tokens)).await.status, 401);
    assert!(!s.has_session(&key).await);
}

/// Finding 7: a touch that read the session before a sign-out finds the key gone and never
/// writes it back; a touch that wrote first does not fail the sign-out (the purge has no
/// expected sequence).
#[sqlx::test(migrations = false)]
async fn sign_out_wins_over_a_concurrent_touch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let idle = Duration::from_secs(1800);
    let later = Timestamp::now() + jiff::SignedDuration::from_secs(600);
    let ctx = s.ctx();
    for touch_first in [false, true] {
        let mut jar = Jar::default();
        s.code(&mut jar, "ada@example.test").await;
        let key = s.session_key_of(ada.user_id, &jar);
        let cookie = session::parse(&jar.session().unwrap()).unwrap();
        let read = session::read(&s.h.state.kv, &key, later, idle).await.unwrap().unwrap();
        let request = logout::Request {
            user: ada.user_id,
            sid: Some(read.value.public_sid),
            client_id: None,
            redirect_uri: None,
            state: None,
            confirmed: false,
        };
        let creates = || s.h.kv.calls().iter().filter(|(op, ..)| *op == "create").count();
        if touch_first {
            let touched = session::touch(&s.h.state.kv, &key, read, later, idle).await.unwrap();
            assert!(touched.is_some());
            let ended = logout::end(&s.h.state, &ctx, &request, Some(&cookie)).await.unwrap();
            assert_eq!(ended.sessions, 1);
        } else {
            let ended = logout::end(&s.h.state, &ctx, &request, Some(&cookie)).await.unwrap();
            assert_eq!(ended.sessions, 1);
            let before = creates();
            let touched = session::touch(&s.h.state.kv, &key, read, later, idle).await.unwrap();
            assert!(touched.is_none(), "the racing touch is no session");
            assert_eq!(creates(), before, "a touch never creates");
        }
        assert!(!s.has_session(&key).await, "touch_first={touch_first}");
        let purges: Vec<_> =
            s.h.kv
                .calls()
                .into_iter()
                .filter(|(op, bucket, ..)| *op == "purge" && *bucket == crate::store::kv::Bucket::Sessions)
                .collect();
        assert!(!purges.is_empty());
        assert!(
            purges.iter().all(|(_, _, revision, _)| revision.is_none()),
            "unconditional"
        );
    }
}

/// Findings 1 and 9: a code taken from a session that end-session, a deactivation, a
/// self-service password change or a forced change then ended is `invalid_grant` at redemption.
#[sqlx::test(migrations = false)]
async fn code_from_an_ended_session_is_invalid_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = sign_ins_stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    let kept = s.authorize(&mut jar).await.location_query()["code"].clone();
    let ended = s
        .end_session(&mut jar, "POST", &[("id_token_hint", &id_token(&tokens))])
        .await;
    assert_eq!(ended.status, 200);
    let refused = s.redeem(&kept).await;
    assert_eq!(refused.status, 400, "end-session: {}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");

    // Deactivation: the user sweep ends the session; a reactivation revives nothing.
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let mut other = Jar::default();
    let code = s.code(&mut other, "bob@example.test").await;
    let key = s.session_key_of(bob.user_id, &other);
    s.h.core
        .change_principal(s.tenant, bob.user_id, |p| p.status = "INACTIVE".to_owned());
    crate::sweeps::user_rule(&s.h.state, s.tenant_id(), bob.user_id)
        .await
        .unwrap();
    assert!(!s.has_session(&key).await);
    s.h.core
        .change_principal(s.tenant, bob.user_id, |p| p.status = "ACTIVE".to_owned());
    let refused = s.redeem(&code).await;
    assert_eq!(refused.status, 400, "deactivation: {}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");
    assert_eq!(s.live_grants(bob.user_id).await, 0);

    // Self-service password change (finding 13): every session ends, the caller's included, so
    // a code another browser got before the change is refused after it.
    s.user_with_password("carol@example.test", PASSWORD).await;
    let mut elsewhere = Jar::default();
    let code = s.code(&mut elsewhere, "carol@example.test").await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "carol@example.test").await;
    let body = json!({"data": {"type": "password-changes",
        "attributes": {"currentPassword": PASSWORD, "newPassword": NEW_PASSWORD}}});
    let changed = s
        .send(
            "POST",
            &format!("/{SLUG}/auth/password/change"),
            None,
            &[("authorization", format!("Bearer {}", access_token(&tokens)))],
            Some(("application/vnd.api+json", body.to_string())),
        )
        .await;
    assert_eq!(changed.status, 201, "{}", changed.body);
    let refused = s.redeem(&code).await;
    assert_eq!(refused.status, 400, "self-service change: {}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");

    // Forced change: a session from before the flag; the change at sign-in in another browser
    // ends it, so its code is refused.
    let dave = s.user_with_password("dave@example.test", PASSWORD).await;
    let mut before = Jar::default();
    let code = s.code(&mut before, "dave@example.test").await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.password_credential SET force_change = true WHERE user_id = $1")
        .bind(dave.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    let mut browser = Jar::default();
    let form = s.sign_in(&mut browser, "dave@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let marker = r#"name="change_request" value=""#;
    let start = form.body.find(marker).unwrap() + marker.len();
    let ticket = form.body[start..start + form.body[start..].find('"').unwrap()].to_owned();
    let done = s
        .form(
            &format!("/{SLUG}/change-password"),
            &browser,
            &[
                ("change_request", ticket.as_str()),
                ("authorize_url", &Stack::authorize_path(&[])),
                ("currentPassword", PASSWORD),
                ("newPassword", NEW_PASSWORD),
                ("confirmPassword", NEW_PASSWORD),
            ],
        )
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
    let refused = s.redeem(&code).await;
    assert_eq!(refused.status, 400, "forced change: {}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");
    let fresh = s.redeem(&done.location_query()["code"]).await;
    assert_eq!(fresh.status, 200, "the change's own code: {}", fresh.body);
}

/// Finding 1: a redemption and a sign-out of the same session meet at the user lock (the test
/// holds it until both wait). Whichever goes first, no grant of the session is left live.
#[sqlx::test(migrations = false)]
async fn redemption_racing_sign_out_leaves_no_live_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    let code = s.authorize(&mut jar).await.location_query()["code"].clone();
    let hint = id_token(&tokens);

    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, ada.user_id).await.unwrap();
    let mut browser = Jar(jar.0.clone());
    let pairs = [("id_token_hint", hint.as_str())];
    let (redeemed, signed_out, ()) =
        tokio::join!(s.redeem(&code), s.end_session(&mut browser, "POST", &pairs), async {
            s.wait_for_lock_waiters(2).await;
            barrier.commit().await.unwrap();
        });
    assert_eq!(signed_out.status, 200, "{}", signed_out.body);
    match redeemed.status {
        200 => {
            let access = redeemed.json()["access_token"].as_str().unwrap().to_owned();
            assert_eq!(s.userinfo(&access).await.status, 401, "redeemed first, then revoked");
        }
        _ => assert_eq!(redeemed.json()["error"], "invalid_grant", "signed out first"),
    }
    assert_eq!(s.live_grants(ada.user_id).await, 0);
}

/// Findings 6 and 17 (X19): the hint is a token. Neither a `GET` (hint in the query string) nor a
/// `POST` puts it, the session cookie or the refresh cookie into any tracing event, and the
/// `security` line names the user and the `sid`s only.
#[sqlx::test(migrations = false)]
async fn end_session_logs_no_hint(pool: PgPoolOptions, connect: PgConnectOptions) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    // See `full_flow_and_no_secret_reaches_tracing`: a second dispatcher keeps every callsite
    // asking this thread's default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut secrets = Vec::new();
    for method in ["GET", "POST"] {
        let mut jar = Jar::default();
        let (tokens, refresh) = s.tokens(&mut jar, "ada@example.test").await;
        let hint = id_token(&tokens);
        secrets.push(hint.clone());
        secrets.push(jar.session().unwrap());
        secrets.extend(refresh.0.values().cloned());
        let answer = s.end_session(&mut jar, method, &[("id_token_hint", &hint)]).await;
        assert_eq!(answer.status, 200, "{method}: {}", answer.body);
    }
    let lines = captured.0.lock().unwrap().clone();
    // One line per field (`Captured`).
    assert!(
        lines.iter().any(|l| l == "action=end_session.completed"),
        "the security line is written"
    );
    assert!(lines.iter().any(|l| l.contains(&ada.user_id.to_string())));
    for line in &lines {
        for secret in &secrets {
            assert!(!line.contains(secret.as_str()), "a secret reached tracing: {line}");
        }
    }
}
