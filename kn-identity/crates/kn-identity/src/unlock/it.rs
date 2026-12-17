//! Kn-dev spec p5/04 C10 over a migrated database and the served route `POST I/account-unlocks`.

#![allow(clippy::unwrap_used)]

use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::it::delivery::fixture_command_manager;
use crate::it::{Answer, CLIENT, Check, PASSWORD, SLUG, Stack, stack_with};
use crate::settings::LOCKOUT_THRESHOLD;
use crate::store::sql;

const WRONG: &str = "incorrect synthetic password";

impl Stack {
    /// `POST I/account-unlocks` by `caller` for `user`.
    pub(crate) async fn unlock(&self, caller: Uuid, user: Uuid) -> Answer {
        let body = json!({"data": {"type": super::TYPE, "attributes": {"userId": crate::wire::wire(crate::wire::USER, user)}}}).to_string();
        self.send(
            "POST",
            &format!("/{SLUG}/account-unlocks"),
            Some(caller),
            &[],
            Some(("application/vnd.api+json", body)),
        )
        .await
    }

    /// A user locked by three wrong passwords.
    pub(crate) async fn locked_user(&self, email: &str) -> Uuid {
        let user = self.user_with_password(email, PASSWORD).await;
        for _ in 0..3 {
            assert!(matches!(self.check(email, WRONG).await, Check::Failed));
        }
        let credential = self.credential(user.user_id).await.unwrap();
        assert!(credential.locked_until.is_some(), "locked");
        user.user_id
    }
}

async fn locked_stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    stack_with(pool, connect, vec![(LOCKOUT_THRESHOLD, json!(3))], false).await
}

fn assert_unlocked(answer: &Answer, user: Uuid, was_locked: bool) {
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_eq!(answer.headers["content-type"], "application/vnd.api+json");
    let data = &answer.json()["data"];
    assert_eq!(data["type"], "account-unlocks");
    let id = crate::wire::stored(crate::wire::UNLOCK, data["id"].as_str().unwrap()).unwrap();
    assert_eq!(id.get_version_num(), 7);
    assert_eq!(data["attributes"]["userId"], crate::wire::wire(crate::wire::USER, user));
    assert_eq!(data["attributes"]["wasLocked"], was_locked);
    assert!(
        data["attributes"]["unlockedAt"]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .is_ok()
    );
}

/// C10: an unlock of a locked user clears the count and the lock in one transaction under the
/// user lock (it waits for a holder of the lock), and the user signs in again.
#[sqlx::test(migrations = false)]
async fn unlock_zeroes_the_count_and_the_lock_under_the_user_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = locked_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.locked_user("ada@example.test").await;
    assert!(
        matches!(s.check("ada@example.test", PASSWORD).await, Check::Failed),
        "locked"
    );
    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, user).await.unwrap();
    let (answer, ()) = tokio::join!(s.unlock(caller.user_id, user), async {
        s.wait_for_lock_waiters(1).await;
        let held = s.credential(user).await.unwrap();
        assert!(held.locked_until.is_some(), "nothing changes while the lock is held");
        barrier.commit().await.unwrap();
    });
    assert_unlocked(&answer, user, true);
    let credential = s.credential(user).await.unwrap();
    assert_eq!(credential.failed_attempts, 0);
    assert!(credential.locked_until.is_none());
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
}

/// C10 (review finding 3): an unlock of a user who is not locked changes nothing: a running count
/// stays as it is.
#[sqlx::test(migrations = false)]
async fn unlocking_a_running_count_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = locked_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    for _ in 0..2 {
        assert!(matches!(s.check("ada@example.test", WRONG).await, Check::Failed));
    }
    let before = s.credential(ada.user_id).await.unwrap();
    assert_unlocked(&s.unlock(caller.user_id, ada.user_id).await, ada.user_id, false);
    let after = s.credential(ada.user_id).await.unwrap();
    assert_eq!(after.failed_attempts, 2);
    assert_eq!(after.locked_until, before.locked_until);
    assert!(matches!(s.check("ada@example.test", WRONG).await, Check::Failed));
    assert!(
        s.credential(ada.user_id).await.unwrap().locked_until.is_some(),
        "the third failure still locks"
    );
}

