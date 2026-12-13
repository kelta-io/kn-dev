//! Spec p1/09b → Refresh grant, Tokens from a refresh, Refresh cookie (R4–R7, R12, R15, C1–C4,
//! C11, C19), over a migrated database: the `identity_refresh` cases that need one
//! (`identity_refresh::tests::*` and `::it::*`), `identity_cookie::tests::cleared_on_every_invalid_grant`,
//! the cookie cases of the Kelta Next suite, and `identity_oidc::it::code_reuse_revokes_refreshed_tokens_too`.

use super::*;
use crate::oidc::refresh::DEAD_TOKEN;
use crate::settings::{CLIENTS, CORS_ORIGINS, REFRESH_IDLE, REFRESH_MAX_AGE, REFRESH_RETRY_WINDOW};
use crate::testing::{BODY_CLIENT, OTHER_CLIENT, test_clients};

const COOKIE: &str = "__Secure-kn_rt";
const LISTED: &str = "https://app.example.test";

fn set_cookies(answer: &Answer) -> Vec<String> {
    answer
        .headers
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

/// The answer cleared the refresh cookie (same name and path, `Max-Age=0`).
fn clears_cookie(answer: &Answer) -> bool {
    set_cookies(answer)
        .iter()
        .any(|c| c.starts_with(&format!("{COOKIE}=;")) && c.contains("Path=/acme/oauth2/") && c.contains("Max-Age=0"))
}

fn error_of(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap_or_default().to_owned()
}

/// A stack whose clients include the body and confidential test clients.
async fn stack_with_clients(pool: PgPoolOptions, connect: PgConnectOptions, mut values: Vec<(&str, Value)>) -> Stack {
    values.push((CLIENTS, test_clients()));
    stack_with(pool, connect, values, false).await
}

impl Stack {
    /// A cookie client's refresh with `jar`'s cookies, `origin` and extra form pairs.
    async fn refresh_from(&self, jar: &Jar, origin: Option<&str>, extra: &[(&str, &str)]) -> Answer {
        let mut pairs = vec![("grant_type", "refresh_token"), ("client_id", CLIENT)];
        pairs.extend_from_slice(extra);
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let mut headers = vec![("cookie", jar.header())];
        if let Some(origin) = origin {
            headers.push(("origin", origin.to_owned()));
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
}

/// R4: a core failure at step 8 is `503` `temporarily_unavailable` with `Retry-After: 1`; the
/// token is not spent and the cookie is kept, so the same token refreshes once core answers. A
/// core call over `identity.core-call.timeout-ms` is this same `CoreError::Unavailable`
/// (`core_client::tests::every_call_has_a_timeout`).
#[sqlx::test(migrations = false)]
async fn core_timeout_is_503_and_spends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let before = Jar(refresh.0.clone());
    s.h.core.set_failing(true);
    let failed = s.refresh(&mut refresh).await;
    assert_eq!(failed.status, 503, "{}", failed.body);
    assert_eq!(failed.body, r#"{"error":"temporarily_unavailable"}"#);
    assert_eq!(failed.headers["retry-after"], "1");
    assert!(set_cookies(&failed).is_empty(), "the cookie is kept");
    assert_eq!(refresh.0, before.0);
    s.h.core.set_failing(false);
    let rotated = s.refresh(&mut refresh).await;
    assert_eq!(rotated.status, 200, "nothing was spent: {}", rotated.body);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
}

/// R5 (finding 9): another client's refresh token is `invalid_grant`, spends nothing and
/// revokes nothing; the owner refreshes with it afterwards.
#[sqlx::test(migrations = false)]
async fn other_clients_token_is_invalid_grant_and_revokes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect, Vec::new()).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let token = seeded.refresh.unwrap();
    let foreign = s.refresh_body(OTHER_CLIENT, &token, None).await;
    assert_eq!(foreign.status, 400);
    assert_eq!(error_of(&foreign), "invalid_grant");
    assert!(s.revoke_reasons(ada.user_id).await.is_empty(), "nothing revoked");
    assert_eq!(s.userinfo(&seeded.access).await.status, 200);
    let own = s.refresh_body(BODY_CLIENT, &token, None).await;
    assert_eq!(own.status, 200, "nothing spent: {}", own.body);
    assert!(own.json()["refresh_token"].as_str().is_some());
}

/// R5 (finding 11): unknown, foreign, revoked, spent and expired tokens get one body,
/// `error_description` included.
#[sqlx::test(migrations = false)]
async fn dead_foreign_and_unknown_tokens_share_one_body(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect, vec![(REFRESH_IDLE, json!(300))]).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let grace = s.user_with_password("grace@example.test", PASSWORD).await;
    let alan = s.user_with_password("alan@example.test", PASSWORD).await;
    let mut bodies = Vec::new();
    bodies.push(s.refresh_body(BODY_CLIENT, "no-such-token", None).await);

    let foreign = s.seed_grant(&ada, OTHER_CLIENT, None).await;
    bodies.push(
        s.refresh_body(BODY_CLIENT, foreign.refresh.as_deref().unwrap(), None)
            .await,
    );

    let spent = s.seed_grant(&grace, BODY_CLIENT, None).await;
    let spent_token = spent.refresh.unwrap();
    assert_eq!(s.refresh_body(BODY_CLIENT, &spent_token, None).await.status, 200);
    bodies.push(s.refresh_body(BODY_CLIENT, &spent_token, None).await);
    bodies.push(s.refresh_body(BODY_CLIENT, &spent_token, None).await);

    let expiring = s.seed_grant(&alan, BODY_CLIENT, None).await;
    s.h.clock.set(Timestamp::now());
    s.h.clock.advance(Duration::from_secs(301));
    bodies.push(
        s.refresh_body(BODY_CLIENT, expiring.refresh.as_deref().unwrap(), None)
            .await,
    );

    let expected = json!({ "error": "invalid_grant", "error_description": DEAD_TOKEN }).to_string();
    for (i, answer) in bodies.iter().enumerate() {
        assert_eq!(answer.status, 400, "case {i}: {}", answer.body);
        assert_eq!(answer.body, expected, "case {i}");
        assert_eq!(answer.headers["cache-control"], "no-store");
    }
    assert_eq!(s.revoke_reasons(grace.user_id).await, ["refresh-reuse"]);
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
    assert!(
        s.revoke_reasons(alan.user_id).await.is_empty(),
        "an expired token revokes nothing"
    );
}

