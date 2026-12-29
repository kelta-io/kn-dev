//! Kn-dev spec p5/04 C5, C6 over a migrated database and the served routes: the history's writes,
//! its check on every set, the refusal limit and the prune.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use kn_config::Secret;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::it::password::{access_of, hidden};
use crate::it::{Jar, NEW_PASSWORD, PASSWORD, Stack, stack, stack_with};
use crate::pages::{PASSWORD_CHANGED_MEANWHILE, PASSWORD_REUSED, TOO_MANY_ATTEMPTS};
use crate::password::verify;
use crate::settings::HISTORY_DEPTH;
use crate::store::sql;

pub(crate) const SECOND: &str = "harbor violet copper summit 19";
pub(crate) const THIRD: &str = "granite willow ember falcon 77";
pub(crate) const FOURTH: &str = "tundra pepper basalt orchid 31";

impl Stack {
    /// The user's history hashes, newest first (read as the database owner).
    pub(crate) async fn history(&self, user: Uuid) -> Vec<Secret<String>> {
        let mut admin = self.tdb.admin().await;
        let hashes: Vec<String> = sqlx::query_scalar(
            "SELECT password_hash FROM identity.password_history WHERE user_id = $1 ORDER BY replaced_at DESC, id DESC",
        )
        .bind(user)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        hashes.into_iter().map(Secret::new).collect()
    }

    /// Sets a platform value of kn-identity's own settings view and reloads it.
    pub(crate) async fn platform_value(&self, key: &str, value: Value) {
        self.h.layers.update_platform(|layers| {
            layers.values.retain(|v| v.key != key);
            layers.values.push(kn_settings::PlatformValue {
                scope: kn_settings::Scope::Platform,
                tier_id: None,
                key: key.to_owned(),
                value,
            });
        });
        self.h
            .state
            .settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
    }

    /// An access token of `email` (signed in with [`PASSWORD`]).
    pub(crate) async fn access(&self, email: &str) -> String {
        let (tokens, _) = self.tokens(&mut Jar::default(), email).await;
        access_of(&tokens)
    }
}

/// Whether `password` is the plain text of `hash`.
pub(crate) fn is(hash: &Secret<String>, password: &str) -> bool {
    match verify::scheme(hash.expose()) {
        verify::Scheme::Argon2(phc) => verify::argon2_verify(password.as_bytes(), phc, phc),
        verify::Scheme::Bcrypt(bcrypt) => verify::bcrypt_verify(password.as_bytes(), bcrypt),
        verify::Scheme::Never => false,
    }
}

fn assert_reused(answer: &crate::it::Answer) {
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert_eq!(
        answer.json()["errors"][0]["code"],
        "VALIDATION_FAILED",
        "{}",
        answer.body
    );
    assert_eq!(
        answer.json()["errors"][0]["detail"],
        PASSWORD_REUSED.en(),
        "{}",
        answer.body
    );
}

/// C5: each replace inserts the replaced hash in the same transaction and keeps the user's newest
/// `depth - 1` entries.
#[sqlx::test(migrations = false)]
async fn a_replace_writes_the_old_hash_and_prunes_to_depth(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    let mut current = PASSWORD;
    let mut expected = Vec::new();
    for next in [NEW_PASSWORD, SECOND, THIRD, FOURTH] {
        let done = s.change(Some(&access), current, next).await;
        assert_eq!(done.status, 201, "{}", done.body);
        expected.insert(0, current);
        expected.truncate(2);
        let history = s.history(ada.user_id).await;
        assert_eq!(history.len(), expected.len(), "depth 3 keeps two entries");
        for (hash, password) in history.iter().zip(&expected) {
            assert!(is(hash, password), "{password}");
        }
        current = next;
    }
}

/// C5: a rehash at sign-in, a failed sign-in and a refused set write no entry.
#[sqlx::test(migrations = false)]
async fn a_rehash_and_a_failure_write_no_entry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user("ada@example.test").await;
    s.store_hash(ada.user_id, &Secret::new(bcrypt::hash(PASSWORD, 4).unwrap()))
        .await;
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
    let rehashed = s.credential(ada.user_id).await.unwrap();
    assert!(
        rehashed.password_hash.expose().starts_with(verify::ARGON2_PREFIX),
        "rehashed"
    );
    assert!(!s.signs_in("ada@example.test", "wrong password here").await);
    let access = s.access("ada@example.test").await;
    let short = s.change(Some(&access), PASSWORD, "short").await;
    assert_eq!(short.status, 400, "{}", short.body);
    let wrong = s.change(Some(&access), "wrong password here", NEW_PASSWORD).await;
    assert_eq!(wrong.status, 400, "{}", wrong.body);
    assert!(s.history(ada.user_id).await.is_empty());
}

