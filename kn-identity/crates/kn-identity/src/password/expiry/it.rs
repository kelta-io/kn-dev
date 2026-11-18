//! Kn-dev spec p5/04 C7, C8 over a migrated database: `identity.password.max-age-days` at sign-in.
//! No stack moves its clock, so each test moves `password_set_at` back in the test database.

#![allow(clippy::unwrap_used)]

use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::it::password::hidden;
use crate::it::{Jar, NEW_PASSWORD, PASSWORD, REDIRECT, stack, stack_with};
use crate::pages::PASSWORD_EXPIRED_NOTICE;
use crate::settings::MAX_AGE_DAYS;

const FLAGGED_NOTICE: &str = "You must change your password before continuing.";

/// C7: a password older than the maximum signs in to the change form with the expired notice:
/// no session, no code, no failure counted, the hash kept as it is.
#[sqlx::test(migrations = false)]
async fn an_expired_password_goes_to_the_change_form(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(MAX_AGE_DAYS, json!(30))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 29).await;
    assert!(
        s.signs_in("ada@example.test", PASSWORD).await,
        "younger than the maximum"
    );
    s.age_password(ada.user_id, 31).await;
    let before = s.credential(ada.user_id).await.unwrap();
    let mut jar = Jar::default();
    let form = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    assert!(form.body.contains(PASSWORD_EXPIRED_NOTICE.en()), "{}", form.body);
    assert!(!form.body.contains(FLAGGED_NOTICE));
    assert!(jar.session().is_none(), "no session");
    let after = s.credential(ada.user_id).await.unwrap();
    assert_eq!(after.failed_attempts, 0);
    assert!(after.password_hash.expose() == before.password_hash.expose());
    assert!(!after.force_change, "an expiry is never stored");
}

/// C7: the maximum is read at each sign-in: raising it ends an expiry at once.
#[sqlx::test(migrations = false)]
async fn raising_the_maximum_ends_an_expiry_at_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(MAX_AGE_DAYS, json!(30))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 45).await;
    assert_eq!(
        s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD)
            .await
            .status,
        200
    );
    s.platform_value(MAX_AGE_DAYS, json!(60)).await;
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
    s.platform_value(MAX_AGE_DAYS, json!(40)).await;
    assert_eq!(
        s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD)
            .await
            .status,
        200,
        "lowering it expires the password at its next sign-in"
    );
}

/// C7: `0` never expires.
#[sqlx::test(migrations = false)]
async fn zero_never_expires(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(MAX_AGE_DAYS, json!(0))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 3_650).await;
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
}

/// C8: direct login of an expired password answers `403` `credentials_expired` like a flagged
/// one: no token, nothing counted.
#[sqlx::test(migrations = false)]
async fn direct_login_answers_credentials_expired_and_counts_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![
            ("identity.direct-login.enabled", json!(true)),
            (MAX_AGE_DAYS, json!(30)),
        ],
        true,
    )
    .await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 31).await;
    let answer = s.direct("ada@example.test", PASSWORD).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    assert_eq!(answer.json()["error"], "credentials_expired");
    assert_eq!(s.failed_attempts(ada.user_id).await, 0);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
}

/// C8: the change form of an expired password finishes the sign-in at the client, and the new
/// password has a new `password_set_at`.
#[sqlx::test(migrations = false)]
async fn the_expired_change_finishes_the_sign_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.platform_value(MAX_AGE_DAYS, json!(30)).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 31).await;
    let before = s.credential(ada.user_id).await.unwrap();
    let mut jar = Jar::default();
    let form = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let ticket = hidden(&form.body, "change_request");
    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
    assert!(done.location().starts_with(REDIRECT), "{}", done.location());
    assert!(jar.session().is_some(), "the sign-in finished");
    assert_eq!(s.h.core.logins(), vec![(s.tenant, ada.user_id)]);
    let redeemed = s.redeem(&done.location_query()["code"]).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let after = s.credential(ada.user_id).await.unwrap();
    assert!(after.password_set_at > before.password_set_at);
    assert!(
        s.signs_in("ada@example.test", NEW_PASSWORD).await,
        "the new password is not expired"
    );
}