/// R6: each rotation stores a token whose own expiry is a fresh idle window from the rotation
/// (on the database clock), inside the family's unchanged end.
#[sqlx::test(migrations = false)]
async fn rotation_starts_a_new_idle_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(REFRESH_IDLE, json!(300))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    assert_eq!(first["refresh_expires_in"], 300);
    let grant = s.grant_of(ada.user_id).await;
    let (_, family) = s.grant_times(grant).await;
    // Generation 0 was issued 200 s ago (database time moved instead of a clock).
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.grant_token SET refresh_expires_at = refresh_expires_at - interval '200 seconds' \
         WHERE grant_id = $1",
    )
    .bind(grant)
    .execute(&mut admin)
    .await
    .unwrap();
    let rotated = s.refresh(&mut refresh).await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    assert_eq!(rotated.json()["refresh_expires_in"], 300);
    let rows = s.token_rows(grant).await;
    let (old, new) = (&rows[0], &rows[1]);
    assert!(old.rotated && !new.rotated);
    let window = new.refresh_expires_us.unwrap() - new.created_us;
    assert!((299_000_000..=301_000_000).contains(&window), "{window} µs");
    assert!(
        new.refresh_expires_us.unwrap() >= old.refresh_expires_us.unwrap() + 190_000_000,
        "the new window starts at the rotation"
    );
    assert_eq!(s.grant_times(grant).await.1, family, "the family's end does not move");
}

/// R6: a token past its idle window is `invalid_grant` (test clock); inside it, it refreshes.
/// Expiry revokes nothing, and a cookie client's cookie is cleared.
#[sqlx::test(migrations = false)]
async fn idle_expired_token_is_invalid_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(REFRESH_IDLE, json!(300))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut inside) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let (_, outside) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    // The test clock starts now: the tokens' expiries are on the database clock.
    s.h.clock.set(Timestamp::now());
    s.h.clock.advance(Duration::from_secs(250));
    assert_eq!(s.refresh(&mut inside).await.status, 200, "inside the 300 s window");
    s.h.clock.advance(Duration::from_secs(60));
    let expired = s.refresh(&mut Jar(outside.0.clone())).await;
    assert_eq!(expired.status, 400, "{}", expired.body);
    assert_eq!(error_of(&expired), "invalid_grant");
    assert!(clears_cookie(&expired));
    assert!(s.revoke_reasons(ada.user_id).await.is_empty(), "expiry revokes nothing");
}

/// Review finding 3: step 9 re-checks the token's own expiry and its family's end on the
/// database clock, under the user lock. A token live on this process's clock at step 6 but
/// expired on the database's is `invalid_grant`, and nothing rotates or is revoked.
#[sqlx::test(migrations = false)]
async fn expiry_is_rechecked_on_the_database_clock_under_the_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let grace = s.user_with_password("grace@example.test", PASSWORD).await;
    let (_, idle) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let (_, family) = s.tokens(&mut Jar::default(), "grace@example.test").await;
    let (idle_grant, family_grant) = (s.grant_of(ada.user_id).await, s.grant_of(grace.user_id).await);
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.grant_token SET refresh_expires_at = now() - interval '1 second' WHERE grant_id = $1")
        .bind(idle_grant)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE identity.grant SET refresh_expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(family_grant)
        .execute(&mut admin)
        .await
        .unwrap();
    // This process's clock runs an hour behind the database's: step 6 sees both tokens live.
    s.h.clock.set(Timestamp::now() - Duration::from_secs(3600));
    for (jar, grant, case) in [(idle, idle_grant, "idle"), (family, family_grant, "family")] {
        let answer = s.refresh(&mut Jar(jar.0.clone())).await;
        assert_eq!(answer.status, 400, "{case}: {}", answer.body);
        assert_eq!(error_of(&answer), "invalid_grant", "{case}");
        assert!(clears_cookie(&answer), "{case}");
        let rows = s.token_rows(grant).await;
        assert_eq!(rows.len(), 1, "{case}: nothing rotated");
        assert!(!rows[0].rotated, "{case}");
    }
    assert!(s.revoke_reasons(ada.user_id).await.is_empty(), "expiry revokes nothing");
    assert!(s.revoke_reasons(grace.user_id).await.is_empty());
}

/// C3: with a family shorter than the idle limit every token ends at the family's end, and
/// after it the family is dead.
#[sqlx::test(migrations = false)]
async fn family_end_bounds_every_stored_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(REFRESH_MAX_AGE, json!(3600))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    assert_eq!(first["refresh_expires_in"], 3600);
    for _ in 0..2 {
        assert_eq!(s.refresh(&mut refresh).await.status, 200);
    }
    let grant = s.grant_of(ada.user_id).await;
    let (_, family) = s.grant_times(grant).await;
    let rows = s.token_rows(grant).await;
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(row.refresh_expires_us, family, "generation {}", row.generation);
    }
    s.h.clock.set(Timestamp::now());
    s.h.clock.advance(Duration::from_secs(3601));
    assert_eq!(error_of(&s.refresh(&mut refresh).await), "invalid_grant");
}

/// C3 (finding 22): a tenant value read when a token is issued: the stored token keeps its
/// expiry, the next one gets the tenant's shorter idle limit.
#[sqlx::test(migrations = false)]
async fn tenant_value_applies_to_new_tokens_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let grant = s.grant_of(ada.user_id).await;
    s.h.layers.set_tenant(
        s.tenant_id(),
        kn_settings::TenantLayer {
            tenant_id: s.tenant,
            edition: None,
            values: vec![kn_settings::TenantValue {
                scope: kn_settings::Scope::Tenant,
                profile_id: None,
                org_node_id: None,
                key: REFRESH_IDLE.into(),
                value: json!(600),
            }],
        },
    );
    s.h.state
        .settings
        .apply(&kn_nats::testing::reloaded_delivery())
        .await
        .unwrap();
    let before = s.token_rows(grant).await;
    let rotated = s.refresh(&mut refresh).await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    let after = s.token_rows(grant).await;
    assert_eq!(
        after[0].refresh_expires_us, before[0].refresh_expires_us,
        "the issued token keeps its expiry"
    );
    let window = after[0].refresh_expires_us.unwrap() - after[0].created_us;
    assert!(window > 29 * 86_400 * 1_000_000, "{window}");
    let window = after[1].refresh_expires_us.unwrap() - after[1].created_us;
    assert!((599_000_000..=601_000_000).contains(&window), "{window}");
}