/// C5: the entry and the new hash commit together: a rolled-back replace leaves neither.
#[sqlx::test(migrations = false)]
async fn a_failed_commit_leaves_neither_entry_nor_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let before = s.credential(ada.user_id).await.unwrap();
    let next = Secret::new(verify::argon2_hash(NEW_PASSWORD.as_bytes(), Default::default()).unwrap());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, ada.user_id).await.unwrap();
    assert!(
        sql::change_password(&mut tx, &lock, before.id, &before.password_hash, &next, 3, None)
            .await
            .unwrap()
    );
    assert_eq!(sql::history::newest(&mut tx, &lock, 5).await.unwrap().len(), 1);
    tx.rollback().await.unwrap();
    assert!(s.history(ada.user_id).await.is_empty());
    let after = s.credential(ada.user_id).await.unwrap();
    assert!(after.password_hash.expose() == before.password_hash.expose());
}

/// C5: every path that replaces a password writes the replaced hash: the self-service change,
/// the forced change, the change after an expiry and spec p2/17's `ADMIN_RESET` link.
#[sqlx::test(migrations = false)]
async fn every_replace_path_writes_an_entry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;

    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    let history = s.history(ada.user_id).await;
    assert!(history.len() == 1 && is(&history[0], PASSWORD), "change");

    let bob = s.flagged_user("bob@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, "bob@example.test").await;
    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
    let history = s.history(bob.user_id).await;
    assert!(history.len() == 1 && is(&history[0], PASSWORD), "forced");

    let cy = s.user_with_password("cy@example.test", PASSWORD).await;
    s.platform_value(crate::settings::MAX_AGE_DAYS, json!(30)).await;
    s.age_password(cy.user_id, 31).await;
    let mut jar = Jar::default();
    let form = s.sign_in(&mut jar, "cy@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let ticket = hidden(&form.body, "change_request");
    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
    let history = s.history(cy.user_id).await;
    assert!(history.len() == 1 && is(&history[0], PASSWORD), "expired");
    s.platform_value(crate::settings::MAX_AGE_DAYS, json!(0)).await;

    let dee = s.user_with_password("dee@example.test", PASSWORD).await;
    let token = s.admin_reset_link(dee.user_id).await;
    let claimed = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(claimed.status, 200, "{}", claimed.body);
    let history = s.history(dee.user_id).await;
    assert!(history.len() == 1 && is(&history[0], PASSWORD), "admin reset");
}

/// C5 (review finding 8): removing a credential keeps the user's history and adds the removed
/// hash, so a later set cannot reuse it.
#[sqlx::test(migrations = false)]
async fn reset_admin_credential_keeps_the_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(sql::delete_credential(&mut tx, ada.user_id).await.unwrap());
    tx.commit().await.unwrap();
    assert!(s.credential(ada.user_id).await.is_none());
    let history = s.history(ada.user_id).await;
    assert_eq!(history.len(), 2);
    assert!(is(&history[0], NEW_PASSWORD), "the removed hash, newest");
    assert!(is(&history[1], PASSWORD));
}

/// C5: `identity.password_history` is a tenant table: a `TenantTx` sees only its tenant's rows.
#[sqlx::test(migrations = false)]
async fn rls_hides_another_tenants_entries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    let other = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
         VALUES ($1, 'beta', 'Beta', 'PROFESSIONAL', 'ACTIVE', now())",
    )
    .bind(other)
    .execute(&mut admin)
    .await
    .unwrap();
    let theirs = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform_user (id, tenant_id, email, user_type, status, updated_at) \
         VALUES ($1, $2, 'ada@example.test', 'INTERNAL', 'ACTIVE', now())",
    )
    .bind(theirs)
    .bind(other)
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO identity.password_history (id, tenant_id, user_id, password_hash, replaced_at) \
         VALUES ($1, $2, $3, 'synthetic-hash', now())",
    )
    .bind(Uuid::now_v7())
    .bind(other)
    .bind(theirs)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let seen: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM identity.password_history")
        .fetch_all(tx.conn())
        .await
        .unwrap();
    assert_eq!(seen, [ada.user_id]);
    let lock = sql::lock_user(&mut tx, theirs).await.unwrap();
    assert!(sql::history::newest(&mut tx, &lock, 5).await.unwrap().is_empty());
    tx.rollback().await.unwrap();
}

