//! Spec p1/09b → Browser sessions (C14, Q1, findings 7 and 22) through the routes, over a
//! migrated database: the `identity_sessions` cases that need one, and the session listing on
//! NATS.

use super::*;
use crate::settings::SESSION_IDLE;
use crate::store::kv::Bucket;

fn session_updates(s: &Stack) -> usize {
    s.h.kv
        .calls()
        .iter()
        .filter(|(op, bucket, ..)| *op == "update" && *bucket == Bucket::Sessions)
        .count()
}

fn is_login(answer: &Answer) -> bool {
    answer.location().starts_with(&format!("{ISSUER_BASE}/{SLUG}/login"))
}

/// C14: refresh, userinfo and the token endpoint never touch a session; only the authorization
/// endpoint does.
#[sqlx::test(migrations = false)]
async fn refresh_never_touches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let key = s.session_key_of(ada.user_id, &jar);
    s.h.clock.advance(Duration::from_secs(600));
    let before = session_updates(&s);
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(s.userinfo(access).await.status, 200);
    assert_eq!(
        session_updates(&s),
        before,
        "no touch outside the authorization endpoint"
    );
    let value =
        s.h.state
            .kv
            .read::<crate::session::Session>(Bucket::Sessions, &key, Timestamp::now())
            .await
            .unwrap()
            .unwrap()
            .value;
    assert_eq!(value.touched_at, value.auth_time);
    assert!(s.authorize(&mut jar).await.location().starts_with(REDIRECT));
    assert_eq!(session_updates(&s), before + 1, "the authorization endpoint touches");
}

/// C14, Q1: a session that idles out ends SSO, but the grants it issued keep refreshing (the two
/// lifetimes are separate).
#[sqlx::test(migrations = false)]
async fn idle_expiry_keeps_the_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (_, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    s.h.clock.advance(Duration::from_secs(1801));
    assert!(is_login(&s.authorize(&mut jar).await), "idle: the sign-in form again");
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    let refreshed = s.refresh(&mut refresh).await;
    assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    let access = refreshed.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(s.userinfo(&access).await.status, 200);
}

/// Finding 22: the idle limit is read when the session is used, so a shorter limit applies to a
/// live session at once (a setting change reaches the process through its config handler).
#[sqlx::test(migrations = false)]
async fn idle_limit_is_read_at_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    s.code(&mut jar, "ada@example.test").await;
    s.h.clock.advance(Duration::from_secs(400));
    assert!(
        s.authorize(&mut jar).await.location().starts_with(REDIRECT),
        "inside 1800 s; this use touches"
    );
    s.h.clock.advance(Duration::from_secs(400));
    s.h.layers
        .set_platform(crate::settings::tests::layers(vec![(SESSION_IDLE, json!(300))]));
    s.h.state
        .settings
        .apply(&kn_nats::testing::reloaded_delivery())
        .await
        .unwrap();
    assert!(
        is_login(&s.authorize(&mut jar).await),
        "400 s since the touch is past the new 300 s limit"
    );
}

/// Spec p1/09b → Listing on NATS 2.11: a headers-only listing of a user's keys finds their live
/// sessions only; the tenant listing finds each user with a key.
#[tokio::test]
async fn nats_listing_finds_a_users_live_keys() {
    use crate::session::{Session, list, session_key, users_with_sessions};
    use crate::store::kv::{KvStore, NatsKv};

    let (server, nats) = nats().await;
    crate::migrate::provision(&server.config(), crate::BUILD.name, crate::migrate::default_max_bytes)
        .await
        .unwrap();
    let nats_kv = Arc::new(NatsKv::new(nats.jetstream().clone(), Duration::from_secs(5)));
    let kv = KvStore::new(nats_kv.clone());
    let (tenant, other_tenant) = (Uuid::now_v7(), Uuid::now_v7());
    let (ada, bob) = (Uuid::now_v7(), Uuid::now_v7());
    let now = Timestamp::now();
    let session = Session::new(now, now, "INTERNAL".to_owned(), Duration::from_secs(600));
    let ttl = Duration::from_secs(600);
    for (t, user, id) in [
        (tenant, ada, "a1"),
        (tenant, ada, "a2"),
        (tenant, ada, "a3"),
        (tenant, bob, "b1"),
        (other_tenant, ada, "x1"),
    ] {
        kv.create(Bucket::Sessions, &session_key(t, user, id), &session, ttl, 4096)
            .await
            .unwrap();
    }
    // The raw purge `session::purge` sends (no database here, so no user lock).
    crate::store::kv::Kv::purge(&*nats_kv, Bucket::Sessions, &session_key(tenant, ada, "a2"), None)
        .await
        .unwrap();
    let listed = list(&kv, tenant, ada, now).await.unwrap();
    let mut keys: Vec<String> = listed.iter().map(|l| l.key.clone()).collect();
    keys.sort();
    let mut expected = vec![session_key(tenant, ada, "a1"), session_key(tenant, ada, "a3")];
    expected.sort();
    assert_eq!(keys, expected, "a purged key is not listed");
    assert!(listed.iter().all(|l| l.value.is_some()));
    let mut users = vec![ada, bob];
    users.sort_unstable();
    assert_eq!(users_with_sessions(&kv, tenant).await.unwrap(), users);
    assert!(list(&kv, tenant, Uuid::now_v7(), now).await.unwrap().is_empty());
}

/// Spec 09b → Ending (`locking.md`): a session that fails the user check at the authorization
/// endpoint is purged under the user lock. While another transaction holds the lock nothing is
/// purged; then the key is gone and the browser gets the form.
#[sqlx::test(migrations = false)]
async fn dead_session_is_purged_under_the_user_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    s.code(&mut jar, "ada@example.test").await;
    let key = s.session_key_of(ada.user_id, &jar);
    s.h.core
        .change_principal(s.tenant, ada.user_id, |p| p.status = "INACTIVE".to_owned());
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let mut browser = Jar(jar.0.clone());
    let release = async {
        s.wait_for_lock_waiters(1).await;
        assert!(s.has_session(&key).await, "nothing purged while another holds the lock");
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (answer, ()) = tokio::join!(s.authorize(&mut browser), release);
    assert!(is_login(&answer), "{}", answer.location());
    assert!(!s.has_session(&key).await, "the dead session is purged");
}