/// R7: a refreshed ID token keeps `iss`, `sub`, `aud`, `azp`, `auth_time` and `sid` of the
/// sign-in, has a new `iat` and `at_hash`, and no `nonce`.
#[sqlx::test(migrations = false)]
async fn refreshed_id_token_keeps_sid_and_auth_time_and_has_no_nonce(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let original = claims_of(first["id_token"].as_str().unwrap());
    assert_eq!(original["nonce"], "n1");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let answer = s.refresh(&mut refresh).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let tokens = answer.json();
    let refreshed = claims_of(tokens["id_token"].as_str().unwrap());
    for claim in ["iss", "sub", "aud", "azp", "auth_time", "sid"] {
        assert_eq!(refreshed[claim], original[claim], "{claim}");
    }
    assert!(refreshed.get("nonce").is_none(), "{refreshed}");
    assert!(refreshed["iat"].as_i64() > original["iat"].as_i64());
    assert_eq!(
        refreshed["at_hash"],
        json!(crate::oidc::claims::at_hash(&access_of(&tokens)))
    );
    assert_ne!(
        claims_of(&access_of(&tokens))["jti"],
        claims_of(&access_of(&first))["jti"]
    );
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 3600);
    assert_eq!(answer.headers["cache-control"], "no-store");
    assert_eq!(answer.headers["pragma"], "no-cache");
}

/// R7, R15: a refresh may narrow the scope, never widen it. The narrowed scope reaches the new
/// access token only (no `openid`, no ID token); the grant keeps its scope. A wider or empty
/// scope is `invalid_scope` and spends nothing.
#[sqlx::test(migrations = false)]
async fn refresh_may_narrow_the_scope_never_widen_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    for wider in ["openid profile email address", "admin", ""] {
        let refused = s.refresh_from(&refresh, Some(ISSUER_BASE), &[("scope", wider)]).await;
        assert_eq!(refused.status, 400, "{wider:?}: {}", refused.body);
        assert_eq!(error_of(&refused), "invalid_scope", "{wider:?}");
        assert!(set_cookies(&refused).is_empty(), "the cookie is kept");
    }
    let narrowed = s
        .refresh_from(&refresh, Some(ISSUER_BASE), &[("scope", "profile email")])
        .await;
    assert_eq!(narrowed.status, 200, "nothing was spent: {}", narrowed.body);
    refresh.take(&narrowed);
    let tokens = narrowed.json();
    assert_eq!(tokens["scope"], "profile email");
    assert!(tokens.get("id_token").is_none(), "no openid, no ID token: {tokens}");
    assert_eq!(claims_of(&access_of(&tokens))["scope"], json!(["profile", "email"]));
    let full = s.refresh(&mut refresh).await;
    assert_eq!(full.status, 200);
    assert_eq!(
        full.json()["scope"],
        "openid profile email",
        "the grant keeps its scope"
    );
    assert!(full.json()["id_token"].as_str().is_some());
}

/// R12, X17: a grant older than the user's or the tenant's `statusChangedAt` is revoked at the
/// next refresh, even with the status back at `ACTIVE`.
#[sqlx::test(migrations = false)]
async fn grant_older_than_status_change_is_revoked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let grace = s.user_with_password("grace@example.test", PASSWORD).await;
    let (ada_tokens, mut ada_refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let (_, mut grace_refresh) = s.tokens(&mut Jar::default(), "grace@example.test").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    s.h.core.change_principal(s.tenant, ada.user_id, |_| {});
    let refused = s.refresh(&mut ada_refresh).await;
    assert_eq!(error_of(&refused), "invalid_grant");
    assert!(clears_cookie(&refused));
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["user-inactive"]);
    assert_eq!(s.userinfo(&access_of(&ada_tokens)).await.status, 401);

    s.h.core.set_status(s.tenant, "ACTIVE");
    s.h.state
        .tenants
        .apply(&kn_nats::testing::reloaded_delivery())
        .await
        .unwrap();
    let refused = s.refresh(&mut grace_refresh).await;
    assert_eq!(error_of(&refused), "invalid_grant", "{}", refused.body);
    assert_eq!(s.revoke_reasons(grace.user_id).await, ["tenant-inactive"]);
}

/// C4: the refreshed tokens take their claims from core's current data, not the sign-in's.
#[sqlx::test(migrations = false)]
async fn claims_come_from_current_data(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    // Kn-dev spec p9/02 R18: the root assignment's profile (the stub's default for a user without
    // one).
    assert_eq!(
        claims_of(&access_of(&first))["profile_name"],
        crate::testing::DEFAULT_PROFILE
    );
    let profile = Uuid::now_v7();
    s.h.core.put_principal(Principal {
        profile_id: Some(profile),
        profile_name: Some("Operators".into()),
        display_name: Some("Ada L.".into()),
        ..ada.clone()
    });
    let answer = s.refresh(&mut refresh).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let tokens = answer.json();
    let access = claims_of(&access_of(&tokens));
    assert_eq!(access["profile_name"], "Operators");
    assert_eq!(access["profile_id"], json!(profile));
    let id = claims_of(tokens["id_token"].as_str().unwrap());
    assert_eq!(id["name"], "Ada L.");
    assert_eq!(id["profile_name"], "Operators");
}

/// C4: an email change is not a status change: the grant lives on, with the new email.
#[sqlx::test(migrations = false)]
async fn email_change_keeps_the_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    s.h.core.put_principal(Principal {
        email: Some("ada.l@example.test".into()),
        ..ada.clone()
    });
    let answer = s.refresh(&mut refresh).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let access = claims_of(&access_of(&answer.json()));
    assert_eq!(access["email"], "ada.l@example.test");
    assert_eq!(access["sub"], json!(ada.user_id));
    assert_eq!(s.live_grants(ada.user_id).await, 1);
}