/// C6: the check runs in the hashing queue, one unit per hash: with too few free units the set
/// answers `503` with `Retry-After: 1` and changes nothing.
#[sqlx::test(migrations = false)]
async fn the_check_uses_the_hashing_queue(pool: PgPoolOptions, connect: PgConnectOptions) {
    // Five sign-ins and changes back to back from one address: each holds its admission until
    // the failure floor, so the default four in flight would refuse the sign-in below.
    let admission = vec![
        (crate::settings::ADMISSION_ADDRESS, json!(64)),
        (crate::settings::ADMISSION_TENANT, json!(64)),
    ];
    let s = stack_with(pool, connect, admission, false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    assert_eq!(s.change(Some(&access), NEW_PASSWORD, SECOND).await.status, 201);
    // Two entries and the new hash: three units, a queue of two.
    s.platform_value(crate::settings::HASH_QUEUE, json!(2)).await;
    let busy = s.change(Some(&access), SECOND, THIRD).await;
    assert_eq!(busy.status, 503, "{}", busy.body);
    assert_eq!(busy.headers["retry-after"], "1");
    assert!(s.signs_in("ada@example.test", SECOND).await, "nothing changed");
    s.platform_value(crate::settings::HASH_QUEUE, json!(3)).await;
    assert_eq!(s.change(Some(&access), SECOND, THIRD).await.status, 201);
    assert_eq!(s.history(ada.user_id).await.len(), 2);
}

/// C6 (review finding 1): no hash runs under the user lock: while a set verifies its history, a
/// failed sign-in of the same user takes the lock and commits.
#[sqlx::test(migrations = false)]
async fn no_hash_runs_under_the_user_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let (changed, ()) = tokio::join!(s.change(Some(&access), PASSWORD, NEW_PASSWORD), async {
        entered.notified().await;
        let failed = tokio::time::timeout(
            Duration::from_secs(10),
            s.check("ada@example.test", "wrong password here"),
        )
        .await
        .expect("the sign-in is not blocked by the verifying set");
        assert!(matches!(failed, crate::it::Check::Failed));
        assert_eq!(s.failed_attempts(ada.user_id).await, 1, "the failure committed");
        release.notify_one();
    });
    assert_eq!(changed.status, 201, "{}", changed.body);
}

/// C6: a replace that commits while a set verifies makes that set answer `409` `CONFLICT`; it
/// counts nothing and writes nothing.
#[sqlx::test(migrations = false)]
async fn a_concurrent_replace_during_verification_answers_conflict(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let (late, ()) = tokio::join!(s.change(Some(&access), PASSWORD, NEW_PASSWORD), async {
        entered.notified().await;
        let first = s.change(Some(&access), PASSWORD, SECOND).await;
        assert_eq!(first.status, 201, "{}", first.body);
        release.notify_one();
    });
    assert_eq!(late.status, 409, "{}", late.body);
    assert_eq!(late.json()["errors"][0]["code"], "CONFLICT");
    assert_eq!(late.json()["errors"][0]["detail"], PASSWORD_CHANGED_MEANWHILE.en());
    assert_eq!(s.failed_attempts(ada.user_id).await, 0);
    assert_eq!(s.history(ada.user_id).await.len(), 1, "only the winner's entry");
    assert!(s.signs_in("ada@example.test", SECOND).await);
}

/// C6 (review finding 2): each history refusal counts; at `identity.password.history-refusal-limit`
/// the set answers `429` `TOO_MANY_ATTEMPTS` before any hash, for any password, and never
/// touches the lockout count. A successful set after the window starts the count again.
#[sqlx::test(migrations = false)]
async fn history_refusals_answer_429_at_the_limit_and_never_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.h.core
        .password_policy_value("identity.password.history-refusal-limit", json!(3));
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    // The current password (step 2), then the history entry (step 3), then the current again.
    for reused in [NEW_PASSWORD, PASSWORD, NEW_PASSWORD] {
        assert_reused(&s.change(Some(&access), NEW_PASSWORD, reused).await);
    }
    let counts = s.h.state.hasher.counts();
    let before = (counts.argon2(), counts.bcrypt());
    let limited = s.change(Some(&access), NEW_PASSWORD, SECOND).await;
    assert_eq!(limited.status, 429, "{}", limited.body);
    assert_eq!(limited.json()["errors"][0]["code"], "TOO_MANY_ATTEMPTS");
    assert_eq!(limited.json()["errors"][0]["detail"], TOO_MANY_ATTEMPTS.en());
    let retry: u64 = limited.headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=3_600).contains(&retry), "{retry}");
    assert_eq!((counts.argon2(), counts.bcrypt()), before, "no hash at the limit");
    let credential = s.credential(ada.user_id).await.unwrap();
    assert_eq!(credential.failed_attempts, 0, "a refusal is not a sign-in failure");
    assert!(credential.locked_until.is_none());
    assert!(
        s.signs_in("ada@example.test", NEW_PASSWORD).await,
        "the user is not locked"
    );

    s.h.clock.advance(super::REFUSAL_WINDOW + Duration::from_secs(1));
    let access = s.access_with("ada@example.test", NEW_PASSWORD).await;
    let set = s.change(Some(&access), NEW_PASSWORD, SECOND).await;
    assert_eq!(set.status, 201, "{} {:?}", set.body, set.headers);
    assert!(
        super::limited(&s.h.state, s.tenant_id(), ada.user_id, 1)
            .await
            .unwrap()
            .is_none(),
        "a successful set clears the count"
    );
}