/// C10: an unlock clears the count and the lock only: the change flag, the grants and the sessions
/// stay.
#[sqlx::test(migrations = false)]
async fn unlock_touches_no_flag_session_grant_or_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = locked_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.locked_user("ada@example.test").await;
    let principal = s.h.core.principal_of(s.tenant, user);
    s.seed_grant(&principal, CLIENT, None).await;
    s.flag(user).await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user).await.unwrap();
    let now = sql::fresh_now(&mut tx).await.unwrap();
    let key = crate::session::session_key(s.tenant, user, "synthetic-session");
    let session = crate::session::Session::new(now, now, "INTERNAL".to_owned(), std::time::Duration::from_secs(3600));
    crate::session::create(
        &s.h.state.kv,
        &tx,
        &lock,
        &key,
        &session,
        std::time::Duration::from_secs(3600),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let grants = s.live_grants(user).await;
    let links = s.open_links(user).await;
    let hash = s.credential(user).await.unwrap().password_hash;
    assert_unlocked(&s.unlock(caller.user_id, user).await, user, true);
    let after = s.credential(user).await.unwrap();
    assert!(after.force_change, "the flag stays");
    assert!(after.password_hash.expose() == hash.expose());
    assert_eq!(s.live_grants(user).await, grants);
    assert_eq!(s.open_links(user).await, links);
    assert!(s.has_session(&key).await, "the session stays");
}

/// C10: a `SERVICE` user has no password: `400` at `userId`.
#[sqlx::test(migrations = false)]
async fn unlock_of_a_service_user_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = locked_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let service = s.service_user().await;
    let answer = s.unlock(caller.user_id, service).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    let error = &answer.json()["errors"][0];
    assert_eq!(error["code"], "INVALID_PAYLOAD");
    assert_eq!(error["source"], json!({"pointer": "/data/attributes/userId"}));
}

/// C10: a tenant manager cannot unlock a platform administrator (spec p2/17's protection); the
/// lock stays.
#[sqlx::test(migrations = false)]
async fn a_tenant_manager_cannot_unlock_a_platform_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = locked_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.locked_user("root@example.test").await;
    let mut root = s.h.core.principal_of(s.tenant, user);
    root.platform_admin = true;
    s.h.core.put_principal(root);
    let answer = s.unlock(caller.user_id, user).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    assert!(s.credential(user).await.unwrap().locked_until.is_some());
}

/// C10: a failed sign-in that locks and an unlock of the same user serialize on the user lock:
/// the end state is one of the two orders, never a mix.
#[sqlx::test(migrations = false)]
async fn a_concurrent_failure_and_unlock_serialize(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = locked_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    for _ in 0..2 {
        assert!(matches!(s.check("ada@example.test", WRONG).await, Check::Failed));
    }
    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, ada.user_id).await.unwrap();
    let (answer, failed, ()) = tokio::join!(
        s.unlock(caller.user_id, ada.user_id),
        s.check("ada@example.test", WRONG),
        async {
            s.wait_for_lock_waiters(2).await;
            barrier.commit().await.unwrap();
        }
    );
    assert!(matches!(failed, Check::Failed));
    assert_eq!(answer.status, 201, "{}", answer.body);
    let was_locked = answer.json()["data"]["attributes"]["wasLocked"].as_bool().unwrap();
    let after = s.credential(ada.user_id).await.unwrap();
    if was_locked {
        // The third failure locked, then the unlock cleared.
        assert_eq!((after.failed_attempts, after.locked_until), (0, None));
    } else {
        // The unlock changed nothing, then the third failure locked.
        assert_eq!(after.failed_attempts, 3);
        assert!(after.locked_until.is_some());
    }
}