/// C4: a lookup that names another user, or nobody, revokes the grant (`user-inactive`).
#[sqlx::test(migrations = false)]
async fn lookup_of_another_user_revokes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let grace = s.user_with_password("grace@example.test", PASSWORD).await;
    let (_, mut ada_refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let (_, mut grace_refresh) = s.tokens(&mut Jar::default(), "grace@example.test").await;
    s.h.core
        .answer_lookup_with(s.tenant, "ada@example.test", Some(grace.user_id));
    s.h.core.answer_lookup_with(s.tenant, "grace@example.test", None);
    for refresh in [&mut ada_refresh, &mut grace_refresh] {
        let refused = s.refresh(refresh).await;
        assert_eq!(error_of(&refused), "invalid_grant", "{}", refused.body);
    }
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["user-inactive"]);
    assert_eq!(s.revoke_reasons(grace.user_id).await, ["user-inactive"]);
}

/// C1: two rotations of one token at once (both past steps 4–8, queued on the user lock): one
/// wins, the other is reuse, and the whole family ends, the winner's tokens included.
#[sqlx::test(migrations = false)]
async fn concurrent_rotation_one_wins_the_other_is_reuse(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let (mut a, mut b) = (Jar(refresh.0.clone()), Jar(refresh.0.clone()));
    let release = async {
        s.wait_for_lock_waiters(2).await;
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let ((ra, rb), ()) = tokio::join!(async { tokio::join!(s.refresh(&mut a), s.refresh(&mut b)) }, release);
    let mut statuses = [ra.status, rb.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "{} / {}", ra.body, rb.body);
    let (winner, mut winner_jar, loser) = if ra.status == 200 { (ra, a, rb) } else { (rb, b, ra) };
    assert_eq!(error_of(&loser), "invalid_grant");
    assert!(clears_cookie(&loser));
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);
    assert_eq!(error_of(&s.refresh(&mut winner_jar).await), "invalid_grant");
    for access in [access_of(&winner.json()), access_of(&first)] {
        assert_eq!(s.userinfo(&access).await.status, 401);
    }
}

/// C1, C10: reuse of any spent token revokes the grant and marks every live access token of
/// the family, each marker on kn-identity's outbox.
#[sqlx::test(migrations = false)]
async fn reuse_marks_every_live_access_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let stale = Jar(refresh.0.clone());
    let mut jtis = vec![claims_of(&access_of(&first))["jti"].as_str().unwrap().to_owned()];
    for _ in 0..2 {
        let answer = s.refresh(&mut refresh).await;
        assert_eq!(answer.status, 200);
        jtis.push(
            claims_of(&access_of(&answer.json()))["jti"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert!(s.queued().await.is_empty(), "no marker before the reuse");
    let reused = s.refresh(&mut Jar(stale.0.clone())).await;
    assert_eq!(
        reused.body,
        json!({ "error": "invalid_grant", "error_description": DEAD_TOKEN }).to_string()
    );
    assert!(clears_cookie(&reused));
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);
    let mut expected: Vec<String> = jtis
        .iter()
        .map(|j| marker_subject(Uuid::parse_str(j).unwrap()))
        .collect();
    expected.sort();
    assert_eq!(s.marker_subjects().await, expected);
    assert_eq!(
        error_of(&s.refresh(&mut refresh).await),
        "invalid_grant",
        "the live token ends too"
    );
}

/// C1 (finding 9): a revocation queued behind a rotation on the user lock runs after it, so it
/// marks the access token the rotation issued.
#[sqlx::test(migrations = false)]
async fn revoke_during_rotation_marks_the_new_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (first, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let mut rotating = Jar(refresh.0.clone());
    let rotation = s.refresh(&mut rotating);
    let revocation = async {
        s.wait_for_lock_waiters(1).await;
        s.revoke_with(&[("client_id", CLIENT)], &[("cookie", refresh.header())])
            .await
    };
    let release = async {
        s.wait_for_lock_waiters(2).await;
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (rotated, revoked, ()) = tokio::join!(rotation, revocation, release);
    assert_eq!(rotated.status, 200, "the rotation queued first: {}", rotated.body);
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    let new_access = access_of(&rotated.json());
    let mut expected = vec![
        marker_subject(Uuid::parse_str(claims_of(&access_of(&first))["jti"].as_str().unwrap()).unwrap()),
        marker_subject(Uuid::parse_str(claims_of(&new_access)["jti"].as_str().unwrap()).unwrap()),
    ];
    expected.sort();
    assert_eq!(s.marker_subjects().await, expected);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);
    assert_eq!(s.userinfo(&new_access).await.status, 401);
    assert_eq!(error_of(&s.refresh(&mut rotating).await), "invalid_grant");
}

/// C2: only SHA-256 hashes of the code and the refresh tokens reach the database.
#[sqlx::test(migrations = false)]
async fn only_the_hash_is_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let redeemed = s.redeem(&code).await;
    assert_eq!(redeemed.status, 200);
    let mut refresh = Jar::default();
    refresh.take(&redeemed);
    let mut tokens = vec![refresh.0[COOKIE].clone()];
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    tokens.push(refresh.0[COOKIE].clone());

    let mut admin = s.tdb.admin().await;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT row_to_json(g)::text FROM identity.grant g \
         UNION ALL SELECT row_to_json(t)::text FROM identity.grant_token t",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    for row in &rows {
        for value in tokens.iter().chain([&code]) {
            assert!(!row.contains(value.as_str()), "a token value is stored: {row}");
        }
    }
    let hashes: Vec<String> =
        sqlx::query_scalar("SELECT encode(refresh_hash, 'hex') FROM identity.grant_token ORDER BY generation")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    let expected: Vec<String> = tokens.iter().map(|t| crate::util::sha256_hex(t.as_bytes())).collect();
    assert_eq!(hashes, expected);
    let code_hash: String = sqlx::query_scalar("SELECT encode(code_hash, 'hex') FROM identity.grant")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(code_hash, crate::util::sha256_hex(code.as_bytes()));
}

