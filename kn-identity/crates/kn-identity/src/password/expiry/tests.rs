//! Kn-dev spec p5/04 C7: when a password has expired, and where the check runs in a sign-in.

#![allow(clippy::unwrap_used)]

use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::expired;
use crate::it::{Check, PASSWORD, stack};

#[test]
fn expired_at_set_at_plus_the_maximum() {
    let set_at: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
    let thirty = Some(SignedDuration::from_hours(30 * 24));
    let end: Timestamp = "2026-01-31T00:00:00Z".parse().unwrap();
    assert!(!expired(set_at, thirty, end - SignedDuration::from_secs(1)));
    assert!(expired(set_at, thirty, end));
    assert!(
        !expired(set_at, None, "2036-01-01T00:00:00Z".parse().unwrap()),
        "0: never"
    );
}

/// C7: the expiry is checked after every other sign-in check: a locked user whose password
/// expired gets the lock's failure, never the change form.
#[sqlx::test(migrations = false)]
async fn the_check_runs_after_every_other_sign_in_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.platform_value(crate::settings::MAX_AGE_DAYS, json!(30)).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 31).await;
    assert!(matches!(s.check("ada@example.test", PASSWORD).await, Check::MustChange));
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.password_credential SET locked_until = now() + interval '1 hour' WHERE user_id = $1")
        .bind(ada.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    assert!(matches!(s.check("ada@example.test", PASSWORD).await, Check::Failed));
}