/// C6: spec p2/17's `ADMIN_RESET` link refuses a password of the history (checked by hash: the
/// link holder never typed the current one) and the current one.
#[sqlx::test(migrations = false)]
async fn the_admin_reset_link_refuses_a_history_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    assert_eq!(s.change(Some(&access), PASSWORD, NEW_PASSWORD).await.status, 201);
    let token = s.admin_reset_link(ada.user_id).await;
    for reused in [PASSWORD, NEW_PASSWORD] {
        let refused = s.claim(&token, reused).await;
        assert_eq!(refused.status, 400, "{}", refused.body);
        assert!(refused.body.contains(PASSWORD_REUSED.en()), "{}", refused.body);
    }
    let claimed = s.claim(&token, SECOND).await;
    assert_eq!(claimed.status, 200, "the link still works: {}", claimed.body);
    assert!(s.signs_in("ada@example.test", SECOND).await);
}

/// C5 (review finding 9): lowering `identity.password.history-depth` prunes every user of the
/// tenant to the new depth; raising it deletes nothing.
#[sqlx::test(migrations = false)]
async fn a_lowered_depth_prunes_the_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    // Five attempts from one address, each holding its admission permit until the failure floor: the
    // seeded limit of 4 refuses the fifth when the first four end within it.
    let values = vec![
        (HISTORY_DEPTH, json!(5)),
        (crate::settings::ADMISSION_ADDRESS, json!(8)),
    ];
    let s = stack_with(pool, connect, values, false).await;
    s.h.core.password_policy_value(HISTORY_DEPTH, json!(5));
    let prunes = super::Prunes::default();
    prunes.enqueue(None);
    prunes.run_once(&s.h.state).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let access = s.access("ada@example.test").await;
    let mut current = PASSWORD;
    for next in [NEW_PASSWORD, SECOND, THIRD, FOURTH] {
        assert_eq!(s.change(Some(&access), current, next).await.status, 201);
        current = next;
    }
    assert_eq!(s.history(ada.user_id).await.len(), 4);
    s.platform_value(HISTORY_DEPTH, json!(6)).await;
    prunes.enqueue(Some(s.tenant));
    prunes.run_once(&s.h.state).await;
    assert_eq!(s.history(ada.user_id).await.len(), 4, "a raised depth deletes nothing");
    s.platform_value(HISTORY_DEPTH, json!(2)).await;
    prunes.enqueue(Some(s.tenant));
    prunes.run_once(&s.h.state).await;
    let history = s.history(ada.user_id).await;
    assert_eq!(history.len(), 1, "depth 2 keeps one entry");
    assert!(is(&history[0], THIRD), "the newest");
}

impl Stack {
    /// [`Stack::access`] for a user whose password is `password`.
    pub(crate) async fn access_with(&self, email: &str, password: &str) -> String {
        let mut jar = Jar::default();
        let posted = self.sign_in(&mut jar, email, password).await;
        assert_eq!(posted.status, 303, "{}", posted.body);
        let answer = self.redeem(&posted.location_query()["code"]).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        access_of(&answer.json())
    }

    /// Moves `user`'s `password_set_at` `days` back (the expiry tests: no stack moves its clock).
    pub(crate) async fn age_password(&self, user: Uuid, days: i64) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "UPDATE identity.password_credential SET password_set_at = now() - make_interval(days => $2::int) \
             WHERE user_id = $1",
        )
        .bind(user)
        .bind(i32::try_from(days).unwrap())
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// Spec p2/17's `ADMIN_RESET` command for `user` by a manager: the mailed link's token.
    pub(crate) async fn admin_reset_link(&self, user: Uuid) -> String {
        let caller = crate::it::delivery::fixture_command_manager(self).await;
        let answer = crate::it::delivery::command(self, caller.user_id, user, "admin-password-resets").await;
        assert_eq!(answer.status, 202, "{}", answer.body);
        let id: Uuid = answer.json()["data"]["id"].as_str().unwrap().parse().unwrap();
        let scope = crate::store::scope(self.tenant_id());
        let mut tx = self
            .h
            .state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let lock = sql::lock_user(&mut tx, user).await.unwrap();
        let intent = crate::delivery::store::intent(&mut tx, &lock, id, 65_536)
            .await
            .unwrap()
            .unwrap();
        let request = self
            .h
            .state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65_536)
            .unwrap();
        tx.rollback().await.unwrap();
        let body: Value = serde_json::from_slice(request.bytes()).unwrap();
        body["input"]["variables"]["actionUrl"]
            .as_str()
            .unwrap()
            .split_once('#')
            .unwrap()
            .1
            .to_owned()
    }
}