/// C11, 09a C13: reusing a code revokes its grant with every token refreshed from it, and marks
/// each live access token.
#[sqlx::test(migrations = false)]
async fn code_reuse_revokes_refreshed_tokens_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let redeemed = s.redeem(&code).await;
    assert_eq!(redeemed.status, 200);
    let mut refresh = Jar::default();
    refresh.take(&redeemed);
    let mut accesses = vec![access_of(&redeemed.json())];
    for _ in 0..2 {
        let answer = s.refresh(&mut refresh).await;
        assert_eq!(answer.status, 200);
        accesses.push(access_of(&answer.json()));
    }
    let again = s.redeem(&code).await;
    assert_eq!(again.status, 400);
    assert_eq!(error_of(&again), "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["code-reuse"]);
    for access in &accesses {
        assert_eq!(s.userinfo(access).await.status, 401);
    }
    assert_eq!(error_of(&s.refresh(&mut refresh).await), "invalid_grant");
    let mut expected: Vec<String> = accesses
        .iter()
        .map(|a| marker_subject(Uuid::parse_str(claims_of(a)["jti"].as_str().unwrap()).unwrap()))
        .collect();
    expected.sort();
    assert_eq!(s.marker_subjects().await, expected);
}

/// C19: code redemption of a cookie client sets the refresh cookie and leaves the token out of
/// the body, which says when the family's current token ends.
#[sqlx::test(migrations = false)]
async fn code_redemption_sets_the_cookie_and_leaves_the_token_out_of_the_body(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let answer = s.redeem(&code).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let body = answer.json();
    assert!(body.get("refresh_token").is_none(), "{body}");
    assert_eq!(body["refresh_expires_in"], 2_592_000);
    let cookies = set_cookies(&answer);
    assert_eq!(cookies.len(), 1, "{cookies:?}");
    let (pair, attributes) = cookies[0].split_once(';').unwrap();
    let value = pair.strip_prefix(&format!("{COOKIE}=")).unwrap();
    assert_eq!(value.len(), 43);
    assert!(!answer.body.contains(value));
    assert_eq!(
        attributes,
        " Path=/acme/oauth2/; Max-Age=2592000; HttpOnly; SameSite=Strict; Secure"
    );
}

/// C19: a refresh reads the cookie alone and rotates it; the body has `refresh_expires_in` in
/// place of `refresh_token`, and the old cookie value is spent.
#[sqlx::test(migrations = false)]
async fn refresh_reads_the_cookie_and_rotates_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let old = refresh.0[COOKIE].clone();
    let answer = s.refresh(&mut refresh).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let new = refresh.0[COOKIE].clone();
    assert_ne!(old, new);
    assert!(!answer.body.contains(&new));
    let body = answer.json();
    assert!(body.get("refresh_token").is_none());
    assert_eq!(body["refresh_expires_in"], 2_592_000);
    assert_eq!(s.refresh(&mut refresh).await.status, 200, "the new cookie refreshes");
}

/// C19: a cookie client's refresh token is never a parameter: one in the body is refused, and
/// so is a refresh without the cookie; neither spends the cookie.
#[sqlx::test(migrations = false)]
async fn refresh_token_in_the_body_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let token = refresh.0[COOKIE].clone();
    for jar in [&refresh, &Jar::default()] {
        let refused = s
            .refresh_from(jar, Some(ISSUER_BASE), &[("refresh_token", &token)])
            .await;
        assert_eq!(refused.status, 400, "{}", refused.body);
        assert_eq!(error_of(&refused), "invalid_request");
        assert!(set_cookies(&refused).is_empty());
    }
    let missing = s.refresh_from(&Jar::default(), Some(ISSUER_BASE), &[]).await;
    assert_eq!(error_of(&missing), "invalid_request");
    assert_eq!(s.refresh(&mut refresh).await.status, 200, "nothing was spent");
}

/// C19: a cookie client's request from an unlisted `Origin`, or with none, is refused before
/// anything is read, redeemed or spent; a listed origin gets CORS with credentials.
#[sqlx::test(migrations = false)]
async fn unlisted_origin_is_refused_and_spends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let code = s.code(&mut jar, "ada@example.test").await;
    let redeem_body = form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT),
            ("client_id", CLIENT),
            ("code_verifier", VERIFIER),
        ])
        .finish();
    let refused = s
        .send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &[("origin", "https://evil.example.test".to_owned())],
            Some(("application/x-www-form-urlencoded", redeem_body)),
        )
        .await;
    assert_eq!(refused.status, 400);
    assert_eq!(error_of(&refused), "invalid_request");
    let redeemed = s.redeem(&code).await;
    assert_eq!(redeemed.status, 200, "the code was not spent: {}", redeemed.body);
    let mut refresh = Jar::default();
    refresh.take(&redeemed);

    for origin in [Some("https://evil.example.test"), Some("null"), None] {
        let answer = s.refresh_from(&refresh, origin, &[]).await;
        assert_eq!(answer.status, 400, "{origin:?}");
        assert_eq!(error_of(&answer), "invalid_request", "{origin:?}");
        assert!(answer.headers.get("access-control-allow-origin").is_none());
        assert!(answer.headers.get("access-control-allow-credentials").is_none());
        assert!(set_cookies(&answer).is_empty());
    }
    let listed = s.refresh_from(&refresh, Some(LISTED), &[]).await;
    assert_eq!(listed.status, 200, "nothing was spent: {}", listed.body);
    assert_eq!(listed.headers["access-control-allow-origin"], LISTED);
    assert_eq!(listed.headers["access-control-allow-credentials"], "true");
    assert_eq!(listed.headers["vary"], "Origin");
    refresh.take(&listed);
    let own = s.refresh_from(&refresh, Some(ISSUER_BASE), &[]).await;
    assert_eq!(own.status, 200, "the issuer's own origin: {}", own.body);
    assert!(
        own.headers.get("access-control-allow-origin").is_none(),
        "not listed for CORS"
    );
}

/// C19: reuse of a spent cookie clears the cookie.
#[sqlx::test(migrations = false)]
async fn reuse_clears_the_cookie(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut stale = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    let reused = s.refresh(&mut stale).await;
    assert_eq!(error_of(&reused), "invalid_grant");
    assert!(clears_cookie(&reused), "{:?}", set_cookies(&reused));
    assert!(stale.0.is_empty(), "the browser drops it");
}

