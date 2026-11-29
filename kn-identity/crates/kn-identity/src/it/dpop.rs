//! Kn-dev spec p8/03 R7: the DPoP proof's one-use `jti` at the token endpoint, over a migrated
//! database and the served routes.

use super::*;
use crate::oidc::dpop::testing::DeviceKey;

fn error_of(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap_or_default().to_owned()
}

/// R7: a proof is taken once. Its replay is `invalid_dpop_proof` and spends nothing: the family's
/// current token refreshes afterwards with a fresh proof.
#[sqlx::test(migrations = false)]
async fn replayed_jti_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let proof = s.proof(&key);
    let first = s
        .refresh_proved(NATIVE, seeded.refresh.as_deref().unwrap(), Some(&proof))
        .await;
    assert_eq!(first.status, 200, "{}", first.body);
    let next = first.json()["refresh_token"].as_str().unwrap().to_owned();

    let replayed = s.refresh_proved(NATIVE, &next, Some(&proof)).await;
    assert_eq!(replayed.status, 400, "{}", replayed.body);
    assert_eq!(error_of(&replayed), "invalid_dpop_proof");
    assert!(s.revoke_reasons(ada.user_id).await.is_empty(), "nothing revoked");

    let fresh = s.refresh_proved(NATIVE, &next, Some(&s.proof(&key))).await;
    assert_eq!(fresh.status, 200, "the replay spent nothing: {}", fresh.body);
}

/// R7: a KV failure while taking the `jti` is `503` `temporarily_unavailable` and spends
/// nothing: the same token and a new proof refresh once the store answers.
#[sqlx::test(migrations = false)]
async fn kv_failure_is_503_and_spends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let token = seeded.refresh.unwrap();

    s.h.kv.set_failing(true);
    let failed = s.refresh_proved(NATIVE, &token, Some(&s.proof(&key))).await;
    s.h.kv.set_failing(false);
    assert_eq!(failed.status, 503, "{}", failed.body);
    assert_eq!(error_of(&failed), "temporarily_unavailable");
    assert_eq!(s.token_rows(seeded.grant).await.len(), 1, "nothing rotated");

    let after = s.refresh_proved(NATIVE, &token, Some(&s.proof(&key))).await;
    assert_eq!(after.status, 200, "{}", after.body);
}