/// C19 (`identity_cookie::tests::cleared_on_every_invalid_grant`): every `invalid_grant`
/// clears the cookie (unknown value, revoked grant, expired token, user check); no other
/// refusal does.
#[sqlx::test(migrations = false)]
async fn cleared_on_every_invalid_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(REFRESH_IDLE, json!(300))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let unknown = Jar([(COOKIE.to_owned(), "no-such-token".to_owned())].into());
    let answer = s.refresh_from(&unknown, Some(ISSUER_BASE), &[]).await;
    assert_eq!(error_of(&answer), "invalid_grant");
    assert!(clears_cookie(&answer), "unknown");

    let (tokens, revoked) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    s.end_session(
        &mut Jar::default(),
        "POST",
        &[("id_token_hint", tokens["id_token"].as_str().unwrap())],
    )
    .await;
    let answer = s.refresh_from(&revoked, Some(ISSUER_BASE), &[]).await;
    assert_eq!(error_of(&answer), "invalid_grant");
    assert!(clears_cookie(&answer), "revoked");

    let (_, inactive) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let (_, expiring) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let kept = s
        .refresh_from(&inactive, Some(ISSUER_BASE), &[("scope", "admin")])
        .await;
    assert_eq!(error_of(&kept), "invalid_scope");
    assert!(set_cookies(&kept).is_empty(), "invalid_scope keeps it");
    s.h.core.set_failing(true);
    let kept = s.refresh_from(&inactive, Some(ISSUER_BASE), &[]).await;
    assert_eq!(kept.status, 503);
    assert!(set_cookies(&kept).is_empty(), "503 keeps it");
    s.h.core.set_failing(false);
    s.h.core
        .change_principal(s.tenant, ada.user_id, |p| p.status = "INACTIVE".to_owned());
    let answer = s.refresh_from(&inactive, Some(ISSUER_BASE), &[]).await;
    assert_eq!(error_of(&answer), "invalid_grant");
    assert!(clears_cookie(&answer), "user check");

    s.h.clock.set(Timestamp::now());
    s.h.clock.advance(Duration::from_secs(301));
    let answer = s.refresh_from(&expiring, Some(ISSUER_BASE), &[]).await;
    assert_eq!(error_of(&answer), "invalid_grant");
    assert!(clears_cookie(&answer), "expired");
}

/// Kn-dev spec p8/03 helpers: a native refresh with a proof by `key`, the next token on success.
async fn native_refresh(s: &Stack, token: &str, key: &crate::oidc::dpop::testing::DeviceKey) -> Answer {
    s.refresh_proved(super::NATIVE, token, Some(&s.proof(key))).await
}

fn next_token(answer: &Answer) -> String {
    assert_eq!(answer.status, 200, "{}", answer.body);
    answer.json()["refresh_token"].as_str().unwrap().to_owned()
}

/// `(generation, superseded)` of every token of `grant`, oldest first.
async fn superseded(s: &Stack, grant: Uuid) -> Vec<(i32, bool)> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_as(
        "SELECT generation, superseded_at IS NOT NULL FROM identity.grant_token WHERE grant_id = $1 ORDER BY generation",
    )
    .bind(grant)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// Kn-dev spec p8/03 R8, R24: a live bound token presented with another key's proof ends the
/// family (`dpop-mismatch`) and writes one `token.dpop-mismatch` event on the containment lane.
#[sqlx::test(migrations = false)]
async fn dpop_mismatch_writes_the_containment_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let token = seeded.refresh.unwrap();

    let other = native_refresh(&s, &token, &DeviceKey::new()).await;
    assert_eq!(other.status, 400, "{}", other.body);
    assert_eq!(error_of(&other), "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["dpop-mismatch"]);
    assert_eq!(
        s.userinfo(&seeded.access).await.status,
        401,
        "the access token ends too"
    );
    let events = crate::audit::it::named(&s, "token.dpop-mismatch").await;
    assert_eq!(events.len(), 1, "{events:?}");
    let details = &events[0]["payload"]["details"];
    assert_eq!(details["clientId"], super::NATIVE);
    assert_eq!(details["grantsRevoked"], 1);
    assert!(
        !events[0].to_string().contains(&key.jkt()),
        "no thumbprint in the event"
    );
    assert_eq!(
        error_of(&native_refresh(&s, &token, &key).await),
        "invalid_grant",
        "the owner's key no longer refreshes"
    );
}

/// Kn-dev spec p8/03 R9: a spent token with the family's key while its successor is unused
/// supersedes the successor and rotates again; the superseded successor is never accepted.
#[sqlx::test(migrations = false)]
async fn retry_supersedes_the_successor_under_the_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let first = seeded.refresh.unwrap();
    let lost = next_token(&native_refresh(&s, &first, &key).await);

    let retried = next_token(&native_refresh(&s, &first, &key).await);
    assert_eq!(superseded(&s, seeded.grant).await, [(0, false), (1, true), (2, false)]);
    assert!(s.revoke_reasons(ada.user_id).await.is_empty(), "a retry is no reuse");
    assert!(
        crate::audit::it::named(&s, "token.reuse-detected").await.is_empty(),
        "no audit event"
    );

    let after = next_token(&native_refresh(&s, &retried, &key).await);
    let superseded_presented = native_refresh(&s, &lost, &key).await;
    assert_eq!(error_of(&superseded_presented), "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);
    assert_eq!(error_of(&native_refresh(&s, &after, &key).await), "invalid_grant");
}

/// Kn-dev spec p8/03 R9: past `identity.refresh.retry-window-seconds` (default 300) a spent token
/// presented with the family's key is reuse, and the family ends.
#[sqlx::test(migrations = false)]
async fn after_the_retry_window_it_is_reuse(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let first = seeded.refresh.unwrap();
    let successor = next_token(&native_refresh(&s, &first, &key).await);
    // The window is measured on the database clock: the successor is made 301 s old.
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.grant_token SET created_at = created_at - interval '301 seconds' \
         WHERE grant_id = $1 AND generation = 1",
    )
    .bind(seeded.grant)
    .execute(&mut admin)
    .await
    .unwrap();

    assert_eq!(error_of(&native_refresh(&s, &first, &key).await), "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);
    assert_eq!(error_of(&native_refresh(&s, &successor, &key).await), "invalid_grant");
}

/// Kn-dev spec p8/03 R9: a retry window of 0 turns the retry off: a spent token is reuse at once.
#[sqlx::test(migrations = false)]
async fn a_retry_window_of_zero_turns_it_off(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack_with(pool, connect, vec![(REFRESH_RETRY_WINDOW, json!(0))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let first = s.seed_native(&ada, &key, None).await.refresh.unwrap();
    next_token(&native_refresh(&s, &first, &key).await);

    assert_eq!(error_of(&native_refresh(&s, &first, &key).await), "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);
}

/// Kn-dev spec p8/03 R9, C1: a retry of the spent token and a rotation of its successor at once,
/// queued on the user lock: one wins, the other is reuse and ends the family.
#[sqlx::test(migrations = false)]
async fn concurrent_retry_and_rotation_one_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let first = seeded.refresh.unwrap();
    let successor = next_token(&native_refresh(&s, &first, &key).await);

    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let release = async {
        s.wait_for_lock_waiters(2).await;
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let ((ra, rb), ()) = tokio::join!(
        async { tokio::join!(native_refresh(&s, &first, &key), native_refresh(&s, &successor, &key)) },
        release
    );
    let mut statuses = [ra.status, rb.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "{} / {}", ra.body, rb.body);
    let loser = if ra.status == 200 { &rb } else { &ra };
    assert_eq!(error_of(loser), "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);
}

/// Kn-dev spec p8/03 R10: the native family follows the tenant's idle and absolute limits and
/// the client's 900 s access token.
#[sqlx::test(migrations = false)]
async fn native_family_follows_the_tenant_limits(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack_with(
        pool,
        connect,
        vec![(REFRESH_IDLE, json!(600)), (REFRESH_MAX_AGE, json!(3600))],
        false,
    )
    .await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let rotated = native_refresh(&s, seeded.refresh.as_deref().unwrap(), &key).await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    assert_eq!(rotated.json()["expires_in"], 900);
    let claims = claims_of(&access_of(&rotated.json()));
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 900);
    let rows = s.token_rows(seeded.grant).await;
    let (_, family) = s.grant_times(seeded.grant).await;
    let window = rows[1].refresh_expires_us.unwrap() - rows[1].created_us;
    assert!((599_000_000..=601_000_000).contains(&window), "{window}");
    let whole = family.unwrap() - rows[0].created_us;
    assert!((3_599_000_000..=3_601_000_000).contains(&whole), "{whole}");
}

/// Kn-dev spec p8/03 R15: the native client has no `Origin` rule: no `Origin`, an unlisted one
/// or `null` all refresh, and no CORS header is sent.
#[sqlx::test(migrations = false)]
async fn native_client_has_no_origin_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack_with(pool, connect, vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let mut token = s.seed_native(&ada, &key, None).await.refresh.unwrap();
    for origin in [None, Some("https://evil.example.test"), Some("null")] {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "refresh_token"),
                ("client_id", super::NATIVE),
                ("refresh_token", token.as_str()),
            ])
            .finish();
        let mut headers = vec![("dpop", s.proof(&key))];
        if let Some(origin) = origin {
            headers.push(("origin", origin.to_owned()));
        }
        let answer = s
            .send(
                "POST",
                &format!("/{SLUG}/oauth2/token"),
                None,
                &headers,
                Some(("application/x-www-form-urlencoded", body)),
            )
            .await;
        assert!(
            answer.headers.get("access-control-allow-origin").is_none(),
            "{origin:?}"
        );
        assert!(set_cookies(&answer).is_empty(), "{origin:?}");
        token = next_token(&answer);
    }
}

/// Kn-dev spec p9/02 R23: a refresh re-reads the grant's assignment under the lock: a suspended
/// one, or a node suspended over it, ends the grant with its reason.
#[sqlx::test(migrations = false)]
async fn a_suspended_assignment_ends_the_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    s.h.core
        .suspend_assignment(crate::testing::root_assignment(s.tenant, ada.user_id), Timestamp::now());
    let ended = s.refresh(&mut refresh).await;
    assert_eq!(error_of(&ended), "invalid_grant", "{}", ended.body);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["assignment-suspended"]);

    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "bob@example.test").await;
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, bob.user_id, node, "Sales", &[]);
    let switched = crate::it::switch::switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    s.h.core.suspend_node(node, true, Timestamp::now());
    let ended = s.refresh(&mut refresh).await;
    assert_eq!(error_of(&ended), "invalid_grant", "{}", ended.body);
    assert_eq!(s.revoke_reasons(bob.user_id).await, ["node-suspended"]);
}

/// Kn-dev spec p9/02 R23: a refresh that read the grant before a switch committed mints at the
/// binding it reads under the lock, never at the old one.
#[sqlx::test(migrations = false)]
async fn a_refresh_racing_a_switch_never_mints_the_old_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let grant = s.grant_of(ada.user_id).await;
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, ada.user_id, node, "Sales", &[]);
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let mut rotating = Jar(refresh.0.clone());
    let rotation = s.refresh(&mut rotating);
    let switch = async {
        s.wait_for_lock_waiters(1).await;
        // The switch's write, committed while the refresh waits on the lock.
        sqlx::query(
            "UPDATE identity.grant SET org_assignment_id = $2, org_node_id = $3, bound_at = now() WHERE id = $1",
        )
        .bind(grant)
        .bind(team)
        .bind(node)
        .execute(&mut holder)
        .await
        .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (rotated, ()) = tokio::join!(rotation, switch);
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    let access = claims_of(&access_of(&rotated.json()));
    assert_eq!(access["org_assignment"], json!(team));
    assert_eq!(access["profile_name"], "Sales");
}

/// Kn-dev spec p9/09: ada, with her root assignment and one at the node "Customer", signed in
/// through the `oidc` method `corp` bound to that node (the domain `example.test` `ACTIVE` there):
/// the federation stack, the node assignment the sign-in bound, the session jar and the refresh
/// cookie.
async fn signed_in_at_customer(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) -> (super::federation::Fed, Principal, Uuid, Jar, Jar) {
    use super::federation::{METHOD, fed, signed_in};
    let f = fed(pool, connect).await;
    let node = f.s.h.core.add_node("Customer", None);
    f.s.h
        .core
        .put_email_domain(f.s.tenant, "example.test", node, Some(METHOD), true);
    f.set_method(|m| m["orgNodeId"] = json!(node));
    let ada = f.s.user("ada@example.test").await;
    let team =
        f.s.h
            .core
            .add_assignment(f.s.tenant, ada.user_id, node, "Standard", &[]);
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    signed_in(&answer);
    let issued = f.s.redeem(&answer.location_query()["code"]).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    assert_eq!(
        claims_of(issued.json()["access_token"].as_str().unwrap())["org_assignment"],
        json!(team),
        "the one assignment the method allows"
    );
    let mut refresh = Jar::default();
    refresh.take(&issued);
    (f, ada, team, jar, refresh)
}

/// `corp` deleted and re-created under the same name, tenant-wide: a new id, no node.
fn recreate_tenant_wide(f: &super::federation::Fed) {
    f.set_method(|m| m["id"] = json!(Uuid::now_v7()));
}

/// Kn-dev spec p9/09 R30, C10: a node's policy tightened after a grant was bound ends nothing: the
/// refresh re-checks liveness only and keeps working; a new sign-in and a switch judge it.
#[sqlx::test(migrations = false)]
async fn a_tightened_policy_ends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let root = crate::testing::root_assignment(s.tenant, ada.user_id);
    let mut tightened = super::assignments::only(&["corp-sso"]);
    tightened.mfa_required = true;
    s.h.core.set_node_policy(s.tenant, tightened);
    for _ in 0..2 {
        let refreshed = s.refresh(&mut refresh).await;
        assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    }
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(s.revoke_reasons(ada.user_id).await.is_empty(), "nothing ended");
    // A switch is a bind: judged.
    let switched = super::switch::switch(&s, &mut refresh, &root.to_string()).await;
    assert_eq!(
        error_of(&switched),
        "insufficient_user_authentication",
        "{}",
        switched.body
    );
    // So is a new sign-in.
    let posted = s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD).await;
    assert_ne!(posted.status, 303, "{}", posted.location());
}

/// Kn-dev spec p9/09 R34, C13: a grant recorded `corp` at the customer's node by id; `corp`
/// re-created tenant-wide under the same name is not that method, so a switch to the root (which
/// the new row would allow) and even back to the customer's assignment are
/// `insufficient_user_authentication`; before the re-creation the switch to the customer's
/// assignment passes.
#[sqlx::test(migrations = false)]
async fn a_reused_method_name_grants_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, ada, team, _, mut refresh) = signed_in_at_customer(pool, connect).await;
    let root = crate::testing::root_assignment(f.s.tenant, ada.user_id);
    let switched = super::switch::switch(&f.s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    let refused = super::switch::switch(&f.s, &mut refresh, &root.to_string()).await;
    assert_eq!(
        error_of(&refused),
        "insufficient_user_authentication",
        "{}",
        refused.body
    );
    recreate_tenant_wide(&f);
    for target in [root, team] {
        let refused = super::switch::switch(&f.s, &mut refresh, &target.to_string()).await;
        assert_eq!(
            error_of(&refused),
            "insufficient_user_authentication",
            "{}",
            refused.body
        );
    }
}

/// Kn-dev spec p9/09 R34: a session that recorded `corp` at the customer's node signs in silently
/// while that method exists; once it is re-created tenant-wide under the same name, a silent
/// sign-in shows the sign-in page (`prompt=none`: `login_required`), and no code is issued.
#[sqlx::test(migrations = false)]
async fn a_silent_sign_in_ignores_a_reused_name(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, _, mut jar, _) = signed_in_at_customer(pool, connect).await;
    let silent = f.s.authorize(&mut jar).await;
    assert!(silent.location_query().contains_key("code"), "{}", silent.location());
    recreate_tenant_wide(&f);
    let again = f.s.authorize(&mut jar).await;
    assert!(!again.location_query().contains_key("code"), "{}", again.location());
    assert!(
        again.location().contains("/login?auth_request="),
        "{}",
        again.location()
    );
    let none = f.s.authorize_with(&mut jar, &[("prompt", "none")]).await;
    assert_eq!(
        none.location_query().get("error").map(String::as_str),
        Some("login_required"),
        "{}",
        none.location()
    );
}

/// Kn-dev spec p9/09 R34: deleting a node-bound method revokes every grant that recorded it and
/// purges its sessions, `method-removed`, through the revoke procedure; a tenant-wide method's
/// removal ends nothing (its grants allow nothing at their next bind instead); another user's
/// password grant is untouched.
#[sqlx::test(migrations = false)]
async fn removing_a_node_method_revokes_its_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, ada, _, jar, mut refresh) = signed_in_at_customer(pool, connect).await;
    let session = f.s.session_key_of(ada.user_id, &jar);
    let bob = f.s.user_with_password("bob@example.test", PASSWORD).await;
    f.s.tokens(&mut Jar::default(), "bob@example.test").await;
    let state = &f.s.h.state;
    let password = crate::testing::stub_method_id("password");
    let none = crate::method_removal::ended(state, f.s.tenant, password).await.unwrap();
    assert_eq!(
        none,
        crate::method_removal::Ended::default(),
        "tenant-wide: nothing ends"
    );
    let corp = crate::testing::stub_method_id(super::federation::METHOD);
    let ended = crate::method_removal::ended(state, f.s.tenant, corp).await.unwrap();
    assert_eq!((ended.grants, ended.sessions), (1, 1));
    assert_eq!(f.s.live_grants(ada.user_id).await, 0);
    assert_eq!(f.s.revoke_reasons(ada.user_id).await, ["method-removed"]);
    assert!(!f.s.has_session(&session).await, "the session is purged");
    assert_eq!(error_of(&f.s.refresh(&mut refresh).await), "invalid_grant");
    assert_eq!(f.s.live_grants(bob.user_id).await, 1);
    // Idempotent: every pod runs the handler.
    let again = crate::method_removal::ended(state, f.s.tenant, corp).await.unwrap();
    assert_eq!(again, crate::method_removal::Ended::default());
}
